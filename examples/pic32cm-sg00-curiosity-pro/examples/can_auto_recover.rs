// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! pic32c-hal's `can` recovering from bus-off on the SG00's CAN1 (J503, PD13
//! TX, PD12 RX, through the board's second ATA6561, U501). After `Can::new`,
//! PD13 is taken back from the controller as a GPIO driven high, so the
//! transceiver's TXD stays recessive while the controller reads the bus
//! through RX: every bit it sends reads recessive, each frame drives it
//! bus-off with bit errors, and the idle bus's recessive is what recovery
//! waits for. Nothing is driven onto J503. CAN0 and J502 are left alone, so
//! J502 can stay on a bus. (The controller's own test mode, TEST.TX held
//! recessive, isn't the same: with it the controller stays transmitting
//! without a bit error.)
//!
//! 1. Without [`Config::auto_recover`], the controller stays bus-off: no
//!    change of state for 200 ms after going bus-off, until `recover`.
//! 2. With it, [`CYCLES`] frames in turn: each given up as bus-off, and the
//!    controller back to error active by itself, `recover` never called.
//! 3. `recover` on a controller error active changes nothing.
//! 4. A channel bus-off without the option, then `reconfigure`d with it,
//!    stays stopped (bus-off, in initialisation) until `start`, and then
//!    recovers.
//!
//! For J503 with nothing on it, or an idle bus: traffic on it would hold up
//! the recoveries. Results go out
//! over the virtual COM port; LED0 blinks slowly when all passed, fast on a
//! failure.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::time::Duration;

use can_hal::{BusState, CanFrame, CanId, ConfirmedTransmit, Event, Failure, Frame, Outcome, ReceiveEvents, SamplePoint, TransmitId};
use cortex_m_rt::entry;
use embassy_time::Instant;
use panic_halt as _;
use pic32c_hal::can::{BitTiming, Can, ClassicMessageRam, Config, InterruptHandler, Mode, State};
use pic32c_hal::gpio::{AnyPin, Level, Output};
use pic32c_hal::uart::{self, Uart};
use pic32c_hal::{bind_interrupts, peripherals};
use pic32cm_sg00_curiosity_pro::GEN_CAN;
use static_cell::ConstStaticCell;

pic32cm_sg00_curiosity_pro::boot!();

bind_interrupts!(struct Irqs {
    CAN1_INT0 => InterruptHandler<peripherals::CAN1>;
});

/// embassy-time as the driver's clock.
struct TimeClock;

impl pic32c_hal::can::Clock for TimeClock {
    type Instant = Instant;

    fn now() -> Instant {
        Instant::now()
    }

    fn deadline(timeout: Duration) -> Instant {
        Instant::now() + embassy_time::Duration::from_micros(u64::try_from(timeout.as_micros()).unwrap_or(u64::MAX))
    }

    fn has_passed(deadline: &Instant) -> bool {
        Instant::now() >= *deadline
    }
}

const BITRATE: u32 = 250_000;
const EVENTS: usize = 64;
/// How many times phase 2 goes bus-off.
const CYCLES: u32 = 20;
type Channel = Can<TimeClock, EVENTS>;

static STATE: State<TimeClock, EVENTS> = State::new();
static RAM: ConstStaticCell<ClassicMessageRam> = ConstStaticCell::new(ClassicMessageRam::new());

struct Log<'d>(Uart<'d, pic32c_hal::mode::Blocking>);

impl Write for Log<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for line in s.split_inclusive('\n') {
            self.0.blocking_write(line.trim_end_matches('\n').as_bytes());
            if line.ends_with('\n') {
                self.0.blocking_write(b"\r\n");
            }
        }
        Ok(())
    }
}

/// What was seen of one frame's bus-off.
#[derive(Default, Debug)]
struct Seen {
    /// Changes of bus state reported.
    changes: u32,
    /// Bus-off reported, and error active after it.
    off: bool,
    back: bool,
    outcome: Option<Outcome<Instant>>,
}

impl Seen {
    fn note(&mut self, event: &Event<Frame, Instant>, id: TransmitId) {
        match *event {
            Event::BusStateChanged(state) => {
                self.changes += 1;
                if state == BusState::BusOff {
                    self.off = true;
                } else if state == BusState::ErrorActive && self.off {
                    self.back = true;
                }
            }
            Event::Transmitted { id: done, outcome } if done == id => self.outcome = Some(outcome),
            _ => {}
        }
    }

    /// Takes in the events for `wait` (ms), or until `done` says so.
    fn take(&mut self, can: &mut Channel, id: TransmitId, wait: u64, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while start.elapsed() < embassy_time::Duration::from_millis(wait) && !done(self) {
            while let Ok(Some(event)) = ReceiveEvents::<Frame>::try_receive_event(can) {
                self.note(&event, id);
            }
        }
    }

    fn given_up_as_bus_off(&self) -> bool {
        self.outcome == Some(Outcome::Failed(Failure::BusOff))
    }
}

/// The events for `wait` (ms).
fn drain(can: &mut Channel, wait: u64) -> Seen {
    let mut seen = Seen::default();
    seen.take(can, TransmitId(u32::MAX), wait, |_| false);
    seen
}

fn check(log: &mut Log, failures: &mut u32, what: &str, good: bool) {
    if good {
        let _ = writeln!(log, "ok: {what}");
    } else {
        *failures += 1;
        let _ = writeln!(log, "FAILED: {what}");
    }
}

/// Hands over a frame, which drives the controller bus-off.
fn send(can: &mut Channel) -> TransmitId {
    let frame = Frame::Can(CanFrame::new(CanId::new_standard(0x7E4).unwrap(), &[0xC3; 4]).unwrap());
    ConfirmedTransmit::<Frame>::try_transmit(can, &frame).unwrap_or(TransmitId(u32::MAX))
}

/// Reconfigures the channel with `config`, and starts it unless told not to.
fn restart(can: &mut Channel, log: &mut Log, config: Config, start: bool) -> bool {
    if let Err(e) = can.reconfigure(config) {
        let _ = writeln!(log, "reconfigure: {e:?}");
        return false;
    }
    if start && let Err(e) = can.start() {
        let _ = writeln!(log, "start: {e:?}");
        return false;
    }
    true
}

#[entry]
fn main() -> ! {
    let p = pic32cm_sg00_curiosity_pro::init();
    let led = Output::new(p.PA20, Level::High);
    let mut log = Log(Uart::new_blocking(p.SERCOM4, p.PD19, p.PD20, uart::Config::default()).unwrap());
    let kernel_hz = pic32c_hal::clocks::generator_hz(GEN_CAN).unwrap_or(0);
    let _ = writeln!(log, "\npic32cm-sg00-curiosity-pro can_auto_recover: CAN1 at {BITRATE} bit/s, TXD held high");
    let nominal = BitTiming::solve_nominal(kernel_hz, BITRATE, SamplePoint::from_per_mille(875)).unwrap();
    let config = Config::new(nominal).with_mode(Mode::Normal).with_generator(GEN_CAN);
    let mut can = match Can::new(p.CAN1, Irqs, p.PD13, p.PD12, RAM.take(), &STATE, config) {
        Ok(can) => can,
        Err(e) => {
            let _ = writeln!(log, "Can::new: {e:?}");
            halt(&mut log, 1, led);
        }
    };
    // SAFETY: PD13 went to `Can::new`, which only set its function; nothing
    // else uses it from here, and the driver doesn't touch it again.
    let _tx_held = Output::new(unsafe { AnyPin::steal(3, 13) }, Level::High);
    if let Err(e) = can.start() {
        let _ = writeln!(log, "start: {e:?}");
        halt(&mut log, 1, led);
    }
    let start = Instant::now();
    while !can.is_synchronized() && start.elapsed() < embassy_time::Duration::from_millis(100) {}
    let mut failures = 0;

    // 1. No recovery until asked for.
    let id = send(&mut can);
    let mut seen = Seen::default();
    seen.take(&mut can, id, 1000, |seen| seen.off && seen.outcome.is_some());
    seen.take(&mut can, id, 200, |seen| seen.back);
    let stayed = seen.off && !seen.back;
    let recovered = can.recover();
    seen.take(&mut can, id, 1000, |seen| seen.back);
    let _ = writeln!(log, "1. {seen:?}, recover: {recovered:?}");
    check(&mut log, &mut failures, "   bus-off, the frame given up as bus-off", seen.off && seen.given_up_as_bus_off());
    check(&mut log, &mut failures, "   still bus-off 200 ms later", stayed);
    check(&mut log, &mut failures, "   error active after recover", seen.back);

    // 2. Recovery by itself.
    if !restart(&mut can, &mut log, config.with_auto_recover(true), true) {
        halt(&mut log, failures + 1, led);
    }
    let _ = drain(&mut can, 20);
    let (mut recovered, mut given_up) = (0, 0);
    let started = Instant::now();
    for cycle in 0..CYCLES {
        let id = send(&mut can);
        let mut seen = Seen::default();
        seen.take(&mut can, id, 1000, |seen| seen.back && seen.outcome.is_some());
        recovered += u32::from(seen.back);
        given_up += u32::from(seen.given_up_as_bus_off());
        if !seen.back || !seen.given_up_as_bus_off() {
            let _ = writeln!(log, "   cycle {cycle}: {seen:?}");
        }
    }
    let _ = writeln!(log, "2. {recovered} of {CYCLES} recovered, {given_up} given up as bus-off, in {} ms", started.elapsed().as_millis());
    check(&mut log, &mut failures, "   each frame given up as bus-off", given_up == CYCLES);
    check(&mut log, &mut failures, "   error active again by itself each time", recovered == CYCLES);

    // 3. recover while error active.
    let recovered = can.recover();
    let seen = drain(&mut can, 100);
    let _ = writeln!(log, "3. {seen:?}, recover: {recovered:?}");
    check(&mut log, &mut failures, "   recover while error active: no change of state", seen.changes == 0 && recovered.is_ok());

    // 4. Stopped while bus-off, reconfigured with the option: stays stopped until start.
    if !restart(&mut can, &mut log, config, true) {
        halt(&mut log, failures + 1, led);
    }
    let _ = drain(&mut can, 20);
    let id = send(&mut can);
    let mut seen = Seen::default();
    seen.take(&mut can, id, 1000, |seen| seen.off && seen.outcome.is_some());
    if !restart(&mut can, &mut log, config.with_auto_recover(true), false) {
        halt(&mut log, failures + 1, led);
    }
    let mut stopped = drain(&mut can, 200);
    let (still_off, synchronized) = (stopped.off && !stopped.back, can.is_synchronized());
    let started = can.start();
    stopped.take(&mut can, TransmitId(u32::MAX), 1000, |seen| seen.back);
    let _ = writeln!(log, "4. bus-off: {seen:?}; reconfigured, then started ({started:?}): {stopped:?}; synchronized while stopped: {synchronized}");
    check(&mut log, &mut failures, "   bus-off without the option", seen.off);
    check(&mut log, &mut failures, "   reconfigured with it: still stopped, bus-off, 200 ms later", still_off && !synchronized);
    check(&mut log, &mut failures, "   error active after start", stopped.back);

    if failures == 0 {
        let _ = writeln!(log, "can_auto_recover: all passed");
    } else {
        let _ = writeln!(log, "can_auto_recover: {failures} failures");
    }
    halt(&mut log, failures, led);
}

/// Blinks LED0 for ever: slowly if `failures` is 0, fast otherwise.
fn halt(log: &mut Log, failures: u32, mut led: Output<'static>) -> ! {
    log.0.blocking_flush();
    let period = if failures == 0 { 500 } else { 100 };
    loop {
        led.toggle();
        embassy_time::block_for(embassy_time::Duration::from_millis(period));
    }
}
