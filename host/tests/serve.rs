//! `meerkat-host serve` as a process: it holds its instance, serves local IPC only, stops
//! cleanly on SIGINT/SIGTERM within its budget, refuses to run beside another Host or a
//! desktop that runs its own, and leaves files it cannot read as they are.

#![cfg(unix)]

mod support;

use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, ListenerState, RemoteOperation};
use meerkat_service_manager::{InstanceGuard, InstancePaths, InstanceSpec};
use std::time::{Duration, Instant};
use support::{Sandbox, WAIT};

/// The Host's 15 s budget plus the process's own start and exit.
const STOP_WITHIN: Duration = Duration::from_secs(20);

#[test]
fn a_signal_stops_serve_cleanly_and_leaves_nothing_behind() {
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let sandbox = Sandbox::new();
        let served = sandbox.serve();
        let paths = sandbox.paths();
        let rt = support::runtime();
        let client = support::client(&rt, &paths);
        let welcome = client.welcome().unwrap();
        assert_eq!(welcome.identity.service_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(welcome.identity.process_id, Some(served.pid()));
        assert!(welcome.identity.os_name.is_some());
        drop(client);
        // An isolated instance keeps its link beside its own config, never the per-user one.
        let link = sandbox.config.join("link.sock");
        support::wait_for(|| link.exists(), "the instance's link socket");
        let asked = Instant::now();
        served.signal(signal);
        let (status, stderr) = served.wait(STOP_WITHIN);
        assert_eq!(status.code(), Some(0), "signal {signal}: {stderr}");
        assert!(asked.elapsed() < STOP_WITHIN);
        assert!(!paths.endpoint.exists(), "the endpoint is removed");
        assert!(!link.exists(), "the link socket is removed");
        assert_eq!(
            support::processes_in(&sandbox.root),
            Vec::<String>::new(),
            "no process the Host started outlives it"
        );
        // Released: the next run can take the instance.
        assert!(InstanceGuard::acquire(&paths).unwrap().is_some());
    }
}

#[test]
fn the_welcome_names_the_hosts_config_dir() {
    let sandbox = Sandbox::new();
    let _served = sandbox.serve();
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    let welcome = client.welcome().unwrap();
    assert_eq!(
        welcome.identity.config_dir.as_deref(),
        Some(sandbox.config.to_str().unwrap())
    );
}

#[test]
fn serve_listens_locally_only_by_default() {
    let sandbox = Sandbox::new();
    let served = sandbox.serve();
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    let reply = rt
        .block_on(client.request(ClientOperation::Remote(RemoteOperation::ReadStatus)))
        .unwrap();
    match reply.payload {
        ClientReplyPayload::Remote(status) => {
            assert!(!status.enabled);
            assert!(
                status
                    .peer
                    .is_none_or(|peer| peer.state == ListenerState::Off),
                "no network listener"
            );
        }
        other => panic!("{other:?}"),
    }
    drop(client);
    served.signal(libc::SIGTERM);
    assert_eq!(served.wait(STOP_WITHIN).0.code(), Some(0));
}

#[test]
fn serve_refuses_an_instance_another_host_holds() {
    let sandbox = Sandbox::new();
    let paths = sandbox.paths();
    let _held = InstanceGuard::acquire(&paths).unwrap().unwrap();
    let started = Instant::now();
    let output = support::exits(sandbox.command(&[
        "serve",
        "--config-dir",
        sandbox.config.to_str().unwrap(),
        "--no-login-env",
    ]));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{stderr}");
    assert!(stderr.contains("already running"), "{stderr}");
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "it waits about a second for a Host that is stopping"
    );
    assert!(started.elapsed() < WAIT);
}

#[test]
fn files_the_host_cannot_read_are_reported_and_left_as_they_are() {
    let sandbox = Sandbox::new();
    let host_id = sandbox.config.join("host-id");
    // Blank: not an ID, and not one to replace either.
    std::fs::write(&host_id, " \n").unwrap();
    let served = sandbox.serve();
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    let id = client.welcome().unwrap().identity.host_id;
    assert!(
        id.as_str().starts_with("unsaved-"),
        "this run answers with a temporary ID: {}",
        id.as_str()
    );
    drop(client);
    served.signal(libc::SIGTERM);
    let (status, _) = served.wait(STOP_WITHIN);
    assert_eq!(status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&host_id).unwrap(), " \n");
}

#[test]
fn unreadable_settings_are_known_before_the_host_starts_and_kept() {
    let sandbox = Sandbox::new();
    let file = sandbox.config.join("host.sqlite3");
    std::fs::write(&file, "broken").unwrap();
    // Not started: with default settings it would look for the real Agent CLIs.
    let prepared = meerkat_host::host::prepare(meerkat_host_cli::serve::host_options(
        &sandbox.paths(),
        false,
    ));
    let error = prepared.settings_error().expect("reported");
    assert!(error.contains("host.sqlite3"), "{error}");
    drop(prepared);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "broken");
}

#[test]
fn devices_and_pairing_go_through_the_running_host() {
    let sandbox = Sandbox::new();
    let served = sandbox.serve();
    let config = sandbox.config.to_str().unwrap();
    let devices = sandbox
        .command(&["devices", "--config-dir", config])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&devices.stdout);
    assert_eq!(devices.status.code(), Some(0), "{out}");
    assert!(out.contains("No paired devices"), "{out}");
    // Pairing needs remote control on; the CLI never turns it on unasked.
    let pair = sandbox
        .command(&["pair", "--config-dir", config])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&pair.stderr);
    assert_eq!(pair.status.code(), Some(1), "{err}");
    assert!(err.contains("--enable-remote"), "{err}");
    served.signal(libc::SIGTERM);
    assert_eq!(served.wait(STOP_WITHIN).0.code(), Some(0));
}

#[test]
fn management_without_a_running_host_says_so() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .command(&["devices", "--config-dir", sandbox.config.to_str().unwrap()])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{err}");
    assert!(err.contains("not running"), "{err}");
}

/// The default instance of this sandbox's HOME: `--config-dir` names it, as the OS service
/// does. No Host starts in these tests.
fn default_paths(sandbox: &Sandbox) -> InstancePaths {
    std::fs::create_dir_all(sandbox.default_config()).unwrap();
    InstancePaths::resolve_in(
        &InstanceSpec {
            config_dir: sandbox.default_config(),
            is_default: true,
        },
        &sandbox.tmp,
    )
    .unwrap()
}

fn serve_default(sandbox: &Sandbox) -> std::process::Output {
    support::exits(sandbox.command(&[
        "serve",
        "--config-dir",
        sandbox.default_config().to_str().unwrap(),
        "--no-login-env",
    ]))
}

#[test]
fn a_host_running_beside_a_desktop_is_reported_as_another_host() {
    let sandbox = Sandbox::new();
    let paths = default_paths(&sandbox);
    // The desktop and the Host own separate locks.
    let desktop = std::fs::File::create(paths.config_dir.join("instance.lock")).unwrap();
    desktop.try_lock().unwrap();
    let _host = InstanceGuard::acquire(&paths).unwrap().unwrap();
    let output = serve_default(&sandbox);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{stderr}");
    assert!(stderr.contains("already running"), "{stderr}");
    assert!(
        !stderr.contains("quit Meerkat desktop"),
        "a desktop that uses the service is not the one to quit: {stderr}"
    );
}

#[test]
fn a_live_hook_socket_blocks_the_default_instance() {
    let sandbox = Sandbox::new();
    let paths = default_paths(&sandbox);
    let link = paths.config_dir.join("link.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&link).unwrap();
    let output = serve_default(&sandbox);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{stderr}");
    assert!(stderr.contains("already has a listener"), "{stderr}");
    assert!(link.exists(), "the active socket is left alone");
    assert!(
        !paths.endpoint.exists(),
        "nothing listens for clients meanwhile"
    );
}

#[test]
fn a_removed_endpoint_is_listened_on_again() {
    use meerkat_host_cli::serve::{Event, ServeOptions, run};
    let sandbox = Sandbox::new();
    let (events, inbox) = std::sync::mpsc::channel();
    let options = ServeOptions {
        config_dir: Some(sandbox.config.clone()),
        login_env: false,
        endpoint_check: Duration::from_millis(50),
        runtime_base: Some(sandbox.tmp.clone()),
        logging: false,
        provider_root: Some(sandbox.root.join("agents")),
        ..ServeOptions::default()
    };
    let stop = events.clone();
    let serving = std::thread::spawn(move || run(options, events, inbox));
    let paths = sandbox.paths();
    support::wait_for(|| paths.endpoint.exists(), "the Host to listen");
    let rt = support::runtime();
    let before = support::client(&rt, &paths);
    // What macOS does to old files in the temp folder.
    std::fs::remove_file(&paths.endpoint).unwrap();
    support::wait_for(|| paths.endpoint.exists(), "the Host to listen again");
    let after = support::client(&rt, &paths);
    for client in [&before, &after] {
        rt.block_on(client.request(ClientOperation::ReadSettings))
            .expect("served through either socket");
    }
    drop((before, after));
    stop.send(Event::Stop(libc::SIGTERM)).unwrap();
    let report = serving.join().unwrap().unwrap();
    assert_eq!(report.cause, meerkat_host::host::StopCause::Requested);
    assert!(
        !paths.endpoint.exists(),
        "the socket is removed as serving ends"
    );
}

/// The lease a restart or shutdown commits: prepared by an owner on the Host's local IPC.
fn prepared_lease(
    rt: &tokio::runtime::Runtime,
    client: &meerkat_client::Client,
) -> meerkat_protocol::view::LeaseRef {
    use meerkat_protocol::view::MaintenanceOperation;
    let prepare = ClientOperation::Maintenance(MaintenanceOperation::PrepareShutdown {
        cancel_running: false,
    });
    match rt.block_on(client.request(prepare)).unwrap().payload {
        ClientReplyPayload::MaintenanceLease(grant) => grant.lease(),
        other => panic!("no lease: {other:?}"),
    }
}

fn commit_restart(
    rt: &tokio::runtime::Runtime,
    client: &meerkat_client::Client,
    lease: meerkat_protocol::view::LeaseRef,
) -> Result<meerkat_protocol::view::ClientReply, meerkat_client::ClientError> {
    use meerkat_protocol::view::MaintenanceOperation;
    let epoch = lease.epoch.clone();
    let restart = ClientOperation::Maintenance(MaintenanceOperation::CommitRestart(lease));
    rt.block_on(client.request_for(&epoch, restart))
}

#[test]
fn commit_restart_exits_with_status_75_when_supervised() {
    let sandbox = Sandbox::new();
    let served = sandbox.serve_with(&["--supervised"]);
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    let lease = prepared_lease(&rt, &client);
    let reply = commit_restart(&rt, &client, lease).unwrap();
    assert!(matches!(reply.payload, ClientReplyPayload::Acknowledged(_)));
    let (status, stderr) = served.wait(STOP_WITHIN);
    assert_eq!(status.code(), Some(75), "{stderr}");
}

#[test]
fn foreground_serve_refuses_restart() {
    let sandbox = Sandbox::new();
    let mut served = sandbox.serve();
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    let lease = prepared_lease(&rt, &client);
    match commit_restart(&rt, &client, lease) {
        Err(meerkat_client::ClientError::Failed { failure, .. }) => {
            assert_eq!(failure.code, "not_supervised")
        }
        other => panic!("a foreground Host must refuse: {other:?}"),
    }
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        served.running(),
        "the refused restart left the Host running"
    );
    served.signal(libc::SIGTERM);
    assert_eq!(served.wait(STOP_WITHIN).0.code(), Some(0));
}

#[test]
fn only_the_default_instance_updates_agent_plugins_by_itself() {
    use meerkat_host_cli::serve::host_options;
    let sandbox = Sandbox::new();
    assert!(host_options(&default_paths(&sandbox), false).updates_integrations);
    assert!(!host_options(&sandbox.paths(), false).updates_integrations);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_host_reports_antigravity_events_to_clients() {
    use meerkat_protocol::view::{IntegrationOperation, Provider};
    use std::io::Write;
    use std::process::{Command, Stdio};

    let sandbox = Sandbox::new();
    let file = sandbox.home.join("hooks.json");
    let configure = |action| {
        let output = sandbox
            .command(&[
                "hooks",
                "--config-dir",
                sandbox.config.to_str().unwrap(),
                action,
                "--hooks-file",
                file.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    configure("install-antigravity");
    let _served = sandbox.serve();
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    support::wait_for(|| sandbox.config.join("link.sock").exists(), "hook socket");
    let hooks: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let command = hooks["meerkat-link"]["SessionStart"][0]["command"]
        .as_str()
        .unwrap();
    let mut child = Command::new("sh")
        .args(["-c", command])
        .env("HOME", &sandbox.home)
        .env_remove("MEERKAT_LINK_SOCKET")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"conversationId":"isolated","hookEventName":"SessionStart"}"#)
        .unwrap();
    assert!(child.wait().unwrap().success());
    support::wait_for(
        || {
            let reply = rt
                .block_on(client.request(ClientOperation::Integrations(IntegrationOperation::Read)))
                .unwrap();
            let ClientReplyPayload::Integrations(snapshot) = reply.payload else {
                panic!("missing integration snapshot")
            };
            assert_eq!(snapshot.statuses.len(), 3);
            for status in snapshot.statuses {
                assert!(status.supported);
                assert!(!status.can_test_forwarder);
                if status.provider == Provider::Antigravity {
                    if status.recent_hooks.is_empty() {
                        return false;
                    }
                    assert_eq!(status.recent_hooks[0].1, "SessionStart");
                    assert!(status.last_hook_unix.is_some());
                } else {
                    assert!(status.recent_hooks.is_empty());
                }
            }
            true
        },
        "Antigravity hook in the integration snapshot",
    );
    configure("remove-antigravity");
}
