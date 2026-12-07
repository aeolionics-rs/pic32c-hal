// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! pic32c-hal's `can` error events on CAN1 (PB23 TX, PB24 RX, through the
//! board's second ATA6561, U702, to J705) with no other node on it: a frame
//! sent in normal mode is never acknowledged. CAN0 and J704 are left alone,
//! so J704 can stay on a bus.
//!
//! 1. Bus errors not reported: the frame retries, each attempt an
//!    acknowledgement error. The state rises to the warning level
//!    ([`BusState::ErrorWarning`]) and then error passive, where a missing
//!    acknowledgement no longer raises the counter, so it stays there; no bus
//!    error is reported, but they are counted. Then the frame is aborted.
//! 2. The same reconfigured to report bus errors ([`Event::BusError`]):
//!    acknowledgement errors, as many reported as counted.
//!
//! For J705 with nothing on it: on a bus with other nodes the frame is
//! acknowledged, and the checks fail. Results go out over the virtual COM
//! port; LED0 blinks slowly when all passed, fast on a failure.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::time::Duration;

use can_hal::{BusErrorKind, BusState, CanFrame, CanId, ConfirmedTransmit, Event, Frame, Outcome, ReceiveEvents, SamplePoint, Statistics, TransmitId};
use can0::CycleClock;
use cortex_m_rt::entry;
use panic_halt as _;
use pic32ck_curiosity_ultra::pic32c_hal::can::{BitTiming, Can, ClassicMessageRam, Config, InterruptHandler, Mode, State};
use pic32ck_curiosity_ultra::pic32c_hal::gpio::{Level, Output};
use pic32ck_curiosity_ultra::pic32c_hal::{bind_interrupts, peripherals};
use pic32ck_curiosity_ultra::time;
use pic32ck_curiosity_ultra::uart::Uart;
use pic32ck_curiosity_ultra::{clocks, crumb};
use static_cell::ConstStaticCell;
#[path = "common/can0.rs"]
#[allow(dead_code, reason = "shared by several examples; each uses some of it")]
mod can0;

pic32ck_curiosity_ultra::boot!();

bind_interrupts!(struct Irqs {
    CAN1 => InterruptHandler<peripherals::CAN1>;
});

const BITRATE: u32 = 250_000;
const EVENTS: usize = 64;
type Channel = Can<CycleClock, EVENTS>;

static STATE: State<CycleClock, EVENTS> = State::new();
static RAM: ConstStaticCell<ClassicMessageRam> = ConstStaticCell::new(ClassicMessageRam::new());

/// What a phase saw.
#[derive(Default, Debug)]
struct Seen {
    /// Bus errors reported, and how many were acknowledgement errors.
    bus_errors: u64,
    unacknowledged: u64,
    /// The changes of bus state, in order (the first four).
    states: [Option<BusState>; 4],
    changes: usize,
    outcome: Option<Outcome<u64>>,
}

impl Seen {
    fn note(&mut self, event: &Event<Frame, u64>, id: TransmitId) {
        match *event {
            Event::BusError(kind) => {
                self.bus_errors += 1;
                if kind == BusErrorKind::Acknowledgement {
                    self.unacknowledged += 1;
                }
            }
            Event::BusStateChanged(state) => {
                if let Some(slot) = self.states.get_mut(self.changes) {
                    *slot = Some(state);
                }
                self.changes += 1;
            }
            Event::Transmitted { id: done, outcome } if done == id => self.outcome = Some(outcome),
            _ => {}
        }
    }

    /// Takes in the events for `wait` (µs), or until `done` says so.
    fn take(&mut self, can: &mut Channel, id: TransmitId, wait: u64, done: impl Fn(&Self) -> bool) {
        let start = time::micros();
        while time::micros() - start < wait && !done(self) {
            while let Ok(Some(event)) = ReceiveEvents::<Frame>::try_receive_event(can) {
                self.note(&event, id);
            }
        }
    }

    /// Up to the warning level, then error passive, and nothing after.
    fn warning_then_passive(&self) -> bool {
        self.changes == 2 && self.states[..2] == [Some(BusState::ErrorWarning), Some(BusState::ErrorPassive)]
    }
}

fn check(log: &mut Uart, failures: &mut u32, what: &str, good: bool) {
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
    seen.take(can, tx, 200_000, |_| false);
    let _ = ConfirmedTransmit::<Frame>::abort(can, tx);
    seen.take(can, tx, 100_000, |seen| seen.outcome.is_some());
    let after = can.statistics().map_or(0, |s| s.bus_errors.unwrap_or(0));
    (seen, after - before)
}

#[entry]
fn main() -> ! {
    crumb(0, 0x10DB_0002);
    let peripherals = pic32ck_curiosity_ultra::init();
    let led = Output::new(peripherals.PD20, Level::High);
    time::init(cortex_m::Peripherals::take().unwrap());
    let mut log = Uart::init(peripherals.SERCOM5, peripherals.PA24, peripherals.PA25);
    let _ = writeln!(log, "\npic32ck-curiosity-ultra can_events: CAN1 at {BITRATE} bit/s, nobody acknowledging");
    let kernel_hz = pic32ck_curiosity_ultra::pic32c_hal::clocks::generator_hz(clocks::GEN_CAN).unwrap_or(0);
    let nominal = BitTiming::solve_nominal(kernel_hz, BITRATE, SamplePoint::from_per_mille(875)).unwrap();
    let config = Config::new(nominal).with_mode(Mode::Normal).with_generator(clocks::GEN_CAN);
    let mut can = match Can::new(peripherals.CAN1, Irqs, peripherals.PB23, peripherals.PB24, RAM.take(), &STATE, config).and_then(|mut can| can.start().map(|()| can)) {
        Ok(can) => can,
        Err(e) => {
            let _ = writeln!(log, "Can::new: {e:?}");
            halt(&mut log, 1, led);
        }
    };
    let start = time::micros();
    while !can.is_synchronized() && time::micros() - start < 100_000 {}
    let mut failures = 0;

    let (seen, counted) = unacknowledged(&mut can, 0x7E3);
    let _ = writeln!(log, "1. {seen:?}; {counted} bus errors counted");
    check(&mut log, &mut failures, "   the warning level, then error passive, not bus-off", seen.warning_then_passive());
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
fn halt(log: &mut Uart, failures: u32, mut led: Output<'static>) -> ! {
    log.flush();
    crumb(1, failures);
    let period = if failures == 0 { 500 } else { 100 };
    loop {
        led.toggle();
        time::delay(Duration::from_millis(period));
    }
}
