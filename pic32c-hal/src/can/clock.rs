// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! embassy-time as a channel's clock.

use core::time::Duration;

use embassy_time::Instant;

use super::Clock;

/// embassy-time as a channel's [`Clock`]: frames and events are stamped with
/// its [`Instant`]s. The time driver must be running, as it is after
/// [`init`](crate::init) with this HAL's (`time-driver`).
pub struct EmbassyClock;

impl Clock for EmbassyClock {
    type Instant = Instant;

    fn now() -> Instant {
        Instant::now()
    }

    /// A deadline past the end of embassy-time's count is its end.
    fn deadline(timeout: Duration) -> Instant {
        let timeout = u64::try_from(timeout.as_micros()).ok().and_then(embassy_time::Duration::try_from_micros);
        timeout.and_then(|timeout| Instant::now().checked_add(timeout)).unwrap_or(Instant::MAX)
    }

    fn has_passed(deadline: &Instant) -> bool {
        Instant::now() >= *deadline
    }
}
