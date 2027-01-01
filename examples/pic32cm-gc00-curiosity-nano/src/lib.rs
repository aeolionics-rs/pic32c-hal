// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Board support for the PIC32CM GC00 Curiosity Nano + Touch (EV23Z30A,
//! PIC32CM5112GC00048; user guide DS50004123): [`boot!`], [`init`], which
//! starts pic32c-hal at 72 MHz from the DFLL48M, with the time driver on
//! generator 4 (16 MHz), and [`Log`], the bench programs' log on the virtual
//! COM port.
//!
//! - The board has no main crystal, so every clock follows the DFLL48M, open
//!   loop ([`clocks::Config::pll_from_dfll48m`]): good enough for the virtual
//!   COM port, not for USB, nor for CAN with other nodes.
//! - The debugger's virtual COM port: SERCOM2, TX PC04 (pad 0) and RX PD06
//!   (pad 1), function D, I/O set 1.
//! - LED0 PD07, lit high; SW0 PC03, low when pressed, with a pull-up on the
//!   board.
//! - The 32.768 kHz crystal Y100 on PB01 and PB02, for the RTC.
//! - The target USB-C connector can't work with an ordinary cable: the
//!   board (revision 1) crosses the pair, the connector's D+ to PD02, the
//!   chip's D-, and its D- to PD03, the chip's D+ (the user guide's
//!   schematic, sheet 2). A host sees a low-speed device and can't address
//!   it. The chip's pins are fixed, so software can't undo it.
//! - The NMI pin, PD00, isn't 5 V tolerant, though the data sheet says so
//!   (erratum 2.4.2, DS80001195A).
//!
//! Microchip's PIC32CM-GC00_DFP 1.0.27 pack has no flash algorithms for
//! pyOCD; the SG00's pack's work (see the README).
//!
//! With feature `hard-fault`, pic32c-hal is built with
//! `flash-ecc-hard-fault`, so flash reads return an uncorrectable ECC error as
//! `Error::Ecc` and pic32c-hal owns `HardFault`; every other fault goes to this
//! crate's `pic32c_hal_hard_fault`, which reports where it happened on the
//! virtual COM port and stops. Without it, `HardFault` is the program's, or
//! cortex-m-rt's endless loop.

#![no_std]

pub use pic32c_hal;
pub use pic32c_hal::boot;
pub use pic32c_hal::pac;

use pic32c_hal::clocks;
use pic32c_hal::uart::{self, Uart};
use pic32c_hal::{Peri, peripherals};

/// Every `HardFault` but the flash driver's own (pic32c-hal's
/// `flash-ecc-hard-fault`): reports the stacked PC, LR and xPSR on the
/// virtual COM port (taking SERCOM2 over from any [`Log`]) and stops.
#[cfg(feature = "hard-fault")]
#[unsafe(no_mangle)]
unsafe extern "C" fn pic32c_hal_hard_fault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    use core::fmt::Write;
    // SAFETY: nothing else runs from here on, so the log's SERCOM and pins
    // are this handler's.
    let (sercom, tx, rx) = unsafe { (peripherals::SERCOM2::steal(), peripherals::PC04::steal(), peripherals::PD06::steal()) };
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

/// pic32c-hal's configuration for the board: the DFLL48M through
/// PLL0 ([`clocks::Config::pll_from_dfll48m`]: 72 MHz CPU, 40 MHz on
/// generator 2 for CAN, 48 MHz on 3, 16 MHz on 4), embassy-time on
/// generator 4.
#[must_use]
pub fn config() -> pic32c_hal::Config {
    let mut config = pic32c_hal::Config::new(clocks::Config::pll_from_dfll48m());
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
    /// The log on SERCOM2, TX PC04 and RX PD06.
    ///
    /// # Panics
    ///
    /// If the SERCOM's generator (3, 48 MHz after [`init`]) can't give
    /// 115,200 baud.
    #[must_use]
    pub fn init(sercom: Peri<'static, peripherals::SERCOM2>, tx: Peri<'static, peripherals::PC04>, rx: Peri<'static, peripherals::PD06>) -> Self {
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

/// How long the flash programs wait before their first erase. A reset as an
/// erase or write starts can hang this chip until its power is cycled
/// (pic32c-hal's `flash` docs), and pyOCD resets it after a load, by default
/// twice: this keeps those resets clear of the flash.
pub const FLASH_SETTLE: embassy_time::Duration = embassy_time::Duration::from_secs(5);

/// Microseconds since the time driver started.
#[must_use]
pub fn micros() -> u64 {
    embassy_time::Instant::now().as_micros()
}
