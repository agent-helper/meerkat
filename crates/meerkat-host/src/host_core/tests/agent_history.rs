use super::fixtures;
use super::*;
use crate::{
    agent_history::{Job, Listing, Loaded, Session},
    runtime::Provider,
};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, HostSettingsPatch, ObservationOperation,
    Provider as WireProvider, SessionAddress,
};

/// `c` chooses `provider` for new sessions, as its Agent picker saves it.
fn choose_agent(core: &mut HostCore, c: crate::application::ConnectionId, provider: WireProvider) {
    let patch = HostSettingsPatch {
        default_provider: Some(provider),
        ..Default::default()
    };
    let reply = fixtures::update_settings(core, c, patch);
    assert!(
        matches!(reply, ClientReplyPayload::SettingsUpdate(_)),
        "{reply:?}"
    );
}

#[test]
fn agent_selection_persists_and_reset_leaves_legacy_history_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let legacy = dir.path().join("conversations.json");
    std::fs::write(&legacy, "legacy history must not be read or overwritten").unwrap();
    let c = fixtures::desktop(&mut core);
    let listed = Session {
        provider: Provider::Codex,
        id: "native-id".into(),
        title: "Native session".into(),
        cwd: String::new(),
        source: None,
        source_raw: None,
        origin: crate::agent_history::Origin::File(dir.path().join("not-opened.jsonl")),
        updated: std::time::UNIX_EPOCH,
    };
    fixtures::load(&mut core, &[listed]);
    let session = SessionAddress::new(WireProvider::Codex, "native-id").unwrap();
    fixtures::look_at(&mut core, c, Some(session.clone()));
    let refresh = ClientOperation::Observe(ObservationOperation::RefreshHistory);
    let refreshed = fixtures::request(&mut core, c, "refresh", refresh);
    assert!(
        matches!(refreshed, ClientReplyPayload::HistoryJob(_)),
        "{refreshed:?}"
    );
    assert_eq!(
        core.client(c).unwrap().view,
        Some(session),
        "↻ keeps the selection"
    );
    choose_agent(&mut core, c, WireProvider::Claude);
    let saved = HostSettings::load(dir.path()).unwrap();
    assert_eq!(
        saved.chat_agent,
        Provider::Claude,
        "the Agent chosen is saved"
    );
    assert_eq!(
        std::fs::read_to_string(legacy).unwrap(),
        "legacy history must not be read or overwritten"
    );
}

/// Choosing the Agent for new sessions neither lists again nor moves what a client looks at,
/// and looking at a session of the other Agent keeps it. (The session a new draft starts in,
/// and the Agent it uses, are the client's; see
/// `state::client_tests::the_agent_picker_does_not_browse`.)
#[test]
fn choosing_the_agent_for_new_sessions_neither_lists_again_nor_moves_a_view() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let cwd = project.to_string_lossy().into_owned();
    let mut core = fixtures::core(dir.path());
    core.provider_root_override = Some(dir.path().join("agent-home"));
    let c = fixtures::desktop(&mut core);
    let sessions: Vec<_> = [Provider::Claude, Provider::Codex]
        .into_iter()
        .map(|provider| Session {
            provider,
            id: provider.label().into(),
            title: provider.label().into(),
            cwd: cwd.clone(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        })
        .collect();
    fixtures::load(&mut core, &sessions);
    let codex = SessionAddress::new(WireProvider::Codex, "Codex").unwrap();
    fixtures::look_at(&mut core, c, Some(codex.clone()));
    core.agent_history.take_jobs();
    choose_agent(&mut core, c, WireProvider::Claude);
    assert!(core.agent_history.take_jobs().is_empty());
    assert_eq!(core.agent_history.sessions.len(), 2);
    assert_eq!(core.client(c).unwrap().view, Some(codex.clone()));
    let saved = HostSettings::load(dir.path()).unwrap();
    assert_eq!(
        saved.chat_agent,
        Provider::Claude,
        "the Agent chosen is saved"
    );
    // Entering a session does not change the Agent for new sessions.
    fixtures::look_at(&mut core, c, None);
    fixtures::look_at(&mut core, c, Some(codex));
    assert_eq!(core.settings.chat_agent, Provider::Claude);
}

/// Answers a refresh's listings: Codex thread `copy`, imported from Claude Code
/// session `original` when it was last active, and that session.
fn list_an_import(core: &mut HostCore) {
    for job in core.agent_history.take_jobs() {
        let Job::List(provider, generation) = job else {
            panic!("a listing: {job:?}")
        };
        let session = |id: &str| Session {
            provider,
            id: id.into(),
            title: id.into(),
            cwd: "/project".into(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        };
        let listing = match provider {
            Provider::Antigravity => unreachable!("fixture covers the native history providers"),
            Provider::Codex => Listing {
                sessions: vec![session("copy")],
                imports: [(
                    "copy".into(),
                    crate::agent_history::Import {
                        claude_id: "original".into(),
                        at: std::time::UNIX_EPOCH,
                    },
                )]
                .into(),
                ..Default::default()
            },
            Provider::Claude => Listing {
                sessions: vec![session("original")],
                ..Default::default()
            },
        };
        core.input(Input::AgentHistoryLoaded(Loaded::List(
            provider,
            generation,
            Ok(listing),
        )));
    }
}

fn shown(core: &HostCore) -> Vec<(Provider, &str)> {
    let sessions = &core.agent_history.sessions;
    sessions
        .iter()
        .map(|s| (s.provider, s.id.as_str()))
        .collect()
}

/// `c` hides Codex's untouched copies of listed Claude Code sessions, or shows them again.
fn hide_imports(core: &mut HostCore, c: crate::application::ConnectionId, hide: bool) {
    let patch = HostSettingsPatch {
        hide_claude_imports: Some(hide),
        ..Default::default()
    };
    let reply = fixtures::update_settings(core, c, patch);
    assert!(
        matches!(reply, ClientReplyPayload::SettingsUpdate(_)),
        "{reply:?}"
    );
}

#[test]
fn hiding_claude_imports_applies_at_once_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::desktop(&mut core);
    core.schedule_history();
    list_an_import(&mut core);
    assert_eq!(shown(&core).len(), 2, "shown unless asked");

    hide_imports(&mut core, c, true);
    assert_eq!(shown(&core), [(Provider::Claude, "original")]);
    assert!(
        core.agent_history.take_jobs().is_empty(),
        "not listed again"
    );
    let saved = HostSettings::load(dir.path()).unwrap();
    assert!(saved.codex.hide_claude_imports, "the choice is saved");

    // The next start hides them from its first listing.
    let mut core = HostCore::new(CoreOptions {
        settings: saved,
        ..fixtures::options(dir.path())
    });
    let c = fixtures::desktop(&mut core);
    core.schedule_history();
    list_an_import(&mut core);
    assert_eq!(shown(&core), [(Provider::Claude, "original")]);
    hide_imports(&mut core, c, false);
    assert_eq!(shown(&core).len(), 2);
}

/// A listing that stops at the most an Agent lists says so in the history status, whose
/// revision moves with it.
#[test]
fn a_listing_cut_at_its_limit_says_so_in_the_history_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::desktop(&mut core);
    let status = |core: &mut HostCore| {
        let read = ClientOperation::Observe(ObservationOperation::ReadHistoryStatus);
        match fixtures::request(core, c, "status", read) {
            ClientReplyPayload::History(status) => *status,
            other => panic!("not the history status: {other:?}"),
        }
    };
    let before = status(&mut core);
    assert!(!before.truncated);
    core.schedule_history();
    for job in core.agent_history.take_jobs() {
        let Job::List(provider, generation) = job else {
            panic!("a listing: {job:?}")
        };
        let count = match provider {
            Provider::Antigravity => unreachable!("fixture covers the native history providers"),
            Provider::Claude => crate::agent_history::MAX_SESSIONS,
            Provider::Codex => 1,
        };
        let sessions = (0..count)
            .map(|i| Session {
                provider,
                id: format!("s-{i}"),
                title: format!("s-{i}"),
                cwd: "/project".into(),
                source: None,
                source_raw: None,
                origin: crate::agent_history::Origin::AppServer,
                updated: std::time::UNIX_EPOCH,
            })
            .collect();
        let listing = Listing {
            sessions,
            ..Default::default()
        };
        core.input(Input::AgentHistoryLoaded(Loaded::List(
            provider,
            generation,
            Ok(listing),
        )));
    }
    let after = status(&mut core);
    assert!(after.truncated);
    assert_ne!(after.revision, before.revision);
}
