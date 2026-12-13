use super::SessionSourceFilter;
use super::{
    DeviceRole, Epoch, HostIdentity, ProtocolError, Provider, SessionAddress, validate_text,
};
use crate::v1 as pb;
use prost::Message;
use std::collections::HashSet;

pub const MAX_SUBSCRIPTIONS_PER_CONNECTION: usize = 8;
pub const MAX_SUBSCRIPTION_RESOURCES: usize = 64;
pub const MAX_CHANGESET_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlobalResource {
    Root,
    History,
    Attention,
    Projects,
    Worktrees,
    Runtimes,
    Integrations,
    Remote,
    Devices,
}
impl TryFrom<i32> for GlobalResource {
    type Error = ProtocolError;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::DesktopGlobalResource::try_from(value) {
            Ok(pb::DesktopGlobalResource::Root) => Ok(Self::Root),
            Ok(pb::DesktopGlobalResource::History) => Ok(Self::History),
            Ok(pb::DesktopGlobalResource::Attention) => Ok(Self::Attention),
            Ok(pb::DesktopGlobalResource::Projects) => Ok(Self::Projects),
            Ok(pb::DesktopGlobalResource::Worktrees) => Ok(Self::Worktrees),
            Ok(pb::DesktopGlobalResource::Runtimes) => Ok(Self::Runtimes),
            Ok(pb::DesktopGlobalResource::Integrations) => Ok(Self::Integrations),
            Ok(pb::DesktopGlobalResource::Remote) => Ok(Self::Remote),
            Ok(pb::DesktopGlobalResource::Devices) => Ok(Self::Devices),
            _ => Err(ProtocolError::InvalidField("resource_kind")),
        }
    }
}
impl From<GlobalResource> for pb::DesktopGlobalResource {
    fn from(value: GlobalResource) -> Self {
        match value {
            GlobalResource::Root => Self::Root,
            GlobalResource::History => Self::History,
            GlobalResource::Attention => Self::Attention,
            GlobalResource::Projects => Self::Projects,
            GlobalResource::Worktrees => Self::Worktrees,
            GlobalResource::Runtimes => Self::Runtimes,
            GlobalResource::Integrations => Self::Integrations,
            GlobalResource::Remote => Self::Remote,
            GlobalResource::Devices => Self::Devices,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionResource {
    Conversation,
    Queue,
    Configuration,
    Marks,
    Inputs,
    Worktree,
}
impl TryFrom<i32> for SessionResource {
    type Error = ProtocolError;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::DesktopSessionResourceKind::try_from(value) {
            Ok(pb::DesktopSessionResourceKind::Conversation) => Ok(Self::Conversation),
            Ok(pb::DesktopSessionResourceKind::Queue) => Ok(Self::Queue),
            Ok(pb::DesktopSessionResourceKind::Configuration) => Ok(Self::Configuration),
            Ok(pb::DesktopSessionResourceKind::Marks) => Ok(Self::Marks),
            Ok(pb::DesktopSessionResourceKind::Inputs) => Ok(Self::Inputs),
            Ok(pb::DesktopSessionResourceKind::Worktree) => Ok(Self::Worktree),
            _ => Err(ProtocolError::InvalidField("resource_kind")),
        }
    }
}
impl From<SessionResource> for pb::DesktopSessionResourceKind {
    fn from(value: SessionResource) -> Self {
        match value {
            SessionResource::Conversation => Self::Conversation,
            SessionResource::Queue => Self::Queue,
            SessionResource::Configuration => Self::Configuration,
            SessionResource::Marks => Self::Marks,
            SessionResource::Inputs => Self::Inputs,
            SessionResource::Worktree => Self::Worktree,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ResourceKey {
    Global(GlobalResource),
    Session {
        session: SessionAddress,
        resource: SessionResource,
    },
    Models(Provider),
    AccountUsage(Provider),
    DeferredFork(String),
    Pairing(String),
}
impl ResourceKey {
    pub fn required_role(&self) -> DeviceRole {
        match self {
            Self::Global(
                GlobalResource::Runtimes
                | GlobalResource::Integrations
                | GlobalResource::Remote
                | GlobalResource::Devices,
            )
            | Self::Pairing(_) => DeviceRole::Owner,
            _ => DeviceRole::Controller,
        }
    }
}
impl TryFrom<pb::DesktopResourceKey> for ResourceKey {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopResourceKey) -> Result<Self, Self::Error> {
        use pb::desktop_resource_key::Kind;
        Ok(
            match value
                .kind
                .ok_or(ProtocolError::InvalidField("resource_key"))?
            {
                Kind::Global(v) => Self::Global(v.try_into()?),
                Kind::Session(v) => Self::Session {
                    session: v
                        .session
                        .ok_or(ProtocolError::InvalidField("session"))?
                        .try_into()?,
                    resource: v.resource.try_into()?,
                },
                Kind::Models(v) => Self::Models(v.try_into()?),
                Kind::AccountUsage(v) => Self::AccountUsage(v.try_into()?),
                Kind::DeferredFork(v) => {
                    validate_text(&v, "intent_id", 256)?;
                    Self::DeferredFork(v)
                }
                Kind::Pairing(v) => {
                    validate_text(&v, "pairing_id", 256)?;
                    Self::Pairing(v)
                }
            },
        )
    }
}
impl From<ResourceKey> for pb::DesktopResourceKey {
    fn from(value: ResourceKey) -> Self {
        use pb::desktop_resource_key::Kind;
        Self {
            kind: Some(match value {
                ResourceKey::Global(v) => Kind::Global(pb::DesktopGlobalResource::from(v) as i32),
                ResourceKey::Session { session, resource } => {
                    Kind::Session(pb::DesktopSessionResource {
                        session: Some(session.into()),
                        resource: pb::DesktopSessionResourceKind::from(resource) as i32,
                    })
                }
                ResourceKey::Models(v) => Kind::Models(pb::Provider::from(v) as i32),
                ResourceKey::AccountUsage(v) => Kind::AccountUsage(pb::Provider::from(v) as i32),
                ResourceKey::DeferredFork(v) => Kind::DeferredFork(v),
                ResourceKey::Pairing(v) => Kind::Pairing(v),
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationCursor {
    pub epoch: Epoch,
    pub revision: u64,
}
impl TryFrom<pb::DesktopPublicationCursor> for PublicationCursor {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopPublicationCursor) -> Result<Self, Self::Error> {
        Ok(Self {
            epoch: Epoch::new(v.epoch)?,
            revision: v.revision,
        })
    }
}
impl From<PublicationCursor> for pb::DesktopPublicationCursor {
    fn from(v: PublicationCursor) -> Self {
        Self {
            epoch: v.epoch.as_str().to_owned(),
            revision: v.revision,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscriptionOperation {
    Subscribe {
        subscription_id: String,
        resources: Vec<ResourceKey>,
        after: Option<PublicationCursor>,
        source_filter: SessionSourceFilter,
    },
    Unsubscribe {
        subscription_id: String,
    },
}
impl SubscriptionOperation {
    pub fn required_role(&self) -> DeviceRole {
        match self {
            Self::Subscribe { resources, .. }
                if resources
                    .iter()
                    .any(|k| k.required_role() == DeviceRole::Owner) =>
            {
                DeviceRole::Owner
            }
            _ => DeviceRole::Controller,
        }
    }
}
impl TryFrom<pb::DesktopSubscriptionRequest> for SubscriptionOperation {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopSubscriptionRequest) -> Result<Self, Self::Error> {
        use pb::desktop_subscription_request::Operation;
        Ok(
            match value
                .operation
                .ok_or(ProtocolError::InvalidField("subscription_operation"))?
            {
                Operation::Subscribe(v) => {
                    validate_text(&v.subscription_id, "subscription_id", 256)?;
                    if v.resources.is_empty() || v.resources.len() > MAX_SUBSCRIPTION_RESOURCES {
                        return Err(ProtocolError::InvalidField("subscription_resource_limit"));
                    }
                    let resources = v
                        .resources
                        .into_iter()
                        .map(ResourceKey::try_from)
                        .collect::<Result<Vec<_>, _>>()?;
                    let unique: HashSet<_> = resources.iter().collect();
                    if unique.len() != resources.len() {
                        return Err(ProtocolError::InvalidField("duplicate_resource"));
                    }
                    Self::Subscribe {
                        subscription_id: v.subscription_id,
                        resources,
                        after: v.after.map(PublicationCursor::try_from).transpose()?,
                        source_filter: SessionSourceFilter::from_wire(v.source_filter),
                    }
                }
                Operation::Unsubscribe(v) => {
                    validate_text(&v.subscription_id, "subscription_id", 256)?;
                    Self::Unsubscribe {
                        subscription_id: v.subscription_id,
                    }
                }
            },
        )
    }
}
impl From<SubscriptionOperation> for pb::DesktopSubscriptionRequest {
    fn from(value: SubscriptionOperation) -> Self {
        use pb::desktop_subscription_request::Operation;
        Self {
            operation: Some(match value {
                SubscriptionOperation::Subscribe {
                    subscription_id,
                    resources,
                    after,
                    source_filter,
                } => Operation::Subscribe(pb::DesktopSubscribe {
                    subscription_id,
                    resources: resources.into_iter().map(Into::into).collect(),
                    after: after.map(Into::into),
                    source_filter: source_filter.to_wire(),
                }),
                SubscriptionOperation::Unsubscribe { subscription_id } => {
                    Operation::Unsubscribe(pb::DesktopUnsubscribe { subscription_id })
                }
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubscriptionReady {
    pub identity: HostIdentity,
    pub subscription_id: String,
    pub revision: u64,
}
impl TryFrom<pb::DesktopSubscriptionReady> for SubscriptionReady {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSubscriptionReady) -> Result<Self, Self::Error> {
        validate_text(&v.subscription_id, "subscription_id", 256)?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            subscription_id: v.subscription_id,
            revision: v.revision,
        })
    }
}
impl From<SubscriptionReady> for pb::DesktopSubscriptionReady {
    fn from(v: SubscriptionReady) -> Self {
        Self {
            identity: Some(v.identity.into()),
            subscription_id: v.subscription_id,
            revision: v.revision,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceChange {
    pub key: ResourceKey,
    pub revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceChanges {
    pub identity: HostIdentity,
    pub subscription_id: String,
    pub from_revision: u64,
    pub to_revision: u64,
    pub changes: Vec<ResourceChange>,
}
impl TryFrom<pb::DesktopResourceChanges> for ResourceChanges {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopResourceChanges) -> Result<Self, Self::Error> {
        if v.encoded_len() > MAX_CHANGESET_BYTES {
            return Err(ProtocolError::InvalidField("change_set_bytes"));
        }
        validate_text(&v.subscription_id, "subscription_id", 256)?;
        if v.to_revision <= v.from_revision {
            return Err(ProtocolError::InvalidField("publication_revision"));
        }
        if v.changes.is_empty() || v.changes.len() > MAX_SUBSCRIPTION_RESOURCES {
            return Err(ProtocolError::InvalidField("change_set_limit"));
        }
        let mut seen = HashSet::new();
        let changes = v
            .changes
            .into_iter()
            .map(|v| {
                let key = ResourceKey::try_from(
                    v.key.ok_or(ProtocolError::InvalidField("resource_key"))?,
                )?;
                if !seen.insert(key.clone()) {
                    return Err(ProtocolError::InvalidField("duplicate_resource"));
                }
                Ok(ResourceChange {
                    key,
                    revision: v.revision,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            subscription_id: v.subscription_id,
            from_revision: v.from_revision,
            to_revision: v.to_revision,
            changes,
        })
    }
}
impl From<ResourceChanges> for pb::DesktopResourceChanges {
    fn from(v: ResourceChanges) -> Self {
        Self {
            identity: Some(v.identity.into()),
            subscription_id: v.subscription_id,
            from_revision: v.from_revision,
            to_revision: v.to_revision,
            changes: v
                .changes
                .into_iter()
                .map(|v| pb::DesktopResourceChange {
                    key: Some(v.key.into()),
                    revision: v.revision,
                })
                .collect(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubscriptionInvalidated {
    pub identity: HostIdentity,
    pub subscription_id: String,
    pub revision: u64,
    pub reason: String,
}
impl TryFrom<pb::DesktopSubscriptionInvalidated> for SubscriptionInvalidated {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSubscriptionInvalidated) -> Result<Self, Self::Error> {
        validate_text(&v.subscription_id, "subscription_id", 256)?;
        validate_text(&v.reason, "invalidation_reason", 256)?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            subscription_id: v.subscription_id,
            revision: v.revision,
            reason: v.reason,
        })
    }
}
impl From<SubscriptionInvalidated> for pb::DesktopSubscriptionInvalidated {
    fn from(v: SubscriptionInvalidated) -> Self {
        Self {
            identity: Some(v.identity.into()),
            subscription_id: v.subscription_id,
            revision: v.revision,
            reason: v.reason,
        }
    }
}
