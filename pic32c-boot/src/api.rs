// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the bootloader lets the running application call: a confirmation of its trial, made in
//! place, with no restart.
//!
//! A trial and going back to another image change which image runs, so they're requests through
//! the [`mailbox`](crate::mailbox) and a reset. A confirmation changes nothing that runs, only the
//! state, so the bootloader exports a routine for it instead, in an [`Api`] table at a fixed
//! address in its own flash. The application calls it like any function: it runs from the
//! bootloader's flash, on the application's stack, and writes the state with the bootloader's own
//! code, so the format is always the one the bootloader reads.
//!
//! The routine uses no static memory (the bootloader has none), so it touches nothing of the
//! application's but its stack. It blocks while it writes: an erase (some 20 ms on the PIC32CK)
//! and a record.
//!
//! For the routine to write the state, the bootloader leaves the state's two pages writable while
//! the application runs; the rest of its flash it protects and locks. A buggy application could
//! garble the state, which then reads as none; it can't touch the bootloader.
//!
//! The caller must hold the flash controller for the call: no other flash operation in progress
//! or started meanwhile.

use flashflip::PagePair;

use crate::decide::{Event, ImageId};
use crate::store::BootStore;

/// The table's first word.
pub const MAGIC: u32 = u32::from_le_bytes(*b"P32A");
/// The table's layout, which this crate reads and writes.
pub const VERSION: u32 = 1;

/// The bootloader's table of routines for the application.
#[repr(C)]
pub struct Api {
    /// [`MAGIC`].
    pub magic: u32,
    /// [`VERSION`].
    pub version: u32,
    /// Confirms the image whose 16-byte [`ImageId`] is at the pointer, if it's on trial: a
    /// [`Confirmed`] as a `u32`.
    pub confirm: unsafe extern "C" fn(id: *const [u8; 16]) -> u32,
}

/// What a confirmation did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Confirmed {
    /// The image was on trial, and is confirmed now.
    Confirmed = 0,
    /// The image isn't on trial (confirmed already, or not the trial's): nothing written.
    NotOnTrial = 1,
    /// The state couldn't be written, or read: the image is still on trial.
    Failed = 2,
}

impl Confirmed {
    /// The outcome a routine returned.
    #[must_use]
    pub const fn from_u32(code: u32) -> Self {
        match code {
            0 => Confirmed::Confirmed,
            1 => Confirmed::NotOnTrial,
            _ => Confirmed::Failed,
        }
    }
}

/// The confirmation, for the bootloader's routine: confirms `id` in `store` if it's on trial.
/// The state after is the one a confirmation request through the mailbox leaves.
pub fn confirm<P: PagePair>(store: &mut BootStore<P>, id: ImageId) -> Confirmed {
    let mut state = store.state();
    if !state.trial.is_some_and(|t| t.id == id) {
        return Confirmed::NotOnTrial;
    }
    state.apply(Event::Confirmed(id));
    match store.keep(&state) {
        Ok(()) => Confirmed::Confirmed,
        Err(_) => Confirmed::Failed,
    }
}

impl Api {
    /// The table at `at`, if one of this layout is there.
    ///
    /// # Safety
    ///
    /// `at` is readable for an [`Api`]'s size, aligned to 4, and holds the bootloader's table if
    /// [`MAGIC`] and [`VERSION`] say so.
    #[must_use]
    pub unsafe fn at(at: usize) -> Option<&'static Api> {
        let table = at as *const Api;
        // SAFETY: readable, as the caller promises.
        let (magic, version) = unsafe { ((&raw const (*table).magic).read_volatile(), (&raw const (*table).version).read_volatile()) };
        // SAFETY: the bootloader's table, as its magic and version say.
        (magic == MAGIC && version == VERSION).then(|| unsafe { &*table })
    }

    /// Confirms `id`, the running image, in place.
    ///
    /// # Safety
    ///
    /// The caller holds the flash controller: no flash operation in progress or started until
    /// this returns.
    #[must_use]
    pub unsafe fn confirm(&self, id: ImageId) -> Confirmed {
        // SAFETY: the bootloader's routine, with what it asks.
        Confirmed::from_u32(unsafe { (self.confirm)(&raw const id.0) })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use flashflip::testing::{TestPages, at_every_step};

    use super::*;
    use crate::decide::{BootState, Image, Policy, Request, ResetCause};

    type Pages = TestPages<32, 4096>;

    fn id(n: u8) -> ImageId {
        ImageId([n; 16])
    }

    const POLICY: Policy = Policy { min_version: 1, max_starts: 3 };

    /// Pages holding image 1 confirmed and image 2's trial started.
    fn on_trial() -> (Pages, [Image<usize>; 2]) {
        let images = [Image { id: id(1), version: 1, at: 0 }, Image { id: id(2), version: 1, at: 1 }];
        let mut pages = Pages::new();
        let mut state = BootState::default();
        for request in [Request::Confirm(id(1)), Request::Trial(id(2))] {
            state = POLICY.decide(ResetCause::Software, Some(request), &state, &images).state;
            BootStore::open(&mut pages).keep(&state).unwrap();
        }
        (pages, images)
    }

    #[test]
    fn confirms_as_the_mailbox_does() {
        let (mut pages, images) = on_trial();
        let before = BootStore::open(&mut pages).state();
        let by_mailbox = POLICY.decide(ResetCause::Software, Some(Request::Confirm(id(2))), &before, &images).state;
        assert_eq!(confirm(&mut BootStore::open(&mut pages), id(2)), Confirmed::Confirmed);
        let after = BootStore::open(&mut pages).state();
        assert_eq!(after, by_mailbox);
        // Then any reset boots it, confirmed.
        let d = POLICY.decide(ResetCause::Watchdog, None, &after, &images);
        assert_eq!((d.boot.map(|i| i.at), d.state), (Some(1), after));
    }

    #[test]
    fn only_the_trial_is_confirmed() {
        let (mut pages, _) = on_trial();
        let steps = pages.steps();
        for other in [id(1), id(3)] {
            assert_eq!(confirm(&mut BootStore::open(&mut pages), other), Confirmed::NotOnTrial);
        }
        assert_eq!(confirm(&mut BootStore::open(&mut pages), id(2)), Confirmed::Confirmed);
        let steps_after = pages.steps();
        assert!(steps_after > steps);
        assert_eq!(confirm(&mut BootStore::open(&mut pages), id(2)), Confirmed::NotOnTrial);
        assert_eq!(pages.steps(), steps_after, "nothing written once confirmed");
    }

    /// The power cut at every write and erase of a confirmation: the state is the trial's or the
    /// confirmed one, and the next boot boots the trial's image either way.
    #[test]
    fn a_power_cut_anywhere_in_a_confirmation() {
        let (mut pages, images) = on_trial();
        let before = BootStore::open(&mut pages).state();
        let mut cuts = Vec::new();
        at_every_step(
            &pages,
            |p| {
                confirm(&mut BootStore::open(p), id(2));
            },
            |mut p, cut| {
                let found = BootStore::open(&mut p).state();
                let confirmed = found.confirmed[0] == Some(id(2)) && found.trial.is_none();
                assert!(found == before || confirmed, "{cut:?}: {found:?}");
                let d = POLICY.decide(ResetCause::PowerOn, None, &found, &images);
                assert_eq!(d.boot.map(|i| i.at), Some(1), "{cut:?}");
                cuts.push(cut);
            },
        );
        assert!(!cuts.is_empty());
    }

    extern "C" fn fake(id: *const [u8; 16]) -> u32 {
        // SAFETY: the test passes a whole id.
        let id = unsafe { *id };
        match id {
            [2, ..] => Confirmed::Confirmed as u32,
            _ => Confirmed::NotOnTrial as u32,
        }
    }

    #[test]
    fn the_table_is_found_by_its_magic() {
        let table = Api { magic: MAGIC, version: VERSION, confirm: fake };
        // SAFETY: a table, readable.
        let found = unsafe { Api::at(&raw const table as usize) }.expect("the table");
        // SAFETY: no flash here.
        assert_eq!(unsafe { found.confirm(id(2)) }, Confirmed::Confirmed);
        // SAFETY: as above.
        assert_eq!(unsafe { found.confirm(id(3)) }, Confirmed::NotOnTrial);
        let old = Api {
            magic: MAGIC,
            version: VERSION + 1,
            confirm: fake,
        };
        // SAFETY: readable.
        assert!(unsafe { Api::at(&raw const old as usize) }.is_none());
        let none = [0xFFFF_FFFFu32; 4];
        // SAFETY: readable, and as big as a table.
        assert!(unsafe { Api::at(none.as_ptr() as usize) }.is_none());
        assert_eq!(Confirmed::from_u32(7), Confirmed::Failed);
    }
}
