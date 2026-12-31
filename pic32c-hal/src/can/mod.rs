// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! CAN0 and CAN1, Bosch `M_CAN` controllers (3.2.x on the PIC32CK, 3.3.0
//! in a Microchip wrapper on the PIC32CM SG00) whose message RAM is placed
//! by register, as [can-hal](can_hal) channels (feature `can-hal`).
//! The driver core is can-hal's for now: room is left for an
//! `embedded-can` feature beside it, which would need a core of its own
//! types.
//!
//! The channel confirms its transmissions: it implements can-hal's
//! [`ConfirmedTransmit`] and [`ReceiveEvents`] for its frame type, chosen
//! with its [`State`]'s: [`Frame`] (the default) for classic and, with a data
//! phase ([`Config::with_data`]) and [`FdMessageRam`], FD frames, or
//! [`CanFrame`] for classic frames only. A channel of `Frame`s also transmits
//! `CanFrame`s. It reports each frame [`Sent`](can_hal::Outcome::Sent) from
//! the controller's Tx event FIFO, interleaving those reports with the frames
//! received in the order they started on the bus, and [`AsyncReceiveEvents`]
//! to wait for them. It also implements [`Filterable`], [`BusStatus`] and
//! [`Statistics`]; recovery from bus-off is [`Config::auto_recover`] or
//! [`Can::recover`]. Classic frames keep their DLC, 9 to 15 included, and
//! received remote frames carry no data.
//!
//! A channel of `CanFrame`s given a data phase and FD message RAM reads a bus
//! that also carries FD frames: it receives them, as the protocol asks, and
//! counts each as received and dropped.
//!
//! [`Can::new`] takes the controller, its interrupt binding, its pins, its
//! message RAM ([`ClassicMessageRam`] for a classic channel,
//! [`FdMessageRam`] for an FD one) and a [`State`], both `static`s, and
//! feeds the kernel clock from [`Config`]'s generator. [`Config::classic`] and
//! [`Config::fd`] solve the usual bit timings for that generator's rate; for
//! others, solve [`BitTiming`]s for it
//! ([`clocks::generator_hz`](crate::clocks::generator_hz)) and give them to
//! [`Config::new`]. The channel's [`Clock`] can be embassy-time's,
//! `EmbassyClock` (feature `embassy-time`).
//!
//! ```ignore
//! bind_interrupts!(struct Irqs { CAN0 => can::InterruptHandler<peripherals::CAN0>; });
//! static STATE: State<EmbassyClock, 32> = State::new();
//! static RAM: ClassicMessageRam = ClassicMessageRam::new();
//!
//! let mut can = Can::new(p.CAN0, Irqs, p.PB16, p.PB17, &RAM, &STATE, Config::classic(2, 250_000)?)?;
//! can.start()?;
//! ```

#[cfg(feature = "embassy-time")]
mod clock;
mod frame;
pub(crate) mod instance;
mod order;
mod registers;
mod state;
mod timing;

use core::fmt;
use core::future::poll_fn;
use core::task::Poll;
use core::time::Duration;

use crate::Peri;
use crate::gpio;
use crate::interrupt::typelevel::{Binding, Handler, Interrupt as _};

use can_hal::{AbortError, AsyncReceiveEvents, BusState, BusStatistics, BusStatus, CanFrame, CanId, ConfirmedTransmit, ErrorCounters, Event, Filter, Filterable, Frame, ReceiveEvents, SamplePoint, Statistics, TransmitId, TryTransmitError};

#[cfg(feature = "embassy-time")]
pub use clock::EmbassyClock;
pub use instance::{Instance, InterruptHandler, RxPin, TxPin};
pub use registers::{ClassicMessageRam, EXTENDED_FILTERS, FdMessageRam, MessageRam, RX_FRAMES, STANDARD_FILTERS};
pub use state::State;
pub use timing::BitTiming;

use can_common::queue::Queue;
use order::{MAILBOXES, Outstanding};
use registers::{
    CCCR_BRSE, CCCR_CCE, CCCR_DAR, CCCR_FDOE, CCCR_INIT, CCCR_MON, CCCR_TEST, COUNTS, DBTP_TDC, ECR_RP, EFEC_FIFO0, EFT_CLASSIC, FILTERS_SIZE_SHIFT, GFC_ANFE_REJECT, GFC_ANFS_REJECT, H1_MM_SHIFT, ILE_EINT0, IR_BO, IR_EP, IR_EW, IR_MRAF, IR_PEA,
    IR_PED, IR_RF0L, IR_RF0N, IR_TCF, IR_TEFL, IR_TEFN, MRCFG_OFFSET_SHIFT, PSR_ACT_MASK, PSR_BO, RXF0C_F0S_SHIFT, Ram, RegisterBlock, Regs, SFEC_FIFO0, SFID1_SHIFT, SFT_CLASSIC, T1_EFC, TEST_LBCK, TOCC_ETOC, TOCC_TOP_SHIFT, TSCC_TSS_INTERNAL,
    TXBC_TFQS_SHIFT, TXEFC_EFS_SHIFT, TXFQS_TFQF, TXFQS_TFQPI_MASK, TXFQS_TFQPI_SHIFT,
};

pub use can_common::Clock;

/// What the controller does with the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Mode {
    /// Takes part in the bus.
    #[default]
    Normal,
    /// Bus monitoring: listens, and never transmits or acknowledges.
    /// Transmit requests wait.
    Silent,
    /// External loopback: receives its own frames and drives them on the bus
    /// too, but ignores the bus's acknowledgement.
    Loopback,
    /// Internal loopback: receives its own frames and neither drives the bus
    /// nor listens to it; a self-test, safe whatever the pins are wired to,
    /// and one that needs no pins at all.
    SilentLoopback,
}

/// How to set up the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {
    /// The nominal bit timing, of classic frames and of FD frames'
    /// arbitration.
    pub nominal: BitTiming,
    /// The data phase's timing, for FD frames with bit-rate switching. With
    /// none, the channel sends and receives classic frames only. Needs an
    /// [`FdMessageRam`].
    pub data: Option<BitTiming>,
    /// How many standard and extended filter elements to use, at most what
    /// the message RAM has room for; with none, all of it. A list of length
    /// 0 can't filter its identifier kind, whose frames are then all
    /// accepted.
    pub filter_lists: Option<(usize, usize)>,
    /// The mode.
    pub mode: Mode,
    /// Whether the controller retries a frame until it is sent (the CAN
    /// default), or tries once and gives up (single-shot).
    ///
    /// Single-shot, the channel takes the bus error interrupts whether or
    /// not it reports them, and the timeout counter: a frame that fails
    /// raises no interrupt of its own.
    pub retransmit: bool,
    /// Whether to report each bus error as an [`Event::BusError`]. Off by
    /// default: on a faulty bus there can be thousands a second. They are
    /// counted ([`Statistics`]) either way.
    pub bus_errors: bool,
    /// The generic clock generator to feed the kernel clock from: 2 by
    /// default, which [`clocks::Config::pll_from_xosc`](crate::clocks::Config::pll_from_xosc)
    /// runs at 80 MHz. The timings must be solved for its rate.
    pub generator: usize,
    /// Whether the channel recovers from bus-off by itself: on going bus-off,
    /// the controller enters initialisation, and the channel leaves it again
    /// at once, which starts the recovery (129 runs of 11 recessive bits).
    /// Off by default: the controller stays bus-off until [`Can::recover`].
    pub auto_recover: bool,
}

/// Where [`Config::classic`] and [`Config::fd`] sample a nominal bit, 87.5 %,
/// and a data phase bit, 80 %.
const NOMINAL_SAMPLE_POINT: SamplePoint = SamplePoint::from_per_mille(875);
const DATA_SAMPLE_POINT: SamplePoint = SamplePoint::from_per_mille(800);

impl Config {
    /// A normal channel of classic frames at `bitrate`, sampled at 87.5 %,
    /// its kernel clock from `generator`, whose rate the timing is solved
    /// for: call it after [`init`](crate::init).
    ///
    /// # Errors
    ///
    /// [`Error::NoClock`] if the generator isn't running, and
    /// [`Error::InvalidTiming`] if its rate can't give `bitrate`.
    pub fn classic(generator: usize, bitrate: u32) -> Result<Self, Error> {
        Self::classic_at(kernel_hz(generator)?, generator, bitrate)
    }

    /// As [`classic`](Self::classic), but taking FD frames too, their data
    /// phase at `data_bitrate`, sampled at 80 %. Needs an [`FdMessageRam`].
    ///
    /// # Errors
    ///
    /// As [`classic`](Self::classic), for either rate.
    pub fn fd(generator: usize, bitrate: u32, data_bitrate: u32) -> Result<Self, Error> {
        Self::fd_at(kernel_hz(generator)?, generator, bitrate, data_bitrate)
    }

    /// [`classic`](Self::classic) from `generator` at `hz`.
    fn classic_at(hz: u32, generator: usize, bitrate: u32) -> Result<Self, Error> {
        Ok(Self::new(BitTiming::solve_nominal(hz, bitrate, NOMINAL_SAMPLE_POINT)?).with_generator(generator))
    }

    /// [`fd`](Self::fd) from `generator` at `hz`.
    fn fd_at(hz: u32, generator: usize, bitrate: u32, data_bitrate: u32) -> Result<Self, Error> {
        Ok(Self::classic_at(hz, generator, bitrate)?.with_data(BitTiming::solve_data(hz, data_bitrate, DATA_SAMPLE_POINT)?))
    }

    /// A normal channel with the given timing, retrying frames until sent.
    #[must_use]
    pub const fn new(nominal: BitTiming) -> Self {
        Self {
            nominal,
            data: None,
            filter_lists: None,
            mode: Mode::Normal,
            retransmit: true,
            bus_errors: false,
            generator: 2,
            auto_recover: false,
        }
    }

    /// The same, taking FD frames too, with `data` the timing of their data
    /// phase when they switch bit rate.
    #[must_use]
    pub const fn with_data(mut self, data: BitTiming) -> Self {
        self.data = Some(data);
        self
    }

    /// The same, with `standard` and `extended` filter elements in use: the
    /// live filters [`Filterable`] can set, and how many elements the
    /// controller scans per frame. Each list holds at least one, up to the
    /// message RAM's room: a kind of identifier with no list couldn't be
    /// rejected while filters of the other kind are set.
    #[must_use]
    pub const fn with_filter_lists(mut self, standard: usize, extended: usize) -> Self {
        self.filter_lists = Some((standard, extended));
        self
    }

    /// The same, in `mode`.
    #[must_use]
    pub const fn with_mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// The same, retrying frames or not.
    #[must_use]
    pub const fn with_retransmit(mut self, retransmit: bool) -> Self {
        self.retransmit = retransmit;
        self
    }

    /// The same, the kernel clock fed from `generator`.
    #[must_use]
    pub const fn with_generator(mut self, generator: usize) -> Self {
        self.generator = generator;
        self
    }

    /// The same, reporting bus errors or not.
    #[must_use]
    pub const fn with_bus_errors(mut self, bus_errors: bool) -> Self {
        self.bus_errors = bus_errors;
        self
    }

    /// The same, recovering from bus-off by itself or not.
    #[must_use]
    pub const fn with_auto_recover(mut self, auto_recover: bool) -> Self {
        self.auto_recover = auto_recover;
        self
    }
}

/// `generator`'s rate.
fn kernel_hz(generator: usize) -> Result<u32, Error> {
    crate::clocks::generator_hz(generator).ok_or(Error::NoClock)
}

/// The errors of this backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// A bit timing outside the controller's ranges, or one that gives no bit
    /// rate.
    InvalidTiming,
    /// The controller didn't enter or leave initialisation: its kernel clock
    /// may be off.
    InitTimeout,
    /// The [`State`] already serves a channel.
    StateInUse,
    /// The [`MessageRam`] is somewhere the controller can't reach.
    MessageRamUnreachable,
    /// A data phase ([`Config::with_data`]) with a [`ClassicMessageRam`],
    /// whose elements can't hold FD frames.
    FdNeedsFdRam,
    /// An FD frame on a classic channel.
    FdDisabled,
    /// More filters of one identifier kind than its list holds
    /// ([`Config::with_filter_lists`]): none were applied, and the channel
    /// accepts everything.
    TooManyFilters,
    /// Filter lists ([`Config::with_filter_lists`]) empty, or longer than the
    /// message RAM has room for.
    FilterListsOutOfRange,
    /// [`Config`]'s generator isn't running.
    NoClock,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidTiming => "bit timing out of the controller's range",
            Self::InitTimeout => "the controller didn't change mode",
            Self::StateInUse => "the state already serves a channel",
            Self::MessageRamUnreachable => "the message RAM is out of the controller's reach",
            Self::FdNeedsFdRam => "an FD channel needs FD message RAM",
            Self::FdDisabled => "an FD frame on a classic channel",
            Self::TooManyFilters => "more filters than the filter list holds",
            Self::FilterListsOutOfRange => "filter lists empty or longer than the message RAM holds",
            Self::NoClock => "the kernel clock's generator isn't running",
        })
    }
}

impl core::error::Error for Error {}

/// Polls of the control register before giving up on a mode change: far
/// longer than synchronising the two clock domains takes.
const MODE_CHANGE_POLLS: u32 = 1_000_000;

/// The largest data-phase prescaler that uses transmitter delay compensation:
/// the fast phases (`CiA` 601-3), whose bits are too short for the transceiver's
/// loop delay.
const TDC_MAX_PRESCALER: u16 = 2;

/// Bit times from a bus error to the end of its error frame, and so to a
/// single-shot frame it failed being marked cancelled: up to 12 bits of error
/// flags, 8 of delimiter and 3 of intermission, with room to spare.
pub(crate) const ERROR_FRAME_BITS: u32 = 32;

/// A frame type a channel carries, by can-hal's conversions: [`Frame`],
/// classic or FD, or [`CanFrame`], classic only. A frame received that
/// doesn't convert (an FD frame, to a channel of `CanFrame`s) is dropped and
/// counted.
pub trait ChannelFrame: TryFrom<Frame> + Into<Frame> + Clone + Send + 'static {}

impl<F: TryFrom<Frame> + Into<Frame> + Clone + Send + 'static> ChannelFrame for F {}

/// An `M_CAN` channel with confirmed transmission, of frames `F`
/// ([`ChannelFrame`]), as its [`State`] holds them.
///
/// Its events are read with [`ReceiveEvents`], and waited for with
/// [`AsyncReceiveEvents`].
pub struct Can<C: Clock + 'static, const N: usize, F: ChannelFrame = Frame> {
    regs: Regs,
    state: &'static State<C, N, F>,
    /// The kernel clock's GCLK channel.
    gclk_channel: usize,
}

impl<C: Clock, const N: usize, F: ChannelFrame> Can<C, N, F> {
    /// Sets `can` up on `tx` and `rx` with `ram` as its message RAM, feeds
    /// its kernel clock from [`Config`]'s generator, binds it to `state` and
    /// enables its interrupt, leaving it in initialisation:
    /// [`start`](Self::start) it. Every identifier is received, into FIFO 0.
    ///
    /// Frames go on the bus in the order they are handed over (the transmit
    /// FIFO, not the identifier-ordered queue).
    ///
    /// # Errors
    ///
    /// [`Error::NoClock`] if the generator isn't running,
    /// [`Error::MessageRamUnreachable`] if the message RAM isn't in SRAM,
    /// [`Error::FdNeedsFdRam`] for a data phase with classic message RAM,
    /// [`Error::FilterListsOutOfRange`] for filter lists empty or longer than
    /// the message RAM's, [`Error::InitTimeout`] if the controller doesn't
    /// enter initialisation,
    /// and [`Error::StateInUse`] if `state` already serves a channel.
    #[expect(clippy::needless_pass_by_value, reason = "taking the controller and pins is what makes the channel their only user")]
    pub fn new<T: Instance, const IOSET: u8>(
        can: Peri<'static, T>,
        _irqs: impl Binding<T::Interrupt, InterruptHandler<T>> + 'static,
        tx: Peri<'static, impl TxPin<T, IOSET>>,
        rx: Peri<'static, impl RxPin<T, IOSET>>,
        ram: &'static mut impl MessageRam,
        state: &'static State<C, N, F>,
        config: Config,
    ) -> Result<Self, Error>
    where
        InterruptHandler<T>: Handler<T::Interrupt>,
    {
        let _ = can;
        if crate::clocks::generator_hz(config.generator).is_none() {
            return Err(Error::NoClock);
        }
        let ram: &'static _ = ram;
        // SAFETY: `T`'s register block, which the `Peri` makes this
        // channel's alone, as `&mut` does the RAM.
        let regs = unsafe { Regs::new(T::REGISTERS, ram.layout()) };
        if !regs.ram().is_reachable() {
            return Err(Error::MessageRamUnreachable);
        }
        if config.data.is_some() && !regs.ram().holds_fd() {
            return Err(Error::FdNeedsFdRam);
        }
        crate::clocks::enable_channel(T::GCLK_CHANNEL, config.generator);
        let (tx_function, rx_function) = (tx.function(), rx.function());
        gpio::set_as_function(tx, tx_function);
        gpio::set_as_function(rx, rx_function);
        let can = Self::configure(regs, state, T::GCLK_CHANNEL, config)?;
        critical_section::with(|cs| T::slot().borrow(cs).set(Some(state)));
        T::Interrupt::unpend();
        // SAFETY: the handler touches only `state`, under its critical
        // section.
        unsafe { T::Interrupt::enable() };
        Ok(can)
    }

    /// Configures the controller and binds it to `state`.
    fn configure(regs: Regs, state: &'static State<C, N, F>, gclk_channel: usize, config: Config) -> Result<Self, Error> {
        let lists = filter_lists(regs.ram(), &config)?;
        let r = regs.get();
        enter_init(r)?;
        state.with(|inner| {
            if inner.regs.is_some() {
                return Err(Error::StateInUse);
            }
            inner.regs = Some(regs);
            inner.report_bus_errors = config.bus_errors;
            inner.auto_recover = config.auto_recover;
            inner.single_shot = !config.retransmit;
            inner.filter_lists = lists;
            Ok(())
        })?;
        accept_all(regs.ram(), lists);
        configure(r, regs.ram(), config, lists);
        Ok(Self { regs, state, gclk_channel })
    }

    fn registers(&self) -> &RegisterBlock {
        self.regs.get()
    }

    /// The controller's core release register (CREL): the release, step
    /// and substep in its top twelve bits (`0x323` for 3.2.3), then the
    /// date of its synthesis.
    #[must_use]
    pub fn core_release(&self) -> u32 {
        self.registers().crel.read()
    }

    /// Stops the controller: cancels the transmissions outstanding, whose
    /// reports follow (`Aborted`, or `Sent` if a frame was already on its
    /// way; one that had already ended keeps its outcome), and enters
    /// initialisation, leaving the bus. [`start`](Self::start) rejoins it.
    ///
    /// # Errors
    ///
    /// [`Error::InitTimeout`] if the controller doesn't enter initialisation.
    pub fn stop(&mut self) -> Result<(), Error> {
        let regs = self.regs;
        self.state.with(|inner| {
            inner.running = false;
            // What has finished already is reported as it ended, not as
            // aborted: a single-shot frame may have failed unreported.
            inner.handle(regs, &C::now());
            for mailbox in inner.outstanding.abort_unfinished() {
                regs.get().txbcr.write(1 << mailbox);
            }
        });
        // A buffer stops pending once its frame is cancelled, or sent.
        let r = self.registers();
        for _ in 0..MODE_CHANGE_POLLS {
            if r.txbrp.read() == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        enter_init(r)?;
        self.state.with(|inner| inner.handle(regs, &C::now()));
        Ok(())
    }

    /// Stops the controller if it is running and sets it up afresh with
    /// `config`, leaving it stopped: then [`start`](Self::start) it.
    ///
    /// A channel set up afresh counts as error active. The error counters
    /// carry over, though, so if they still say otherwise, the first read of
    /// the state after this reports the change.
    ///
    /// # Errors
    ///
    /// [`Error::NoClock`] if [`Config`]'s generator isn't running,
    /// [`Error::FdNeedsFdRam`] for a data phase with classic message RAM,
    /// [`Error::FilterListsOutOfRange`] for filter lists empty or longer than
    /// the message RAM's, [`Error::InitTimeout`] if the controller doesn't
    /// enter initialisation.
    pub fn reconfigure(&mut self, config: Config) -> Result<(), Error> {
        if crate::clocks::generator_hz(config.generator).is_none() {
            return Err(Error::NoClock);
        }
        if config.data.is_some() && !self.regs.ram().holds_fd() {
            return Err(Error::FdNeedsFdRam);
        }
        let lists = filter_lists(self.regs.ram(), &config)?;
        self.stop()?;
        crate::clocks::enable_channel(self.gclk_channel, config.generator);
        self.set_filter_lists(lists);
        configure(self.registers(), self.regs.ram(), config, lists);
        self.state.with(|inner| {
            inner.report_bus_errors = config.bus_errors;
            inner.auto_recover = config.auto_recover;
            inner.single_shot = !config.retransmit;
            inner.watching = false;
            inner.forget_bus_state();
        });
        Ok(())
    }

    /// Sets the controller up again as [`new`](Self::new) did, stopped, with
    /// `config`, and forgets everything before: frames not finished (they
    /// are not reported) and events not taken, received frames among them.
    /// Setting it up empties the receive FIFO (setting `CCCR.CCE` resets its
    /// status) and clears the message RAM. Statistics carry on, and transmit
    /// identifiers keep counting, so none from before can match a frame sent
    /// after.
    ///
    /// Setting `CCCR.INIT` leaves the error counters unchanged: for a start
    /// with nothing carried over, reset the controller first.
    ///
    /// # Errors
    ///
    /// [`Error::FdNeedsFdRam`] for a data phase with classic message RAM,
    /// [`Error::FilterListsOutOfRange`] for filter lists empty or longer than
    /// the message RAM's, [`Error::InitTimeout`] if the controller doesn't
    /// enter initialisation.
    pub fn reinitialize(&mut self, config: Config) -> Result<(), Error> {
        if config.data.is_some() && !self.regs.ram().holds_fd() {
            return Err(Error::FdNeedsFdRam);
        }
        let lists = filter_lists(self.regs.ram(), &config)?;
        let r = self.registers();
        r.ie.write(0);
        enter_init(r)?;
        self.state.with(|inner| {
            inner.events = Queue::new();
            inner.outstanding = Outstanding::new();
            inner.running = false;
            inner.report_bus_errors = config.bus_errors;
            inner.auto_recover = config.auto_recover;
            inner.single_shot = !config.retransmit;
            inner.watching = false;
            inner.forget_bus_state();
        });
        self.set_filter_lists(lists);
        configure(r, self.regs.ram(), config, lists);
        Ok(())
    }

    /// Records the filter list lengths for a configuration: the filters set
    /// stay if the lengths don't change, and are cleared (everything
    /// accepted) if they do.
    fn set_filter_lists(&self, lists: (usize, usize)) {
        let ram = self.regs.ram();
        self.state.with(|inner| {
            if inner.filter_lists != lists {
                inner.filter_lists = lists;
                accept_all(ram, lists);
            }
        });
    }

    /// Leaves initialisation. The controller joins the bus once it has seen
    /// it idle (11 recessive bits); in internal loopback, at once.
    ///
    /// # Errors
    ///
    /// [`Error::InitTimeout`] if the controller doesn't leave initialisation.
    pub fn start(&mut self) -> Result<(), Error> {
        leave_init(self.registers())?;
        self.state.with(|inner| inner.running = true);
        Ok(())
    }

    /// Starts the controller's recovery from bus-off, and returns without
    /// waiting for it to finish: it rejoins the bus after 129 runs of 11
    /// recessive bits, reported as a change of bus state.
    ///
    /// Going bus-off puts the controller in initialisation; leaving it starts
    /// recovery. If the controller isn't bus-off, or has left initialisation
    /// (its recovery is under way, as it is at once with
    /// [`Config::auto_recover`]), this does nothing. A channel stopped while
    /// bus-off is in initialisation too, and this starts it.
    ///
    /// # Errors
    ///
    /// [`Error::InitTimeout`] if the controller doesn't leave initialisation.
    pub fn recover(&mut self) -> Result<(), Error> {
        let r = self.registers();
        let psr = self.state.with(|inner| inner.update_bus_state(r));
        if !starts_recovery(psr, r.cccr.read()) {
            return Ok(());
        }
        leave_init(r)?;
        self.state.with(|inner| inner.running = true);
        Ok(())
    }

    /// A read-only view of the channel's error state, to read it without
    /// the channel.
    #[must_use]
    pub const fn status(&self) -> Status<C, N, F> {
        Status { regs: self.regs, state: self.state }
    }

    /// Whether the controller has joined the bus since [`start`](Self::start):
    /// it is out of initialisation and no longer synchronising.
    #[must_use]
    pub fn is_synchronized(&self) -> bool {
        let regs = self.regs;
        regs.get().cccr.read() & CCCR_INIT == 0 && self.state.with(|inner| inner.update_bus_state(regs.get())) & PSR_ACT_MASK != 0
    }
}

/// Sets CCCR.INIT and waits for it to take.
fn enter_init(r: &RegisterBlock) -> Result<(), Error> {
    r.cccr.modify(|cccr| cccr | CCCR_INIT);
    wait_for_init(r, CCCR_INIT)
}

/// Clears CCCR.CCE then CCCR.INIT, and waits for it to take.
fn leave_init(r: &RegisterBlock) -> Result<(), Error> {
    r.cccr.modify(|cccr| cccr & !CCCR_CCE);
    r.cccr.modify(|cccr| cccr & !CCCR_INIT);
    wait_for_init(r, 0)
}

/// Polls CCCR until its INIT bit is `value`.
fn wait_for_init(r: &RegisterBlock, value: u32) -> Result<(), Error> {
    for _ in 0..MODE_CHANGE_POLLS {
        if r.cccr.read() & CCCR_INIT == value {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(Error::InitTimeout)
}

/// The interrupts the channel uses: Tx events, frames received, overruns
/// and message RAM access failures, cancellations finished, error warning,
/// error passive and bus-off changes, and each bus error, counted whether or
/// not it is reported (and watched for when frames are single-shot: see
/// [`Inner::watch_failures`](state::Inner::watch_failures)). The timeout
/// counter's is enabled only while it is needed.
const INTERRUPTS: u32 = IR_TEFN | IR_TEFL | IR_RF0N | IR_RF0L | IR_MRAF | IR_TCF | IR_EW | IR_EP | IR_BO | IR_PEA | IR_PED;

/// The filter list lengths `config` asks for, each checked to be at least
/// one and to fit the RAM.
fn filter_lists(ram: Ram, config: &Config) -> Result<(usize, usize), Error> {
    let capacity = ram.filter_capacity();
    let lists = config.filter_lists.unwrap_or(capacity);
    if !(1..=capacity.0).contains(&lists.0) || !(1..=capacity.1).contains(&lists.1) {
        return Err(Error::FilterListsOutOfRange);
    }
    Ok(lists)
}

/// Writes `config` to the controller, which must be in initialisation, and
/// lays out and clears its message RAM.
fn configure(r: &RegisterBlock, ram: Ram, config: Config, lists: (usize, usize)) {
    r.cccr.modify(|cccr| cccr | CCCR_CCE);
    clear(ram);

    let dar = if config.retransmit { 0 } else { CCCR_DAR };
    let (mode, test) = match config.mode {
        Mode::Normal => (0, 0),
        Mode::Silent => (CCCR_MON, 0),
        Mode::Loopback => (CCCR_TEST, TEST_LBCK),
        Mode::SilentLoopback => (CCCR_TEST | CCCR_MON, TEST_LBCK),
    };
    // FD frames, with bit-rate switching, when there is a data phase.
    let fd = if config.data.is_some() { CCCR_FDOE | CCCR_BRSE } else { 0 };
    r.cccr.write(CCCR_INIT | CCCR_CCE | fd | dar | mode);
    r.test.write(test);
    r.nbtp.write(config.nominal.nbtp());
    // The data phase, with transmitter delay compensation when it is fast
    // enough to need it: the secondary sample point is then the data sample
    // point after the measured delay.
    if let Some(data) = config.data {
        if data.prescaler() <= TDC_MAX_PRESCALER {
            r.tdcr.write((data.sample_offset() & 0x7F) << 8);
            r.dbtp.write(data.dbtp() | DBTP_TDC);
        } else {
            r.tdcr.write(0);
            r.dbtp.write(data.dbtp());
        }
    }

    // The message RAM: its 64 KiB block, then each section's place in it.
    // The RAM's data field size everywhere: eight bytes in classic RAM, 64 in
    // FD RAM (RXESC's F0DS, F1DS and RBDS; TXESC's TBDS).
    r.ram_offset().write(ram.offset() << MRCFG_OFFSET_SHIFT);
    let esc = ram.esc();
    r.rxesc.write(esc | (esc << 4) | (esc << 8));
    r.txesc.write(esc);
    // The filter lists at the lengths configured, frames matching none
    // rejected: with no filters set, each list's first element accepts
    // everything (see `accept_all`), so changing them never needs
    // initialisation. Both lists have at least one element (see
    // `filter_lists`), so neither kind goes unfiltered. FIFO 0 keeps the
    // oldest when full (F0OM 0, blocking).
    #[expect(clippy::cast_possible_truncation, reason = "at most 128")]
    let (standard, extended) = (lists.0 as u32, lists.1 as u32);
    r.sidfc.write(ram.standard_filters_start() | (standard << FILTERS_SIZE_SHIFT));
    r.xidfc.write(ram.extended_filters_start() | (extended << FILTERS_SIZE_SHIFT));
    r.xidam.write(0x1FFF_FFFF);
    r.gfc.write(GFC_ANFS_REJECT | GFC_ANFE_REJECT);
    #[expect(clippy::cast_possible_truncation, reason = "at most 64")]
    let received = ram.rx_capacity() as u32;
    r.rxf0c.write(ram.rx_fifo_start() | (received << RXF0C_F0S_SHIFT));
    r.rxf1c.write(0);
    r.rxbc.write(0);
    r.txefc.write(ram.tx_events_start() | (COUNTS.1 << TXEFC_EFS_SHIFT));
    // The transmit FIFO, in hand-over order (TFQM 0), with no dedicated
    // buffers (NDTB 0).
    r.txbc.write(ram.tx_buffers_start() | (COUNTS.0 << TXBC_TFQS_SHIFT));

    // Stamps count bit times, and so does the timeout counter, which
    // single-shot frames need.
    r.tscc.write(TSCC_TSS_INTERNAL);
    r.tocc.write(if config.retransmit { 0 } else { (ERROR_FRAME_BITS << TOCC_TOP_SHIFT) | TOCC_ETOC });

    r.ie.write(INTERRUPTS);
    r.ils.write(0);
    r.ile.write(ILE_EINT0);
    r.txbtie.write(0);
    r.txbcie.write(u32::MAX >> (32 - COUNTS.0));
    r.ir.write(u32::MAX);
}

/// A standard filter element storing frames that match `filter` in FIFO 0.
fn standard_element(id: u16, mask: u32) -> u32 {
    SFT_CLASSIC | SFEC_FIFO0 | (u32::from(id & 0x7FF) << SFID1_SHIFT) | (mask & 0x7FF)
}

/// Writes the filter lists, `lists` long: `filters` in order, the rest
/// disabled.
fn write_filters(ram: Ram, lists: (usize, usize), filters: &[Filter]) {
    let mut standard = filters.iter().filter_map(|f| match f.id {
        CanId::Standard(id) => Some(standard_element(id, f.mask)),
        CanId::Extended(_) => None,
    });
    for index in 0..lists.0 {
        ram.standard_filter(index).write(standard.next().unwrap_or(0));
    }
    let mut extended = filters.iter().filter_map(|f| match f.id {
        CanId::Extended(id) => Some((EFEC_FIFO0 | (id & 0x1FFF_FFFF), EFT_CLASSIC | (f.mask & 0x1FFF_FFFF))),
        CanId::Standard(_) => None,
    });
    for index in 0..lists.1 {
        let (f0, f1) = extended.next().unwrap_or((0, 0));
        // The element's enable (EFEC) last on, first off.
        ram.extended_filter(index, 0).write(0);
        ram.extended_filter(index, 1).write(f1);
        ram.extended_filter(index, 0).write(f0);
    }
}

/// Filter lists that accept every frame: each list's first element matches
/// everything (a mask of 0), the rest are disabled.
fn accept_all(ram: Ram, lists: (usize, usize)) {
    write_filters(ram, lists, &[Filter::new(CanId::Standard(0), 0), Filter::new(CanId::Extended(0), 0)]);
}

/// Zeroes the message RAM's frame sections, which the controller reads
/// before it writes; the filter lists stay as set.
fn clear(ram: Ram) {
    for index in 0..ram.rx_capacity() {
        for word in 0..2 + ram.data_words() {
            ram.rx_word(index, word).write(0);
        }
    }
    for index in 0..registers::TX_BUFFERS {
        for word in 0..2 + ram.data_words() {
            ram.tx_word(index, word).write(0);
        }
    }
    for index in 0..registers::TX_EVENTS {
        ram.tx_event_word(index, 0).write(0);
        ram.tx_event_word(index, 1).write(0);
    }
}

impl<C: Clock, const N: usize, F: ChannelFrame> Can<C, N, F> {
    /// Hands `frame` to the controller: [`ConfirmedTransmit::try_transmit`]
    /// for either frame type.
    fn transmit(&mut self, frame: &Frame) -> Result<TransmitId, TryTransmitError<Error>> {
        let regs = self.regs;
        let r = regs.get();
        if matches!(frame, Frame::Fd(_)) && r.cccr.read() & CCCR_FDOE == 0 {
            return Err(TryTransmitError::Backend(Error::FdDisabled));
        }
        let now = C::now();
        self.state.with(|inner| {
            // Take in what has finished, so that a buffer the controller has
            // freed has no transmission left unfinished in it. One that
            // finishes after `handle` reads the buffers' state and before
            // TXFQS is read, a cancellation say, is still unfinished here:
            // requesting a transmission in its buffer would reset its flags,
            // and the next to finish there would be taken for it. So a buffer
            // is used only once nothing unfinished is left in it, handling
            // again until then. Each pass takes in what had finished, and
            // only a buffer still pending can finish meanwhile.
            let mut chosen = None;
            for _ in 0..=MAILBOXES {
                inner.handle(regs, &now);
                let txfqs = r.txfqs.read();
                if inner.outstanding.is_full() || txfqs & TXFQS_TFQF != 0 {
                    return Err(TryTransmitError::Full);
                }
                let mailbox = ((txfqs >> TXFQS_TFQPI_SHIFT) & TXFQS_TFQPI_MASK) as u8;
                if !inner.outstanding.unfinished().any(|unfinished| unfinished == mailbox) {
                    chosen = Some(mailbox);
                    break;
                }
            }
            let Some(mailbox) = chosen else {
                return Err(TryTransmitError::Full);
            };
            let mut element = frame::encode(frame);
            element.h1 |= T1_EFC | (u32::from(mailbox) << H1_MM_SHIFT);
            state::write_element(regs.ram(), usize::from(mailbox), &element);
            let id = inner.take_id();
            inner.outstanding.push(id, mailbox);
            r.txbar.write(1 << mailbox);
            Ok(id)
        })
    }

    /// Asks the controller to cancel transmission `id`:
    /// [`ConfirmedTransmit::abort`] for either frame type.
    fn cancel(&mut self, id: TransmitId) {
        let regs = self.regs;
        self.state.with(|inner| {
            if let Some(mailbox) = inner.outstanding.request_abort(id) {
                regs.get().txbcr.write(1 << mailbox);
            }
        });
    }
}

impl<C: Clock, const N: usize, F: ChannelFrame> ConfirmedTransmit<F> for Can<C, N, F> {
    type Error = Error;

    fn capacity(&self) -> usize {
        MAILBOXES
    }

    fn try_transmit(&mut self, frame: &F) -> Result<TransmitId, TryTransmitError<Error>> {
        self.transmit(&frame.clone().into())
    }

    fn abort(&mut self, id: TransmitId) -> Result<(), AbortError<Error>> {
        self.cancel(id);
        Ok(())
    }
}

/// A channel of [`Frame`]s sends classic frames too.
impl<C: Clock, const N: usize> ConfirmedTransmit<CanFrame> for Can<C, N, Frame> {
    type Error = Error;

    fn capacity(&self) -> usize {
        MAILBOXES
    }

    fn try_transmit(&mut self, frame: &CanFrame) -> Result<TransmitId, TryTransmitError<Error>> {
        self.transmit(&Frame::Can(frame.clone()))
    }

    fn abort(&mut self, id: TransmitId) -> Result<(), AbortError<Error>> {
        self.cancel(id);
        Ok(())
    }
}

impl<C: Clock, const N: usize, F: ChannelFrame> ReceiveEvents<F> for Can<C, N, F> {
    type Error = Error;
    type Timestamp = C::Instant;

    fn receive_event(&mut self) -> Result<Event<F, C::Instant>, Error> {
        loop {
            if let Some(event) = self.try_receive_event()? {
                return Ok(event);
            }
            core::hint::spin_loop();
        }
    }

    fn try_receive_event(&mut self) -> Result<Option<Event<F, C::Instant>>, Error> {
        let regs = self.regs;
        Ok(self.state.with(|inner| {
            let _ = inner.update_bus_state(regs.get());
            inner.events.pop()
        }))
    }

    fn receive_event_timeout(&mut self, timeout: Duration) -> Result<Option<Event<F, C::Instant>>, Error> {
        let deadline = C::deadline(timeout);
        loop {
            if let Some(event) = self.try_receive_event()? {
                return Ok(Some(event));
            }
            if C::has_passed(&deadline) {
                return Ok(None);
            }
            core::hint::spin_loop();
        }
    }
}

impl<C: Clock, const N: usize, F: ChannelFrame> AsyncReceiveEvents<F> for Can<C, N, F> {
    /// Looks at the bus state as [`try_receive_event`](ReceiveEvents::try_receive_event)
    /// does, so a change of it is an event to wait for; the interrupt handler
    /// wakes the wait.
    ///
    /// # Errors
    ///
    /// Never.
    fn wait_event(&mut self) -> impl Future<Output = Result<(), Error>> + Send {
        let (regs, state) = (self.regs, self.state);
        poll_fn(move |cx| {
            // The check and the waker in one critical section, which the
            // interrupt handler's push can't come between.
            state.with(|inner| {
                let _ = inner.update_bus_state(regs.get());
                if inner.events.is_empty() {
                    inner.waker = Some(cx.waker().clone());
                    Poll::Pending
                } else {
                    Poll::Ready(Ok(()))
                }
            })
        })
    }
}

/// Live acceptance filtering, exact or not at all: each [`Filter`] becomes
/// one classic (identifier and mask) filter element, up to the list lengths
/// configured ([`Config::with_filter_lists`]; by default all the message
/// RAM's room); more of a kind is [`Error::TooManyFilters`], never a merge
/// into something broader. A frame passes if it matches any filter, so with
/// filters of one kind only, frames of the other kind are all rejected.
/// Remote frames are filtered like data frames, FD frames like classic ones.
///
/// The lists change in message RAM while the channel runs, so the channel
/// stays on the bus: frames arriving during the change meet the old filters
/// or the new. The list lengths themselves are set at configuration.
impl<C: Clock, const N: usize, F: ChannelFrame> Filterable for Can<C, N, F> {
    type Error = Error;

    fn set_filters(&mut self, filters: &[Filter]) -> Result<(), Error> {
        let ram = self.regs.ram();
        let lists = self.state.with(|inner| inner.filter_lists);
        let standard = filters.iter().filter(|f| matches!(f.id, CanId::Standard(_))).count();
        if filters.is_empty() {
            accept_all(ram, lists);
        } else if standard > lists.0 || filters.len() - standard > lists.1 {
            accept_all(ram, lists);
            return Err(Error::TooManyFilters);
        } else {
            write_filters(ram, lists, filters);
        }
        Ok(())
    }

    fn clear_filters(&mut self) -> Result<(), Error> {
        let lists = self.state.with(|inner| inner.filter_lists);
        accept_all(self.regs.ram(), lists);
        Ok(())
    }
}

impl<C: Clock, const N: usize, F: ChannelFrame> BusStatus for Can<C, N, F> {
    type Error = Error;

    fn bus_state(&self) -> Result<BusState, Error> {
        self.status().bus_state()
    }

    fn error_counters(&self) -> Result<ErrorCounters, Error> {
        self.status().error_counters()
    }
}

/// A read-only view of a channel's error state, for code that doesn't hold
/// the channel: a USB control handler answering a request for it, say. It
/// reads the protocol status through the channel's state, so that a bus
/// error the read clears is still reported.
pub struct Status<C: Clock + 'static, const N: usize, F: ChannelFrame = Frame> {
    regs: Regs,
    state: &'static State<C, N, F>,
}

impl<C: Clock, const N: usize, F: ChannelFrame> Clone for Status<C, N, F> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: Clock, const N: usize, F: ChannelFrame> Copy for Status<C, N, F> {}

impl<C: Clock, const N: usize, F: ChannelFrame> BusStatus for Status<C, N, F> {
    type Error = Error;

    fn bus_state(&self) -> Result<BusState, Error> {
        let regs = self.regs;
        Ok(self.state.with(|inner| {
            let _ = inner.update_bus_state(regs.get());
            inner.bus_state
        }))
    }

    /// The receive counter is 128 while the controller is receive error
    /// passive: REC holds only seven bits (to 127), and ECR.RP says it has
    /// reached 128, as a passive receiver's counter does.
    fn error_counters(&self) -> Result<ErrorCounters, Error> {
        let ecr = self.regs.get().ecr.read();
        #[expect(clippy::cast_possible_truncation, reason = "the counters are seven- and eight-bit fields")]
        Ok(ErrorCounters {
            transmit: ecr as u8,
            receive: if ecr & ECR_RP != 0 { 128 } else { ((ecr >> 8) & 0x7F) as u8 },
        })
    }
}

/// Whether [`Can::recover`] is to start recovery, by the protocol status
/// and the CC control register: the controller is bus-off, and still in the
/// initialisation going bus-off put it in.
pub(crate) const fn starts_recovery(psr: u32, cccr: u32) -> bool {
    psr & PSR_BO != 0 && cccr & CCCR_INIT != 0
}

impl<C: Clock, const N: usize, F: ChannelFrame> Statistics for Can<C, N, F> {
    type Error = Error;

    fn statistics(&self) -> Result<BusStatistics, Error> {
        let counts = self.state.with(|inner| inner.counts);
        let mut statistics = BusStatistics::default();
        statistics.rx_frames = Some(counts.rx_frames);
        statistics.tx_frames = Some(counts.tx_frames);
        statistics.rx_dropped = Some(counts.rx_dropped);
        statistics.rx_overruns = Some(counts.rx_overruns);
        statistics.tx_failed = Some(counts.tx_failed);
        statistics.bus_errors = Some(counts.bus_errors);
        Ok(statistics)
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::registers::{CCCR_INIT, PSR_BO};
    use super::starts_recovery;

    #[test]
    fn only_a_bus_off_controller_still_in_initialisation_starts() {
        assert!(starts_recovery(PSR_BO, CCCR_INIT));
        // Recovering: initialisation left.
        assert!(!starts_recovery(PSR_BO, 0));
        // Not bus-off, whether on the bus or stopped.
        assert!(!starts_recovery(0, 0));
        assert!(!starts_recovery(0, CCCR_INIT));
    }
}

#[cfg(test)]
mod config_tests {
    use super::{BitTiming, Config, Error, Mode};

    /// The timings the boards' CAN set-ups solved for themselves, from the
    /// kernel clocks they run: 80 MHz (PIC32CK) and 40 MHz (PIC32CM SG00).
    #[test]
    fn classic_samples_at_87_5_per_cent() {
        for hz in [40_000_000, 80_000_000] {
            let config = Config::classic_at(hz, 3, 250_000).unwrap();
            assert_eq!(config.nominal.bitrate(hz), 250_000);
            let (before, after) = (1 + u32::from(config.nominal.seg1()), u32::from(config.nominal.seg2()));
            assert_eq!(before * 1000 / (before + after), 875);
            assert_eq!((config.generator, config.data, config.mode), (3, None, Mode::Normal));
        }
    }

    #[test]
    fn fd_samples_its_data_phase_at_80_per_cent() {
        let config = Config::fd_at(80_000_000, 2, 500_000, 2_000_000).unwrap();
        assert_eq!(config.nominal, BitTiming::nominal(1, 139, 20, 20).unwrap());
        assert_eq!(config.data, Some(BitTiming::data(1, 31, 8, 8).unwrap()));
        let data = Config::fd_at(40_000_000, 2, 500_000, 2_000_000).unwrap().data.unwrap();
        assert_eq!((data.bitrate(40_000_000), data.sample_offset()), (2_000_000, 16));
    }

    #[test]
    fn a_rate_the_clock_cannot_give_is_refused() {
        assert_eq!(Config::classic_at(80_000_000, 2, 300_001), Err(Error::InvalidTiming));
        assert_eq!(Config::fd_at(80_000_000, 2, 500_000, 3_000_001), Err(Error::InvalidTiming));
    }

    /// No clocks are set up on the host.
    #[test]
    fn needs_the_generator_running() {
        assert_eq!(Config::classic(2, 250_000), Err(Error::NoClock));
    }
}
