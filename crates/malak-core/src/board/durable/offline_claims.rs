use crate::{
    ClaimState, Error, ParticipantId, ProcessIdentity, authority::Authority, journal_entry::Change,
};
use malak_journal::ReadOnlyJournal;
use std::{io::ErrorKind, path::Path};

/// Whether a stored active claim binds a native process or its session.
#[derive(Debug, Eq, PartialEq)]
pub enum SessionClaim {
    /// An active participant has a bound claim for this identity.
    Bound(ParticipantId),
    /// A complete snapshot has no active bound claim for this identity.
    Unbound,
    /// The readable journal has no completed first run and therefore no session enrolments.
    /// A journal truncated back before that run is indistinguishable.
    NeverRan,
    /// State could not be read completely and consistently. Never treat as unbound.
    Unknown,
}

/// Inspect saved session claims without taking board or store ownership.
///
/// Pass the same native session identity used for live STATUS classification.
/// Opens only existing journal files, read-only, without locking or advancing
/// generations. Missing state is unbound. A readable journal before its first
/// run has never run, including one truncated back to that prefix. Torn, changing
/// or unreadable state is unknown. The snapshot grants no custody and may be
/// stale when returned.
pub fn inspect_session_claim(state: impl AsRef<Path>, session: ProcessIdentity) -> SessionClaim {
    let state = state.as_ref();
    let journal = match ReadOnlyJournal::inspect(state) {
        Ok(journal) => journal,
        Err(error)
            if error.kind() == ErrorKind::NotFound
                && state
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == ErrorKind::NotFound) =>
        {
            return SessionClaim::Unbound;
        }
        Err(_) => return SessionClaim::Unknown,
    };
    claims(&journal, session).unwrap_or(SessionClaim::Unknown)
}

fn claims(journal: &ReadOnlyJournal, session: ProcessIdentity) -> Result<SessionClaim, Error> {
    let entries = || {
        journal
            .accepted_entries()
            .map_err(|error| Error::unavailable(format!("board journal: {error}")))
    };
    let Some(first_run) = super::start::first_run(entries()?)? else {
        return Ok(SessionClaim::NeverRan);
    };
    let mut authority = Authority::new(ParticipantId::lead(), None);
    for (_, bytes) in entries()?.filter(|(at, _)| at.sequence > first_run) {
        match Change::decode(bytes)? {
            Change::Enrol {
                id,
                name,
                grant,
                socket,
                enrolled_at_ms,
                ..
            } => {
                if authority.has_id(&id) || authority.check_name(&name).is_err() {
                    return Err(Error::unavailable("invalid stored participant"));
                }
                authority.insert(id.clone(), name, grant, enrolled_at_ms);
                if let Some(session) = socket.and_then(|socket| socket.session) {
                    authority.issue_session(
                        &id,
                        session,
                        enrolled_at_ms
                            .ok_or_else(|| Error::unavailable("missing claim issue time"))?,
                    )?;
                }
            }
            Change::Claim(id, change) => authority.restore_claim(&id, change)?,
            Change::Rekey {
                id,
                issue: Some((session, at_ms)),
                ..
            } => {
                authority.issue_session(&id, session, at_ms)?;
            }
            Change::Revoke(id, at_ms) => {
                authority.revoke(&id, at_ms, || Ok(()))?;
            }
            _ => {}
        }
    }
    let mut bound = authority
        .status()
        .into_iter()
        .filter(|person| {
            !person.revoked
                && person.claim.as_ref().is_some_and(|claim| {
                    claim.state == ClaimState::Bound && claim.session.process.identity == session
                })
        })
        .map(|person| person.id)
        .collect::<Vec<_>>();
    bound.sort_by(|left, right| {
        right
            .is_lead()
            .cmp(&left.is_lead())
            .then_with(|| left.as_str().cmp(right.as_str()))
    });
    Ok(bound
        .into_iter()
        .next()
        .map_or(SessionClaim::Unbound, SessionClaim::Bound))
}
