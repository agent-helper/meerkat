//! The conversation window's State over the protocol: what it watches, tells and asks of
//! the Host for what the user does, fed the resources and replies the Host worker would
//! deliver (`fixtures`). No Host runs here; what the Host does with each request is the
//! Host's own tests' (`crates/meerkat-host`).

use super::answers::AnswerEdit;
use super::fixtures::*;
use super::sessions::{Origin, Selection, listing_keys, session_keys};
use crate::drafts::Notice;
use crate::hosts::{ClientUpdate, HostReply, WorkerCommand};
use crate::tray::Action;
use meerkat_client::ClientError;
use meerkat_protocol::view::{
    ApprovalChoice, ApprovalChoiceKind, AttachmentUploadResult, ClientOperation,
    ClientReplyPayload, DeferredForkIntent, DeferredForkState, FilePreview, FilePreviewContent,
    ImagePayload, ImageReference, InputRecord, InputState, NoticeKind, NoticeLocation,
    ObservationOperation, OperationAcknowledged, PendingDetailPage, PendingKind, PendingQuestion,
    PendingRequest, PermissionSelection, PreviewText, PreviewTextFormat, Provider, QuestionAnswer,
    QuestionOption, ResourceContext, ResourceKey, SessionAddress, SessionLocation,
    SessionOperation, SessionResource, SubmitMode, SubmittedPrompt,
};

fn select(state: &mut super::State, address: &meerkat_protocol::view::SessionAddress) {
    state.apply(Action::Select(Selection::session(&host(), address)));
}

/// State listing one idle session of the Host's own, selected, its resources read.
fn viewing(address: &meerkat_protocol::view::SessionAddress) -> (super::State, tempfile::TempDir) {
    let (mut state, directory) = listing(
        vec![summary(address, "Fix")],
        vec![project("/p/app", "app")],
    );
    select(&mut state, address);
    give(
        &mut state,
        key(address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(address, vec![user("hi")]))),
    );
    give(
        &mut state,
        key(address, SessionResource::Queue),
        ClientReplyPayload::Queue(Box::new(queue(address, 3, &[]))),
    );
    give(
        &mut state,
        key(address, SessionResource::Configuration),
        ClientReplyPayload::SessionConfiguration(Box::new(configuration(address, 5))),
    );
    state.take_worker_commands();
    (state, directory)
}

fn type_draft(state: &mut super::State, text: &str) {
    state.apply(Action::SetAgentDraft(text.into()));
}

// ---- Selection, watches and presence ----

#[test]
fn connecting_watches_the_list_once_and_tells_the_host_what_this_connection_shows() {
    let (mut state, _directory) = super::fixtures::connected();
    let host = host();
    assert!(
        state
            .hosts
            .slot(&host)
            .unwrap()
            .watched()
            .starts_with(&listing_keys(true))
    );
    state.apply(Action::OpenChat);
    let sent: Vec<_> = operations(&mut state)
        .into_iter()
        .map(|(_, op)| op)
        .collect();
    assert!(sent.contains(&ClientOperation::SetClientPresence {
        list_open: true,
        notifications_open: false
    }));
    // Nothing changed: nothing is told again.
    state.apply(Action::ToggleSidebar);
    assert_eq!(operations(&mut state), []);
    // A reconnect on the same client keeps the watch, and tells the new connection again.
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::Connected {
            welcome: meerkat_protocol::view::ServiceWelcome {
                managed_connection: None,
                host_name: None,
                request_id: "hello-2".into(),
                identity: identity(),
                profile: meerkat_protocol::view::ClientProfile::Desktop,
                role: meerkat_protocol::view::DeviceRole::Owner,
                capabilities: meerkat_protocol::view::ServiceCapabilities {
                    github: true,
                    github_icon_refresh: true,
                    host_metrics: true,
                    desktop: true,
                    management: true,
                },
            },
            machine: None,
            restarted: false,
        },
    });
    let commands = state.take_worker_commands();
    assert!(watches(&commands).is_empty(), "{commands:?}");
    let told: Vec<_> = commands
        .into_iter()
        .filter_map(|command| match command {
            WorkerCommand::Operation { operation, .. } => Some(operation),
            _ => None,
        })
        .collect();
    assert!(
        told.contains(&ClientOperation::SetClientView(None)),
        "{told:?}"
    );
    assert!(told.contains(&ClientOperation::SetClientPresence {
        list_open: true,
        notifications_open: false
    }));
}

#[test]
fn mission_control_tells_the_host_the_user_is_out_of_the_session() {
    let (mut state, _directory) = super::fixtures::connected();
    state.apply(Action::OpenChat);
    operations(&mut state);
    let presence = |state: &mut crate::state::State| {
        operations(state)
            .into_iter()
            .filter_map(|(_, op)| match op {
                ClientOperation::SetClientPresence {
                    notifications_open, ..
                } => Some(notifications_open),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    state.apply(Action::ToggleMission);
    assert_eq!(presence(&mut state), [true]);
    state.apply(Action::ToggleMission);
    assert_eq!(presence(&mut state), [false]);
}

#[test]
fn selecting_a_session_watches_its_resources_once_and_moving_on_unwatches_them() {
    let (a, b) = (address("a"), address("b"));
    let (mut state, _directory) = listing(
        vec![summary(&a, "A"), summary(&b, "B")],
        vec![project("/p/app", "app")],
    );
    select(&mut state, &a);
    let commands = state.take_worker_commands();
    assert_eq!(watches(&commands), [(true, session_keys(&a))]);
    let told: Vec<_> = commands
        .iter()
        .filter_map(|c| match c {
            WorkerCommand::Operation { operation, .. } => Some(operation.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(told, [ClientOperation::SetClientView(Some(a.clone()))]);
    // Selected again: watched and told already.
    select(&mut state, &a);
    assert_eq!(state.take_worker_commands(), []);
    select(&mut state, &b);
    let commands = state.take_worker_commands();
    assert_eq!(
        watches(&commands),
        [(false, session_keys(&a)), (true, session_keys(&b))]
    );
    assert!(
        state
            .shown()
            .unwrap()
            .summary
            .is_some_and(|s| s.title == "B")
    );
}

#[test]
fn the_session_shown_is_marked_read_once_per_revision_of_its_marks() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    give(
        &mut state,
        key(&a, SessionResource::Marks),
        ClientReplyPayload::Marks(Box::new(marks(&a, 4, true))),
    );
    let marked = vec![ClientOperation::Sessions(SessionOperation::SetMarks {
        session: a.clone(),
        expected_revision: 4,
        archived: None,
        unread: Some(false),
    })];
    let sent: Vec<_> = operations(&mut state)
        .into_iter()
        .map(|(_, op)| op)
        .collect();
    assert_eq!(sent, marked);
    // The same revision again asks nothing more.
    give(
        &mut state,
        key(&a, SessionResource::Marks),
        ClientReplyPayload::Marks(Box::new(marks(&a, 4, true))),
    );
    assert_eq!(operations(&mut state), []);
}

#[test]
fn a_shared_daemon_thread_is_joined_and_shown_as_the_session_the_host_opens() {
    let thread = codex("t-1");
    let mut shared = summary(&thread, "Daemon");
    shared.presentation = Some(presentation(
        meerkat_protocol::view::SessionOriginKind::Shared,
    ));
    shared.capabilities.join = true;
    let (mut state, _directory) = listing(vec![shared], Vec::new());
    select(&mut state, &thread);
    let joined = operations(&mut state)
        .into_iter()
        .find(|(_, op)| *op == ClientOperation::Sessions(SessionOperation::Join(thread.clone())))
        .expect("joined")
        .0;
    let opened = codex("remote:1:t-1");
    answer(&mut state, joined, super::fixtures::opened(&opened));
    assert_eq!(
        state.chat.selection,
        Some(Selection::session(&host(), &opened))
    );
}

#[test]
fn a_join_answered_after_the_user_went_elsewhere_is_not_shown() {
    let (thread, other) = (codex("t-1"), address("other"));
    let mut shared = summary(&thread, "Daemon");
    shared.presentation = Some(presentation(
        meerkat_protocol::view::SessionOriginKind::Shared,
    ));
    shared.capabilities.join = true;
    let (mut state, _directory) = listing(vec![shared, summary(&other, "Other")], Vec::new());
    select(&mut state, &thread);
    let joined = operations(&mut state).last().unwrap().0;
    select(&mut state, &other);
    answer(
        &mut state,
        joined,
        super::fixtures::opened(&codex("remote:1:t-1")),
    );
    assert_eq!(
        state.chat.selection,
        Some(Selection::session(&host(), &other))
    );
}

// ---- Transcript ----

#[test]
fn transcript_images_are_read_once() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let mut sent = user("look");
    sent.images = vec![ImageReference {
        id: "img-1".into(),
        metadata: None,
    }];
    let detail = conversation(&a, vec![sent, reply("**bold**")]);
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail.clone())),
    );
    let reads: Vec<_> = operations(&mut state)
        .into_iter()
        .filter(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .collect();
    assert_eq!(reads.len(), 1);
    // Re-read unchanged: no second image read.
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail)),
    );
    assert!(operations(&mut state).is_empty());
    assert!(state.message_image("img-1").is_none(), "not read yet");
    let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
    answer(
        &mut state,
        reads[0].0,
        ClientReplyPayload::Image(Box::new(ImagePayload {
            context: ResourceContext {
                identity: identity(),
                session: a.clone(),
            },
            image: ImageReference {
                id: "img-1".into(),
                metadata: None,
            },
            data: meerkat_presentation::images::encode_png(&pixels),
        })),
    );
    assert!(
        state
            .message_image("img-1")
            .is_some_and(|image| image.data.is_some())
    );
}

#[test]
fn earlier_messages_are_read_before_the_page_and_shown_ahead_of_it() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let mut detail = conversation(&a, vec![reply("latest")]);
    detail.transcript.start = 2;
    detail.transcript.previous_before = Some(2);
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail)),
    );
    operations(&mut state);
    state.apply(Action::ReadEarlier);
    let (ticket, read) = operations(&mut state).pop().unwrap();
    assert_eq!(
        read,
        ClientOperation::ReadConversation {
            session: a.clone(),
            before: Some(2),
            limit: meerkat_protocol::view::MAX_DESKTOP_PAGE_ITEMS,
        }
    );
    let mut first = user("first");
    first.images.push(ImageReference {
        id: "earlier-photo".into(),
        metadata: None,
    });
    let earlier = conversation(&a, vec![first, reply("second")]);
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::Conversation(Box::new(earlier)),
    );
    assert!(
        operations(&mut state)
            .into_iter()
            .any(|(_, op)| matches!(op,
        ClientOperation::ReadImage { image_id, .. } if image_id == "earlier-photo"))
    );
    let shown: Vec<_> = state
        .transcript()
        .unwrap()
        .messages()
        .map(|(at, m)| (at, m.text.clone()))
        .collect();
    assert_eq!(
        shown,
        [
            (0, "first".into()),
            (1, "second".into()),
            (2, "latest".into())
        ]
    );
}

// ---- Composer: sending ----

#[test]
fn a_message_goes_as_input_and_comes_back_when_the_host_refuses_it() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    type_draft(&mut state, "hello");
    state.apply(Action::SendAgentMessage);
    let commands = state.take_worker_commands();
    let [
        WorkerCommand::Operation {
            ticket,
            operation,
            basis,
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("{commands:?}");
    };
    assert_eq!(
        *operation,
        ClientOperation::SubmitInput {
            session: a.clone(),
            text: "hello".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Send,
        }
    );
    assert_eq!(
        basis.as_ref(),
        Some(&identity().epoch),
        "bound to the run read"
    );
    assert!(state.shown_composer().draft.is_empty(), "on its way");
    type_draft(&mut state, "more");
    refuse(&mut state, *ticket, "agent_unavailable");
    let composer = state.shown_composer();
    assert_eq!(
        composer.draft, "hello\n\nmore",
        "back ahead of what was typed"
    );
    assert!(matches!(&composer.notice, Some(Notice::Refused(f)) if f.code == "agent_unavailable"));
}

#[test]
fn a_running_session_queues_the_message_or_steers_it_into_the_turn() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let mut running = summary(&a, "Fix");
    running.state.running = true;
    deliver(
        &mut state,
        vec![root(snapshot(
            vec![running],
            vec![project("/p/app", "app")],
        ))],
    );
    operations(&mut state);
    type_draft(&mut state, "next");
    state.apply(Action::SendAgentMessage);
    type_draft(&mut state, "  now  ");
    state.apply(Action::SteerAgentMessage);
    let modes: Vec<_> = operations(&mut state)
        .into_iter()
        .filter_map(|(_, op)| match op {
            ClientOperation::SubmitInput { text, mode, .. } => Some((text, mode)),
            _ => None,
        })
        .collect();
    assert_eq!(
        modes,
        [
            ("next".into(), SubmitMode::Enqueue),
            ("now".into(), SubmitMode::Steer)
        ]
    );
}

#[test]
fn a_running_external_agy_session_accepts_a_queued_draft() {
    let a = SessionAddress::new(Provider::Antigravity, "terminal").unwrap();
    let (mut state, _directory) = viewing(&a);
    let mut external = external_summary(&a, "Terminal", true);
    external.capabilities.enqueue = true;
    external.state.read_only = false;
    deliver(&mut state, vec![root(snapshot(vec![external], vec![]))]);
    operations(&mut state);
    type_draft(&mut state, "next");
    state.apply(Action::SendAgentMessage);
    assert!(operations(&mut state).iter().any(|(_, op)| matches!(op,
        ClientOperation::SubmitInput { session, text, mode: SubmitMode::Enqueue, .. }
        if session == &a && text == "next")));
}

#[test]
fn a_lost_reply_says_so_and_is_never_sent_again() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    type_draft(&mut state, "hello");
    state.apply(Action::SendAgentMessage);
    let (ticket, _) = operations(&mut state).pop().unwrap();
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::Done(Err(ClientError::OutcomeUnknown {
            request_id: "r".into(),
            epoch: identity().epoch,
            reason: meerkat_client::UnknownReason::Disconnected,
        })),
    });
    // Waiting for the lookup: nothing sent again, the draft not yet back.
    assert_eq!(operations(&mut state), []);
    assert!(state.shown_composer().draft.is_empty());
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::LookedUp(Err(ClientError::Connect("gone".into()))),
    });
    let composer = state.shown_composer();
    assert_eq!(composer.draft, "hello");
    assert_eq!(composer.notice, Some(Notice::Unknown));
    assert_eq!(operations(&mut state), []);
}

#[test]
fn a_message_looked_up_as_taken_stays_gone() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    type_draft(&mut state, "hello");
    state.apply(Action::SendAgentMessage);
    let (ticket, _) = operations(&mut state).pop().unwrap();
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::Done(Err(ClientError::OutcomeUnknown {
            request_id: "r".into(),
            epoch: identity().epoch,
            reason: meerkat_client::UnknownReason::Disconnected,
        })),
    });
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::LookedUp(Ok(InputRecord {
            context: ResourceContext {
                identity: identity(),
                session: a.clone(),
            },
            id: "r".into(),
            revision: 1,
            status: InputState::Accepted,
            queue_id: None,
            native_turn_id: None,
            error: None,
        })),
    });
    assert!(state.shown_composer().draft.is_empty());
    assert_eq!(state.shown_composer().notice, None);
}

#[test]
fn offline_nothing_goes_and_the_draft_stays() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    state.apply(Action::ClientEvent {
        host_id: host(),
        event: ClientUpdate::Disconnected {
            reason: "lost".into(),
        },
    });
    assert!(!state.shown().unwrap().online);
    assert!(state.hosts.slot(&host()).unwrap().watched_data_stale());
    type_draft(&mut state, "hello");
    state.apply(Action::SendAgentMessage);
    assert_eq!(operations(&mut state), []);
    assert_eq!(state.shown_composer().draft, "hello");
    assert_eq!(state.shown_composer().notice, Some(Notice::Offline));
}

#[test]
fn a_history_session_is_resumed_with_its_message() {
    let a = address("old");
    let (mut state, _directory) = listing(vec![history_summary(&a, "Old")], Vec::new());
    select(&mut state, &a);
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&a, vec![user("hi")]))),
    );
    operations(&mut state);
    assert!(state.shown().unwrap().resumable());
    assert!(state.takes_input());
    type_draft(&mut state, "go on");
    state.apply(Action::SendAgentMessage);
    let (_, sent) = operations(&mut state).pop().unwrap();
    assert_eq!(
        sent,
        ClientOperation::Sessions(SessionOperation::Resume {
            session: a.clone(),
            input: Some(SubmittedPrompt {
                text: "go on".into(),
                attachments: Vec::new(),
            }),
        })
    );
}

#[test]
fn a_session_open_elsewhere_takes_no_message() {
    let a = address("live");
    let (mut state, _directory) = listing(vec![external_summary(&a, "Live", true)], Vec::new());
    select(&mut state, &a);
    operations(&mut state);
    assert!(state.shown().unwrap().external());
    assert!(!state.takes_input());
    type_draft(&mut state, "hello");
    state.apply(Action::SendAgentMessage);
    assert_eq!(operations(&mut state), []);
}

#[test]
fn images_go_up_in_chunks_before_the_message_that_names_them() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([9, 9, 9, 255]));
    let picture = meerkat_presentation::images::Image::from_bytes(
        meerkat_presentation::images::encode_png(&pixels).into(),
    );
    let bytes = picture.data.as_ref().unwrap().bytes.len() as u64;
    state.apply(Action::ImagesPrepared {
        conversation: Selection::session(&host(), &a),
        job: 0,
        results: Vec::new(),
    });
    state
        .chat
        .composers
        .entry(Selection::session(&host(), &a))
        .or_default()
        .images
        .push(picture);
    type_draft(&mut state, "see");
    state.apply(Action::SendAgentMessage);
    let (ticket, put) = operations(&mut state).pop().unwrap();
    assert!(matches!(
        put,
        ClientOperation::Attachments(meerkat_protocol::view::AttachmentOperation::Put {
            offset: 0,
            ..
        })
    ));
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::AttachmentUpload(Box::new(AttachmentUploadResult {
            attachment_id: "att-1".into(),
            next_offset: bytes,
            photo: None,
        })),
    );
    let (_, sent) = operations(&mut state).pop().unwrap();
    assert_eq!(
        sent,
        ClientOperation::SubmitInput {
            session: a.clone(),
            text: "see".into(),
            attachments: vec!["att-1".into()],
            mode: SubmitMode::Send,
        }
    );
}

// ---- Drafts ----

#[test]
fn a_new_session_starts_where_the_session_shown_is_and_opens_with_its_first_message() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    state.apply(Action::NewAgentSession);
    let Some(Selection::Draft(id)) = state.chat.selection.clone() else {
        panic!("a draft shown");
    };
    assert_eq!(
        state.chat.drafts[&id].origin,
        Origin::New {
            location: SessionLocation::Project("/p/app".into()),
            source: None,
        }
    );
    assert!(state.takes_input());
    state.apply(Action::SetAgentPermission(PermissionSelection::Plan));
    type_draft(&mut state, "start");
    state.apply(Action::SendAgentMessage);
    let (ticket, create) = operations(&mut state).pop().unwrap();
    assert_eq!(
        create,
        ClientOperation::Sessions(SessionOperation::Create {
            provider: Provider::Claude,
            location: SessionLocation::Project("/p/app".into()),
            source: None,
            input: SubmittedPrompt {
                text: "start".into(),
                attachments: Vec::new(),
            },
            permission: Some(PermissionSelection::Plan),
            model: None,
            effort: None,
            worktree: false,
        })
    );
    // What is typed while it opens goes to the session.
    type_draft(&mut state, "and then");
    let opened = address("remote:1:new");
    answer(&mut state, ticket, super::fixtures::opened(&opened));
    assert_eq!(
        state.chat.selection,
        Some(Selection::session(&host(), &opened))
    );
    assert_eq!(state.shown_composer().draft, "and then");
    assert!(state.chat.drafts.is_empty());
}

#[test]
fn a_new_session_that_does_not_open_keeps_its_draft() {
    let (mut state, _directory) = listing(Vec::new(), Vec::new());
    state.apply(Action::NewAgentSession);
    type_draft(&mut state, "start");
    state.apply(Action::SendAgentMessage);
    let (ticket, create) = operations(&mut state).pop().unwrap();
    assert!(matches!(
        create,
        ClientOperation::Sessions(SessionOperation::Create {
            location: SessionLocation::Default,
            ..
        })
    ));
    refuse(&mut state, ticket, "project_unavailable");
    assert_eq!(state.shown_composer().draft, "start");
    assert!(matches!(state.chat.selection, Some(Selection::Draft(_))));
}

#[test]
fn a_fork_is_a_draft_with_the_originals_draft_that_forks_with_its_first_message() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    type_draft(&mut state, "carry on");
    state.apply(Action::ForkExternal);
    let Some(Selection::Draft(id)) = state.chat.selection.clone() else {
        panic!("a fork draft shown");
    };
    assert_eq!(
        state.chat.drafts[&id].origin,
        Origin::Fork {
            source: a.clone(),
            through: None
        }
    );
    // It shows the original's messages, which stay watched; the Host is told no session
    // of its own is shown.
    assert_eq!(state.transcript().unwrap().messages().count(), 1);
    let commands = state.take_worker_commands();
    assert!(watches(&commands).is_empty(), "{commands:?}");
    assert_eq!(state.shown_composer().draft, "carry on");
    state.apply(Action::SendAgentMessage);
    let (_, fork) = operations(&mut state).pop().unwrap();
    assert_eq!(
        fork,
        ClientOperation::Sessions(SessionOperation::Fork {
            session: a.clone(),
            through: None,
            input: SubmittedPrompt {
                text: "carry on".into(),
                attachments: Vec::new(),
            },
        })
    );
}

#[test]
fn a_fork_through_a_reply_keeps_the_originals_draft_and_stays_as_a_tab() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    type_draft(&mut state, "mine");
    state.apply(Action::ForkThrough("turn-1".into()));
    let Some(Selection::Draft(id)) = state.chat.selection.clone() else {
        panic!("a fork draft shown");
    };
    assert_eq!(
        state.chat.drafts[&id].origin,
        Origin::Fork {
            source: a.clone(),
            through: Some("turn-1".into())
        }
    );
    select(&mut state, &a);
    assert_eq!(state.shown_composer().draft, "mine");
    assert_eq!(state.chat.drafts.len(), 1, "the Fork's tab keeps it");
    assert!(state.tabs.pinned.contains(&Selection::Draft(id)));
}

#[test]
fn a_deferred_fork_waits_with_the_draft_and_becomes_a_draft_once_ready() {
    let a = address("live");
    let (mut state, _directory) = listing(vec![external_summary(&a, "Live", true)], Vec::new());
    select(&mut state, &a);
    operations(&mut state);
    type_draft(&mut state, "later");
    state.apply(Action::ForkWhenFinished);
    let (ticket, defer) = operations(&mut state).pop().unwrap();
    assert_eq!(
        defer,
        ClientOperation::Observe(ObservationOperation::DeferFork {
            session: a.clone(),
            through: None
        })
    );
    let intent = |state| DeferredForkIntent {
        context: ResourceContext {
            identity: identity(),
            session: a.clone(),
        },
        id: "intent-1".into(),
        revision: 2,
        through: None,
        state,
        result_session: None,
        error: None,
    };
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::DeferredFork(Box::new(intent(DeferredForkState::Waiting))),
    );
    let commands = state.take_worker_commands();
    assert_eq!(
        watches(&commands),
        [(true, vec![ResourceKey::DeferredFork("intent-1".into())])]
    );
    give(
        &mut state,
        ResourceKey::DeferredFork("intent-1".into()),
        ClientReplyPayload::DeferredFork(Box::new(intent(DeferredForkState::Ready))),
    );
    let Some(Selection::Draft(id)) = state.chat.selection.clone() else {
        panic!("the ready Fork shown, as its original was");
    };
    assert_eq!(state.shown_composer().draft, "later");
    assert!(matches!(
        state.chat.drafts[&id].origin,
        Origin::Deferred { revision: 2, .. }
    ));
    state.apply(Action::SendAgentMessage);
    let (_, commit) = operations(&mut state).pop().unwrap();
    assert!(matches!(
        commit,
        ClientOperation::Observe(ObservationOperation::CommitDeferredFork {
            expected_revision: 2,
            ..
        })
    ));
}

// ---- Composer: queue, settings, approvals ----

#[test]
fn queue_writes_name_the_queue_revision_and_an_edit_changes_the_message_in_place() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    give(
        &mut state,
        key(&a, SessionResource::Queue),
        ClientReplyPayload::Queue(Box::new(queue(&a, 7, &[("q-1", "queued text")]))),
    );
    operations(&mut state);
    state.apply(Action::DeleteQueued("q-1".into()));
    state.apply(Action::ResumeQueue);
    state.apply(Action::EditQueued("q-1".into()));
    assert_eq!(state.shown_composer().draft, "queued text");
    type_draft(&mut state, "edited");
    state.apply(Action::SendAgentMessage);
    let sent: Vec<_> = operations(&mut state)
        .into_iter()
        .map(|(_, op)| op)
        .collect();
    assert_eq!(
        sent,
        [
            ClientOperation::CancelQueued {
                session: a.clone(),
                queue_id: "q-1".into(),
                expected_revision: 7,
            },
            ClientOperation::ResumeQueue {
                session: a.clone(),
                expected_revision: 7,
            },
            ClientOperation::EditQueued {
                session: a.clone(),
                queue_id: "q-1".into(),
                expected_revision: 7,
                text: "edited".into(),
            },
        ]
    );
}

#[test]
fn an_edit_that_crossed_a_change_keeps_the_draft_and_says_so() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    give(
        &mut state,
        key(&a, SessionResource::Queue),
        ClientReplyPayload::Queue(Box::new(queue(&a, 7, &[("q-1", "queued")]))),
    );
    operations(&mut state);
    state.apply(Action::EditQueued("q-1".into()));
    type_draft(&mut state, "edited");
    state.apply(Action::SendAgentMessage);
    let (ticket, _) = operations(&mut state).pop().unwrap();
    refuse(&mut state, ticket, "revision_conflict");
    let composer = state.shown_composer();
    assert_eq!(composer.draft, "edited");
    assert_eq!(composer.editing.as_deref(), Some("q-1"));
    assert_eq!(composer.notice, Some(Notice::Changed));
}

#[test]
fn settings_of_a_session_name_their_revision_and_a_drafts_stay_in_the_draft() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    state.apply(Action::SetAgentPermission(PermissionSelection::AcceptEdits));
    state.apply(Action::SetAgentModel("opus".into()));
    state.apply(Action::SetAgentEffort("high".into()));
    let sent: Vec<_> = operations(&mut state)
        .into_iter()
        .map(|(_, op)| op)
        .collect();
    assert_eq!(
        sent,
        [
            ClientOperation::SetPermission {
                session: a.clone(),
                expected_revision: 5,
                option: PermissionSelection::AcceptEdits,
            },
            ClientOperation::SetModel {
                session: a.clone(),
                expected_revision: 5,
                option: "opus".into(),
            },
            ClientOperation::SetEffort {
                session: a.clone(),
                expected_revision: 5,
                option: "high".into(),
            },
        ]
    );
    state.apply(Action::NewAgentSession);
    operations(&mut state);
    state.apply(Action::SetAgentModel("sonnet".into()));
    state.apply(Action::SetAgentWorktree(true));
    assert_eq!(operations(&mut state), []);
    let Some(Selection::Draft(id)) = state.chat.selection.clone() else {
        panic!("a draft shown");
    };
    assert_eq!(state.chat.drafts[&id].model.as_deref(), Some("sonnet"));
    assert!(state.chat.drafts[&id].worktree);
}

#[test]
fn model_picker_waits_for_the_configuration_after_a_model_change() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let host = host();
    let waiting =
        |state: &super::State, revision| state.hosts.model_change_pending(&host, &a, revision);

    assert!(!waiting(&state, 5));
    state.apply(Action::SetAgentModel("opus".into()));
    let (ticket, _) = operations(&mut state).pop().unwrap();
    assert!(waiting(&state, 5));
    assert!(!waiting(&state, 6));
    refuse(&mut state, ticket, "revision_conflict");
    assert!(!waiting(&state, 5));

    state.apply(Action::SetAgentModel("opus".into()));
    let (ticket, _) = operations(&mut state).pop().unwrap();
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::SessionConfiguration(Box::new(configuration(&a, 6))),
    );
    state.apply(Action::SetAgentEffort("high".into()));
    assert!(matches!(
        operations(&mut state).as_slice(),
        [(
            _,
            ClientOperation::SetEffort {
                expected_revision: 6,
                ..
            }
        )]
    ));
}

#[test]
fn the_model_list_is_watched_once_its_picker_opens_and_dropped_with_its_agent() {
    let (a, b) = (address("a"), codex("b"));
    let (mut state, _directory) = listing(vec![summary(&a, "A"), summary(&b, "B")], Vec::new());
    select(&mut state, &a);
    let pane = Selection::session(&host(), &a);
    assert!(!state.models_watched(&pane));
    state.take_worker_commands();
    state.apply(Action::WantAgentModels);
    assert!(state.models_watched(&pane));
    let commands = state.take_worker_commands();
    assert_eq!(
        watches(&commands),
        [(true, vec![ResourceKey::Models(Provider::Claude)])]
    );
    state.apply(Action::WantAgentModels);
    assert_eq!(state.take_worker_commands(), []);
    select(&mut state, &b);
    assert!(!state.models_watched(&pane));
    let commands = state.take_worker_commands();
    assert!(watches(&commands).contains(&(false, vec![ResourceKey::Models(Provider::Claude)])));
}

fn approval(id: &str, truncated: bool) -> PendingRequest {
    PendingRequest {
        id: id.into(),
        kind: PendingKind::Approval,
        summary: "Bash\n{\"command\":\"ls\"}".into(),
        detail_json: Some("{\"tool\":\"Bash\",\"input\":{\"command\":\"ls\"}}".into()),
        detail_truncated: truncated,
        detail_cursor: None,
        review_token: None,
        choices: vec![
            ApprovalChoice {
                id: "approve".into(),
                label: "Allow once".into(),
                detail: String::new(),
                requires_review: truncated,
                kind: ApprovalChoiceKind::AllowOnce,
                primary: true,
            },
            ApprovalChoice {
                id: "reject".into(),
                label: "Deny".into(),
                detail: String::new(),
                requires_review: false,
                kind: ApprovalChoiceKind::Deny,
                primary: false,
            },
        ],
        questions: Vec::new(),
        unavailable_reason: None,
    }
}

#[test]
fn an_approval_is_answered_by_choice_and_one_cut_short_only_once_read_whole() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let mut detail = conversation(&a, vec![user("hi")]);
    detail.pending = vec![approval("p-1", true)];
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail)),
    );
    let (ticket, read) = operations(&mut state).pop().unwrap();
    assert!(
        matches!(read, ClientOperation::ReadPendingDetail { ref pending_id, cursor: None, .. } if pending_id == "p-1")
    );
    // Not read whole yet: allowing waits.
    state.apply(Action::Respond {
        pending_id: "p-1".into(),
        choice_id: "approve".into(),
        feedback: None,
    });
    assert_eq!(operations(&mut state), []);
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::PendingDetail(Box::new(PendingDetailPage {
            context: ResourceContext {
                identity: identity(),
                session: a.clone(),
            },
            pending_id: "p-1".into(),
            version: "v1".into(),
            // The Host's whole text: what the list summarised, and the detail.
            json_chunk: serde_json::json!({
                "content": "Bash\n{\"command\":\"ls -la\"}",
                "detail": {"tool": "Bash", "input": {"command": "ls -la"}},
            })
            .to_string(),
            next_cursor: None,
            review_token: Some("token-1".into()),
        })),
    );
    assert!(state.pending_text("p-1").is_some_and(|t| t.complete));
    state.apply(Action::Respond {
        pending_id: "p-1".into(),
        choice_id: "approve".into(),
        feedback: None,
    });
    let (_, respond) = operations(&mut state).pop().unwrap();
    assert_eq!(
        respond,
        ClientOperation::RespondChoice {
            session: a.clone(),
            pending_id: "p-1".into(),
            choice_id: "approve".into(),
            review_token: Some("token-1".into()),
            feedback: None,
        }
    );
}

fn asked(question: &str, options: &[&str], multi: bool) -> PendingQuestion {
    PendingQuestion {
        header: String::new(),
        question: question.into(),
        options: options
            .iter()
            .map(|label| QuestionOption {
                label: (*label).into(),
                description: String::new(),
            })
            .collect(),
        multi_select: multi,
        other: true,
        secret: false,
    }
}

fn questions() -> Vec<PendingQuestion> {
    vec![
        asked("Color?", &["Red", "Blue"], false),
        asked("Sizes?", &["S", "M", "L"], true),
    ]
}

fn question(id: &str, questions: Vec<PendingQuestion>) -> PendingRequest {
    PendingRequest {
        id: id.into(),
        kind: PendingKind::Question,
        summary: "AskUserQuestion".into(),
        detail_json: None,
        detail_truncated: false,
        detail_cursor: None,
        review_token: None,
        choices: Vec::new(),
        questions,
        unavailable_reason: None,
    }
}

fn qa(index: u32, answers: &[&str]) -> QuestionAnswer {
    QuestionAnswer {
        index,
        answers: answers.iter().map(|a| (*a).to_owned()).collect(),
    }
}

/// `viewing(a)` with `pending` waiting in its conversation.
fn asking(a: &SessionAddress, pending: Vec<PendingRequest>) -> (super::State, tempfile::TempDir) {
    let (mut state, directory) = viewing(a);
    give_asked(&mut state, a, pending);
    state.take_worker_commands();
    (state, directory)
}

fn give_asked(state: &mut super::State, a: &SessionAddress, pending: Vec<PendingRequest>) {
    let mut detail = conversation(a, vec![user("hi")]);
    detail.pending = pending;
    give(
        state,
        key(a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail)),
    );
}

fn edit(state: &mut super::State, question: usize, edit: AnswerEdit) {
    state.apply(Action::EditAnswer {
        pending_id: "q-1".into(),
        question,
        edit,
    });
}

#[test]
fn what_is_picked_and_typed_reads_as_one_answer_per_question() {
    let a = address("a");
    let (mut state, _directory) = asking(&a, vec![question("q-1", questions())]);
    let draft = |state: &super::State| state.answer_draft("q-1").cloned().unwrap_or_default();
    assert_eq!(draft(&state).answers(&questions()), None);
    edit(&mut state, 0, AnswerEdit::Pick(0));
    edit(&mut state, 0, AnswerEdit::Pick(1));
    // Several picked read in the options' order, and a second pick lets one go.
    for option in [2, 0, 1, 1] {
        edit(&mut state, 1, AnswerEdit::Pick(option));
    }
    assert_eq!(
        draft(&state).answers(&questions()),
        Some(vec![qa(0, &["Blue"]), qa(1, &["S", "L"])])
    );
    // Words typed take a single choice's place, and join several picked last.
    edit(&mut state, 0, AnswerEdit::Text(" Teal ".into()));
    edit(&mut state, 1, AnswerEdit::Text("XL".into()));
    assert_eq!(
        draft(&state).answers(&questions()),
        Some(vec![qa(0, &["Teal"]), qa(1, &["S", "L", "XL"])])
    );
    // A pick takes the words' place again; blank words are no answer.
    edit(&mut state, 0, AnswerEdit::Pick(0));
    assert_eq!(draft(&state).question(0).typed, "");
    edit(&mut state, 0, AnswerEdit::Text("   ".into()));
    assert_eq!(draft(&state).question(0).picked, [0]);
    edit(&mut state, 1, AnswerEdit::Text(String::new()));
    for option in [0, 2] {
        edit(&mut state, 1, AnswerEdit::Pick(option));
    }
    assert_eq!(
        draft(&state).answers(&questions()),
        None,
        "the second question has nothing left"
    );
    // Nothing comes of a question or an option not asked.
    let before = draft(&state);
    edit(&mut state, 5, AnswerEdit::Pick(0));
    edit(&mut state, 0, AnswerEdit::Pick(9));
    assert_eq!(draft(&state), before);
    assert_eq!(operations(&mut state), []);
}

#[test]
fn a_question_is_answered_once_and_a_refusal_keeps_what_was_picked() {
    let a = address("a");
    let (mut state, _directory) = asking(&a, vec![question("q-1", questions())]);
    let answers = vec![qa(0, &["Blue"]), qa(1, &["S", "Mine"])];
    state.apply(Action::AnswerQuestion {
        pending_id: "q-1".into(),
        answers: answers.clone(),
    });
    let (ticket, sent) = operations(&mut state).pop().expect("the answer");
    assert_eq!(
        sent,
        ClientOperation::RespondAnswers {
            session: a.clone(),
            pending_id: "q-1".into(),
            answers: answers.clone(),
        }
    );
    // What was sent is held as picked and typed.
    let draft = state.answer_draft("q-1").unwrap();
    assert_eq!(draft.question(0).picked, [1]);
    assert_eq!(draft.question(1).picked, [0]);
    assert_eq!(draft.question(1).typed, "Mine");
    // On its way, it is not sent twice.
    state.apply(Action::AnswerQuestion {
        pending_id: "q-1".into(),
        answers: answers.clone(),
    });
    assert_eq!(operations(&mut state), []);
    refuse(&mut state, ticket, "stale_pending");
    let draft = state.answer_draft("q-1").unwrap();
    assert!(
        matches!(&draft.problem, Some(Notice::Refused(f)) if f.code == "stale_pending"),
        "{draft:?}"
    );
    assert_eq!(draft.sending, None);
    assert_eq!(draft.answers(&questions()), Some(answers.clone()));
    // Sent again, the reason goes with the new try.
    state.apply(Action::AnswerQuestion {
        pending_id: "q-1".into(),
        answers: answers.clone(),
    });
    let (ticket, _) = operations(&mut state).pop().expect("sent again");
    assert_eq!(state.answer_draft("q-1").unwrap().problem, None);
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: None })),
    );
    let draft = state.answer_draft("q-1").unwrap();
    assert_eq!((draft.sending, &draft.problem), (None, &None));
    // Answered, the Host drops the question, and its draft goes with it.
    give_asked(&mut state, &a, Vec::new());
    assert!(state.answer_draft("q-1").is_none());
}

#[test]
fn only_a_question_waiting_in_the_session_shown_is_answered() {
    let a = address("a");
    let (mut state, _directory) = asking(&a, vec![approval("p-1", false)]);
    for pending_id in ["p-1", "gone"] {
        state.apply(Action::AnswerQuestion {
            pending_id: pending_id.into(),
            answers: vec![qa(0, &["Red"])],
        });
    }
    assert_eq!(operations(&mut state), []);
    assert!(state.answer_draft("p-1").is_none());
}

#[test]
fn an_answer_that_did_not_reach_the_host_says_so() {
    let a = address("a");
    let (mut state, _directory) = asking(&a, vec![question("q-1", questions())]);
    state.apply(Action::AnswerQuestion {
        pending_id: "q-1".into(),
        answers: vec![qa(0, &["Red"]), qa(1, &["M"])],
    });
    let (ticket, _) = operations(&mut state).pop().unwrap();
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::Done(Err(ClientError::NotSent {
            reason: meerkat_client::NotSentReason::Disconnected,
        })),
    });
    assert_eq!(
        state.answer_draft("q-1").unwrap().problem,
        Some(Notice::Offline)
    );
}

// ---- Sidebar ----

#[test]
fn a_rows_archive_reads_the_marks_first_when_they_are_not_watched() {
    let (a, b) = (address("a"), address("b"));
    let (mut state, _directory) = listing(vec![summary(&a, "A"), summary(&b, "B")], Vec::new());
    state.apply(Action::SetMarks {
        host_id: host(),
        address: b.clone(),
        archived: true,
    });
    let (ticket, read) = operations(&mut state).pop().unwrap();
    assert_eq!(
        read,
        ClientOperation::Sessions(SessionOperation::ReadMarks(b.clone()))
    );
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::Marks(Box::new(marks(&b, 9, false))),
    );
    let (_, set) = operations(&mut state).pop().unwrap();
    assert_eq!(
        set,
        ClientOperation::Sessions(SessionOperation::SetMarks {
            session: b,
            expected_revision: 9,
            archived: Some(true),
            unread: None,
        })
    );
}

// ---- Notifications ----

#[test]
fn notices_are_counted_dismissed_and_jumped_to_only_where_this_machine_can() {
    let a = address("a");
    let (mut state, _directory) = listing(vec![summary(&a, "A")], Vec::new());
    let page = attention(
        3,
        vec![
            notice("n-1", &a, NoticeKind::Approval, NoticeLocation::Meerkat),
            notice("n-2", &a, NoticeKind::Completed, NoticeLocation::CodexApp),
        ],
    );
    give(
        &mut state,
        ResourceKey::Global(meerkat_protocol::view::GlobalResource::Attention),
        ClientReplyPayload::Attention(Box::new(page)),
    );
    operations(&mut state);
    state.apply(Action::DismissOutside);
    let (_, dismiss) = operations(&mut state).pop().unwrap();
    assert_eq!(
        dismiss,
        ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
            source_filter: Default::default(),
            expected_revision: 3,
            ids: vec!["n-1".into(), "n-2".into()],
        })
    );
    state.jump_to(host(), "n-2".into());
    assert!(operations(&mut state).is_empty());
    // One in meerkat shows its session.
    state.jump_to(host(), "n-1".into());
    assert_eq!(state.chat.selection, Some(Selection::session(&host(), &a)));
}

#[test]
fn viewing_a_session_handles_its_finished_turns_notices() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    let page = attention(
        6,
        vec![
            notice("done", &a, NoticeKind::Completed, NoticeLocation::Meerkat),
            notice("ask", &a, NoticeKind::Approval, NoticeLocation::Meerkat),
        ],
    );
    give(
        &mut state,
        ResourceKey::Global(meerkat_protocol::view::GlobalResource::Attention),
        ClientReplyPayload::Attention(Box::new(page)),
    );
    let sent: Vec<_> = operations(&mut state)
        .into_iter()
        .map(|(_, op)| op)
        .collect();
    assert_eq!(
        sent,
        [ClientOperation::Observe(
            ObservationOperation::AcknowledgeAttention {
                source_filter: Default::default(),
                expected_revision: 6,
                ids: vec!["done".into()],
            }
        )]
    );
}

// ---- Preview ----

#[test]
fn a_preview_read_after_another_was_asked_is_dropped() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    state.apply(Action::PreviewFile {
        target: "src/a.rs".into(),
        base: None,
    });
    let (first, read) = operations(&mut state).pop().unwrap();
    assert_eq!(
        read,
        ClientOperation::ReadFilePreview {
            session: a.clone(),
            target: "src/a.rs".into(),
        }
    );
    // A link inside the preview is found from the folder of the file shown.
    state.apply(Action::PreviewFile {
        target: "b.rs".into(),
        base: Some("/p/app/src".into()),
    });
    let (second, read) = operations(&mut state).pop().unwrap();
    assert_eq!(
        read,
        ClientOperation::ReadFilePreview {
            session: a.clone(),
            target: "/p/app/src/b.rs".into(),
        }
    );
    let preview = |path: &str| {
        ClientReplyPayload::FilePreview(Box::new(FilePreview {
            context: ResourceContext {
                identity: identity(),
                session: a.clone(),
            },
            path: path.into(),
            lines: None,
            content: FilePreviewContent::Text(PreviewText {
                text: "fn main() {}\n".into(),
                language: "rust".into(),
                format: PreviewTextFormat::Source,
                truncated: false,
                large_markdown: false,
            }),
        }))
    };
    answer(&mut state, first, preview("/p/app/src/a.rs"));
    let Some(super::Panel::Preview(open)) = &state.panel else {
        panic!("the preview panel");
    };
    assert!(open.preview.is_none(), "the stale read is dropped");
    answer(&mut state, second, preview("/p/app/src/b.rs"));
    let Some(super::Panel::Preview(open)) = &state.panel else {
        panic!("the preview panel");
    };
    assert_eq!(open.preview.as_ref().unwrap().path, "/p/app/src/b.rs");
    assert_eq!(open.back, [("src/a.rs".to_owned(), String::new())]);
}

#[test]
fn the_side_panel_closes_when_another_session_is_shown() {
    let (a, b) = (address("a"), address("b"));
    let (mut state, _directory) = listing(vec![summary(&a, "A"), summary(&b, "B")], Vec::new());
    select(&mut state, &a);
    state.apply(Action::ShowAgents(None));
    assert!(state.panel.is_some());
    select(&mut state, &a);
    assert!(state.panel.is_some(), "the same session");
    select(&mut state, &b);
    assert!(state.panel.is_none());
}

#[test]
fn find_closes_when_another_session_is_shown() {
    let (a, b) = (address("a"), address("b"));
    let (mut state, _directory) = listing(vec![summary(&a, "A"), summary(&b, "B")], Vec::new());
    select(&mut state, &a);
    state.apply(Action::OpenFind);
    assert_eq!(
        state.find.as_ref().unwrap().shown,
        Some(Selection::session(&host(), &a))
    );
    // Reopening keeps the text and takes the keyboard back.
    state.find.as_mut().unwrap().query = "x".into();
    state.find.as_mut().unwrap().focus = false;
    state.apply(Action::OpenFind);
    assert!(state.find.as_ref().unwrap().focus);
    assert_eq!(state.find.as_ref().unwrap().query, "x");
}

#[test]
fn the_worktree_and_history_shown_come_from_their_resources() {
    let a = address("a");
    let (mut state, _directory) = viewing(&a);
    give(
        &mut state,
        key(&a, SessionResource::Worktree),
        ClientReplyPayload::SessionWorktree(Box::new(worktree(&a, Some("meerkat/fix")))),
    );
    let branch = match state.session_resource(&host(), &a, SessionResource::Worktree) {
        Some(ClientReplyPayload::SessionWorktree(worktree)) => worktree.branch.clone(),
        _ => panic!("worktree resource missing"),
    };
    assert_eq!(branch.as_deref(), Some("meerkat/fix"));
    let mut listing = history();
    listing.refreshing = true;
    give(
        &mut state,
        ResourceKey::Global(meerkat_protocol::view::GlobalResource::History),
        ClientReplyPayload::History(Box::new(listing)),
    );
    assert!(state.history(&host()).is_some_and(|h| h.refreshing));
    operations(&mut state);
    state.apply(Action::RefreshHistory);
    let (_, refresh) = operations(&mut state).pop().unwrap();
    assert_eq!(
        refresh,
        ClientOperation::Observe(ObservationOperation::RefreshHistory)
    );
}

#[test]
fn choosing_the_agent_of_a_draft_sets_the_hosts_default_from_its_settings_revision() {
    for provider in [Provider::Codex, Provider::Antigravity] {
        let (mut state, _directory) = listing(Vec::new(), Vec::new());
        state.apply(Action::NewAgentSession);
        operations(&mut state);
        state.apply(Action::SetChatAgent(provider));
        let Some(Selection::Draft(id)) = state.chat.selection.clone() else {
            panic!("a draft shown");
        };
        assert_eq!(state.chat.drafts[&id].provider, provider);
        let (_, update) = operations(&mut state).pop().unwrap();
        assert_eq!(
            update,
            ClientOperation::UpdateSettings {
                expected_revision: 1,
                patch: meerkat_protocol::view::HostSettingsPatch {
                    default_provider: Some(provider),
                    ..Default::default()
                },
            }
        );
    }
}

// ---- Images of a draft ----

mod images {
    use super::*;
    use crate::tray::Attachment;
    use meerkat_presentation::images::{Image, MAX_COUNT};
    use meerkat_presentation::language::Locale;
    use std::path::Path;

    /// A 1×1 PNG of `shade`.
    fn png(shade: u8) -> Vec<u8> {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([shade, 0, 0, 255]));
        meerkat_presentation::images::encode_png(&pixels)
    }

    fn picture(shade: u8) -> Image {
        Image::from_bytes(png(shade).into())
    }

    /// Writes `bytes` to `name` in `dir`: the attachment of that file.
    fn file(dir: &Path, name: &str, bytes: &[u8]) -> Attachment {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        Attachment::File(path)
    }

    fn pasted(width: u32, height: u32) -> Attachment {
        Attachment::Pixels(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([1, 2, 3, 255]),
        ))
    }

    fn error(state: &super::super::State) -> Option<String> {
        let error = state.shown_composer().attach_error.as_ref();
        error.map(|error| error.text(Locale::English))
    }

    /// The images of the draft shown, set as a prompt put back would leave them.
    fn set_images(state: &mut super::super::State, images: Vec<Image>) {
        let selection = state.chat.selection.clone().unwrap();
        state.chat.composers.entry(selection).or_default().images = images;
    }

    /// The width and height of each image on its way to the draft shown, where known.
    fn preparing(state: &super::super::State) -> Vec<Option<[u32; 2]>> {
        state
            .shown_composer()
            .preparing
            .iter()
            .map(|p| p.size)
            .collect()
    }

    /// Runs the image jobs queued, as the app does off the UI thread, and applies what
    /// they come back with.
    fn prepare(state: &mut super::super::State) {
        for job in state.take_image_jobs() {
            let prepared = job.run();
            state.apply(prepared);
        }
    }

    #[test]
    fn attaching_more_than_four_keeps_four_and_says_why() {
        let a = address("a");
        let (mut state, dir) = viewing(&a);
        set_images(&mut state, vec![picture(1), picture(2), picture(3)]);
        let first = file(dir.path(), "a.png", &png(4));
        let second = file(dir.path(), "b.png", &png(5));
        state.apply(Action::AttachImages(vec![first.clone(), second]));
        let jobs = state.take_image_jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].attachments, [first]);
        assert_eq!(error(&state).as_deref(), Some("Up to 4 images per message"));
        assert_eq!(state.shown_composer().preparing.len(), 1);
        for job in jobs {
            let prepared = job.run();
            state.apply(prepared);
        }
        assert_eq!(state.shown_composer().images.len(), MAX_COUNT);
        assert_eq!(state.shown_composer().images[3], picture(4));
        assert!(state.shown_composer().preparing.is_empty());
        // No room left: nothing more is read.
        let third = file(dir.path(), "c.png", &png(6));
        state.apply(Action::AttachImages(vec![third]));
        assert!(state.take_image_jobs().is_empty());
        assert_eq!(error(&state).as_deref(), Some("Up to 4 images per message"));
    }

    #[test]
    fn unsupported_files_are_named_in_the_error() {
        let a = address("a");
        let (mut state, dir) = viewing(&a);
        let gif = file(dir.path(), "a.gif", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;");
        let png = file(dir.path(), "b.png", &png(1));
        state.apply(Action::AttachImages(vec![gif, png]));
        prepare(&mut state);
        assert_eq!(
            error(&state).as_deref(),
            Some("Only PNG and JPEG images can be sent: a.gif")
        );
        assert_eq!(state.shown_composer().images, [picture(1)]);
        // A new attach clears what the last one said; a missing file says why it is not read.
        let gone = Attachment::File(dir.path().join("gone.png"));
        state.apply(Action::AttachImages(vec![gone]));
        assert_eq!(error(&state), None);
        prepare(&mut state);
        let error = state.shown_composer().attach_error.as_ref().unwrap();
        let text = error.text(Locale::Chinese);
        assert!(text.starts_with("无法读取 gone.png："), "{text}");
        assert_eq!(state.shown_composer().images.len(), 1);
    }

    #[test]
    fn pasted_images_are_shaped_while_preparing_and_files_are_not() {
        let a = address("a");
        let (mut state, dir) = viewing(&a);
        let png = file(dir.path(), "a.png", &png(1));
        state.apply(Action::AttachImages(vec![pasted(300, 100), png]));
        assert_eq!(preparing(&state), [Some([300, 100]), None]);
        prepare(&mut state);
        assert_eq!(preparing(&state), []);
        assert_eq!(state.shown_composer().images.len(), 2);
    }

    #[test]
    fn images_prepared_out_of_order_leave_the_others_preparing() {
        let a = address("a");
        let (mut state, _dir) = viewing(&a);
        state.apply(Action::AttachImages(vec![pasted(300, 100)]));
        state.apply(Action::AttachImages(vec![pasted(100, 300)]));
        let [first, second] = <[super::super::ImageJob; 2]>::try_from(state.take_image_jobs())
            .ok()
            .unwrap();
        state.apply(second.run());
        assert_eq!(preparing(&state), [Some([300, 100])]);
        state.apply(first.run());
        assert_eq!(preparing(&state), []);
    }

    #[test]
    fn an_empty_pasted_image_cannot_be_read() {
        let job = super::super::ImageJob {
            id: 1,
            conversation: Selection::session(&host(), &address("a")),
            attachments: vec![Attachment::Pixels(image::RgbaImage::new(0, 0))],
        };
        let Action::ImagesPrepared { results, .. } = job.run() else {
            panic!("not ImagesPrepared");
        };
        assert!(
            matches!(results.as_slice(), [(name, Err(meerkat_presentation::images::PrepareError::Unreadable(_)))]
                if name.is_empty()),
            "{results:?}"
        );
    }

    #[test]
    fn send_waits_while_images_are_preparing() {
        let a = address("a");
        let (mut state, dir) = viewing(&a);
        type_draft(&mut state, "look");
        state.apply(Action::AttachImages(vec![file(
            dir.path(),
            "a.png",
            &png(1),
        )]));
        state.apply(Action::SendAgentMessage);
        assert_eq!(operations(&mut state), []);
        assert_eq!(state.shown_composer().draft, "look");
        // Prepared, it goes with the text: its image first.
        prepare(&mut state);
        state.apply(Action::SendAgentMessage);
        let (_, put) = operations(&mut state).pop().unwrap();
        assert!(
            matches!(
                put,
                ClientOperation::Attachments(meerkat_protocol::view::AttachmentOperation::Put {
                    offset: 0,
                    ..
                })
            ),
            "{put:?}"
        );
    }

    #[test]
    fn prepared_images_land_in_the_draft_they_were_attached_to() {
        let a = address("a");
        let (mut state, dir) = viewing(&a);
        state.apply(Action::AttachImages(vec![file(
            dir.path(),
            "a.png",
            &png(1),
        )]));
        state.apply(Action::NewAgentSession);
        let Some(Selection::Draft(draft)) = state.chat.selection.clone() else {
            panic!("a new draft shown");
        };
        prepare(&mut state);
        let original = &state.chat.composers[&Selection::session(&host(), &a)];
        assert_eq!(original.images, [picture(1)]);
        assert!(original.preparing.is_empty());
        assert!(state.shown_composer().images.is_empty());
        // Images for a draft that waits for none go nowhere.
        state.apply(Action::ImagesPrepared {
            conversation: Selection::Draft(draft),
            job: 99,
            results: vec![("b.png".into(), Ok(picture(2)))],
        });
        assert!(
            state
                .chat
                .composers
                .values()
                .all(|c| !c.images.contains(&picture(2)))
        );
    }

    #[test]
    fn a_draft_over_four_images_is_not_sent() {
        let a = address("a");
        let (mut state, _dir) = viewing(&a);
        // As a prompt put back ahead of the images attached since may leave it.
        set_images(&mut state, (1..=5).map(picture).collect());
        state.apply(Action::SendAgentMessage);
        assert_eq!(operations(&mut state), []);
        assert_eq!(state.shown_composer().images.len(), 5);
        assert_eq!(error(&state).as_deref(), Some("Up to 4 images per message"));
        // Down to four, it goes, and the error with it.
        state.apply(Action::RemoveDraftImage(4));
        state.apply(Action::SendAgentMessage);
        assert!(!operations(&mut state).is_empty());
        assert_eq!(error(&state), None);
    }

    #[test]
    fn forking_takes_the_draft_images_along() {
        let a = address("a");
        let (mut state, _dir) = viewing(&a);
        type_draft(&mut state, "keep going");
        set_images(&mut state, vec![picture(1)]);
        state.apply(Action::ForkExternal);
        assert!(matches!(state.chat.selection, Some(Selection::Draft(_))));
        let forked = state.shown_composer();
        assert_eq!(forked.draft, "keep going");
        assert_eq!(forked.images, [picture(1)]);
        let original = state.chat.composers.get(&Selection::session(&host(), &a));
        assert!(original.is_none_or(|c| c.draft.is_empty() && c.images.is_empty()));
    }
}

// ---- Panes of the tab shown ----

/// Tab a split with b, and d listed beside them.
fn split_tab() -> (super::State, tempfile::TempDir) {
    let (mut state, directory) = listing(
        ["a", "b", "d"].map(|id| summary(&address(id), id)).to_vec(),
        vec![project("/p/app", "app")],
    );
    let on = |id: &str| Selection::session(&host(), &address(id));
    state.apply(Action::Select(on("a")));
    state.apply(Action::PinTab);
    state.apply(Action::SplitPane {
        pane: on("b"),
        side: super::Side::Right,
    });
    state.take_worker_commands();
    (state, directory)
}

fn watched_keys(state: &super::State) -> Vec<ResourceKey> {
    state.hosts.slot(&host()).unwrap().watched().to_vec()
}

#[test]
fn every_pane_of_the_tab_shown_is_watched() {
    let (state, _directory) = split_tab();
    let watched = watched_keys(&state);
    for id in ["a", "b"] {
        for key in session_keys(&address(id)) {
            assert!(watched.contains(&key), "{id} {key:?}");
        }
    }
}

#[test]
fn switching_tabs_lets_go_of_the_other_panes() {
    let (mut state, _directory) = split_tab();
    state.apply(Action::Select(Selection::session(&host(), &address("d"))));
    let watched = watched_keys(&state);
    for id in ["a", "b"] {
        for key in session_keys(&address(id)) {
            assert!(!watched.contains(&key), "{id} {key:?}");
        }
    }
    for key in session_keys(&address("d")) {
        assert!(watched.contains(&key));
    }
}

#[test]
fn drawing_another_pane_shows_it() {
    let (mut state, _directory) = split_tab();
    let a = address("a");
    let b = address("b");
    assert_eq!(state.shown().unwrap().address, Some(&b));
    state.chat.drawing = Some(Selection::session(&host(), &a));
    assert_eq!(state.shown().unwrap().address, Some(&a));
    state.chat.drawing = None;
    assert_eq!(state.shown().unwrap().address, Some(&b));
}

#[test]
fn retry_image_requests_again_after_failure_without_duplicate_pending_reads() {
    let address = address("image-retry");
    let (mut state, _dir) = viewing(&address);
    let mut message = user("photo");
    message.images.push(ImageReference {
        id: "photo".into(),
        metadata: None,
    });
    give(
        &mut state,
        key(&address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&address, vec![message]))),
    );
    let (ticket, _) = operations(&mut state)
        .into_iter()
        .find(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .unwrap();
    refuse(&mut state, ticket, "image_unavailable");
    state.apply(Action::RetryImage("photo".into()));
    let reads: Vec<_> = operations(&mut state)
        .into_iter()
        .filter(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .collect();
    assert_eq!(reads.len(), 1);
    assert!(state.message_image_loading("photo"));
    state.apply(Action::RetryImage("photo".into()));
    assert!(
        operations(&mut state)
            .into_iter()
            .all(|(_, op)| !matches!(op, ClientOperation::ReadImage { .. }))
    );
    refuse(&mut state, reads[0].0, "image_unavailable");
    assert!(!state.message_image_loading("photo"));
    state.apply(Action::RetryImage("photo".into()));
    let (ticket, _) = operations(&mut state)
        .into_iter()
        .find(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .unwrap();
    let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::Image(Box::new(ImagePayload {
            context: ResourceContext {
                identity: identity(),
                session: address,
            },
            image: ImageReference {
                id: "photo".into(),
                metadata: None,
            },
            data: meerkat_presentation::images::encode_png(&pixels),
        })),
    );
    assert!(!state.message_image_loading("photo"));
    assert!(state.message_image("photo").unwrap().data.is_some());
}

#[test]
fn removed_image_is_terminal_and_does_not_offer_another_read() {
    let address = address("image-removed");
    let (mut state, _dir) = viewing(&address);
    let mut message = user("photo");
    message.images.push(ImageReference {
        id: "photo".into(),
        metadata: None,
    });
    give(
        &mut state,
        key(&address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&address, vec![message]))),
    );
    let (ticket, _) = operations(&mut state)
        .into_iter()
        .find(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .unwrap();
    refuse(&mut state, ticket, "image_removed");
    assert!(state.message_image_removed("photo"));
    state.apply(Action::RetryImage("photo".into()));
    assert!(
        operations(&mut state)
            .into_iter()
            .all(|(_, op)| !matches!(op, ClientOperation::ReadImage { .. }))
    );
}

#[test]
fn every_visible_pane_fetches_its_images_before_it_is_focused() {
    let (mut state, _dir) = split_tab();
    let a = address("a");
    let mut message = user("photo");
    message.images.push(ImageReference {
        id: "missing-in-left-pane".into(),
        metadata: None,
    });
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&a, vec![message]))),
    );
    let reads = operations(&mut state);
    let (ticket, _) = reads
        .into_iter()
        .find(|(_, op)| matches!(op, ClientOperation::ReadImage { session, .. } if session == &a))
        .unwrap();
    refuse(&mut state, ticket, "image_removed");
    state.chat.drawing = Some(Selection::session(&host(), &a));
    assert!(state.message_image_removed("missing-in-left-pane"));
    state.chat.drawing = None;
}

#[test]
fn refreshed_conversation_retries_an_earlier_image_failure() {
    let address = address("refreshed-image");
    let (mut state, _dir) = viewing(&address);
    let mut message = user("photo");
    message.images.push(ImageReference {
        id: "photo".into(),
        metadata: None,
    });
    let detail = conversation(&address, vec![message]);
    give(
        &mut state,
        key(&address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail.clone())),
    );
    let (ticket, _) = operations(&mut state)
        .into_iter()
        .find(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .unwrap();
    refuse(&mut state, ticket, "not_found");
    give(
        &mut state,
        key(&address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail.clone())),
    );
    let (ticket, _) = operations(&mut state)
        .into_iter()
        .find(|(_, op)| matches!(op, ClientOperation::ReadImage { .. }))
        .expect("refresh must retry the cached failure");
    refuse(&mut state, ticket, "image_removed");
    assert!(state.message_image_removed("photo"));
    give(
        &mut state,
        key(&address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(detail)),
    );
    assert!(
        operations(&mut state)
            .iter()
            .all(|(_, op)| !matches!(op, ClientOperation::ReadImage { .. }))
    );
}
