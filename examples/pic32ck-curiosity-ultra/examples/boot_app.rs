// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A test image for pic32c-boot's bootloader (`examples/pic32ck-boot`): made into an image
//! with `tools/host/image.py` and loaded into a panel, it reports what the bootloader did and
//! plays an application's part in an update.
//!
//! It reports, over the virtual COM port, its version and ID, which physical panel it runs from
//! (`PFSWAP`), the reset cause, and the bootloader's report from the mailbox
//! ([`pic32c_boot::mailbox`]): the image booted, whether it's on trial, and the confirmed image
//! to go back to. Then, as built:
//!
//! - `BOOT_APP_CONFIRM=yes`: if it's on trial, it confirms itself in place, through the routine
//!   the bootloader exports ([`pic32c_boot::api`]), and carries on running; with a bootloader that
//!   exports none, it asks through the mailbox and resets. Once confirmed, it plays the updater:
//!   after a power-on or a reset by the pin (not after the reset that ended a trial), if the other
//!   panel holds a whole image that isn't the one to go back to, it asks for a trial of it (a
//!   request in the mailbox and a software reset). LED0 blinks slowly.
//! - otherwise: it doesn't confirm, and resets itself after 3 s, as an image that fails would.
//!   LED0 blinks fast meanwhile.
//!
//! `BOOT_APP_VERSION` (1 if not set) is the version given to `image.py`, reported here.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::time::Duration;

use cortex_m_rt::entry;
use panic_halt as _;
use pic32c_boot::api::{Api, Confirmed};
use pic32c_boot::mailbox::{self, Message};
use pic32c_boot::{ImageId, Report, Request, image};
use pic32c_hal::flash::{PANEL_SIZE, PFM_BASE};
use pic32c_hal::gpio::{Level, Output};
use pic32c_hal::{ram, wdt};
use pic32ck_curiosity_ultra::uart::Uart;
use pic32ck_curiosity_ultra::{BOOT_API, MAILBOX, time};

pic32ck_curiosity_ultra::boot!();

/// FCW's SWAP register: PFSWAP is bit 8.
const SWAP: *const u32 = 0x4400_4048 as *const u32;

/// A panel's bytes as mapped now: `0` the one this runs from, `1` the other.
fn mapped(which: usize) -> &'static [u8] {
    // SAFETY: program flash, read only.
    unsafe { core::slice::from_raw_parts((PFM_BASE as usize + which * PANEL_SIZE) as *const u8, PANEL_SIZE) }
}

/// An ID's first bytes, enough to tell images apart.
struct Short(ImageId);

impl core::fmt::Display for Short {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for b in &self.0.0[..4] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// The bootloader's report, if it left one: read as SRAM that may not have been written since
/// power-on, as a program run without the bootloader finds the mailbox.
fn report() -> Option<Report> {
    let mut words = mailbox::EMPTY;
    // SAFETY: the mailbox, SRAM that memory.x leaves out of RAM.
    unsafe { ram::read_without_ecc(MAILBOX as *const u32, &mut words) };
    match Message::decode(&words) {
        Some(Message::Report(report)) => Some(report),
        _ => None,
    }
}

/// Ask the bootloader for `request`: into the mailbox, then a software reset.
fn ask(request: Request) -> ! {
    // SAFETY: the mailbox, which the bootloader reads after a software reset.
    unsafe { mailbox::write(MAILBOX as *mut u32, &Message::Request(request)) };
    time::delay(Duration::from_millis(200));
    cortex_m::peripheral::SCB::sys_reset();
}

#[entry]
fn main() -> ! {
    let report = report();
    let peripherals = pic32ck_curiosity_ultra::init();
    time::init(cortex_m::Peripherals::take().unwrap());
    let mut led = Output::new(peripherals.PD20, Level::High);
    let mut log = Uart::init(peripherals.SERCOM5, peripherals.PA24, peripherals.PA25);
    let confirm = option_env!("BOOT_APP_CONFIRM") == Some("yes");
    let version = option_env!("BOOT_APP_VERSION").unwrap_or("1");

    let own = image::header(mapped(0));
    // SAFETY: a read of FCW's SWAP.
    let panel = if unsafe { core::ptr::read_volatile(SWAP) } & (1 << 8) != 0 { 2 } else { 1 };
    let cause = wdt::ResetCause::read();
    let _ = write!(log, "\nboot_app version {version}, ");
    let _ = match own {
        Some(h) => write!(log, "id {}", Short(h.id())),
        None => write!(log, "no header"),
    };
    let _ = writeln!(log, ", {}confirming; running from panel {panel}; reset cause {:#06x}", if confirm { "" } else { "not " }, cause.0);
    let _ = match report {
        Some(r) => {
            let _ = write!(log, "bootloader: booted {}, ", Short(r.booted));
            let _ = match r.trial {
                Some(starts) => write!(log, "on trial (start {starts})"),
                None => write!(log, "confirmed"),
            };
            match r.previous {
                Some(p) => writeln!(log, ", back to {}", Short(p)),
                None => writeln!(log, ", nothing to go back to"),
            }
        }
        None => writeln!(log, "no report from the bootloader"),
    };

    if !confirm {
        let _ = writeln!(log, "not confirming: resetting in 3 s");
        for _ in 0..30 {
            led.toggle();
            time::delay(Duration::from_millis(100));
        }
        cortex_m::peripheral::SCB::sys_reset();
    }

    if let (Some(own), Some(r)) = (own, report)
        && r.trial.is_some()
    {
        // SAFETY: BFM, readable; the table is the bootloader's if its magic says so.
        if let Some(api) = unsafe { Api::at(BOOT_API) } {
            let started = time::micros();
            // SAFETY: nothing else here uses the flash controller.
            let result = unsafe { api.confirm(own.id()) };
            let _ = writeln!(log, "confirmed {} in place: {result:?}, in {} us", Short(own.id()), time::micros() - started);
            if result == Confirmed::Failed {
                ask(Request::Confirm(own.id()));
            }
        } else {
            let _ = writeln!(log, "confirming {}: no routine from the bootloader, resetting", Short(own.id()));
            ask(Request::Confirm(own.id()));
        }
    }
    // The updater's part, on a fresh start only, so a trial that failed isn't asked for again.
    if (cause.power_on() || cause.external())
        && let Some(other) = image::check(mapped(1))
        && Some(other.id()) != own.map(|h| h.id())
        && Some(other.id()) != report.and_then(|r| r.previous)
    {
        let _ = writeln!(log, "asking for a trial of {} (version {}): resetting", Short(other.id()), other.version);
        ask(Request::Trial(other.id()));
    }
    let _ = writeln!(log, "running");
    loop {
        led.toggle();
        time::delay(Duration::from_millis(500));
    }
}
