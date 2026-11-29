//! Durable reservations keep publication below half the lead's rolling quota.

use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Budget(Vec<(u64, u64)>);

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

pub(super) fn allowance() -> u64 {
    (malak::Limits::default().lead_calls_per_minute / 2) as u64
}

impl Budget {
    pub(super) fn blocked() -> Self {
        Self(vec![(now(), allowance())])
    }

    pub(super) fn remaining(&mut self, now: u64, allowance: u64) -> u64 {
        self.0.retain(|(at, _)| now.saturating_sub(*at) < 60_000);
        allowance.saturating_sub(
            self.0
                .iter()
                .fold(0_u64, |sum, (_, calls)| sum.saturating_add(*calls)),
        )
    }

    pub(super) fn reserve(&mut self, now: u64, allowance: u64, calls: u64) -> bool {
        if calls > self.remaining(now, allowance) {
            return false;
        }
        self.0.push((now, calls));
        true
    }
}
