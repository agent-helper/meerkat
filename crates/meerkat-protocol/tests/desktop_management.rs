use meerkat_protocol::{v1 as pb, view::*};
use prost::Message;

fn identity() -> HostIdentity {
    HostIdentity {
        host_id: HostId::new("host-1").unwrap(),
        epoch: Epoch::new("epoch-1").unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}
fn failure() -> OperationFailure {
    OperationFailure {
        code: "probe_failed".into(),
        message: "无法运行 CLI".into(),
    }
}
fn runtime() -> ResolvedRuntime {
    ResolvedRuntime {
        executable: "/Host 用户/Agent CLI".into(),
        source: RuntimeSource::Custom,
        version: "agent 1.2.3".into(),
    }
}
fn probe(provider: Provider) -> RuntimeProbe {
    RuntimeProbe {
        provider,
        busy: false,
        result: Some(Ok(runtime())),
    }
}
fn runtime_snapshot() -> RuntimeSnapshot {
    RuntimeSnapshot {
        identity: identity(),
        revision: 17,
        login_env: LoginEnvironmentState::Fallback,
        login_env_error: Some(failure()),
        probes: vec![
            probe(Provider::Codex),
            probe(Provider::Antigravity),
            RuntimeProbe {
                provider: Provider::Claude,
                busy: true,
                result: Some(Err(failure())),
            },
        ],
        host_tools: vec![
            HostToolProbe {
                tool: HostTool::Git,
                busy: false,
                result: Some(Ok(ResolvedHostTool {
                    executable: "/usr/bin/git".into(),
                    version: "git version 2.47.1".into(),
                    auth: HostToolAuthState::NotApplicable,
                    account: String::new(),
                    note: String::new(),
                })),
            },
            HostToolProbe {
                tool: HostTool::Gh,
                busy: false,
                result: Some(Ok(ResolvedHostTool {
                    executable: "/opt/homebrew/bin/gh".into(),
                    version: "gh version 2.65.0".into(),
                    auth: HostToolAuthState::Authenticated,
                    account: "octocat".into(),
                    note: String::new(),
                })),
            },
            HostToolProbe {
                tool: HostTool::Ssh,
                busy: false,
                result: Some(Err(failure())),
            },
        ],
    }
}
#[test]
fn runtime_projection_preserves_host_paths_previous_results_and_environment_fallback() {
    let value = runtime_snapshot();
    let bytes = pb::DesktopRuntimeSnapshot::from(value.clone()).encode_to_vec();
    let decoded =
        RuntimeSnapshot::try_from(pb::DesktopRuntimeSnapshot::decode(bytes.as_slice()).unwrap())
            .unwrap();
    assert_eq!(decoded, value);
    for source in [
        RuntimeSource::Custom,
        RuntimeSource::Cached,
        RuntimeSource::Path,
        RuntimeSource::Installed,
        RuntimeSource::Desktop,
        RuntimeSource::Unknown(97),
    ] {
        let mut value = runtime_snapshot();
        value.probes[0]
            .result
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .source = source;
        assert_eq!(
            RuntimeSnapshot::try_from(pb::DesktopRuntimeSnapshot::from(value.clone())).unwrap(),
            value
        );
    }
}
#[test]
fn unknown_runtime_is_distinct_from_busy_and_failed() {
    for busy in [false, true] {
        let mut value = runtime_snapshot();
        value.probes[0] = RuntimeProbe {
            provider: Provider::Codex,
            busy,
            result: None,
        };
        assert_eq!(
            RuntimeSnapshot::try_from(pb::DesktopRuntimeSnapshot::from(value.clone())).unwrap(),
            value
        );
    }
}
#[test]
fn runtime_snapshot_rejects_duplicate_provider_and_invalid_environment_states() {
    let mut wire = pb::DesktopRuntimeSnapshot::from(runtime_snapshot());
    wire.probes[1] = wire.probes[0].clone();
    assert!(RuntimeSnapshot::try_from(wire).is_err());
    let mut wire = pb::DesktopRuntimeSnapshot::from(runtime_snapshot());
    wire.probes.push(wire.probes[0].clone());
    assert!(RuntimeSnapshot::try_from(wire).is_err());
    for state in [
        pb::DesktopLoginEnvironmentState::Pending,
        pb::DesktopLoginEnvironmentState::Ready,
    ] {
        let mut wire = pb::DesktopRuntimeSnapshot::from(runtime_snapshot());
        wire.login_env = state as i32;
        assert!(RuntimeSnapshot::try_from(wire).is_err());
    }
    let mut wire = pb::DesktopRuntimeSnapshot::from(runtime_snapshot());
    wire.login_env_error = None;
    assert!(RuntimeSnapshot::try_from(wire).is_err());
}
#[test]
fn runtime_result_requires_valid_host_executable_and_preserves_empty_version() {
    let mut value = runtime_snapshot();
    value.probes[0]
        .result
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .version
        .clear();
    assert_eq!(
        RuntimeSnapshot::try_from(pb::DesktopRuntimeSnapshot::from(value.clone())).unwrap(),
        value
    );
    value.probes[0]
        .result
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .executable
        .clear();
    assert!(RuntimeSnapshot::try_from(pb::DesktopRuntimeSnapshot::from(value)).is_err());
}
fn integration(
    state: IntegrationState,
    trusted: Option<bool>,
    error: Option<OperationFailure>,
) -> IntegrationStatus {
    IntegrationStatus {
        provider: Provider::Codex,
        supported: true,
        revision: 4,
        state,
        trusted,
        busy: true,
        error,
        auto_update: None,
        disabled: false,
        last_hook_unix: None,
        recent_hooks: vec![],
        can_test_forwarder: false,
        hook_forwarder: String::new(),
    }
}
#[test]
fn integration_status_preserves_unknown_trust_and_outdated_and_unavailable() {
    for status in [
        integration(IntegrationState::Unknown(0), None, None),
        integration(IntegrationState::Missing, None, None),
        integration(IntegrationState::Installed, None, None),
        integration(IntegrationState::Installed, Some(false), None),
        integration(IntegrationState::Installed, Some(true), None),
        integration(IntegrationState::Outdated, None, None),
        integration(IntegrationState::Unavailable, None, Some(failure())),
    ] {
        let value = IntegrationSnapshot {
            identity: identity(),
            revision: 31,
            statuses: vec![status],
        };
        let bytes = pb::DesktopIntegrationSnapshot::from(value.clone()).encode_to_vec();
        assert_eq!(
            IntegrationSnapshot::try_from(
                pb::DesktopIntegrationSnapshot::decode(bytes.as_slice()).unwrap()
            )
            .unwrap(),
            value
        );
    }
}
#[test]
fn integration_status_rejects_fabricated_trust_or_missing_failure() {
    for status in [
        integration(IntegrationState::Missing, Some(true), None),
        integration(IntegrationState::Unavailable, None, None),
        integration(IntegrationState::Installed, None, Some(failure())),
    ] {
        let value = IntegrationSnapshot {
            identity: identity(),
            revision: 1,
            statuses: vec![status],
        };
        assert!(
            IntegrationSnapshot::try_from(pb::DesktopIntegrationSnapshot::from(value)).is_err()
        );
    }
    let status = integration(IntegrationState::Missing, None, None);
    let value = IntegrationSnapshot {
        identity: identity(),
        revision: 1,
        statuses: vec![status.clone(), status],
    };
    assert!(IntegrationSnapshot::try_from(pb::DesktopIntegrationSnapshot::from(value)).is_err());
}
/// What the Host's own update of a plugin came to travels with its status, whatever the
/// state it left; it says what it updated to, that it did not take, or why it failed.
#[test]
fn integration_status_keeps_the_hosts_own_update_and_rejects_an_empty_one() {
    let failed = OperationFailure {
        code: "integration_update_failed".into(),
        message: "claude plugin install failed".into(),
    };
    for (state, auto_update) in [
        (
            IntegrationState::Installed,
            IntegrationAutoUpdate::Updated {
                version: "0.1.0".into(),
            },
        ),
        (
            IntegrationState::Outdated,
            IntegrationAutoUpdate::StillOutdated,
        ),
        (
            IntegrationState::Outdated,
            IntegrationAutoUpdate::Failed(failed.clone()),
        ),
    ] {
        let status = IntegrationStatus {
            auto_update: Some(auto_update),
            ..integration(state, None, None)
        };
        let bytes = pb::DesktopIntegrationStatus::from(status.clone()).encode_to_vec();
        let decoded = pb::DesktopIntegrationStatus::decode(bytes.as_slice()).unwrap();
        assert_eq!(IntegrationStatus::try_from(decoded).unwrap(), status);
    }
    let wire = |outcome| pb::DesktopIntegrationStatus {
        auto_update: Some(pb::DesktopIntegrationAutoUpdate { outcome }),
        ..pb::DesktopIntegrationStatus::from(integration(IntegrationState::Outdated, None, None))
    };
    use pb::desktop_integration_auto_update::Outcome;
    for outcome in [
        None,
        Some(Outcome::UpdatedTo(" ".into())),
        Some(Outcome::Failed(pb::Failure {
            code: String::new(),
            message: "no code".into(),
        })),
    ] {
        assert!(IntegrationStatus::try_from(wire(outcome)).is_err());
    }
}
#[test]
fn management_writes_require_owner_epoch_and_keep_optimistic_revision() {
    let mut operations = vec![ClientOperation::Runtimes(RuntimeOperation::Detect)];
    for action in [
        IntegrationAction::Install,
        IntegrationAction::Trust,
        IntegrationAction::Remove,
    ] {
        operations.push(ClientOperation::Integrations(
            IntegrationOperation::Change {
                provider: Provider::Claude,
                expected_revision: 29,
                action,
            },
        ));
    }
    for operation in operations {
        assert_eq!(operation.required_role(), DeviceRole::Owner);
        assert!(operation.requires_epoch());
        let request = ClientRequest {
            id: "job-request".into(),
            epoch: Some(Epoch::new("boot-1").unwrap()),
            operation,
        };
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
        let mut wire = pb::DesktopRequest::from(request);
        wire.epoch = None;
        assert!(ClientRequest::try_from(wire).is_err());
    }
}
#[test]
fn management_reads_require_owner_but_not_epoch() {
    for operation in [
        ClientOperation::Runtimes(RuntimeOperation::Read),
        ClientOperation::Runtimes(RuntimeOperation::ReadJob {
            job_id: "detect-1".into(),
        }),
        ClientOperation::Integrations(IntegrationOperation::Read),
        ClientOperation::Integrations(IntegrationOperation::ReadJob {
            job_id: "install-1".into(),
        }),
    ] {
        assert_eq!(operation.required_role(), DeviceRole::Owner);
        assert!(!operation.requires_epoch());
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation,
        };
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}
#[test]
fn integration_write_rejects_unknown_action_and_provider_and_empty_job_id() {
    for (provider, action) in [(0, 1), (1, 0), (1, 99)] {
        let operation = pb::DesktopIntegrationRequest {
            operation: Some(pb::desktop_integration_request::Operation::Change(
                pb::DesktopChangeIntegration {
                    provider,
                    expected_revision: 4,
                    action,
                },
            )),
        };
        assert!(IntegrationOperation::try_from(operation).is_err());
    }
    assert!(
        RuntimeOperation::try_from(pb::DesktopRuntimeRequest {
            operation: Some(pb::desktop_runtime_request::Operation::ReadJob(
                pb::DesktopReadRuntimeJob { job_id: "".into() }
            ))
        })
        .is_err()
    );
}
#[test]
fn runtime_job_cannot_claim_success_with_missing_or_failed_provider() {
    let value = RuntimeDetectionJob {
        identity: identity(),
        id: "detect-1".into(),
        revision: 3,
        state: ManagementJobState::Succeeded,
        outcomes: vec![probe(Provider::Codex), probe(Provider::Claude)],
        error: None,
    };
    assert_eq!(
        RuntimeDetectionJob::try_from(pb::DesktopRuntimeDetectionJob::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopRuntimeDetectionJob::from(value.clone());
    wire.outcomes.pop();
    assert!(RuntimeDetectionJob::try_from(wire).is_err());
    let mut value = value;
    value.outcomes[1].result = Some(Err(failure()));
    assert!(RuntimeDetectionJob::try_from(pb::DesktopRuntimeDetectionJob::from(value)).is_err());
}
#[test]
fn integration_job_preserves_action_result_and_failure_independently() {
    let value = IntegrationJob {
        identity: identity(),
        id: "install-1".into(),
        revision: 6,
        provider: Provider::Codex,
        action: IntegrationAction::Install,
        state: ManagementJobState::Failed,
        result: Some(integration(IntegrationState::Missing, None, None)),
        error: Some(failure()),
    };
    assert_eq!(
        IntegrationJob::try_from(pb::DesktopIntegrationJob::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopIntegrationJob::from(value.clone());
    wire.error = None;
    assert!(IntegrationJob::try_from(wire).is_err());
    let mut wire = pb::DesktopIntegrationJob::from(value);
    wire.result.as_mut().unwrap().provider = pb::Provider::Claude as i32;
    assert!(IntegrationJob::try_from(wire).is_err());
}

#[test]
fn unknown_display_states_never_encode_as_known_success_or_trust() {
    assert_eq!(i32::from(RuntimeSource::Unknown(1)), 0);
    assert_eq!(i32::from(IntegrationState::Unknown(2)), 0);
    assert_eq!(i32::from(LoginEnvironmentState::Unknown(2)), 0);
    for number in [0, -3, 999] {
        assert_eq!(i32::from(RuntimeSource::from(number)), number);
        assert_eq!(i32::from(IntegrationState::from(number)), number);
        assert_eq!(i32::from(LoginEnvironmentState::from(number)), number);
    }
}

#[test]
fn integration_success_requires_finished_matching_status_and_no_job_error() {
    let mut status = integration(IntegrationState::Installed, Some(true), None);
    status.busy = false;
    let value = IntegrationJob {
        identity: identity(),
        id: "install-1".into(),
        revision: 10,
        provider: Provider::Codex,
        action: IntegrationAction::Trust,
        state: ManagementJobState::Succeeded,
        result: Some(status),
        error: None,
    };
    assert_eq!(
        IntegrationJob::try_from(pb::DesktopIntegrationJob::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopIntegrationJob::from(value.clone());
    wire.result = None;
    assert!(IntegrationJob::try_from(wire).is_err());
    let mut wire = pb::DesktopIntegrationJob::from(value.clone());
    wire.result.as_mut().unwrap().busy = true;
    assert!(IntegrationJob::try_from(wire).is_err());
    let mut wire = pb::DesktopIntegrationJob::from(value);
    wire.error = Some(failure().into());
    assert!(IntegrationJob::try_from(wire).is_err());
}

#[test]
fn runtime_job_preserves_partial_failure_and_rejects_false_completion() {
    let value = RuntimeDetectionJob {
        identity: identity(),
        id: "detect-1".into(),
        revision: 3,
        state: ManagementJobState::Failed,
        outcomes: vec![
            probe(Provider::Codex),
            RuntimeProbe {
                provider: Provider::Claude,
                busy: false,
                result: Some(Err(failure())),
            },
        ],
        error: Some(failure()),
    };
    assert_eq!(
        RuntimeDetectionJob::try_from(pb::DesktopRuntimeDetectionJob::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopRuntimeDetectionJob::from(value);
    wire.error = None;
    assert!(RuntimeDetectionJob::try_from(wire).is_err());
    for outcome in [
        RuntimeProbe {
            provider: Provider::Claude,
            busy: true,
            result: Some(Ok(runtime())),
        },
        RuntimeProbe {
            provider: Provider::Claude,
            busy: false,
            result: None,
        },
    ] {
        let value = RuntimeDetectionJob {
            identity: identity(),
            id: "detect-1".into(),
            revision: 4,
            state: ManagementJobState::Succeeded,
            outcomes: vec![probe(Provider::Codex), outcome],
            error: None,
        };
        assert!(
            RuntimeDetectionJob::try_from(pb::DesktopRuntimeDetectionJob::from(value)).is_err()
        );
    }
}

#[test]
fn runtime_and_integration_reads_reject_missing_identity_and_invalid_limits() {
    let mut wire = pb::DesktopRuntimeSnapshot::from(runtime_snapshot());
    wire.identity = None;
    assert!(RuntimeSnapshot::try_from(wire).is_err());
    let mut wire = pb::DesktopRuntimeSnapshot::from(runtime_snapshot());
    if let Some(pb::desktop_runtime_probe::Result::Runtime(runtime)) = &mut wire.probes[0].result {
        runtime.version = "x".repeat(16385);
    }
    assert!(RuntimeSnapshot::try_from(wire).is_err());
    let wire = pb::DesktopIntegrationSnapshot {
        identity: None,
        revision: 0,
        statuses: vec![],
    };
    assert!(IntegrationSnapshot::try_from(wire).is_err());
    for operation in [
        IntegrationOperation::ReadJob { job_id: "".into() },
        IntegrationOperation::ReadJob {
            job_id: "x".repeat(257),
        },
    ] {
        assert!(
            IntegrationOperation::try_from(pb::DesktopIntegrationRequest::from(operation)).is_err()
        );
    }
    assert!(RuntimeOperation::try_from(pb::DesktopRuntimeRequest { operation: None }).is_err());
    assert!(
        IntegrationOperation::try_from(pb::DesktopIntegrationRequest { operation: None }).is_err()
    );
}

#[test]
fn hook_health_round_trips_in_one_provider_list() {
    let mut statuses = vec![];
    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        let mut status = integration(IntegrationState::Missing, None, None);
        status.provider = provider;
        status.last_hook_unix = Some(1730000000);
        status.can_test_forwarder = true;
        status.recent_hooks = vec![(1730000000, "SessionStart".into())];
        status.hook_forwarder = "current".into();
        status.disabled = provider == Provider::Claude;
        statuses.push(status);
    }
    let original = IntegrationSnapshot {
        identity: identity(),
        revision: 5,
        statuses,
    };
    let wire = pb::DesktopIntegrationSnapshot::from(original.clone());
    let decoded = pb::DesktopIntegrationSnapshot::decode(wire.encode_to_vec().as_slice()).unwrap();
    assert_eq!(IntegrationSnapshot::try_from(decoded).unwrap(), original);
    let mut duplicate = wire;
    duplicate.statuses.push(duplicate.statuses[2].clone());
    assert!(IntegrationSnapshot::try_from(duplicate).is_err());
}
