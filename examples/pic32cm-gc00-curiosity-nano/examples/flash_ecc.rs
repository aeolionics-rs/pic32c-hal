// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! `pic32c-hal`'s `flash` reads meeting ECC errors on the GC00, with the
//! `flash-ecc-hard-fault` feature (which the board crate's `hard-fault` turns on), made with
//! the FCR's fault injection (DS60001916 section 33.2.7) instead of a torn
//! write, on the first page of the `flash` example's top scratch area
//! (offset `0x7_C000`).
//!
//! It prints the ECC mode the fuse chose. If `ECCUNLCK` allows, it switches
//! the FCR to ECC on (strict, `ECCCTL` 0b00) for the tests, in the register
//! only (`ECCUNLCK` written 0: a 1 written locks the mode until reset), and
//! puts the fuse's mode back at the end (a reset does too). If the board's
//! `HardFault` report follows "switching to ECC on" at once, part of the
//! image was written without ECC (single writes) and a code fetch failed its
//! check: that's a finding, not a bug of the driver's. With the mode locked
//! to anything but on, only the bypass checks run.
//!
//! With ECC on:
//! 1. the rest of the page, erased, reads cleanly as `0xFF`;
//! 2. four words written read back;
//! 3. a single fault injected in word 1: corrected and read back;
//! 4. a double fault injected in word 1: reading it is `Err(Ecc)`, without a
//!    reset, alone or within a longer read; words 0 and 2 read back;
//! 5. the injection off, straight after the error: word 1 reads back (the
//!    driver replaced the FCR's tagged read buffer and emptied its cache);
//! 6. the time to read the 4 KiB page, against bypass.
//!
//! In bypass: the double fault injected reads `Ok`, nothing reported (the
//! bits it reads are printed).
//!
//! The results and a summary go out over the virtual COM port. Then, if ECC
//! on was possible, a last check: word 1 read with the double fault, outside
//! the driver, still faults, so the board's `HardFault` report (its PC in
//! this program) is the last line, and the program stops there. Without it,
//! LED0 blinks slowly when all passed, fast on a failure.
//!
//! On the board (2026-12-01, fuse in bypass and unlocked) all pass: the
//! routine runs from SRAM, the double error comes back as `Err(Ecc)` with
//! no reset, the image pyOCD wrote runs with ECC on, the double fault in
//! bypass flips data bits 0 and 1, and the read outside the driver reaches
//! the board's report with the example's own `ldrb` as the PC. The 4 KiB
//! page, uncached, reads in 739 µs checked and 522 µs in bypass.

#![no_std]
#![no_main]

use core::fmt::Write;

use embassy_time::{Duration, block_for};
use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
use panic_halt as _;
use pic32c_hal::flash::{EccMode, Error, Flash, PAGE_SIZE, PFM_BASE, WORD_SIZE, ecc_mode};
use pic32c_hal::gpio::{Level, Output};
use pic32cm_gc00_curiosity_nano::{Log, micros};

pic32cm_gc00_curiosity_nano::boot!();

/// The page, at the start of the `flash` example's top scratch area.
const PAGE: u32 = 0x7_C000;
/// The words written at its start.
const WORDS: usize = 4;

/// The FCR's registers this test uses beyond the driver's.
const FCR: usize = 0x4400_2000;
const CTRLB: usize = FCR + 0x04;
const CHEINV: u32 = 1 << 7;
const PRM: u32 = 1 << 0;
const ECCCTRL: usize = FCR + 0x20;
const ECCUNLCK: u32 = 1 << 6;
const ECCCTL: u32 = 0b11 << 4;
const FFLTCTRL: usize = FCR + 0x4C;
const FLTEN: u32 = 1 << 1;
const FFLTMODE: usize = FCR + 0x50;
const FFLTPTR: usize = FCR + 0x54;
const FFLTADR: usize = FCR + 0x58;
const FFLTSYN: usize = FCR + 0x64;
/// FFLTMODE.FLTMD: a single (bit FLTPTR1) or double (FLTPTR1 and FLTPTR2)
/// fault on reads.
const SINGLE_READ_FAULT: u32 = 4 << 12;
const DOUBLE_READ_FAULT: u32 = 5 << 12;
/// Fault pointers into the ECC calculation vector: V[3] is data bit 0, V[5]
/// data bit 1 (table 33-6).
const FAULT_BITS: u32 = 3 | (5 << 16);

fn reg(address: usize) -> u32 {
    // SAFETY: an FCR register, read whole.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn set_reg(address: usize, value: u32) {
    // SAFETY: an FCR register; the driver writes only CTRLB.CHEINV.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

/// Sets ECCCTL, leaving the mode unlocked: ECCUNLCK reads 1 while the mode
/// can change, but a 1 written to it locks the mode until reset, so it's
/// written 0.
fn set_mode(mode: EccMode) {
    let bits = match mode {
        EccMode::On => 0b00,
        EccMode::Dynamic => 0b01,
        EccMode::DynamicNoBusError => 0b10,
        EccMode::Bypass => 0b11,
    };
    set_reg(ECCCTRL, (reg(ECCCTRL) & !(ECCCTL | ECCUNLCK)) | (bits << 4));
}

/// Injects `mode`'s fault on reads of the flash word at `offset`. The mode,
/// pointers and address only change with FLTEN clear.
fn inject(mode: u32, offset: u32) {
    no_injection();
    set_reg(FFLTMODE, mode);
    set_reg(FFLTPTR, FAULT_BITS);
    set_reg(FFLTADR, PFM_BASE + offset);
    set_reg(FFLTCTRL, FLTEN);
}

/// Stops injecting (the mode stays as set: only FLTEN goes).
fn no_injection() {
    set_reg(FFLTCTRL, 0);
}

/// Empties the FCR's cache.
fn invalidate_cache() {
    set_reg(CTRLB, (reg(CTRLB) & !PRM) | CHEINV);
}

fn u(n: usize) -> u32 {
    u32::try_from(n).unwrap()
}

/// Word `i` of the page.
fn word(i: usize) -> u32 {
    PAGE + u(i * WORD_SIZE)
}

/// The data written to the first words.
fn pattern() -> [u8; WORDS * WORD_SIZE] {
    let mut data = [0; WORDS * WORD_SIZE];
    for (i, byte) in data.iter_mut().enumerate() {
        #[expect(clippy::cast_possible_truncation, reason = "a byte of pattern")]
        let value = (i * 29 + 0x5A) as u8;
        *byte = value;
    }
    data
}

struct Bench<'a> {
    flash: Flash<'a>,
    log: Log,
    failures: u32,
}

impl Bench<'_> {
    fn check(&mut self, what: &str, good: bool, detail: impl core::fmt::Debug) {
        let _ = writeln!(self.log, "  {what}: {}{detail:?}", if good { "" } else { "WRONG, " });
        self.failures += u32::from(!good);
    }

    /// Makes the next read of any word reach the flash: the cache emptied,
    /// and the FCR's read buffer moved to a word of another page.
    fn fresh(&mut self) {
        invalidate_cache();
        let _ = self.flash.read(PAGE - u(PAGE_SIZE), &mut [0; 4]);
        invalidate_cache();
    }

    /// Reads word `i` (fresh) and whether it's the pattern's.
    fn read_word(&mut self, i: usize) -> (Result<(), Error>, bool, [u8; WORD_SIZE]) {
        self.fresh();
        let mut data = [0; WORD_SIZE];
        let result = self.flash.read(word(i), &mut data);
        let good = data == pattern()[i * WORD_SIZE..(i + 1) * WORD_SIZE];
        (result, good, data)
    }

    fn with_ecc_on(&mut self) {
        let _ = writeln!(self.log, "ECC on:");
        // 1. The erased rest of the page.
        self.fresh();
        let mut rest = [0; PAGE_SIZE - WORDS * WORD_SIZE];
        let result = self.flash.read(word(WORDS), &mut rest);
        let erased = rest.iter().all(|&b| b == 0xFF);
        self.check("erased words read", result.is_ok() && erased, (result, erased));

        // 2. The words written.
        self.fresh();
        let mut data = [0; WORDS * WORD_SIZE];
        let result = self.flash.read(PAGE, &mut data);
        self.check("written words read back", result.is_ok() && data == pattern(), result);

        // 3. A single fault: corrected.
        inject(SINGLE_READ_FAULT, word(1));
        let (result, good, _) = self.read_word(1);
        let syndrome = reg(FFLTSYN);
        no_injection();
        self.check("single fault corrected", result.is_ok() && good, result);
        let _ = writeln!(self.log, "  FFLTSYN {syndrome:#010x}");

        // 4. A double fault: an error, not a reset.
        inject(DOUBLE_READ_FAULT, word(1));
        let (result, _, _) = self.read_word(1);
        let syndrome = reg(FFLTSYN);
        no_injection();
        self.check("double fault reads as Err(Ecc)", result == Err(Error::Ecc), (result, syndrome));

        // 5. Straight after the error, nothing read meanwhile: word 1 reads
        // back, so the driver's recovery replaced the FCR's tagged read
        // buffer and emptied the cache.
        let mut one = [0; WORD_SIZE];
        let result = self.flash.read(word(1), &mut one);
        let good = one == pattern()[WORD_SIZE..2 * WORD_SIZE];
        self.check("word 1 reads back after the error", result.is_ok() && good, result);

        // 4, continued: within a longer read, and its neighbours.
        inject(DOUBLE_READ_FAULT, word(1));
        self.fresh();
        let result = self.flash.read(PAGE, &mut data);
        self.check("a read across it is Err(Ecc) too", result == Err(Error::Ecc), result);
        let (result, good, _) = self.read_word(0);
        self.check("word 0 reads back meanwhile", result.is_ok() && good, result);
        let (result, good, _) = self.read_word(2);
        self.check("word 2 reads back meanwhile", result.is_ok() && good, result);
        no_injection();
    }

    fn in_bypass(&mut self) {
        let _ = writeln!(self.log, "bypass: {:?}, ECCCTRL {:#06x}", ecc_mode(), reg(ECCCTRL));
        inject(DOUBLE_READ_FAULT, word(1));
        let (result, good, data) = self.read_word(1);
        no_injection();
        self.check("double fault reads Ok, unchecked", result.is_ok(), result);
        let _ = writeln!(self.log, "  bits as read: first byte {:#04x} (written {:#04x}), {}", data[0], pattern()[WORD_SIZE], if good { "unchanged" } else { "changed" });
    }

    /// The µs a read of the whole page takes.
    fn page_read_time(&mut self) -> u64 {
        let mut page = [0; PAGE_SIZE];
        self.fresh();
        let start = micros();
        let _ = self.flash.read(PAGE, &mut page);
        micros() - start
    }
}

#[cortex_m_rt::entry]
fn main() -> ! {
    let peripherals = pic32cm_gc00_curiosity_nano::init();
    let led = Output::new(peripherals.PD07, Level::Low);
    let log = Log::init(peripherals.SERCOM2, peripherals.PC04, peripherals.PD06);
    let mut bench = Bench {
        flash: Flash::new_blocking(peripherals.FCW),
        log,
        failures: 0,
    };

    let found = ecc_mode();
    let unlocked = reg(ECCCTRL) & ECCUNLCK != 0;
    let _ = writeln!(
        bench.log,
        "\npic32cm-gc00-curiosity-nano flash_ecc: ECCCTRL {:#06x}: {found:?}, {}; FCR CTRLA {:#010x} CTRLB {:#010x}",
        reg(ECCCTRL),
        if unlocked { "unlocked" } else { "locked" },
        reg(FCR),
        reg(CTRLB),
    );
    no_injection();

    let result = bench.flash.erase(PAGE, PAGE + u(PAGE_SIZE)).and_then(|()| bench.flash.write(PAGE, &pattern()));
    bench.check("page erased, words written", result.is_ok(), result);

    let ecc_on = unlocked || found == EccMode::On;
    if ecc_on {
        let _ = writeln!(bench.log, "switching to ECC on");
        bench.log.flush();
        set_mode(EccMode::On);
        let _ = writeln!(bench.log, "running with ECC on: {:?}, ECCCTRL {:#06x}", ecc_mode(), reg(ECCCTRL));
        bench.with_ecc_on();
        let on = bench.page_read_time();
        let _ = writeln!(bench.log, "4 KiB read: {on} µs with ECC on");
    } else {
        let _ = writeln!(bench.log, "mode locked to {found:?}: no ECC-on checks");
    }
    if unlocked || found == EccMode::Bypass {
        set_mode(EccMode::Bypass);
        bench.in_bypass();
        let bypass = bench.page_read_time();
        let _ = writeln!(bench.log, "4 KiB read: {bypass} µs in bypass");
    }

    let result = bench.flash.erase(PAGE, PAGE + u(PAGE_SIZE)).and_then(|()| bench.flash.write(PAGE, &pattern()));
    bench.check("words written again", result.is_ok(), result);
    if unlocked {
        set_mode(found);
    }
    if bench.failures == 0 {
        let _ = writeln!(bench.log, "flash_ecc: all passed");
    } else {
        let _ = writeln!(bench.log, "flash_ecc: {} failures", bench.failures);
    }

    if ecc_on {
        // The last check: outside the driver, the fault is the
        // application's. The page is left written; the next run erases it.
        let _ = writeln!(bench.log, "last: word 1 read outside the driver, with the double fault; the board's HardFault report should follow:");
        bench.log.flush();
        set_mode(EccMode::On);
        inject(DOUBLE_READ_FAULT, word(1));
        bench.fresh();
        // SAFETY: inside PFM.
        let byte = unsafe { core::ptr::read_volatile((PFM_BASE + word(1)) as *const u8) };
        no_injection();
        let _ = writeln!(bench.log, "  WRONG: it read {byte:#04x} and went on");
        bench.failures += 1;
    }
    halt(&mut bench.log, bench.failures, led);
}

fn halt(log: &mut Log, failures: u32, mut led: Output<'static>) -> ! {
    log.flush();
    let period = if failures == 0 { 500 } else { 100 };
    loop {
        led.toggle();
        block_for(Duration::from_millis(period));
    }
}
