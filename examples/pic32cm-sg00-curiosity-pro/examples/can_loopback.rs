// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! pic32c-hal's `can` on the SG00's CAN0, in internal loopback (`M_CAN`
//! TEST.LBCK with CCCR.MON): the TX pin (PA11) stays recessive, so nothing
//! reaches the board's ATA6561 or a bus on it. An FD channel at 500 kbit/s
//! with a 2 Mbit/s data phase from the 40 MHz kernel clock (generator 2):
//! every kind of classic frame (standard and extended IDs, data and remote,
//! DLC 0 to 15) and every FD frame length, with and without bit-rate
//! switching, must come back both received unchanged and reported sent.
//! Then acceptance filters: one standard identifier, a masked range of
//! extended ones (FD frames too), too many filters refused, cleared, lists
//! empty or longer than the RAM refused, and shorter lists from the
//! configuration (one standard, two extended), both kinds still filtered.
//! Last, the async wait (`AsyncReceiveEvents`), polled with a waker of its own
//! that counts the interrupt's wakes: with nothing queued it is pending and
//! nothing wakes it; after a frame, the interrupt wakes it once the frame is
//! done, and it leaves the frame heard back and its report to take.
//!
//! The CK board's `can_loopback`, cut down. Results go out over the virtual
//! COM port; LED0 blinks slowly when all passed, fast on a failure.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::future::Future;
use core::pin::pin;
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::{Context, RawWaker, RawWakerVTable, Waker};
use core::time::Duration;

use can_hal::{AsyncReceiveEvents, BusState, BusStatus, CanFdFrame, CanFrame, CanId, ConfirmedTransmit, Event, Filter, Filterable, Frame, Outcome, ReceiveEvents, SamplePoint};
use cortex_m_rt::entry;
use panic_halt as _;
use pic32c_hal::can::{BitTiming, Can, Config, EXTENDED_FILTERS, Error, FdMessageRam, InterruptHandler, Mode, STANDARD_FILTERS, State};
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
static RAM: ConstStaticCell<FdMessageRam> = ConstStaticCell::new(FdMessageRam::new());

const TIMEOUT: Duration = Duration::from_millis(100);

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

#[entry]
fn main() -> ! {
    let p = pic32cm_sg00_curiosity_pro::init();
    let led = Output::new(p.PA20, Level::High);
    let mut log = Log(Uart::new_blocking(p.SERCOM4, p.PD19, p.PD20, uart::Config::default()).unwrap());
    let kernel_hz = pic32c_hal::clocks::generator_hz(GEN_CAN).unwrap_or(0);
    let _ = writeln!(log, "\npic32cm-sg00-curiosity-pro can_loopback: CPU {} Hz, CAN kernel {kernel_hz} Hz", pic32c_hal::clocks::generator_hz(0).unwrap_or(0));
    let nominal = BitTiming::solve_nominal(kernel_hz, 500_000, SamplePoint::from_per_mille(875)).unwrap();
    let data = BitTiming::solve_data(kernel_hz, 2_000_000, SamplePoint::from_per_mille(800)).unwrap();
    let _ = writeln!(log, "nominal {nominal:?}: {} bit/s; data {data:?}: {} bit/s", nominal.bitrate(kernel_hz), data.bitrate(kernel_hz));
    let config = Config::new(nominal).with_data(data).with_mode(Mode::SilentLoopback).with_generator(GEN_CAN);
    let mut can = match Can::new(p.CAN0, Irqs, p.PA11, p.PA10, RAM.take(), &STATE, config).and_then(|mut can| can.start().map(|()| can)) {
        Ok(can) => can,
        Err(e) => {
            let _ = writeln!(log, "Can::new: {e:?}");
            halt(&mut log, 1, led);
        }
    };
    let _ = writeln!(log, "CREL {:#010x}", can.core_release());
    let start = embassy_time::Instant::now();
    while !can.is_synchronized() && start.elapsed() < embassy_time::Duration::from_millis(100) {}
    let _ = writeln!(log, "synchronised {}", can.is_synchronized());

    let mut failures = every_classic_frame(&mut can, &mut log);
    failures += every_fd_frame(&mut can, &mut log);
    let _ = writeln!(log, "bus state {:?}, counters {:?}", can.bus_state(), can.error_counters());
    if can.bus_state() != Ok(BusState::ErrorActive) {
        let _ = writeln!(log, "not error active");
        failures += 1;
    }
    failures += filters(&mut can, &mut log, config);
    failures += wait_then_take(&mut can, &mut log);
    if failures == 0 {
        let _ = writeln!(log, "can_loopback: all passed");
    } else {
        let _ = writeln!(log, "can_loopback: {failures} failures");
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

fn ids() -> [CanId; 2] {
    [CanId::new_standard(0x123).unwrap(), CanId::new_extended(0x1234_5678).unwrap()]
}

/// Sends `frame`, which must come back received unchanged and reported sent.
fn round_trip(can: &mut Channel, log: &mut Log, frame: &Frame) -> u32 {
    let tx = match ConfirmedTransmit::<Frame>::try_transmit(can, frame) {
        Ok(tx) => tx,
        Err(e) => {
            let _ = writeln!(log, "{frame:?}: transmit {e:?}");
            return 1;
        }
    };
    let (mut received, mut sent) = (false, false);
    while !(received && sent) {
        match can.receive_event_timeout(TIMEOUT).ok().flatten() {
            Some(Event::Received(r)) if r.frame() == frame => received = true,
            Some(Event::Transmitted { id, outcome: Outcome::Sent(_) }) if id == tx => sent = true,
            other => {
                let _ = writeln!(log, "{frame:?}: unexpected {other:?}");
                return 1;
            }
        }
    }
    0
}

/// How often [`waker`]'s waker was woken.
static WAKES: AtomicU32 = AtomicU32::new(0);

/// A waker that counts its wakes, for polling the wait without an executor.
fn waker() -> Waker {
    const VTABLE: RawWakerVTable = RawWakerVTable::new(|_| RawWaker::new(core::ptr::null(), &VTABLE), wake, wake, |_| {});
    fn wake(_: *const ()) {
        WAKES.fetch_add(1, Ordering::SeqCst);
    }
    // SAFETY: the vtable's functions touch nothing the pointer points to.
    unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) }
}

/// Whether the waker is woken more than `seen` times within `within`.
fn woken_after(seen: u32, within: embassy_time::Duration) -> bool {
    let start = embassy_time::Instant::now();
    while start.elapsed() < within {
        if WAKES.load(Ordering::SeqCst) > seen {
            return true;
        }
    }
    false
}

/// The async wait: pending with nothing queued, and nothing wakes it; after a
/// frame, woken by the interrupt (unless the frame was done before the first
/// poll), then ready, with the frame heard back and its report left to take.
fn wait_then_take(can: &mut Channel, log: &mut Log) -> u32 {
    let waker = waker();
    let mut cx = Context::from_waker(&waker);
    let quiet = {
        let seen = WAKES.load(Ordering::SeqCst);
        let mut wait = pin!(can.wait_event());
        wait.as_mut().poll(&mut cx).is_pending() && !woken_after(seen, embassy_time::Duration::from_millis(50))
    };
    let frame = Frame::Can(CanFrame::new(ids()[0], &[0x5A]).unwrap());
    let Ok(tx) = ConfirmedTransmit::<Frame>::try_transmit(can, &frame) else {
        let _ = writeln!(log, "wait: transmit refused");
        return 1;
    };
    let (pending, woken, ready) = {
        let seen = WAKES.load(Ordering::SeqCst);
        let mut wait = pin!(can.wait_event());
        let pending = wait.as_mut().poll(&mut cx).is_pending();
        let woken = pending && woken_after(seen, embassy_time::Duration::from_millis(50));
        (pending, woken, wait.as_mut().poll(&mut cx).is_ready())
    };
    let (mut received, mut sent) = (false, false);
    while let Ok(Some(event)) = can.try_receive_event() {
        match event {
            Event::Received(r) if r.frame() == &frame => received = true,
            Event::Transmitted { id, outcome: Outcome::Sent(_) } if id == tx => sent = true,
            _ => {}
        }
    }
    let _ = writeln!(log, "wait: quiet {quiet}; after a frame pending {pending}, woken {woken}, ready {ready}, received {received}, sent {sent}");
    u32::from(!(quiet && (woken || !pending) && ready && received && sent))
}

fn every_classic_frame(can: &mut Channel, log: &mut Log) -> u32 {
    let data = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];
    let (mut frames, mut failures) = (0, 0);
    for id in ids() {
        for dlc in 0..=15 {
            for frame in [CanFrame::new_with_dlc(id, &data[..dlc.min(8)], dlc).unwrap(), CanFrame::new_remote(id, dlc).unwrap()] {
                frames += 1;
                failures += round_trip(can, log, &Frame::Can(frame));
            }
        }
    }
    let _ = writeln!(log, "every classic frame: {frames} frames, {failures} failures");
    failures
}

fn every_fd_frame(can: &mut Channel, log: &mut Log) -> u32 {
    let mut data = [0u8; 64];
    for (i, byte) in (0u8..).zip(data.iter_mut()) {
        *byte = i.wrapping_mul(37) ^ 0x5A;
    }
    let (mut frames, mut failures) = (0, 0);
    for id in ids() {
        for len in [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64] {
            for (brs, esi) in [(false, false), (true, false), (false, true), (true, true)] {
                frames += 1;
                failures += round_trip(can, log, &Frame::Fd(CanFdFrame::new(id, &data[..len], brs, esi).unwrap()));
            }
        }
    }
    let _ = writeln!(log, "every FD frame: {frames} frames, {failures} failures");
    failures
}

/// Sends `frame`: it must be reported sent, and come back received if and
/// only if `passes`.
fn filtered(can: &mut Channel, log: &mut Log, frame: &Frame, passes: bool) -> u32 {
    let tx = match ConfirmedTransmit::<Frame>::try_transmit(can, frame) {
        Ok(tx) => tx,
        Err(e) => {
            let _ = writeln!(log, "{frame:?}: transmit {e:?}");
            return 1;
        }
    };
    let (mut received, mut sent) = (false, false);
    while !sent || (passes && !received) {
        match can.receive_event_timeout(TIMEOUT).ok().flatten() {
            Some(Event::Received(r)) if r.frame() == frame && passes => received = true,
            Some(Event::Transmitted { id, outcome: Outcome::Sent(_) }) if id == tx => sent = true,
            other => {
                let _ = writeln!(log, "{frame:?} (should pass: {passes}): sent {sent}, received {received}, then {other:?}");
                return 1;
            }
        }
    }
    if !passes && let Ok(Some(other)) = can.receive_event_timeout(Duration::from_millis(5)) {
        let _ = writeln!(log, "{frame:?} should be filtered out, then {other:?}");
        return 1;
    }
    0
}

/// Acceptance filters, on the channel `config` sets up.
fn filters(can: &mut Channel, log: &mut Log, config: Config) -> u32 {
    let standard = |id: u16| Frame::Can(CanFrame::new(CanId::new_standard(id).unwrap(), &[1, 2, 3]).unwrap());
    let extended = |id: u32| Frame::Can(CanFrame::new(CanId::new_extended(id).unwrap(), &[4, 5, 6]).unwrap());
    let fd = |id: u32| Frame::Fd(CanFdFrame::new(CanId::new_extended(id).unwrap(), &[7; 24], true, false).unwrap());
    let mut failures = 0;

    // One standard identifier: it passes, its neighbour and extended frames
    // don't.
    let _ = can.set_filters(&[Filter::new(CanId::new_standard(0x123).unwrap(), 0x7FF)]);
    failures += filtered(can, log, &standard(0x123), true);
    failures += filtered(can, log, &standard(0x124), false);
    failures += filtered(can, log, &extended(0x1234_5678), false);

    // A masked range of extended identifiers (the low byte free), FD frames
    // too, and one standard identifier beside it.
    let _ = can.set_filters(&[Filter::new(CanId::new_extended(0x1234_5600).unwrap(), 0x1FFF_FF00), Filter::new(CanId::new_standard(0x700).unwrap(), 0x7FF)]);
    failures += filtered(can, log, &extended(0x1234_5678), true);
    failures += filtered(can, log, &extended(0x1234_5778), false);
    failures += filtered(can, log, &standard(0x700), true);
    failures += filtered(can, log, &standard(0x123), false);
    failures += filtered(can, log, &fd(0x1234_5601), true);
    failures += filtered(can, log, &fd(0x1234_5701), false);

    // Too many standard filters: refused, and everything accepted.
    let too_many = [const { Filter::new(CanId::Standard(0x100), 0x7FF) }; STANDARD_FILTERS + 1];
    let refused = can.set_filters(&too_many);
    if refused != Err(Error::TooManyFilters) {
        let _ = writeln!(log, "{} standard filters: {refused:?}", STANDARD_FILTERS + 1);
        failures += 1;
    }
    failures += filtered(can, log, &standard(0x124), true);
    failures += filtered(can, log, &extended(0x1234_5778), true);

    // An empty list, or one longer than the RAM holds: refused, the channel
    // as it was.
    for lists in [(0, 2), (2, 0), (STANDARD_FILTERS + 1, 1), (1, EXTENDED_FILTERS + 1)] {
        let refused = can.reconfigure(config.with_filter_lists(lists.0, lists.1));
        if refused != Err(Error::FilterListsOutOfRange) {
            let _ = writeln!(log, "lists {lists:?}: {refused:?}");
            failures += 1;
        }
    }

    // Shorter lists from the configuration: one standard, two extended.
    // Both kinds are filtered: with extended filters only, standard frames
    // are all rejected.
    if let Err(e) = can.reconfigure(config.with_filter_lists(1, 2)).and_then(|()| can.start()) {
        let _ = writeln!(log, "filters: lists (1, 2): {e:?}");
        return failures + 1;
    }
    let _ = can.set_filters(&[Filter::new(CanId::new_extended(0x1234_5600).unwrap(), 0x1FFF_FF00)]);
    failures += filtered(can, log, &extended(0x1234_5678), true);
    failures += filtered(can, log, &extended(0x0BAD_CAFE), false);
    failures += filtered(can, log, &standard(0x124), false);
    let two = [Filter::new(CanId::Standard(5), 0x7FF), Filter::new(CanId::Standard(6), 0x7FF)];
    let refused = can.set_filters(&two);
    if refused != Err(Error::TooManyFilters) {
        let _ = writeln!(log, "two standard filters with lists (1, 2): {refused:?}");
        failures += 1;
    }
    // Cleared: everything passes, both kinds.
    let _ = can.clear_filters();
    failures += filtered(can, log, &standard(0x125), true);
    failures += filtered(can, log, &extended(0x0BAD_CAFE), true);
    let _ = writeln!(log, "filters: {failures} failures");
    failures
}
