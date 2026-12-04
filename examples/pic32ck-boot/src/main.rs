// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! pic32c-boot's reference bootloader for the PIC32CK Curiosity Ultra (spike), in boot flash.
//!
//! Out of reset the panels aren't swapped (`PFSWAP` is volatile, 0), so program flash panel 1
//! is at `0x0C00_0000` and panel 2 at `0x0C10_0000`. The bootloader:
//!
//! 1. checks the image at the start of each panel ([`pic32c_boot::image::check`]);
//! 2. after a software reset, takes the application's request from the mailbox
//!    ([`pic32c_boot::mailbox`], SRAM's top 64 bytes), which may not have been written, and
//!    empties the mailbox (after any reset, so it's always written once the bootloader has run);
//! 3. opens the boot state ([`pic32c_boot::store`]) on the top two pages of BFM's Upper Boot
//!    region, in the other panel from the one it runs from, so writing there stalls nothing it
//!    runs;
//! 4. asks [`Policy::decide`] which image to run, from the state, the images, the reset cause
//!    and the request, and keeps the state it gives (if the write fails, it boots what the state
//!    before allows instead, never an unrecorded trial);
//! 5. write-protects all of BFM but the state's two pages, both regions, and locks the protection
//!    until the next reset, so the application can't change the bootloader;
//! 6. leaves the application a report in the mailbox: the image booted, whether it's on trial,
//!    and the confirmed image to go back to;
//! 7. maps the chosen panel first (`PFSWAP`), from boot flash with no access to either panel
//!    meanwhile, as the data sheet requires (DS60001795, 31.2.17.4);
//! 8. jumps to it through its vector table at `0x0C00_0000`.
//!
//! It also exports, at the end of its region (`0x0800_FFE0`), a table with one routine
//! ([`pic32c_boot::api`]): the application calls it to confirm its trial in place, with no
//! restart. The routine runs from here on the application's stack and writes the state with the
//! same code; the bootloader keeps nothing in static memory (memory.x checks), so it touches none
//! of the application's RAM.
//!
//! With nothing to run it waits, for a debugger: recovery comes later. It leaves the clocks as
//! reset left them (the application sets its own) and logs nothing. No signature yet: a spike.

#![no_std]
#![no_main]

use core::ptr::{read_volatile, write_volatile};

use cortex_m_rt::entry;
use flashflip_embedded_storage::Pages;
use panic_halt as _;
use pic32c_boot::api::{self, Api};
use pic32c_boot::mailbox::{self, Message};
use pic32c_boot::store::BootStore;
use pic32c_boot::{Image, ImageId, Policy, ResetCause, image};
use pic32c_hal::flash::{BFM_SIZE, Flash, PAGE_SIZE, PANEL_SIZE, PFM_BASE};
use pic32c_hal::peripherals::FCW;
use pic32c_hal::{ram, wdt};

/// A program flash panel, where it is in the part.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    One,
    Two,
}

impl Panel {
    /// Where the panel is while the panels aren't swapped.
    const fn base(self) -> u32 {
        match self {
            Panel::One => PFM_BASE,
            #[expect(clippy::cast_possible_truncation, reason = "a panel is 1 MiB")]
            Panel::Two => PFM_BASE + PANEL_SIZE as u32,
        }
    }
}

/// The boot state's pages: the top two of BFM's Upper Boot region (pages 14 and 15), offsets
/// from the start of BFM.
#[expect(clippy::cast_possible_truncation, reason = "inside the 128 KiB of BFM")]
const STATE_PAGES: [u32; 2] = [(BFM_SIZE - 2 * PAGE_SIZE) as u32, (BFM_SIZE - PAGE_SIZE) as u32];
/// Their bits in UBWP.
const STATE_PROTECTION: u16 = 0b11 << 14;

/// The mailbox: SRAM's top 64 bytes, left out of RAM in memory.x.
const MAILBOX: *mut u32 = mailbox::at_top_of(0x2008_0000) as *mut u32;

/// The bootloader's policy: no version refused yet, three starts for a trial.
const POLICY: Policy = Policy { min_version: 1, max_starts: 3 };

/// FCW's STATUS, KEY and SWAP (DS60001795, 31.2.23).
const STATUS: *const u32 = 0x4400_4018 as *const u32;
const KEY: *mut u32 = 0x4400_401C as *mut u32;
const SWAP: *mut u32 = 0x4400_4048 as *mut u32;
const STATUS_BUSY: u32 = 1;
/// The unlock code with SWAPKEY.
const SWAPKEY: u32 = 0x91C3_2C02;
const PFSWAP: u32 = 1 << 8;

// SRAM has ECC and starts random, so it's zeroed up to the stack before anything reads it, as
// the board crate's `boot!` does for its programs.
core::arch::global_asm!(
    ".section .text.__pre_init, \"ax\"",
    ".global __pre_init",
    ".type __pre_init, %function",
    ".thumb_func",
    "__pre_init:",
    "    ldr r0, =0x20000000",
    "    mov r1, sp",
    "    movs r2, #0",
    "1:  cmp r0, r1",
    "    bhs 2f",
    "    str r2, [r0]",
    "    adds r0, #4",
    "    b 1b",
    "2:  bx lr",
    ".ltorg",
);

#[entry]
fn main() -> ! {
    // The images, panel 1's first.
    let mut images = [Image {
        id: ImageId([0; 16]),
        version: 0,
        at: Panel::One,
    }; 2];
    let mut found = 0;
    for panel in [Panel::One, Panel::Two] {
        // SAFETY: program flash, mapped and read only here.
        let bytes = unsafe { core::slice::from_raw_parts(panel.base() as *const u8, PANEL_SIZE) };
        if let Some(header) = image::check(bytes) {
            images[found] = Image {
                id: header.id(),
                version: header.version,
                at: panel,
            };
            found += 1;
        }
    }
    let images = &images[..found];

    // The application's request, if it reset the part to ask. The mailbox may never have been
    // written since power-on (a debugger's reset is a software reset too), so it's read as such
    // (`ram::read_without_ecc`), and emptied after any reset.
    let cause = reset_cause();
    let mut words = mailbox::EMPTY;
    // SAFETY: the mailbox, SRAM that nothing else uses.
    unsafe { ram::read_without_ecc(MAILBOX, &mut words) };
    // SAFETY: as above.
    unsafe { mailbox::clear(MAILBOX) };
    let request = match Message::decode(&words) {
        Some(Message::Request(request)) if cause == ResetCause::Software => Some(request),
        _ => None,
    };

    // SAFETY: the only user of the FCW until the jump.
    let mut flash = Flash::new_blocking_boot(unsafe { FCW::steal() });
    // The state's pages writable, the bootloader's still not. A lock left by a reset that
    // didn't clear it only means the state can't be written: decide copes.
    let _ = flash.protect_boot_pages(0xFFFF, !STATE_PROTECTION, false);
    let pages = Pages::new(flash, STATE_PAGES).unwrap_or_else(|_| panic!("state pages"));
    let mut store = BootStore::open(pages);
    let before = store.state();
    let decision = POLICY.decide(cause, request, &before, images);
    let (boot, state) = match store.keep(&decision.state) {
        Ok(()) => (decision.boot, decision.state),
        // A trial whose start isn't recorded could crash and restart forever.
        Err(_) => (decision.unrecorded, before),
    };
    let mut flash = store.into_inner().into_inner();
    // All of BFM but the state's pages protected until the next reset, so the application can't
    // touch the bootloader; the state's stay writable for the confirmation it may call ([`API`]).
    let _ = flash.protect_boot_pages(0xFFFF, !STATE_PROTECTION, true);

    match boot {
        Some(image) => {
            let report = Message::Report(POLICY.report(image, &state, images));
            // SAFETY: the mailbox, which the application reads at start.
            unsafe { mailbox::write(MAILBOX, &report) };
            swap(image.at == Panel::Two);
            // SAFETY: the chosen image's vector table is at the start of program flash now, and
            // it checked whole.
            unsafe { cortex_m::asm::bootload(PFM_BASE as *const u32) }
        }
        None => loop {
            cortex_m::asm::wfi();
        },
    }
}

/// The routines the application may call, at the end of the bootloader's region.
#[unsafe(link_section = ".boot_api")]
#[used]
static API: Api = Api {
    magic: api::MAGIC,
    version: api::VERSION,
    confirm,
};

/// [`Api::confirm`]: confirms the running image's trial, called by the application while it holds
/// the flash controller. It runs on the application's stack, with nothing static.
unsafe extern "C" fn confirm(id: *const [u8; 16]) -> u32 {
    // SAFETY: a whole id, as the table's contract says.
    let id = ImageId(unsafe { *id });
    // SAFETY: the caller holds the flash controller for the call.
    let flash = Flash::new_blocking_boot(unsafe { FCW::steal() });
    let Ok(pages) = Pages::new(flash, STATE_PAGES) else {
        return api::Confirmed::Failed as u32;
    };
    api::confirm(&mut BootStore::open(pages), id) as u32
}

/// Why the part reset, as the policy takes it.
fn reset_cause() -> ResetCause {
    let cause = wdt::ResetCause::read();
    if cause.power_on() {
        ResetCause::PowerOn
    } else if cause.brown_out() {
        ResetCause::BrownOut
    } else if cause.watchdog() {
        ResetCause::Watchdog
    } else if cause.external() {
        ResetCause::Pin
    } else {
        ResetCause::Software
    }
}

/// Map panel 2 first (`upper`), or panel 1. Runs from boot flash, with the stack in SRAM, so
/// neither panel is accessed while PFSWAP changes.
#[inline(never)]
fn swap(upper: bool) {
    cortex_m::asm::dsb();
    // SAFETY: the FCW's STATUS, KEY and SWAP, as the data sheet sets them; BFSWAP (bit 0) and
    // the locks are written back as they were.
    unsafe {
        while read_volatile(STATUS) & STATUS_BUSY != 0 {}
        write_volatile(KEY, SWAPKEY);
        let swap = read_volatile(SWAP) & !PFSWAP;
        write_volatile(SWAP, if upper { swap | PFSWAP } else { swap });
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}
