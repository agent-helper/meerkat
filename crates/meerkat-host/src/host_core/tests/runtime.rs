use super::fixtures;
use super::*;
use crate::application::ConnectionId;
use crate::runtime::Provider;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, HostSettingsPatch, Provider as WireProvider,
    RuntimeOperation, SessionLocation,
};

/// `c` sets the executable of `provider`'s runtime (`None`: found by itself again), as a
/// client changes the settings.
fn set_path(core: &mut HostCore, c: ConnectionId, provider: WireProvider, path: Option<&str>) {
    let patch = HostSettingsPatch {
        runtime_paths: [(provider, path.map(Into::into))].into(),
        ..Default::default()
    };
    let reply = fixtures::update_settings(core, c, patch);
    assert!(
        matches!(reply, ClientReplyPayload::SettingsUpdate(_)),
        "{reply:?}"
    );
}

/// `c` starts a session of Codex's in `<dir>/project`, listed first, with `text` as request
/// `id`: the reply.
fn create(
    core: &mut HostCore,
    c: ConnectionId,
    dir: &Path,
    id: &str,
    text: &str,
) -> ClientReplyPayload {
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.to_string_lossy().into_owned();
    let listed = fixtures::add_project(core, c, &path);
    assert!(
        matches!(listed, ClientReplyPayload::Projects(_)),
        "{listed:?}"
    );
    let location = SessionLocation::Project(path);
    let create = fixtures::create_operation(WireProvider::Codex, location, text, false);
    fixtures::request(core, c, id, create)
}

#[test]
fn runtime_detection_and_history_wait_for_the_login_environment() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    fixtures::desktop(&mut core);
    assert!(core.take_runtime_detection().is_none());
    core.input(Input::LoginEnvCaptured(Err("timeout".into())));
    assert!(matches!(core.login_env, LoginEnvStatus::Fallback(ref e) if e == "timeout"));
    assert!(core.take_runtime_detection().is_some());
}
/// History listings and a message wait for the login environment: sent while it is pending,
/// a message is taken, and its worker starts once the login environment is known.
#[test]
fn chat_and_history_jobs_wait_for_the_login_environment() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::desktop(&mut core);
    assert!(core.take_login_env_capture());
    assert!(!core.take_login_env_capture());
    let created = create(&mut core, c, dir.path(), "hello", "hello");
    assert!(
        matches!(created, ClientReplyPayload::SessionOpened(_)),
        "{created:?}"
    );
    assert!(core.agent_chat.has_pending_jobs());
    assert!(core.take_agent_chat_jobs().is_empty());
    assert!(core.take_agent_history_jobs().is_empty());
    core.input(Input::LoginEnvCaptured(Ok(())));
    assert_eq!(core.take_agent_chat_jobs().len(), 1);
    assert!(!core.take_agent_history_jobs().is_empty());
}
#[test]
fn live_watch_starts_once_in_the_config_dirs_of_the_login_environment() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.provider_root_override = Some(dir.path().join("agent-home"));
    assert_eq!(core.take_live_watch(), None, "waits for the login env");
    core.input(Input::LoginEnvCaptured(Ok(())));
    let home = dir.path().join("agent-home");
    assert_eq!(core.take_live_watch(), Some((home.clone(), home)));
    assert_eq!(core.take_live_watch(), None);
}
/// A session's worker runs in the config dir of the login environment installed, though
/// its message was sent while that was pending.
#[test]
fn chat_jobs_use_the_config_dir_of_the_login_env_installed_after_sending() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::desktop(&mut core);
    // Sent while pending: the config dir would come from meerkat's own environment.
    core.provider_root_override = Some(dir.path().join("process-env-home"));
    let sent = create(&mut core, c, dir.path(), "pending", "hello");
    assert!(
        matches!(sent, ClientReplyPayload::SessionOpened(_)),
        "{sent:?}"
    );
    // The login environment, once installed, names another one.
    core.provider_root_override = Some(dir.path().join("login-env-home"));
    core.input(Input::LoginEnvCaptured(Ok(())));
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].config, dir.path().join("login-env-home"));
}
#[test]
fn startup_detection_runs_once_and_persists_only_discovered_paths() {
    use crate::runtime::{ResolvedRuntime, RuntimeSource};
    let d = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(d.path());
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().expect("startup detection");
    assert!(core.take_runtime_detection().is_none());
    core.input(Input::RuntimeDetected(
        Provider::Codex,
        generation,
        Ok(ResolvedRuntime {
            provider: Provider::Codex,
            executable: "/auto/codex".into(),
            source: RuntimeSource::Path,
            version: "codex-cli 1.0".into(),
        }),
    ));
    core.input(Input::RuntimeDetectionFinished);
    assert!(core.take_runtime_detection().is_none());
    // Only the path found is kept, not what was found of it.
    let settings = fixtures::saved_settings(&mut core).expect("the path found is saved");
    let saved = serde_json::to_string(&settings).unwrap();
    assert!(!saved.contains("codex-cli 1.0"));
    assert!(settings.runtime_paths.codex.is_none());
    assert!(saved.contains("/auto/codex"));
    let mut restarted = HostCore::new(CoreOptions {
        settings,
        ..fixtures::options(d.path())
    });
    assert!(restarted.runtime_results[0].is_none());
    restarted.input(Input::LoginEnvCaptured(Ok(())));
    let (_, manual, cache) = restarted.take_runtime_detection().unwrap();
    assert!(manual.codex.is_none());
    assert_eq!(cache.codex, Some(PathBuf::from("/auto/codex")));
}
#[test]
fn automatic_failure_clears_cache_but_manual_failure_preserves_it() {
    let d = tempfile::tempdir().unwrap();
    for manual in [false, true] {
        let mut settings = HostSettings::default();
        settings.runtime_cache.codex = Some("/cached/codex".into());
        if manual {
            settings.runtime_paths.codex = Some("/manual/codex".into());
        }
        let mut core = HostCore::new(CoreOptions {
            settings,
            ..fixtures::options(d.path())
        });
        core.input(Input::LoginEnvCaptured(Ok(())));
        let (generation, _, _) = core.take_runtime_detection().unwrap();
        core.input(Input::RuntimeDetected(
            Provider::Codex,
            generation,
            Err("unavailable".into()),
        ));
        assert_eq!(core.settings.runtime_cache.codex.is_some(), manual);
        assert!(core.runtime_results[0].as_ref().unwrap().is_err());
        if !manual {
            let saved = fixtures::saved_settings(&mut core).expect("the cleared cache is saved");
            assert!(saved.runtime_cache.codex.is_none());
        }
    }
}

#[test]
fn path_edits_persist_and_stale_detection_cannot_replace_current_state() {
    let d = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(d.path());
    let c = fixtures::desktop(&mut core);
    set_path(&mut core, c, WireProvider::Codex, Some("/custom/codex"));
    let detect = ClientOperation::Runtimes(RuntimeOperation::Detect);
    let reply = fixtures::request(&mut core, c, "detect", detect);
    assert!(
        matches!(reply, ClientReplyPayload::RuntimeJob(_)),
        "{reply:?}"
    );
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    set_path(&mut core, c, WireProvider::Codex, Some("/new/codex"));
    core.input(Input::RuntimeDetected(
        Provider::Codex,
        generation,
        Err("old failure".into()),
    ));
    assert!(core.runtime_results[0].is_none());
    // Saved as it is changed.
    let saved = HostSettings::load(d.path()).unwrap();
    assert_eq!(
        saved.runtime_paths.codex.unwrap(),
        PathBuf::from("/new/codex")
    );
    set_path(&mut core, c, WireProvider::Codex, None);
    assert!(core.settings.runtime_paths.codex.is_none());
}

/// Moved from the desktop's State tests: a settings file that failed to load is left as it
/// is by what the Host finds by itself.
#[test]
fn discovery_never_overwrites_host_settings_that_failed_loading() {
    use crate::runtime::{ResolvedRuntime, RuntimeSource};
    let d = tempfile::tempdir().unwrap();
    HostSettings::default().save(d.path()).unwrap();
    let db = rusqlite::Connection::open(d.path().join(crate::storage::FILE)).unwrap();
    db.execute("UPDATE host_settings SET settings = 'broken config'", [])
        .unwrap();
    let mut core = HostCore::new(CoreOptions {
        settings_error: Some("load error".into()),
        ..fixtures::options(d.path())
    });
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    core.input(Input::RuntimeDetected(
        Provider::Codex,
        generation,
        Ok(ResolvedRuntime {
            provider: Provider::Codex,
            executable: "/auto/codex".into(),
            source: RuntimeSource::Path,
            version: "codex-cli 1.0".into(),
        }),
    ));
    core.flush();
    let saved: String = db
        .query_row("SELECT settings FROM host_settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(saved, "broken config");
    assert_eq!(core.settings_error.as_deref(), Some("load error"));
}

/// Moved from the desktop's State tests: the user changing a setting on purpose replaces a
/// settings file that failed to load.
#[test]
fn an_explicit_edit_replaces_host_settings_that_failed_loading() {
    let d = tempfile::tempdir().unwrap();
    HostSettings::default().save(d.path()).unwrap();
    let db = rusqlite::Connection::open(d.path().join(crate::storage::FILE)).unwrap();
    db.execute("UPDATE host_settings SET settings = 'broken config'", [])
        .unwrap();
    let mut core = HostCore::new(CoreOptions {
        settings_error: Some("load error".into()),
        ..fixtures::options(d.path())
    });
    let c = fixtures::connect(&mut core);
    set_path(&mut core, c, WireProvider::Codex, Some("/new/codex"));
    assert_eq!(core.settings_error, None);
    match fixtures::request(&mut core, c, "read", ClientOperation::ReadSettings) {
        ClientReplyPayload::Settings(settings) => assert_eq!(settings.error, None),
        other => panic!("not settings: {other:?}"),
    }
    let saved = HostSettings::load(d.path()).unwrap();
    assert!(saved.runtime_paths.codex.is_some());
}

#[test]
fn shutdown_flush_preserves_pending_runtime_settings() {
    let d = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(d.path());
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    core.input(Input::RuntimeDetected(
        Provider::Codex,
        generation,
        Ok(crate::runtime::ResolvedRuntime {
            provider: Provider::Codex,
            executable: "/pending/codex".into(),
            source: crate::runtime::RuntimeSource::Path,
            version: "test".into(),
        }),
    ));
    assert!(core.save_delay().is_some());
    assert_eq!(core.flush_for_shutdown(), Ok(true));
    assert_eq!(
        crate::HostSettings::load(d.path())
            .unwrap()
            .runtime_cache
            .codex
            .as_deref(),
        Some(std::path::Path::new("/pending/codex"))
    );
}

#[cfg(unix)]
#[test]
fn shutdown_flush_failure_is_explicit_and_preserves_runtime_settings_in_memory() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(d.path());
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    core.input(Input::RuntimeDetected(
        Provider::Codex,
        generation,
        Ok(crate::runtime::ResolvedRuntime {
            provider: Provider::Codex,
            executable: "/pending/codex".into(),
            source: crate::runtime::RuntimeSource::Path,
            version: "test".into(),
        }),
    ));
    assert!(core.save_delay().is_some());
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let failed = core.flush_for_shutdown();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(failed.is_err());
    assert!(core.settings_error.is_some());
    assert_eq!(
        core.settings.runtime_cache.codex.as_deref(),
        Some(std::path::Path::new("/pending/codex"))
    );
}
