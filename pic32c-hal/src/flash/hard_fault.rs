// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The SG00's checked read (feature `flash-ecc-hard-fault`): its Cortex-M23
//! can't ignore a bus error, so the driver lets the `HardFault` happen and
//! steps over it.
//!
//! - `pic32c_hal_flash_copy` copies bytes of one flash word with PRIMASK
//!   set. It runs from SRAM (`.data`, which cortex-m-rt copies there at
//!   reset): the M23 doesn't say whether a fault came from a fetch or a
//!   load, and a stacked PC inside a routine whose code isn't in flash can
//!   only be one of its loads. It has one load from flash,
//!   `pic32c_hal_flash_load`.
//! - `HardFault` (the vector's symbol, which cortex-m-rt otherwise points at
//!   its own loop) finds the stacked frame. If the stacked PC is that load,
//!   it moves the PC to the routine's error exit, `pic32c_hal_flash_failed`,
//!   and returns from the exception: the routine returns 1. Anything else
//!   goes on to the application's `pic32c_hal_hard_fault`, with the frame in
//!   `r0` as cortex-m-rt's trampoline passes it.
//!
//! Only standard frames are matched (`EXC_RETURN.DCRS` set): the driver runs
//! in one security state.

#[cfg(target_arch = "arm")]
core::arch::global_asm!(
    // r0: the flash address, r1: where to, r2: how many bytes (at least
    // one). Returns 0, or 1 if a load met an uncorrectable error.
    ".section .data.pic32c_hal_flash_copy, \"awx\", %progbits",
    ".p2align 2",
    ".global pic32c_hal_flash_copy",
    ".type pic32c_hal_flash_copy, %function",
    ".thumb_func",
    "pic32c_hal_flash_copy:",
    "    push {{r4, lr}}",
    "    mrs r4, PRIMASK",
    "    cpsid i",
    "pic32c_hal_flash_load:",
    "    ldrb r3, [r0]",
    "    strb r3, [r1]",
    "    adds r0, r0, #1",
    "    adds r1, r1, #1",
    "    subs r2, r2, #1",
    "    bne pic32c_hal_flash_load",
    "    movs r0, #0",
    "pic32c_hal_flash_done:",
    "    msr PRIMASK, r4",
    "    pop {{r4, pc}}",
    "pic32c_hal_flash_failed:",
    "    movs r0, #1",
    "    b pic32c_hal_flash_done",
    ".size pic32c_hal_flash_copy, . - pic32c_hal_flash_copy",
    //
    // The HardFault vector.
    ".section .text.pic32c_hal_HardFault, \"ax\", %progbits",
    ".p2align 2",
    ".global HardFault",
    ".type HardFault, %function",
    ".thumb_func",
    "HardFault:",
    // The frame: on the process stack if EXC_RETURN.SPSEL, else the main.
    "    mov r1, lr",
    "    movs r2, #4",
    "    tst r1, r2",
    "    bne 0f",
    "    mrs r0, MSP",
    "    b 1f",
    "0:  mrs r0, PSP",
    // A standard frame (EXC_RETURN.DCRS), stacked PC at the load?
    "1:  movs r2, #0x20",
    "    tst r1, r2",
    "    beq 2f",
    "    ldr r1, [r0, #24]",
    "    movs r3, #1",
    "    ldr r2, =pic32c_hal_flash_load",
    "    bics r2, r3",
    "    cmp r1, r2",
    "    bne 2f",
    "    ldr r2, =pic32c_hal_flash_failed",
    "    bics r2, r3",
    "    str r2, [r0, #24]",
    "    bx lr",
    // Not the driver's: the application's handler, which doesn't return.
    "2:  ldr r1, =pic32c_hal_hard_fault",
    "    bx r1",
    ".ltorg",
    ".size HardFault, . - HardFault",
);

#[cfg(target_arch = "arm")]
unsafe extern "C" {
    fn pic32c_hal_flash_copy(from: *const u8, to: *mut u8, length: usize) -> u32;
}

/// Reads bytes of one flash word at `offset` through the SRAM routine.
/// Returns whether they read without an uncorrectable error.
#[cfg(target_arch = "arm")]
pub(super) fn read_word(offset: u32, bytes: &mut [u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let from = (super::PFM_BASE + offset) as *const u8;
    // SAFETY: `from` and `bytes.len()` stay inside PFM (checked by the
    // caller) and `bytes` is ours to write; the routine touches nothing
    // else but r0-r4, the stack and PRIMASK, which it puts back.
    unsafe { pic32c_hal_flash_copy(from, bytes.as_mut_ptr(), bytes.len()) == 0 }
}

/// Host builds (the unit tests) never read flash.
#[cfg(not(target_arch = "arm"))]
pub(super) fn read_word(offset: u32, bytes: &mut [u8]) -> bool {
    super::read_into(offset, bytes);
    true
}
