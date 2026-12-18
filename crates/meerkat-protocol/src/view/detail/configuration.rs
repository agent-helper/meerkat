use super::super::{
    HostIdentity, OperationFailure, ProtocolError, Provider, SessionAddress, validate_text,
};
use crate::v1 as pb;

display_enum!(
    PermissionValue,
    pb::PermissionId,
    [
        Default,
        AcceptEdits,
        Plan,
        Auto,
        Ask,
        AutoReview,
        FullAccess,
        Config
    ]
);
display_enum!(ConfigurationApplies, pb::Applies, [Now, NextTurn]);
display_enum!(
    ModelDiscoveryState,
    pb::ModelDiscoveryState,
    [Loading, Ready, Failed]
);

/// Write-side permissions are closed: unknown/unspecified must never become a grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionSelection {
    Default,
    AcceptEdits,
    Plan,
    Auto,
    Ask,
    AutoReview,
    FullAccess,
    Config,
}
impl TryFrom<i32> for PermissionSelection {
    type Error = ProtocolError;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::PermissionId::try_from(value) {
            Ok(pb::PermissionId::Default) => Ok(Self::Default),
            Ok(pb::PermissionId::AcceptEdits) => Ok(Self::AcceptEdits),
            Ok(pb::PermissionId::Plan) => Ok(Self::Plan),
            Ok(pb::PermissionId::Auto) => Ok(Self::Auto),
            Ok(pb::PermissionId::Ask) => Ok(Self::Ask),
            Ok(pb::PermissionId::AutoReview) => Ok(Self::AutoReview),
            Ok(pb::PermissionId::FullAccess) => Ok(Self::FullAccess),
            Ok(pb::PermissionId::Config) => Ok(Self::Config),
            _ => Err(ProtocolError::InvalidField("permission_option")),
        }
    }
}
impl From<PermissionSelection> for i32 {
    fn from(value: PermissionSelection) -> Self {
        match value {
            PermissionSelection::Default => pb::PermissionId::Default as i32,
            PermissionSelection::AcceptEdits => pb::PermissionId::AcceptEdits as i32,
            PermissionSelection::Plan => pb::PermissionId::Plan as i32,
            PermissionSelection::Auto => pb::PermissionId::Auto as i32,
            PermissionSelection::Ask => pb::PermissionId::Ask as i32,
            PermissionSelection::AutoReview => pb::PermissionId::AutoReview as i32,
            PermissionSelection::FullAccess => pb::PermissionId::FullAccess as i32,
            PermissionSelection::Config => pb::PermissionId::Config as i32,
        }
    }
}

fn optional_id(value: &Option<String>, field: &'static str) -> Result<(), ProtocolError> {
    if let Some(id) = value {
        validate_text(id, field, 256)?;
    }
    Ok(())
}
fn unique_ids<'a>(
    values: impl IntoIterator<Item = &'a str>,
    field: &'static str,
) -> Result<(), ProtocolError> {
    let mut seen = std::collections::HashSet::new();
    for value in values {
        validate_text(value, field, 256)?;
        if !seen.insert(value) {
            return Err(ProtocolError::InvalidField(field));
        }
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionOption {
    pub id: PermissionValue,
    pub available: bool,
    pub reason: Option<String>,
    pub risk: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionSetting {
    pub current: PermissionValue,
    pub pending: PermissionValue,
    pub applies: ConfigurationApplies,
    pub options: Vec<PermissionOption>,
    pub error: Option<OperationFailure>,
    /// The Agent's own name for a mode no preset stands for (Claude's `dontAsk`); shown as
    /// is while `current` is unknown.
    pub native_mode: Option<String>,
}
impl TryFrom<pb::Permission> for PermissionSetting {
    type Error = ProtocolError;
    fn try_from(v: pb::Permission) -> Result<Self, Self::Error> {
        optional_id(&v.native_mode, "native_mode")?;
        let mut seen = std::collections::HashSet::new();
        let options = v
            .options
            .into_iter()
            .map(|option| {
                if !seen.insert(option.id) {
                    return Err(ProtocolError::InvalidField("duplicate_permission_option"));
                }
                Ok(PermissionOption {
                    id: option.id.into(),
                    available: option.available,
                    reason: option.reason,
                    risk: option.risk,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            current: v.current.into(),
            pending: v.pending.into(),
            applies: v.applies.into(),
            options,
            error: v.error.map(TryInto::try_into).transpose()?,
            native_mode: v.native_mode,
        })
    }
}
impl From<PermissionSetting> for pb::Permission {
    fn from(v: PermissionSetting) -> Self {
        Self {
            current: v.current.into(),
            pending: v.pending.into(),
            applies: v.applies.into(),
            options: v
                .options
                .into_iter()
                .map(|o| pb::permission::Option {
                    id: o.id.into(),
                    available: o.available,
                    reason: o.reason,
                    risk: o.risk,
                })
                .collect(),
            error: v.error.map(Into::into),
            native_mode: v.native_mode,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSetting {
    pub current: Option<String>,
    pub name: Option<String>,
    pub pending: Option<String>,
    pub applies: ConfigurationApplies,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::Model> for ModelSetting {
    type Error = ProtocolError;
    fn try_from(v: pb::Model) -> Result<Self, Self::Error> {
        optional_id(&v.current, "model_current")?;
        optional_id(&v.pending, "model_pending")?;
        Ok(Self {
            current: v.current,
            name: v.name,
            pending: v.pending,
            applies: v.applies.into(),
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<ModelSetting> for pb::Model {
    fn from(v: ModelSetting) -> Self {
        Self {
            current: v.current,
            name: v.name,
            pending: v.pending,
            applies: v.applies.into(),
            error: v.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortSetting {
    pub current: Option<String>,
    pub pending: Option<String>,
    pub applies: ConfigurationApplies,
    pub options: Vec<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::Effort> for EffortSetting {
    type Error = ProtocolError;
    fn try_from(v: pb::Effort) -> Result<Self, Self::Error> {
        optional_id(&v.current, "effort_current")?;
        optional_id(&v.pending, "effort_pending")?;
        unique_ids(v.options.iter().map(String::as_str), "effort_options")?;
        Ok(Self {
            current: v.current,
            pending: v.pending,
            applies: v.applies.into(),
            options: v.options,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<EffortSetting> for pb::Effort {
    fn from(v: EffortSetting) -> Self {
        Self {
            current: v.current,
            pending: v.pending,
            applies: v.applies.into(),
            options: v.options,
            error: v.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashCommandOption {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub builtin: bool,
}
impl TryFrom<pb::SlashCommandOption> for SlashCommandOption {
    type Error = ProtocolError;
    fn try_from(v: pb::SlashCommandOption) -> Result<Self, Self::Error> {
        if v.name.is_empty() {
            return Err(ProtocolError::InvalidField("slash_command.name"));
        }
        Ok(Self {
            name: v.name,
            description: v.description,
            argument_hint: v.argument_hint,
            builtin: v.builtin,
        })
    }
}
impl From<SlashCommandOption> for pb::SlashCommandOption {
    fn from(v: SlashCommandOption) -> Self {
        Self {
            name: v.name,
            description: v.description,
            argument_hint: v.argument_hint,
            builtin: v.builtin,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfiguration {
    pub identity: HostIdentity,
    pub session: SessionAddress,
    pub revision: u64,
    pub permission: PermissionSetting,
    pub model: ModelSetting,
    pub effort: EffortSetting,
    pub slash_commands: Vec<SlashCommandOption>,
}
impl TryFrom<pb::DesktopSessionConfiguration> for SessionConfiguration {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSessionConfiguration) -> Result<Self, Self::Error> {
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            session: v
                .session
                .ok_or(ProtocolError::InvalidField("session"))?
                .try_into()?,
            revision: v.revision,
            permission: v
                .permission
                .ok_or(ProtocolError::InvalidField("permission"))?
                .try_into()?,
            model: v
                .model
                .ok_or(ProtocolError::InvalidField("model"))?
                .try_into()?,
            effort: v
                .effort
                .ok_or(ProtocolError::InvalidField("effort"))?
                .try_into()?,
            slash_commands: v
                .slash_commands
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
        })
    }
}
impl From<SessionConfiguration> for pb::DesktopSessionConfiguration {
    fn from(v: SessionConfiguration) -> Self {
        Self {
            identity: Some(v.identity.into()),
            session: Some(v.session.into()),
            revision: v.revision,
            permission: Some(v.permission.into()),
            model: Some(v.model.into()),
            effort: Some(v.effort.into()),
            slash_commands: v.slash_commands.into_iter().map(Into::into).collect(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    pub description: String,
    pub efforts: Vec<String>,
    pub default: bool,
}
impl TryFrom<pb::ModelOption> for ModelOption {
    type Error = ProtocolError;
    fn try_from(v: pb::ModelOption) -> Result<Self, Self::Error> {
        validate_text(&v.id, "model_id", 256)?;
        unique_ids(v.efforts.iter().map(String::as_str), "model_efforts")?;
        Ok(Self {
            id: v.id,
            name: v.name,
            description: v.description,
            efforts: v.efforts,
            default: v.default,
        })
    }
}
impl From<ModelOption> for pb::ModelOption {
    fn from(v: ModelOption) -> Self {
        Self {
            id: v.id,
            name: v.name,
            description: v.description,
            efforts: v.efforts,
            default: v.default,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOptionsView {
    pub identity: HostIdentity,
    pub provider: Provider,
    pub revision: u64,
    pub state: ModelDiscoveryState,
    pub items: Vec<ModelOption>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopModelOptions> for ModelOptionsView {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopModelOptions) -> Result<Self, Self::Error> {
        if v.items.len() > 200 {
            return Err(ProtocolError::InvalidField("model_options_limit"));
        }
        unique_ids(v.items.iter().map(|m| m.id.as_str()), "model_ids")?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            provider: Provider::try_from(v.provider)?,
            revision: v.revision,
            state: v.state.into(),
            items: v
                .items
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<ModelOptionsView> for pb::DesktopModelOptions {
    fn from(v: ModelOptionsView) -> Self {
        Self {
            identity: Some(v.identity.into()),
            provider: pb::Provider::from(v.provider) as i32,
            revision: v.revision,
            state: v.state.into(),
            items: v.items.into_iter().map(Into::into).collect(),
            error: v.error.map(Into::into),
        }
    }
}
