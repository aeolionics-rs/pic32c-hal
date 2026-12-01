// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Which image to boot, from the boot state, the images there are, why the part reset and what
//! the application asked for.
//!
//! What happened to each image is told in [`Event`]s, each naming an image by its [`ImageId`]:
//! an update is [`Event::Requested`] after the new image is written; the bootloader adds
//! [`Event::Started`] each time it boots it on trial, and [`Event::Failed`] when a trial ended
//! without a confirmation; [`Event::Confirmed`] marks an image shown to work (or one gone back
//! to). The bootloader keeps no history of them, only the [`BootState`] they leave
//! ([`BootState::apply`]): the newest confirmed images, the trial and how often it started, and
//! the newest failed trials. The application never writes it: it asks the bootloader, through a
//! [`Request`] left for it across a reset, to start a trial or to confirm an image.
//!
//! [`Policy::decide`] takes the state, the images the bootloader found and checked good, why the
//! part reset and the request, if any, and gives the image to boot and the state to keep. The
//! rules:
//!
//! 1. Only an image in the list, at or above the policy's minimum version, is ever booted.
//! 2. What the state says about an image that is not in the list, or whose version is below the
//!    minimum version, is ignored, as is a request for one.
//! 3. If no bootable image is found from the state, then the first image with a valid version
//!    whose trial has not failed is booted.
//! 4. The newest event determines which image to boot: a trial requested after the newest
//!    confirmation runs, and a confirmation ends any trial.
//! 5. A `Confirmed` image boots.
//! 6. A `Failed` trial reverts to the previous `Confirmed` image, falling back to Rule 3.
//! 7. A trial may be `Requested` and each attempt to boot its image is recorded as `Started`.
//! 8. A `Started` trial that resets for a cause attributable to the application (such as crash or
//!    watchdog trigger) before it is `Confirmed` is recorded as `Failed`.
//! 9. A `Started` trial that resets for a cause not attributable to the application (such as
//!    by a power failure) may be re-attempted as determined by the Policy. If the retry limit is
//!    reached, the trial is recorded as `Failed`.
//!
//! The application's request is applied first, and the software reset that carries it is never
//! held against a trial, even when the request is ignored.
//!
//! If the list has the same image twice, the first in the list boots.
//! If no bootable image is found then the bootloader waits for a new image to be flashed by
//! external means.
//!
//! The state keeps the two newest distinct confirmed images and the two newest distinct failed
//! trials: on a part with two panels, as many images as there can be.

/// An image's identity, typically derived from a content hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageId(pub [u8; 16]);

/// An image the bootloader has found and validated, and where it is located: `at` is the caller's
/// identifier (a flash panel, an address), and [`Policy::decide`] never looks at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image<L> {
    pub id: ImageId,
    /// The image's version, for refusing old ones ([`Policy::min_version`]).
    pub version: u32,
    /// The location where the image is stored.
    pub at: L,
}

/// Something that happened to an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The updater wrote this image and asks for it to be tried out.
    Requested(ImageId),
    /// The bootloader booted this image on trial.
    Started(ImageId),
    /// This image's trial ended without a confirmation.
    Failed(ImageId),
    /// This image was confirmed: it runs from now on.
    Confirmed(ImageId),
}

impl Event {
    #[must_use]
    pub const fn id(self) -> ImageId {
        match self {
            Event::Requested(id) | Event::Started(id) | Event::Failed(id) | Event::Confirmed(id) => id,
        }
    }
}

/// What the application asks of the bootloader, across a reset ([`crate::mailbox`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Try out this image, which the application has written and checked.
    Trial(ImageId),
    /// This image works: keep it (the running one, or one to go back to).
    Confirm(ImageId),
}

impl Request {
    #[must_use]
    pub const fn id(self) -> ImageId {
        match self {
            Request::Trial(id) | Request::Confirm(id) => id,
        }
    }

    /// The event the request makes.
    #[must_use]
    pub const fn event(self) -> Event {
        match self {
            Request::Trial(id) => Event::Requested(id),
            Request::Confirm(id) => Event::Confirmed(id),
        }
    }
}

/// An image on trial, and how many times it has started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trial {
    pub id: ImageId,
    pub starts: u8,
}

/// What the bootloader keeps between boots: what the [`Event`]s so far leave, enough for
/// [`Policy::decide`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootState {
    /// The two newest distinct confirmed images, newest first.
    pub confirmed: [Option<ImageId>; 2],
    /// The trial asked for and not yet over.
    pub trial: Option<Trial>,
    /// The two newest distinct failed trials, newest first.
    pub failed: [Option<ImageId>; 2],
}

/// `id` moved, or put, at the front of `list`.
fn to_front(list: &mut [Option<ImageId>; 2], id: ImageId) {
    if list[0] != Some(id) {
        list[1] = list[0];
        list[0] = Some(id);
    }
}

impl BootState {
    /// The state after `event`.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Requested(id) => self.trial = Some(Trial { id, starts: 0 }),
            Event::Started(id) => {
                if let Some(trial) = self.trial.as_mut().filter(|t| t.id == id) {
                    trial.starts = trial.starts.saturating_add(1);
                }
            }
            Event::Failed(id) => {
                if self.trial.is_some_and(|t| t.id == id) {
                    self.trial = None;
                }
                to_front(&mut self.failed, id);
            }
            Event::Confirmed(id) => {
                self.trial = None;
                to_front(&mut self.confirmed, id);
            }
        }
    }
}

/// Why the device reset and entered the bootloader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetCause {
    /// Power came on.
    PowerOn,
    /// The supply dipped.
    BrownOut,
    /// The reset pin was activated.
    Pin,
    /// The watchdog fired.
    Watchdog,
    /// The software asked for it (or the core locked up).
    Software,
}

impl ResetCause {
    /// Whether this cause should end a trial.
    ///
    /// Power-related resets, such as initial power on or brownout, are not held against the
    /// trial image. Watchdog timeouts or crashes are.
    #[must_use]
    pub const fn ends_trial(self) -> bool {
        !matches!(self, ResetCause::PowerOn | ResetCause::BrownOut)
    }
}

/// The policy this bootloader uses to determine what can be booted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// The lowest image version that is allowed to boot; may be used to mitigate rollbacks to a
    /// version with a known vulnerability.
    pub min_version: u32,
    /// How many times a trial may start, power failures included, before it is deemed to have
    /// failed.
    pub max_starts: u32,
}

/// The Policy's decision: which image to boot, if any, and the state to keep.
#[derive(Debug, PartialEq, Eq)]
pub struct Decision<'a, L> {
    /// The image to boot, one of those passed in, or `None` to indicate there is nothing to run.
    pub boot: Option<&'a Image<L>>,
    /// The state to keep before booting: write it if it differs from the one passed in.
    pub state: BootState,
    /// The image to boot instead if `state` couldn't be kept: what the state before allows
    /// without its trial, so that a trial whose start wasn't recorded never runs.
    pub unrecorded: Option<&'a Image<L>>,
}

/// What the bootloader tells the image it boots ([`crate::mailbox`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    /// The image booted.
    pub booted: ImageId,
    /// If it's on trial, the times it has started, this one included.
    pub trial: Option<u8>,
    /// Another confirmed image in the list, if any: the one to go back to.
    pub previous: Option<ImageId>,
}

impl Policy {
    /// What to do after a reset for `cause`, given the application's `request`, the boot `state`
    /// and a list of candidate `images`, in the caller's order of preference. See the module's
    /// rules.
    pub fn decide<'a, L>(self, cause: ResetCause, request: Option<Request>, state: &BootState, images: &'a [Image<L>]) -> Decision<'a, L> {
        let usable = |id: ImageId| images.iter().find(|image| image.id == id && image.version >= self.min_version);
        let mut new = *state;

        // Rule 2: a request only for an image that's here.
        if let Some(request) = request.filter(|r| usable(r.id()).is_some()) {
            new.apply(request.event());
        }

        // Rules 7 to 9: a trial runs, or ends now. A reset that carries a request is deliberate,
        // even if the request is ignored.
        let ends_trial = cause.ends_trial() && request.is_none();
        let mut boot = None;
        if let Some(trial) = new.trial.filter(|t| usable(t.id).is_some()) {
            if (trial.starts > 0 && ends_trial) || u32::from(trial.starts) >= self.max_starts {
                new.apply(Event::Failed(trial.id));
            } else {
                new.apply(Event::Started(trial.id));
                boot = usable(trial.id);
            }
        }

        // Rules 5, 6 and 3.
        let boot = boot.or_else(|| self.settled(&new, None, images));
        let unrecorded = if new == *state { boot } else { self.settled(state, state.trial.map(|t| t.id), images) };
        Decision { boot, state: new, unrecorded }
    }

    /// The image `state` boots without its trial: the newest usable confirmed image, or the first
    /// usable image whose trial hasn't failed (nor is `untried`).
    fn settled<'a, L>(self, state: &BootState, untried: Option<ImageId>, images: &'a [Image<L>]) -> Option<&'a Image<L>> {
        let usable = |id: ImageId| images.iter().find(|image| image.id == id && image.version >= self.min_version);
        if let Some(image) = state.confirmed.iter().flatten().find_map(|&id| usable(id)) {
            return Some(image);
        }
        // Never the image whose trial failed newest, or the failed-trial loop comes back.
        let failed = state.failed.iter().flatten().copied().find(|&id| usable(id).is_some());
        images.iter().find(|i| i.version >= self.min_version && Some(i.id) != failed && Some(i.id) != untried)
    }

    /// What to tell `booted`, booted by a decision whose state is `state`.
    #[must_use]
    pub fn report<L>(self, booted: &Image<L>, state: &BootState, images: &[Image<L>]) -> Report {
        let usable = |id: ImageId| images.iter().any(|image| image.id == id && image.version >= self.min_version);
        Report {
            booted: booted.id,
            trial: state.trial.filter(|t| t.id == booted.id).map(|t| t.starts),
            previous: state.confirmed.iter().flatten().copied().find(|&id| id != booted.id && usable(id)),
        }
    }
}

#[cfg(test)]
mod tests;
