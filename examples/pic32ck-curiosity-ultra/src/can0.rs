// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! CAN0 with pic32c-hal's `can` (feature `can`): PB16 (TX) and PB17 (RX) to
//! the board's ATA6561 (U701) and J704 (1 CANL, 2 GND, 3 CANH; SW700 switches
//! its split termination). From the 80 MHz kernel clock on [`GEN_CAN`], with
//! embassy-time as the channel's clock. A program that binds the CAN0
//! interrupt itself leaves the feature off.

use pic32c_hal::can::{Can, ClassicMessageRam, Config, EmbassyClock, Error, FdMessageRam, InterruptHandler, MessageRam, Mode, State};
use pic32c_hal::{Peri, bind_interrupts, peripherals};
use static_cell::ConstStaticCell;

use crate::clocks::GEN_CAN;

bind_interrupts!(struct Irqs {
    CAN0 => InterruptHandler<peripherals::CAN0>;
});

/// Events the channel queues.
pub const EVENTS: usize = 64;
/// The channel.
pub type Channel = Can<EmbassyClock, EVENTS>;

static STATE: State<EmbassyClock, EVENTS> = State::new();
/// For a classic channel.
static RAM: ConstStaticCell<ClassicMessageRam> = ConstStaticCell::new(ClassicMessageRam::new());
/// For an FD channel.
static FD_RAM: ConstStaticCell<FdMessageRam> = ConstStaticCell::new(FdMessageRam::new());

/// CAN0 at `bitrate`, sampled at 87.5 %, classic frames only, in `mode`,
/// started. Call once, after [`init`](crate::init).
///
/// # Errors
///
/// The driver's: if the CAN clock can't give the rate, the controller doesn't
/// start, or CAN0 was opened before ([`Error::StateInUse`]).
pub fn open(can: Peri<'static, peripherals::CAN0>, bitrate: u32, mode: Mode, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>) -> Result<Channel, Error> {
    start(can, Config::classic(GEN_CAN, bitrate)?.with_mode(mode), tx, rx, &RAM)
}

/// CAN0 as [`open`] but taking FD frames too, their data phase at
/// `data_bitrate`, sampled at 80 %.
///
/// # Errors
///
/// As [`open`].
pub fn open_fd(can: Peri<'static, peripherals::CAN0>, bitrate: u32, data_bitrate: u32, mode: Mode, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>) -> Result<Channel, Error> {
    start(can, Config::fd(GEN_CAN, bitrate, data_bitrate)?.with_mode(mode), tx, rx, &FD_RAM)
}

/// CAN0 with `config`, started: for what [`open`] and [`open_fd`] don't offer,
/// such as recovering from bus-off by itself. It is an FD channel if `config`
/// has a data phase. Build `config` for [`GEN_CAN`]: [`Config::classic`] and
/// [`Config::fd`] take it.
///
/// # Errors
///
/// As [`open`].
pub fn open_with(can: Peri<'static, peripherals::CAN0>, config: Config, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>) -> Result<Channel, Error> {
    if config.data.is_some() { start(can, config, tx, rx, &FD_RAM) } else { start(can, config, tx, rx, &RAM) }
}

fn start<R: MessageRam>(can: Peri<'static, peripherals::CAN0>, config: Config, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>, ram: &'static ConstStaticCell<R>) -> Result<Channel, Error> {
    let ram = ram.try_take().ok_or(Error::StateInUse)?;
    let mut can = Can::new(can, Irqs, tx, rx, ram, &STATE, config)?;
    can.start()?;
    Ok(can)
}
