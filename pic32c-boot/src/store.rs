// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The boot state in two pages of flash, with flashflip's settings.
//!
//! - **One key holds the whole [`BootState`]**, so every change to it is one record, whole or
//!   not there: a confirmation that also ends a trial never lands half done.
//! - **Each page's snapshot carries the state**, so what was confirmed any number of boots ago
//!   survives every flip, as it wouldn't in a log that erases its older page.
//! - **A boot that changes nothing writes nothing.** One that does writes one record; the first
//!   change after opening (each boot's, then) erases the other page first and starts it with the
//!   state. A failed write is tried once more on the other page.
//! - **Power cuts:** opening only reads, and a cut loses at most the change being written.
//!
//! The value, [`STATE_LEN`] bytes: a format version (1), a byte of flags saying which entries are
//! there (bits 0 and 1 the confirmed images, 2 the trial, 3 and 4 the failed trials), the
//! trial's start count, a zero, then five 16-byte [`ImageId`]s: the two confirmed images, the
//! trial's and the two failed trials', each zeros if not there. A value in another format reads
//! as no state; the next change writes over it.

use flashflip::settings::{Error, Settings};
use flashflip::{Key, PagePair, State};

use crate::decide::{BootState, ImageId, Trial};

/// The state's key, the only one.
const STATE: Key = Key(1);
/// The format this crate writes.
const FORMAT: u8 = 1;
/// The value's length.
pub const STATE_LEN: usize = 4 + 5 * 16;
/// The store's buffer: a record holding the value, in flash words of up to 32 bytes.
pub const BUFFER: usize = flashflip::record::size(STATE_LEN, 32);

impl BootState {
    /// The state as the store keeps it.
    #[must_use]
    pub fn encode(&self) -> [u8; STATE_LEN] {
        let mut bytes = [0; STATE_LEN];
        bytes[0] = FORMAT;
        let ids = [self.confirmed[0], self.confirmed[1], self.trial.map(|t| t.id), self.failed[0], self.failed[1]];
        for (n, id) in ids.iter().enumerate() {
            if let Some(id) = id {
                bytes[1] |= 1 << n;
                bytes[4 + 16 * n..4 + 16 * (n + 1)].copy_from_slice(&id.0);
            }
        }
        bytes[2] = self.trial.map_or(0, |t| t.starts);
        bytes
    }

    /// The state in `bytes`, if they hold one of this format.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != STATE_LEN || bytes[0] != FORMAT {
            return None;
        }
        let id = |n: usize| {
            (bytes[1] & (1 << n) != 0).then(|| {
                let mut id = [0; 16];
                id.copy_from_slice(&bytes[4 + 16 * n..4 + 16 * (n + 1)]);
                ImageId(id)
            })
        };
        Some(BootState {
            confirmed: [id(0), id(1)],
            trial: id(2).map(|id| Trial { id, starts: bytes[2] }),
            failed: [id(3), id(4)],
        })
    }
}

/// The store's live value.
#[derive(Default)]
struct Live {
    state: BootState,
    /// Whether the pages hold a value (of this format or not).
    stored: bool,
}

impl State for Live {
    fn apply(&mut self, key: Key, value: Option<&[u8]>) {
        if key == STATE {
            self.stored = value.is_some();
            self.state = value.and_then(BootState::decode).unwrap_or_default();
        }
    }

    fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.stored.then_some(STATE).into_iter()
    }

    fn value(&self, key: Key, buf: &mut [u8]) -> Option<usize> {
        if key != STATE || !self.stored {
            return None;
        }
        buf.get_mut(..STATE_LEN)?.copy_from_slice(&self.state.encode());
        Some(STATE_LEN)
    }
}

/// The boot state in two pages.
pub struct BootStore<P> {
    settings: Settings<P, Live, BUFFER>,
}

impl<P: PagePair> BootStore<P> {
    /// The state in `pages`, as the last power cut left it: none yet is the default. Opening only
    /// reads.
    pub fn open(pages: P) -> Self {
        Self {
            settings: Settings::open(pages, Live::default()),
        }
    }

    /// The state kept.
    pub fn state(&self) -> BootState {
        self.settings.state().state
    }

    /// Keep `state`: nothing is written if it's the one kept.
    ///
    /// # Errors
    ///
    /// flashflip's: the write failed on both pages. The state before is kept, and this one may or
    /// may not be: the next open says which.
    pub fn keep(&mut self, state: &BootState) -> Result<(), Error<P::Error>> {
        if *state == self.state() {
            return Ok(());
        }
        self.settings.set(STATE, &state.encode())
    }

    /// The pages, back.
    pub fn into_inner(self) -> P {
        self.settings.into_inner().0
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use flashflip::testing::{TestPages, at_every_step};

    use super::*;
    use crate::decide::{Event, Image, Policy, Request, ResetCause};

    /// Pages as on the PIC32CK: 4 KiB, 32-byte words.
    type Pages = TestPages<32, 4096>;

    fn id(n: u8) -> ImageId {
        ImageId([n; 16])
    }

    fn state(events: &[Event]) -> BootState {
        let mut state = BootState::default();
        for e in events {
            state.apply(*e);
        }
        state
    }

    #[test]
    fn states_round_trip() {
        let states = [
            BootState::default(),
            state(&[Event::Confirmed(id(1))]),
            state(&[Event::Confirmed(id(1)), Event::Confirmed(id(2)), Event::Requested(id(3)), Event::Started(id(3)), Event::Started(id(3))]),
            state(&[Event::Requested(id(4)), Event::Failed(id(4)), Event::Requested(id(5)), Event::Failed(id(5)), Event::Requested(id(6))]),
        ];
        for s in states {
            assert_eq!(BootState::decode(&s.encode()), Some(s));
        }
        assert_eq!(BootState::decode(&[0; STATE_LEN]), None);
        assert_eq!(BootState::decode(&[1; STATE_LEN - 1]), None);
    }

    #[test]
    fn the_record_fits_three_words() {
        assert_eq!(BUFFER, 96);
    }

    #[test]
    fn keeps_and_reopens() {
        let mut pages = Pages::new();
        let mut store = BootStore::open(&mut pages);
        assert_eq!(store.state(), BootState::default());
        let s = state(&[Event::Confirmed(id(1)), Event::Requested(id(2)), Event::Started(id(2))]);
        store.keep(&s).unwrap();
        assert_eq!(store.state(), s);
        assert_eq!(BootStore::open(&mut pages).state(), s);
        assert_eq!(pages.violations(), &[] as &[std::string::String]);
    }

    #[test]
    fn keeping_the_same_state_writes_nothing() {
        let mut pages = Pages::new();
        BootStore::open(&mut pages).keep(&BootState::default()).unwrap();
        assert_eq!(pages.steps(), 0);
        let s = state(&[Event::Confirmed(id(1))]);
        BootStore::open(&mut pages).keep(&s).unwrap();
        let steps = pages.steps();
        BootStore::open(&mut pages).keep(&s).unwrap();
        assert_eq!(pages.steps(), steps);
    }

    /// A confirmation survives any number of boots that change the state, each of which erases a
    /// page: what a log that erases its older page at each boot's first append loses.
    #[test]
    fn a_confirmation_survives_flips() {
        let mut pages = Pages::new();
        let mut s = state(&[Event::Confirmed(id(1))]);
        BootStore::open(&mut pages).keep(&s).unwrap();
        for _ in 0..5 {
            s.apply(Event::Requested(id(2)));
            BootStore::open(&mut pages).keep(&s).unwrap();
            s.apply(Event::Started(id(2)));
            BootStore::open(&mut pages).keep(&s).unwrap();
            s.apply(Event::Failed(id(2)));
            BootStore::open(&mut pages).keep(&s).unwrap();
        }
        let kept = BootStore::open(&mut pages).state();
        assert_eq!(kept.confirmed[0], Some(id(1)));
        assert_eq!(kept, s);
        assert_eq!(pages.violations(), &[] as &[std::string::String]);
    }

    /// The power cut at every write and erase of a boot, each way a write tears: opened again,
    /// the state is the one before or the one after, no word was written twice, and the next boot
    /// decides as the bootloader would from that state.
    #[test]
    fn a_power_cut_anywhere_in_a_boot() {
        let policy = Policy { min_version: 1, max_starts: 3 };
        let images = [Image { id: id(1), version: 1, at: 0 }, Image { id: id(2), version: 1, at: 1 }];
        let boot = |pages: &mut Pages, cause, request| {
            let mut store = BootStore::open(pages);
            let d = policy.decide(cause, request, &store.state(), &images);
            let _ = store.keep(&d.state);
            d.state
        };
        // A history leaving pages part full, on both pages.
        let mut pages = Pages::new();
        for (cause, request) in [
            (ResetCause::PowerOn, None),
            (ResetCause::Software, Some(Request::Confirm(id(1)))),
            (ResetCause::Software, Some(Request::Trial(id(2)))),
            (ResetCause::PowerOn, None),
        ] {
            boot(&mut pages, cause, request);
        }
        let before = BootStore::open(&mut pages).state();
        // With reads of torn words failing too, as ECC flash's may.
        for (ecc, (cause, request)) in [false, true]
            .into_iter()
            .flat_map(|ecc| [(ResetCause::Watchdog, None), (ResetCause::PowerOn, None), (ResetCause::Software, Some(Request::Confirm(id(2))))].map(|c| (ecc, c)))
        {
            pages.fail_torn_reads(ecc);
            let after = boot(&mut pages.clone(), cause, request);
            assert_ne!(after, before, "{cause:?}: the boot changes the state");
            let mut cuts = Vec::new();
            at_every_step(
                &pages,
                |p| {
                    boot(p, cause, request);
                },
                |mut p, cut| {
                    let found = BootStore::open(&mut p).state();
                    assert!(found == before || found == after, "{ecc} {cause:?} {cut:?}: {found:?}");
                    // The next boot goes on from there, writing no word twice.
                    boot(&mut p, ResetCause::PowerOn, None);
                    assert!(p.violations().is_empty(), "{ecc} {cause:?} {cut:?}: {:?}", p.violations());
                    cuts.push(cut);
                },
            );
            assert!(!cuts.is_empty());
        }
    }
}
