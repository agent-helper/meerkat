//! What the Host sends a phone, read back from the protobuf it builds: every kind of
//! entry, field and notice the phone shows reaches it.
use super::fixtures;
use super::*;
use crate::{
    agent_history::{Body, Message, Notice, Question, Review, ReviewStatus, Role, Transcript},
    remote::{
        catalog::{Catalog, Entry, ReadRequest, Source, Summary},
        control::{Answer, Change},
        protocol::pb,
    },
    runtime::Provider,
};
use serde_json::{Value, json};

fn host(dir: &std::path::Path) -> HostCore {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.into());
    core
}

/// What a phone holds once it has read `snapshot`, as it names it in `since`.
fn since(snapshot: &pb::Snapshot) -> crate::remote::delta::Since {
    let messages = &snapshot.messages;
    crate::remote::delta::Since {
        start: snapshot.messages_start.unwrap() as usize,
        tags: messages.iter().map(|m| m.v.clone()).collect(),
        length: messages
            .last()
            .and_then(message_of)
            .map_or(0, |m| m.text.len()),
    }
}

fn detail_page(catalog: &Catalog, request: ReadRequest) -> pb::DetailResult {
    match catalog.read(request).unwrap().kind {
        Some(pb::catalog_reply::Kind::Detail(page)) => page,
        other => panic!("{other:?}"),
    }
}

fn detail_request(session_id: String, limit: usize, activity: bool) -> ReadRequest {
    ReadRequest::Detail {
        provider: Provider::Claude,
        session_id,
        before: None,
        limit,
        activity,
        since: None,
    }
}

/// The message of `item`, if it is one.
fn message_of(item: &pb::Item) -> Option<&pb::Message> {
    match &item.kind {
        Some(pb::item::Kind::Message(message)) => Some(message),
        _ => None,
    }
}

/// `value`'s change from the paired phone, in the current epoch.
fn phone(core: &mut HostCore, mut value: Value) -> Answer {
    value["epoch"] = json!(core.remote_control_epoch);
    let change = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{value}: {e}"));
    core.phone_change("phone", change)
}

/// The replies a phone reads of a conversation: changes answer with a `Receipt`, a
/// `Failure` or a refusal; reads with their results. Each kind of field the phone shows
/// reaches it.
#[test]
fn control_replies_carry_what_the_phone_reads() {
    use crate::adapters::claude::ClaudeEventMapper;
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = host(dir.path());
    let owner = fixtures::connect(&mut core);
    let added = fixtures::add_project(&mut core, owner, &cwd);
    assert!(
        matches!(
            added,
            meerkat_protocol::view::ClientReplyPayload::Projects(_)
        ),
        "{added:?}"
    );
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    let sid = core.control_id(0);
    let target = |kind: &str, fields: Value| {
        let mut value = json!({"type":kind,"provider":"claude","session_id":sid});
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        value
    };
    // A receipt carries `message_id` (and `queue_id`) for what the phone sent.
    let ok = |reply: &Answer| -> pb::Snapshot {
        assert!(reply.error().is_empty(), "{reply}");
        assert!(["accepted", "queued"].contains(&reply.result()), "{reply}");
        let snapshot = fixtures::receipt(reply);
        assert_eq!(reply.receipt().revision, snapshot.revision);
        snapshot
    };
    let read = |core: &mut HostCore, session_id: &str, provider: &str| {
        fixtures::conversation(core, provider, session_id).unwrap()
    };
    let options = fixtures::phone_options(&mut core);
    assert!(options.agents[1].models.is_none());
    let model = |id: &str| crate::domain::ModelOption {
        id: id.into(),
        name: id.to_uppercase(),
        efforts: vec!["low".into(), "high".into()],
        default: id == "gpt-a",
        ..Default::default()
    };
    core.input(Input::ModelsRead(
        crate::runtime::Provider::Codex,
        Ok(vec![model("gpt-a"), model("gpt-b")]),
    ));
    let options = fixtures::phone_options(&mut core);
    assert!(options.agents[1].models.is_some());
    let created = phone(
        &mut core,
        json!({"type":"create","id":"new","project":cwd,"provider":"codex","text":"hi",
            "permission":"auto_review","model":"gpt-a"}),
    );
    let receipt = ok(&created);
    assert!(!created.message_id().is_empty());
    assert_eq!(
        receipt.permission.unwrap().pending(),
        pb::PermissionId::AutoReview
    );
    let codex = receipt.session.unwrap().session_id;
    let switched = phone(
        &mut core,
        json!({"type":"set_permission","id":"mode","provider":"codex","session_id":codex,
            "option":"full_access"}),
    );
    ok(&switched);
    let modeled = phone(
        &mut core,
        json!({"type":"set_model","id":"model","provider":"codex","session_id":codex,
            "option":"gpt-b"}),
    );
    assert_eq!(
        ok(&modeled).model.unwrap().pending.as_deref(),
        Some("gpt-b")
    );
    let leveled = phone(
        &mut core,
        json!({"type":"set_effort","id":"effort","provider":"codex","session_id":codex,
            "option":"high"}),
    );
    assert_eq!(
        ok(&leveled).effort.unwrap().pending.as_deref(),
        Some("high")
    );
    let sent = phone(&mut core, target("send", json!({"id":"s","text":"hello"})));
    ok(&sent);
    let _jobs = core.take_agent_chat_jobs();
    let queued = phone(
        &mut core,
        target("enqueue", json!({"id":"q","text":"next"})),
    );
    ok(&queued);
    assert_eq!(queued.result(), "queued");
    assert_eq!(queued.queue_id(), queued.message_id());
    let queue_id = queued.queue_id();
    let lookup = fixtures::message(&mut core, "phone", "claude", &sid, queue_id).unwrap();
    assert_eq!(lookup.epoch, core.remote_control_epoch);
    assert_eq!(lookup.message.unwrap().status(), pb::InputStatus::Queued);
    let cancelled = phone(
        &mut core,
        target("cancel_queued", json!({"id":"c","queue_id":queue_id})),
    );
    ok(&cancelled);

    // An approval too long for the snapshot, read in full page by page.
    let mut mapper = ClaudeEventMapper::new(core.agent_chat.sessions[0].context.clone());
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "long".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"echo 你好 ".repeat(400)}}),
    })));
    let snapshot = read(&mut core, &sid, "claude");
    assert!(snapshot.pending[0].truncated);
    let detail: Value =
        serde_json::from_str(snapshot.pending[0].detail.as_deref().unwrap()).unwrap();
    assert_eq!(detail["tool"], "Bash");
    let pending = snapshot.pending[0].id.clone();
    let page =
        fixtures::pending_detail(&mut core, "phone", "claude", &sid, &pending, 0, None).unwrap();
    assert_eq!(page.pending_id, pending);
    assert!(!page.review_token.is_empty());
    assert_eq!(page.next_offset, page.chunk.len() as u64);
    let rejected = phone(
        &mut core,
        target(
            "respond",
            json!({"id":"r","pending_id":pending,"operation":"reject"}),
        ),
    );
    ok(&rejected);

    // A plan Claude asks to carry out, started under a mode of the phone's choice.
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "plan".into(),
            generation: 1,
        },
        request: json!({"tool_name":"ExitPlanMode",
            "input":{"plan":"# Plan\n- one step","planFilePath":"/plans/p.md"}}),
    })));
    let planning = read(&mut core, &sid, "claude");
    let plan = &planning.pending[0];
    assert!(plan.plan);
    let started = phone(
        &mut core,
        target(
            "respond",
            json!({"id":"start","pending_id":plan.id,"operation":"start_accept_edits"}),
        ),
    );
    ok(&started);

    // A session at rest offers a Fork through each turn it ended.
    core.agent_chat.new_session(Provider::Codex, cwd.clone());
    // Before it, questions asked and answered, and a command: as catalog detail gives them.
    let mut asking = Message::new(Role::Assistant, "Which one?".into());
    asking.body = Body::Questions {
        id: "pick".into(),
        questions: vec![crate::agent_history::Question {
            title: "Which one?".into(),
            options: vec!["A".into(), "B".into()],
        }],
    };
    core.agent_chat.sessions[2].transcript.messages.extend([
        asking,
        Message::new(
            Role::User,
            r#"<send_user_message_question_reply>[{"answer":"A","question":"Which one?","questionItemId":"[\"request_user_input_async\",\"pick\",0]"}]</send_user_message_question_reply>"#.into(),
        ),
        Message::new(Role::User, "[Request interrupted by user]".into()),
    ]
    .map(std::sync::Arc::new));
    for (role, text) in [(Role::User, "ask"), (Role::Assistant, "answer")] {
        let mut message = Message::new(role, text.into());
        message.anchor = Some("turn-1".into());
        if role == Role::User {
            // What the user picked out of earlier replies goes beside the text.
            message.annotations = vec![crate::agent_history::Annotation {
                text: "--bin".into(),
                comment: Some("why?".into()),
            }];
        }
        core.agent_chat.sessions[2]
            .transcript
            .messages
            .push(message.into());
    }
    // An auto-review shows among the messages, as catalog detail gives it.
    let review = Review {
        status: ReviewStatus::Approved,
        risk: Some("low".into()),
        rationale: None,
        kind: "command".into(),
        action: "cargo test".into(),
    };
    core.agent_chat.sessions[2].transcript.messages.push(
        Message {
            role: Role::Assistant,
            text: review.text(),
            body: Body::Notice(Notice::Review(review)),
            turn_start: false,
            anchor: None,
            images: Vec::new(),
            annotations: Vec::new(),
        }
        .into(),
    );
    let idle_id = core.control_id(2);
    let idle = read(&mut core, &idle_id, "codex");
    use pb::message::Body as B;
    let body = |i: usize| message_of(&idle.messages[i]).unwrap().body.clone();
    assert!(matches!(body(0), Some(B::Questions(q)) if q.id == "pick"));
    assert!(matches!(body(1), Some(B::Answers(a)) if a.items[0].answer == "A"));
    assert!(matches!(
        body(2),
        Some(B::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Interrupted(_))
        }))
    ));
    assert_eq!(
        message_of(&idle.messages[3]).unwrap().annotations,
        [pb::Annotation {
            text: "--bin".into(),
            comment: Some("why?".into()),
        }]
    );
    assert_eq!(
        message_of(&idle.messages[4]).unwrap().fork_id.as_deref(),
        Some("turn-1")
    );
    assert!(matches!(body(5), Some(B::Review(r)) if r.status() == pb::ReviewStatus::Approved));
    // Read again as a reply streams on: only the text that follows comes.
    let reply = Message::new(Role::Assistant, "Work".into());
    core.agent_chat.sessions[2]
        .transcript
        .messages
        .push(reply.into());
    let before = read(&mut core, &idle_id, "codex");
    std::sync::Arc::make_mut(&mut core.agent_chat.sessions[2].transcript.messages[6])
        .text
        .push_str("ing on it");
    let grown =
        fixtures::conversation_since(&mut core, "codex", &idle_id, Some(since(&before))).unwrap();
    assert_eq!(grown.messages_from, Some(6));
    assert_eq!(
        grown.messages[0].kind,
        Some(pb::item::Kind::Append(pb::Append {
            text: "ing on it".into()
        }))
    );

    // A saved session meerkat does not run.
    fixtures::list(
        &mut core,
        crate::agent_history::Session {
            provider: Provider::Codex,
            id: "saved".into(),
            title: "Saved".into(),
            cwd: cwd.clone(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        },
    );
    let external = read(&mut core, "saved", "codex");
    assert_eq!(
        external.messages_source(),
        pb::MessagesSource::CatalogDetail
    );
    let session = external.session.unwrap();
    assert_eq!(
        (session.kind(), session.status()),
        (pb::SessionKind::History, pb::SessionStatus::ReadOnly)
    );

    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let id = fixtures::phone_put(&mut core, "phone", "u", &png)
        .unwrap()
        .attachment_id;
    let photo = phone(
        &mut core,
        target("enqueue", json!({"id":"p","text":"","attachments":[id]})),
    );
    let receipt = ok(&photo);
    let listed = receipt.queue.iter().find(|q| q.id == photo.queue_id());
    assert_eq!(listed.unwrap().image_count, 1);

    // A turn that failed and a mode the Agent refused, wherever the phone reads them.
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentEvent(crate::domain::ProviderEvent::Failure {
        context,
        message: "Overloaded".into(),
    }));
    core.agent_chat.sessions[0].permission_error = Some(
        crate::agent_chat::permission::PermissionError::Refused("Not now".into()),
    );
    core.agent_chat.sessions[0].model_error = Some("No such model".into());
    core.agent_chat.sessions[0].effort_error = Some("Claude Code runs at high".into());
    core.agent_chat.sessions[0].worktree_pending =
        Some(crate::worktrees::WorktreePending::Failed("boom".into()));
    let failed = read(&mut core, &sid, "claude");
    assert!(failed.execution_error.is_some(), "{failed:?}");
    assert_eq!(
        failed
            .permission
            .as_ref()
            .unwrap()
            .error
            .as_ref()
            .unwrap()
            .code,
        "permission_refused"
    );
    assert!(failed.model.as_ref().unwrap().error.is_some());
    assert!(failed.effort.as_ref().unwrap().error.is_some());
    assert!(failed.worktree.as_ref().unwrap().error.is_some());
    assert!(failed.queue.iter().any(|q| q.error.is_some()));
    assert!(failed.queue_pause.is_some(), "{failed:?}");
    let capabilities = failed.capabilities.as_ref().unwrap();
    assert!(capabilities.steer, "{capabilities:?}");
    assert!(fixtures::reason(capabilities, "steer").is_none());
    let sent_id = sent.message_id();
    let lookup = fixtures::message(&mut core, "phone", "claude", &sid, sent_id).unwrap();
    assert!(lookup.message.unwrap().error.is_some());

    for error in [
        phone(
            &mut core,
            target("steer", json!({"id":"t","queue_id":"phone:none"})),
        ),
        phone(
            &mut core,
            target(
                "edit_queued",
                json!({"id":"e","queue_id":"phone:none","text":"x"}),
            ),
        ),
        core.phone_change(
            "phone",
            Change::Resume {
                id: "old".into(),
                epoch: "earlier".into(),
                provider: "claude".into(),
                session_id: sid.clone(),
            },
        ),
    ] {
        assert!(!error.error().is_empty(), "{error}");
    }
}

#[test]
fn catalog_detail_carries_every_kind_of_entry() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = host(dir.path());
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    fixtures::list(
        &mut core,
        crate::agent_history::Session {
            provider: Provider::Codex,
            id: "saved".into(),
            title: "Saved".into(),
            cwd: cwd.clone(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        },
    );
    let published = Catalog::default();
    core.publish_remote_catalog(&published);
    // Catalog replies are protobuf: their shape is the generated types'.

    // Every kind of entry detail has, under a summary as State makes it.
    let mut question = Message::new(Role::Assistant, "Which one?".into());
    question.body = Body::Questions {
        id: "ask".into(),
        questions: vec![Question {
            title: "Which one?".into(),
            options: vec!["A".into(), "B".into()],
        }],
    };
    let mut review = Message::new(Role::Assistant, "Approved: cargo test".into());
    review.body = Body::Notice(Notice::Review(Review {
        status: ReviewStatus::Approved,
        risk: Some("low".into()),
        rationale: None,
        kind: "command".into(),
        action: "cargo test".into(),
    }));
    // A harness marker and an answer, user turns the Host reads for the phone.
    let command = Message::new(
        Role::User,
        "<command-name>/clear</command-name>\n<command-args></command-args>".into(),
    );
    let reply = Message::new(
        Role::User,
        r#"<send_user_message_question_reply>[{"answer":"A","question":"Which one?","questionItemId":"[\"request_user_input_async\",\"ask\",0]"}]</send_user_message_question_reply>"#.into(),
    );
    let mut answer = Message::new(Role::Assistant, "Done".into());
    answer.anchor = Some("turn-1".into());
    use crate::agent_history::activity::{self, Activity, FileChange, Hunk, Step};
    let transcript = Transcript {
        context_window: None,
        messages: vec![
            Message::new(Role::User, "go".into()).into(),
            question.into(),
            review.into(),
            command.into(),
            reply.into(),
            answer.into(),
        ],
        activity: vec![
            Activity {
                after: 1,
                steps: vec![
                    Step::File(FileChange::new(
                        "src/lib.rs".into(),
                        None,
                        activity::Change::Edit,
                        vec![Hunk {
                            old_start: 1,
                            new_start: 1,
                            lines: vec!["-old".into(), "+new".into()],
                        }],
                    )),
                    Step::Command(activity::Command {
                        command: "cargo test".into(),
                        description: Some("Run tests".into()),
                        failed: false,
                    }),
                ],
            }
            .into(),
        ],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    };
    let mut summary = Summary {
        source: meerkat_protocol::view::SessionSource::Meerkat,
        source_info: None,
        provider: Provider::Claude,
        session_id: core.control_id(0),
        title: "Session".into(),
        cwd,
        updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
        kind: "owned".into(),
        status: "done".into(),
        capabilities: core.owned_capabilities(0),
        states: core.owned_control_states(0),
    };
    let detail = Catalog::default();
    detail.publish(
        vec![Entry {
            summary: summary.clone(),
            source: Source::Owned(transcript.clone()),
            alive: true,
        }],
        false,
        None,
    );
    let result = detail_page(
        &detail,
        detail_request(summary.session_id.clone(), 50, true),
    );
    let messages = &result.messages;
    use pb::message::Body as B;
    let has = |f: &dyn Fn(&pb::Item) -> bool| messages.iter().any(f);
    let body = |m: &pb::Item| message_of(m).and_then(|m| m.body.clone());
    assert!(
        has(&|m| matches!(body(m), Some(B::Questions(_)))),
        "no questions"
    );
    assert!(
        has(&|m| matches!(body(m), Some(B::Answers(_)))),
        "no answers"
    );
    assert!(has(&|m| matches!(body(m), Some(B::Notice(_)))), "no notice");
    assert!(has(&|m| matches!(body(m), Some(B::Review(_)))), "no review");
    assert!(
        has(&|m| message_of(m).is_some_and(|m| m.fork_id.is_some())),
        "no fork_id"
    );
    assert!(
        has(&|m| matches!(&m.kind, Some(pb::item::Kind::Activity(a)) if a.steps.len() == 2)),
        "no steps"
    );
    assert_eq!(
        body(&messages[4]),
        Some(B::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Command(pb::notice::Command {
                name: "/clear".into(),
                args: String::new(),
            }))
        }))
    );
    assert_eq!(
        body(&messages[5]),
        Some(B::Answers(pb::Answers {
            items: vec![pb::answers::Answer {
                question_id: Some("ask".into()),
                index: Some(0),
                question: "Which one?".into(),
                answer: "A".into(),
            }]
        }))
    );
    // The newest page read again once its last reply has grown.
    let mut transcript = transcript;
    std::sync::Arc::make_mut(&mut transcript.messages[5])
        .text
        .push_str(", all green");
    detail.publish(
        vec![Entry {
            summary: summary.clone(),
            source: Source::Owned(transcript),
            alive: true,
        }],
        false,
        None,
    );
    let held = crate::remote::delta::Since {
        start: result.messages_start as usize,
        tags: messages.iter().map(|m| m.v.clone()).collect(),
        length: messages
            .last()
            .and_then(message_of)
            .map_or(0, |m| m.text.len()),
    };
    let grown = detail_page(
        &detail,
        ReadRequest::Detail {
            provider: Provider::Claude,
            session_id: summary.session_id.clone(),
            before: None,
            limit: 50,
            activity: true,
            since: Some(held),
        },
    );
    assert_eq!(grown.messages_from, 6);
    assert_eq!(
        grown.messages[0].kind,
        Some(pb::item::Kind::Append(pb::Append {
            text: ", all green".into()
        }))
    );
    // A summary of another kind and status reads as its enum values.
    let session_id = summary.session_id.clone();
    summary.kind = "history".into();
    summary.status = "archived".into();
    summary.capabilities = core.external_capabilities(Provider::Claude, "saved", "/");
    summary.states = core.external_control_states(
        Provider::Claude,
        "saved",
        crate::session_list::RowStatus::Done,
    );
    detail.publish(
        vec![Entry {
            summary,
            source: Source::Owned(Transcript::default()),
            alive: true,
        }],
        false,
        None,
    );
    let session = detail_page(&detail, detail_request(session_id, 50, false))
        .session
        .unwrap();
    assert_eq!(session.kind(), pb::SessionKind::History);
    assert_eq!(session.status(), pb::SessionStatus::Archived);
}

#[test]
fn host_messages_with_images_reach_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = host(dir.path());
    core.agent_chat.new_session(Provider::Claude, cwd);
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut message = Message::new(Role::User, "look".into());
    message.images = vec![
        meerkat_presentation::images::Image::from_bytes(png.into_inner().into()),
        meerkat_presentation::images::Image::unavailable(b"{\"type\":\"image\"}"),
    ];
    core.agent_chat.sessions[0].started = true;
    core.agent_chat.sessions[0].transcript.messages = vec![message.into()];
    let sid = core.control_id(0);
    let snapshot = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    let published = Catalog::default();
    core.publish_remote_catalog(&published);
    let detail = detail_page(&published, detail_request(sid.clone(), 50, false));
    let images = &message_of(&detail.messages[0]).unwrap().images;
    for variant in [pb::ImageVariant::Thumbnail, pb::ImageVariant::Original] {
        let request = pb::CatalogRequest {
            source_filter: None,
            kind: Some(pb::catalog_request::Kind::Image(pb::ImageRequest {
                provider: pb::Provider::Claude as i32,
                session_id: sid.clone(),
                index: 0,
                image_id: images[0].id.clone(),
                variant: variant as i32,
                offset: 0,
            })),
        };
        let reply = published
            .read(ReadRequest::try_from(request).unwrap())
            .unwrap();
        let Some(pb::catalog_reply::Kind::Image(chunk)) = reply.kind else {
            panic!("{reply:?}")
        };
        assert_eq!(chunk.variant(), variant);
        assert!(chunk.complete);
        assert_eq!(chunk.data.len() as u64, chunk.bytes);
    }
    // The snapshot shows them as catalog detail does.
    assert_eq!(&message_of(&snapshot.messages[0]).unwrap().images, images);
    assert_eq!(images[0].media_type, "image/png");
    assert_eq!((images[0].width, images[0].height), (3, 2));
    assert!(images[1].unavailable);
    assert_eq!(images[1].width, 0);
}

#[test]
fn every_notice_reaches_the_phone_as_its_kind() {
    use crate::remote::catalog::body_pb;
    let mut bodies: Vec<_> = [
        "<command-name>/review</command-name><command-args>src  --fast</command-args>",
        "<bash-input>git status</bash-input>",
        "[Request interrupted by user for tool use]",
        "<task-notification><summary>Build finished</summary></task-notification>",
        "<bash-stdout>ok</bash-stdout><bash-stderr></bash-stderr>",
        "<local-command-stdout>(no content)</local-command-stdout>",
    ]
    .map(|text| Message::new(Role::User, text.into()).body)
    .into();
    bodies.push(Body::Notice(Notice::Warning(
        "Network access was blocked.".into(),
    )));
    let mut kinds = std::collections::BTreeSet::new();
    for body in bodies {
        let body = body_pb(&body).unwrap_or_else(|| panic!("{body:?}"));
        let pb::message::Body::Notice(pb::Notice { kind: Some(kind) }) = body else {
            panic!("{body:?}")
        };
        use pb::notice::Kind;
        kinds.insert(match kind {
            Kind::Command(_) => "command",
            Kind::Interrupted(_) => "interrupted",
            Kind::Task(_) => "task",
            Kind::Output(_) => "output",
            Kind::Warning(_) => "warning",
            // Phones are told of them as a task: never this.
            Kind::Sessions(_) => "sessions",
        });
    }
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        ["command", "interrupted", "output", "task", "warning"]
    );
}

#[test]
fn session_reports_reach_phones_as_background_tasks() {
    use crate::agent_history::SessionReport;
    use crate::remote::catalog::body_pb;
    let report = |title: &str| SessionReport {
        title: title.into(),
        branch: None,
        report: "done".into(),
    };
    let body = Body::Notice(Notice::Sessions(vec![report("A"), report("B")]));
    let body = body_pb(&body).unwrap();
    assert_eq!(
        body,
        pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Task(pb::notice::Task {
                summary: "A、B".into(),
            })),
        })
    );
}

#[test]
fn subagent_updates_reach_live_snapshots_and_catalog_without_message_deltas() {
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = host(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().display().to_string());
    core.agent_chat.sessions[0].started = true;
    let _worker = core.agent_chat.sessions[0].connect_for_test();
    let context = core.agent_chat.sessions[0].context.clone();
    let event = |payload| {
        Input::AgentEvent(ProviderEvent::Message {
            context: context.clone(),
            provider: "claude",
            payload,
        })
    };
    core.input(event(json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Agent","input":{"description":"Review","run_in_background":true}}]}})));
    use pb::SubagentStatus as S;
    let agent = |snapshot: &pb::Snapshot| snapshot.subagents.as_ref().unwrap().items[0].clone();
    let before = core.control_snapshot(0);
    assert_eq!(agent(&before).status(), S::Running);
    core.input(event(json!({"type":"system","subtype":"task_notification","task_id":"a","tool_use_id":"t","status":"completed","usage":{"duration_ms":55000,"total_tokens":7400,"tool_uses":10}})));
    let after = core.control_snapshot(0);
    assert_eq!(after.messages, before.messages);
    assert_eq!(agent(&after).status(), S::Completed);
    assert_eq!(agent(&after).total_tokens, Some(7400));
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let detail = detail_page(&catalog, detail_request(core.control_id(0), 1, false));
    assert_eq!(detail.subagents, after.subagents);
}

#[test]
fn task_lists_reach_live_snapshots_and_catalog_while_a_process_runs() {
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = host(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().display().to_string());
    core.agent_chat.sessions[0].started = true;
    let context = core.agent_chat.sessions[0].context.clone();
    let event = |payload| {
        Input::AgentEvent(ProviderEvent::Message {
            context: context.clone(),
            provider: "claude",
            payload,
        })
    };
    core.input(event(json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"TodoWrite","input":{"todos":[{"content":"Read","status":"completed"},{"content":"Build","status":"in_progress"},{"content":"Ship","status":"pending"}]}}]}})));
    core.input(event(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"Todos have been modified successfully."}]}})));
    let detail = |core: &mut HostCore| {
        let catalog = Catalog::default();
        core.publish_remote_catalog(&catalog);
        detail_page(&catalog, detail_request(core.control_id(0), 10, false)).plan
    };
    // No process runs the session: the list it stopped on is history.
    assert_eq!(core.control_snapshot(0).plan, None);
    assert_eq!(detail(&mut core), None);
    let _worker = core.agent_chat.sessions[0].connect_for_test();
    let step = |text: &str, status: pb::PlanStatus| pb::PlanStep {
        text: text.into(),
        status: status as i32,
    };
    let expected = pb::Plan {
        steps: vec![
            step("Read", pb::PlanStatus::Completed),
            step("Build", pb::PlanStatus::InProgress),
            step("Ship", pb::PlanStatus::Pending),
        ],
    };
    assert_eq!(core.control_snapshot(0).plan, Some(expected.clone()));
    assert_eq!(detail(&mut core), Some(expected));
}

#[test]
fn agents_of_a_conversation_without_a_process_reach_the_phone_as_unknown() {
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = host(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().display().to_string());
    core.agent_chat.sessions[0].started = true;
    let context = core.agent_chat.sessions[0].context.clone();
    // Replayed from what was saved: no worker of meerkat's runs the session.
    core.input(Input::AgentEvent(ProviderEvent::Message {
        context,
        provider: "claude",
        payload: json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Agent","input":{"description":"Review","run_in_background":true}}]}}),
    }));
    let detail = |core: &mut HostCore| {
        let catalog = Catalog::default();
        core.publish_remote_catalog(&catalog);
        detail_page(&catalog, detail_request(core.control_id(0), 10, true))
    };
    use pb::SubagentStatus as S;
    let status = |detail: &pb::DetailResult| detail.subagents.as_ref().unwrap().items[0].status();
    let step = |detail: &pb::DetailResult| {
        let activity = detail
            .messages
            .iter()
            .find_map(|m| match &m.kind {
                Some(pb::item::Kind::Activity(a)) => Some(a),
                _ => None,
            })
            .unwrap();
        match &activity.steps[0].kind {
            Some(pb::step::Kind::Subagent(agent)) => agent.status(),
            other => panic!("{other:?}"),
        }
    };
    let snapshot_status = |snapshot: pb::Snapshot| snapshot.subagents.unwrap().items[0].status();
    assert_eq!(snapshot_status(core.control_snapshot(0)), S::Unknown);
    let ended = detail(&mut core);
    assert_eq!(status(&ended), S::Unknown);
    assert_eq!(step(&ended), S::Unknown);
    let _worker = core.agent_chat.sessions[0].connect_for_test();
    assert_eq!(snapshot_status(core.control_snapshot(0)), S::Running);
    let alive = detail(&mut core);
    assert_eq!(status(&alive), S::Running);
    assert_eq!(step(&alive), S::Running);
}
