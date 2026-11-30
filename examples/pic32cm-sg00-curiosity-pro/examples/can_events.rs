// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! pic32c-hal's `can` error events on the SG00's CAN0 (J502, PA11 TX, PA10
//! RX, through the board's ATA6561) with no other node on it: a frame sent
//! in normal mode is never acknowledged.
//!
//! 1. Bus errors not reported: the frame retries, each attempt an
//!    acknowledgement error. The error warning ([`Event::ErrorWarning`]) is
//!    set and the channel goes error passive, where a missing
//!    acknowledgement no longer raises the counter, so it stays there; no bus
//!    error is reported, but they are counted. Then the frame is aborted.
//! 2. The same reconfigured to report bus errors ([`Event::BusError`]):
//!    acknowledgement errors, as many reported as counted.
//!
//! For J502 with nothing on it: on a bus with other nodes the frame is
//! acknowledged, and the checks fail. Results go out over the virtual COM
//! port; LED0 blinks slowly when all passed, fast on a failure.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::time::Duration;

use can_hal::{BusErrorKind, BusState, CanFrame, CanId, ConfirmedTransmit, Event, Frame, Outcome, ReceiveEvents, SamplePoint, Statistics, TransmitId};
use cortex_m_rt::entry;
use panic_halt as _;
use pic32c_hal::can::{BitTiming, Can, ClassicMessageRam, Config, InterruptHandler, Mode, State};
use pic32c_hal::gpio::{Level, Output};
use pic32c_hal::uart::{self, Uart};
use pic32c_hal::{bind_interrupts, peripherals};
use pic32cm_sg00_curiosity_pro::GEN_CAN;
use static_cell::ConstStaticCell;

pic32cm_sg00_curiosity_pro::boot!();

bind_interrupts!(struct Irqs {
    CAN0_INT0 => InterruptHandler<peripherals::CAN0>;
});

/// embassy-time as the driver's clock.
struct TimeClock;

impl pic32c_hal::can::Clock for TimeClock {
    type Instant = embassy_time::Instant;

    fn now() -> embassy_time::Instant {
        embassy_time::Instant::now()
    }

    fn deadline(timeout: Duration) -> embassy_time::Instant {
        embassy_time::Instant::now() + embassy_time::Duration::from_micros(u64::try_from(timeout.as_micros()).unwrap_or(u64::MAX))
    }

    fn has_passed(deadline: &embassy_time::Instant) -> bool {
        embassy_time::Instant::now() >= *deadline
    }
}

const EVENTS: usize = 64;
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

/// What a phase saw.
#[derive(Default, Debug)]
struct Seen {
    /// Bus errors reported, and how many were acknowledgement errors.
    bus_errors: u64,
    unacknowledged: u64,
    /// The warning levels reported: how many, and the last.
    warnings: u32,
    warning: Option<bool>,
    passive: bool,
    bus_off: bool,
    outcome: Option<Outcome<embassy_time::Instant>>,
}

impl Seen {
    fn note(&mut self, event: &Event<Frame, embassy_time::Instant>, id: TransmitId) {
        match *event {
            Event::BusError(kind) => {
                self.bus_errors += 1;
                if kind == BusErrorKind::Acknowledgement {
                    self.unacknowledged += 1;
                }
            }
            Event::ErrorWarning(level) => {
                self.warnings += 1;
                self.warning = Some(level);
            }
            Event::BusStateChanged(BusState::ErrorPassive) => self.passive = true,
            Event::BusStateChanged(BusState::BusOff) => self.bus_off = true,
            Event::Transmitted { id: done, outcome } if done == id => self.outcome = Some(outcome),
            _ => {}
        }
    }

    /// Takes in the events for `wait`, or until `done` says so.
    fn take(&mut self, can: &mut Channel, id: TransmitId, wait: embassy_time::Duration, done: impl Fn(&Self) -> bool) {
        let start = embassy_time::Instant::now();
        while start.elapsed() < wait && !done(self) {
            while let Ok(Some(event)) = ReceiveEvents::<Frame>::try_receive_event(can) {
                self.note(&event, id);
            }
        }
    }
}

fn check(log: &mut Log, failures: &mut u32, what: &str, good: bool) {
    if good {
        let _ = writeln!(log, "ok: {what}");
    } else {
        *failures += 1;
        let _ = writeln!(log, "FAILED: {what}");
    }
}

/// Sends a frame nobody acknowledges for a while, then aborts it: what came,
/// and the bus errors counted meanwhile.
fn unacknowledged(can: &mut Channel, id: u16) -> (Seen, u64) {
    let before = can.statistics().map_or(0, |s| s.bus_errors.unwrap_or(0));
    let frame = Frame::Can(CanFrame::new(CanId::new_standard(id).unwrap(), &[0x5A; 4]).unwrap());
    let mut seen = Seen::default();
    let Ok(tx) = ConfirmedTransmit::<Frame>::try_transmit(can, &frame) else { return (seen, 0) };
    seen.take(can, tx, embassy_time::Duration::from_millis(200), |_| false);
    let _ = ConfirmedTransmit::<Frame>::abort(can, tx);
    seen.take(can, tx, embassy_time::Duration::from_millis(100), |seen| seen.outcome.is_some());
    let after = can.statistics().map_or(0, |s| s.bus_errors.unwrap_or(0));
    (seen, after - before)
}

#[entry]
fn main() -> ! {
    let p = pic32cm_sg00_curiosity_pro::init();
    let led = Output::new(p.PA20, Level::High);
    let mut log = Log(Uart::new_blocking(p.SERCOM4, p.PD19, p.PD20, uart::Config::default()).unwrap());
    let kernel_hz = pic32c_hal::clocks::generator_hz(GEN_CAN).unwrap_or(0);
    let _ = writeln!(log, "\npic32cm-sg00-curiosity-pro can_events: CAN0 at 250 kbit/s, nobody acknowledging");
    let nominal = BitTiming::solve_nominal(kernel_hz, 250_000, SamplePoint::from_per_mille(875)).unwrap();
    let config = Config::new(nominal).with_mode(Mode::Normal).with_generator(GEN_CAN);
    let mut can = match Can::new(p.CAN0, Irqs, p.PA11, p.PA10, RAM.take(), &STATE, config).and_then(|mut can| can.start().map(|()| can)) {
        Ok(can) => can,
        Err(e) => {
            let _ = writeln!(log, "Can::new: {e:?}");
            halt(&mut log, 1, led);
        }
    };
    let start = embassy_time::Instant::now();
    while !can.is_synchronized() && start.elapsed() < embassy_time::Duration::from_millis(100) {}
    let mut failures = 0;

    let (seen, counted) = unacknowledged(&mut can, 0x7E3);
    let _ = writeln!(log, "1. {seen:?}; {counted} bus errors counted");
    check(&mut log, &mut failures, "   the warning set and error passive, not bus-off", seen.warning == Some(true) && seen.passive && !seen.bus_off);
    check(&mut log, &mut failures, "   no bus error reported, but counted", seen.bus_errors == 0 && counted > 0);
    check(&mut log, &mut failures, "   the frame aborted", matches!(seen.outcome, Some(Outcome::Aborted(_))));

    if let Err(e) = can.reconfigure(config.with_bus_errors(true)).and_then(|()| can.start()) {
        let _ = writeln!(log, "reconfigure: {e:?}");
        halt(&mut log, failures + 1, led);
    }
    let (seen, counted) = unacknowledged(&mut can, 0x7E4);
    let _ = writeln!(log, "2. {seen:?}; {counted} bus errors counted");
    check(
        &mut log,
        &mut failures,
        "   acknowledgement errors, as many reported as counted",
        seen.bus_errors > 0 && seen.unacknowledged == seen.bus_errors && seen.bus_errors == counted,
    );
    check(&mut log, &mut failures, "   the frame aborted", matches!(seen.outcome, Some(Outcome::Aborted(_))));

    if failures == 0 {
        let _ = writeln!(log, "can_events: all passed");
    } else {
        let _ = writeln!(log, "can_events: {failures} failures");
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
