use meerkat_protocol::v1::{self, Compression, Frame, HostMessage, Reply, host_message, reply};
use meerkat_protocol::{FrameError, decode_frame, encode_frame};
use prost::Message;

#[test]
fn frame_round_trips_a_host_message() {
    let message = HostMessage {
        kind: Some(host_message::Kind::Reply(Reply {
            id: "7".into(),
            host_now_ms: 42,
            result: Some(reply::Result::Error("busy".into())),
        })),
    };
    let bytes = encode_frame(&message);
    let body = decode_frame(&bytes).unwrap();
    assert_eq!(HostMessage::decode(body.as_slice()).unwrap(), message);
}

#[test]
fn compressed_frame_is_refused() {
    let frame = Frame {
        compression: Compression::Deflate as i32,
        body: vec![1, 2, 3],
    };
    assert!(matches!(
        decode_frame(&frame.encode_to_vec()),
        Err(FrameError::Compression)
    ));
}

/// Encodes `message` in a `Frame` and decodes it back.
fn through_frame<M: Message + Default>(message: &M) -> M {
    M::decode(decode_frame(&encode_frame(message)).unwrap().as_slice()).unwrap()
}

fn host_reply(id: &str, result: reply::Result) -> HostMessage {
    HostMessage {
        kind: Some(host_message::Kind::Reply(Reply {
            id: id.into(),
            host_now_ms: 1_700_000_000_000,
            result: Some(result),
        })),
    }
}

fn client_request(id: &str, kind: v1::request::Kind) -> v1::ClientMessage {
    v1::ClientMessage {
        kind: Some(v1::client_message::Kind::Request(v1::Request {
            id: id.into(),
            kind: Some(kind),
        })),
    }
}

/// A catalog read and its detail page: items of each kind, image references and the
/// raw bytes of an image chunk survive the wire.
#[test]
fn catalog_messages_round_trip() {
    let read = client_request(
        "c1",
        v1::request::Kind::Catalog(v1::CatalogRequest {
            source_filter: None,
            kind: Some(v1::catalog_request::Kind::Detail(v1::DetailRequest {
                provider: v1::Provider::Claude as i32,
                session_id: "s".into(),
                before: Some(40),
                limit: Some(20),
                activity: true,
                since: None,
            })),
        }),
    );
    assert_eq!(through_frame(&read), read);

    let message = v1::Item {
        index: 3,
        truncated: false,
        v: "tag".into(),
        kind: Some(v1::item::Kind::Message(v1::Message {
            role: v1::Role::Assistant as i32,
            text: "多字节 ✓".into(),
            images: vec![v1::ImageRef {
                id: "img".into(),
                media_type: "image/png".into(),
                bytes: 12,
                width: 3,
                height: 2,
                ..Default::default()
            }],
            turn_end: true,
            duration_ms: Some(1200),
            body: Some(v1::message::Body::Review(v1::Review {
                status: v1::ReviewStatus::Approved.into(),
                ..Default::default()
            })),
            ..Default::default()
        })),
    };
    let append = v1::Item {
        index: 4,
        kind: Some(v1::item::Kind::Append(v1::Append { text: "…".into() })),
        ..Default::default()
    };
    let page = host_reply(
        "c1",
        reply::Result::Catalog(v1::CatalogReply {
            kind: Some(v1::catalog_reply::Kind::Detail(v1::DetailResult {
                messages: vec![message, append],
                messages_start: 3,
                messages_from: 3,
                before: Some(3),
                total: 5,
                ..Default::default()
            })),
        }),
    );
    assert_eq!(through_frame(&page), page);

    let chunk = host_reply(
        "c2",
        reply::Result::Catalog(v1::CatalogReply {
            kind: Some(v1::catalog_reply::Kind::Image(v1::ImageResult {
                image_id: "img".into(),
                variant: v1::ImageVariant::Original as i32,
                media_type: "image/png".into(),
                bytes: 4,
                data: vec![0x89, b'P', 0, 0xff],
                complete: true,
                next_offset: 4,
                ..Default::default()
            })),
        }),
    );
    assert_eq!(through_frame(&chunk), chunk);
}

/// A change and its receipt, a snapshot with a pending approval whose `detail` is JSON
/// text, and an upload chunk of raw bytes survive the wire.
#[test]
fn control_messages_round_trip() {
    let send = client_request(
        "k1",
        v1::request::Kind::Control(v1::ControlRequest {
            kind: Some(v1::control_request::Kind::Send(v1::Send {
                id: "change-1".into(),
                epoch: "e".into(),
                provider: v1::Provider::Codex as i32,
                session_id: "s".into(),
                text: "hello".into(),
                attachments: vec!["a1".into()],
            })),
        }),
    );
    assert_eq!(through_frame(&send), send);

    let put = client_request(
        "k2",
        v1::request::Kind::Control(v1::ControlRequest {
            kind: Some(v1::control_request::Kind::Attachment(
                v1::AttachmentRequest {
                    kind: Some(v1::attachment_request::Kind::Put(
                        v1::attachment_request::Put {
                            upload_id: "u".into(),
                            media_type: "image/jpeg".into(),
                            bytes: 3,
                            offset: 0,
                            chunk: vec![0xff, 0xd8, 0x00],
                            ..Default::default()
                        },
                    )),
                    ..Default::default()
                },
            )),
        }),
    );
    assert_eq!(through_frame(&put), put);

    let snapshot = v1::Snapshot {
        epoch: "e".into(),
        revision: 7,
        running: true,
        pending: vec![v1::Pending {
            id: "p".into(),
            content: "rm -rf build".into(),
            detail: Some(r#"{"tool":"Bash","input":{"command":"rm -rf build"}}"#.into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let receipt = host_reply(
        "k1",
        reply::Result::Control(v1::ControlReply {
            kind: Some(v1::control_reply::Kind::Receipt(v1::Receipt {
                snapshot: Some(snapshot),
                revision: 7,
                message_id: Some("m".into()),
                ..Default::default()
            })),
        }),
    );
    assert_eq!(through_frame(&receipt), receipt);
}

/// A question pending carries its structure and is answered by question, each with one or
/// more answers.
#[test]
fn questions_and_their_answers_round_trip() {
    let snapshot = v1::Snapshot {
        epoch: "e".into(),
        pending: vec![v1::Pending {
            id: "q".into(),
            kind: v1::PendingKind::Question as i32,
            content: "Which color do you prefer?".into(),
            operations: vec![v1::Operation::Answer as i32],
            questions: vec![
                v1::PendingQuestion {
                    header: "Color".into(),
                    question: "Which color do you prefer?".into(),
                    options: vec![
                        v1::pending_question::Option {
                            label: "Red".into(),
                            description: "Warm".into(),
                        },
                        v1::pending_question::Option {
                            label: "Blue".into(),
                            description: String::new(),
                        },
                    ],
                    multi_select: true,
                    other: false,
                    secret: false,
                },
                v1::PendingQuestion {
                    header: "Token".into(),
                    question: "Paste the token".into(),
                    options: Vec::new(),
                    multi_select: false,
                    other: true,
                    secret: true,
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let reply = host_reply(
        "c1",
        reply::Result::Control(v1::ControlReply {
            kind: Some(v1::control_reply::Kind::Conversation(snapshot)),
        }),
    );
    assert_eq!(through_frame(&reply), reply);

    let respond = client_request(
        "k1",
        v1::request::Kind::Control(v1::ControlRequest {
            kind: Some(v1::control_request::Kind::Respond(v1::Respond {
                id: "r".into(),
                epoch: "e".into(),
                provider: v1::Provider::Codex as i32,
                session_id: "s".into(),
                pending_id: "q".into(),
                operation: v1::Operation::Answer as i32,
                answers: vec![
                    v1::QuestionAnswer {
                        index: 0,
                        answers: vec!["Red".into(), "Blue".into()],
                    },
                    v1::QuestionAnswer {
                        index: 1,
                        answers: vec!["secret-token".into()],
                    },
                ],
                ..Default::default()
            })),
        }),
    );
    assert_eq!(through_frame(&respond), respond);
}
