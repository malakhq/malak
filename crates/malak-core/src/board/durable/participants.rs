//! Authority replay shared by restart and read-only participant inspection.

use crate::{Error, ParticipantId, ParticipantStatus, authority::Authority, journal_entry::Change};
use malak_journal::ReadOnlyJournal;
use std::{num::NonZeroUsize, path::Path, time::Duration};

/// Inspect saved participants without claiming or changing board state.
///
/// Returns the same public identity, fingerprint, grant and claim fields as
/// live status; connection counts are zero because this is a stored snapshot.
/// Opens existing journal files read-only, without taking custody, starting a
/// run, or changing files. Missing, incomplete, changing or invalid snapshots
/// return an error and must not be treated as an empty inventory. A successful
/// snapshot can become stale immediately and grants no authority to mutate it.
pub fn inspect_participants(state: impl AsRef<Path>) -> Result<Vec<ParticipantStatus>, Error> {
    let journal = ReadOnlyJournal::inspect(state).map_err(unknown)?;
    snapshot(&journal)
}

/// Inspect saved participants, retrying only concurrent journal changes.
///
/// `attempts` includes the first read; `delay` separates failed changing reads.
/// Incomplete or invalid snapshots fail immediately. Inspection remains
/// read-only and takes no custody. A successful result can become stale.
pub fn inspect_participants_with_retry(
    state: impl AsRef<Path>,
    attempts: NonZeroUsize,
    delay: Duration,
) -> Result<Vec<ParticipantStatus>, Error> {
    let journal = ReadOnlyJournal::inspect_with_retry(state, attempts, delay).map_err(unknown)?;
    snapshot(&journal)
}

pub(super) fn snapshot(journal: &ReadOnlyJournal) -> Result<Vec<ParticipantStatus>, Error> {
    let entries = || journal.accepted_entries().map_err(unknown);
    let (mut authority, first_run, local) = super::start::participant_prefix(entries()?)?;
    let mut mechanism = None;
    for (_, bytes) in entries()?.filter(|(at, _)| at.sequence > first_run) {
        let change = Change::decode(bytes)?;
        if let Change::Enrol {
            socket: Some(socket),
            ..
        } = &change
        {
            if !local {
                return Err(invalid());
            }
            match &mechanism {
                None => mechanism = Some(socket.mechanism.clone()),
                Some(expected) if *expected != socket.mechanism => return Err(invalid()),
                Some(_) => (),
            }
        }
        // A local lead may have no general participants yet.
        apply(
            &mut authority,
            change,
            local.then_some(mechanism.as_deref().unwrap_or("")),
        )?;
    }
    let mut participants: Vec<_> = authority
        .status()
        .iter()
        .map(ParticipantStatus::from)
        .collect();
    participants.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    Ok(participants)
}

/// Consume authority changes, returning unrelated changes to the caller.
pub(super) fn apply(
    authority: &mut Authority,
    change: Change,
    mechanism: Option<&str>,
) -> Result<Option<Change>, Error> {
    match change {
        Change::Enrol {
            id,
            name,
            grant,
            socket,
            enrolled_at_ms,
            ..
        } => {
            if authority.has_id(&id) || authority.check_name(&name).is_err() {
                return Err(invalid());
            }
            authority.insert(id.clone(), name, grant, enrolled_at_ms);
            if let Some(socket) = socket {
                if Some(socket.mechanism.as_str()) != mechanism
                    || socket
                        .record
                        .as_ref()
                        .is_some_and(|record| record.len() > crate::authority::MAX_RECORD)
                {
                    return Err(invalid());
                }
                authority
                    .require_new_key(&socket.key)
                    .map_err(|_| invalid())?;
                authority.register_socket(
                    &id,
                    Some(socket.key),
                    socket.place,
                    Some(socket.uid),
                    socket.record,
                );
                if let Some(session) = socket.session {
                    authority
                        .restore_claim(
                            &id,
                            crate::authority::ClaimChange::Event(crate::ClaimEvent::Issued {
                                at_ms: enrolled_at_ms.ok_or_else(invalid)?,
                                session,
                                issuer: ParticipantId::lead(),
                            }),
                        )
                        .map_err(|_| invalid())?;
                }
            }
        }
        Change::Claim(id, change) => authority
            .restore_claim(&id, change)
            .map_err(|_| invalid())?,
        Change::Grant(id, generation, grant, at_ms) => authority
            .restore_grant(&id, generation, grant, at_ms)
            .map_err(|_| invalid())?,
        Change::Revoke(id, at_ms) => {
            authority
                .revoke(&id, at_ms, || Ok(()))
                .map_err(|_| invalid())?;
        }
        Change::Rekey {
            id,
            generation,
            key,
            record,
            issue,
        } => {
            if mechanism.is_none() {
                return Err(invalid());
            }
            authority
                .restore_key(&id, generation, key, record)
                .map_err(|_| invalid())?;
            if let Some((session, at_ms)) = issue {
                authority.issue_session(&id, session, at_ms)?;
            }
        }
        Change::SocketRecord(id, generation, record) => {
            if mechanism.is_none() {
                return Err(invalid());
            }
            authority
                .restore_socket_record(&id, generation, record)
                .map_err(|_| invalid())?;
        }
        other => return Ok(Some(other)),
    }
    Ok(None)
}

fn invalid() -> Error {
    Error::unavailable("invalid saved participant inventory")
}

fn unknown(error: std::io::Error) -> Error {
    Error::unavailable(format!("participant inventory unknown: {error}"))
}
