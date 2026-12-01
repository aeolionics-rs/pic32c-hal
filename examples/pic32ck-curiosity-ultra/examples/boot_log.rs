// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! `pic32c-boot`'s boot state store on `pic32c-hal`'s flash, through flashflip-embedded-storage's
//! `Pages`, on two scratch pages of PFM clear of the program and of what other programs on the
//! bench boards keep in flash: the top page of panel 1 (offset `0x0F_F000`) and the third page
//! from the top of panel 2 (offset `0x1F_D000`; the one below the top is a gateway's).
//!
//! Each run opens the store as the last run left it and reports the state, then keeps 50 states
//! in turn (a trial requested, started, failed or confirmed, round and round: a flip at the first
//! and about every 40th), checking each reads back, opens the store again and checks the last.
//! Run it a few times to see it carry on across resets. The results go out over the virtual COM
//! port; LED0 blinks slowly when the check passed, fast if not.
//!
//! Run on its own, it writes BFM's first words (`boot!`): not on a board whose BFM holds
//! pic32c-boot's bootloader.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::time::Duration;

use cortex_m_rt::entry;
use flashflip_embedded_storage::Pages;
use panic_halt as _;
use pic32c_boot::store::BootStore;
use pic32c_boot::{Event, ImageId};
use pic32c_hal::flash::Flash;
use pic32c_hal::gpio::{Level, Output};
use pic32ck_curiosity_ultra::time;
use pic32ck_curiosity_ultra::uart::Uart;

pic32ck_curiosity_ultra::boot!();

const PAGES: [u32; 2] = [0x0F_F000, 0x1F_D000];
const CHANGES: u8 = 50;

#[entry]
fn main() -> ! {
    let peripherals = pic32ck_curiosity_ultra::init();
    time::init(cortex_m::Peripherals::take().unwrap());
    let mut led = Output::new(peripherals.PD20, Level::High);
    let mut log = Uart::init(peripherals.SERCOM5, peripherals.PA24, peripherals.PA25);
    let _ = writeln!(log, "\npic32ck-curiosity-ultra boot_log");

    let pages = Pages::new(Flash::new_blocking(peripherals.FCW), PAGES).expect("pages inside PFM, one erase unit each");
    let mut store = BootStore::open(pages);
    let mut state = store.state();
    let _ = writeln!(log, "the state: {state:?}");

    // This run's images: an id that differs from run to run.
    let run = state.confirmed[0].map_or(0, |id| id.0[0].wrapping_add(1));
    let mut failures = 0u32;
    for n in 0..CHANGES {
        let id = ImageId([run.wrapping_add(n / 4); 16]);
        let event = match n % 4 {
            0 => Event::Requested(id),
            1 => Event::Started(id),
            2 => Event::Failed(id),
            _ => Event::Confirmed(id),
        };
        state.apply(event);
        if let Err(e) = store.keep(&state) {
            let _ = writeln!(log, "change {n}: {e:?}");
            failures += 1;
        } else if store.state() != state {
            let _ = writeln!(log, "change {n}: kept {:?}, not {state:?}", store.state());
            failures += 1;
        }
    }

    let store = BootStore::open(store.into_inner());
    if store.state() != state {
        let _ = writeln!(log, "reopened: {:?}, not {state:?}", store.state());
        failures += 1;
    }
    let _ = writeln!(log, "kept {CHANGES} changes; {}", if failures == 0 { "PASS" } else { "FAIL" });

    let period = if failures == 0 { Duration::from_millis(500) } else { Duration::from_millis(100) };
    loop {
        led.toggle();
        time::delay(period);
    }
}
