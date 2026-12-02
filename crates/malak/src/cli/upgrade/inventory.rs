//! Read-only upgrade inventory with the board's bounded retry policy.

use crate::cli::config;
use malak::{Error, ParticipantStatus};
use serde::Deserialize;
use std::{num::NonZeroUsize, time::Duration};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct Options {
    inventory_attempts: NonZeroUsize,
    inventory_retry_delay_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            inventory_attempts: NonZeroUsize::new(5).expect("nonzero default"),
            inventory_retry_delay_ms: 100,
        }
    }
}

pub(in crate::cli) fn participants(board: &config::Board) -> Result<Vec<ParticipantStatus>, Error> {
    malak_core::inspect_participants_with_retry(
        &board.state,
        board.upgrade.inventory_attempts,
        Duration::from_millis(board.upgrade.inventory_retry_delay_ms),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_allow_five_reads_with_a_short_delay() {
        let options: Options = toml::from_str("").unwrap();
        assert_eq!(options.inventory_attempts.get(), 5);
        assert_eq!(options.inventory_retry_delay_ms, 100);
    }

    #[test]
    fn zero_attempts_is_invalid() {
        assert!(toml::from_str::<Options>("inventory_attempts = 0").is_err());
    }

    #[test]
    fn a_board_can_choose_one_read_without_a_delay() {
        let options: Options =
            toml::from_str("inventory_attempts = 1\ninventory_retry_delay_ms = 0").unwrap();
        assert_eq!(options.inventory_attempts.get(), 1);
        assert_eq!(options.inventory_retry_delay_ms, 0);
    }
}
