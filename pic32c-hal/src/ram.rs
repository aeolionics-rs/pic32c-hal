// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! SRAM and its ECC (the PIC32CK's MCRAMC, DS60001795 chapter 13).
//!
//! Each SRAM word stores 7 ECC bits, always written with it. After power-on both are random, and
//! with ECC checks on (the MCRAMC's `CTRLA.ENABLE`, which the boot ROM copies from a fuse), a
//! read of a word never written since may meet a double error: a bus fault. A program's startup
//! writes SRAM before using it; [`read_without_ecc`] is for words that may or may not have been
//! written since power-on, such as a mailbox between a bootloader and the program it boots.

use core::ptr::{read_volatile, write_volatile};

/// MCRAMC.CTRLA.
const CTRLA: usize = 0x4402_8000;
/// CTRLA.ENABLE: ECC checks on reads.
const ENABLE: u32 = 1 << 1;
/// CTRLA.SWRST, written 0.
const SWRST: u32 = 1 << 0;

/// Copies `to.len()` words of SRAM from `from` with the ECC checks off, so a word never written
/// since power-on reads as whatever bits it holds instead of faulting; the checks are put back as
/// they were. Interrupts are masked meanwhile, so nothing else reads SRAM unchecked.
///
/// The words read aren't corrected either: check what they hold (a CRC, say).
///
/// # Safety
///
/// `from` is SRAM, aligned to 4, with `to.len()` words readable.
pub unsafe fn read_without_ecc(from: *const u32, to: &mut [u32]) {
    critical_section::with(|_| {
        // SAFETY: the MCRAMC's CTRLA, which only this function writes, put back below.
        let ctrla = unsafe { read_volatile(CTRLA as *const u32) } & !SWRST;
        // SAFETY: as above.
        unsafe { write_volatile(CTRLA as *mut u32, ctrla & !ENABLE) };
        cortex_m::asm::dsb();
        for (i, word) in to.iter_mut().enumerate() {
            // SAFETY: inside the words the caller promises.
            *word = unsafe { read_volatile(from.add(i)) };
        }
        cortex_m::asm::dsb();
        // SAFETY: as above.
        unsafe { write_volatile(CTRLA as *mut u32, ctrla) };
        cortex_m::asm::dsb();
    });
}
