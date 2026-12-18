//! The Settings window over the local Host's protocol client: what it watches, the Host
//! settings and runtimes it changes, fed in as the Host worker's Actions (DTO fixtures).

use super::Asked;
use super::settings::SETTINGS_RESOURCES;
use super::settings_fixtures::*;
use crate::hosts::Refusal;
use crate::tray::Action;
use meerkat_client::ConnectionState;
use meerkat_presentation::language::Language;
use meerkat_protocol::view::{
    ClientOperation, GlobalResource, HostSettingsPatch, Provider, ResourceKey, RuntimeOperation,
    SettingsUpdateOutcome,
};

/// What Settings watch beyond what the conversation window keeps watched of every Host it
/// lists (the plugins and runtimes its install offer reads), which a key both hold stays.
fn settings_keys() -> Vec<ResourceKey> {
    let listing = super::sessions::listing_keys(true);
    SETTINGS_RESOURCES
        .map(ResourceKey::Global)
        .into_iter()
        .filter(|key| !listing.contains(key))
        .collect()
}

fn applied(revision: u64) -> meerkat_protocol::view::ClientReplyPayload {
    meerkat_protocol::view::ClientReplyPayload::SettingsUpdate(Box::new(
        SettingsUpdateOutcome::Applied { revision },
    ))
}

#[test]
fn settings_watch_what_they_show_while_open_as_one_watch() {
    let (mut state, _dir) = connected(Language::English, false);
    assert_eq!(state.take_worker_commands(), []);
    state.apply(Action::Settings);
    let commands = state.take_worker_commands();
    assert_eq!(watches(&commands), [(true, settings_keys())]);
    // Switching tabs or anything else while open asks nothing more.
    state.apply(Action::SetLanguage(Language::Chinese));
    state.apply(Action::Settings);
    assert_eq!(watches(&state.take_worker_commands()), []);
    // Whatever stops showing Settings lets them go.
    state.apply(Action::OpenChat);
    assert_eq!(
        watches(&state.take_worker_commands()),
        [(false, settings_keys())]
    );
    state.apply(Action::Settings);
    state.apply(Action::CloseSettings);
    assert_eq!(
        watches(&state.take_worker_commands()),
        [(true, settings_keys()), (false, settings_keys())]
    );
}

#[test]
fn settings_open_before_the_host_is_reached_watch_once_it_is() {
    let (mut state, _dir) = offline(Language::English, true);
    state.start_hosts(crate::host_setup::LocalHostPolicy::Managed);
    assert_eq!(watches(&state.take_worker_commands()), []);
    state.apply(Action::LocalSetup(
        crate::host_setup::LocalSetupEvent::Connected {
            welcome: welcome(),
            installed: false,
            started: false,
        },
    ));
    let watched = watches(&state.take_worker_commands());
    assert_eq!(watched.last(), Some(&(true, settings_keys())));
}

#[test]
fn a_runtime_path_is_sent_once_the_field_is_left_and_shows_as_typed_until_held() {
    let (mut state, _dir) = connected(Language::English, true);
    state.take_worker_commands();
    state.apply(Action::EditRuntimePath(Provider::Codex, "/a".into()));
    state.apply(Action::EditRuntimePath(Provider::Codex, "/ab".into()));
    assert_eq!(state.runtime_path(Provider::Codex), "/ab");
    assert_eq!(sent(&mut state), [], "nothing while typing");
    state.apply(Action::RuntimePathLeft(Provider::Codex));
    let edit = one(&mut state);
    let patch = HostSettingsPatch {
        runtime_paths: [(Provider::Codex, Some("/ab".into()))].into(),
        ..Default::default()
    };
    assert_eq!(
        edit.operation,
        ClientOperation::UpdateSettings {
            expected_revision: 7,
            patch,
        }
    );
    assert_eq!(edit.basis, Some(epoch()));
    // The Host's answer, then its settings: the field shows them from now on.
    answer(&mut state, edit.ticket, applied(8));
    assert_eq!(state.runtime_path(Provider::Codex), "/ab");
    let mut settings = host_settings();
    settings
        .runtime_paths
        .insert(Provider::Codex, Some("/ab".into()));
    deliver(&mut state, root_key(), root(settings.clone(), 8, None));
    settings
        .runtime_paths
        .insert(Provider::Codex, Some("/elsewhere".into()));
    deliver(&mut state, root_key(), root(settings, 9, None));
    assert_eq!(state.runtime_path(Provider::Codex), "/elsewhere");
    assert_eq!(state.runtime_path(Provider::Claude), "", "automatic");
    // Left unchanged: nothing to send.
    state.apply(Action::EditRuntimePath(
        Provider::Codex,
        "/elsewhere".into(),
    ));
    state.apply(Action::RuntimePathLeft(Provider::Codex));
    assert_eq!(sent(&mut state), []);
}

#[test]
fn a_runtime_path_the_host_refused_stays_as_typed_and_says_why() {
    let (mut state, _dir) = connected(Language::English, true);
    state.take_worker_commands();
    state.apply(Action::EditRuntimePath(Provider::Claude, "".into()));
    state.apply(Action::EditRuntimePath(Provider::Claude, "/c".into()));
    state.apply(Action::RuntimePathLeft(Provider::Claude));
    let edit = one(&mut state);
    fail(&mut state, edit.ticket, "revision_conflict");
    assert_eq!(state.runtime_path(Provider::Claude), "/c");
    let ticket = state.settings_client.path_edits[&Provider::Claude];
    assert!(matches!(
        state.asked(ticket),
        Some(Asked::Failed(failure)) if failure.code == "revision_conflict"
    ));
    // Left again with the newer settings read: sent against their revision.
    deliver(&mut state, root_key(), root(host_settings(), 12, None));
    state.apply(Action::RuntimePathLeft(Provider::Claude));
    assert!(matches!(
        one(&mut state).operation,
        ClientOperation::UpdateSettings {
            expected_revision: 12,
            ..
        }
    ));
}

#[test]
fn a_picked_runtime_is_saved_then_detected() {
    let (mut state, _dir) = connected(Language::English, true);
    state.take_worker_commands();
    state.apply(Action::ChooseRuntimePath(Provider::Codex, "/picked".into()));
    let edit = one(&mut state);
    assert!(matches!(
        edit.operation,
        ClientOperation::UpdateSettings { .. }
    ));
    assert!(state.detecting_runtimes(), "detection waits for the edit");
    answer(&mut state, edit.ticket, applied(8));
    let detect = one(&mut state);
    assert_eq!(
        detect.operation,
        ClientOperation::Runtimes(RuntimeOperation::Detect)
    );
    assert_eq!(detect.basis, Some(epoch()));
    // A pick the Host refused detects nothing.
    state.apply(Action::ChooseRuntimePath(Provider::Codex, "/other".into()));
    let edit = one(&mut state);
    fail(&mut state, edit.ticket, "settings_save_failed");
    assert_eq!(sent(&mut state), []);
}

#[test]
fn detecting_shows_until_answered_and_while_the_host_detects() {
    let (mut state, _dir) = connected(Language::English, true);
    state.take_worker_commands();
    assert!(!state.detecting_runtimes());
    state.apply(Action::DetectRuntimes);
    let detect = one(&mut state);
    assert!(state.detecting_runtimes());
    answer(&mut state, detect.ticket, acknowledged(1));
    assert!(!state.detecting_runtimes());
    deliver(
        &mut state,
        global(GlobalResource::Runtimes),
        runtimes(vec![probe(Provider::Codex, true, None)]),
    );
    assert!(state.detecting_runtimes(), "the Host says it detects");
    let probe = state.runtime_probe(Provider::Codex).unwrap();
    assert!(probe.busy);
}

#[test]
fn hiding_claude_imports_shows_as_asked_until_the_host_settings_say() {
    let (mut state, _dir) = connected(Language::English, true);
    state.take_worker_commands();
    state.apply(Action::SetHideClaudeImports(true));
    let change = one(&mut state);
    assert_eq!(
        change.operation,
        ClientOperation::UpdateSettings {
            expected_revision: 7,
            patch: HostSettingsPatch {
                hide_claude_imports: Some(true),
                ..Default::default()
            },
        }
    );
    assert!(state.hides_claude_imports());
    answer(&mut state, change.ticket, applied(8));
    assert!(
        state.hides_claude_imports(),
        "until the settings are re-read"
    );
    let mut settings = host_settings();
    settings.hide_claude_imports = true;
    deliver(&mut state, root_key(), root(settings, 8, None));
    assert!(state.hides_claude_imports());
    assert_eq!(state.settings_client.hide_imports, None);
    // A change that failed shows the Host's settings again.
    state.apply(Action::SetHideClaudeImports(false));
    let change = one(&mut state);
    fail(&mut state, change.ticket, "revision_conflict");
    assert!(state.hides_claude_imports());
}

#[test]
fn offline_nothing_is_sent_and_a_lost_answer_stays_unknown() {
    let (mut state, _dir) = connected(Language::English, true);
    state.take_worker_commands();
    state.apply(Action::DetectRuntimes);
    let detect = one(&mut state);
    lose(&mut state, detect.ticket);
    assert!(matches!(state.asked(detect.ticket), Some(Asked::Unknown)));
    assert_eq!(sent(&mut state), [], "not sent again");
    disconnect(&mut state);
    assert!(!state.settings_online());
    state.apply(Action::DetectRuntimes);
    state.apply(Action::SetHideClaudeImports(true));
    state.apply(Action::EditRuntimePath(Provider::Codex, "/x".into()));
    state.apply(Action::RuntimePathLeft(Provider::Codex));
    assert_eq!(sent(&mut state), []);
    assert_eq!(
        state.hosts.refused,
        Some(Refusal::Offline(ConnectionState::Reconnecting))
    );
    assert_eq!(
        state.runtime_path(Provider::Codex),
        "/x",
        "kept to send later"
    );
}

#[test]
fn host_settings_that_cannot_be_read_open_settings_once() {
    let (mut state, _dir) = offline(Language::English, false);
    state.start_hosts(crate::host_setup::LocalHostPolicy::Managed);
    state.apply(Action::LocalSetup(
        crate::host_setup::LocalSetupEvent::Connected {
            welcome: welcome(),
            installed: false,
            started: false,
        },
    ));
    assert!(!state.settings_open);
    deliver(
        &mut state,
        root_key(),
        root(host_settings(), 1, Some("bad json")),
    );
    assert!(state.settings_open);
    state.apply(Action::CloseSettings);
    deliver(
        &mut state,
        root_key(),
        root(host_settings(), 2, Some("bad json")),
    );
    assert!(!state.settings_open, "once");
    // Read fine the first time: Settings stay as they are.
    let (mut state, _dir) = connected(Language::English, false);
    deliver(
        &mut state,
        root_key(),
        root(host_settings(), 8, Some("later")),
    );
    assert!(!state.settings_open);
}

#[test]
fn trusted_folders_use_local_catalog_only_on_the_local_host_page() {
    use super::{HostKey, SettingsPage};
    use meerkat_protocol::view::{ProjectOperation, WorkspaceOperation};
    use meerkat_service_manager::trusted_directories;

    let (mut state, dir) = remote_shown(Language::English);
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let path = trusted_directories::add(dir.path(), &project).unwrap();

    state.apply(Action::OpenSettingsPage(SettingsPage::Host(HostKey::Local)));
    assert_eq!(state.settings_client.local_roots, [path]);
    assert!(state.settings_client.remote_roots.is_none());
    assert!(sent(&mut state).iter().all(|request| !matches!(
        request.operation,
        ClientOperation::Projects(ProjectOperation::Workspace(_))
    )));

    state.apply(Action::OpenSettingsPage(SettingsPage::Host(
        HostKey::Remote(remote_host_id()),
    )));
    let (host, _) = state.settings_client.remote_roots.as_ref().unwrap();
    assert_eq!(host, &remote_host_id());
    assert!(sent(&mut state).iter().any(|request| matches!(
        request.operation,
        ClientOperation::Projects(ProjectOperation::Workspace(WorkspaceOperation::Roots))
    )));

    trusted_directories::remove(dir.path(), &project).unwrap();
    state.apply(Action::OpenSettingsPage(SettingsPage::Host(HostKey::Local)));
    assert!(state.settings_client.local_roots.is_empty());
}

#[test]
fn settings_host_menu_tracks_one_expanded_host_independently_of_the_open_page() {
    use super::{HostKey, HostTab, SettingsPage};

    let (mut state, _dir) = remote_shown(Language::English);
    let remote = HostKey::Remote(remote_host_id());
    assert_eq!(state.expanded_settings_host, Some(HostKey::Local));

    state.apply(Action::ToggleSettingsHost(remote.clone()));
    assert_eq!(state.settings_page(), SettingsPage::Host(remote.clone()));
    assert_eq!(state.host_tab(), HostTab::Overview);
    assert_eq!(state.expanded_settings_host, Some(remote.clone()));

    state.apply(Action::OpenHostSection(remote.clone(), HostTab::Usage));
    state.apply(Action::ToggleSettingsHost(remote.clone()));
    assert_eq!(state.expanded_settings_host, None);
    assert_eq!(state.host_tab(), HostTab::Usage);
    assert!(state.usage_open);
    state.apply(Action::ToggleSettingsHost(remote.clone()));
    assert_eq!(state.host_tab(), HostTab::Usage);

    state.apply(Action::OpenSettingsPage(SettingsPage::Notifications));
    assert_eq!(state.expanded_settings_host, Some(remote));
    state.apply(Action::OpenHostSection(HostKey::Local, HostTab::Remote));
    assert_eq!(state.settings_page(), SettingsPage::Host(HostKey::Local));
    assert_eq!(state.expanded_settings_host, Some(HostKey::Local));
    assert_eq!(state.host_tab(), HostTab::Remote);
    assert!(state.settings_host_id().is_none());
    assert!(!state.usage_open);
}

#[test]
fn account_settings_page_requires_configured_cloud_origin() {
    use super::SettingsPage;

    let (mut state, _dir) = remote_shown(Language::English);
    state.apply(Action::OpenSettingsPage(SettingsPage::Account));
    let expected = if crate::cloud_account::configured_origin().is_some() {
        SettingsPage::Account
    } else {
        SettingsPage::General
    };
    assert_eq!(state.settings_page(), expected);
}

#[test]
fn antigravity_hook_actions_use_the_selected_hosts_status_revision() {
    use meerkat_protocol::view::{IntegrationAction, IntegrationOperation, IntegrationState};
    for action in [IntegrationAction::Install, IntegrationAction::Remove] {
        let (mut state, _dir) = connected(Language::English, true);
        let provider = Provider::Antigravity;
        let mut status = plugin(
            provider,
            if action == IntegrationAction::Install {
                IntegrationState::Missing
            } else {
                IntegrationState::Installed
            },
            None,
            42,
        );
        status.hook_forwarder = "missing".into();
        deliver(
            &mut state,
            global(GlobalResource::Integrations),
            integrations(vec![status]),
        );
        let (summary, problem) = crate::host_settings_model::hook_details(
            state.integration_status(provider).unwrap(),
            state.locale(),
        );
        assert!(
            problem && summary.contains("Forwarder missing") && summary.contains("No reports yet")
        );
        state.take_worker_commands();
        state.apply(Action::ChangeIntegration(provider, action));
        assert_eq!(
            one(&mut state).operation,
            ClientOperation::Integrations(IntegrationOperation::Change {
                provider,
                expected_revision: 42,
                action
            })
        );
        assert!(state.integration_busy(provider));
    }
}
