#![cfg(all(windows, feature = "test-support"))]
use codex_app_server::{ApprovalDecision, CliOptions, Client, Event, SdkError};
use meerkat_host::runtime::{Provider, RuntimeResolver, SearchPaths};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

fn copy_peer(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::copy(env!("CARGO_BIN_EXE_fake-runtime"), &path).unwrap();
    path
}
#[tokio::test]
async fn desktop_candidates_skip_missing_and_broken_engines() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken.exe");
    std::fs::write(&broken, b"not an executable").unwrap();
    let engine = copy_peer(dir.path(), "codex.exe");
    let resolver = RuntimeResolver::new(
        SearchPaths {
            desktop_candidates: vec![
                (Provider::Codex, dir.path().join("missing.exe")),
                (Provider::Codex, broken),
                (Provider::Codex, engine.clone()),
            ],
            ..Default::default()
        },
        Duration::from_secs(3),
    );
    let found = resolver.resolve(Provider::Codex, None).await.unwrap();
    assert_eq!(found.executable, engine);
    assert_eq!(found.source, meerkat_host::runtime::RuntimeSource::Desktop);
}

#[tokio::test]
#[ignore = "real installed Codex desktop engine; version probe only"]
async fn installed_codex_desktop_without_path() {
    let mut paths = SearchPaths::system();
    paths.path.clear();
    paths.install_dirs.clear();
    let resolver = RuntimeResolver::new(paths, Duration::from_secs(3));
    let found = resolver.resolve(Provider::Codex, None).await.unwrap();
    assert_eq!(found.source, meerkat_host::runtime::RuntimeSource::Desktop);
    println!("{}: {}", found.executable.display(), found.version);
}
fn options(mode: &str) -> (tempfile::TempDir, CliOptions) {
    let dir = tempfile::Builder::new()
        .prefix("Agent 中文 space ")
        .tempdir()
        .unwrap();
    let executable = copy_peer(dir.path(), "codex.exe");
    std::fs::write(dir.path().join("mode"), mode).unwrap();
    let mut options = CliOptions::new(executable, dir.path().into(), dir.path().into());
    options.limits.init_timeout = Duration::from_secs(2);
    options.limits.close_grace = Duration::from_millis(100);
    (dir, options)
}
async fn next(events: &mut codex_app_server::Events) -> Event {
    tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn complete(events: &mut codex_app_server::Events) -> String {
    loop {
        if let Event::Message(value) = next(events).await
            && value["method"] == "turn/completed"
        {
            return value["params"]["turn"]["status"].as_str().unwrap().into();
        }
    }
}
#[tokio::test]
async fn native_codex_handshake_multiple_turns_and_close() {
    let (_dir, options) = options("");
    let (client, mut events) = Client::connect(options).await.unwrap();
    assert_eq!(client.thread_id(), "windows-thread");
    for _ in 0..2 {
        client.send_text("hello 世界".into()).await.unwrap();
        assert_eq!(complete(&mut events).await, "completed");
    }
    let first = client.close().await.unwrap();
    assert_eq!(client.close().await.unwrap(), first);
}
#[tokio::test]
async fn native_codex_approval_and_interrupt() {
    for mode in ["approval", "interrupt"] {
        let (_dir, options) = options(mode);
        let (client, mut events) = Client::connect(options).await.unwrap();
        client.send_text("task".into()).await.unwrap();
        if mode == "approval" {
            let token = loop {
                if let Event::Approval { token, .. } = next(&mut events).await {
                    break token;
                }
            };
            client
                .resolve_approval(token.clone(), ApprovalDecision::Accept)
                .await
                .unwrap();
            assert_eq!(
                client
                    .resolve_approval(token, ApprovalDecision::Accept)
                    .await,
                Err(SdkError::StaleApproval)
            );
            assert_eq!(complete(&mut events).await, "completed");
        } else {
            client.interrupt().await.unwrap();
            assert_eq!(complete(&mut events).await, "interrupted");
        }
        client.close().await.unwrap();
    }
}
#[tokio::test]
async fn native_codex_initialization_timeout_is_bounded() {
    let (_dir, options) = options("init-timeout");
    assert!(matches!(
        Client::connect(options).await,
        Err(SdkError::ControlTimeout)
    ));
}

#[test]
fn codex_rejects_case_variants_of_owned_home_and_shell_shims() {
    let (_dir, mut options) = options("");
    options.env.insert("Codex_Home".into(), "override".into());
    assert!(matches!(
        codex_app_server::command::build(&options),
        Err(SdkError::InvalidOptions)
    ));
    options.env.clear();
    options.executable = options.cwd.join("codex.cmd");
    std::fs::write(&options.executable, "@echo do not execute").unwrap();
    assert!(matches!(
        codex_app_server::command::build(&options),
        Err(SdkError::InvalidOptions)
    ));
}
#[tokio::test]
async fn discovers_and_probes_native_executables_with_unicode_paths() {
    let dir = tempfile::Builder::new()
        .prefix("runtime 中文 space ")
        .tempdir()
        .unwrap();
    let codex = copy_peer(dir.path(), "codex.exe");
    let claude = copy_peer(dir.path(), "claude.exe");
    let resolver = RuntimeResolver::new(
        SearchPaths {
            path: vec![dir.path().into()],
            ..Default::default()
        },
        Duration::from_secs(3),
    );
    for (provider, executable) in [(Provider::Codex, codex), (Provider::Claude, claude)] {
        let found = resolver.resolve(provider, None).await.unwrap();
        assert_eq!(found.executable, executable);
        assert!(
            resolver
                .resolve_cached(provider, None, Some(&found.executable))
                .await
                .is_ok()
        );
    }
    let shim = dir.path().join("codex.cmd");
    std::fs::write(&shim, "@echo should never execute").unwrap();
    assert!(
        resolver
            .resolve(Provider::Codex, Some(&shim))
            .await
            .unwrap_err()
            .contains("native .exe")
    );
}
#[test]
fn windows_environment_lookup_ignores_key_casing() {
    use meerkat_host::runtime::login_env::{self, Env};
    let mut env = Env::new();
    env.insert("Path".into(), "C:\\tools".into());
    env.insert("claudecode".into(), "1".into());
    login_env::install(env);
    assert_eq!(login_env::var_os("PATH").unwrap(), "C:\\tools");
    assert!(
        !login_env::current()
            .keys()
            .any(|key| key.eq_ignore_ascii_case("CLAUDECODE"))
    );
}

#[tokio::test]
async fn version_probe_timeout_cleans_up_descendants_holding_stdout() {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    let dir = tempfile::tempdir().unwrap();
    let peer = copy_peer(dir.path(), "spawn.exe");
    let resolver = RuntimeResolver::new(SearchPaths::default(), Duration::from_millis(500));
    assert!(
        resolver
            .resolve(Provider::Codex, Some(&peer))
            .await
            .unwrap_err()
            .contains("timed out")
    );
    let pid: u32 = std::fs::read_to_string(peer.with_extension("pid"))
        .unwrap()
        .parse()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let alive = unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                false
            } else {
                let mut code = 0;
                let ok = GetExitCodeProcess(handle, &mut code);
                CloseHandle(handle);
                ok != 0 && code == 259
            }
        };
        if !alive {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "probe descendant leaked"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
#[ignore = "explicit read-only installed CLI smoke test; no model requests"]
async fn installed_windows_clis_probe_and_codex_read_only_handshake() {
    let resolver = RuntimeResolver::default();
    for provider in [Provider::Codex, Provider::Claude] {
        let runtime = resolver.resolve(provider, None).await.unwrap();
        println!(
            "{}: {} ({})",
            provider.label(),
            runtime.executable.display(),
            runtime.version
        );
        if provider == Provider::Codex {
            let dir = tempfile::tempdir().unwrap();
            let options = runtime
                .codex_options(dir.path().into(), dir.path().into())
                .unwrap();
            let mut query = codex_app_server::Query::connect(options).await.unwrap();
            let result = query
                .call("thread/list", serde_json::json!({"limit":1}))
                .await
                .unwrap();
            assert!(result["data"].as_array().unwrap().is_empty());
            query.close().await.unwrap();
        } else {
            let dir = tempfile::tempdir().unwrap();
            let mut options = runtime
                .claude_options(dir.path().into(), Some(dir.path().into()))
                .unwrap();
            options.config_scope = claude_code_sdk::ConfigScope::Isolated;
            options.limits.init_timeout = Duration::from_secs(10);
            let (client, _events) = claude_code_sdk::Client::connect(options).await.unwrap();
            client.close().await.unwrap();
        }
    }
}
