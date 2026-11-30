use super::*;

fn notice(rid: u64, extra: Option<(&str, &str)>) -> Bytes {
    encode_frame(
        rid,
        "CREDENTIAL_NOTICE",
        4 + usize::from(extra.is_some()),
        |out| {
            for (key, value) in [
                ("operation", "rekey"),
                ("id", "lead"),
                ("name", "lead"),
                ("outcome", "done"),
            ]
            .into_iter()
            .chain(extra)
            {
                out.str(key).unwrap().str(value).unwrap();
            }
        },
        &[],
    )
    .unwrap()
}

#[test]
fn credential_notice_is_a_fixed_owner_record_on_rail() {
    let mut fixture = Fixture::new(uid());
    fixture.board.create_channel("rail").unwrap();
    let (opening, mut caller) = fixture.protected(Entrance::Owner);
    let mut owner = opening.owner_requests().unwrap();

    assert_eq!(
        fixture
            .owner_request(&mut owner, &mut caller, notice(1, None))
            .op(),
        "OK"
    );

    let crate::GetReply::Message(message) = fixture.board.lead().get("rail", 1).unwrap() else {
        panic!("missing notice");
    };
    assert_eq!(message.sender.as_str(), crate::upgrade_notice::SENDER_ID);
    assert_eq!(message.sender_name.as_str(), "owner");
    let body = std::str::from_utf8(&message.body).unwrap();
    assert!(body.starts_with("Type: credentials changed\nOperation: rekey\nParticipant ID: lead\nParticipant name: lead\nOutcome: done\nCaller: "), "{body}");
}

#[test]
fn credential_notice_rejects_free_text_and_a_chosen_destination() {
    let mut fixture = Fixture::new(uid());
    fixture.board.create_channel("rail").unwrap();
    let (opening, mut caller) = fixture.protected(Entrance::Owner);
    let mut owner = opening.owner_requests().unwrap();

    for (rid, extra) in [
        (1, ("channel", "questions")),
        (2, ("text", "arbitrary text")),
    ] {
        let reply = fixture.owner_request(&mut owner, &mut caller, notice(rid, Some(extra)));
        assert_eq!(
            crate::frame_fields::Fields::new(&reply)
                .unwrap()
                .required("outcome")
                .unwrap(),
            "refused"
        );
    }
    assert_eq!(
        fixture
            .board
            .status(None, Some(&"rail".parse().unwrap()))
            .channels[0]
            .head,
        1
    );
}

#[test]
fn retrying_a_credential_notice_keeps_one_record() {
    let mut fixture = Fixture::new(uid());
    fixture.board.create_channel("rail").unwrap();
    let (opening, mut caller) = fixture.protected(Entrance::Owner);
    let mut owner = opening.owner_requests().unwrap();

    for rid in [1, 2] {
        assert_eq!(
            fixture
                .owner_request(&mut owner, &mut caller, notice(rid, None))
                .op(),
            "OK"
        );
    }

    assert_eq!(
        fixture
            .board
            .status(None, Some(&"rail".parse().unwrap()))
            .channels[0]
            .head,
        2
    );
}
