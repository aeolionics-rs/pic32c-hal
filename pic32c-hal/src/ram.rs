// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reading SRAM that may not have been written since power-on.
//!
//! On a part whose SRAM has ECC, a word never written since power-on holds random bits and
//! random check bits, and a read with the checks on may meet a double error: a bus fault. Among
//! the PIC32CK parts, only the PIC32CK1012's SRAM has ECC: its Multi-Channel RAM Controller
//! (MCRAMC, DS60001795 chapter 13) "can only be configured by PIC32CK1012 devices", and the
//! `RAM_ECC_EN` fuse (FUCFG9) is "only available on 1012 devices". The PIC32CK1025 and 2051, the
//! parts this crate supports, have no SRAM ECC and no MCRAMC to configure: reading where the
//! MCRAMC's registers would be is itself a bus fault (seen on a PIC32CK2051GC01). So on them a
//! word never written reads as whatever bits it holds, and [`read_without_ecc`] is a plain
//! volatile copy.

use core::ptr::read_volatile;

/// Copies `to.len()` words of SRAM from `from`, which may not have been written since power-on.
/// A word never written reads as whatever bits it holds, never faulting: the PIC32CK parts this
/// crate supports have no SRAM ECC (see the module's documentation).
///
/// The words aren't checked either: check what they hold (a CRC, say).
///
/// # Safety
///
/// `from` is SRAM, aligned to 4, with `to.len()` words readable.
pub unsafe fn read_without_ecc(from: *const u32, to: &mut [u32]) {
    for (i, word) in to.iter_mut().enumerate() {
        // SAFETY: inside the words the caller promises.
        *word = unsafe { read_volatile(from.add(i)) };
    }
}
