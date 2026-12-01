// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A bootloader for Microchip's PIC32C (spike). So far its decision, its state and how it talks
//! to the application:
//!
//! - [`Policy::decide`]: which image to run, and the boot state to keep. It's a pure function of
//!   the state, the images the bootloader found and checked, why the part reset and what the
//!   application asked for, so the part with the rules has no flash, registers or jumps in it.
//! - [`store`]: the boot state in two pages of flash, with flashflip's settings, on any
//!   [`flashflip::PagePair`] (flashflip-embedded-storage's `Pages` puts them on pic32c-hal's
//!   flash), so it too runs on the host, against flash that loses power mid-write or mid-erase.
//! - [`mailbox`]: the application's requests to the bootloader, and the bootloader's report to
//!   the application, in SRAM across a reset.
//! - [`api`]: the routine the bootloader exports for the application to confirm its trial in
//!   place, with no restart.
//! - [`image`]: an image's header, found through its vector table, and the check it's whole.
//!
//! The bootloader around them, which swaps the panels and jumps, is the PIC32CK's reference one
//! in pic32c-hal's `examples/pic32ck-boot`.
//!
//! The scheme, on a part with two program flash panels (the PIC32CK):
//!
//! - The application is always linked to run from the start of program flash. The bootloader
//!   maps the panel it chose there (the PIC32CK's `PFSWAP`, set afresh at every boot), so
//!   updating never copies an image: the updater writes the new one into the other panel, which
//!   the part can do while running from this one.
//! - Only the bootloader's code writes the boot state: the newest confirmed images, the trial and
//!   its starts, the newest failed trials. The application asks for a trial of the image it
//!   wrote, or to go back to another, through the mailbox and a software reset; the bootloader
//!   tells it what it booted the same way. The application confirms its trial by calling a
//!   routine the bootloader exports, with no restart. The bootloader write-protects and locks its
//!   own flash before every jump, leaving only the state's pages writable.
//! - A new image runs on trial. A reset other than a power failure before the application
//!   confirms it, or too many power failures, and the bootloader goes back to the newest
//!   confirmed image. So an update that doesn't come up well enough to confirm itself undoes
//!   itself, and going back to an older confirmed image on purpose is one more confirmation.
#![no_std]

pub mod api;
mod decide;
pub mod image;
pub mod mailbox;
pub mod store;

pub use decide::{BootState, Decision, Event, Image, ImageId, Policy, Report, Request, ResetCause, Trial};
