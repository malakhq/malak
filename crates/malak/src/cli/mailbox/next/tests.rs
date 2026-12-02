use super::*;

#[test]
fn a_link_failure_during_a_snapshot_keeps_watching() {
    let failure = OnceLock::new();

    let result = snapshot(&failure, || {
        Err::<(), _>(Error::unavailable("link is closed"))
    });

    assert_eq!(result, Ok(None));
}

#[test]
fn a_closed_snapshot_attachment_keeps_watching() {
    let failure = OnceLock::new();

    let result = snapshot(&failure, || {
        Err::<(), _>(Error::refused(
            "the board closed the attachment. If this handover is in use by another session, re-issue it",
        ))
    });

    assert_eq!(result, Ok(None));
}

#[test]
fn a_refused_snapshot_still_reports_its_reason() {
    let failure = OnceLock::new();
    let reason = Error::refused("the snapshot is not authorized");

    let result = snapshot(&failure, || Err::<(), _>(reason.clone()));

    assert_eq!(result, Err(reason));
}

#[test]
fn a_failed_tail_prevents_another_auxiliary_snapshot() {
    let failure = OnceLock::new();
    let reason = Error::unavailable("the tail could not reconnect");
    failure.set(reason.clone()).unwrap();

    let result: Result<Option<()>, Error> =
        snapshot(&failure, || panic!("snapshot opened after the tail"));

    assert_eq!(result, Err(reason));
}

#[test]
fn a_tail_failure_during_a_snapshot_keeps_the_tails_reason() {
    let failure = OnceLock::new();
    let reason = Error::unavailable("the tail could not reconnect");

    let result: Result<Option<()>, Error> = snapshot(&failure, || {
        failure.set(reason.clone()).unwrap();
        Err(Error::unavailable("the auxiliary reader stopped"))
    });

    assert_eq!(result, Err(reason));
}
