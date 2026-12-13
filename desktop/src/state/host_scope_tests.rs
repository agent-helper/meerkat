//! The Host the main window shows: one at a time from this computer's on, coming back to
//! the session each showed last, every one at once on request, and the first left when the
//! one shown goes away.
use super::{HostKey, HostScope, Selection, State};
use crate::state::fixtures::{address, summary};
use crate::state::multi_host_tests::{
    connect_local, connect_remote, list_on, local, remote, started,
};
use crate::tray::Action;
use meerkat_protocol::view::{HostId, SessionSummary};

fn row(id: &str, title: &str, updated_ms: i64) -> SessionSummary {
    SessionSummary {
        updated_ms,
        ..summary(&address(id), title)
    }
}

/// Both Hosts connected: this computer lists A (newest) and B, the remote one C (newest)
/// and D.
fn both() -> (State, tempfile::TempDir) {
    let (mut state, directory) = started();
    connect_local(&mut state);
    connect_remote(&mut state);
    list_on(
        &mut state,
        &local(),
        vec![row("a", "A", 2_000), row("b", "B", 1_000)],
        Vec::new(),
    );
    list_on(
        &mut state,
        &remote(),
        vec![row("c", "C", 2_000), row("d", "D", 1_000)],
        Vec::new(),
    );
    (state, directory)
}

fn on(host: &HostId, id: &str) -> Selection {
    Selection::session(host, &address(id))
}

fn studio() -> HostScope {
    HostScope::One(HostKey::Remote(remote()))
}

fn keys(state: &State) -> Vec<HostKey> {
    state
        .scoped_hosts()
        .into_iter()
        .map(|host| host.key)
        .collect()
}

#[test]
fn the_window_starts_on_this_computer_and_lists_it_alone() {
    let (state, _directory) = both();
    assert_eq!(state.host_scope(), HostScope::One(HostKey::Local));
    assert_eq!(keys(&state), [HostKey::Local]);
    assert_eq!(state.used_hosts().len(), 2);
}

#[test]
fn switching_comes_back_to_the_session_each_host_showed_last() {
    let (mut state, _directory) = both();
    state.apply(Action::Select(on(&local(), "b")));
    state.apply(Action::SwitchHost(studio()));
    assert_eq!(state.chat.selection, Some(on(&remote(), "c")));
    assert_eq!(keys(&state), [HostKey::Remote(remote())]);
    state.apply(Action::Select(on(&remote(), "d")));
    state.apply(Action::SwitchHost(HostScope::One(HostKey::Local)));
    assert_eq!(state.chat.selection, Some(on(&local(), "b")));
    state.apply(Action::SwitchHost(studio()));
    assert_eq!(state.chat.selection, Some(on(&remote(), "d")));
}

#[test]
fn all_hosts_keeps_what_is_shown() {
    let (mut state, _directory) = both();
    state.apply(Action::Select(on(&local(), "b")));
    state.apply(Action::SwitchHost(HostScope::All));
    assert_eq!(state.host_scope(), HostScope::All);
    assert_eq!(state.chat.selection, Some(on(&local(), "b")));
    assert_eq!(keys(&state).len(), 2);
}

#[test]
fn opening_another_hosts_session_follows_it() {
    let (mut state, _directory) = both();
    state.apply(Action::Select(on(&remote(), "c")));
    assert_eq!(state.host_scope(), studio());
    state.apply(Action::SwitchHost(HostScope::All));
    state.apply(Action::Select(on(&local(), "a")));
    assert_eq!(state.host_scope(), HostScope::All);
}

#[test]
fn a_host_that_goes_away_gives_its_place_to_the_first() {
    let (mut state, _directory) = both();
    state.apply(Action::SwitchHost(studio()));
    assert_eq!(state.chat.selection, Some(on(&remote(), "c")));
    state.apply(Action::ForgetRemoteHost(remote()));
    assert_eq!(state.host_scope(), HostScope::One(HostKey::Local));
    assert_eq!(state.chat.selection, None);
    state.apply(Action::SwitchHost(HostScope::All));
    assert_eq!(state.host_scope(), HostScope::One(HostKey::Local));
}

#[test]
fn no_host_at_all_is_all_with_nothing_in_it() {
    let (mut state, _directory) = started();
    state.apply(Action::SetUseLocalHost(false));
    state.apply(Action::ForgetRemoteHost(remote()));
    assert!(state.used_hosts().is_empty());
    assert_eq!(state.host_scope(), HostScope::All);
    assert!(state.scoped_hosts().is_empty());
    state.apply(Action::SwitchHost(HostScope::One(HostKey::Local)));
    assert_eq!(state.chat.selection, None);
}

#[test]
fn a_new_conversation_goes_to_the_host_shown() {
    let (mut state, _directory) = started();
    connect_local(&mut state);
    connect_remote(&mut state);
    list_on(&mut state, &local(), vec![row("a", "A", 1)], Vec::new());
    list_on(&mut state, &remote(), Vec::new(), Vec::new());
    state.apply(Action::SwitchHost(studio()));
    assert_eq!(state.chat.selection, None);
    state.apply(Action::NewAgentSession);
    assert_eq!(
        state.shown().map(|shown| shown.host_id.clone()),
        Some(remote())
    );
}

#[test]
fn waiting_counts_sessions_that_need_the_user() {
    let (mut state, _directory) = both();
    let mut asks = row("e", "E", 3);
    asks.state.waiting_approval = true;
    let mut archived = row("f", "F", 3);
    archived.state.waiting_approval = true;
    archived.state.archived = true;
    let mut running = row("g", "G", 3);
    running.state.running = true;
    list_on(
        &mut state,
        &remote(),
        vec![asks, archived, running],
        Vec::new(),
    );
    assert_eq!(state.waiting_on(&remote()), 1);
    assert_eq!(state.waiting_on(&local()), 0);
}
