//! What the desktop's read model needs beyond what the phone shows: where a session is
//! held, the tool calls running, reports of sessions started elsewhere, every approval
//! choice the desktop offers, the questions an Agent asks, native permission modes, the
//! queue's limit, where a session without a listed project starts, and image files a preview
//! links to.

use meerkat_protocol::{v1 as pb, view::*};
use prost::Message;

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
        provider: pb::Provider::Claude as i32,
        session_id: "s-1".into(),
    }
}

fn conversation() -> pb::DesktopConversation {
    pb::DesktopConversation {
        identity: Some(identity()),
        session: Some(session()),
        revision: 3,
        transcript: Some(pb::DesktopTranscriptPage::default()),
        ..Default::default()
    }
}

#[test]
fn claude_desktop_is_a_location_of_its_own() {
    let wire = pb::DesktopNoticeLocation {
        location: Some(pb::desktop_notice_location::Location::Other(
            pb::DesktopNoticeLocationKind::ClaudeDesktop as i32,
        )),
    };
    let location = NoticeLocation::try_from(wire).unwrap();
    assert_eq!(location, NoticeLocation::ClaudeDesktop);
    assert_eq!(pb::DesktopNoticeLocation::from(location), wire);
}

#[test]
fn tool_calls_in_flight_keep_their_order_and_targets() {
    let mut wire = conversation();
    wire.in_flight = vec![
        pb::DesktopInFlightCall {
            id: "call-1".into(),
            kind: pb::DesktopInFlightKind::Editing as i32,
            target: "src/main.rs".into(),
        },
        pb::DesktopInFlightCall {
            id: "call-2".into(),
            kind: pb::DesktopInFlightKind::LaunchingAgent as i32,
            target: String::new(),
        },
        pb::DesktopInFlightCall {
            id: "call-3".into(),
            kind: 999,
            target: "future".into(),
        },
    ];
    let bytes = wire.encode_to_vec();
    let detail =
        ConversationDetail::try_from(pb::DesktopConversation::decode(bytes.as_slice()).unwrap())
            .unwrap();
    assert_eq!(
        detail.in_flight,
        vec![
            InFlightCall {
                id: "call-1".into(),
                kind: InFlightKind::Editing,
                target: "src/main.rs".into(),
            },
            InFlightCall {
                id: "call-2".into(),
                kind: InFlightKind::LaunchingAgent,
                target: String::new(),
            },
            InFlightCall {
                id: "call-3".into(),
                kind: InFlightKind::Unknown(999),
                target: "future".into(),
            },
        ]
    );
    assert_eq!(pb::DesktopConversation::from(detail), wire);
    // Two calls under one id cannot be told apart.
    let mut twice = wire.clone();
    twice.in_flight[1].id = "call-1".into();
    assert!(ConversationDetail::try_from(twice).is_err());
}

#[test]
fn session_reports_keep_title_branch_and_report() {
    let wire = pb::Message {
        role: pb::Role::User as i32,
        text: "fallback".into(),
        body: Some(pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Sessions(pb::notice::Sessions {
                reports: vec![
                    pb::notice::sessions::Report {
                        title: "修复登录".into(),
                        branch: Some("fix/login".into()),
                        report: "Done.\nAll tests pass".into(),
                    },
                    pb::notice::sessions::Report {
                        title: "Docs".into(),
                        branch: None,
                        report: String::new(),
                    },
                ],
            })),
        })),
        ..Default::default()
    };
    let view = MessageView::try_from(wire.clone()).unwrap();
    assert_eq!(
        view.body,
        MessageBody::Notice(MessageNotice::Sessions(vec![
            SessionReportView {
                title: "修复登录".into(),
                branch: Some("fix/login".into()),
                report: "Done.\nAll tests pass".into(),
            },
            SessionReportView {
                title: "Docs".into(),
                branch: None,
                report: String::new(),
            },
        ]))
    );
    assert_eq!(pb::Message::from(view), wire);
}

fn choice(id: &str, kind: pb::DesktopApprovalChoiceKind) -> pb::DesktopApprovalChoice {
    pb::DesktopApprovalChoice {
        id: id.into(),
        label: id.into(),
        kind: kind as i32,
        ..Default::default()
    }
}

fn pending(choices: Vec<pb::DesktopApprovalChoice>) -> pb::DesktopConversation {
    let mut wire = conversation();
    wire.pending = vec![pb::DesktopPending {
        id: "pending-1".into(),
        kind: pb::DesktopPendingKind::Approval as i32,
        summary: "Bash: ls".into(),
        choices,
        ..Default::default()
    }];
    wire
}

#[test]
fn approval_choices_say_what_they_are_and_which_is_primary() {
    use pb::DesktopApprovalChoiceKind as K;
    let mut once = choice("approve", K::AllowOnce);
    once.primary = true;
    let mut always = choice("option:2", K::AllowAlways);
    always.scope = pb::DesktopApprovalScope::LocalProject as i32;
    always.detail = "[{\"type\":\"addRules\"}]".into();
    always.requires_review = true;
    let mut start = choice("start_auto", K::StartPlan);
    start.start_mode = Some(pb::PermissionId::Auto as i32);
    let wire = pending(vec![
        once,
        choice("option:1", K::AllowForSession),
        always,
        choice("reject", K::Deny),
        choice("option:4", K::Cancel),
        choice("option:5", K::RememberDenial),
        start,
        choice("keep", K::KeepPlanning),
    ]);
    let detail = ConversationDetail::try_from(wire.clone()).unwrap();
    let kinds: Vec<_> = detail.pending[0]
        .choices
        .iter()
        .map(|c| (c.kind, c.primary))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (ApprovalChoiceKind::AllowOnce, true),
            (ApprovalChoiceKind::AllowForSession, false),
            (
                ApprovalChoiceKind::AllowAlways(ApprovalScope::LocalProject),
                false
            ),
            (ApprovalChoiceKind::Deny, false),
            (ApprovalChoiceKind::Cancel, false),
            (ApprovalChoiceKind::RememberDenial, false),
            (ApprovalChoiceKind::StartPlan(PermissionValue::Auto), false),
            (ApprovalChoiceKind::KeepPlanning, false),
        ]
    );
    assert_eq!(pb::DesktopConversation::from(detail), wire);
}

#[test]
fn approval_choices_refuse_two_primaries_and_plans_without_a_mode() {
    use pb::DesktopApprovalChoiceKind as K;
    let mut first = choice("approve", K::AllowOnce);
    first.primary = true;
    let mut second = choice("reject", K::Deny);
    second.primary = true;
    assert!(ConversationDetail::try_from(pending(vec![first, second])).is_err());
    // A plan start names the mode it starts in; nothing else does.
    assert!(ConversationDetail::try_from(pending(vec![choice("start", K::StartPlan)])).is_err());
    let mut moded = choice("approve", K::AllowOnce);
    moded.start_mode = Some(pb::PermissionId::Auto as i32);
    assert!(ConversationDetail::try_from(pending(vec![moded])).is_err());
    // A kind this build does not know keeps its wire value and grants nothing by default.
    let unknown = ConversationDetail::try_from(pending(vec![pb::DesktopApprovalChoice {
        id: "future".into(),
        kind: 999,
        ..Default::default()
    }]))
    .unwrap();
    assert_eq!(
        unknown.pending[0].choices[0].kind,
        ApprovalChoiceKind::Unknown(999)
    );
}

#[test]
fn a_pending_question_carries_its_options_and_how_it_is_answered() {
    let mut wire = pending(Vec::new());
    wire.pending[0].kind = pb::DesktopPendingKind::Question as i32;
    wire.pending[0].questions = vec![
        pb::PendingQuestion {
            header: "Color".into(),
            question: "Which color do you prefer?".into(),
            options: vec![
                pb::pending_question::Option {
                    label: "Red".into(),
                    description: "Warm".into(),
                },
                pb::pending_question::Option {
                    label: "Blue, dark".into(),
                    description: String::new(),
                },
            ],
            multi_select: true,
            other: true,
            secret: false,
        },
        pb::PendingQuestion {
            header: "Token".into(),
            question: "Paste the token".into(),
            options: Vec::new(),
            multi_select: false,
            other: true,
            secret: true,
        },
    ];
    let detail = ConversationDetail::try_from(wire.clone()).unwrap();
    assert_eq!(detail.pending[0].kind, PendingKind::Question);
    assert_eq!(
        detail.pending[0].questions,
        vec![
            PendingQuestion {
                header: "Color".into(),
                question: "Which color do you prefer?".into(),
                options: vec![
                    QuestionOption {
                        label: "Red".into(),
                        description: "Warm".into(),
                    },
                    QuestionOption {
                        label: "Blue, dark".into(),
                        description: String::new(),
                    },
                ],
                multi_select: true,
                other: true,
                secret: false,
            },
            PendingQuestion {
                header: "Token".into(),
                question: "Paste the token".into(),
                options: Vec::new(),
                multi_select: false,
                other: true,
                secret: true,
            },
        ]
    );
    assert_eq!(pb::DesktopConversation::from(detail), wire);
}

#[test]
fn a_native_permission_mode_outside_the_presets_keeps_its_name() {
    let wire = pb::Permission {
        current: pb::PermissionId::Unspecified as i32,
        native_mode: Some("dontAsk".into()),
        ..Default::default()
    };
    let setting = PermissionSetting::try_from(wire.clone()).unwrap();
    assert_eq!(setting.native_mode.as_deref(), Some("dontAsk"));
    assert_eq!(pb::Permission::from(setting), wire);
    let blank = pb::Permission {
        native_mode: Some(" ".into()),
        ..Default::default()
    };
    assert!(PermissionSetting::try_from(blank).is_err());
}

#[test]
fn a_queue_page_says_how_many_inputs_the_queue_holds() {
    let wire = pb::DesktopQueuePage {
        identity: Some(identity()),
        session: Some(session()),
        revision: 1,
        limit: 8,
        ..Default::default()
    };
    let page = QueuePage::try_from(wire.clone()).unwrap();
    assert_eq!(page.limit, 8);
    assert_eq!(pb::DesktopQueuePage::from(page), wire);
}

fn create(location: SessionLocation, source: Option<SessionAddress>) -> ClientRequest {
    ClientRequest {
        id: "create-1".into(),
        epoch: Some(Epoch::new("run-1").unwrap()),
        operation: ClientOperation::Sessions(SessionOperation::Create {
            provider: Provider::Claude,
            location,
            source,
            input: SubmittedPrompt {
                text: "hello".into(),
                attachments: Vec::new(),
            },
            permission: None,
            model: None,
            effort: None,
            worktree: false,
        }),
    }
}

fn round_trip(request: &ClientRequest) -> Result<ClientRequest, ProtocolError> {
    let bytes = pb::DesktopRequest::from(request.clone()).encode_to_vec();
    ClientRequest::try_from(pb::DesktopRequest::decode(bytes.as_slice()).unwrap())
}

#[test]
fn a_session_starts_in_the_default_folder_or_beside_its_source() {
    let source = SessionAddress::new(Provider::Codex, "shown-1").unwrap();
    for request in [
        create(SessionLocation::Default, None),
        create(
            SessionLocation::Directory("/Users/me/unlisted".into()),
            Some(source.clone()),
        ),
        create(SessionLocation::Directory("/Users/me/listed".into()), None),
    ] {
        assert_eq!(round_trip(&request).unwrap(), request);
    }
    // A source only vouches for a folder named as such.
    for location in [
        SessionLocation::Default,
        SessionLocation::Project("/Users/me/listed".into()),
    ] {
        assert!(round_trip(&create(location, Some(source.clone()))).is_err());
    }
}

#[test]
fn an_image_file_a_preview_links_to_is_read_as_a_read() {
    let request = ClientRequest {
        id: "image-1".into(),
        epoch: None,
        operation: ClientOperation::ReadFilePreviewImage {
            session: SessionAddress::new(Provider::Claude, "s-1").unwrap(),
            target: "docs/shot.png".into(),
        },
    };
    assert!(!request.operation.requires_epoch());
    assert_eq!(request.operation.required_role(), DeviceRole::Controller);
    assert_eq!(round_trip(&request).unwrap(), request);
    let mut blank = pb::DesktopRequest::from(request);
    if let Some(pb::desktop_request::Operation::ReadFilePreviewImage(read)) = &mut blank.operation {
        read.target = String::new();
    }
    assert!(ClientRequest::try_from(blank).is_err());
}
