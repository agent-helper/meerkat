use meerkat_protocol::{
    v1 as pb,
    view::{
        ClientOperation, ClientRequest, Epoch, ImagePayload, PendingDetailPage, Provider,
        QuestionAnswer, SessionAddress, ToolOutputPage,
    },
};

fn identity() -> pb::HostIdentity {
    pb::HostIdentity {
        host_id: "host-a".into(),
        epoch: "boot-1".into(),
        protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        service_version: "0.1.0".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}
fn session() -> pb::SessionAddress {
    pb::SessionAddress {
        provider: pb::Provider::Codex as i32,
        session_id: "session-1".into(),
    }
}

#[test]
fn tool_output_chunk_preserves_version_text_and_cursor() {
    let wire = pb::DesktopToolOutputPage {
        identity: Some(identity()),
        session: Some(session()),
        tool_id: "tool-1".into(),
        version: "v1".into(),
        text: "输出\nline".into(),
        next_cursor: Some("next-1".into()),
    };
    let page = ToolOutputPage::try_from(wire.clone()).unwrap();
    assert_eq!(page.version, "v1");
    assert_eq!(page.text, "输出\nline");
    assert_eq!(pb::DesktopToolOutputPage::from(page), wire);
}

#[test]
fn approval_review_token_only_appears_at_final_chunk() {
    let mut wire = pb::DesktopPendingDetailPage {
        identity: Some(identity()),
        session: Some(session()),
        pending_id: "pending-1".into(),
        version: "v1".into(),
        json_chunk: "{\"tool\":".into(),
        next_cursor: Some("next-1".into()),
        review_token: None,
    };
    assert!(PendingDetailPage::try_from(wire.clone()).is_ok());
    wire.review_token = Some("review-1".into());
    assert!(PendingDetailPage::try_from(wire.clone()).is_err());
    wire.next_cursor = None;
    let page = PendingDetailPage::try_from(wire.clone()).unwrap();
    assert_eq!(pb::DesktopPendingDetailPage::from(page), wire);
}

#[test]
fn image_bytes_must_match_available_metadata() {
    let mut wire = pb::DesktopImageData {
        identity: Some(identity()),
        session: Some(session()),
        image: Some(pb::ImageRef {
            id: "image-1".into(),
            unavailable: false,
            media_type: "image/png".into(),
            bytes: 2,
            width: 1,
            height: 1,
        }),
        data: vec![1, 2],
    };
    let image = ImagePayload::try_from(wire.clone()).unwrap();
    assert_eq!(image.data, vec![1, 2]);
    assert_eq!(pb::DesktopImageData::from(image), wire);
    wire.data.pop();
    assert!(ImagePayload::try_from(wire).is_err());
}

#[test]
fn chunk_limit_is_utf8_bytes_not_character_count_and_no_progress_is_refused() {
    for (text, cursor) in [
        ("界".repeat(21846), None),
        (String::new(), Some("next".into())),
    ] {
        assert!(
            ToolOutputPage::try_from(pb::DesktopToolOutputPage {
                identity: Some(identity()),
                session: Some(session()),
                tool_id: "tool-1".into(),
                version: "v1".into(),
                text,
                next_cursor: cursor
            })
            .is_err()
        );
    }
}

#[test]
fn detail_reads_and_approval_choices_have_distinct_epoch_rules() {
    let address = SessionAddress::new(Provider::Codex, "session-1").unwrap();
    for operation in [
        ClientOperation::ReadToolOutput {
            session: address.clone(),
            tool_id: "tool-1".into(),
            cursor: Some("next".into()),
            max_bytes: 65536,
        },
        ClientOperation::ReadPendingDetail {
            session: address.clone(),
            pending_id: "pending-1".into(),
            cursor: None,
            max_bytes: 1024,
        },
        ClientOperation::ReadImage {
            session: address.clone(),
            image_id: "image-1".into(),
        },
    ] {
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation,
        };
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
    let operation = ClientOperation::RespondChoice {
        session: address,
        pending_id: "pending-1".into(),
        choice_id: "allow-once".into(),
        review_token: Some("review-1".into()),
        feedback: Some("说明".into()),
    };
    let mut request = ClientRequest {
        id: "answer-1".into(),
        epoch: None,
        operation,
    };
    assert!(ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).is_err());
    request.epoch = Some(Epoch::new("boot-1").unwrap());
    assert_eq!(
        ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
        request
    );
}

fn answer(index: u32, answers: &[&str]) -> pb::QuestionAnswer {
    pb::QuestionAnswer {
        index,
        answers: answers.iter().map(|a| (*a).to_owned()).collect(),
    }
}

fn respond_answers(answers: Vec<pb::QuestionAnswer>) -> pb::DesktopRequest {
    pb::DesktopRequest {
        id: "question-answer-1".into(),
        epoch: Some("boot-1".into()),
        operation: Some(pb::desktop_request::Operation::RespondAnswers(
            pb::DesktopRespondAnswers {
                session: Some(session()),
                pending_id: "question-1".into(),
                answers,
            },
        )),
    }
}

#[test]
fn question_answers_roundtrip_without_becoming_an_approval_choice() {
    let wire = respond_answers(vec![
        answer(0, &["自由回答\n第二行"]),
        answer(2, &["Red", "Blue, dark"]),
    ]);
    let decoded = ClientRequest::try_from(wire.clone()).unwrap();
    assert!(decoded.operation.requires_epoch());
    assert_eq!(
        decoded.operation,
        ClientOperation::RespondAnswers {
            session: SessionAddress::new(Provider::Codex, "session-1").unwrap(),
            pending_id: "question-1".into(),
            answers: vec![
                QuestionAnswer {
                    index: 0,
                    answers: vec!["自由回答\n第二行".into()],
                },
                QuestionAnswer {
                    index: 2,
                    answers: vec!["Red".into(), "Blue, dark".into()],
                },
            ],
        }
    );
    assert_eq!(pb::DesktopRequest::from(decoded), wire);
}

#[test]
fn empty_unanswered_overlong_duplicate_or_epochless_question_answers_are_refused() {
    for invalid in ["empty", "unanswered", "overlong", "duplicate", "epoch"] {
        let mut request = respond_answers(match invalid {
            "empty" => Vec::new(),
            "unanswered" => vec![answer(0, &["Red"]), answer(1, &[])],
            "overlong" => vec![answer(0, &["Red", &"a".repeat(16385)])],
            "duplicate" => vec![answer(0, &["Red"]), answer(0, &["Blue"])],
            _ => vec![answer(0, &["Red"])],
        });
        if invalid == "epoch" {
            request.epoch = None;
        }
        assert!(ClientRequest::try_from(request).is_err(), "{invalid}");
    }
}

#[test]
fn an_answer_takes_up_to_16384_bytes() {
    let longest = "界".repeat(5461) + "a";
    assert_eq!(longest.len(), 16384);
    let request = respond_answers(vec![answer(0, &[&longest])]);
    assert!(ClientRequest::try_from(request).is_ok());
}

#[test]
fn blank_question_answer_is_not_an_implicit_skip() {
    for blank in ["", " ", "\n\t"] {
        for answers in [vec![blank], vec!["Red", blank]] {
            let request = respond_answers(vec![answer(0, &answers)]);
            assert!(ClientRequest::try_from(request).is_err(), "{answers:?}");
        }
    }
}
