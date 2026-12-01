//! Bound recovery work, then follow only newly accepted source positions.

use super::{super::Range, HOUR, typed};
use malak::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Cursor {
    creation: String,
    next: u64,
    backfill: Option<u64>,
}

impl Cursor {
    pub fn catch_up(
        &mut self,
        range: &Range,
        batch: usize,
        now: u64,
        mut read: impl FnMut(u64) -> Result<Option<Value>, Error>,
    ) -> Result<Vec<Value>, Error> {
        if self.creation != range.creation {
            *self = Self {
                creation: range.creation.clone(),
                next: range.head,
                backfill: (range.floor < range.head).then_some(range.head),
            };
        }
        let mut budget = batch;
        let mut notes = Vec::new();
        if let Some(end) = self.backfill {
            let end = end.min(range.head).max(range.floor);
            let start = end.saturating_sub(budget as u64).max(range.floor);
            self.backfill = (start > range.floor).then_some(start);
            for position in (start..end).rev() {
                budget -= 1;
                if let Some(note) = read(position)? {
                    if now.saturating_sub(typed::at_ms(&note)) >= HOUR {
                        self.backfill = None;
                        break;
                    }
                    notes.push(note);
                }
            }
        }
        if self.backfill.is_none() && budget > 0 {
            let start = self.next.max(range.floor).min(range.head);
            let end = start.saturating_add(budget as u64).min(range.head);
            for position in start..end {
                if let Some(note) = read(position)?
                    && now.saturating_sub(typed::at_ms(&note)) < HOUR
                {
                    notes.push(note);
                }
            }
            self.next = end;
        }
        Ok(notes)
    }

    pub fn retry_at(&self, range: &Range) -> Option<u64> {
        self.backfill
            .map(|end| end.saturating_sub(1).max(range.floor))
            .or_else(|| (self.next < range.head).then_some(self.next.max(range.floor)))
    }
}
