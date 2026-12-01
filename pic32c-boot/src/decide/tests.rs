// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
extern crate std;
use Event::{Confirmed, Failed, Requested, Started};
use ResetCause::{BrownOut, Pin, PowerOn, Software, Watchdog};
use std::{format, vec, vec::Vec};

const POLICY: Policy = Policy { min_version: 1, max_starts: 3 };

fn id(n: u8) -> ImageId {
    ImageId([n; 16])
}

/// Image `n`, version 1, in panel `at`.
fn image(n: u8, at: char) -> Image<char> {
    Image { id: id(n), version: 1, at }
}

/// The state a history leaves, given newest first.
fn state_of(history: &[Event]) -> BootState {
    let mut state = BootState::default();
    for event in history.iter().rev() {
        state.apply(*event);
    }
    state
}

/// `event` after `history` (newest first).
fn then(event: Event, history: &[Event]) -> BootState {
    let mut state = state_of(history);
    state.apply(event);
    state
}

/// The panel booted and the state kept, after `history` (newest first).
fn run(policy: Policy, cause: ResetCause, request: Option<Request>, history: &[Event], images: &[Image<char>]) -> (Option<char>, BootState) {
    let d = policy.decide(cause, request, &state_of(history), images);
    (d.boot.map(|i| i.at), d.state)
}

#[test]
fn events_fold_into_the_state() {
    let s = state_of(&[Started(id(2)), Started(id(2)), Requested(id(2)), Confirmed(id(1))]);
    assert_eq!(s.confirmed, [Some(id(1)), None]);
    assert_eq!(s.trial, Some(Trial { id: id(2), starts: 2 }));
    // A start of another image than the trial's changes nothing.
    assert_eq!(then(Started(id(3)), &[Requested(id(2))]).trial, Some(Trial { id: id(2), starts: 0 }));
    // Confirmed ends the trial, Failed ends its own.
    assert_eq!(
        then(Confirmed(id(2)), &[Requested(id(2))]),
        BootState {
            confirmed: [Some(id(2)), None],
            ..BootState::default()
        }
    );
    assert_eq!(then(Failed(id(3)), &[Requested(id(2))]).trial, Some(Trial { id: id(2), starts: 0 }));
    // Two of each kept, newest first and distinct.
    let s = state_of(&[Confirmed(id(1)), Confirmed(id(3)), Confirmed(id(1)), Confirmed(id(2)), Failed(id(5)), Failed(id(4)), Failed(id(5))]);
    assert_eq!(s.confirmed, [Some(id(1)), Some(id(3))]);
    assert_eq!(s.failed, [Some(id(5)), Some(id(4))]);
}

#[test]
fn runs_the_confirmed_image() {
    let images = [image(1, 'A')];
    for cause in [PowerOn, Watchdog, Software] {
        let log = [Confirmed(id(1))];
        assert_eq!(run(POLICY, cause, None, &log, &images), (Some('A'), state_of(&log)), "{cause:?}");
    }
}

#[test]
fn starts_a_requested_trial() {
    // Running image 1 in A; image 2 written to B, then a software reset asking to start it.
    let log = [Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    let after = state_of(&[Started(id(2)), Requested(id(2)), Confirmed(id(1))]);
    assert_eq!(run(POLICY, Software, Some(Request::Trial(id(2))), &log, &images), (Some('B'), after));
    assert_eq!(after.trial, Some(Trial { id: id(2), starts: 1 }));
}

#[test]
fn a_request_for_an_image_not_here_is_ignored() {
    let log = [Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    for request in [Request::Trial(id(3)), Request::Confirm(id(3))] {
        assert_eq!(run(POLICY, Software, Some(request), &log, &images), (Some('A'), state_of(&log)), "{request:?}");
    }
    let old = Policy { min_version: 2, ..POLICY };
    let images = [Image { id: id(1), version: 2, at: 'A' }, image(2, 'B')];
    assert_eq!(run(old, Software, Some(Request::Trial(id(2))), &log, &images), (Some('A'), state_of(&log)));
}

#[test]
fn goes_back_when_a_trial_ends_unconfirmed() {
    let log = [Started(id(2)), Requested(id(2)), Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    for cause in [Pin, Watchdog, Software] {
        assert_eq!(run(POLICY, cause, None, &log, &images), (Some('A'), then(Failed(id(2)), &log)), "{cause:?}");
    }
}

#[test]
fn confirming_by_a_software_reset_doesnt_fail_the_trial() {
    let log = [Started(id(2)), Requested(id(2)), Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, Software, Some(Request::Confirm(id(2))), &log, &images), (Some('B'), then(Confirmed(id(2)), &log)));
    // Going back to image 1 from the trial ends it too, without failing it.
    let (boot, state) = run(POLICY, Software, Some(Request::Confirm(id(1))), &log, &images);
    assert_eq!((boot, state.trial, state.failed), (Some('A'), None, [None, None]));
}

#[test]
fn a_power_failure_restarts_a_trial_up_to_the_limit() {
    let images = [image(1, 'A'), image(2, 'B')];
    let mut log = vec![Started(id(2)), Requested(id(2)), Confirmed(id(1))];
    for cause in [PowerOn, BrownOut] {
        assert_eq!(run(POLICY, cause, None, &log, &images), (Some('B'), then(Started(id(2)), &log)), "{cause:?}");
    }
    log.insert(0, Started(id(2)));
    assert_eq!(run(POLICY, PowerOn, None, &log, &images), (Some('B'), then(Started(id(2)), &log)));
    // Three starts: the third power failure ends it.
    log.insert(0, Started(id(2)));
    assert_eq!(run(POLICY, PowerOn, None, &log, &images), (Some('A'), then(Failed(id(2)), &log)));
}

#[test]
fn a_confirmed_update_stays() {
    let log = [Confirmed(id(2)), Started(id(2)), Requested(id(2)), Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, Watchdog, None, &log, &images), (Some('B'), state_of(&log)));
}

#[test]
fn going_back_to_an_older_confirmed_image() {
    let log = [Confirmed(id(1)), Confirmed(id(2)), Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, PowerOn, None, &log, &images), (Some('A'), state_of(&log)));
}

#[test]
fn a_failed_trial_stays_failed() {
    let log = [Failed(id(2)), Started(id(2)), Requested(id(2)), Confirmed(id(1))];
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, PowerOn, None, &log, &images), (Some('A'), state_of(&log)));
    // Requested again, it's a new trial.
    let (boot, state) = run(POLICY, Software, Some(Request::Trial(id(2))), &log, &images);
    assert_eq!((boot, state.trial), (Some('B'), Some(Trial { id: id(2), starts: 1 })));
}

#[test]
fn skips_an_image_thats_gone() {
    // B was written over, and the request for its new image hasn't come yet.
    let log = [Confirmed(id(2)), Confirmed(id(1))];
    let images = [image(1, 'A'), image(3, 'B')];
    assert_eq!(run(POLICY, PowerOn, None, &log, &images), (Some('A'), state_of(&log)));
    // A trial whose image is gone isn't failed: there's nothing to fail.
    let log = [Started(id(3)), Requested(id(3)), Confirmed(id(1))];
    let images = [image(1, 'A')];
    assert_eq!(run(POLICY, Watchdog, None, &log, &images), (Some('A'), state_of(&log)));
}

#[test]
fn refuses_old_versions() {
    let policy = Policy { min_version: 2, ..POLICY };
    let old = Image { id: id(1), version: 1, at: 'A' };
    let new = Image { id: id(2), version: 2, at: 'B' };
    assert_eq!(run(policy, PowerOn, None, &[Confirmed(id(1))], &[old]).0, None);
    assert_eq!(run(policy, PowerOn, None, &[Confirmed(id(1)), Confirmed(id(2))], &[old, new]).0, Some('B'));
    assert_eq!(run(policy, PowerOn, None, &[], &[old]).0, None);
}

#[test]
fn a_first_image_is_a_trial() {
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, PowerOn, None, &[], &images), (Some('A'), BootState::default()));
    assert_eq!(run(POLICY, PowerOn, None, &[], &[]), (None, BootState::default()));
}

#[test]
fn nothing_to_run() {
    // The only image failed its trial, with nothing confirmed behind it: it doesn't get to be the
    // fallback.
    let images = [image(1, 'A')];
    let log = [Started(id(1)), Requested(id(1))];
    assert_eq!(run(POLICY, Watchdog, None, &log, &images), (None, then(Failed(id(1)), &log)));
    let log = [Failed(id(1)), Started(id(1)), Requested(id(1))];
    assert_eq!(run(POLICY, PowerOn, None, &log, &images).0, None);
    // With another image there, that one runs instead.
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, Watchdog, None, &[Started(id(1)), Requested(id(1))], &images).0, Some('B'));
}

#[test]
fn fallback_to_factory_if_nothing_to_run() {
    let images = [image(1, 'A'), image(2, 'B')];
    assert_eq!(run(POLICY, PowerOn, None, &[Confirmed(id(3))], &images).0, Some('A'));
}

#[test]
fn the_first_of_two_copies_boots() {
    let images = [image(1, 'B'), image(1, 'A')];
    assert_eq!(run(POLICY, PowerOn, None, &[Confirmed(id(1))], &images).0, Some('B'));
}

#[test]
fn the_reference_is_into_the_list() {
    let images = [image(1, 'A'), image(1, 'A')];
    let d = POLICY.decide(PowerOn, None, &state_of(&[Confirmed(id(1))]), &images);
    assert!(core::ptr::eq(d.boot.unwrap(), &raw const images[0]));
}

/// A trial whose start couldn't be kept doesn't run: the image before does.
#[test]
fn unrecorded_never_runs_a_trial() {
    let images = [image(1, 'A'), image(2, 'B')];
    let confirmed = state_of(&[Confirmed(id(1))]);
    let d = POLICY.decide(Software, Some(Request::Trial(id(2))), &confirmed, &images);
    assert_eq!((d.boot.map(|i| i.at), d.unrecorded.map(|i| i.at)), (Some('B'), Some('A')));
    // A power failure in a trial: its next start isn't kept either.
    let trial = state_of(&[Started(id(2)), Requested(id(2)), Confirmed(id(1))]);
    let d = POLICY.decide(PowerOn, None, &trial, &images);
    assert_eq!((d.boot.map(|i| i.at), d.unrecorded.map(|i| i.at)), (Some('B'), Some('A')));
    // With nothing confirmed, nor the trial's image as the fallback.
    let d = POLICY.decide(PowerOn, None, &state_of(&[Started(id(1)), Requested(id(1))]), &images);
    assert_eq!((d.boot.map(|i| i.at), d.unrecorded.map(|i| i.at)), (Some('A'), Some('B')));
    // Nothing to keep: the same image.
    let d = POLICY.decide(PowerOn, None, &confirmed, &images);
    assert_eq!((d.boot.map(|i| i.at), d.unrecorded.map(|i| i.at)), (Some('A'), Some('A')));
}

#[test]
fn reports_trial_and_previous() {
    let images = [image(1, 'A'), image(2, 'B')];
    let d = POLICY.decide(Software, Some(Request::Trial(id(2))), &state_of(&[Confirmed(id(1))]), &images);
    let report = POLICY.report(d.boot.unwrap(), &d.state, &images);
    assert_eq!(
        report,
        Report {
            booted: id(2),
            trial: Some(1),
            previous: Some(id(1))
        }
    );
    // Confirmed: no trial, and the other confirmed one to go back to.
    let state = state_of(&[Confirmed(id(2)), Confirmed(id(1))]);
    assert_eq!(
        POLICY.report(&images[1], &state, &images),
        Report {
            booted: id(2),
            trial: None,
            previous: Some(id(1))
        }
    );
    // A confirmed image that's gone isn't one to go back to.
    assert_eq!(POLICY.report(&images[1], &state, &images[1..]).previous, None);
}

/// An update's life, as a part would live it: the bootloader keeps what each decision says, and
/// the application confirms or doesn't.
#[test]
fn an_update_end_to_end() {
    let mut state = BootState::default();
    let mut images = vec![image(1, 'A')];
    let mut failures = 0;
    let mut boot = |state: &mut BootState, images: &[Image<char>], cause, request| {
        let d = POLICY.decide(cause, request, state, images);
        failures += d.state.failed.iter().flatten().count() - state.failed.iter().flatten().count();
        *state = d.state;
        d.boot.map(|i| i.at)
    };

    // As it left the programmer, then confirmed.
    assert_eq!(boot(&mut state, &images, PowerOn, None), Some('A'));
    assert_eq!(boot(&mut state, &images, Software, Some(Request::Confirm(id(1)))), Some('A'));
    // Image 2 written to B and requested; it hangs, and the watchdog resets the part.
    images.push(image(2, 'B'));
    assert_eq!(boot(&mut state, &images, Software, Some(Request::Trial(id(2)))), Some('B'));
    assert_eq!(boot(&mut state, &images, Watchdog, None), Some('A'));
    assert_eq!(boot(&mut state, &images, Watchdog, None), Some('A'));
    // Image 3 written over B; the power fails once during its trial, then it confirms.
    images[1] = image(3, 'B');
    assert_eq!(boot(&mut state, &images, Software, Some(Request::Trial(id(3)))), Some('B'));
    assert_eq!(boot(&mut state, &images, PowerOn, None), Some('B'));
    assert_eq!(boot(&mut state, &images, Software, Some(Request::Confirm(id(3)))), Some('B'));
    assert_eq!(boot(&mut state, &images, Pin, None), Some('B'));
    // Back to image 1 by choice.
    assert_eq!(boot(&mut state, &images, Software, Some(Request::Confirm(id(1)))), Some('A'));
    assert_eq!(failures, 1);
}

/// The decision the bootloader made when it kept a log instead of a state: the log of events,
/// newest first, walked until a record decides; the application appended its requests. Kept as
/// the oracle for [`decide`](Policy::decide), with one fix: a request for an image no longer
/// there still ends the trial before it. The walk skipped such an image's records altogether, so
/// once a newer trial's image was written over, an older trial's `Started` came back to life, and
/// a reset then failed the running image (and, with nothing confirmed, left nothing to boot).
fn walk(policy: Policy, cause: ResetCause, log: impl IntoIterator<Item = Event>, images: &[Image<usize>]) -> (Option<usize>, Option<Event>) {
    let usable = |id: ImageId| images.iter().position(|image| image.id == id && image.version >= policy.min_version);
    let mut append = None;
    if images.is_empty() {
        return (None, append);
    }
    let mut failed = None;
    let mut attempts = 0;
    let mut superseded = false;
    for record in log {
        let image_id = record.id();
        if usable(image_id).is_none() && matches!(record, Requested(_)) {
            superseded = true;
        }
        if let Some(image) = usable(image_id) {
            match record {
                Confirmed(_) => return (Some(image), append),
                _ if failed.is_some() => {}
                Failed(_) => failed = Some(image_id),
                _ if superseded => {}
                Started(_) => {
                    if cause.ends_trial() {
                        failed = Some(image_id);
                        append = Some(Failed(image_id));
                    } else {
                        attempts += 1;
                    }
                }
                Requested(_) => {
                    if attempts >= policy.max_starts {
                        failed = Some(image_id);
                        append = Some(Failed(image_id));
                        continue;
                    }
                    return (Some(image), Some(Started(image_id)));
                }
            }
        }
    }
    (images.iter().position(|i| i.version >= policy.min_version && failed != Some(i.id)), append)
}

/// A part with two panels, as both bootloaders see it: the log the old one kept, the state the
/// new one keeps.
#[derive(Clone, Debug)]
struct World {
    panels: [Option<(ImageId, u32)>; 2],
    running: Option<usize>,
    /// Oldest first.
    log: Vec<Event>,
    state: BootState,
    next: u8,
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Reset(ResetCause),
    /// An image of this version written into the panel not running, and maybe requested.
    Upload(u32, bool),
    /// The running image confirmed.
    Confirm,
    /// The image in the other panel confirmed.
    Revert,
}

impl World {
    fn images(&self) -> Vec<Image<usize>> {
        (0..2).filter_map(|at| self.panels[at].map(|(id, version)| Image { id, version, at })).collect()
    }

    /// The bootloaders after a reset for `cause`, with the application's request (which the old
    /// one's application appended to the log): they must agree. A request for an image that
    /// isn't there is ignored, and its reset, being deliberate, not held against a trial: the
    /// log's bootloader sees no record and a reset as harmless as a power failure.
    fn boot(&mut self, policy: Policy, cause: ResetCause, request: Option<Request>, ctx: &str) {
        let images = self.images();
        let mut old_cause = cause;
        if let Some(r) = request {
            if images.iter().any(|i| i.id == r.id() && i.version >= policy.min_version) {
                self.log.push(r.event());
            } else {
                old_cause = PowerOn;
            }
        }
        let (old, append) = walk(policy, old_cause, self.log.iter().rev().copied(), &images);
        self.log.extend(append);
        let d = policy.decide(cause, request, &self.state, &images);
        let new = d.boot.map(|i| images.iter().position(|j| core::ptr::eq(i, j)).expect("into the list"));
        assert_eq!(new, old, "{ctx}: {self:?}");
        self.state = d.state;
        self.running = d.boot.map(|i| i.at);
    }

    fn act(&mut self, policy: Policy, action: Action, ctx: &str) -> bool {
        let Some(running) = self.running else { return false };
        let other = 1 - running;
        match action {
            Action::Reset(cause) => self.boot(policy, cause, None, ctx),
            Action::Upload(version, request) => {
                let id = ImageId([self.next; 16]);
                self.next += 1;
                self.panels[other] = Some((id, version));
                if request {
                    self.boot(policy, Software, Some(Request::Trial(id)), ctx);
                }
            }
            Action::Confirm => {
                let (id, _) = self.panels[running].expect("an image runs");
                self.boot(policy, Software, Some(Request::Confirm(id)), ctx);
            }
            Action::Revert => {
                let Some((id, _)) = self.panels[other] else { return false };
                self.boot(policy, Software, Some(Request::Confirm(id)), ctx);
            }
        }
        true
    }
}

/// Every history of up to five actions from a part as it left the programmer (image 1 in panel
/// 1): resets of every cause, uploads (requested or not, of a usable version or too old),
/// confirmations and going back. After each boot, the bootloader on the state boots what the one
/// on the log did.
#[test]
fn agrees_with_the_log_on_every_short_history() {
    let actions: Vec<Action> = [PowerOn, BrownOut, Pin, Watchdog, Software]
        .map(Action::Reset)
        .into_iter()
        .chain([Action::Upload(1, true), Action::Upload(0, true), Action::Upload(1, false), Action::Upload(0, false), Action::Confirm, Action::Revert])
        .collect();
    let mut histories = 0;
    for policy in [Policy { min_version: 1, max_starts: 2 }, Policy { min_version: 1, max_starts: 1 }] {
        let mut start = World {
            panels: [Some((id(1), 1)), None],
            running: None,
            log: Vec::new(),
            state: BootState::default(),
            next: 2,
        };
        start.boot(policy, PowerOn, None, "first boot");
        let mut frontier = vec![(start, Vec::<Action>::new())];
        for _ in 0..5 {
            let mut next = Vec::new();
            for (world, done) in &frontier {
                for action in &actions {
                    let mut world = world.clone();
                    let mut path = done.clone();
                    path.push(*action);
                    if world.act(policy, *action, &format!("{policy:?} {path:?}")) {
                        histories += 1;
                        next.push((world, path));
                    }
                }
            }
            frontier = next;
        }
    }
    assert!(histories > 100_000, "{histories}");
}
