#![cfg(unix)]
use meerkat_host::{
    agent_history,
    runtime::{
        Provider, RuntimeResolver, SearchPaths,
        login_env::{self, Env},
    },
};
use std::{ffi::OsStr, os::unix::fs::PermissionsExt, path::Path, sync::Mutex, time::Duration};

// The installed login environment is process-global and cargo runs tests on parallel threads.
static LOCK: Mutex<()> = Mutex::new(());

fn cli(path: &Path, version: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!("#!/bin/sh\n[ \"$1\" = --version ] || exit 3\necho '{version}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn config_dirs_follow_login_env() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let mut env = Env::new();
    env.insert("CLAUDE_CONFIG_DIR".into(), dir.path().join("claude").into());
    env.insert("CODEX_HOME".into(), dir.path().join("codex").into());
    login_env::install(env);
    assert_eq!(
        agent_history::root(Provider::Claude).unwrap(),
        dir.path().join("claude")
    );
    assert_eq!(
        agent_history::root(Provider::Codex).unwrap(),
        dir.path().join("codex")
    );
}

#[allow(clippy::await_holding_lock)] // the lock serializes the process-global env on purpose
#[tokio::test]
async fn launch_env_is_the_login_env_without_reserved_keys() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join("bin/codex"), "codex-cli 1.0");
    cli(&dir.path().join("bin/claude"), "2.1.0 (Claude Code)");
    let mut env = Env::new();
    env.insert("HTTPS_PROXY".into(), "http://proxy:1".into());
    env.insert("CODEX_HOME".into(), "/elsewhere/codex".into());
    env.insert("CLAUDE_CODE_ENTRYPOINT".into(), "cli".into());
    env.insert("CLAUDE_CONFIG_DIR".into(), "/elsewhere/claude".into());
    env.insert("PATH".into(), "/login/bin".into());
    login_env::install(env);
    let resolver = RuntimeResolver::new(
        SearchPaths {
            path: vec![dir.path().join("bin")],
            ..Default::default()
        },
        Duration::from_secs(3),
    );

    let codex = resolver
        .resolve(Provider::Codex, None)
        .await
        .unwrap()
        .codex_options(dir.path().into(), dir.path().join("codex"))
        .unwrap();
    assert_eq!(
        codex.env.get(OsStr::new("HTTPS_PROXY")).unwrap(),
        "http://proxy:1"
    );
    assert!(!codex.env.contains_key(OsStr::new("CODEX_HOME")));
    assert!(codex.permission.is_none());
    let path = codex.env.get(OsStr::new("PATH")).unwrap();
    assert!(std::env::split_paths(path).any(|p| p == Path::new("/login/bin")));

    let claude = resolver
        .resolve(Provider::Claude, None)
        .await
        .unwrap()
        .claude_options(dir.path().into(), None)
        .unwrap();
    assert_eq!(
        claude.env.get(OsStr::new("HTTPS_PROXY")).unwrap(),
        "http://proxy:1"
    );
    assert!(
        !claude
            .env
            .contains_key(OsStr::new("CLAUDE_CODE_ENTRYPOINT"))
    );
    assert!(!claude.env.contains_key(OsStr::new("CLAUDE_CONFIG_DIR")));
    assert_eq!(claude.config_scope, claude_code_sdk::ConfigScope::User);
}
