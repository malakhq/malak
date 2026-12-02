use super::*;

#[test]
fn a_failed_tail_prevents_another_auxiliary_snapshot() {
    let failure = OnceLock::new();
    let reason = Error::unavailable("the tail could not reconnect");
    failure.set(reason.clone()).unwrap();

    let result: Result<(), Error> = snapshot(&failure, || panic!("snapshot opened after the tail"));

    assert_eq!(result, Err(reason));
}

#[test]
fn a_tail_failure_during_a_snapshot_keeps_the_tails_reason() {
    let failure = OnceLock::new();
    let reason = Error::unavailable("the tail could not reconnect");

    let result: Result<(), Error> = snapshot(&failure, || {
        failure.set(reason.clone()).unwrap();
        Err(Error::unavailable("the auxiliary reader stopped"))
    });

    assert_eq!(result, Err(reason));
}
