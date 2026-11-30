//! The owner's fixed credential-change event, with observed caller provenance.

use super::Board;
use crate::{Error, Grade, ParticipantId, SendRequest, record_fields::RecordSender};
use malak_layers::SenderPeer;
use sha2::{Digest, Sha256};
use std::sync::Arc;

impl Board {
    pub(super) fn post_credential_notice(
        &self,
        operation: &str,
        id: &ParticipantId,
        name: &crate::ParticipantName,
        outcome: &str,
        peer: &Arc<SenderPeer>,
    ) -> Result<(), Error> {
        if !["rekey", "revoke"].contains(&operation) || !["done", "failed"].contains(&outcome) {
            return Err(Error::refused(
                "invalid credential notice operation or outcome",
            ));
        }
        let person = self
            .table
            .check()
            .authority
            .status()
            .into_iter()
            .find(|person| person.id == *id && person.name == *name)
            .ok_or_else(|| Error::refused("credential notice participant does not match"))?;
        let caller = peer.trace.session.as_ref().map_or_else(
            || {
                format!(
                    "peer PID {}",
                    peer.trace
                        .pid
                        .map_or_else(|| "unavailable".into(), |pid| pid.to_string())
                )
            },
            |session| {
                format!(
                    "PID {}, start time {}, program {:?}",
                    session.identity.pid, session.identity.start_time, session.program
                )
            },
        );
        let body = format!(
            "Type: credentials changed\nOperation: {operation}\nParticipant ID: {id}\nParticipant name: {name}\nOutcome: {outcome}\nCaller: {caller}\n"
        );
        // Stable for retrying this result in the same native session, distinct
        // for later keys, revocations or callers. Only public facts are hashed.
        let mut digest = Sha256::new();
        digest.update(body.as_bytes());
        digest.update(person.fingerprint.as_deref().unwrap_or("").as_bytes());
        digest.update(person.times.revoked_at_ms.unwrap_or(0).to_be_bytes());
        let digest: [u8; 32] = digest.finalize().into();
        let message = format!(
            "malak:credentials:{:032x}",
            u128::from_be_bytes(digest[..16].try_into().unwrap())
        );
        let sender_id = crate::upgrade_notice::SENDER_ID.parse().unwrap();
        let sender_name = "owner".parse().unwrap();
        let sender = RecordSender {
            id: &sender_id,
            name: &sender_name,
            grade: Grade::Proven,
            peer: Some(peer),
            agent_session_id: None,
        };
        let content = SendRequest::note("rail", &message, body.as_bytes())
            .validate(&self.limits, sender.grade)?;
        self.persist_send(content, sender, |name| {
            self.table
                .check()
                .channels
                .get(name)
                .cloned()
                .ok_or_else(|| Error::unavailable("the rail channel is missing"))
        })?;
        Ok(())
    }
}
