use meerkat_protocol::view::{ConversationDetail, ToolState};
use meerkat_protocol::{decode_frame, encode_frame, v1 as pb};
use prost::Message;

fn fixture() -> pb::DesktopConversation {
    pb::DesktopConversation {
        plan: None,
        reading: true,
        stale: true,
        pending_unavailable_reason: Some("native_pending_unavailable".into()),
        identity: Some(pb::HostIdentity {
            host_id: "host-a".into(),
            epoch: "boot-1".into(),
            protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
            service_version: "0.1.0".into(),
            process_id: None,
            os_name: None,
            os_version: None,
            config_dir: None,
        }),
        session: Some(pb::SessionAddress {
            provider: pb::Provider::Codex as i32,
            session_id: "host-session-1".into(),
        }),
        revision: 42,
        transcript: Some(pb::DesktopTranscriptPage {
            start: 10,
            messages: vec![
                pb::Message {
                    role: pb::Role::User as i32,
                    text: "完整正文\nwith image".into(),
                    images: vec![pb::ImageRef {
                        id: "image-1".into(),
                        unavailable: false,
                        media_type: "image/png".into(),
                        bytes: 123,
                        width: 2,
                        height: 3,
                    }],
                    ..Default::default()
                },
                pb::Message {
                    role: pb::Role::Assistant as i32,
                    text: "问题？".into(),
                    turn_start: true,
                    turn_end: true,
                    fork_id: Some("fork-1".into()),
                    duration_ms: Some(0),
                    body: Some(pb::message::Body::Questions(pb::Questions {
                        id: "questions-1".into(),
                        items: vec![pb::questions::Item {
                            title: "选择".into(),
                            options: vec!["一".into(), "二".into()],
                        }],
                    })),
                    ..Default::default()
                },
                pb::Message {
                    role: pb::Role::User as i32,
                    text: "answer".into(),
                    body: Some(pb::message::Body::Answers(pb::Answers {
                        items: vec![pb::answers::Answer {
                            question_id: Some("questions-1".into()),
                            index: Some(0),
                            question: "选择".into(),
                            answer: "一".into(),
                        }],
                    })),
                    ..Default::default()
                },
            ],
            activities: vec![pb::DesktopActivity {
                after: 11,
                steps: vec![pb::DesktopActivityStep {
                    summary: "运行命令".into(),
                    kind: Some(pb::desktop_activity_step::Kind::Tool(pb::DesktopToolCall {
                        id: "tool-1".into(),
                        native_id: Some("native-call-1".into()),
                        native_turn_id: Some("native-turn-1".into()),
                        name: "exec_command".into(),
                        input: "{\"cmd\":\"echo hi\"}".into(),
                        output: Some("完整输出\nstdout\nstderr".into()),
                        state: pb::DesktopToolState::Running as i32,
                        output_truncated: true,
                        output_cursor: Some("output-page-2".into()),
                    })),
                }],
            }],
            usage: vec![pb::DesktopTurnUsage {
                after: 12,
                native_turn_id: Some("turn-1".into()),
                duration_ms: Some(0),
                tokens: Some(pb::DesktopTokens {
                    input: 100,
                    cache_read: 20,
                    cache_write: 30,
                    output: 40,
                    reasoning: 10,
                }),
            }],
            context_window: Some(pb::DesktopContextWindow {
                used: 1350,
                capacity: 8000,
            }),
            previous_before: Some(10),
            warning: Some("原生历史不完整".into()),
        }),
        pending: vec![pb::DesktopPending {
            id: "pending-1".into(),
            kind: pb::DesktopPendingKind::Approval as i32,
            summary: "修改文件".into(),
            detail_json: Some("{\"tool\":\"write\",\"input\":{\"path\":\"a.rs\"}}".into()),
            detail_truncated: false,
            detail_cursor: None,
            review_token: Some("review-1".into()),
            choices: vec![pb::DesktopApprovalChoice {
                id: "allow-once".into(),
                label: "允许本次".into(),
                detail: "only this request".into(),
                requires_review: true,
                ..Default::default()
            }],
            questions: vec![],
            unavailable_reason: None,
        }],
        error: Some(pb::Failure {
            code: "native_disconnected".into(),
            message: "结果未知".into(),
        }),
        in_flight: vec![],
    }
}

#[test]
fn conversation_details_preserve_full_text_tools_usage_approvals_and_images() {
    let original = fixture();
    let body = decode_frame(&encode_frame(&original)).unwrap();
    let detail =
        ConversationDetail::try_from(pb::DesktopConversation::decode(body.as_slice()).unwrap())
            .unwrap();
    assert_eq!(detail.transcript.messages[0].text, "完整正文\nwith image");
    assert_eq!(
        detail.transcript.usage[0]
            .tokens
            .as_ref()
            .unwrap()
            .cache_write,
        30
    );
    assert_eq!(detail.transcript.usage[0].duration_ms, Some(0));
    assert_eq!(detail.pending[0].choices[0].id, "allow-once");
    assert_eq!(detail.error.as_ref().unwrap().code, "native_disconnected");
    assert_eq!(pb::DesktopConversation::from(detail), original);
}

#[test]
fn receiving_tool_output_does_not_infer_execution_completion() {
    let detail = ConversationDetail::try_from(fixture()).unwrap();
    let meerkat_protocol::view::ActivityKind::Tool(tool) =
        &detail.transcript.activities[0].steps[0].kind
    else {
        panic!("tool")
    };
    assert_eq!(tool.state, ToolState::Running);
    assert_eq!(tool.native_id.as_deref(), Some("native-call-1"));
    assert_eq!(tool.native_turn_id.as_deref(), Some("native-turn-1"));
    assert_eq!(tool.output.as_deref(), Some("完整输出\nstdout\nstderr"));
    let mut value = fixture();
    let Some(pb::desktop_activity_step::Kind::Tool(tool)) =
        &mut value.transcript.as_mut().unwrap().activities[0].steps[0].kind
    else {
        panic!("tool")
    };
    tool.state = 999;
    tool.output = Some(String::new());
    let detail = ConversationDetail::try_from(value).unwrap();
    let meerkat_protocol::view::ActivityKind::Tool(tool) =
        &detail.transcript.activities[0].steps[0].kind
    else {
        panic!("tool")
    };
    assert_eq!(tool.state, ToolState::Unknown(999));
    assert_eq!(tool.output.as_deref(), Some(""));
}

#[test]
fn activity_usage_and_previous_cursor_must_belong_to_the_message_window() {
    for invalid in ["activity", "usage", "cursor", "overflow"] {
        let mut value = fixture();
        let page = value.transcript.as_mut().unwrap();
        match invalid {
            "activity" => page.activities[0].after = 9,
            "usage" => page.usage[0].after = 14,
            "cursor" => page.previous_before = Some(9),
            _ => page.start = u64::MAX,
        }
        assert!(ConversationDetail::try_from(value).is_err(), "{invalid}");
    }
}

#[test]
fn truncated_approval_cannot_claim_full_review_and_duplicate_choices_are_refused() {
    let mut value = fixture();
    value.pending[0].detail_truncated = true;
    assert!(ConversationDetail::try_from(value).is_err());
    let mut value = fixture();
    let choice = value.pending[0].choices[0].clone();
    value.pending[0].choices.push(choice);
    assert!(ConversationDetail::try_from(value).is_err());
    let mut value = fixture();
    value.pending.push(value.pending[0].clone());
    assert!(ConversationDetail::try_from(value).is_err());
}

#[test]
fn unavailable_images_keep_identity_without_fabricating_metadata() {
    let mut value = fixture();
    value.transcript.as_mut().unwrap().messages[0].images = vec![pb::ImageRef {
        id: "unavailable-1".into(),
        unavailable: true,
        ..Default::default()
    }];
    let decoded = ConversationDetail::try_from(value.clone()).unwrap();
    assert!(decoded.transcript.messages[0].images[0].metadata.is_none());
    assert_eq!(pb::DesktopConversation::from(decoded), value);
    value.transcript.as_mut().unwrap().messages[0].images[0].unavailable = false;
    assert!(ConversationDetail::try_from(value).is_err());
}

#[test]
fn unknown_activity_kind_uses_summary_instead_of_discarding_the_page() {
    let mut value = fixture();
    value.transcript.as_mut().unwrap().activities[0].steps[0].kind = None;
    let detail = ConversationDetail::try_from(value).unwrap();
    assert_eq!(detail.transcript.activities[0].steps[0].summary, "运行命令");
    assert!(matches!(
        detail.transcript.activities[0].steps[0].kind,
        meerkat_protocol::view::ActivityKind::Unknown
    ));
}

#[test]
fn empty_message_page_cannot_offer_an_earlier_page_without_progress() {
    let mut value = fixture();
    let page = value.transcript.as_mut().unwrap();
    page.messages.clear();
    page.activities.clear();
    page.usage.clear();
    assert!(ConversationDetail::try_from(value.clone()).is_err());
    value.transcript.as_mut().unwrap().previous_before = None;
    assert!(ConversationDetail::try_from(value).is_ok());
}

#[test]
fn structured_review_notices_and_unknown_roles_keep_original_text() {
    let bodies = vec![
        pb::message::Body::Review(pb::Review {
            status: 999,
            risk: 999,
            rationale: Some("理由".into()),
            kind: 999,
            action: "run".into(),
        }),
        pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Command(pb::notice::Command {
                name: "/cmd".into(),
                args: "arg".into(),
            })),
        }),
        pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Interrupted(pb::notice::Interrupted {})),
        }),
        pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Task(pb::notice::Task {
                summary: "后台任务".into(),
            })),
        }),
        pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Output(pb::notice::Output {
                output: "stdout\nline".into(),
            })),
        }),
        pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Warning(pb::notice::Warning {})),
        }),
        pb::message::Body::Notice(pb::Notice { kind: None }),
    ];
    for body in bodies {
        let message = pb::Message {
            role: 999,
            text: "原始文本\n保留".into(),
            body: Some(body),
            ..Default::default()
        };
        let view = meerkat_protocol::view::MessageView::try_from(message.clone()).unwrap();
        assert_eq!(view.role, meerkat_protocol::view::MessageRole::Unknown(999));
        assert_eq!(view.text, "原始文本\n保留");
        assert_eq!(pb::Message::from(view), message);
    }
}

#[test]
fn file_command_and_subagent_details_preserve_metrics_and_diffs() {
    let kinds = vec![
        pb::desktop_activity_step::Kind::File(pb::FileChange {
            path: "new.rs".into(),
            from: Some("old.rs".into()),
            change: pb::file_change::Change::Edit as i32,
            added: 3,
            removed: 2,
            hunks: vec![pb::Hunk {
                old_start: 1,
                new_start: 2,
                lines: vec!["+新行".into(), "-old".into(), " context".into()],
            }],
            truncated: true,
        }),
        pb::desktop_activity_step::Kind::Command(pb::Command {
            command: "echo hi".into(),
            description: Some("描述".into()),
            failed: true,
        }),
        pb::desktop_activity_step::Kind::Subagent(pb::Subagent {
            tool_use_id: "tool-subagent".into(),
            agent_id: Some("agent-1".into()),
            title: Some("子代理".into()),
            agent_type: Some("explorer".into()),
            background: Some(false),
            status: pb::SubagentStatus::Completed as i32,
            started_at_ms: Some(0),
            duration_ms: Some(0),
            total_tokens: Some(0),
            tool_count: Some(1),
            summary: Some("完成".into()),
        }),
    ];
    for kind in kinds {
        let step = pb::DesktopActivityStep {
            summary: "摘要".into(),
            kind: Some(kind),
        };
        let view = meerkat_protocol::view::ActivityStep::try_from(step.clone()).unwrap();
        assert_eq!(pb::DesktopActivityStep::from(view), step);
    }
}

#[test]
fn explicitly_unknown_tool_state_cannot_encode_as_known_completion() {
    let detail = ConversationDetail::try_from(fixture()).unwrap();
    let meerkat_protocol::view::ActivityKind::Tool(mut tool) =
        detail.transcript.activities[0].steps[0].kind.clone()
    else {
        panic!("tool")
    };
    tool.state = ToolState::Unknown(pb::DesktopToolState::Completed as i32);
    let decoded =
        meerkat_protocol::view::ToolCall::try_from(pb::DesktopToolCall::from(tool)).unwrap();
    assert!(matches!(decoded.state, ToolState::Unknown(_)));
}

#[test]
fn historical_empty_answers_and_unknown_usage_are_not_rewritten() {
    let message = pb::Message {
        role: pb::Role::User as i32,
        text: String::new(),
        body: Some(pb::message::Body::Answers(pb::Answers {
            items: vec![pb::answers::Answer {
                question_id: None,
                index: None,
                question: "原问题".into(),
                answer: String::new(),
            }],
        })),
        ..Default::default()
    };
    let view = meerkat_protocol::view::MessageView::try_from(message.clone()).unwrap();
    assert_eq!(pb::Message::from(view), message);
    let mut value = fixture();
    let usage = &mut value.transcript.as_mut().unwrap().usage[0];
    usage.tokens = None;
    usage.duration_ms = None;
    let view = ConversationDetail::try_from(value.clone()).unwrap();
    assert!(view.transcript.usage[0].tokens.is_none());
    assert_eq!(view.transcript.usage[0].duration_ms, None);
    assert_eq!(pb::DesktopConversation::from(view), value);
}

#[test]
fn desktop_roundtrip_preserves_details() {
    use meerkat_protocol::view::{ClientReply, ClientReplyPayload};
    let mut original = fixture();
    original.plan = Some(pb::Plan {
        steps: vec![pb::PlanStep {
            text: "保留独立计划状态".into(),
            status: pb::PlanStatus::InProgress as i32,
        }],
    });
    let detail = ConversationDetail::try_from(original.clone()).unwrap();
    let reply = ClientReply {
        id: "detail-request-7".into(),
        identity: detail.identity.clone(),
        host_now_ms: Some(1730000000000),
        payload: ClientReplyPayload::Conversation(Box::new(detail)),
    };
    let host = pb::HostMessage {
        kind: Some(pb::host_message::Kind::DesktopReply(reply.into())),
    };
    let host =
        pb::HostMessage::decode(decode_frame(&encode_frame(&host)).unwrap().as_slice()).unwrap();
    let Some(pb::host_message::Kind::DesktopReply(reply)) = host.kind else {
        panic!()
    };
    let reply = ClientReply::try_from(reply).unwrap();
    assert_eq!(reply.id, "detail-request-7");
    let ClientReplyPayload::Conversation(detail) = reply.payload else {
        panic!()
    };
    assert!(detail.reading && detail.stale);
    assert_eq!(detail.transcript.messages[0].images[0].id, "image-1");
    assert_eq!(detail.transcript.usage[0].duration_ms, Some(0));
    assert_eq!(pb::DesktopConversation::from(*detail), original);
}
