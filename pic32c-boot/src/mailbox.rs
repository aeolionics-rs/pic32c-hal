// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The bootloader and the application it boots, talking through [`SIZE`] bytes of SRAM that a
//! software reset leaves alone.
//!
//! - **The application asks** for a [`Request`] (a trial of the image it wrote, or a
//!   confirmation) by [`write`]ing it, then resets the part by software. The bootloader reads
//!   the mailbox only after a software reset, and empties it before acting on it.
//! - **The bootloader tells** the image it boots what it decided, in a [`Report`], written just
//!   before the jump. The application reads it ([`Message::decode`]) at start, before writing a
//!   request.
//!
//! Nothing in the application writes the boot state itself: a confirmation of its trial, which
//! changes nothing that runs, goes through the routine the bootloader exports ([`crate::api`])
//! instead, with no restart. A request to confirm through the mailbox still works, for another
//! image (going back to it) or the running one.
//!
//! # Where
//!
//! The mailbox is the top [`SIZE`] bytes of SRAM ([`at_top_of`]), left out of both programs'
//! RAM in their linker scripts. On the PIC32CK the boot ROM clears only SRAM's first 2 KiB, and
//! a program's startup zeroes SRAM only up to its stack.
//!
//! After power-on SRAM holds random bits, and on a part whose SRAM has ECC a read may then meet a
//! double error, a bus fault. A reader that can't be sure the mailbox was written since
//! power-on (the bootloader after a debugger's reset, an application run without the
//! bootloader) reads it through pic32c-hal's `ram::read_without_ecc`, which never faults (the
//! PIC32CK parts pic32c-hal supports have no SRAM ECC). Garbage then fails the check below.
//!
//! # Format
//!
//! Sixteen little-endian words: [`MAGIC`]; the kind (1 a trial request, 2 a confirmation
//! request, 3 a report) in bits 0 to 7, for a report bit 8 set if the image is on trial and its
//! start count in bits 16 to 23; the image's [`ImageId`] in words 2 to 5; for a report, the
//! image to go back to in words 6 to 9, with bit 9 of word 1 set if there is one; zeros; and in
//! word 15 the CRC-32 of words 0 to 14.

use crate::decide::{ImageId, Report, Request};

/// The mailbox's size.
pub const SIZE: usize = 64;
/// Its words.
pub const WORDS: usize = SIZE / 4;
/// The first word of every message.
pub const MAGIC: u32 = u32::from_le_bytes(*b"P32M");
/// An empty mailbox.
pub const EMPTY: [u32; WORDS] = [0; WORDS];

const TRIAL: u32 = 1;
const CONFIRM: u32 = 2;
const REPORT: u32 = 3;
const ON_TRIAL: u32 = 1 << 8;
const HAS_PREVIOUS: u32 = 1 << 9;

/// What a mailbox holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Request(Request),
    Report(Report),
}

/// The mailbox's address in an SRAM ending at `end` (one past its last byte).
#[must_use]
pub const fn at_top_of(end: usize) -> usize {
    end - SIZE
}

fn put_id(words: &mut [u32], id: ImageId) {
    for (word, bytes) in words.iter_mut().zip(id.0.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*bytes);
    }
}

fn get_id(words: &[u32]) -> ImageId {
    let mut id = [0; 16];
    for (bytes, word) in id.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *bytes = word.to_le_bytes();
    }
    ImageId(id)
}

fn crc(words: &[u32]) -> u32 {
    let mut bytes = [0; SIZE - 4];
    for (b, w) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *b = w.to_le_bytes();
    }
    flashflip::crc32(&bytes)
}

impl Message {
    /// The message as the mailbox's words.
    #[must_use]
    pub fn encode(&self) -> [u32; WORDS] {
        let mut words = EMPTY;
        words[0] = MAGIC;
        match *self {
            Message::Request(Request::Trial(id)) => {
                words[1] = TRIAL;
                put_id(&mut words[2..6], id);
            }
            Message::Request(Request::Confirm(id)) => {
                words[1] = CONFIRM;
                put_id(&mut words[2..6], id);
            }
            Message::Report(report) => {
                words[1] = REPORT;
                if let Some(starts) = report.trial {
                    words[1] |= ON_TRIAL | (u32::from(starts) << 16);
                }
                put_id(&mut words[2..6], report.booted);
                if let Some(previous) = report.previous {
                    words[1] |= HAS_PREVIOUS;
                    put_id(&mut words[6..10], previous);
                }
            }
        }
        words[WORDS - 1] = crc(&words[..WORDS - 1]);
        words
    }

    /// The message in `words`, if they hold a whole one.
    #[must_use]
    pub fn decode(words: &[u32; WORDS]) -> Option<Self> {
        if words[0] != MAGIC || words[WORDS - 1] != crc(&words[..WORDS - 1]) {
            return None;
        }
        let id = get_id(&words[2..6]);
        match words[1] & 0xFF {
            TRIAL => Some(Message::Request(Request::Trial(id))),
            CONFIRM => Some(Message::Request(Request::Confirm(id))),
            REPORT => Some(Message::Report(Report {
                booted: id,
                #[expect(clippy::cast_possible_truncation, reason = "the byte the count was put in")]
                trial: (words[1] & ON_TRIAL != 0).then_some((words[1] >> 16) as u8),
                previous: (words[1] & HAS_PREVIOUS != 0).then(|| get_id(&words[6..10])),
            })),
            _ => None,
        }
    }
}

/// Writes `message` into the mailbox at `at`, a word at a time (so that SRAM with ECC stores whole
/// words, never reading what was there).
///
/// # Safety
///
/// `at` is the mailbox, [`SIZE`] bytes of SRAM aligned to 4, used for nothing else.
pub unsafe fn write(at: *mut u32, message: &Message) {
    for (i, word) in message.encode().into_iter().enumerate() {
        // SAFETY: inside the mailbox, as the caller promises.
        unsafe { at.add(i).write_volatile(word) };
    }
}

/// Empties the mailbox at `at`, a word at a time.
///
/// # Safety
///
/// As [`write`].
pub unsafe fn clear(at: *mut u32) {
    for i in 0..WORDS {
        // SAFETY: inside the mailbox, as the caller promises.
        unsafe { at.add(i).write_volatile(0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> ImageId {
        ImageId(core::array::from_fn(|i| n.wrapping_add(u8::try_from(i).unwrap())))
    }

    #[test]
    fn messages_round_trip() {
        let messages = [
            Message::Request(Request::Trial(id(1))),
            Message::Request(Request::Confirm(id(2))),
            Message::Report(Report { booted: id(3), trial: None, previous: None }),
            Message::Report(Report {
                booted: id(4),
                trial: Some(0),
                previous: Some(id(5)),
            }),
            Message::Report(Report {
                booted: id(6),
                trial: Some(255),
                previous: None,
            }),
        ];
        for m in messages {
            assert_eq!(Message::decode(&m.encode()), Some(m), "{m:?}");
        }
    }

    #[test]
    fn garbage_is_no_message() {
        assert_eq!(Message::decode(&EMPTY), None);
        assert_eq!(Message::decode(&[u32::MAX; WORDS]), None);
        let whole = Message::Request(Request::Confirm(id(7))).encode();
        // Any bit flipped is caught.
        for bit in 0..SIZE * 8 {
            let mut bad = whole;
            bad[bit / 32] ^= 1 << (bit % 32);
            assert_eq!(Message::decode(&bad), None, "bit {bit}");
        }
        // An unknown kind, sealed.
        let mut unknown = whole;
        unknown[1] = 9;
        unknown[WORDS - 1] = crc(&unknown[..WORDS - 1]);
        assert_eq!(Message::decode(&unknown), None);
    }

    #[test]
    fn write_and_clear_go_by_word() {
        let mut mailbox = [0xDEAD_BEEFu32; WORDS];
        let m = Message::Request(Request::Trial(id(8)));
        // SAFETY: the mailbox is this array.
        unsafe { write(mailbox.as_mut_ptr(), &m) };
        assert_eq!(Message::decode(&mailbox), Some(m));
        // SAFETY: as above.
        unsafe { clear(mailbox.as_mut_ptr()) };
        assert_eq!(mailbox, EMPTY);
    }

    #[test]
    fn at_the_top_of_sram() {
        assert_eq!(at_top_of(0x2008_0000), 0x2007_FFC0);
    }
}
