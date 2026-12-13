//! What the main window asks of State beyond the sessions' own requests, over the protocol:
//! the side panel's file preview and the links inside it, the apps that open what is
//! previewed, links and code blocks opened outside meerkat, and where what is typed goes
//! as the selection moves and drafts are sent. Fed the resources and replies the Host
//! worker would deliver (`fixtures`); nothing here runs a Host.

use super::fixtures::*;
use super::sessions::{Origin, Selection};
use super::{Panel, State};
use crate::drafts::Notice;
use crate::system::{App, Editor, FileOpen, Opener};
use crate::tray::Action;
use meerkat::config::Config;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, FilePreview, FilePreviewContent, PreviewLines,
    PreviewText, PreviewTextFormat, ResourceContext, SessionAddress, SessionOperation,
    SessionOriginKind, SessionResource, SubmitMode,
};

/// State listing `a` and `b`, the Host's own idle sessions in project `/p/app`, showing
/// `a` with its messages and queue read.
fn viewing() -> (State, tempfile::TempDir) {
    let (a, b) = (address("a"), address("b"));
    let (mut state, dir) = listing(
        vec![summary(&a, "A"), summary(&b, "B")],
        vec![project("/p/app", "app")],
    );
    select(&mut state, &a);
    give(
        &mut state,
        key(&a, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&a, vec![user("hi")]))),
    );
    give(
        &mut state,
        key(&a, SessionResource::Queue),
        ClientReplyPayload::Queue(Box::new(queue(&a, 3, &[]))),
    );
    state.take_worker_commands();
    (state, dir)
}

fn select(state: &mut State, address: &SessionAddress) {
    state.apply(Action::Select(Selection::session(&host(), address)));
}

/// What State asked of the Host since the last call, beyond telling it what this
/// connection shows.
fn asked(state: &mut State) -> Vec<ClientOperation> {
    operations(state)
        .into_iter()
        .map(|(_, op)| op)
        .filter(|op| {
            !matches!(
                op,
                ClientOperation::SetClientView(_)
                    | ClientOperation::SetClientPresence { .. }
                    | ClientOperation::SetClientLocale(_)
            )
        })
        .collect()
}

fn type_draft(state: &mut State, text: &str) {
    state.apply(Action::SetAgentDraft(text.into()));
}

fn preview_panel(state: &State) -> &super::PreviewPanel {
    match &state.panel {
        Some(Panel::Preview(panel)) => panel,
        other => panic!("no preview: {other:?}"),
    }
}

/// The file reads asked of the Host since the last call, as (ticket, target).
fn reads(state: &mut State) -> Vec<(crate::hosts::Ticket, String)> {
    operations(state)
        .into_iter()
        .filter_map(|(ticket, op)| match op {
            ClientOperation::ReadFilePreview { target, .. } => Some((ticket, target)),
            _ => None,
        })
        .collect()
}

fn follow(target: &str, base: Option<&str>) -> Action {
    Action::PreviewFile {
        target: target.into(),
        base: base.map(str::to_owned),
    }
}

/// The Host's preview of `path`, Markdown or source, at `lines` when the link named one.
fn previewed(path: &str, markdown: bool, lines: Option<u64>) -> ClientReplyPayload {
    ClientReplyPayload::FilePreview(Box::new(FilePreview {
        context: ResourceContext {
            identity: identity(),
            session: address("a"),
        },
        path: path.into(),
        lines: lines.map(|line| PreviewLines {
            start: line,
            end: line,
        }),
        content: FilePreviewContent::Text(PreviewText {
            text: "# A\n".into(),
            language: if markdown { "markdown" } else { "rust" }.into(),
            format: if markdown {
                PreviewTextFormat::Markdown
            } else {
                PreviewTextFormat::Source
            },
            truncated: false,
            large_markdown: false,
        }),
    }))
}

// ---- The side panel's preview ----

#[test]
fn links_inside_the_preview_go_forward_and_back() {
    let (mut state, _dir) = viewing();
    // A link in a message is found from the session's folder, which the Host knows.
    state.apply(follow("a.md", None));
    state.apply(follow("b.md", Some("/p/docs")));
    let asked: Vec<_> = reads(&mut state).into_iter().map(|(_, t)| t).collect();
    assert_eq!(asked, ["a.md", "/p/docs/b.md"]);
    assert_eq!(preview_panel(&state).back, [("a.md".into(), String::new())]);
    state.apply(Action::PreviewBack);
    let asked: Vec<_> = reads(&mut state).into_iter().map(|(_, t)| t).collect();
    assert_eq!(asked, ["a.md"]);
    assert!(preview_panel(&state).back.is_empty());
    state.apply(follow("b.md", Some("/p/docs")));
    state.apply(follow("c.md", None));
    assert!(
        preview_panel(&state).back.is_empty(),
        "a link in a message starts over"
    );
}

#[test]
fn back_leaves_other_panels_alone() {
    let (mut state, _dir) = viewing();
    let files = vec![meerkat_protocol::view::FileChange {
        path: "/p/app/a.rs".into(),
        from: None,
        change: meerkat_protocol::view::FileChangeKind::Edit,
        added: 0,
        removed: 0,
        hunks: Vec::new(),
        truncated: false,
    }];
    state.apply(Action::ShowFiles(files.clone()));
    state.apply(Action::PreviewBack);
    assert_eq!(state.panel, Some(Panel::Files { files }));
    assert_eq!(asked(&mut state), []);
}

#[test]
fn markdown_with_a_line_opens_as_source() {
    let (mut state, _dir) = viewing();
    state.apply(follow("a.md:1", None));
    let (ticket, _) = reads(&mut state).pop().unwrap();
    answer(&mut state, ticket, previewed("/p/app/a.md", true, Some(1)));
    assert!(preview_panel(&state).source);
    state.apply(Action::TogglePreviewSource);
    assert!(!preview_panel(&state).source);
    state.apply(follow("a.md", None));
    let (ticket, _) = reads(&mut state).pop().unwrap();
    answer(&mut state, ticket, previewed("/p/app/a.md", true, None));
    assert!(!preview_panel(&state).source);
}

#[test]
fn the_first_preview_asks_once_for_the_apps_that_open_files() {
    let (mut state, _dir) = viewing();
    assert!(!state.take_apps_lookup());
    for target in ["a.md", "b.rs"] {
        state.apply(follow(target, None));
    }
    assert!(state.has_dispatchable_jobs());
    assert!(state.take_apps_lookup());
    assert!(!state.take_apps_lookup());
    let apps = vec![App {
        opener: Opener::Terminal,
        icon: None,
    }];
    state.apply(Action::AppsFound(apps.clone()));
    assert_eq!(state.apps, Some(apps));
    state.apply(follow("c.rs", None));
    assert!(!state.take_apps_lookup());
}

#[test]
fn the_side_panel_stays_while_the_session_shown_wakes() {
    let old = address("old");
    let (mut state, _dir) = listing(
        vec![history_summary(&old, "Old"), summary(&address("b"), "B")],
        Vec::new(),
    );
    select(&mut state, &old);
    give(
        &mut state,
        key(&old, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&old, vec![user("hi")]))),
    );
    state.apply(Action::ShowAgents(None));
    // Sending from the history session resumes it as the Host's session of the same name.
    type_draft(&mut state, "more");
    state.apply(Action::SendAgentMessage);
    let (ticket, resume) = operations(&mut state).pop().unwrap();
    assert!(matches!(
        resume,
        ClientOperation::Sessions(SessionOperation::Resume { .. })
    ));
    answer(&mut state, ticket, opened(&old));
    assert_eq!(state.panel, Some(Panel::Agents { focus: None }));
    select(&mut state, &address("b"));
    assert_eq!(state.panel, None, "another session closes it");
}

// ---- Opening outside meerkat ----

#[test]
fn opening_a_web_link_queues_it() {
    let (mut state, _dir) = viewing();
    state.editor_error = Some("No code editor found".into());
    state.apply(Action::OpenUrl("https://a.b".into()));
    // Asked for in the chat window, it wakes the root, which opens it.
    assert!(state.has_dispatchable_jobs());
    assert_eq!(state.editor_error, None);
    assert_eq!(state.take_url_opens(), ["https://a.b"]);
    assert!(state.take_url_opens().is_empty());
    assert_eq!(asked(&mut state), [], "this machine's own");
}

#[test]
fn opening_a_previewed_file_queues_it() {
    let (mut state, _dir) = viewing();
    state.apply(Action::OpenFile(FileOpen::Reveal("/p/x".into())));
    assert!(state.has_dispatchable_jobs());
    assert_eq!(state.take_file_opens(), [FileOpen::Reveal("/p/x".into())]);
    assert!(state.take_file_opens().is_empty());
}

#[test]
fn the_app_chosen_to_open_a_file_is_remembered() {
    let (mut state, dir) = viewing();
    let path = dir.path().join("settings.json");
    assert_eq!(state.opener(), None);
    let open = |opener| Action::OpenFileWith {
        opener,
        path: "/p/a.rs".into(),
        line: Some(4),
    };
    state.apply(open(Opener::Editor(Editor::Zed)));
    assert_eq!(
        state.take_file_opens(),
        [FileOpen::Editor {
            editor: Some(Editor::Zed),
            path: "/p/a.rs".into(),
            line: Some(4)
        }]
    );
    assert_eq!(state.opener(), Some(Opener::Editor(Editor::Zed)));
    state.flush();
    assert_eq!(
        Config::load(&path).unwrap().open_with.as_deref(),
        Some("zed")
    );
    // Showing it in its folder opens nothing: the choice stays.
    state.apply(open(Opener::Reveal));
    assert_eq!(
        state.take_file_opens(),
        [FileOpen::Reveal("/p/a.rs".into())]
    );
    assert_eq!(state.opener(), Some(Opener::Editor(Editor::Zed)));
    assert_eq!(state.save_delay(), None);
    // A key a later version wrote reads as no choice.
    state.config.open_with = Some("emacs".into());
    assert_eq!(state.opener(), None);
}

#[test]
fn editor_opens_queue_and_a_failure_shows_until_the_next_try() {
    let (mut state, _dir) = viewing();
    let open = || Action::OpenInEditor {
        language: "rust".into(),
        code: "fn a() {}".into(),
    };
    state.apply(open());
    // Asked for in the chat window, it wakes the root, which opens it.
    assert!(state.has_dispatchable_jobs());
    assert_eq!(
        state.take_editor_opens(),
        [("rust".to_owned(), "fn a() {}".to_owned())]
    );
    assert!(state.take_editor_opens().is_empty());
    state.apply(Action::EditorFailed("No code editor found".into()));
    assert_eq!(state.editor_error.as_deref(), Some("No code editor found"));
    state.apply(open());
    assert_eq!(state.editor_error, None);
}

// ---- Where what is typed goes ----

#[test]
fn the_agent_picker_does_not_browse() {
    let (mut state, _dir) = viewing();
    let a = Selection::session(&host(), &address("a"));
    // A session shown: picking an Agent changes nothing shown, and nothing of the Host's.
    state.apply(Action::SetChatAgent(
        meerkat_protocol::view::Provider::Codex,
    ));
    assert_eq!(state.chat.selection, Some(a.clone()));
    assert_eq!(asked(&mut state), []);
    // A new session's draft takes the Agent picked in its composer, still shown.
    state.apply(Action::NewAgentSession);
    let new = state.chat.selection.clone().unwrap();
    assert_ne!(new, a);
    state.apply(Action::SetChatAgent(
        meerkat_protocol::view::Provider::Codex,
    ));
    assert_eq!(state.chat.selection, Some(new), "still shown");
    // Selecting a session's row shows it.
    state.apply(Action::Select(a.clone()));
    assert_eq!(state.chat.selection, Some(a));
}

#[test]
fn second_send_before_reply_sends_nothing() {
    let (mut state, _dir) = listing(Vec::new(), vec![project("/p/app", "app")]);
    state.apply(Action::NewAgentSession);
    type_draft(&mut state, "hi");
    state.apply(Action::SendAgentMessage);
    state.apply(Action::SendAgentMessage);
    let sent = asked(&mut state);
    assert!(
        matches!(
            sent.as_slice(),
            [ClientOperation::Sessions(SessionOperation::Create { .. })]
        ),
        "one session asked for: {sent:?}"
    );
    assert_eq!(state.shown_composer().draft, "");
}

#[test]
fn an_emptied_draft_lets_go_of_the_place_of_the_message_taken_to_edit() {
    let (mut state, _dir) = viewing();
    let a = address("a");
    let mut running = summary(&a, "A");
    running.state.running = true;
    deliver(
        &mut state,
        vec![root(snapshot(
            vec![running, summary(&address("b"), "B")],
            vec![project("/p/app", "app")],
        ))],
    );
    give(
        &mut state,
        key(&a, SessionResource::Queue),
        ClientReplyPayload::Queue(Box::new(queue(&a, 4, &[("q-x", "x"), ("q-y", "y")]))),
    );
    state.apply(Action::EditQueued("q-x".into()));
    assert_eq!(state.shown_composer().draft, "x");
    assert_eq!(state.shown_composer().editing.as_deref(), Some("q-x"));
    // Emptied, the draft no longer stands for it: what is sent next is queued last.
    type_draft(&mut state, "");
    type_draft(&mut state, "w");
    state.apply(Action::SendAgentMessage);
    assert_eq!(
        asked(&mut state),
        [ClientOperation::SubmitInput {
            session: a,
            text: "w".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Enqueue,
        }]
    );
}

#[test]
fn a_steer_refused_says_so_until_the_draft_is_sent_again() {
    let (mut state, _dir) = viewing();
    let a = address("a");
    let mut running = summary(&a, "A");
    running.state.running = true;
    deliver(
        &mut state,
        vec![root(snapshot(
            vec![running, summary(&address("b"), "B")],
            vec![project("/p/app", "app")],
        ))],
    );
    operations(&mut state);
    type_draft(&mut state, "x");
    state.apply(Action::SteerAgentMessage);
    let (ticket, steer) = operations(&mut state).pop().unwrap();
    assert!(matches!(
        steer,
        ClientOperation::SubmitInput {
            mode: SubmitMode::Steer,
            ..
        }
    ));
    refuse(&mut state, ticket, "steer_failed");
    let composer = state.shown_composer();
    assert_eq!(composer.draft, "x");
    assert!(matches!(&composer.notice, Some(Notice::Refused(f)) if f.code == "steer_failed"));
    // Steered again as it was: on its way, what was said of the last is past.
    state.apply(Action::SteerAgentMessage);
    let (ticket, _) = operations(&mut state).pop().unwrap();
    assert_eq!(state.shown_composer().notice, None);
    answer(
        &mut state,
        ticket,
        ClientReplyPayload::Input(Box::new(meerkat_protocol::view::InputRecord {
            context: ResourceContext {
                identity: identity(),
                session: a,
            },
            id: format!("request-{}", ticket.0),
            revision: 1,
            status: meerkat_protocol::view::InputState::Accepted,
            queue_id: None,
            native_turn_id: None,
            error: None,
        })),
    );
    assert_eq!(state.shown_composer().notice, None);
    assert_eq!(state.shown_composer().draft, "");
}

#[test]
fn a_conversation_clicked_is_shown_at_once_and_the_last_ones_draft_stays() {
    let (live, own) = (address("c-1"), address("c-2"));
    let (mut state, _dir) = listing(
        vec![external_summary(&live, "Live", true), summary(&own, "Own")],
        Vec::new(),
    );
    select(&mut state, &live);
    give(
        &mut state,
        key(&live, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&live, vec![user("hi")]))),
    );
    type_draft(&mut state, "for c-1");
    assert!(!state.takes_input(), "viewed read-only");
    operations(&mut state);
    // The other is clicked: shown at once, its composer taking what is typed; the Host is
    // told, and nothing is forked of the one left.
    select(&mut state, &own);
    assert!(state.takes_input());
    assert_eq!(state.shown_composer().draft, "");
    let told = operations(&mut state);
    assert!(
        told.iter()
            .any(|(_, op)| *op == ClientOperation::SetClientView(Some(own.clone()))),
        "{told:?}"
    );
    assert!(
        !told.iter().any(|(_, op)| matches!(
            op,
            ClientOperation::Sessions(SessionOperation::Fork { .. })
                | ClientOperation::Observe(
                    meerkat_protocol::view::ObservationOperation::DeferFork { .. }
                )
        )),
        "{told:?}"
    );
    assert!(state.chat.drafts.is_empty());
    assert_eq!(
        state.chat.composers[&Selection::session(&host(), &live)].draft,
        "for c-1"
    );
}

#[test]
fn a_send_to_a_thread_whose_join_did_not_go_comes_back_to_the_composer() {
    let thread = codex("t-1");
    let mut shared = summary(&thread, "Daemon");
    shared.presentation = Some(presentation(SessionOriginKind::Shared));
    shared.capabilities.join = true;
    let (mut state, _dir) = listing(vec![shared], Vec::new());
    select(&mut state, &thread);
    let joining = asked(&mut state);
    assert_eq!(
        joining,
        [ClientOperation::Sessions(SessionOperation::Join(
            thread.clone()
        ))]
    );
    // Written meanwhile, it goes as the thread's input, which joins it as well.
    type_draft(&mut state, "go");
    state.apply(Action::SendAgentMessage);
    let (ticket, sent) = operations(&mut state).pop().unwrap();
    assert_eq!(
        sent,
        ClientOperation::SubmitInput {
            session: thread,
            text: "go".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Send,
        }
    );
    assert_eq!(state.shown_composer().draft, "");
    // The daemon went away first: the Host could not join it, and the message is back.
    refuse(&mut state, ticket, "join_failed");
    assert_eq!(state.shown_composer().draft, "go");
    assert!(matches!(
        &state.shown_composer().notice,
        Some(Notice::Refused(f)) if f.code == "join_failed"
    ));
}

#[test]
fn what_is_typed_after_a_new_session_is_asked_goes_to_its_draft() {
    // The draft opens at once (images attached before it stay where they were attached:
    // `sessions_tests::images::prepared_images_land_in_the_draft_they_were_attached_to`).
    let (mut state, _dir) = viewing();
    let a = Selection::session(&host(), &address("a"));
    type_draft(&mut state, "for the first");
    state.apply(Action::NewAgentSession);
    assert_eq!(
        state.shown_composer().draft,
        "",
        "the composer is the new one's"
    );
    type_draft(&mut state, "hello");
    let draft = state.chat.selection.clone().unwrap();
    assert_eq!(state.chat.composers[&draft].draft, "hello");
    assert_eq!(state.chat.composers[&a].draft, "for the first");
    // It goes with the first message, nowhere else.
    state.apply(Action::SendAgentMessage);
    let sent = asked(&mut state);
    let [ClientOperation::Sessions(SessionOperation::Create { input, .. })] = sent.as_slice()
    else {
        panic!("{sent:?}")
    };
    assert_eq!(input.text, "hello");
    assert_eq!(state.chat.composers[&a].draft, "for the first");
}

#[test]
fn what_is_typed_for_a_new_session_stays_in_its_draft_while_another_is_shown() {
    let (mut state, _dir) = viewing();
    let b = Selection::session(&host(), &address("b"));
    state.apply(Action::NewAgentSession);
    let draft = state.chat.selection.clone().unwrap();
    type_draft(&mut state, "hi");
    state.apply(Action::Select(b.clone()));
    assert_eq!(state.chat.selection, Some(b.clone()));
    assert_eq!(
        state.shown_composer().draft,
        "",
        "the clicked one's composer"
    );
    // The draft of the new session waits, unsent, and comes back with it.
    assert_eq!(state.chat.composers[&draft].draft, "hi");
    state.apply(Action::NewAgentSession);
    assert_eq!(state.chat.selection, Some(draft));
    assert_eq!(state.shown_composer().draft, "hi");
    assert_eq!(asked(&mut state), []);
}

#[test]
fn a_new_conversation_asked_from_the_unsent_one_keeps_its_draft() {
    let (mut state, _dir) = listing(Vec::new(), vec![project("/p/app", "app")]);
    state.apply(Action::NewAgentSession);
    let unsent = state.chat.selection.clone().unwrap();
    type_draft(&mut state, "x");
    state.apply(Action::NewAgentSession);
    assert_eq!(state.chat.selection, Some(unsent.clone()));
    assert_eq!(state.shown_composer().draft, "x");
    type_draft(&mut state, "xy");
    assert_eq!(state.chat.composers[&unsent].draft, "xy");
    assert_eq!(state.chat.drafts.len(), 1);
    assert!(matches!(
        state.chat.drafts.values().next().unwrap().origin,
        Origin::New { .. }
    ));
}
