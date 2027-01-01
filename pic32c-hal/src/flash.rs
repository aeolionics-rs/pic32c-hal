// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Program flash (PFM) erase and write through the Flash Controller, Write
//! (FCW), as an [`embedded_storage`] [`NorFlash`]: the PIC32CK's (FCW 03433,
//! DS60001795 chapter 31.2) and the PIC32CM SG00's (FCW 04971, DS60001921
//! chapter 33.1). They differ in their register map (the SG00 has NVMOP in
//! a CTRLOP register of its own), their write word and their panels.
//!
//! Offsets count from the start of PFM (`0x0C00_0000`). On the PIC32CK PFM
//! is two panels of half the capacity each; while one is erased or written,
//! reads from it (code included) stall until the operation ends, and reads
//! from the other carry on ("live update"). The SG00's 512 KB is one panel,
//! so every read from PFM stalls while an operation runs.
//!
//! - Erase is by 4 KiB page.
//! - Writes are in flash words ([`WORD_SIZE`]: 32 bytes on the PIC32CK, 16
//!   on the SG00; "quad writes"), each written once after an erase: the FCW
//!   stores ECC with each, whatever the ECC mode. Single writes, which store
//!   only parity and which the ECC-on mode refuses, aren't offered. A whole
//!   1 KiB row whose data is in SRAM goes in one row write, which the FCW
//!   reads from SRAM itself.
//! - The FCW has a hardware mutex, shared on the PIC32CK with the HSM; an
//!   operation that finds another owner holding it fails with
//!   [`Error::Busy`].
//! - On the PIC32CK, after each operation the CMCC (the L1 cache in front of
//!   flash), if on, is invalidated, so reads see the new content.
//! - On the SG00 every write is pre-programmed (CTRLOP.PREPG), as its data
//!   sheet recommends for all writes (section 33.1.13.1): about 20 % slower,
//!   twice the endurance and retention.
//!
//! [`Flash::new_blocking`] waits on the FCW by polling. [`Flash::new`]
//! (async, as an [`embedded_storage_async`] `NorFlash` too) waits on its
//! interrupt instead (bind `FCW` to [`InterruptHandler`]), so other tasks
//! run meanwhile, as long as what they run isn't in the panel being changed:
//! erase or write the panel the program doesn't run from (with the program
//! in panel 1, panel 2, offsets from [`PANEL_SIZE`]), and keep the interrupt
//! handlers there too, or the CPU stalls on fetches (the CMCC hides that
//! only for code it holds). On the SG00, with one panel, code must run from
//! SRAM for anything to run meanwhile. A page erase takes up to 20 ms (`NVM_11`), a
//! double word up to 20 µs (`NVM_7`).
//!
//! An async operation dropped part way finishes before the drop returns (a
//! row write reads its data from the caller's buffer while it runs).
//!
//! # Resets during an erase or a write
//!
//! A reset doesn't wait for the operation under way. It can leave the word
//! being written corrupt, or the page being erased only partly erased
//! (DS60001921 table 33-1, which has software verify the result after
//! one). So reset from software with
//! [`reset::system_reset`](crate::reset::system_reset), which waits for the
//! operation to end, in panic and fault handlers too. It waits for one
//! operation, not for the rest of a longer [`write`](NorFlash::write) or
//! [`erase`](NorFlash::erase): data that must be whole still needs a
//! checksum or a marker written last.
//!
//! Resets that don't come from the program can't be held off: the reset
//! pin, a debugger's, a brown-out. Keep the watchdog from running out during
//! a write: feed it before each one, and split long ones. On the SG00 a
//! 1 KiB row takes about 8 ms, and a 4 KiB page about 32 ms, more by flash
//! words.
//!
//! ## Possible erratum: PIC32CM SG00 and GC00
//!
//! On these two a reset just as an erase or a write starts can also hang the
//! chip: nothing runs after it, and neither the reset pin nor a watchdog
//! ends it, only turning the power off and on. Microchip's errata
//! (DS80001141A for the SG00) don't list it. Seen on one board of each, both
//! silicon A0:
//!
//! - GC00 (not a chip this HAL supports yet), timed from SRAM at 72 MHz: a
//!   `SYSRESETREQ` within about 0.6 µs of the write to CTRLOP hung it at the
//!   first or second reset, every time, for a word's write and a page erase
//!   alike. 0.7 µs or 1 µs into a write, none of 3,000 each did.
//! - SG00, at random moments: 47 of about 5,380 resets that landed among the
//!   writes to a page, from the reset pin, `SYSRESETREQ` and the watchdog,
//!   with `PREPG` or without. None of about 4,700 that landed in a page
//!   erase, but hardly any of those can have come in its first microsecond.
//! - After waiting for `STATUS.BUSY` to clear, as
//!   [`reset::system_reset`](crate::reset::system_reset) does, none: 6,000
//!   resets on the GC00 from SRAM, during writes, and 8,000 by
//!   `system_reset` itself on the two.
//!
//! A program in flash stalls until the operation ends, as PFM is one panel
//! on these chips, so its own reset comes too late to hang them. That leaves
//! code in SRAM or a cache, the reset pin and the watchdog.
//!
//! The data sheet's table 31-2 has only a power-on reset, or leaving backup
//! sleep, reset the flash panel's controller, which may be why. A board with
//! either chip that must recover by itself needs something that can cut the
//! chip's power.
//!
//! PFM write protection (PWP) is the application's to set; it is off after
//! power-on. On the SG00 other resets clear only its lock (seen on the
//! bench): pages protected before one stay so until the application, or a
//! power cycle, lifts it.
//!
//! # Boot flash
//!
//! On the PIC32CK, [`Flash::new_blocking_boot`] and [`Flash::new_boot`]
//! reach BFM instead (offsets from [`BFM_BASE`], [`BFM_SIZE`] bytes): 16
//! pages in each panel, the Lower Boot region (where the boot ROM starts the
//! CPU) then the Upper Boot region, each in whichever panel SWAP.BFSWAP
//! gives it (DS60001795 section 31.2.17; out of reset, panel 1 holds Lower
//! Boot unless the panels' boot sequence numbers say otherwise). A BFM
//! region stalls with the rest of its panel: writing it stalls reads from
//! that panel's PFM too, and erasing it every flash read while anything reads
//! the panel. Every BFM page is write-protected out of reset;
//! [`Flash::protect_boot_pages`] sets which, and can lock them until the next
//! reset.
//!
//! # Uncorrectable ECC errors
//!
//! A flash word a power cut tore part way through its write may fail its ECC
//! check. On the PIC32CK, and on the SG00 with the `flash-ecc-hard-fault`
//! feature, reads ([`ReadNorFlash::read`], blocking and async) return that
//! as [`Error::Ecc`] instead of faulting or passing on bad data silently, as
//! far as the FCR's ECC mode ([`ecc_mode`]) lets them see it. On the PIC32CK:
//!
//! - [`EccMode::On`] (and [`EccMode::Dynamic`]): an uncorrectable error is a
//!   bus error to the reader (DS60001795 section 31.3.12.2). Each flash word
//!   is read with `FAULTMASK` and `SCB.CCR.BFHFNMIGN` set, so the CPU ignores
//!   a precise data bus error instead of faulting, and both the CPU's record
//!   of it (`CFSR.PRECISERR`) and the FCR's `INTFLAG.DERR` are checked after.
//!   Interrupts stay masked for one flash word's loads at a time. A single
//!   error is corrected and reads as good data.
//! - [`EccMode::DynamicNoBusError`]: only `INTFLAG.DERR` is set, checked the
//!   same way.
//! - [`EccMode::Bypass`]: nothing is checked or reported, so a torn word
//!   reads as whatever bits it holds, with no error; reads are a plain copy.
//!
//! The mode comes from a configuration fuse at reset (FUCFG6: bypass after a
//! chip erase), and this driver leaves it as it is. On silicon A0 the two
//! dynamic modes are not to be used (errata DS80001066E, section 2.6.6).
//! Changing from bypass to on while running makes any word written without
//! ECC (by single writes, which this driver doesn't do) read as an error, and
//! code fetched from such a word faults: choose the mode in the fuse.
//!
//! After an error the read stops, its buffer holding unspecified bytes. The
//! FCR keeps the bad word in its read buffer, tagged, so the driver reads
//! another word to replace it and empties the CMCC: a later read of the word
//! goes to the flash again.
//!
//! `INTFLAG.DERR` is the FCR's, shared by every reader: a DMA (or HSM) read
//! of a bad word while the driver reads would show as an error of the
//! driver's. The driver expects to run in the Secure state (or without
//! TrustZone): `CCR.BFHFNMIGN` and `CFSR`'s bus fault bits are Secure-only
//! while `AIRCR.BFHFNMINS` is 0.
//!
//! ## The SG00
//!
//! The SG00's Cortex-M23 has neither `FAULTMASK` nor `BFHFNMIGN`, and its
//! FCR no `INTFLAG.DERR`, so a bus error can't be ignored: in
//! [`EccMode::On`] and [`EccMode::Dynamic`] an uncorrectable error is a
//! `HardFault`. Without `flash-ecc-hard-fault`, reads are a plain copy and
//! that `HardFault` is the application's.
//!
//! With the feature, the HAL owns `HardFault` and the read steps over the
//! fault, with ECC left on for everything else:
//!
//! - Each flash word is read by a copy routine in SRAM (in `.data`), with
//!   PRIMASK set. Its code is out of flash, so a fault whose stacked PC is
//!   its load can only be that load.
//! - The HAL's `HardFault` checks the stacked PC. At the routine's load, it
//!   sends the routine to its error exit and returns; the read then
//!   recovers (another word read and the FCR's cache emptied, `CTRLB.CHEINV`)
//!   and returns [`Error::Ecc`]. Any other fault goes to the application's
//!   handler, which it defines under this name, with cortex-m-rt's frame:
//!
//!   ```ignore
//!   #[unsafe(no_mangle)]
//!   unsafe extern "C" fn pic32c_hal_hard_fault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
//!       loop {}
//!   }
//!   ```
//!
//!   Without it the program doesn't link (undefined symbol); with
//!   cortex-m-rt's `#[exception] fn HardFault` as well it doesn't either
//!   (`HardFault` defined twice), so the check is never lost silently.
//! - In [`EccMode::Bypass`] reads are a plain copy, as on the PIC32CK. In
//!   [`EccMode::DynamicNoBusError`] (`0b10`) an uncorrectable error raises
//!   no bus error and the SG00 has no `DERR` to read: the read returns the
//!   bits as they are, with no error.
//!
//! A driver read made from the `HardFault` handler or the NMI's would lock
//! the core up on an uncorrectable error. The M23 has no fault address
//! register, so the check rests on the stacked PC alone; the HAL expects to
//! run in one security state (standard frames only).

use core::future::poll_fn;
use core::marker::PhantomData;
use core::ptr::{read_volatile, write_volatile};
use core::task::Poll;

use embassy_sync::waitqueue::AtomicWaker;
use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash};

use crate::interrupt::InterruptExt;
use crate::interrupt::typelevel::{self, Binding, Handler};
pub use crate::mode::{Async, Blocking};
use crate::{Peri, peripherals};

// The module's own path: lib.rs gives this file a `path` on other chips,
// which moves where its submodules are looked for.
#[cfg(all(fcw_v2, flash_ecc_checked))]
#[path = "flash/hard_fault.rs"]
mod hard_fault;

/// Where PFM starts in the memory map.
pub const PFM_BASE: u32 = 0x0C00_0000;
/// Where boot flash (BFM) starts in the memory map: the Lower Boot region,
/// then the Upper Boot region.
#[cfg(fcw_v1)]
pub const BFM_BASE: u32 = 0x0800_0000;
/// BFM: 16 pages in each panel, the Lower Boot region's then the Upper
/// Boot region's.
#[cfg(fcw_v1)]
pub const BFM_SIZE: usize = 2 * BFM_REGION_SIZE;
/// Each of BFM's two regions: offsets from here are in the Upper Boot
/// region.
#[cfg(fcw_v1)]
pub const BFM_REGION_SIZE: usize = 16 * PAGE_SIZE;
/// The erase unit.
pub const PAGE_SIZE: usize = 4096;
/// The largest single write, from SRAM.
pub const ROW_SIZE: usize = 1024;
/// The write unit: one flash word.
#[cfg(fcw_v1)]
pub const WORD_SIZE: usize = 32;
/// The write unit: one flash word.
#[cfg(fcw_v2)]
pub const WORD_SIZE: usize = 16;
/// Each of PFM's two panels: offsets from here are in panel 2.
#[cfg(fcw_v1)]
pub const PANEL_SIZE: usize = crate::FLASH_SIZE / 2;
/// PFM's one panel.
#[cfg(fcw_v2)]
pub const PANEL_SIZE: usize = crate::FLASH_SIZE;

const FCW: usize = 0x4400_4000;
/// Where NVMOP goes: CTRLA on the PIC32CK, CTRLOP on the SG00.
#[cfg(fcw_v1)]
const NVMOP: usize = FCW;
#[cfg(fcw_v2)]
const NVMOP: usize = FCW + 0x04;
const MUTEX: usize = FCW + 0x08;
const INTENCLR: usize = FCW + 0x0C;
const INTENSET: usize = FCW + 0x10;
const INTFLAG: usize = FCW + 0x14;
/// The SG00 has INTFLAGSET at 0x18, so the rest move up a word.
#[cfg(fcw_v1)]
const STATUS: usize = FCW + 0x18;
#[cfg(fcw_v2)]
const STATUS: usize = FCW + 0x1C;
const KEY: usize = STATUS + 0x04;
const ADDR: usize = STATUS + 0x08;
const SRCADDR: usize = STATUS + 0x0C;
const DATA: usize = STATUS + 0x10;
/// The PIC32CK's Lower and Upper BFM Write Protect registers.
#[cfg(fcw_v1)]
const LBWP: usize = FCW + 0x6C;
#[cfg(fcw_v1)]
const UBWP: usize = FCW + 0x70;
/// LBWP/UBWP.LOCK: the register can't change again until reset.
#[cfg(fcw_v1)]
const BWP_LOCK: u32 = 1 << 31;
/// CTRLOP.PREPG: pre-program each write.
#[cfg(fcw_v2)]
const PREPG: u32 = 1 << 7;

/// The FCR (Flash Controller, Read), the same address on both chips.
const FCR: usize = 0x4400_2000;
/// FCR.INTFLAG.
#[cfg(fcw_v1)]
const FCR_INTFLAG: usize = FCR + 0x10;
/// FCR.INTFLAG.DERR: an uncorrectable ECC (or parity) error on a read.
#[cfg(fcw_v1)]
const DERR: u32 = 1 << 1;
#[cfg(fcw_v1)]
const ECCCTRL: usize = FCR + 0x1C;
#[cfg(fcw_v2)]
const ECCCTRL: usize = FCR + 0x20;
/// The SG00's FCR.CTRLB, with CHEINV (empties the FCR's cache) and PRM.
#[cfg(all(fcw_v2, flash_ecc_checked))]
const FCR_CTRLB: usize = FCR + 0x04;
#[cfg(all(fcw_v2, flash_ecc_checked))]
const CHEINV: u32 = 1 << 7;
#[cfg(all(fcw_v2, flash_ecc_checked))]
const PRM: u32 = 1 << 0;
/// ECCCTRL.ECCCTL, the ECC mode.
const ECCCTL_SHIFT: u32 = 4;
/// The SCB's Configurable Fault Status Register.
#[cfg(fcw_v1)]
const SCB_CFSR: usize = 0xE000_ED28;
/// CFSR (BFSR) bits of a precise data bus error (write 1 to clear).
#[cfg(fcw_v1)]
const PRECISERR: u32 = 1 << 9;
#[cfg(fcw_v1)]
const BFARVALID: u32 = 1 << 15;

/// KEY: the unlock code with WRKEY, which unlocks NVMOP for one operation.
const WRKEY: u32 = 0x91C3_2C01;
/// KEY: the unlock code with CFGKEY, which unlocks the configuration
/// registers (the write protection among them) until KEY is written again.
#[cfg(fcw_v1)]
const CFGKEY: u32 = 0x91C3_2C04;
/// MUTEX: LOCK with OWNER 1, the CPU.
const MUTEX_CPU: u32 = 0b011;
const MUTEX_MASK: u32 = 0b111;
const STATUS_BUSY: u32 = 1;
const DONE: u32 = 1 << 0;
/// KEYERR, CFGERR, FIFOERR, BUSERR, WPERR, OPERR, SECERR, RSTERR, WRERR.
#[cfg(fcw_v1)]
const ERRORS: u32 = 0x3FFE;
/// KEYERR, CFGERR, FIFOERR, BUSERR, WPERR, OPERR, HTDPGM, RSTERR, WRERR.
#[cfg(fcw_v2)]
const ERRORS: u32 = 0x317E;

#[cfg(pic32ck)]
const SRAM: core::ops::Range<usize> = 0x2000_0000..0x2008_0000;
#[cfg(pic32cm_sg_gc)]
const SRAM: core::ops::Range<usize> = 0x2000_0000..0x2002_0000;

/// NVMOP values (bits 3:0 of CTRLA on the PIC32CK, of CTRLOP on the SG00).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    QuadWrite = 0b0010,
    RowWrite = 0b0011,
    PageErase = 0b0100,
}

/// What went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// An offset or length isn't a multiple of the operation's unit.
    NotAligned,
    /// The range runs past the flash.
    OutOfBounds,
    /// Another owner (the PIC32CK's HSM) holds the FCW's mutex.
    Busy,
    /// The FCW reported errors: its INTFLAG bits (`WPERR` 0x20 for a
    /// write-protected target, `SECERR` 0x80, `WRERR` 0x2000, …).
    Failed(u32),
    /// A read met an uncorrectable ECC (or parity) error, as a word whose
    /// write a power cut interrupted may hold (PIC32CK; SG00 with the
    /// `flash-ecc-hard-fault` feature); see the [module
    /// docs](self#uncorrectable-ecc-errors).
    Ecc,
    /// A write protection register kept its old value: its lock is set
    /// until the next reset.
    Locked,
}

impl NorFlashError for Error {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            Self::NotAligned => NorFlashErrorKind::NotAligned,
            Self::OutOfBounds => NorFlashErrorKind::OutOfBounds,
            Self::Busy | Self::Failed(_) | Self::Ecc | Self::Locked => NorFlashErrorKind::Other,
        }
    }
}

/// One FCW write of a run of data: a row (from SRAM) or a flash word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    operation: Operation,
    /// From the start of the run.
    start: usize,
    length: usize,
}

/// The writes for `length` bytes at `offset`: rows where a whole aligned
/// row fits and the data is in SRAM, flash words elsewhere. Both are
/// multiples of [`WORD_SIZE`].
fn steps(offset: usize, length: usize, from_sram: bool) -> impl Iterator<Item = Step> {
    let mut start = 0;
    core::iter::from_fn(move || {
        if start >= length {
            return None;
        }
        let row = from_sram && (offset + start).is_multiple_of(ROW_SIZE) && length - start >= ROW_SIZE;
        let step = if row {
            Step {
                operation: Operation::RowWrite,
                start,
                length: ROW_SIZE,
            }
        } else {
            Step {
                operation: Operation::QuadWrite,
                start,
                length: WORD_SIZE,
            }
        };
        start += step.length;
        Some(step)
    })
}

fn check(offset: u32, length: usize, unit: usize, capacity: usize) -> Result<(), Error> {
    let offset = offset as usize;
    if !offset.is_multiple_of(unit) || !length.is_multiple_of(unit) {
        return Err(Error::NotAligned);
    }
    if offset.checked_add(length).is_none_or(|end| end > capacity) {
        return Err(Error::OutOfBounds);
    }
    Ok(())
}

fn read(address: usize) -> u32 {
    // SAFETY: an FCW, FCR or SCB register, read whole.
    unsafe { read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    // SAFETY: an FCW or FCR register, which only this driver writes, or an
    // SCB register, which it writes only with all interrupts masked and puts
    // back.
    unsafe { write_volatile(address as *mut u32, value) }
}

static WAKER: AtomicWaker = AtomicWaker::new();

/// The FCW's handler for async operations: bind `FCW` to it with
/// [`bind_interrupts!`](crate::bind_interrupts).
pub struct InterruptHandler {
    _private: (),
}

impl Handler<typelevel::FCW> for InterruptHandler {
    unsafe fn on_interrupt() {
        // Masked until the next operation; the waiting side reads the flags.
        write(INTENCLR, DONE | ERRORS);
        WAKER.wake();
    }
}

/// PFM, or on the PIC32CK BFM, through the FCW: [`Blocking`] waits on each
/// operation by polling, [`Async`] on the FCW's interrupt.
pub struct Flash<'d, M = Blocking> {
    /// Where offset 0 is: [`PFM_BASE`] or [`BFM_BASE`].
    base: u32,
    capacity: usize,
    _fcw: Peri<'d, peripherals::FCW>,
    _mode: PhantomData<M>,
}

impl<'d> Flash<'d, Blocking> {
    /// The chip's PFM ([`FLASH_SIZE`](crate::FLASH_SIZE) bytes). Erasing or
    /// writing the code that runs, or data in use, is the caller's to avoid.
    #[must_use]
    pub fn new_blocking(fcw: Peri<'d, peripherals::FCW>) -> Self {
        Self {
            base: PFM_BASE,
            capacity: crate::FLASH_SIZE,
            _fcw: fcw,
            _mode: PhantomData,
        }
    }

    /// The chip's BFM ([`BFM_SIZE`] bytes), offsets from [`BFM_BASE`]. Its
    /// pages are write-protected out of reset: see
    /// [`protect_boot_pages`](Flash::protect_boot_pages). The bootloader's
    /// code is the caller's to keep clear of, as is the BFM region it runs
    /// from: erasing a page there stalls every flash read until it ends.
    #[cfg(fcw_v1)]
    #[must_use]
    pub fn new_blocking_boot(fcw: Peri<'d, peripherals::FCW>) -> Self {
        Self {
            base: BFM_BASE,
            capacity: BFM_SIZE,
            _fcw: fcw,
            _mode: PhantomData,
        }
    }
}

impl<'d> Flash<'d, Async> {
    /// The chip's PFM, waiting on the FCW's interrupt (`FCW`, bound to
    /// [`InterruptHandler`]). Erasing or writing the code that runs, or data
    /// in use, is the caller's to avoid.
    #[must_use]
    pub fn new(fcw: Peri<'d, peripherals::FCW>, irqs: impl Binding<typelevel::FCW, InterruptHandler>) -> Self {
        Self::new_at(fcw, irqs, PFM_BASE, crate::FLASH_SIZE)
    }

    /// The chip's BFM, waiting on the FCW's interrupt: as
    /// [`Flash::new_blocking_boot`].
    #[cfg(fcw_v1)]
    #[must_use]
    pub fn new_boot(fcw: Peri<'d, peripherals::FCW>, irqs: impl Binding<typelevel::FCW, InterruptHandler>) -> Self {
        Self::new_at(fcw, irqs, BFM_BASE, BFM_SIZE)
    }

    fn new_at(fcw: Peri<'d, peripherals::FCW>, _irqs: impl Binding<typelevel::FCW, InterruptHandler>, base: u32, capacity: usize) -> Self {
        write(INTENCLR, DONE | ERRORS);
        let irq = crate::interrupt::FCW;
        irq.unpend();
        // SAFETY: the handler only masks the FCW's interrupt and wakes.
        unsafe { irq.enable() };
        Self { base, capacity, _fcw: fcw, _mode: PhantomData }
    }
}

#[cfg(fcw_v1)]
impl<M> Flash<'_, M> {
    /// Sets BFM's write protection (DS60001795 section 31.2.14.2): a bit set
    /// in `lower` or `upper` protects that page (0 to 15) of the Lower or
    /// Upper Boot region from erase and write. Out of reset every page is
    /// protected, unlocked. With `lock`, neither register changes again
    /// until the next reset.
    ///
    /// # Errors
    ///
    /// [`Error::Locked`] if a register was locked already and kept its old
    /// value.
    pub fn protect_boot_pages(&mut self, lower: u16, upper: u16, lock: bool) -> Result<(), Error> {
        let lock = if lock { BWP_LOCK } else { 0 };
        while read(STATUS) & STATUS_BUSY != 0 {}
        write(KEY, CFGKEY);
        write(LBWP, u32::from(lower) | lock);
        write(UBWP, u32::from(upper) | lock);
        write(KEY, 0);
        // As asked, and locked if asked: a register locked already with the
        // same pages is as good.
        let took = |register, pages: u16| {
            let now = read(register);
            now & 0xFFFF == u32::from(pages) && now & lock == lock
        };
        if took(LBWP, lower) && took(UBWP, upper) { Ok(()) } else { Err(Error::Locked) }
    }
}

/// Starts one NVMOP at `address`, after `setup` (which fills DATA or
/// SRCADDR): takes the FCW's mutex (waiting out an operation still running
/// from a dropped future) and kicks it off.
fn start(operation: Operation, address: u32, setup: impl FnOnce()) -> Result<(), Error> {
    while read(STATUS) & STATUS_BUSY != 0 {}
    write(MUTEX, MUTEX_CPU);
    if read(MUTEX) & MUTEX_MASK != MUTEX_CPU {
        return Err(Error::Busy);
    }
    write(INTFLAG, ERRORS | DONE);
    write(ADDR, address);
    setup();
    write(KEY, WRKEY);
    #[cfg(fcw_v1)]
    write(NVMOP, operation as u32);
    #[cfg(fcw_v2)]
    write(NVMOP, operation as u32 | if operation == Operation::PageErase { 0 } else { PREPG });
    Ok(())
}

/// Whether the operation started has ended (DONE or an error).
fn ended() -> bool {
    read(STATUS) & STATUS_BUSY == 0 && read(INTFLAG) & (DONE | ERRORS) != 0
}

/// Whether no operation runs, the HAL's or another's.
pub(crate) fn idle() -> bool {
    read(STATUS) & STATUS_BUSY == 0
}

/// Ends the operation: its flags, the mutex back, the cache invalidated.
fn finish() -> Result<(), Error> {
    let flags = read(INTFLAG);
    write(INTFLAG, flags);
    write(MUTEX, 0);
    #[cfg(cmcc)]
    crate::cache::invalidate();
    if flags & ERRORS == 0 { Ok(()) } else { Err(Error::Failed(flags & ERRORS)) }
}

/// Runs one NVMOP and waits for it by polling.
fn run_blocking(operation: Operation, address: u32, setup: impl FnOnce()) -> Result<(), Error> {
    start(operation, address, setup)?;
    while !ended() {}
    finish()
}

/// Waits out an operation if its future is dropped first.
struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        write(INTENCLR, DONE | ERRORS);
        while !ended() {}
        let _ = finish();
    }
}

/// Runs one NVMOP and waits for it on the interrupt.
async fn run_async(operation: Operation, address: u32, setup: impl FnOnce()) -> Result<(), Error> {
    start(operation, address, setup)?;
    let running = Running;
    poll_fn(|cx| {
        WAKER.register(cx.waker());
        if ended() {
            return Poll::Ready(());
        }
        write(INTENSET, DONE | ERRORS);
        // It may have ended between the check and the unmasking.
        if ended() { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    core::mem::forget(running);
    write(INTENCLR, DONE | ERRORS);
    finish()
}

/// What `data` (all of one step) asks of the FCW before the operation.
fn load(step: Step, data: &[u8]) {
    match step.operation {
        #[allow(clippy::cast_possible_truncation, reason = "an SRAM address; addresses are 32 bits on the target")]
        Operation::RowWrite => write(SRCADDR, data.as_ptr() as u32),
        _ => {
            for (i, word) in data.as_chunks::<4>().0.iter().enumerate() {
                write(DATA + 4 * i, u32::from_le_bytes(*word));
            }
        }
    }
}

/// Whether a write of `bytes` may use row writes (the FCW reads rows from
/// SRAM, word-aligned).
fn from_sram(bytes: &[u8]) -> bool {
    SRAM.contains(&(bytes.as_ptr() as usize)) && (bytes.as_ptr() as usize).is_multiple_of(4)
}

fn read_into(address: u32, bytes: &mut [u8]) {
    let start = address as *const u8;
    for (i, byte) in bytes.iter_mut().enumerate() {
        // SAFETY: inside PFM or BFM, checked by the caller.
        *byte = unsafe { read_volatile(start.add(i)) };
    }
}

/// How the FCR checks reads (`ECCCTRL.ECCCTL`); see the [module
/// docs](self#uncorrectable-ecc-errors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EccMode {
    /// ECC on every read (`0b00`): a single error is corrected, an
    /// uncorrectable one is a bus error.
    On,
    /// ECC or parity per flash word, as it was written (`0b01`), errors as
    /// bus errors. Not to be used on the PIC32CK's silicon A0.
    Dynamic,
    /// As [`EccMode::Dynamic`], but an uncorrectable error only sets the
    /// FCR's `INTFLAG.DERR` (`0b10`; on the SG00, only its fault capture).
    /// Not to be used on the PIC32CK's silicon A0.
    DynamicNoBusError,
    /// No checks (`0b11`): reads return the bits as they are and report
    /// nothing. The mode after a chip erase.
    Bypass,
}

/// The FCR's ECC mode, which a configuration fuse sets at reset (FUCFG6 on
/// the PIC32CK).
#[must_use]
pub fn ecc_mode() -> EccMode {
    match (read(ECCCTRL) >> ECCCTL_SHIFT) & 0b11 {
        0b00 => EccMode::On,
        0b01 => EccMode::Dynamic,
        0b10 => EccMode::DynamicNoBusError,
        _ => EccMode::Bypass,
    }
}

/// The pieces of a read of `length` bytes at `offset`, as (start from
/// `offset`, length): none crosses a flash word, so an error names one word.
#[cfg(flash_ecc_checked)]
fn chunks(offset: usize, length: usize) -> impl Iterator<Item = (usize, usize)> {
    let mut start = 0;
    core::iter::from_fn(move || {
        if start >= length {
            return None;
        }
        let to_boundary = WORD_SIZE - (offset + start) % WORD_SIZE;
        let chunk = (start, to_boundary.min(length - start));
        start += chunk.1;
        Some(chunk)
    })
}

/// Another flash word of the same page as the one at `address`, to read in
/// place of it.
#[cfg(flash_ecc_checked)]
fn other_word(address: u32) -> u32 {
    #[expect(clippy::cast_possible_truncation, reason = "a flash word is 16 or 32 bytes")]
    let word = WORD_SIZE as u32;
    (address & !(word - 1)) ^ (2 * word)
}

/// Reads `bytes.len()` bytes at `address` (inside PFM or BFM, checked by
/// the caller), returning an uncorrectable ECC error as [`Error::Ecc`].
#[cfg(flash_ecc_checked)]
fn read_checked(address: u32, bytes: &mut [u8]) -> Result<(), Error> {
    if ecc_mode() == EccMode::Bypass {
        read_into(address, bytes);
        return Ok(());
    }
    for (start, length) in chunks(address as usize, bytes.len()) {
        #[expect(clippy::cast_possible_truncation, reason = "inside PFM or BFM, checked by the caller")]
        let at = address + start as u32;
        if !read_word(at, &mut bytes[start..start + length]) {
            recover(at);
            return Err(Error::Ecc);
        }
    }
    Ok(())
}

/// Reads bytes of one flash word, with bus errors ignored. Returns whether
/// they read without an uncorrectable error.
#[cfg(fcw_v1)]
fn read_word(address: u32, bytes: &mut [u8]) -> bool {
    with_bus_errors_ignored(|| {
        // Only this read may set these while interrupts are masked; an older
        // record of a bus error the fault handler left behind goes.
        write(SCB_CFSR, PRECISERR | BFARVALID);
        write(FCR_INTFLAG, DERR);
        cortex_m::asm::dsb();
        read_into(address, bytes);
        // The loads complete before the flags are read.
        cortex_m::asm::dsb();
        let bus_error = read(SCB_CFSR) & PRECISERR != 0;
        let flagged = read(FCR_INTFLAG) & DERR != 0;
        if bus_error || flagged {
            write(SCB_CFSR, PRECISERR | BFARVALID);
            write(FCR_INTFLAG, DERR);
        }
        !(bus_error || flagged)
    })
}

/// After an error at `address`: the FCR holds the word in its read buffer,
/// tagged, and a cache (the PIC32CK's CMCC, the SG00's FCR cache) may hold
/// the bad data. Reading another word replaces the buffer, and the cache is
/// emptied, so the next read of the word goes to the flash.
#[cfg(flash_ecc_checked)]
fn recover(address: u32) {
    // On the SG00 the FCR's cache goes first too, so the other word is read
    // from the flash, through the read buffer, and not from the cache.
    #[cfg(fcw_v2)]
    invalidate_fcr_cache();
    // Whether this one reads cleanly doesn't matter.
    let _ = read_word(other_word(address), &mut [0; 4]);
    #[cfg(cmcc)]
    crate::cache::invalidate();
    #[cfg(fcw_v2)]
    invalidate_fcr_cache();
}

/// The SG00's FCR cache emptied (`CTRLB.CHEINV`), leaving `CTRLB.PRM` (set
/// to request a power mode change) as written 0.
#[cfg(all(fcw_v2, flash_ecc_checked))]
fn invalidate_fcr_cache() {
    write(FCR_CTRLB, (read(FCR_CTRLB) & !PRM) | CHEINV);
}

/// The SG00's read of one flash word, through the SRAM routine.
#[cfg(all(fcw_v2, flash_ecc_checked))]
use hard_fault::read_word;

/// Runs `f` at priority -1 (`FAULTMASK`: every interrupt masked) with
/// `CCR.BFHFNMIGN` set, so a precise data bus error is ignored instead of
/// faulting, then puts both back.
#[cfg(all(fcw_v1, target_arch = "arm"))]
fn with_bus_errors_ignored<R>(f: impl FnOnce() -> R) -> R {
    use core::arch::asm;

    /// The SCB's Configuration and Control Register.
    const SCB_CCR: usize = 0xE000_ED14;
    /// CCR.BFHFNMIGN: precise data bus errors are ignored at priority -1
    /// and -2.
    const BFHFNMIGN: u32 = 1 << 8;

    let faultmask: u32;
    // SAFETY: reads a special register.
    unsafe { asm!("mrs {}, FAULTMASK", out(reg) faultmask, options(nomem, nostack, preserves_flags)) };
    // SAFETY: masks interrupts until the matching `cpsie f`; also a compiler
    // barrier, so no flash access moves out of the masked span.
    unsafe { asm!("cpsid f") };
    let ccr = read(SCB_CCR);
    write(SCB_CCR, ccr | BFHFNMIGN);
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    let result = f();
    write(SCB_CCR, ccr);
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    if faultmask & 1 == 0 {
        // SAFETY: unmasks what this function masked, as a compiler barrier.
        unsafe { asm!("cpsie f") };
    }
    result
}

/// Host builds (the unit tests) never read flash.
#[cfg(all(fcw_v1, not(target_arch = "arm")))]
fn with_bus_errors_ignored<R>(f: impl FnOnce() -> R) -> R {
    f()
}

/// The SG00 without `flash-ecc-hard-fault` can't catch an uncorrectable
/// error (see the [module docs](self#uncorrectable-ecc-errors)): a plain
/// copy.
#[cfg(all(fcw_v2, not(flash_ecc_checked)))]
#[expect(clippy::unnecessary_wraps, reason = "the PIC32CK's returns errors")]
fn read_checked(address: u32, bytes: &mut [u8]) -> Result<(), Error> {
    read_into(address, bytes);
    Ok(())
}

impl<M> ErrorType for Flash<'_, M> {
    type Error = Error;
}

impl ReadNorFlash for Flash<'_, Blocking> {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        check(offset, bytes.len(), 1, self.capacity)?;
        read_checked(self.base + offset, bytes)
    }

    fn capacity(&self) -> usize {
        self.capacity
    }
}

impl NorFlash for Flash<'_, Blocking> {
    const WRITE_SIZE: usize = WORD_SIZE;
    const ERASE_SIZE: usize = PAGE_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        let length = to.checked_sub(from).ok_or(Error::OutOfBounds)? as usize;
        check(from, length, PAGE_SIZE, self.capacity)?;
        for page in (from..to).step_by(PAGE_SIZE) {
            run_blocking(Operation::PageErase, self.base + page, || {})?;
        }
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        check(offset, bytes.len(), WORD_SIZE, self.capacity)?;
        for step in steps(offset as usize, bytes.len(), from_sram(bytes)) {
            let data = &bytes[step.start..step.start + step.length];
            #[expect(clippy::cast_possible_truncation, reason = "inside the flash, checked above")]
            let address = self.base + offset + step.start as u32;
            run_blocking(step.operation, address, || load(step, data))?;
        }
        Ok(())
    }
}

impl embedded_storage_async::nor_flash::ReadNorFlash for Flash<'_, Async> {
    const READ_SIZE: usize = 1;

    #[expect(clippy::unused_async_trait_impl, reason = "the trait's; reads are plain memory reads")]
    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        check(offset, bytes.len(), 1, self.capacity)?;
        read_checked(self.base + offset, bytes)
    }

    fn capacity(&self) -> usize {
        self.capacity
    }
}

impl embedded_storage_async::nor_flash::NorFlash for Flash<'_, Async> {
    const WRITE_SIZE: usize = WORD_SIZE;
    const ERASE_SIZE: usize = PAGE_SIZE;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        let length = to.checked_sub(from).ok_or(Error::OutOfBounds)? as usize;
        check(from, length, PAGE_SIZE, self.capacity)?;
        for page in (from..to).step_by(PAGE_SIZE) {
            run_async(Operation::PageErase, self.base + page, || {}).await?;
        }
        Ok(())
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        check(offset, bytes.len(), WORD_SIZE, self.capacity)?;
        for step in steps(offset as usize, bytes.len(), from_sram(bytes)) {
            let data = &bytes[step.start..step.start + step.length];
            #[expect(clippy::cast_possible_truncation, reason = "inside the flash, checked above")]
            let address = self.base + offset + step.start as u32;
            run_async(step.operation, address, || load(step, data)).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(offset: usize, length: usize, from_sram: bool) -> Vec<(Operation, usize)> {
        steps(offset, length, from_sram).map(|s| (s.operation, s.start)).collect()
    }

    #[test]
    fn words_only_from_flash() {
        let plan = plan(0, 2048, false);
        assert_eq!(plan.len(), 2048 / WORD_SIZE);
        assert!(plan.iter().all(|(op, _)| *op == Operation::QuadWrite));
    }

    #[test]
    fn rows_where_they_fit_from_sram() {
        assert_eq!(plan(0, 2048, true), [(Operation::RowWrite, 0), (Operation::RowWrite, 1024)]);
        // Words up to the row boundary, a row, then words.
        let w = WORD_SIZE;
        let plan = plan(1024 - 2 * w, 2 * w + 1024 + w, true);
        assert_eq!(plan[..2], [(Operation::QuadWrite, 0), (Operation::QuadWrite, w)]);
        assert_eq!(plan[2], (Operation::RowWrite, 2 * w));
        assert_eq!(plan[3..], [(Operation::QuadWrite, 2 * w + 1024)]);
    }

    #[cfg(flash_ecc_checked)]
    fn pieces(offset: usize, length: usize) -> Vec<(usize, usize)> {
        chunks(offset, length).collect()
    }

    #[test]
    #[cfg(flash_ecc_checked)]
    fn reads_go_by_flash_word() {
        let w = WORD_SIZE;
        assert_eq!(pieces(0, 0), []);
        assert_eq!(pieces(5, 0), []);
        assert_eq!(pieces(0, 1), [(0, 1)]);
        assert_eq!(pieces(0, w), [(0, w)]);
        assert_eq!(pieces(0, 2 * w), [(0, w), (w, w)]);
        // Up to the word's end, whole words, then the rest.
        assert_eq!(pieces(w - 3, 3 + w + 2), [(0, 3), (3, w), (3 + w, 2)]);
        // Inside one word.
        assert_eq!(pieces(w + 1, w - 2), [(0, w - 2)]);
    }

    #[test]
    #[cfg(flash_ecc_checked)]
    fn pieces_cover_the_read_and_stay_in_a_word() {
        let w = WORD_SIZE;
        for offset in 0..2 * w {
            for length in 0..4 * w {
                let mut next = 0;
                for (start, n) in chunks(offset, length) {
                    assert_eq!(start, next, "{offset} {length}");
                    assert!(n > 0);
                    assert_eq!((offset + start) / w, (offset + start + n - 1) / w, "{offset} {length}");
                    next = start + n;
                }
                assert_eq!(next, length, "{offset} {length}");
            }
        }
    }

    #[test]
    #[cfg(flash_ecc_checked)]
    fn the_other_word_is_in_the_same_page() {
        let w = u32::try_from(WORD_SIZE).unwrap();
        let page = u32::try_from(PAGE_SIZE).unwrap();
        for offset in (0..2 * page).step_by(3) {
            let other = other_word(offset);
            assert!(other.is_multiple_of(w));
            assert_ne!(other / w, offset / w);
            assert_eq!(other / page, offset / page);
        }
    }

    #[test]
    fn ecc_errors_are_other_errors() {
        assert_eq!(Error::Ecc.kind(), NorFlashErrorKind::Other);
    }

    #[test]
    fn checks_alignment_and_bounds() {
        let capacity = 2 << 20;
        let w = u32::try_from(WORD_SIZE).unwrap();
        assert_eq!(check(0, WORD_SIZE, WORD_SIZE, capacity), Ok(()));
        assert_eq!(check(w / 2, WORD_SIZE, WORD_SIZE, capacity), Err(Error::NotAligned));
        assert_eq!(check(0, WORD_SIZE - 1, WORD_SIZE, capacity), Err(Error::NotAligned));
        assert_eq!(check(0, 4096, PAGE_SIZE, capacity), Ok(()));
        assert_eq!(check(4096 * 511, 8192, PAGE_SIZE, capacity), Err(Error::OutOfBounds));
        assert_eq!(check(0xFFFF_FFE0, 64, WORD_SIZE, capacity), Err(Error::OutOfBounds));
    }
}
