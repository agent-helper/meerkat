//! Tabs as State keeps them: a click previews, a double click (or a message) keeps a tab,
//! new threads are tabs of their own, and the groups follow from the order alone.
use super::fixtures::{self as f, address, answer, operations, refuse};
use super::multi_host_tests::{connect_local, connect_remote, list_on, local, remote, started};
use super::panes::PaneNode;
use super::sessions::{Origin, Selection};
use super::tabs::TabGroup;
use super::{Dir, HostKey, HostScope, Side, State};
use crate::tray::Action;
use meerkat_protocol::view::{HostId, SessionSummary};

fn row(id: &str, project: Option<&str>) -> SessionSummary {
    SessionSummary {
        cwd: project.unwrap_or("/x").into(),
        project_id: project.map(Into::into),
        ..f::summary(&address(id), id)
    }
}

/// One Host listing a and b in project /p, d in /q and e in none.
fn single() -> (State, tempfile::TempDir) {
    let (mut state, directory) = f::listing(
        vec![
            row("a", Some("/p")),
            row("b", Some("/p")),
            row("d", Some("/q")),
            row("e", None),
        ],
        vec![f::project("/p", "p"), f::project("/q", "q")],
    );
    state.take_worker_commands();
    (state, directory)
}

/// The same on this computer, and the studio listing r and s in project /srv.
fn hosts() -> (State, tempfile::TempDir) {
    let (mut state, directory) = started();
    connect_local(&mut state);
    connect_remote(&mut state);
    list_on(
        &mut state,
        &local(),
        vec![
            row("a", Some("/p")),
            row("b", Some("/p")),
            row("d", Some("/q")),
            row("e", None),
        ],
        vec![f::project("/p", "p"), f::project("/q", "q")],
    );
    list_on(
        &mut state,
        &remote(),
        vec![row("r", Some("/srv")), row("s", Some("/srv"))],
        vec![f::project("/srv", "srv")],
    );
    state.take_worker_commands();
    (state, directory)
}

fn on(host: &HostId, id: &str) -> Selection {
    Selection::session(host, &address(id))
}

/// Session `id` of the single Host.
fn s(id: &str) -> Selection {
    on(&f::host(), id)
}

fn l(id: &str) -> Selection {
    on(&local(), id)
}

fn r(id: &str) -> Selection {
    on(&remote(), id)
}

/// Opens `tab` with a click in the sidebar, and keeps it.
fn pin(state: &mut State, tab: Selection) {
    state.apply(Action::Select(tab));
    state.apply(Action::PinTab);
}

#[test]
fn an_open_pane_keeps_its_title_when_its_source_is_hidden() {
    use crate::hosts::ClientUpdate;
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    let settings = meerkat::config::ExternalSessions {
        show: false,
        ..Default::default()
    };
    state.apply(Action::SetExternalSessions(settings));
    state.apply(Action::ClientEvent {
        host_id: f::host(),
        event: ClientUpdate::Changed {
            resources: vec![f::root(f::snapshot(vec![row("b", None)], vec![]))],
            source_filter: settings.source_filter(),
        },
    });
    assert!(state.summary(&f::host(), &address("b")).is_some());
    assert!(state.summary(&f::host(), &address("a")).is_none());
    assert_eq!(state.pane_title(&s("a")), "a");
    assert_eq!(state.active_tab(), Some(s("a")));
}

#[test]
fn changing_sources_while_disconnected_clears_old_lists_and_keeps_projects() {
    use crate::hosts::ClientUpdate;
    use meerkat_protocol::view::{ClientReplyPayload, GlobalResource, ResourceKey};
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    f::give(
        &mut state,
        ResourceKey::Global(GlobalResource::Attention),
        ClientReplyPayload::Attention(Box::new(f::attention(1, vec![]))),
    );
    state.apply(Action::ClientEvent {
        host_id: f::host(),
        event: ClientUpdate::Disconnected {
            reason: "offline".into(),
        },
    });
    assert!(state.summary(&f::host(), &address("a")).is_some());
    assert!(state.attention(&f::host()).is_some());
    let old = state.snapshot(&f::host()).unwrap().clone();

    state.apply(Action::SetExternalSessions(
        meerkat::config::ExternalSessions {
            show: false,
            ..Default::default()
        },
    ));

    assert!(state.snapshot(&f::host()).unwrap().sessions.is_empty());
    assert!(state.attention(&f::host()).is_none());
    assert_eq!(state.listed_projects(&f::host()).len(), 2);
    assert_eq!(state.pane_title(&s("a")), "a");

    // Updates already queued by the worker for the old filter cannot restore those lists.
    f::deliver(
        &mut state,
        vec![
            f::root(old),
            (
                ResourceKey::Global(GlobalResource::Attention),
                Some(f::cached(ClientReplyPayload::Attention(Box::new(
                    f::attention(1, vec![]),
                )))),
            ),
        ],
    );
    assert!(state.snapshot(&f::host()).unwrap().sessions.is_empty());
    assert!(state.attention(&f::host()).is_none());
}

#[test]
fn switching_back_to_an_open_tab_keeps_its_messages_without_waiting_for_host() {
    use meerkat_protocol::view::{ClientReplyPayload, SessionResource};
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    f::give(
        &mut state,
        f::key(&address("a"), SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(f::conversation(
            &address("a"),
            vec![f::reply("already loaded")],
        ))),
    );
    pin(&mut state, s("b"));
    state.apply(Action::ShowTab(s("a")));
    let detail = state
        .shown()
        .unwrap()
        .detail
        .expect("cached messages on the first frame");
    assert_eq!(detail.transcript.messages.len(), 1);
    state.apply(Action::CloseTab(s("a")));
    assert!(
        state
            .session_resource(&f::host(), &address("a"), SessionResource::Conversation)
            .is_none()
    );
}

#[test]
fn inactive_split_tab_keeps_both_panes_without_watching_and_releases_them_on_close() {
    use meerkat_protocol::view::{ClientReplyPayload, SessionResource};
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    for id in ["a", "b"] {
        f::give(
            &mut state,
            f::key(&address(id), SessionResource::Conversation),
            ClientReplyPayload::Conversation(Box::new(f::conversation(
                &address(id),
                vec![f::reply(id)],
            ))),
        );
    }
    pin(&mut state, s("d"));
    for id in ["a", "b"] {
        let key = f::key(&address(id), SessionResource::Conversation);
        assert!(
            !state
                .hosts
                .slot(&f::host())
                .unwrap()
                .watched()
                .contains(&key)
        );
        assert!(state.shown_of(&s(id)).unwrap().detail.is_some());
    }
    state.apply(Action::CloseTab(s("a")));
    for id in ["a", "b"] {
        assert!(state.shown_of(&s(id)).unwrap().detail.is_none());
    }
}

#[test]
fn an_inactive_tabs_stale_snapshot_does_not_mark_the_refreshed_active_tab_stale() {
    use meerkat_protocol::view::{ClientReplyPayload, SessionResource};
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    let mut cached = f::cached(ClientReplyPayload::Conversation(Box::new(f::conversation(
        &address("a"),
        vec![f::reply("old")],
    ))));
    cached.stale = true;
    f::deliver(
        &mut state,
        vec![(
            f::key(&address("a"), SessionResource::Conversation),
            Some(cached),
        )],
    );
    assert!(
        state
            .hosts
            .slot(state.shown().unwrap().host_id)
            .unwrap()
            .watched_data_stale()
    );
    pin(&mut state, s("b"));
    f::give(
        &mut state,
        f::key(&address("b"), SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(f::conversation(
            &address("b"),
            vec![f::reply("fresh")],
        ))),
    );
    assert!(
        !state
            .hosts
            .slot(state.shown().unwrap().host_id)
            .unwrap()
            .watched_data_stale()
    );
    state.apply(Action::ShowTab(s("a")));
    assert!(
        state
            .hosts
            .slot(state.shown().unwrap().host_id)
            .unwrap()
            .watched_data_stale(),
        "the cached tab stays stale until refreshed"
    );
}

fn shown(state: &State) -> Option<Selection> {
    state.chat.selection.clone()
}

fn draft_shown(state: &State) -> Selection {
    match shown(state) {
        Some(draft @ Selection::Draft(_)) => draft,
        other => panic!("a draft shown, not {other:?}"),
    }
}

#[test]
fn a_click_previews_and_the_next_click_replaces_it() {
    let (mut state, _dir) = single();
    state.apply(Action::Select(s("a")));
    assert_eq!(state.tab_order(), [s("a")]);
    assert!(state.is_preview(&s("a")));
    state.apply(Action::Select(s("b")));
    assert_eq!(state.tab_order(), [s("b")]);
    assert!(state.shows_tab_strip(), "a single session uses a tab");
}

#[test]
fn pinning_keeps_the_tab_and_the_next_click_previews_beside_it() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    assert!(!state.is_preview(&s("a")));
    state.apply(Action::Select(s("b")));
    assert_eq!(state.tab_order(), [s("a"), s("b")]);
    assert!(state.is_preview(&s("b")));
    assert!(state.shows_tab_strip());
    state.apply(Action::Settings);
    assert!(!state.shows_tab_strip(), "Settings take the title bar");
}

#[test]
fn new_tabs_are_fresh_drafts_each_with_its_own_text() {
    let (mut state, _dir) = single();
    state.apply(Action::NewTab);
    let first = draft_shown(&state);
    state.apply(Action::SetAgentDraft("一".into()));
    state.apply(Action::NewTab);
    let second = draft_shown(&state);
    assert_ne!(first, second);
    assert_eq!(state.tabs.pinned, [first.clone(), second]);
    assert_eq!(state.shown_composer().draft, "");
    state.apply(Action::ShowTab(first));
    assert_eq!(state.shown_composer().draft, "一");
}

#[test]
fn a_new_tab_leaves_the_preview_where_it_is() {
    let (mut state, _dir) = single();
    state.apply(Action::Select(s("a")));
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    assert_eq!(state.tab_order(), [s("a"), draft]);
    assert!(state.is_preview(&s("a")));
}

#[test]
fn the_conversation_row_reuses_the_draft_shown_or_previewed() {
    let (mut state, _dir) = single();
    state.apply(Action::NewAgentSession);
    let draft = draft_shown(&state);
    state.apply(Action::SetAgentDraft("x".into()));
    state.apply(Action::NewAgentSession);
    assert_eq!(draft_shown(&state), draft);
    state.apply(Action::Select(s("a")));
    state.apply(Action::NewAgentSession);
    assert_eq!(draft_shown(&state), draft, "what was typed is not lost");
    assert_eq!(state.shown_composer().draft, "x");
    state.apply(Action::NewTab);
    let tab = draft_shown(&state);
    state.apply(Action::NewAgentSession);
    assert_eq!(draft_shown(&state), tab, "a new tab's draft shown stays");
}

#[test]
fn placing_a_tab_keeps_groups_whole() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    pin(&mut state, r("r"));
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    pin(&mut state, l("b"));
    assert_eq!(state.tabs.pinned, [l("a"), l("b"), r("r"), draft.clone()]);
    pin(&mut state, r("s"));
    assert_eq!(
        state.tabs.pinned,
        [l("a"), l("b"), r("r"), r("s"), draft.clone()]
    );
    pin(&mut state, l("e"));
    assert_eq!(
        state.tabs.pinned,
        [l("a"), l("b"), l("e"), r("r"), r("s"), draft]
    );
}

#[test]
fn groups_appear_only_when_the_tabs_span_hosts_or_projects() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    pin(&mut state, l("b"));
    let runs = state.tab_runs();
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].grouped && !runs[0].runs[0].grouped);
    pin(&mut state, r("r"));
    let runs = state.tab_runs();
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|run| run.grouped), "across Hosts");
    assert!(runs.iter().all(|run| run.runs.iter().all(|r| !r.grouped)));
    state.apply(Action::CloseTab(r("r")));
    pin(&mut state, l("d"));
    pin(&mut state, l("e"));
    state.apply(Action::NewTab);
    let runs = state.tab_runs();
    let local_run = &runs[0];
    assert!(!local_run.grouped, "one Host");
    let projects: Vec<(Option<&str>, bool)> = local_run
        .runs
        .iter()
        .map(|run| (run.project.as_deref(), run.grouped))
        .collect();
    assert_eq!(
        projects,
        [(Some("/p"), true), (Some("/q"), true), (None, false)]
    );
    assert_eq!(runs.len(), 2, "the draft belongs to no Host");
    assert_eq!(runs[1].host, None);
}

/// Sends the draft shown and gives back the ticket of the request opening its session.
fn send(state: &mut State, text: &str) -> crate::hosts::Ticket {
    state.apply(Action::SetAgentDraft(text.into()));
    state.apply(Action::SendAgentMessage);
    operations(state).pop().expect("the session asked for").0
}

#[test]
fn a_draft_sent_becomes_its_session_in_its_group() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    pin(&mut state, s("d"));
    state.apply(Action::NewTab);
    let ticket = send(&mut state, "start");
    let opened = address("new");
    answer(&mut state, ticket, f::opened(&opened));
    let new = Selection::session(&f::host(), &opened);
    assert_eq!(shown(&state), Some(new.clone()));
    assert_eq!(state.tabs.pinned, [s("a"), s("d"), new]);
}

#[test]
fn a_draft_sent_from_behind_becomes_its_session() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    let ticket = send(&mut state, "start");
    state.apply(Action::ShowTab(s("a")));
    answer(&mut state, ticket, f::opened(&address("new")));
    let new = Selection::session(&f::host(), &address("new"));
    assert_eq!(shown(&state), Some(s("a")), "what is shown stays");
    assert!(!state.tabs.pinned.contains(&draft));
    assert!(state.tabs.pinned.contains(&new));
}

#[test]
fn a_draft_that_does_not_open_keeps_its_tab() {
    let (mut state, _dir) = single();
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    let ticket = send(&mut state, "start");
    refuse(&mut state, ticket, "project_unavailable");
    assert_eq!(state.tabs.pinned, [draft]);
    assert_eq!(state.shown_composer().draft, "start");
}

#[test]
fn a_previewed_draft_sent_is_kept() {
    let (mut state, _dir) = single();
    state.apply(Action::NewAgentSession);
    let ticket = send(&mut state, "start");
    answer(&mut state, ticket, f::opened(&address("new")));
    let new = Selection::session(&f::host(), &address("new"));
    assert_eq!(state.tabs.pinned, [new]);
    assert_eq!(state.tabs.preview, None);
}

#[test]
fn sending_to_a_preview_pins_it() {
    let (mut state, _dir) = single();
    state.apply(Action::Select(s("a")));
    state.apply(Action::SetAgentDraft("more".into()));
    state.apply(Action::SendAgentMessage);
    assert!(state.tabs.pinned.contains(&s("a")));
}

#[test]
fn closing_shows_the_right_neighbour_else_the_left_else_a_new_draft() {
    let (mut state, _dir) = single();
    for id in ["a", "b", "d"] {
        pin(&mut state, s(id));
    }
    state.apply(Action::ShowTab(s("b")));
    state.apply(Action::CloseTab(s("b")));
    assert_eq!(shown(&state), Some(s("d")));
    state.apply(Action::CloseTab(s("d")));
    assert_eq!(shown(&state), Some(s("a")));
    state.apply(Action::CloseTab(s("a")));
    let draft = draft_shown(&state);
    assert!(state.is_preview(&draft));
    assert!(state.tabs.pinned.is_empty());
}

#[test]
fn closing_the_last_tab_without_a_host_shows_nothing() {
    let (mut state, _dir) = started();
    state.apply(Action::SetUseLocalHost(false));
    state.apply(Action::ForgetRemoteHost(remote()));
    let draft = Selection::Draft(super::sessions::DraftId(99));
    state.apply(Action::CloseTab(draft));
    assert_eq!(shown(&state), None);
    state.apply(Action::NewTab);
    assert_eq!(shown(&state), None, "no Host to start on");
    assert!(state.tab_order().is_empty());
}

#[test]
fn close_others_and_to_the_right() {
    let (mut state, _dir) = single();
    for id in ["a", "b", "d", "e"] {
        pin(&mut state, s(id));
    }
    state.apply(Action::CloseTabsRight(s("b")));
    assert_eq!(state.tab_order(), [s("a"), s("b")]);
    assert_eq!(shown(&state), Some(s("b")));
    state.apply(Action::CloseOtherTabs(s("a")));
    assert_eq!(state.tab_order(), [s("a")]);
    assert_eq!(shown(&state), Some(s("a")));
}

#[test]
fn reopening_brings_back_the_last_closed_session_pinned_and_skips_dropped_drafts() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    pin(&mut state, s("b"));
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    state.apply(Action::CloseTab(s("a")));
    state.apply(Action::CloseTab(draft.clone()));
    assert!(!state.chat.drafts.contains_key(match &draft {
        Selection::Draft(id) => id,
        _ => unreachable!(),
    }));
    state.apply(Action::ReopenTab);
    assert_eq!(shown(&state), Some(s("a")));
    // Back in its group: after the last tab of its project.
    assert_eq!(state.tabs.pinned, [s("b"), s("a")]);
    state.apply(Action::ReopenTab);
    assert_eq!(
        state.tabs.pinned,
        [s("b"), s("a")],
        "nothing left to reopen"
    );
}

#[test]
fn stepping_and_numbers_skip_folded_groups() {
    let (mut state, _dir) = hosts();
    for tab in [l("a"), l("b"), r("r"), r("s")] {
        pin(&mut state, tab);
    }
    state.apply(Action::ShowTab(l("a")));
    state.apply(Action::NthTab(9));
    assert_eq!(shown(&state), Some(r("s")));
    state.apply(Action::NthTab(2));
    assert_eq!(shown(&state), Some(l("b")));
    state.apply(Action::FoldTabGroup(TabGroup::Host(remote())));
    assert_eq!(state.visible_tabs(), [l("a"), l("b")]);
    state.apply(Action::NthTab(9));
    assert_eq!(shown(&state), Some(l("b")));
    state.apply(Action::StepTab(1));
    assert_eq!(shown(&state), Some(l("a")), "round past the folded group");
    state.apply(Action::StepTab(-1));
    assert_eq!(shown(&state), Some(l("b")));
    state.apply(Action::NthTab(5));
    assert_eq!(shown(&state), Some(l("b")), "past the tabs: nothing");
}

#[test]
fn folding_the_shown_tabs_group_moves_to_the_nearest_tab_outside() {
    let (mut state, _dir) = hosts();
    for tab in [l("a"), r("r"), r("s"), l("b")] {
        pin(&mut state, tab);
    }
    // Placed in their groups: a, b, r, s.
    state.apply(Action::ShowTab(r("r")));
    state.apply(Action::FoldTabGroup(TabGroup::Host(remote())));
    assert_eq!(shown(&state), Some(l("b")), "the nearest on its left");
    state.apply(Action::ShowTab(r("s")));
    assert!(
        state.tabs.folded.is_empty(),
        "showing a tab unfolds its group"
    );
}

#[test]
fn folding_away_every_tab_is_refused() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    pin(&mut state, l("d"));
    state.apply(Action::FoldTabGroup(TabGroup::Project(
        local(),
        "/p".into(),
    )));
    assert_eq!(shown(&state), Some(l("d")));
    state.apply(Action::FoldTabGroup(TabGroup::Project(
        local(),
        "/q".into(),
    )));
    assert_eq!(state.tabs.folded.len(), 1, "one tab stays in sight");
    assert_eq!(shown(&state), Some(l("d")));
}

#[test]
fn with_pinned_tabs_switching_hosts_only_changes_the_sidebar() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    state.apply(Action::SwitchHost(HostScope::One(
        HostKey::Remote(remote()),
    )));
    assert_eq!(
        state.host_scope(),
        HostScope::One(HostKey::Remote(remote()))
    );
    assert_eq!(shown(&state), Some(l("a")));
}

#[test]
fn showing_a_tab_does_not_move_the_sidebar() {
    let (mut state, _dir) = hosts();
    pin(&mut state, r("r"));
    pin(&mut state, l("a"));
    assert_eq!(state.host_scope(), HostScope::One(HostKey::Local));
    state.apply(Action::ShowTab(r("r")));
    assert_eq!(state.host_scope(), HostScope::One(HostKey::Local));
    state.apply(Action::Select(r("s")));
    assert_eq!(
        state.host_scope(),
        HostScope::One(HostKey::Remote(remote())),
        "a click in the sidebar or a notification follows its Host"
    );
}

#[test]
fn forgetting_a_host_closes_its_tabs() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    pin(&mut state, r("r"));
    state.apply(Action::CloseTab(r("r")));
    pin(&mut state, r("s"));
    state.apply(Action::ForgetRemoteHost(remote()));
    assert_eq!(state.tab_order(), [l("a")]);
    assert_eq!(shown(&state), Some(l("a")));
    assert!(state.tabs.closed.iter().all(|closed| !matches!(
        &closed.tab,
        Selection::Session { host_id, .. } if *host_id == remote()
    )));
}

#[test]
fn a_fork_opens_pinned_and_stays_until_its_tab_closes() {
    let (mut state, _dir) = single();
    // Forked from a preview: the preview stays beside the Fork's tab.
    state.apply(Action::Select(s("a")));
    state.apply(Action::ForkThrough("turn-1".into()));
    let fork = draft_shown(&state);
    let Selection::Draft(id) = fork.clone() else {
        unreachable!()
    };
    assert!(matches!(state.chat.drafts[&id].origin, Origin::Fork { .. }));
    assert_eq!(state.tabs.pinned, std::slice::from_ref(&fork));
    assert!(state.is_preview(&s("a")), "the source's tab stays");
    state.apply(Action::Select(s("b")));
    assert!(state.chat.drafts.contains_key(&id), "kept as a tab");
    state.apply(Action::ShowTab(fork.clone()));
    state.apply(Action::CloseTab(fork));
    assert!(state.chat.drafts.is_empty(), "closed, it goes");
}

#[test]
fn a_previewed_draft_sent_then_left_keeps_its_tab() {
    let (mut state, _dir) = single();
    state.apply(Action::NewAgentSession);
    let ticket = send(&mut state, "start");
    state.apply(Action::Select(s("a")));
    answer(&mut state, ticket, f::opened(&address("new")));
    let new = Selection::session(&f::host(), &address("new"));
    assert!(state.tabs.pinned.contains(&new), "{:?}", state.tab_order());
    assert_eq!(shown(&state), Some(s("a")));
}

#[test]
fn a_deferred_fork_ready_elsewhere_opens_pinned_behind() {
    use meerkat_protocol::view::{
        ClientReplyPayload, DeferredForkIntent, DeferredForkState, ResourceContext, ResourceKey,
    };
    let live = address("live");
    let (mut state, _dir) = f::listing(
        vec![
            f::external_summary(&live, "Live", true),
            row("b", Some("/p")),
        ],
        vec![f::project("/p", "p")],
    );
    state.apply(Action::Select(s("live")));
    state.apply(Action::SetAgentDraft("later".into()));
    state.apply(Action::ForkWhenFinished);
    let (ticket, _) = operations(&mut state).pop().unwrap();
    let intent = |state| DeferredForkIntent {
        context: ResourceContext {
            identity: f::identity(),
            session: live.clone(),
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
    pin(&mut state, s("b"));
    f::give(
        &mut state,
        ResourceKey::DeferredFork("intent-1".into()),
        ClientReplyPayload::DeferredFork(Box::new(intent(DeferredForkState::Ready))),
    );
    assert_eq!(shown(&state), Some(s("b")), "what is shown stays");
    assert_eq!(state.tabs.pinned.len(), 2, "{:?}", state.tabs.pinned);
    assert!(matches!(state.tabs.pinned[1], Selection::Draft(_)));
    assert!(state.tab_order().contains(&s("b")));
}

#[test]
fn quick_open_reveals_a_pinned_session_in_a_folded_host() {
    let (mut state, _dir) = hosts();
    for tab in [l("a"), r("r"), r("s")] {
        pin(&mut state, tab);
    }
    state.apply(Action::FoldTabGroup(TabGroup::Host(remote())));
    assert!(!state.visible_tabs().contains(&r("r")));
    state.apply(Action::OpenSearch(crate::state::SearchTab::Recent));
    state.apply(Action::SelectQuickOpen(r("r"), None));
    assert_eq!(shown(&state), Some(r("r")));
    assert!(state.visible_tabs().contains(&r("r")));
    assert!(state.quick_open.is_none());
}

// ---- Panes ----

fn split(state: &mut State, pane: Selection, side: Side) {
    state.apply(Action::SplitPane { pane, side });
}

fn root_ratio(state: &State, tab: &Selection) -> f32 {
    match state.layout_of(tab) {
        PaneNode::Split { ratio, .. } => ratio,
        PaneNode::Pane(_) => panic!("not split"),
    }
}

/// Tab a holding a | (b over c), c selected.
fn three(state: &mut State) {
    pin(state, s("a"));
    split(state, s("b"), Side::Right);
    split(state, s("c"), Side::Bottom);
}

#[test]
fn splitting_puts_the_session_beside_the_selected_pane() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b")]);
    assert_eq!(shown(&state), Some(s("b")));
    assert_eq!(state.tab_order(), [s("a")]);
    assert_eq!(state.active_tab(), Some(s("a")));
    assert_eq!(state.tab_of(&s("b")), Some(s("a")));
    assert_eq!(state.pane_shown(&s("a")), s("b"));
}

#[test]
fn splitting_the_preview_keeps_it() {
    let (mut state, _dir) = single();
    state.apply(Action::Select(s("a")));
    split(&mut state, s("b"), Side::Right);
    assert!(state.tabs.pinned.contains(&s("a")));
    assert!(!state.is_preview(&s("a")));
    state.apply(Action::Select(s("c")));
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b")]);
    assert_eq!(state.tab_order(), [s("a"), s("c")]);
}

#[test]
fn splitting_the_previewed_session_moves_it_into_the_split() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    state.apply(Action::Select(s("b")));
    assert!(state.is_preview(&s("b")));
    state.apply(Action::Select(s("a")));
    split(&mut state, s("b"), Side::Right);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b")]);
    assert_eq!(shown(&state), Some(s("b")));
    assert_eq!(state.tab_order(), [s("a")]);
    assert_eq!(state.tab_of(&s("b")), Some(s("a")));
}

#[test]
fn opening_a_session_in_a_pane_jumps_to_it() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    pin(&mut state, s("c"));
    assert_eq!(state.active_tab(), Some(s("c")));
    state.apply(Action::Select(s("b")));
    assert_eq!(shown(&state), Some(s("b")));
    assert_eq!(state.active_tab(), Some(s("a")));
    assert_eq!(state.tab_order().len(), 2);
    // Splitting in a session already in a tab goes there instead.
    state.apply(Action::ShowTab(s("c")));
    split(&mut state, s("a"), Side::Right);
    assert_eq!(shown(&state), Some(s("a")));
    assert_eq!(state.panes_of(&s("c")), [s("c")]);
    // A tab shows the pane last selected in it.
    state.apply(Action::SelectPane(s("b")));
    state.apply(Action::ShowTab(s("c")));
    state.apply(Action::ShowTab(s("a")));
    assert_eq!(shown(&state), Some(s("b")));
}

#[test]
fn close_pane_closes_the_selected_pane_then_the_tab() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    state.apply(Action::ClosePane);
    assert_eq!(state.panes_of(&s("a")), [s("a")]);
    assert!(state.tabs.layouts.is_empty());
    assert!(state.tabs.focus.is_empty());
    assert_eq!(shown(&state), Some(s("a")));
    state.apply(Action::ClosePane);
    assert!(!state.tab_order().contains(&s("a")));
    draft_shown(&state);
}

#[test]
fn closing_the_key_pane_rekeys_the_tab() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    split(&mut state, s("d"), Side::Bottom);
    state.apply(Action::SelectPane(s("a")));
    state.apply(Action::ClosePane);
    assert_eq!(state.tab_order(), [s("b")]);
    assert_eq!(state.panes_of(&s("b")), [s("b"), s("d")]);
    assert_eq!(shown(&state), Some(s("b")));
    assert_eq!(state.tab_of(&s("d")), Some(s("b")));
}

#[test]
fn reopening_restores_the_whole_tab() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    state.apply(Action::CloseTab(s("a")));
    assert!(state.tab_of(&s("b")).is_none());
    state.apply(Action::ReopenTab);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b")]);
    assert_eq!(shown(&state), Some(s("b")), "at the pane it had selected");
}

#[test]
fn a_draft_pane_sent_becomes_its_session_in_place() {
    let (mut state, _dir) = single();
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    split(&mut state, s("a"), Side::Left);
    assert_eq!(state.panes_of(&draft), [s("a"), draft.clone()]);
    state.apply(Action::SelectPane(draft.clone()));
    let ticket = send(&mut state, "start");
    answer(&mut state, ticket, f::opened(&address("n")));
    // The draft was the tab's key: the tab is the session's now.
    assert_eq!(state.tab_order(), [s("n")]);
    assert_eq!(state.panes_of(&s("n")), [s("a"), s("n")]);
    assert_eq!(shown(&state), Some(s("n")));
}

#[test]
fn a_draft_pane_that_opens_behind_another_is_watched() {
    let (mut state, _dir) = single();
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    split(&mut state, s("a"), Side::Left);
    state.apply(Action::SelectPane(draft.clone()));
    let ticket = send(&mut state, "start");
    state.apply(Action::SelectPane(s("a")));
    answer(&mut state, ticket, f::opened(&address("n")));
    assert_eq!(shown(&state), Some(s("a")));
    let watched = state.hosts.slot(&f::host()).unwrap().watched().to_vec();
    for key in super::sessions::session_keys(&address("n")) {
        assert!(watched.contains(&key), "{key:?}");
    }
}

#[test]
fn a_draft_leaf_sent_becomes_its_session_where_it_is() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    // Laid out by hand: a draft in another session's tab.
    state.tabs.pinned.retain(|tab| *tab != draft);
    state.tabs.layouts.insert(
        s("a"),
        PaneNode::leaf(s("a")).split_at(&s("a"), draft.clone(), Side::Right),
    );
    state.apply(Action::SelectPane(draft.clone()));
    assert_eq!(state.tabs.focus.get(&s("a")), Some(&draft));
    let ticket = send(&mut state, "start");
    answer(&mut state, ticket, f::opened(&address("n")));
    assert_eq!(state.tab_order(), [s("a")]);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("n")]);
    assert_eq!(shown(&state), Some(s("n")));
    assert_eq!(state.tabs.focus.get(&s("a")), Some(&s("n")));
}

#[test]
fn dropping_a_host_removes_only_its_panes() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    split(&mut state, r("r"), Side::Right);
    assert_eq!(shown(&state), Some(r("r")));
    state.close_host_tabs(&remote());
    assert_eq!(state.panes_of(&l("a")), [l("a")]);
    assert!(state.tabs.layouts.is_empty());
    assert_eq!(state.tab_order(), [l("a")]);
    assert_eq!(shown(&state), Some(l("a")));
    // A tab keyed by the Host's session keeps its other panes, under a new key.
    pin(&mut state, r("s"));
    split(&mut state, l("b"), Side::Right);
    state.close_host_tabs(&remote());
    assert_eq!(state.tab_order(), [l("a"), l("b")]);
    assert_eq!(state.panes_of(&l("b")), [l("b")]);
}

#[test]
fn step_and_nudge_follow_the_tree() {
    let (mut state, _dir) = single();
    three(&mut state);
    assert_eq!(shown(&state), Some(s("c")));
    state.apply(Action::StepPane(Dir::Left));
    assert_eq!(shown(&state), Some(s("a")));
    state.apply(Action::StepPane(Dir::Left));
    assert_eq!(shown(&state), Some(s("a")), "no wrapping at the edge");
    state.apply(Action::NudgePane(Dir::Right));
    assert!((root_ratio(&state, &s("a")) - 0.55).abs() < 1e-6);
    state.apply(Action::SetPaneRatio {
        tab: s("a"),
        path: Vec::new(),
        ratio: 0.3,
    });
    assert!((root_ratio(&state, &s("a")) - 0.3).abs() < 1e-6);
}

#[test]
fn closing_by_a_pane_that_is_not_the_key_closes_its_tab() {
    let (mut state, _dir) = single();
    three(&mut state);
    state.close_tabs(&[s("b"), s("c")], true);
    assert!(!state.tab_order().contains(&s("a")));
    assert!(state.tabs.layouts.is_empty());
    assert_eq!(state.tabs.closed.len(), 1, "one tab, reopened whole");
    // A draft leaf in the split is let go with its tab.
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    state.tabs.pinned.retain(|tab| *tab != draft);
    state.tabs.layouts.insert(
        s("a"),
        PaneNode::leaf(s("a")).split_at(&s("a"), draft.clone(), Side::Right),
    );
    assert_eq!(state.panes_of(&s("a")), [s("a"), draft.clone()]);
    state.close_tabs(std::slice::from_ref(&draft), true);
    let Selection::Draft(id) = draft else {
        unreachable!()
    };
    assert!(!state.tab_order().contains(&s("a")));
    assert!(!state.chat.drafts.contains_key(&id));
}

#[test]
fn pane_to_tab_makes_its_own_tab() {
    let (mut state, _dir) = single();
    three(&mut state);
    state.apply(Action::PaneToTab(s("b")));
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("c")]);
    assert_eq!(state.panes_of(&s("b")), [s("b")]);
    assert_eq!(state.tab_order(), [s("a"), s("b")]);
    assert_eq!(shown(&state), Some(s("b")));
    assert!(!state.is_preview(&s("b")));
    // A tab's key goes too: the tab is renamed.
    state.apply(Action::ShowTab(s("a")));
    state.apply(Action::PaneToTab(s("a")));
    // Renamed c, it stays where it is: with a and c it was in no project already, as c is.
    // a joins b, of its project.
    assert_eq!(state.tab_order(), [s("c"), s("b"), s("a")]);
    assert!(state.tabs.layouts.is_empty());
}

#[test]
fn pane_to_tab_at_inserts_before_its_renamed_source() {
    let (mut state, _dir) = single();
    three(&mut state);
    state.apply(Action::PaneToTabAt {
        pane: s("a"),
        target: s("a"),
        after: false,
    });
    assert_eq!(state.tab_order(), [s("a"), s("b")]);
    assert_eq!(state.panes_of(&s("b")), [s("b"), s("c")]);
    assert_eq!(shown(&state), Some(s("a")));
}

#[test]
fn move_pane_splits_the_target() {
    let (mut state, _dir) = single();
    three(&mut state);
    state.apply(Action::MovePane {
        pane: s("a"),
        target: s("c"),
        side: Side::Bottom,
    });
    assert_eq!(state.panes_of(&s("a")), [s("b"), s("c"), s("a")]);
    assert_eq!(state.tab_order(), [s("a")]);
    assert_eq!(shown(&state), Some(s("a")));
    // Not onto itself, nor across tabs.
    pin(&mut state, s("d"));
    state.apply(Action::MovePane {
        pane: s("d"),
        target: s("b"),
        side: Side::Left,
    });
    assert_eq!(state.panes_of(&s("a")), [s("b"), s("c"), s("a")]);
}

#[test]
fn a_split_under_the_least_size_is_refused() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    split(&mut state, s("d"), Side::Right);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b"), s("d")]);
    // d is 320 wide: halved it would be under 240.
    split(&mut state, s("e"), Side::Right);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b"), s("d")]);
    assert_eq!(shown(&state), Some(s("d")));
    assert!(state.tab_of(&s("e")).is_none());
    // 760 high halves to 380, then 190, then (refused) 95.
    split(&mut state, s("e"), Side::Bottom);
    split(&mut state, s("c"), Side::Bottom);
    split(&mut state, s("x"), Side::Bottom);
    assert_eq!(
        state.panes_of(&s("a")),
        [s("a"), s("b"), s("d"), s("e"), s("c")]
    );
}

#[test]
fn the_least_size_is_measured_in_the_content_area_drawn() {
    let (mut state, _dir) = single();
    state.tabs.content_size = Some((2560., 760.));
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    split(&mut state, s("d"), Side::Right);
    // d is 640 wide: halved it is 320.
    split(&mut state, s("e"), Side::Right);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b"), s("d"), s("e")]);
    let (mut state, _dir) = single();
    state.tabs.content_size = Some((640., 760.));
    pin(&mut state, s("a"));
    split(&mut state, s("b"), Side::Right);
    // b is 320 wide: halved it would be under 240.
    split(&mut state, s("d"), Side::Right);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b")]);
    assert!(state.can_move_pane(&s("a"), &s("b"), Side::Right));
    // Drawn narrower: a beside b would be 200 wide, over or under it 190 high.
    state.tabs.content_size = Some((400., 760.));
    assert!(!state.can_move_pane(&s("a"), &s("b"), Side::Right));
    assert!(state.can_move_pane(&s("a"), &s("b"), Side::Top));
}

#[test]
fn tabs_spanning_hosts_form_the_multi_host_group() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("a"));
    pin(&mut state, l("b"));
    pin(&mut state, r("s"));
    state.apply(Action::ShowTab(l("a")));
    split(&mut state, r("r"), Side::Right);
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    let runs = state.tab_runs();
    let heads: Vec<(Option<HostId>, bool, bool)> = runs
        .iter()
        .map(|run| (run.host.clone(), run.grouped, run.multi))
        .collect();
    assert_eq!(
        heads,
        [
            (Some(local()), true, false),
            (Some(remote()), true, false),
            (None, true, true),
            (None, false, false),
        ],
        "after the Hosts' groups, ahead of the drafts"
    );
    assert_eq!(runs[2].runs.len(), 1);
    assert_eq!(runs[2].runs[0].tabs, [l("a")]);
    assert!(!runs[2].runs[0].grouped);
    assert_eq!(runs[3].runs[0].tabs, [draft]);
    // Grouped by all its panes, not by the one selected.
    state.apply(Action::SelectPane(l("a")));
    assert_eq!(state.tab_runs(), runs);
    state.apply(Action::SelectPane(r("r")));
    assert_eq!(state.tab_runs(), runs);
    // Its group folds like the others.
    state.apply(Action::FoldTabGroup(TabGroup::Multi));
    assert!(!state.visible_tabs().contains(&l("a")));
    assert_ne!(state.active_tab(), Some(l("a")), "folding it away moves on");
    state.apply(Action::SelectPane(r("r")));
    assert!(state.visible_tabs().contains(&l("a")), "showing it unfolds");
    // One Host's panes again: back into that Host's group.
    state.apply(Action::ClosePane);
    let runs = state.tab_runs();
    assert!(runs.iter().all(|run| !run.multi));
    assert_eq!(runs[0].runs[0].tabs, [l("b"), l("a")]);
}

#[test]
fn a_tab_with_panes_of_two_projects_stays_in_its_host_group() {
    let (mut state, _dir) = hosts();
    pin(&mut state, l("b"));
    pin(&mut state, l("e"));
    pin(&mut state, l("a"));
    split(&mut state, l("d"), Side::Right);
    pin(&mut state, r("r"));
    let runs = state.tab_runs();
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|run| !run.multi));
    assert_eq!(runs[0].host, Some(local()));
    let tabs: Vec<(Option<&str>, bool, Vec<Selection>)> = runs[0]
        .runs
        .iter()
        .map(|run| (run.project.as_deref(), run.grouped, run.tabs.clone()))
        .collect();
    assert_eq!(
        tabs,
        [
            (Some("/p"), false, vec![l("b")]),
            (None, false, vec![l("e"), l("a")]),
        ],
        "in no project's group"
    );
}

#[test]
fn startup_opens_agent_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = State::new(
        Default::default(),
        dir.path().join("config.json"),
        false,
        None,
    );
    state.apply(Action::OpenChat);
    connect_local(&mut state);
    f::deliver(&mut state, vec![f::root(f::snapshot(vec![], vec![]))]);
    state.prepare_startup_session();
    assert!(matches!(state.chat.selection, Some(Selection::Draft(_))));
    assert!(state.chat_open);
    assert!(!state.settings_open);
}

#[test]
fn restart_restores_tabs_split_ratio_and_focused_pane_before_host_connects() {
    let (mut state, dir) = single();
    pin(&mut state, l("a"));
    state.apply(Action::SplitPane {
        pane: l("b"),
        side: Side::Right,
    });
    state.apply(Action::SetPaneRatio {
        tab: l("a"),
        path: vec![],
        ratio: 0.63,
    });
    pin(&mut state, l("d"));
    state.apply(Action::SelectPane(l("b")));
    let order = state.tab_order();
    let layout = state.tabs.layouts[&l("a")].clone();
    state.flush();
    let config = meerkat::config::Config::load(&state.config_path).unwrap();
    let restored = State::new(config, dir.path().join("restarted.json"), false, None);
    assert_eq!(restored.tab_order(), order);
    assert_eq!(restored.tabs.layouts[&l("a")], layout);
    assert_eq!(restored.chat.selection, Some(l("b")));
    assert!(restored.chat_open);
}

#[test]
fn restart_keeps_tab_key_when_a_pane_was_added_to_its_left() {
    let (mut state, dir) = single();
    pin(&mut state, l("a"));
    state.apply(Action::SplitPane {
        pane: l("b"),
        side: Side::Left,
    });
    state.flush();
    let config = meerkat::config::Config::load(&state.config_path).unwrap();
    let restored = State::new(config, dir.path().join("restart.json"), false, None);
    assert_eq!(restored.tab_order(), state.tab_order());
    assert_eq!(restored.tabs.layouts, state.tabs.layouts);
}

#[test]
fn disabling_restore_clears_snapshot_but_keeps_open_sessions_until_restart() {
    let (mut state, dir) = single();
    pin(&mut state, l("a"));
    state.apply(Action::SetRestoreSessions(false));
    assert_eq!(state.tab_order(), vec![l("a")]);
    state.flush();
    let config = meerkat::config::Config::load(&state.config_path).unwrap();
    assert!(!config.restore_sessions);
    assert!(config.workspace.is_none());
    let mut restored = State::new(config, dir.path().join("restart.json"), false, None);
    assert!(restored.tab_order().is_empty());
    restored.apply(Action::OpenChat);
    connect_local(&mut restored);
    f::deliver(&mut restored, vec![f::root(f::snapshot(vec![], vec![]))]);
    restored.prepare_startup_session();
    assert!(matches!(restored.chat.selection, Some(Selection::Draft(_))));
}

#[test]
fn invalid_workspace_falls_back_with_visible_error() {
    let dir = tempfile::tempdir().unwrap();
    let config = meerkat::config::Config {
        workspace: Some(serde_json::json!({"version": 99})),
        ..Default::default()
    };
    let state = State::new(config, dir.path().join("config.json"), false, None);
    assert!(state.error.is_some());
    assert!(state.tab_order().is_empty());
}

#[test]
fn restart_keeps_fork_draft_origin_and_its_text() {
    use meerkat_protocol::view::{PermissionSelection, Provider};
    let (mut state, dir) = single();
    let origin = Origin::Fork {
        source: address("a"),
        through: Some("message-1".into()),
    };
    let id = state.add_draft(local(), Provider::Claude, origin.clone());
    state.chat.drafts.get_mut(&id).unwrap().permission = Some(PermissionSelection::Plan);
    state.apply(Action::Select(Selection::Draft(id)));
    state.apply(Action::SetAgentDraft("继续修改".into()));
    state.flush();
    let config = meerkat::config::Config::load(&state.config_path).unwrap();
    let restored = State::new(config, dir.path().join("restart.json"), false, None);
    let Some(Selection::Draft(id)) = restored.chat.selection else {
        panic!("draft expected");
    };
    assert_eq!(restored.chat.drafts[&id].origin, origin);
    assert_eq!(
        restored.chat.drafts[&id].permission,
        Some(PermissionSelection::Plan)
    );
    assert_eq!(
        restored.chat.composers[&Selection::Draft(id)].draft,
        "继续修改"
    );
}

#[test]
fn restart_keeps_preview_between_project_groups_even_before_catalog_arrives() {
    let (mut state, dir) = single();
    pin(&mut state, l("a"));
    pin(&mut state, l("d"));
    state.apply(Action::Select(l("b")));
    let expected = state.tab_order();
    state.flush();
    let config = meerkat::config::Config::load(&state.config_path).unwrap();
    let restored = State::new(config, dir.path().join("restart.json"), false, None);
    assert_eq!(restored.tab_order(), expected);
}

#[test]
fn startup_waits_for_host_defaults_before_creating_agent_draft() {
    use meerkat_protocol::view::Provider;
    let (mut state, _dir) = f::connected();
    state.apply(Action::OpenChat);
    state.prepare_startup_session();
    assert!(
        state.chat.selection.is_none(),
        "welcome alone has no Agent defaults yet"
    );
    let mut snapshot = f::snapshot(vec![row("a", Some("/p"))], vec![f::project("/p", "p")]);
    snapshot
        .settings
        .as_mut()
        .unwrap()
        .effective
        .default_provider = Provider::Codex;
    f::deliver(&mut state, vec![f::root(snapshot)]);
    state.prepare_startup_session();
    let Some(Selection::Draft(id)) = state.chat.selection else {
        panic!("draft expected");
    };
    assert_eq!(state.chat.drafts[&id].provider, Provider::Codex);
}

#[test]
fn recent_open_keeps_existing_preview_and_opens_each_session_in_a_new_tab() {
    let (mut state, _dir) = single();
    state.apply(Action::Select(l("a")));
    state.apply(Action::OpenSearch(crate::state::SearchTab::Recent));
    state.apply(Action::SelectQuickOpen(l("b"), None));
    assert!(state.tabs.pinned.contains(&l("b")));
    assert_eq!(state.tabs.preview, Some(l("a")));
    state.apply(Action::OpenSearch(crate::state::SearchTab::Recent));
    state.apply(Action::SelectQuickOpen(l("d"), None));
    assert!(state.tabs.pinned.contains(&l("b")));
    assert!(state.tabs.pinned.contains(&l("d")));
    assert!(state.quick_open.is_none());
    assert_eq!(state.chat.selection, Some(l("d")));
    let order = state.tab_order();
    state.apply(Action::SelectQuickOpen(l("b"), None));
    assert_eq!(state.tab_order(), order, "an open session is reused");
    assert_eq!(state.chat.selection, Some(l("b")));
}

#[test]
fn search_result_opens_beside_the_focused_pane() {
    for side in [Side::Right, Side::Bottom] {
        let (mut state, _dir) = single();
        state.apply(Action::Select(l("a")));
        state.apply(Action::OpenSearch(crate::state::SearchTab::History));
        state.apply(Action::SelectQuickOpen(l("b"), Some(side)));
        assert_eq!(
            state.layout_of(&l("a")),
            PaneNode::leaf(l("a")).split_at(&l("a"), l("b"), side)
        );
        assert_eq!(state.chat.selection, Some(l("b")));
        assert!(state.quick_open.is_none());
    }
}

#[test]
fn directional_search_moves_only_the_chosen_session_from_another_tab() {
    let (mut state, _dir) = single();
    state.apply(Action::SelectQuickOpen(l("a"), None));
    state.apply(Action::SelectQuickOpen(l("b"), None));
    state.apply(Action::SplitPane {
        pane: l("d"),
        side: Side::Right,
    });
    state.apply(Action::SelectPane(l("a")));
    state.apply(Action::OpenSearch(crate::state::SearchTab::Recent));
    state.apply(Action::SelectQuickOpen(l("b"), Some(Side::Bottom)));
    assert_eq!(
        state.layout_of(&l("a")),
        PaneNode::leaf(l("a")).split_at(&l("a"), l("b"), Side::Bottom)
    );
    assert_eq!(state.tab_of(&l("d")), Some(l("d")));
    assert_eq!(state.chat.selection, Some(l("b")));
}

#[test]
fn the_only_new_conversation_cannot_be_closed() {
    let (mut state, _dir) = single();
    state.apply(Action::NewTab);
    let draft = draft_shown(&state);
    assert!(!state.shows_tab_strip());
    state.apply(Action::ClosePane);
    assert_eq!(shown(&state), Some(draft.clone()));
    state.apply(Action::CloseTab(draft.clone()));
    assert_eq!(shown(&state), Some(draft.clone()));
    assert_eq!(state.tab_order(), [draft]);
    assert!(state.tabs.closed.is_empty());
}

#[test]
fn tab_drag_reorders_across_projects() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    pin(&mut state, s("b"));
    pin(&mut state, s("d"));
    state.apply(Action::ReorderTab {
        tab: s("d"),
        target: s("a"),
        after: false,
    });
    assert_eq!(state.tab_order(), [s("d"), s("a"), s("b")]);
    state.apply(Action::ReorderTab {
        tab: s("d"),
        target: s("b"),
        after: true,
    });
    assert_eq!(state.tab_order(), [s("a"), s("b"), s("d")]);
}

#[test]
fn tab_drag_merges_the_whole_split_without_closing_sessions() {
    let (mut state, _dir) = single();
    three(&mut state);
    let source = state.layout_of(&s("a"));
    pin(&mut state, s("d"));
    state.apply(Action::MergeTab {
        tab: s("a"),
        target: s("d"),
        side: Side::Right,
    });
    assert_eq!(state.tab_order(), [s("d")]);
    assert_eq!(state.panes_of(&s("d")), [s("d"), s("a"), s("b"), s("c")]);
    assert_eq!(state.tab_of(&s("b")), Some(s("d")));
    let PaneNode::Split { b, .. } = state.layout_of(&s("d")) else {
        panic!("split")
    };
    assert_eq!(*b, source);
    assert!(state.tabs.closed.is_empty());
}

#[test]
fn tab_drag_refuses_a_merge_that_would_make_panes_too_small() {
    let (mut state, _dir) = single();
    three(&mut state);
    pin(&mut state, s("d"));
    state.tabs.content_size = Some((500., 400.));
    let before = state.tab_order();
    state.apply(Action::MergeTab {
        tab: s("a"),
        target: s("d"),
        side: Side::Right,
    });
    assert_eq!(state.tab_order(), before);
    assert_eq!(state.panes_of(&s("a")), [s("a"), s("b"), s("c")]);
}

#[test]
fn tab_drag_can_place_a_tab_before_a_preview_from_another_project() {
    let (mut state, _dir) = single();
    pin(&mut state, s("a"));
    pin(&mut state, s("d"));
    state.apply(Action::Select(s("b")));
    assert!(state.is_preview(&s("b")));
    state.apply(Action::ReorderTab {
        tab: s("d"),
        target: s("b"),
        after: false,
    });
    assert_eq!(state.tab_order(), [s("a"), s("d"), s("b")]);
}

#[test]
fn new_pane_reports_insufficient_space_without_creating_a_draft() {
    for side in [Side::Right, Side::Bottom] {
        let (mut state, _dir) = single();
        pin(&mut state, s("a"));
        state.main_window_visible = true;
        state.tabs.content_size = Some((400., 300.));
        let drafts = state.chat.drafts.len();
        state.apply(Action::NewPane(side));
        assert_eq!(state.panes_of(&s("a")), [s("a")]);
        assert_eq!(state.chat.drafts.len(), drafts);
        assert!(
            state.toasts.message.is_some(),
            "rejected split must explain why"
        );
        let started = state.toasts.message.as_ref().unwrap().1;
        state.toasts.expire(started, true, &[]);
        assert!(state.toasts.message.is_some());
        state
            .toasts
            .expire(started + super::toasts::LIFETIME, true, &[]);
        assert!(
            state.toasts.message.is_none(),
            "feedback expires without further input"
        );
    }
}

#[test]
fn expired_host_address_restores_as_native_session_or_writable_draft() {
    for native in [None, Some("saved-codex-thread")] {
        let old = "remote:old-host-run:live-0";
        let mut session = row(old, None);
        session.native_id = native.map(str::to_owned);
        let (mut state, dir) = f::listing(vec![session], vec![]);
        pin(&mut state, l(old));
        state.chat.composers.entry(l(old)).or_default().draft = "unsent".into();
        state.save_workspace();
        let mut restored = State::new(
            state.config.clone(),
            dir.path().join("restore.json"),
            false,
            None,
        );
        assert_eq!(restored.chat.selection, Some(l(old)));
        connect_local(&mut restored);
        let selected = restored.chat.selection.as_ref().unwrap();
        match native {
            Some(id) => assert_eq!(selected, &l(id)),
            None => assert!(matches!(selected, Selection::Draft(_))),
        }
        assert_eq!(restored.chat.composers[selected].draft, "unsent");
        assert_eq!(restored.tab_order(), std::slice::from_ref(selected));
    }
}

#[test]
fn restarting_only_desktop_keeps_the_live_session_of_the_running_host() {
    let id = format!("remote:{}:live-0", f::identity().epoch.as_str());
    let (mut state, dir) = f::listing(vec![row(&id, None)], vec![]);
    pin(&mut state, l(&id));
    let mut restored = State::new(
        state.config.clone(),
        dir.path().join("restore.json"),
        false,
        None,
    );
    connect_local(&mut restored);
    assert_eq!(restored.chat.selection, Some(l(&id)));
}

#[test]
fn session_sidebar_fills_an_empty_list_and_keeps_its_project_until_switched() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("alpha");
    let b = dir.path().join("bravo");
    let a = a.to_str().unwrap();
    let b = b.to_str().unwrap();
    let (mut state, _dir) = f::listing(
        vec![
            row("first", Some(a)),
            row("second", Some(b)),
            row("loose", None),
        ],
        vec![f::project(a, "Alpha"), f::project(b, "Bravo")],
    );
    state.apply(Action::Select(l("loose")));
    state.apply(Action::ToggleSessionSidebar);
    assert!(state.session_sidebar_open);
    assert!(state.session_sidebar_project.is_none());
    assert!(state.quick_open.is_none());

    state.apply(Action::Select(l("first")));
    state.apply(Action::Select(l("second")));
    assert_eq!(
        state.session_sidebar_project,
        Some((f::host(), a.to_owned()))
    );
    state.apply(Action::UseSessionProject);
    assert_eq!(
        state.session_sidebar_project,
        Some((f::host(), b.to_owned()))
    );
    state.apply(Action::Select(l("loose")));
    assert_eq!(
        state.session_sidebar_project,
        Some((f::host(), b.to_owned()))
    );
    assert!(state.project_file_tabs().is_empty());
}

#[test]
fn session_sidebar_follows_draft_location_and_can_browse_another_project() {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha");
    let bravo = dir.path().join("bravo");
    let alpha = alpha.to_str().unwrap();
    let bravo = bravo.to_str().unwrap();
    let (mut state, _dir) = f::listing(
        vec![row("a", Some(alpha))],
        vec![f::project(alpha, "Alpha"), f::project(bravo, "Bravo")],
    );
    state.apply(Action::Select(s("a")));
    state.apply(Action::NewTab);
    state.apply(Action::ToggleSessionSidebar);
    let project = |path: &str| Some((f::host(), path.to_owned()));
    assert_eq!(state.session_sidebar_project, project(alpha));

    state.apply(Action::ChooseSidebarProject);
    assert!(state.session_sidebar_open);
    assert!(state.session_sidebar_project.is_none());
    state.apply(Action::BrowseSidebarProject(f::host(), bravo.into()));
    assert_eq!(state.session_sidebar_project, project(bravo));
    assert_eq!(state.session_file_project().unwrap().1.id, alpha);
    assert!(state.project_file_tabs().is_empty());

    state.apply(Action::SetAgentCwd(String::new()));
    assert!(state.session_sidebar_project.is_none());
    state.apply(Action::SetAgentCwd(bravo.into()));
    assert_eq!(state.session_sidebar_project, project(bravo));
}

#[test]
fn project_files_are_local_tabs_that_preserve_the_session_selection() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let project = f::project(path.to_str().unwrap(), "Project files");
    let (mut state, _directory) =
        f::listing(vec![f::summary(&address("a"), "A")], vec![project.clone()]);
    let session = Selection::session(&f::host(), &address("a"));
    state.apply(Action::Select(session.clone()));
    operations(&mut state);
    let open = |host| Action::OpenProjectFiles(host, project.id.clone());

    state.apply(open(HostId::new("another-host").unwrap()));
    assert!(state.project_file_tabs().is_empty());

    state.apply(open(f::host()));
    state.apply(open(f::host()));
    assert_eq!(state.project_file_tabs().len(), 1);
    assert_eq!(state.active_project_files(), Some(path));
    assert_eq!(state.active_tab(), Some(session.clone()));
    assert!(operations(&mut state).into_iter().any(|(_, op)| matches!(
        op,
        meerkat_protocol::view::ClientOperation::SetClientView(None)
    )));

    state.apply(Action::StepTab(1));
    assert_eq!(state.active_project_files(), None);
    assert_eq!(state.active_tab(), Some(session.clone()));
    state.apply(Action::NthTab(9));
    assert_eq!(state.active_project_files(), Some(path));
    state.apply(Action::ClosePane);
    assert!(state.project_file_tabs().is_empty());
    assert_eq!(state.active_project_files(), None);
    state.apply(open(f::host()));
    state.apply(Action::CloseTabsRight(session.clone()));
    assert!(state.project_file_tabs().is_empty());
    assert_eq!(state.active_tab(), Some(session));
}

#[test]
fn file_tabs_use_each_files_path_and_close_independently() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let project = f::project(root.to_str().unwrap(), "Project");
    let (mut state, _config) = f::listing(vec![], vec![project.clone()]);
    let open = |path: &str| Action::OpenProjectFile(root.to_owned(), path.into(), None);
    let first = root.join("a/main.rs");
    let second = root.join("b/main.rs");

    state.apply(Action::OpenProjectFiles(f::host(), project.id));
    state.apply(open("preview.rs"));
    state.apply(open("a/main.rs"));
    assert_eq!(state.project_file_tabs().len(), 1);
    assert!(state.active_project_file_tab().unwrap().preview);
    state.apply(Action::PinTab);
    state.apply(open("b/main.rs"));
    state.apply(open("a/main.rs"));
    let tabs = state.project_file_tabs();
    assert_eq!(
        tabs.iter().map(|tab| tab.path()).collect::<Vec<_>>(),
        [first.as_path(), second.as_path()]
    );
    assert!(!tabs[0].preview);
    assert!(tabs[1].preview);
    assert_eq!(tabs[0].name(), "main.rs");
    assert_eq!(state.active_project_file_tab().unwrap().path(), first);
    state.apply(Action::StepTab(1));
    assert_eq!(state.active_project_file_tab().unwrap().path(), second);
    state.apply(Action::ClosePane);
    assert_eq!(state.active_project_file_tab().unwrap().path(), first);
    assert_eq!(state.project_file_tabs().len(), 1);
}
