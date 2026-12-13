use super::fixtures;
use super::*;
use crate::{
    agent_history::{Message, Role},
    remote::{
        catalog::{Catalog, ReadRequest},
        protocol::pb,
    },
    runtime::Provider,
};
fn sessions(catalog: &Catalog) -> pb::SessionsResult {
    let reply = catalog
        .read(ReadRequest::Sessions {
            offset: 0,
            limit: 50,
        })
        .unwrap();
    match reply.kind {
        Some(pb::catalog_reply::Kind::Sessions(page)) => page,
        other => panic!("{other:?}"),
    }
}
fn detail(catalog: &Catalog, provider: Provider, session_id: String) -> pb::DetailResult {
    let reply = catalog
        .read(ReadRequest::Detail {
            provider,
            session_id,
            before: None,
            limit: 50,
            activity: false,
            since: None,
        })
        .unwrap();
    match reply.kind {
        Some(pb::catalog_reply::Kind::Detail(page)) => page,
        other => panic!("{other:?}"),
    }
}
fn message(detail: &pb::DetailResult, index: usize) -> &pb::Message {
    match &detail.messages[index].kind {
        Some(pb::item::Kind::Message(message)) => message,
        other => panic!("{other:?}"),
    }
}
#[test]
fn title_event_updates_cached_rows_without_reloading_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    fixtures::list(
        &mut core,
        crate::agent_history::Session {
            provider: Provider::Codex,
            id: "cli".into(),
            title: "old preview".into(),
            cwd: "/project".into(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        },
    );
    let revision = core.remote_catalog_revision;
    core.input(Input::CodexTitlesChanged(std::collections::HashMap::from(
        [("cli".into(), "CLI name".into())],
    )));
    assert_ne!(core.remote_catalog_revision, revision);
    assert!(!core.agent_history.refreshing());
    assert_eq!(
        core.session_rows(std::time::SystemTime::now())[0].title,
        "CLI name"
    );
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    assert_eq!(sessions(&catalog).sessions[0].title, "CLI name");
}
#[test]
fn catalog_revision_ignores_what_is_shown_and_tracks_session_actions() {
    use meerkat_protocol::view::{Provider as WireProvider, SessionAddress, SessionLocation};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().join("agent-home"));
    let project = dir.path().to_string_lossy().into_owned();
    let owner = fixtures::connect(&mut core);
    let added = fixtures::add_project(&mut core, owner, &project);
    assert!(fixtures::acknowledged(&added), "{added:?}");
    let before = core.remote_catalog_revision;
    // Drafts are the client's, never the Host's; what a client looks at is not the phone's
    // either.
    let c = fixtures::desktop(&mut core);
    let elsewhere = SessionAddress::new(WireProvider::Claude, "elsewhere").unwrap();
    fixtures::look_at(&mut core, c, Some(elsewhere));
    assert_eq!(core.remote_catalog_revision, before);
    let created = fixtures::create(
        &mut core,
        c,
        WireProvider::Claude,
        SessionLocation::Project(project),
        "hello",
    );
    assert_ne!(core.remote_catalog_revision, before);
    let after = core.remote_catalog_revision;
    fixtures::look_at(&mut core, c, Some(created));
    fixtures::look_at(&mut core, c, None);
    assert_eq!(core.remote_catalog_revision, after);
}
#[test]
fn owned_detail_carries_the_reviews_it_shows() {
    use crate::agent_history::{Body, Notice, Review, ReviewStatus};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Codex, "/tmp/codex".into());
    let chat = &mut core.agent_chat.sessions[0];
    chat.started = true;
    let review = Review {
        status: ReviewStatus::Denied,
        risk: Some("high".into()),
        rationale: Some("Deletes files".into()),
        kind: "command".into(),
        action: "rm -rf build".into(),
    };
    chat.transcript.messages.push(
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
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let detail = detail(&catalog, Provider::Codex, core.control_id(0));
    let Some(pb::message::Body::Review(review)) = &message(&detail, 0).body else {
        panic!("{detail:?}")
    };
    assert_eq!(review.status(), pb::ReviewStatus::Denied);
    assert_eq!(review.risk(), pb::ReviewRisk::High);
    assert_eq!(review.kind(), pb::ReviewKind::Command);
    assert_eq!(review.rationale.as_deref(), Some("Deletes files"));
    assert_eq!(review.action, "rm -rf build");
}
#[test]
fn review_values_the_phone_does_not_know_are_unspecified() {
    use crate::agent_history::{Body, Notice, Review, ReviewStatus};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Codex, "/tmp/codex".into());
    let chat = &mut core.agent_chat.sessions[0];
    chat.started = true;
    let reviews = [
        Review {
            status: ReviewStatus::Other("escalated".into()),
            risk: Some("extreme".into()),
            rationale: None,
            kind: "teleport".into(),
            action: String::new(),
        },
        Review {
            status: ReviewStatus::Reviewing,
            risk: None,
            rationale: None,
            kind: "execve".into(),
            action: "ls -la".into(),
        },
    ];
    for review in reviews {
        chat.transcript.messages.push(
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
    }
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let detail = detail(&catalog, Provider::Codex, core.control_id(0));
    let review = |i: usize| match &message(&detail, i).body {
        Some(pb::message::Body::Review(review)) => review.clone(),
        other => panic!("{other:?}"),
    };
    // Unknown names stay readable in Message.text; the enums say only what is known.
    let unknown = review(0);
    assert_eq!(unknown.status(), pb::ReviewStatus::Unspecified);
    assert_eq!(unknown.risk(), pb::ReviewRisk::Unspecified);
    assert_eq!(unknown.kind(), pb::ReviewKind::Unspecified);
    assert!(message(&detail, 0).text.contains("escalated"));
    // execve is an argv command: the phone draws it as one.
    let execve = review(1);
    assert_eq!(execve.status(), pb::ReviewStatus::Reviewing);
    assert_eq!(execve.risk(), pb::ReviewRisk::Unspecified);
    assert_eq!(execve.kind(), pb::ReviewKind::Command);
}
#[test]
fn owned_detail_carries_the_answers_it_shows() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Codex, "/tmp/codex".into());
    let chat = &mut core.agent_chat.sessions[0];
    chat.started = true;
    chat.transcript.messages.push(Message::new(
        Role::User,
        r#"<send_user_message_question_reply>[{"answer":"Cats","question":"Cats or dogs?"}]</send_user_message_question_reply>"#.into(),
    ).into());
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let detail = detail(&catalog, Provider::Codex, core.control_id(0));
    assert_eq!(
        message(&detail, 0).body,
        Some(pb::message::Body::Answers(pb::Answers {
            items: vec![pb::answers::Answer {
                question_id: None,
                index: None,
                question: "Cats or dogs?".into(),
                answer: "Cats".into(),
            }]
        }))
    );
}
#[test]
fn owned_detail_forks_through_a_reply_a_warning_follows() {
    use crate::agent_history::{Body, Notice};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Codex, "/tmp/codex".into());
    let chat = &mut core.agent_chat.sessions[0];
    chat.started = true;
    let mut reply = Message::new(Role::Assistant, "Done".into());
    reply.anchor = Some("turn-1".into());
    let warning = "Network access was blocked.";
    chat.transcript.messages.extend(
        [
            Message::new(Role::User, "go".into()),
            reply,
            Message {
                role: Role::Assistant,
                text: warning.into(),
                body: Body::Notice(Notice::Warning(warning.into())),
                turn_start: false,
                anchor: None,
                images: Vec::new(),
                annotations: Vec::new(),
            },
        ]
        .map(std::sync::Arc::new),
    );
    chat.transcript
        .turns
        .push(crate::agent_history::usage::Turn {
            after: 2,
            duration_ms: Some(5517),
            tokens: None,
        });
    let controlled = core.control_state(0);
    let shown = super::fixtures::message_of(&controlled.messages[1]);
    assert_eq!(shown.duration_ms, Some(5517));
    assert!(shown.turn_end);
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let detail = detail(&catalog, Provider::Codex, core.control_id(0));
    let reply = message(&detail, 1);
    assert_eq!(reply.fork_id.as_deref(), Some("turn-1"), "{detail:?}");
    assert_eq!(reply.duration_ms, Some(5517));
    assert!(reply.turn_end);
}
#[test]
fn an_owned_snapshot_is_dated_as_its_list_row() {
    use std::time::{Duration, UNIX_EPOCH};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Codex, "/tmp/codex".into());
    let chat = &mut core.agent_chat.sessions[0];
    chat.started = true;
    chat.native_id = Some("thread-1".into());
    chat.session.updated = UNIX_EPOCH + Duration::from_secs(100);
    // A terminal has continued it since: the listing knows of a later turn.
    core.agent_history.sessions = [crate::agent_history::Session {
        provider: Provider::Codex,
        id: "thread-1".into(),
        title: "listed".into(),
        cwd: "/tmp/codex".into(),
        source: None,
        source_raw: None,
        origin: crate::agent_history::Origin::File(dir.path().join("rollout.jsonl")),
        updated: UNIX_EPOCH + Duration::from_secs(200),
    }]
    .into();
    let snapshot = core.control_state(0);
    assert_eq!(snapshot.session.unwrap().updated_ms, 200_000);
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let listed = sessions(&catalog)
        .sessions
        .into_iter()
        .find(|s| s.session_id == core.control_id(0))
        .unwrap();
    assert_eq!(listed.updated_ms, 200_000);
}
#[test]
fn catalog_projects_the_sidebar_and_owned_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, "/tmp/claude".into());
    core.agent_chat
        .new_session(Provider::Codex, "/tmp/codex".into());
    core.agent_chat.sessions[0]
        .transcript
        .messages
        .push(Message::new(Role::User, "owned prompt".into()).into());
    let rows = core.session_rows(std::time::SystemTime::now());
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let list = sessions(&catalog);
    assert_eq!(list.sessions.len(), rows.len());
    for row in rows {
        let session_id = if let crate::session_list::RowKind::Owned(index) = row.kind {
            core.control_id(index.0)
        } else {
            row.key.1
        };
        let detail = detail(&catalog, row.key.0, session_id);
        let session = detail.session.as_ref().unwrap();
        if session.provider() == pb::Provider::Claude {
            assert_eq!(message(&detail, 0).text, "owned prompt");
        }
        // The list and the detail project the session alike.
        let listed = list
            .sessions
            .iter()
            .find(|s| s.session_id == session.session_id)
            .unwrap();
        assert_eq!(listed, session);
    }
}

#[test]
fn running_history_tally_and_steer_reply_do_not_end_a_turn() {
    use crate::agent_history::{Transcript, usage::Turn};
    let mut first = Message::new(Role::Assistant, "Checking".into());
    first.anchor = Some("t".into());
    let mut transcript = Transcript::default();
    transcript.messages.push(std::sync::Arc::new(first));
    transcript.turns.push(Turn {
        after: 1,
        duration_ms: Some(100),
        tokens: None,
    });
    let turn = |transcript: &Transcript, ended| {
        let (_, end, duration) = crate::remote::catalog::turn_fields(transcript, 0, true, ended);
        (end, duration)
    };
    assert_eq!(turn(&transcript, false), (false, None));
    transcript.messages.push(std::sync::Arc::new(Message::new(
        Role::User,
        "steer".into(),
    )));
    // A new prompt waiting for its first reply must not hide the completed previous turn.
    assert_eq!(turn(&transcript, false), (true, Some(100)));
    let mut last = Message::new(Role::Assistant, "Done".into());
    last.anchor = Some("t".into());
    transcript.messages.push(std::sync::Arc::new(last));
    assert_eq!(turn(&transcript, true), (false, None));
}
