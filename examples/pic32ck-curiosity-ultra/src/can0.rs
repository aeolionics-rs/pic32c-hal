// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! CAN0 with pic32c-hal's `can` (feature `can`): PB16 (TX)
//! and PB17 (RX) to the board's ATA6561 (U701) and J704 (1 CANL, 2 GND,
//! 3 CANH; SW700 switches its split termination); the 80 MHz kernel clock
//! from generator 2.

use can_hal::SamplePoint;
use pic32c_hal::can::{BitTiming, Can, ClassicMessageRam, Config, Error, FdMessageRam, InterruptHandler, Mode, State};
use pic32c_hal::{Peri, bind_interrupts, peripherals};
use static_cell::ConstStaticCell;

use crate::{clocks, time};

bind_interrupts!(struct Irqs {
    CAN0 => InterruptHandler<peripherals::CAN0>;
});

/// The cycle counter as the driver's clock, its instants CPU cycles.
pub struct CycleClock;

impl pic32c_hal::can::Clock for CycleClock {
    type Instant = u64;

    fn now() -> u64 {
        time::cycles()
    }

    fn deadline(timeout: core::time::Duration) -> u64 {
        time::deadline(timeout)
    }

    fn has_passed(deadline: &u64) -> bool {
        time::cycles() >= *deadline
    }
}

/// Events the channel queues.
pub const EVENTS: usize = 64;
/// The channel.
pub type Channel = Can<CycleClock, EVENTS>;

static STATE: State<CycleClock, EVENTS> = State::new();
/// For a classic channel.
static RAM: ConstStaticCell<ClassicMessageRam> = ConstStaticCell::new(ClassicMessageRam::new());
/// For an FD channel.
static FD_RAM: ConstStaticCell<FdMessageRam> = ConstStaticCell::new(FdMessageRam::new());

/// CAN0 at `bitrate`, sampled at 87.5 %, classic frames only (in
/// [`ClassicMessageRam`]), in `mode`, started. Call once, after
/// [`init`](crate::init) and [`time::init`].
///
/// # Errors
///
/// The driver's, if the timing doesn't fit or the controller doesn't start.
pub fn open(can: Peri<'static, peripherals::CAN0>, bitrate: u32, mode: Mode, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>) -> Result<Channel, Error> {
    let (_, config) = config(bitrate, mode)?;
    start(Can::new(can, Irqs, tx, rx, RAM.take(), &STATE, config)?)
}

/// CAN0 as [`open`] but taking FD frames too (in [`FdMessageRam`]), their
/// data phase at `data_bitrate`, sampled at 80 %.
///
/// # Errors
///
/// As [`open`].
pub fn open_fd(can: Peri<'static, peripherals::CAN0>, bitrate: u32, data_bitrate: u32, mode: Mode, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>) -> Result<Channel, Error> {
    let (kernel_hz, config) = config(bitrate, mode)?;
    let data = BitTiming::solve_data(kernel_hz, data_bitrate, SamplePoint::from_per_mille(800))?;
    start(Can::new(can, Irqs, tx, rx, FD_RAM.take(), &STATE, config.with_data(data))?)
}

/// The kernel clock's rate, and the nominal timing for it.
fn config(bitrate: u32, mode: Mode) -> Result<(u32, Config), Error> {
    let kernel_hz = pic32c_hal::clocks::generator_hz(clocks::GEN_CAN).ok_or(Error::NoClock)?;
    let nominal = BitTiming::solve_nominal(kernel_hz, bitrate, SamplePoint::from_per_mille(875))?;
    Ok((kernel_hz, Config::new(nominal).with_mode(mode).with_generator(clocks::GEN_CAN)))
}

fn start(mut can: Channel) -> Result<Channel, Error> {
    can.start()?;
    Ok(can)
}
