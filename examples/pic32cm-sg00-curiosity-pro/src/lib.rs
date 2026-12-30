// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Board support for the PIC32CM SG00 Curiosity Pro (EV53V42A,
//! PIC32CM5112SG00100): [`boot!`], [`init`], which starts pic32c-hal at
//! 72 MHz from the board's 12 MHz crystal, with the time driver on
//! generator 4 (16 MHz), and [`Log`], the bench programs' log on the
//! virtual COM port.
//!
//! - The debugger's virtual COM port: SERCOM4, TX PD19 (pad 0) and RX PD20
//!   (pad 1), function D, I/O set 2.
//! - LED0 PA20 and LED1 PA18, lit low; SW0 PB07 and SW1 PB11, low when
//!   pressed.
//! - CAN0 (PA10 RX, PA11 TX) and CAN1 (PD12 RX, PD13 TX) through ATA6561
//!   transceivers, function H, I/O set 3: with feature `can`, ready to open
//!   (`can0` and `can1`).
//!
//! Flash with pyOCD and Microchip's PIC32CM-SG00_DFP pack, which runs the
//! boot ROM's handshake; the board's on-board debugger must be in CMSIS-DAP
//! mode.
//!
//! With feature `hard-fault`, pic32c-hal is built with
//! `flash-ecc-hard-fault`, so flash reads return an uncorrectable ECC error as
//! `Error::Ecc` and pic32c-hal owns `HardFault`; every other fault goes to this
//! crate's `pic32c_hal_hard_fault`, which reports where it happened on the
//! virtual COM port and stops. Without it, `HardFault` is the program's, or
//! cortex-m-rt's endless loop.

#![no_std]

#[cfg(feature = "can")]
mod can;
#[cfg(feature = "can")]
pub use can::{can0, can1};

pub use pic32c_hal;
pub use pic32c_hal::boot;
pub use pic32c_hal::pac;

use pic32c_hal::clocks::{self, Xosc};
use pic32c_hal::uart::{self, Uart};
use pic32c_hal::{Peri, peripherals};

/// Every `HardFault` but the flash driver's own (pic32c-hal's
/// `flash-ecc-hard-fault`): reports the stacked PC, LR and xPSR on the
/// virtual COM port (taking SERCOM4 over from any [`Log`]) and stops.
#[cfg(feature = "hard-fault")]
#[unsafe(no_mangle)]
unsafe extern "C" fn pic32c_hal_hard_fault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    use core::fmt::Write;
    // SAFETY: nothing else runs from here on, so the log's SERCOM and pins
    // are this handler's.
    let (sercom, tx, rx) = unsafe { (peripherals::SERCOM4::steal(), peripherals::PD19::steal(), peripherals::PD20::steal()) };
    let mut log = Log::init(sercom, tx, rx);
    let _ = writeln!(log, "\nHardFault: PC {:#010x} LR {:#010x} xPSR {:#010x}", frame.pc(), frame.lr(), frame.xpsr());
    log.flush();
    #[expect(clippy::empty_loop, reason = "stopped for the debugger, as cortex-m-rt's HardFault_")]
    loop {}
}

/// The CPU's rate after [`init`].
pub const CPU_HZ: u32 = 72_000_000;
/// The CAN controllers' kernel clock's generator (40 MHz).
pub const GEN_CAN: usize = 2;
/// The generator the SERCOMs take by default (48 MHz).
pub const GEN_48: usize = 3;
/// The time driver's generator (16 MHz).
pub const GEN_TIMER: usize = 4;

/// pic32c-hal's configuration for the board: the 12 MHz crystal through
/// PLL0 ([`clocks::Config::pll_from_xosc`]: 72 MHz CPU, 40 MHz on
/// generator 2 for CAN, 48 MHz on 3, 16 MHz on 4), embassy-time on
/// generator 4.
#[must_use]
pub fn config() -> pic32c_hal::Config {
    let mut config = pic32c_hal::Config::new(clocks::Config::pll_from_xosc(Xosc::Crystal(12_000_000)));
    config.time = pic32c_hal::time::Config::new(GEN_TIMER);
    config
}

/// Starts pic32c-hal with [`config`] and returns the peripherals. Call it
/// first.
///
/// # Panics
///
/// If the clocks don't come up at 72 MHz.
#[must_use]
pub fn init() -> pic32c_hal::Peripherals {
    let peripherals = pic32c_hal::init(config());
    assert_eq!(clocks::generator_hz(0), Some(CPU_HZ), "the CPU's clock");
    peripherals
}

/// The virtual COM port as a blocking log (115,200 baud), `\n` sent as
/// `\r\n`.
pub struct Log(uart::Log<'static>);

impl Log {
    /// The log on SERCOM4, TX PD19 and RX PD20.
    ///
    /// # Panics
    ///
    /// If the SERCOM's generator (3, 48 MHz after [`init`]) can't give
    /// 115,200 baud.
    #[must_use]
    pub fn init(sercom: Peri<'static, peripherals::SERCOM4>, tx: Peri<'static, peripherals::PD19>, rx: Peri<'static, peripherals::PD20>) -> Self {
        Self(uart::Log::new(Uart::new_blocking(sercom, tx, rx, uart::Config::default()).expect("115,200 baud from 48 MHz")))
    }

    /// Waits until everything written has gone out.
    pub fn flush(&mut self) {
        self.0.flush();
    }
}

impl core::fmt::Write for Log {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.write_str(s)
    }
}

/// Microseconds since the time driver started.
#[must_use]
pub fn micros() -> u64 {
    embassy_time::Instant::now().as_micros()
}
