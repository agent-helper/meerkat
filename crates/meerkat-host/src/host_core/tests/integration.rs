use super::fixtures;
use super::*;
use crate::application::ConnectionId;
use crate::runtime::{Provider, ResolvedRuntime, RuntimeSource};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, IntegrationAction, IntegrationOperation,
    ManagementJobState, Provider as WireProvider,
};

/// The provider clients name `agent` by.
fn wire(agent: Agent) -> WireProvider {
    match agent {
        Agent::Claude => WireProvider::Claude,
        Agent::Codex => WireProvider::Codex,
        Agent::Antigravity => WireProvider::Antigravity,
    }
}

/// `c` asks for `action` on `agent`'s plugin, against its status as `c` reads it first: the
/// reply.
fn change(
    core: &mut HostCore,
    c: ConnectionId,
    agent: Agent,
    action: IntegrationAction,
) -> ClientReplyPayload {
    let expected_revision = plugin_status(core, c, wire(agent)).revision;
    let change = ClientOperation::Integrations(IntegrationOperation::Change {
        provider: wire(agent),
        expected_revision,
        action,
    });
    fixtures::request(core, c, "plugin", change)
}

/// `c` asks for `action` on `agent`'s plugin, and the Host starts it.
fn changed(core: &mut HostCore, c: ConnectionId, agent: Agent, action: IntegrationAction) {
    let reply = change(core, c, agent, action);
    assert!(
        matches!(reply, ClientReplyPayload::IntegrationJob(_)),
        "{reply:?}"
    );
}

/// What the plugin change `c` asked last came to, as `c` reads its job: whether it ended,
/// and why it failed if it did. The desktop words its notice from this and the plugin's
/// status (see `app::integration_notice`).
fn outcome(core: &mut HostCore, c: ConnectionId) -> (ManagementJobState, Option<String>) {
    let read = ClientOperation::Integrations(IntegrationOperation::ReadJob {
        job_id: "plugin".into(),
    });
    match fixtures::request(core, c, "job", read) {
        ClientReplyPayload::IntegrationJob(job) => {
            if let Some(error) = &job.error {
                assert_eq!(error.code, "integration_failed");
            }
            (job.state, job.error.map(|error| error.message))
        }
        other => panic!("not a plugin job: {other:?}"),
    }
}

/// A Host whose detection found Claude Code, and whose plugin check came back.
fn checked(dir: &std::path::Path, status: Status) -> HostCore {
    checked_with(dir, status, true)
}

/// As [`checked`], for a Host that updates an outdated plugin by itself or not (`updates`:
/// the user's default instance does, an isolated one does not).
fn checked_with(dir: &std::path::Path, status: Status, updates: bool) -> HostCore {
    let mut core = fixtures::core(dir);
    core.integrations_supported = [true; Agent::ALL.len()];
    core.updates_integrations = updates;
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    core.input(Input::RuntimeDetected(
        Provider::Claude,
        generation,
        Ok(ResolvedRuntime {
            provider: Provider::Claude,
            executable: "/auto/claude".into(),
            source: RuntimeSource::Path,
            version: "2.0".into(),
        }),
    ));
    let jobs = core.take_integration_jobs();
    assert_eq!(jobs.len(), 1, "a found Claude queues one check");
    assert_eq!(
        (jobs[0].agent, jobs[0].task, jobs[0].runtime.as_path()),
        (
            Agent::Claude,
            Task::Check,
            std::path::Path::new("/auto/claude")
        )
    );
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Check,
        status,
        None,
    ));
    core
}

/// A Host whose detection found Codex, and whose plugin check came back.
fn codex_checked(dir: &std::path::Path, status: Status) -> HostCore {
    let mut core = fixtures::core(dir);
    core.integrations_supported = [true; Agent::ALL.len()];
    core.provider_root_override = Some(dir.join("codex-home"));
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    core.input(Input::RuntimeDetected(
        Provider::Codex,
        generation,
        Ok(ResolvedRuntime {
            provider: Provider::Codex,
            executable: "/auto/codex".into(),
            source: RuntimeSource::Path,
            version: "codex-cli 0.163.0".into(),
        }),
    ));
    let jobs = core.take_integration_jobs();
    assert_eq!(jobs.len(), 1, "a found Codex queues one check");
    assert_eq!(
        (jobs[0].agent, jobs[0].task, jobs[0].runtime.as_path()),
        (
            Agent::Codex,
            Task::Check,
            std::path::Path::new("/auto/codex")
        )
    );
    assert_eq!(
        jobs[0].codex_home,
        dir.join("codex-home"),
        "trust is read there"
    );
    core.input(Input::IntegrationDone(
        Agent::Codex,
        Task::Check,
        status,
        None,
    ));
    core
}

#[test]
fn codex_is_missing_and_its_install_ends_untrusted() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = codex_checked(dir.path(), Status::Missing);
    // What the desktop's offer reads (see the desktop's
    // `integration_banner::tests::the_offer_shows_while_the_plugin_is_missing_and_its_agent_found`
    // and `app::tests::codex_row_waits_for_trust_and_keeps_its_notice`).
    assert_eq!(
        core.integrations[Agent::Codex.index()],
        Some(Status::Missing)
    );
    assert!(core.integration_runtime(Agent::Codex).is_some());
    assert!(core.integration_runtime(Agent::Claude).is_none());
    let c = fixtures::connect(&mut core);
    changed(&mut core, c, Agent::Codex, IntegrationAction::Install);
    let jobs = core.take_integration_jobs();
    assert_eq!(
        (jobs.len(), jobs[0].agent, jobs[0].task),
        (1, Agent::Codex, Task::Install)
    );
    let waiting = Status::Installed {
        trusted: Some(false),
    };
    core.input(Input::IntegrationDone(
        Agent::Codex,
        Task::Install,
        waiting.clone(),
        None,
    ));
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Succeeded, None));
    assert_eq!(
        plugin_status(&mut core, c, WireProvider::Codex).trusted,
        Some(false)
    );
    assert_eq!(core.integrations[Agent::Codex.index()], Some(waiting));
}

#[test]
fn outdated_claude_plugin_updates_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let current = checked(dir.path(), Status::Installed { trusted: None });
    assert!(
        current.integration_jobs.is_empty(),
        "a current plugin is left alone"
    );

    let mut core = checked(dir.path(), Status::Outdated);
    let jobs = core.take_integration_jobs();
    assert_eq!(
        (
            jobs.len(),
            jobs[0].agent,
            jobs[0].task,
            jobs[0].runtime.as_path()
        ),
        (
            1,
            Agent::Claude,
            Task::Update,
            std::path::Path::new("/auto/claude")
        )
    );
    assert!(core.integration_busy[Agent::Claude.index()]);
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Update,
        Status::Installed { trusted: None },
        None,
    ));
    assert!(!core.integration_busy[Agent::Claude.index()]);

    // An update that did not take, or failed, waits for the next check.
    for error in [None, Some("denied")] {
        let mut stuck = checked(dir.path(), Status::Outdated);
        stuck.take_integration_jobs();
        stuck.input(Input::IntegrationDone(
            Agent::Claude,
            Task::Update,
            Status::Outdated,
            error.map(str::to_string),
        ));
        assert!(stuck.take_integration_jobs().is_empty());
        assert!(!stuck.integration_busy[Agent::Claude.index()]);
    }
}

#[test]
fn an_isolated_instance_checks_the_plugin_but_never_updates_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = checked_with(dir.path(), Status::Outdated, false);
    assert!(
        core.take_integration_jobs().is_empty(),
        "the Agents' plugin is global: only the default instance updates it"
    );
    assert_eq!(
        core.integrations[Agent::Claude.index()],
        Some(Status::Outdated)
    );
    assert!(!core.integration_busy[Agent::Claude.index()]);
    let c = fixtures::connect(&mut core);
    let status = plugin_status(&mut core, c, WireProvider::Claude);
    assert_eq!(status.auto_update, None);
}

#[test]
fn unsupported_integrations_are_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = HostCore::new(fixtures::options(dir.path()));
    assert_eq!(
        core.integrations_supported,
        [cfg!(any(target_os = "macos", target_os = "linux", windows)); Agent::ALL.len()]
    );
    // Simulate a platform without hook integrations.
    core.integrations_supported = [false; Agent::ALL.len()];
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    for provider in Agent::ALL.map(Agent::provider) {
        core.input(Input::RuntimeDetected(
            provider,
            generation,
            Ok(ResolvedRuntime {
                provider,
                executable: "/auto/agent".into(),
                source: RuntimeSource::Path,
                version: "1.0".into(),
            }),
        ));
    }
    assert!(core.take_integration_jobs().is_empty(), "no plugin check");
    // Nor installed (the desktop offers neither; see
    // `integration_banner::tests::the_offer_shows_while_the_plugin_is_missing_and_its_agent_found`
    // and `app::tests::settings_row_shows_status_and_button`).
    let c = fixtures::connect(&mut core);
    for agent in Agent::ALL {
        let refused = change(&mut core, c, agent, IntegrationAction::Install);
        assert_eq!(fixtures::failure(&refused), "integration_unsupported");
    }
    assert!(core.take_integration_jobs().is_empty(), "no install");
}

#[test]
fn codex_install_and_trust_tells_the_outcome() {
    use ManagementJobState::{Failed, Succeeded};
    let dir = tempfile::tempdir().unwrap();
    let mut core = codex_checked(dir.path(), Status::Missing);
    let trusted = Status::Installed {
        trusted: Some(true),
    };
    let waiting = Status::Installed {
        trusted: Some(false),
    };
    let c = fixtures::connect(&mut core);
    // What the change came to, and whether the hooks are trusted then.
    let done = |core: &mut HostCore, task, status: &Status, error: Option<&str>| {
        core.input(Input::IntegrationDone(
            Agent::Codex,
            task,
            status.clone(),
            error.map(str::to_string),
        ));
        let (state, error) = outcome(core, c);
        let trusted = plugin_status(core, c, WireProvider::Codex).trusted;
        (state, error, trusted)
    };
    let failed = |error: &str| Some(error.to_string());
    let install = |core: &mut HostCore| changed(core, c, Agent::Codex, IntegrationAction::Install);
    // Install and trust: one job, which also trusts.
    install(&mut core);
    assert_eq!(core.take_integration_jobs()[0].task, Task::Install);
    assert_eq!(
        done(&mut core, Task::Install, &trusted, None),
        (Succeeded, None, Some(true))
    );
    // Installed, but the trust did not take: untrusted, and why.
    install(&mut core);
    core.take_integration_jobs();
    assert_eq!(
        done(
            &mut core,
            Task::Install,
            &waiting,
            Some("entries hold settings")
        ),
        (Failed, failed("entries hold settings"), Some(false))
    );
    install(&mut core);
    core.take_integration_jobs();
    assert_eq!(
        done(&mut core, Task::Install, &waiting, None),
        (Succeeded, None, Some(false))
    );
    // Hashes recorded that this Meerkat does not compute: it claims no trust.
    let unknown = Status::Installed { trusted: None };
    install(&mut core);
    core.take_integration_jobs();
    assert_eq!(
        done(&mut core, Task::Install, &unknown, None),
        (Succeeded, None, None)
    );
    // Not installed at all: only why.
    install(&mut core);
    core.take_integration_jobs();
    assert_eq!(
        done(
            &mut core,
            Task::Install,
            &Status::Missing,
            Some("no marketplace")
        ),
        (Failed, failed("no marketplace"), None)
    );

    // Waiting for trust: Trust writes the entries, once at a time.
    changed(&mut core, c, Agent::Codex, IntegrationAction::Trust);
    let again = change(&mut core, c, Agent::Codex, IntegrationAction::Trust);
    assert_eq!(fixtures::failure(&again), "integration_busy");
    let jobs = core.take_integration_jobs();
    assert_eq!(
        (jobs.len(), jobs[0].agent, jobs[0].task),
        (1, Agent::Codex, Task::Trust)
    );
    assert!(core.integration_busy[Agent::Codex.index()]);
    assert_eq!(
        done(&mut core, Task::Trust, &waiting, Some("cannot write")),
        (Failed, failed("cannot write"), Some(false))
    );
    assert!(!core.integration_busy[Agent::Codex.index()]);
    changed(&mut core, c, Agent::Codex, IntegrationAction::Trust);
    core.take_integration_jobs();
    assert_eq!(
        done(&mut core, Task::Trust, &trusted, None),
        (Succeeded, None, Some(true))
    );
    assert_eq!(core.integrations[Agent::Codex.index()], Some(trusted));
}

#[test]
fn install_runs_once_and_tells_the_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = checked(dir.path(), Status::Missing);
    let c = fixtures::connect(&mut core);
    changed(&mut core, c, Agent::Claude, IntegrationAction::Install);
    let again = change(&mut core, c, Agent::Claude, IntegrationAction::Install);
    assert_eq!(fixtures::failure(&again), "integration_busy");
    let jobs = core.take_integration_jobs();
    assert_eq!(jobs.len(), 1, "a running install is not started twice");
    assert_eq!(jobs[0].task, Task::Install);
    assert!(core.integration_busy[Agent::Claude.index()], "running");
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Install,
        Status::Installed { trusted: None },
        None,
    ));
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Succeeded, None));
    assert_eq!(
        core.integrations[0],
        Some(Status::Installed { trusted: None })
    );

    changed(&mut core, c, Agent::Claude, IntegrationAction::Remove);
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Running, None));
    assert_eq!(core.take_integration_jobs()[0].task, Task::Remove);
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Remove,
        Status::Missing,
        None,
    ));
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Succeeded, None));
    assert_eq!(core.integrations[0], Some(Status::Missing));

    changed(&mut core, c, Agent::Claude, IntegrationAction::Install);
    core.take_integration_jobs();
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Install,
        Status::Missing,
        Some("denied".into()),
    ));
    let denied = Some("denied".to_string());
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Failed, denied));
    assert_eq!(core.integrations[0], Some(Status::Missing));
    assert!(!core.integration_busy[0]);
}

#[test]
fn a_check_finishing_during_an_install_changes_neither_busy_nor_the_job() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = checked(dir.path(), Status::Missing);
    let c = fixtures::connect(&mut core);
    changed(&mut core, c, Agent::Claude, IntegrationAction::Install);
    core.take_integration_jobs();
    // "Detect runtimes" ended meanwhile; its check saw the plugin already there.
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Check,
        Status::Installed { trusted: None },
        None,
    ));
    assert!(core.integration_busy[0], "the install is still running");
    assert_eq!(
        outcome(&mut core, c),
        (ManagementJobState::Running, None),
        "and has not finished"
    );
    let again = change(&mut core, c, Agent::Claude, IntegrationAction::Install);
    assert_eq!(fixtures::failure(&again), "integration_busy");
    assert!(core.take_integration_jobs().is_empty());
    assert_eq!(
        core.integrations[0],
        Some(Status::Installed { trusted: None })
    );
}

#[test]
fn a_failed_removal_says_why_and_shows_what_it_left() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = checked(dir.path(), Status::Installed { trusted: None });
    let c = fixtures::connect(&mut core);
    changed(&mut core, c, Agent::Claude, IntegrationAction::Remove);
    core.take_integration_jobs();
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Remove,
        Status::Missing,
        Some("cannot remove marketplace".into()),
    ));
    assert_eq!(core.integrations[0], Some(Status::Missing));
    let why = Some("cannot remove marketplace".to_string());
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Failed, why));
    assert!(!core.integration_busy[0]);

    // A removal that left the plugin enabled: the plugin shows as it is, the removal as done.
    changed(&mut core, c, Agent::Claude, IntegrationAction::Remove);
    core.take_integration_jobs();
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Remove,
        Status::Installed { trusted: None },
        None,
    ));
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Succeeded, None));
    assert_eq!(
        core.integrations[0],
        Some(Status::Installed { trusted: None })
    );
}

/// `provider`'s plugin status as a client reads it.
fn plugin_status(
    core: &mut HostCore,
    a: crate::application::ConnectionId,
    provider: meerkat_protocol::view::Provider,
) -> meerkat_protocol::view::IntegrationStatus {
    use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, IntegrationOperation};
    match super::fixtures::request(
        core,
        a,
        "plugins",
        ClientOperation::Integrations(IntegrationOperation::Read),
    ) {
        ClientReplyPayload::Integrations(snapshot) => snapshot
            .statuses
            .into_iter()
            .find(|status| status.provider == provider)
            .unwrap(),
        other => panic!("not integrations: {other:?}"),
    }
}

/// The Host's own update of an outdated plugin, which no client job reports, is told with
/// the plugin's status by what it came to, until a change of that plugin is asked.
#[test]
fn the_hosts_own_plugin_update_shows_in_its_status_until_a_change_is_asked() {
    use meerkat_protocol::view::{
        ClientOperation, IntegrationAction, IntegrationAutoUpdate as U, IntegrationOperation,
        OperationFailure, Provider as WireProvider,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = checked(dir.path(), Status::Outdated);
    core.take_integration_jobs();
    let a = super::fixtures::connect(&mut core);
    let updating = plugin_status(&mut core, a, WireProvider::Claude);
    assert!(updating.busy);
    assert_eq!(
        updating.auto_update, None,
        "nothing is said before it is done"
    );
    core.input(Input::IntegrationDone(
        Agent::Claude,
        Task::Update,
        Status::Installed { trusted: None },
        None,
    ));
    let updated = plugin_status(&mut core, a, WireProvider::Claude);
    assert_eq!(
        updated.auto_update,
        Some(U::Updated {
            version: crate::integrations::CLAUDE_VERSION.into()
        })
    );
    assert_eq!(
        plugin_status(&mut core, a, WireProvider::Codex).auto_update,
        None,
        "the other plugin's status says nothing"
    );

    // An update that did not take, or failed, says so.
    for (error, told) in [
        (None, U::StillOutdated),
        (
            Some("denied"),
            U::Failed(OperationFailure {
                code: "integration_update_failed".into(),
                message: "denied".into(),
            }),
        ),
    ] {
        let mut stuck = checked(dir.path(), Status::Outdated);
        stuck.take_integration_jobs();
        stuck.input(Input::IntegrationDone(
            Agent::Claude,
            Task::Update,
            Status::Outdated,
            error.map(str::to_string),
        ));
        let b = super::fixtures::connect(&mut stuck);
        assert_eq!(
            plugin_status(&mut stuck, b, WireProvider::Claude).auto_update,
            Some(told)
        );
    }

    // A change asked of the plugin says what it comes to instead, in its job.
    let install = ClientOperation::Integrations(IntegrationOperation::Change {
        provider: WireProvider::Claude,
        expected_revision: updated.revision,
        action: IntegrationAction::Install,
    });
    let asked = super::fixtures::request(&mut core, a, "install", install);
    assert!(super::fixtures::acknowledged(&asked), "{asked:?}");
    assert_eq!(
        plugin_status(&mut core, a, WireProvider::Claude).auto_update,
        None
    );
}

/// The forwarder a check refreshes is the Host's own change too: its failure is told with
/// the plugin's status, and to its watchers, though the plugin's state is unchanged; the
/// end of a change asked meanwhile replaces it.
#[test]
fn a_forwarder_the_check_could_not_refresh_is_told_until_a_change_ends() {
    use meerkat_protocol::view::{
        GlobalResource, IntegrationAutoUpdate as U, OperationFailure, Provider as WireProvider,
        ResourceKey,
    };
    let dir = tempfile::tempdir().unwrap();
    let trusted = Status::Installed {
        trusted: Some(true),
    };
    let mut core = codex_checked(dir.path(), trusted.clone());
    let a = super::fixtures::connect(&mut core);
    let plugins = ResourceKey::Global(GlobalResource::Integrations);
    super::publication::subscribe(&mut core, a, "s", vec![plugins.clone()]);
    core.take_resource_changes();
    core.input(Input::IntegrationDone(
        Agent::Codex,
        Task::Check,
        trusted.clone(),
        Some("couldn't copy meerkat-hook".into()),
    ));
    assert_eq!(
        super::publication::keys(&core.take_resource_changes()),
        std::slice::from_ref(&plugins)
    );
    let failed = U::Failed(OperationFailure {
        code: "forwarder_update_failed".into(),
        message: "couldn't copy meerkat-hook".into(),
    });
    assert_eq!(
        plugin_status(&mut core, a, WireProvider::Codex).auto_update,
        Some(failed.clone())
    );
    // A removal asked; a check fails again while it runs: told until the removal ends.
    changed(&mut core, a, Agent::Codex, IntegrationAction::Remove);
    core.take_integration_jobs();
    assert_eq!(
        plugin_status(&mut core, a, WireProvider::Codex).auto_update,
        None
    );
    core.input(Input::IntegrationDone(
        Agent::Codex,
        Task::Check,
        trusted,
        Some("couldn't copy meerkat-hook".into()),
    ));
    assert_eq!(
        plugin_status(&mut core, a, WireProvider::Codex).auto_update,
        Some(failed)
    );
    core.input(Input::IntegrationDone(
        Agent::Codex,
        Task::Remove,
        Status::Missing,
        None,
    ));
    assert_eq!(
        plugin_status(&mut core, a, WireProvider::Codex).auto_update,
        None
    );
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn antigravity_hook_job_installs_checks_and_removes_in_host_home() {
    let home = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(home.path());
    core.provider_root_override = Some(home.path().to_owned());
    core.input(Input::LoginEnvCaptured(Ok(())));
    let (generation, _, _) = core.take_runtime_detection().unwrap();
    core.input(Input::RuntimeDetected(
        Provider::Antigravity,
        generation,
        Ok(ResolvedRuntime {
            provider: Provider::Antigravity,
            executable: "/auto/agy".into(),
            source: RuntimeSource::Path,
            version: "1.5.22".into(),
        }),
    ));
    let c = fixtures::connect(&mut core);
    let file = home.path().join(".gemini/config/hooks.json");
    for (task, expected) in [
        (Task::Check, false),
        (Task::Install, true),
        (Task::Remove, false),
    ] {
        if task == Task::Remove {
            // A user who uninstalled agy can still remove its global hooks.
            core.runtime_results[2] = None;
        }
        if task != Task::Check {
            changed(
                &mut core,
                c,
                Agent::Antigravity,
                if expected {
                    IntegrationAction::Install
                } else {
                    IntegrationAction::Remove
                },
            );
        }
        let jobs = core.take_integration_jobs();
        assert_eq!(jobs.len(), 1);
        let job = &jobs[0];
        assert_eq!(job.task, task);
        assert_eq!(job.antigravity_hooks.as_ref(), Some(&file));
        let result = job.run(&crate::integrations::Process);
        core.input(Input::HookHealth(
            job.agent,
            crate::integrations::HookHealth::read(&job.user_dir, job.agent),
        ));
        core.input(result);
        let status = plugin_status(&mut core, c, WireProvider::Antigravity);
        assert!(!status.busy);
        assert_eq!(
            status.state,
            if expected {
                meerkat_protocol::view::IntegrationState::Installed
            } else {
                meerkat_protocol::view::IntegrationState::Missing
            }
        );
        if task != Task::Check {
            assert_eq!(status.hook_forwarder, "current");
            assert_eq!(outcome(&mut core, c), (ManagementJobState::Succeeded, None));
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_forwarder_repair_does_not_reinstall_or_trust_the_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = codex_checked(
        dir.path(),
        Status::Installed {
            trusted: Some(false),
        },
    );
    let c = fixtures::connect(&mut core);
    let before = plugin_status(&mut core, c, WireProvider::Codex);
    assert!(before.can_test_forwarder);
    changed(
        &mut core,
        c,
        Agent::Codex,
        IntegrationAction::RepairForwarder,
    );
    let job = core.take_integration_jobs().pop().unwrap();
    assert_eq!(job.task, Task::RepairForwarder);
    let result = job.run(&crate::integrations::Process);
    core.input(Input::HookHealth(
        job.agent,
        crate::integrations::HookHealth::read(&job.user_dir, job.agent),
    ));
    core.input(result);
    assert_eq!(outcome(&mut core, c), (ManagementJobState::Succeeded, None));
    for provider in [
        WireProvider::Codex,
        WireProvider::Claude,
        WireProvider::Antigravity,
    ] {
        assert_eq!(
            plugin_status(&mut core, c, provider).hook_forwarder,
            "current"
        );
    }
    let after = plugin_status(&mut core, c, WireProvider::Codex);
    assert_eq!(after.state, before.state);
    assert_eq!(after.trusted, Some(false));
    assert!(!job.codex_home.join("config.toml").exists());
}
