// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Resetting the chip from software, clear of any flash operation.
//!
//! A reset during a flash erase or write can leave the word half written or
//! the page half erased. A program that erases or writes flash should reset
//! with [`system_reset`], in its panic and fault handlers too, and not with
//! cortex-m's `SCB::sys_reset`, which doesn't wait. On the PIC32CM SG00 such
//! a reset can also hang the chip: see [the flash driver's
//! docs](crate::flash#possible-erratum-pic32cm-sg00-and-gc00).

/// Waits for a flash erase or write under way to end, with interrupts masked
/// so that none starts another, then resets the chip (`SYSRESETREQ`).
///
/// It may be called from anywhere, an interrupt handler that cut into the
/// flash driver included. The wait is at most one flash operation, about
/// 20 ms for a page erase. A write of several words or rows is left where
/// it is, with the rest unwritten.
///
/// On the PIC32CK it can't keep the HSM from starting a flash operation
/// after the wait.
pub fn system_reset() -> ! {
    cortex_m::interrupt::disable();
    // The store that starts an operation reaches the flash controller before
    // its state is read.
    cortex_m::asm::dsb();
    while !crate::flash::idle() {}
    cortex_m::peripheral::SCB::sys_reset()
}
