#![cfg(unix)]
use meerkat_host::runtime::{
    Provider, RuntimeResolver, RuntimeSource, SearchPaths, bundled_executable,
};
use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};
fn cli(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!("#!/bin/sh\n[ \"$1\" = --version ] || exit 3\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}
fn resolver(root: &Path) -> RuntimeResolver {
    RuntimeResolver::new(
        SearchPaths {
            path: vec![root.join("bin")],
            install_dirs: vec![root.join("installed")],
            desktop_candidates: vec![
                (Provider::Codex, root.join("Codex App/codex")),
                (Provider::Claude, root.join("Claude App/claude")),
            ],
        },
        Duration::from_secs(3),
    )
}
#[tokio::test]
async fn standalone_cli_wins_over_the_cache_and_the_cache_over_desktop_apps() {
    let d = tempfile::tempdir().unwrap();
    let r = resolver(d.path());
    let found = |cached: &Path| {
        let r = r.clone();
        let cached = cached.to_path_buf();
        async move {
            let found = r
                .resolve_cached(Provider::Codex, None, Some(&cached))
                .await
                .unwrap();
            (found.executable, found.source, found.version)
        }
    };
    let app = d.path().join("Codex App/codex");
    cli(&app, "echo 'codex-cli 1.0'");
    // A cached app engine gives way to a standalone CLI installed since: PATH first, as
    // in a terminal, then the install folders.
    let installed = d.path().join("installed/codex");
    cli(&installed, "echo 'codex-cli 2.0'");
    assert_eq!(found(&app).await.1, RuntimeSource::Installed);
    let on_path = d.path().join("bin/codex");
    cli(&on_path, "echo 'codex-cli 3.0'");
    assert_eq!(found(&app).await.1, RuntimeSource::Path);

    // A cached standalone CLI that no search folder holds any more comes after those
    // that do, and before the apps; it is checked again each time.
    let cached = d.path().join("cached/codex");
    cli(&cached, "echo 'codex-cli 4.0'");
    assert_eq!(found(&cached).await.0, on_path);
    std::fs::remove_file(&on_path).unwrap();
    std::fs::remove_file(&installed).unwrap();
    assert_eq!(
        found(&cached).await,
        (
            cached.clone(),
            RuntimeSource::Cached,
            "codex-cli 4.0".into()
        )
    );
    for body in ["exit 1", "echo '2.0 (Claude Code)'"] {
        cli(&cached, body);
        assert_eq!(found(&cached).await.1, RuntimeSource::Desktop);
    }
    std::fs::remove_file(&cached).unwrap();
    assert_eq!(found(&cached).await.0, app);
}

#[tokio::test]
async fn manual_path_has_priority_over_cache_and_errors_never_fall_back() {
    let d = tempfile::tempdir().unwrap();
    let cached = d.path().join("cached/codex");
    let manual = d.path().join("manual/codex");
    cli(&cached, "echo 'codex-cli 1.0'");
    cli(&manual, "echo 'codex-cli 2.0'");
    let r = resolver(d.path());
    assert_eq!(
        r.resolve_cached(Provider::Codex, Some(&manual), Some(&cached))
            .await
            .unwrap()
            .source,
        RuntimeSource::Custom
    );
    std::fs::remove_file(&manual).unwrap();
    assert!(
        r.resolve_cached(Provider::Codex, Some(&manual), Some(&cached))
            .await
            .unwrap_err()
            .contains("manual/codex")
    );
}

#[tokio::test]
async fn manual_path_wins_and_invalid_override_never_falls_back() {
    let d = tempfile::tempdir().unwrap();
    cli(&d.path().join("bin/codex"), "echo 'codex-cli 1.0'");
    let manual = d.path().join("Custom Path/my codex");
    cli(&manual, "echo 'codex-cli 2.0'");
    let r = resolver(d.path());
    let found = r.resolve(Provider::Codex, Some(&manual)).await.unwrap();
    assert_eq!(found.executable, manual);
    assert_eq!(found.source, RuntimeSource::Custom);
    assert_eq!(found.version, "codex-cli 2.0");
    assert!(
        r.resolve(Provider::Codex, Some(&d.path().join("missing")))
            .await
            .is_err()
    );
}
#[tokio::test]
async fn discovery_skips_broken_cli_and_finds_each_desktop_engine() {
    let d = tempfile::tempdir().unwrap();
    cli(&d.path().join("bin/codex"), "exit 1");
    cli(&d.path().join("Codex App/codex"), "echo 'codex-cli 1.0'");
    cli(
        &d.path().join("Claude App/claude"),
        "echo '2.0.0 (Claude Code)'",
    );
    let r = resolver(d.path());
    for provider in [Provider::Codex, Provider::Claude] {
        assert_eq!(
            r.resolve(provider, None).await.unwrap().source,
            RuntimeSource::Desktop
        );
    }
    cli(&d.path().join("bin/codex"), "echo 'codex-cli 3.0'");
    assert_eq!(
        r.resolve(Provider::Codex, None).await.unwrap().source,
        RuntimeSource::Path
    );
}
#[test]
fn chosen_desktop_app_resolves_to_its_bundled_cli_anywhere() {
    let d = tempfile::tempdir().unwrap();
    let app = d.path().join("Downloads/ChatGPT.app");
    assert_eq!(bundled_executable(Provider::Codex, &app), None);
    let nested = app.join("Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex");
    cli(&nested, "echo 'codex-cli 1.0'");
    assert_eq!(bundled_executable(Provider::Codex, &app), Some(nested));
    let first = app.join("Contents/Resources/codex-cli/bin/codex");
    cli(&first, "echo 'codex-cli 1.0'");
    assert_eq!(bundled_executable(Provider::Codex, &app), Some(first));
    // Only the provider's own app, and only an app folder by its name.
    assert_eq!(bundled_executable(Provider::Claude, &app), None);
    let renamed = d.path().join("Downloads/ChatGPT copy.app");
    std::fs::rename(&app, &renamed).unwrap();
    assert_eq!(bundled_executable(Provider::Codex, &renamed), None);
}
#[tokio::test]
async fn probes_are_bounded_and_reject_wrong_provider_or_non_executable() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("slow");
    cli(&p, "while :; do :; done");
    let r = RuntimeResolver::new(SearchPaths::default(), Duration::from_millis(300));
    let start = std::time::Instant::now();
    assert!(
        r.resolve(Provider::Codex, Some(&p))
            .await
            .unwrap_err()
            .contains("timed out")
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    cli(&p, "echo '2.0.0 (Claude Code)'");
    assert!(r.resolve(Provider::Codex, Some(&p)).await.is_err());
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(r.resolve(Provider::Claude, Some(&p)).await.is_err());
}
#[tokio::test]
async fn resolved_runtime_builds_provider_options_with_explicit_config_and_dependencies() {
    let d = tempfile::tempdir().unwrap();
    let executable = d.path().join("bin/codex");
    cli(&executable, "echo 'codex-cli 1.0'");
    let found = resolver(d.path())
        .resolve(Provider::Codex, None)
        .await
        .unwrap();
    let options = found
        .codex_options(d.path().into(), d.path().into())
        .unwrap();
    let command = codex_app_server::command::build(&options).unwrap();
    assert_eq!(command.get_program(), executable.as_os_str());
    assert!(
        std::env::split_paths(options.env.get(std::ffi::OsStr::new("PATH")).unwrap())
            .any(|p| p == d.path().join("bin"))
    );
    assert!(
        found
            .claude_options(d.path().into(), Some(d.path().into()))
            .is_err()
    );
}

#[tokio::test]
async fn version_probe_finds_interpreter_beside_cli_without_shell_path() {
    let d = tempfile::tempdir().unwrap();
    let executable = d.path().join("Custom Install/codex");
    let interpreter = d.path().join("Custom Install/meerkat-runtime-test-node");
    cli(&interpreter, "echo 'codex-cli 1.0'");
    std::fs::write(&executable, "#!/usr/bin/env meerkat-runtime-test-node\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The fake interpreter receives the script path followed by --version.
    std::fs::write(
        &interpreter,
        "#!/bin/sh\n[ \"$2\" = --version ] || exit 4\necho 'codex-cli 1.0'\n",
    )
    .unwrap();
    let found = resolver(d.path())
        .resolve(Provider::Codex, Some(&executable))
        .await
        .unwrap();
    assert_eq!(found.version, "codex-cli 1.0");
}

#[tokio::test]
#[ignore = "explicit local installation version probes only; no model requests"]
async fn live_installed_version_probes() {
    let r = RuntimeResolver::default();
    for provider in [Provider::Codex, Provider::Claude] {
        let found = r.resolve(provider, None).await.unwrap();
        println!(
            "{}: {} ({:?}) at {}",
            provider.label(),
            found.version,
            found.source,
            found.executable.display()
        );
    }
    #[cfg(target_os = "macos")]
    {
        let r = RuntimeResolver::new(
            SearchPaths {
                desktop_candidates: SearchPaths::system().desktop_candidates,
                ..Default::default()
            },
            Duration::from_secs(3),
        );
        for provider in [Provider::Codex, Provider::Claude] {
            let found = r.resolve(provider, None).await.unwrap();
            assert_eq!(found.source, RuntimeSource::Desktop);
            println!(
                "{} desktop fallback: {} at {}",
                provider.label(),
                found.version,
                found.executable.display()
            );
        }
    }
}
