use super::super::{
    HostIdentity, IntegrationAction, OperationFailure, ProtocolError, Provider, validate_text,
};
use super::ManagementJobState;
use crate::v1 as pb;
use std::collections::HashSet;

display_enum!(
    RuntimeSource,
    pb::DesktopRuntimeSource,
    [Custom, Cached, Path, Installed, Desktop]
);
display_enum!(
    LoginEnvironmentState,
    pb::DesktopLoginEnvironmentState,
    [Pending, Ready, Fallback]
);
display_enum!(
    IntegrationState,
    pb::DesktopIntegrationState,
    [Missing, Installed, Outdated, Unavailable]
);
display_enum!(
    HostToolAuthState,
    pb::DesktopHostToolAuthState,
    [NotApplicable, Authenticated, Unauthenticated]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostTool {
    Git,
    Gh,
    Ssh,
}

impl TryFrom<i32> for HostTool {
    type Error = ProtocolError;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::DesktopHostTool::try_from(value) {
            Ok(pb::DesktopHostTool::Git) => Ok(Self::Git),
            Ok(pb::DesktopHostTool::Gh) => Ok(Self::Gh),
            Ok(pb::DesktopHostTool::Ssh) => Ok(Self::Ssh),
            _ => Err(ProtocolError::InvalidField("host_tool")),
        }
    }
}

impl From<HostTool> for pb::DesktopHostTool {
    fn from(value: HostTool) -> Self {
        match value {
            HostTool::Git => Self::Git,
            HostTool::Gh => Self::Gh,
            HostTool::Ssh => Self::Ssh,
        }
    }
}

fn identity(value: Option<pb::HostIdentity>) -> Result<HostIdentity, ProtocolError> {
    value
        .ok_or(ProtocolError::InvalidField("identity"))?
        .try_into()
}
fn unique_providers(providers: impl Iterator<Item = Provider>) -> Result<(), ProtocolError> {
    let mut seen = HashSet::new();
    for provider in providers {
        if !seen.insert(provider) {
            return Err(ProtocolError::InvalidField("duplicate_provider"));
        }
    }
    Ok(())
}
pub(super) fn job_state(state: i32, error: bool) -> Result<ManagementJobState, ProtocolError> {
    let state = ManagementJobState::from(state);
    match state {
        ManagementJobState::Failed | ManagementJobState::Rejected if !error => {
            Err(ProtocolError::InvalidField("job_failure"))
        }
        ManagementJobState::Succeeded
        | ManagementJobState::Queued
        | ManagementJobState::Running
            if error =>
        {
            Err(ProtocolError::InvalidField("job_error"))
        }
        _ => Ok(state),
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRuntime {
    pub executable: String,
    pub source: RuntimeSource,
    pub version: String,
}
impl TryFrom<pb::DesktopResolvedRuntime> for ResolvedRuntime {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopResolvedRuntime) -> Result<Self, Self::Error> {
        validate_text(&value.executable, "runtime_executable", 32768)?;
        if value.version.len() > 16384 {
            return Err(ProtocolError::InvalidField("runtime_version"));
        }
        Ok(Self {
            executable: value.executable,
            source: value.source.into(),
            version: value.version,
        })
    }
}
impl From<ResolvedRuntime> for pb::DesktopResolvedRuntime {
    fn from(value: ResolvedRuntime) -> Self {
        Self {
            executable: value.executable,
            source: value.source.into(),
            version: value.version,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeProbe {
    pub provider: Provider,
    pub busy: bool,
    pub result: Option<Result<ResolvedRuntime, OperationFailure>>,
}
impl TryFrom<pb::DesktopRuntimeProbe> for RuntimeProbe {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopRuntimeProbe) -> Result<Self, Self::Error> {
        use pb::desktop_runtime_probe::Result;
        Ok(Self {
            provider: value.provider.try_into()?,
            busy: value.busy,
            result: value
                .result
                .map(|r| match r {
                    Result::Runtime(runtime) => runtime.try_into().map(Ok),
                    Result::Error(error) => error.try_into().map(Err),
                })
                .transpose()?,
        })
    }
}
impl From<RuntimeProbe> for pb::DesktopRuntimeProbe {
    fn from(value: RuntimeProbe) -> Self {
        use pb::desktop_runtime_probe::Result;
        Self {
            provider: pb::Provider::from(value.provider) as i32,
            busy: value.busy,
            result: value.result.map(|r| match r {
                Ok(runtime) => Result::Runtime(runtime.into()),
                Err(error) => Result::Error(error.into()),
            }),
        }
    }
}
fn probes(values: Vec<pb::DesktopRuntimeProbe>) -> Result<Vec<RuntimeProbe>, ProtocolError> {
    if values.len() > 3 {
        return Err(ProtocolError::InvalidField("provider_limit"));
    }
    let values = values
        .into_iter()
        .map(TryInto::try_into)
        .collect::<Result<Vec<RuntimeProbe>, _>>()?;
    unique_providers(values.iter().map(|v| v.provider))?;
    Ok(values)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedHostTool {
    pub executable: String,
    pub version: String,
    pub auth: HostToolAuthState,
    pub account: String,
    pub note: String,
}
impl TryFrom<pb::DesktopResolvedHostTool> for ResolvedHostTool {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopResolvedHostTool) -> Result<Self, Self::Error> {
        validate_text(&value.executable, "host_tool_executable", 32768)?;
        if value.version.len() > 16384 {
            return Err(ProtocolError::InvalidField("host_tool_version"));
        }
        if value.account.len() > 256 || value.account.chars().any(char::is_control) {
            return Err(ProtocolError::InvalidField("host_tool_account"));
        }
        if value.note.len() > 1024 {
            return Err(ProtocolError::InvalidField("host_tool_note"));
        }
        Ok(Self {
            executable: value.executable,
            version: value.version,
            auth: value.auth.into(),
            account: value.account,
            note: value.note,
        })
    }
}
impl From<ResolvedHostTool> for pb::DesktopResolvedHostTool {
    fn from(value: ResolvedHostTool) -> Self {
        Self {
            executable: value.executable,
            version: value.version,
            auth: value.auth.into(),
            account: value.account,
            note: value.note,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostToolProbe {
    pub tool: HostTool,
    pub busy: bool,
    pub result: Option<Result<ResolvedHostTool, OperationFailure>>,
}
impl TryFrom<pb::DesktopHostToolProbe> for HostToolProbe {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopHostToolProbe) -> Result<Self, Self::Error> {
        use pb::desktop_host_tool_probe::Result;
        Ok(Self {
            tool: value.tool.try_into()?,
            busy: value.busy,
            result: value
                .result
                .map(|r| match r {
                    Result::Resolved(resolved) => resolved.try_into().map(Ok),
                    Result::Error(error) => error.try_into().map(Err),
                })
                .transpose()?,
        })
    }
}
impl From<HostToolProbe> for pb::DesktopHostToolProbe {
    fn from(value: HostToolProbe) -> Self {
        use pb::desktop_host_tool_probe::Result;
        Self {
            tool: pb::DesktopHostTool::from(value.tool) as i32,
            busy: value.busy,
            result: value.result.map(|r| match r {
                Ok(resolved) => Result::Resolved(resolved.into()),
                Err(error) => Result::Error(error.into()),
            }),
        }
    }
}
fn host_tool_probes(
    values: Vec<pb::DesktopHostToolProbe>,
) -> Result<Vec<HostToolProbe>, ProtocolError> {
    if values.len() > 3 {
        return Err(ProtocolError::InvalidField("host_tool_limit"));
    }
    let values = values
        .into_iter()
        .map(TryInto::try_into)
        .collect::<Result<Vec<HostToolProbe>, _>>()?;
    let mut seen = HashSet::new();
    for probe in &values {
        if !seen.insert(probe.tool) {
            return Err(ProtocolError::InvalidField("duplicate_host_tool"));
        }
    }
    Ok(values)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSnapshot {
    pub identity: HostIdentity,
    pub revision: u64,
    pub login_env: LoginEnvironmentState,
    pub login_env_error: Option<OperationFailure>,
    pub probes: Vec<RuntimeProbe>,
    pub host_tools: Vec<HostToolProbe>,
}
impl TryFrom<pb::DesktopRuntimeSnapshot> for RuntimeSnapshot {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopRuntimeSnapshot) -> Result<Self, Self::Error> {
        let login_env = LoginEnvironmentState::from(value.login_env);
        match login_env {
            LoginEnvironmentState::Fallback if value.login_env_error.is_none() => {
                return Err(ProtocolError::InvalidField("login_env_failure"));
            }
            LoginEnvironmentState::Pending | LoginEnvironmentState::Ready
                if value.login_env_error.is_some() =>
            {
                return Err(ProtocolError::InvalidField("login_env_error"));
            }
            _ => {}
        }
        Ok(Self {
            identity: identity(value.identity)?,
            revision: value.revision,
            login_env,
            login_env_error: value.login_env_error.map(TryInto::try_into).transpose()?,
            probes: probes(value.probes)?,
            host_tools: host_tool_probes(value.host_tools)?,
        })
    }
}
impl From<RuntimeSnapshot> for pb::DesktopRuntimeSnapshot {
    fn from(value: RuntimeSnapshot) -> Self {
        Self {
            identity: Some(value.identity.into()),
            revision: value.revision,
            login_env: value.login_env.into(),
            login_env_error: value.login_env_error.map(Into::into),
            probes: value.probes.into_iter().map(Into::into).collect(),
            host_tools: value.host_tools.into_iter().map(Into::into).collect(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDetectionJob {
    pub identity: HostIdentity,
    pub id: String,
    pub revision: u64,
    pub state: ManagementJobState,
    pub outcomes: Vec<RuntimeProbe>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopRuntimeDetectionJob> for RuntimeDetectionJob {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopRuntimeDetectionJob) -> Result<Self, Self::Error> {
        validate_text(&value.id, "job_id", 256)?;
        let state = job_state(value.state, value.error.is_some())?;
        let outcomes = probes(value.outcomes)?;
        if state == ManagementJobState::Succeeded
            && (outcomes.len() != 2
                || outcomes
                    .iter()
                    .any(|p| p.busy || !matches!(p.result, Some(Ok(_)))))
        {
            return Err(ProtocolError::InvalidField("runtime_job_success"));
        }
        Ok(Self {
            identity: identity(value.identity)?,
            id: value.id,
            revision: value.revision,
            state,
            outcomes,
            error: value.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<RuntimeDetectionJob> for pb::DesktopRuntimeDetectionJob {
    fn from(value: RuntimeDetectionJob) -> Self {
        Self {
            identity: Some(value.identity.into()),
            id: value.id,
            revision: value.revision,
            state: value.state.into(),
            outcomes: value.outcomes.into_iter().map(Into::into).collect(),
            error: value.error.map(Into::into),
        }
    }
}
/// What the Host's own last change of a plugin came to (no client job reports it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationAutoUpdate {
    /// Updated to this plugin version.
    Updated { version: String },
    /// The update ran, but the Agent still lists the older plugin.
    StillOutdated,
    /// Codes `integration_update_failed` or `forwarder_update_failed`; English message.
    Failed(OperationFailure),
}
impl TryFrom<pb::DesktopIntegrationAutoUpdate> for IntegrationAutoUpdate {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopIntegrationAutoUpdate) -> Result<Self, Self::Error> {
        use pb::desktop_integration_auto_update::Outcome;
        Ok(
            match value
                .outcome
                .ok_or(ProtocolError::InvalidField("integration_auto_update"))?
            {
                Outcome::UpdatedTo(version) => {
                    validate_text(&version, "integration_version", 256)?;
                    Self::Updated { version }
                }
                Outcome::StillOutdated(pb::DesktopIntegrationStillOutdated {}) => {
                    Self::StillOutdated
                }
                Outcome::Failed(failure) => Self::Failed(failure.try_into()?),
            },
        )
    }
}
impl From<IntegrationAutoUpdate> for pb::DesktopIntegrationAutoUpdate {
    fn from(value: IntegrationAutoUpdate) -> Self {
        use pb::desktop_integration_auto_update::Outcome;
        Self {
            outcome: Some(match value {
                IntegrationAutoUpdate::Updated { version } => Outcome::UpdatedTo(version),
                IntegrationAutoUpdate::StillOutdated => {
                    Outcome::StillOutdated(pb::DesktopIntegrationStillOutdated {})
                }
                IntegrationAutoUpdate::Failed(failure) => Outcome::Failed(failure.into()),
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationStatus {
    pub provider: Provider,
    pub supported: bool,
    pub revision: u64,
    pub state: IntegrationState,
    pub trusted: Option<bool>,
    pub busy: bool,
    pub error: Option<OperationFailure>,
    pub auto_update: Option<IntegrationAutoUpdate>,
    pub last_hook_unix: Option<u64>,
    pub recent_hooks: Vec<(u64, String)>,
    pub can_test_forwarder: bool,
    pub hook_forwarder: String,
    pub disabled: bool,
}
impl TryFrom<pb::DesktopIntegrationStatus> for IntegrationStatus {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopIntegrationStatus) -> Result<Self, Self::Error> {
        if value.recent_hooks.len() > 5
            || value.recent_hooks.iter().any(|r| {
                r.event.is_empty()
                    || r.event.len() > 48
                    || !r.event.bytes().all(|b| b.is_ascii_alphanumeric())
            })
        {
            return Err(ProtocolError::InvalidField("recent_hooks"));
        }
        if value.hook_forwarder.len() > 64
            || (value.disabled && IntegrationState::from(value.state) != IntegrationState::Missing)
        {
            return Err(ProtocolError::InvalidField("hook_health"));
        }
        let state = IntegrationState::from(value.state);
        if value.trusted.is_some() && state != IntegrationState::Installed {
            return Err(ProtocolError::InvalidField("integration_trust"));
        }
        match state {
            IntegrationState::Unavailable if value.error.is_none() => {
                return Err(ProtocolError::InvalidField("integration_unavailable"));
            }
            IntegrationState::Missing
            | IntegrationState::Installed
            | IntegrationState::Outdated
                if value.error.is_some() =>
            {
                return Err(ProtocolError::InvalidField("integration_error"));
            }
            _ => {}
        }
        Ok(Self {
            provider: value.provider.try_into()?,
            supported: value.supported,
            revision: value.revision,
            state,
            trusted: value.trusted,
            busy: value.busy,
            error: value.error.map(TryInto::try_into).transpose()?,
            can_test_forwarder: value.can_test_forwarder,
            last_hook_unix: value.last_hook_unix,
            hook_forwarder: value.hook_forwarder,
            disabled: value.disabled,
            recent_hooks: value
                .recent_hooks
                .into_iter()
                .map(|r| (r.received_unix, r.event))
                .collect(),
            auto_update: value.auto_update.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<IntegrationStatus> for pb::DesktopIntegrationStatus {
    fn from(value: IntegrationStatus) -> Self {
        Self {
            provider: pb::Provider::from(value.provider) as i32,
            supported: value.supported,
            revision: value.revision,
            state: value.state.into(),
            trusted: value.trusted,
            busy: value.busy,
            error: value.error.map(Into::into),
            can_test_forwarder: value.can_test_forwarder,
            last_hook_unix: value.last_hook_unix,
            hook_forwarder: value.hook_forwarder,
            disabled: value.disabled,
            recent_hooks: value
                .recent_hooks
                .into_iter()
                .map(|(received_unix, event)| pb::DesktopHookReceipt {
                    received_unix,
                    event,
                })
                .collect(),
            auto_update: value.auto_update.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationSnapshot {
    pub identity: HostIdentity,
    pub revision: u64,
    pub statuses: Vec<IntegrationStatus>,
}
impl TryFrom<pb::DesktopIntegrationSnapshot> for IntegrationSnapshot {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopIntegrationSnapshot) -> Result<Self, Self::Error> {
        let statuses = value
            .statuses
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<Vec<IntegrationStatus>, _>>()?;
        unique_providers(statuses.iter().map(|s| s.provider))?;
        Ok(Self {
            identity: identity(value.identity)?,
            revision: value.revision,
            statuses,
        })
    }
}
impl From<IntegrationSnapshot> for pb::DesktopIntegrationSnapshot {
    fn from(value: IntegrationSnapshot) -> Self {
        Self {
            identity: Some(value.identity.into()),
            revision: value.revision,
            statuses: value.statuses.into_iter().map(Into::into).collect(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationJob {
    pub identity: HostIdentity,
    pub id: String,
    pub revision: u64,
    pub provider: Provider,
    pub action: IntegrationAction,
    pub state: ManagementJobState,
    pub result: Option<IntegrationStatus>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopIntegrationJob> for IntegrationJob {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopIntegrationJob) -> Result<Self, Self::Error> {
        validate_text(&value.id, "job_id", 256)?;
        let provider = Provider::try_from(value.provider)?;
        let state = job_state(value.state, value.error.is_some())?;
        let result = value.result.map(IntegrationStatus::try_from).transpose()?;
        if result.as_ref().is_some_and(|s| s.provider != provider) {
            return Err(ProtocolError::InvalidField("integration_result_provider"));
        }
        if state == ManagementJobState::Succeeded && result.as_ref().is_none_or(|s| s.busy) {
            return Err(ProtocolError::InvalidField("integration_job_success"));
        }
        Ok(Self {
            identity: identity(value.identity)?,
            id: value.id,
            revision: value.revision,
            provider,
            action: value.action.try_into()?,
            state,
            result,
            error: value.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<IntegrationJob> for pb::DesktopIntegrationJob {
    fn from(value: IntegrationJob) -> Self {
        Self {
            identity: Some(value.identity.into()),
            id: value.id,
            revision: value.revision,
            provider: pb::Provider::from(value.provider) as i32,
            action: pb::DesktopIntegrationAction::from(value.action) as i32,
            state: value.state.into(),
            result: value.result.map(Into::into),
            error: value.error.map(Into::into),
        }
    }
}
