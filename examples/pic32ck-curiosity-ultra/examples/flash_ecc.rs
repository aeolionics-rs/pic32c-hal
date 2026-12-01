// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! `pic32c-hal`'s `flash` reads meeting ECC errors, made with the FCR's
//! fault injection (DS60001795 section 31.3.13) instead of a torn write, on
//! the first page of the `flash` example's scratch area (offset `0x1F_C000`,
//! panel 2).
//!
//! It prints the ECC mode the fuse (FUCFG6) chose. If `ECCUNLCK` allows, it
//! switches the FCR to ECC on (`ECCCTL` 0b00) for the tests, in the register
//! only, and puts the fuse's mode back at the end (a reset does too). If the
//! program stops right after "switching to ECC on", part of the image was
//! written without ECC (single writes) and a code fetch failed its check:
//! that's a finding, not a bug of the driver's. With the mode locked to
//! anything but on, only the bypass checks run.
//!
//! With ECC on:
//! 1. the rest of the page, erased, reads cleanly as `0xFF` (an erased word
//!    passes the check);
//! 2. four words written read back;
//! 3. a single fault injected in word 1: corrected and read back (`SERR`
//!    printed);
//! 4. a double fault injected in word 1: reading it is `Err(Ecc)`, without a
//!    fault, alone or within a longer read; words 0 and 2 read back;
//! 5. the injection off, straight after the error: word 1 reads back (the
//!    driver replaced the FCR's tagged read buffer and emptied the cache);
//! 6. the time to read the 4 KiB page, against bypass.
//!
//! In bypass: the double fault injected reads `Ok`, nothing reported (the
//! bits it reads are printed).
//!
//! Results go out over the virtual COM port; LED0 blinks slowly when all
//! passed, fast on a failure.
//!
//! On the GC01 (2026-12-01, fuse in bypass and unlocked, cache on) all pass:
//! a double error reaches the CPU through the CMCC as a precise bus error,
//! the image pyOCD wrote runs with ECC on, and the double fault in bypass
//! flips data bits 0 and 1. The 4 KiB page, uncached, reads in 294 µs
//! checked and 215 µs in bypass.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::time::Duration;

use cortex_m_rt::entry;
use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
use panic_halt as _;
use pic32c_hal::flash::{EccMode, Error, Flash, PAGE_SIZE, PFM_BASE, WORD_SIZE, ecc_mode};
use pic32c_hal::gpio::{Level, Output};
use pic32ck_curiosity_ultra::time;
use pic32ck_curiosity_ultra::uart::Uart;

pic32ck_curiosity_ultra::boot!();

/// The page under test: the first of the `flash` example's scratch pages.
const PAGE: u32 = 0x1F_C000;
/// The words written; the rest of the page stays erased.
const WORDS: usize = 4;

/// The FCR's registers this test uses beyond the driver's.
const FCR: usize = 0x4400_2000;
const INTFLAG: usize = FCR + 0x10;
const SERR: u32 = 1 << 0;
const DERR: u32 = 1 << 1;
const ECCCTRL: usize = FCR + 0x1C;
const ECCUNLCK: u32 = 1 << 6;
const ECCCTL: u32 = 0b11 << 4;
const FFLTCTRL: usize = FCR + 0x44;
const FLTEN: u32 = 1 << 1;
const FFLTPTR: usize = FCR + 0x48;
const FFLTADR: usize = FCR + 0x4C;
const FFLTSYN: usize = FCR + 0x58;
/// FFLTCTRL.FLTMD: a single (bit FLT1PTR) or double (FLT1PTR and FLT2PTR)
/// fault on reads.
const SINGLE_READ_FAULT: u32 = 0b100 << 12;
const DOUBLE_READ_FAULT: u32 = 0b101 << 12;
/// Fault pointers into the ECC calculation vector: V[3] is data bit 0, V[5]
/// data bit 1 (table 31-22).
const FAULT_BITS: u32 = 3 | (5 << 16);

fn reg(address: usize) -> u32 {
    // SAFETY: an FCR register, read whole.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn set_reg(address: usize, value: u32) {
    // SAFETY: an FCR register; nothing else in this program writes them.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

/// Sets ECCCTL, leaving the mode unlocked. ECCUNLCK reads 1 while the mode
/// can change, but a 1 written to it locks the mode until reset (seen on the
/// GC01), so it's written 0.
fn set_mode(mode: EccMode) {
    let bits = match mode {
        EccMode::On => 0b00,
        EccMode::Dynamic => 0b01,
        EccMode::DynamicNoBusError => 0b10,
        EccMode::Bypass => 0b11,
    };
    set_reg(ECCCTRL, (reg(ECCCTRL) & !(ECCCTL | ECCUNLCK)) | (bits << 4));
}

/// Injects `mode`'s fault on reads of the flash word at `offset`. FLTMD and
/// the pointers only change with FLTEN clear.
fn inject(mode: u32, offset: u32) {
    no_injection();
    set_reg(FFLTPTR, FAULT_BITS);
    set_reg(FFLTADR, PFM_BASE + offset);
    set_reg(FFLTCTRL, mode);
    set_reg(FFLTCTRL, mode | FLTEN);
}

/// Stops injecting. Only FLTEN is cleared: FLTMD 0 with FLTEN set would
/// lock fault injection out until reset.
fn no_injection() {
    set_reg(FFLTCTRL, reg(FFLTCTRL) & !FLTEN);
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
    log: Uart,
    failures: u32,
}

impl Bench<'_> {
    fn check(&mut self, what: &str, good: bool, detail: impl core::fmt::Debug) {
        let _ = writeln!(self.log, "  {what}: {}{detail:?}", if good { "" } else { "WRONG, " });
        self.failures += u32::from(!good);
    }

    /// Makes the next read of any word reach the flash: the CMCC emptied,
    /// and the FCR's read buffer moved to a word of another page.
    fn fresh(&mut self) {
        pic32c_hal::cache::invalidate();
        let _ = self.flash.read(PAGE - u(PAGE_SIZE), &mut [0; 4]);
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

        // 3. A single fault: corrected. SERR is set once ECCCTRL.SECCNT
        // single errors have passed (0 from the erased fuse).
        set_reg(INTFLAG, SERR | DERR);
        inject(SINGLE_READ_FAULT, word(1));
        let (result, good, _) = self.read_word(1);
        no_injection();
        let flags = reg(INTFLAG);
        set_reg(INTFLAG, SERR | DERR);
        self.check("single fault corrected", result.is_ok() && good, result);
        let _ = writeln!(self.log, "  INTFLAG {flags:#x}, FFLTSYN {:#010x}, SECCNT {}", reg(FFLTSYN), (reg(ECCCTRL) >> 8) & 0xFF);

        // 4. A double fault: an error, not a fault.
        inject(DOUBLE_READ_FAULT, word(1));
        let (result, _, _) = self.read_word(1);
        no_injection();
        self.check("double fault reads as Err(Ecc)", result == Err(Error::Ecc), (result, reg(FFLTSYN)));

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
        let flags = reg(INTFLAG);
        self.check("DERR left clear", flags & DERR == 0, flags);
        set_reg(INTFLAG, SERR | DERR);
    }

    fn in_bypass(&mut self) {
        let _ = writeln!(self.log, "bypass: {:?}, ECCCTRL {:#06x}", ecc_mode(), reg(ECCCTRL));
        inject(DOUBLE_READ_FAULT, word(1));
        let (result, good, data) = self.read_word(1);
        no_injection();
        let flags = reg(INTFLAG);
        set_reg(INTFLAG, SERR | DERR);
        self.check("double fault reads Ok, unchecked", result.is_ok(), (result, flags));
        let _ = writeln!(self.log, "  bits as read: first byte {:#04x} (written {:#04x}), {}", data[0], pattern()[WORD_SIZE], if good { "unchanged" } else { "changed" });
    }

    /// The µs a read of the whole page takes.
    fn page_read_time(&mut self) -> u64 {
        let mut page = [0; PAGE_SIZE];
        self.fresh();
        let start = time::micros();
        let _ = self.flash.read(PAGE, &mut page);
        time::micros() - start
    }
}

#[entry]
fn main() -> ! {
    let peripherals = pic32ck_curiosity_ultra::init();
    let led = Output::new(peripherals.PD20, Level::High);
    time::init(cortex_m::Peripherals::take().unwrap());
    let log = Uart::init(peripherals.SERCOM5, peripherals.PA24, peripherals.PA25);
    let mut bench = Bench {
        flash: Flash::new_blocking(peripherals.FCW),
        log,
        failures: 0,
    };

    let found = ecc_mode();
    let unlocked = reg(ECCCTRL) & ECCUNLCK != 0;
    let _ = writeln!(
        bench.log,
        "\npic32ck-curiosity-ultra flash_ecc: ECCCTRL {:#06x}: {found:?}, {}; cache {}",
        reg(ECCCTRL),
        if unlocked { "unlocked" } else { "locked" },
        if pic32c_hal::cache::is_enabled() { "on" } else { "off" }
    );
    no_injection();

    let result = bench.flash.erase(PAGE, PAGE + u(PAGE_SIZE)).and_then(|()| bench.flash.write(PAGE, &pattern()));
    bench.check("page erased, words written", result.is_ok(), result);

    if unlocked || found == EccMode::On {
        let _ = writeln!(bench.log, "switching to ECC on");
        bench.log.flush();
        set_mode(EccMode::On);
        let _ = writeln!(bench.log, "running with ECC on: {:?}", ecc_mode());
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
    if unlocked {
        set_mode(found);
    }

    let result = bench.flash.erase(PAGE, PAGE + u(PAGE_SIZE));
    bench.check("page erased again", result.is_ok(), result);
    if bench.failures == 0 {
        let _ = writeln!(bench.log, "flash_ecc: all passed");
    } else {
        let _ = writeln!(bench.log, "flash_ecc: {} failures", bench.failures);
    }
    bench.log.flush();
    halt(bench.failures, led);
}

fn halt(failures: u32, mut led: Output<'static>) -> ! {
    let period = if failures == 0 { 500 } else { 100 };
    loop {
        led.toggle();
        time::delay(Duration::from_millis(period));
    }
}
