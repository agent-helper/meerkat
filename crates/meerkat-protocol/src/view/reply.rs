use super::*;
use crate::v1 as pb;
use prost::Message;
pub const MAX_DESKTOP_REPLY_BYTES: usize = 16 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationAcknowledged {
    pub revision: Option<u64>,
}
impl TryFrom<pb::DesktopOperationAcknowledged> for OperationAcknowledged {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopOperationAcknowledged) -> Result<Self, Self::Error> {
        Ok(Self {
            revision: v.revision,
        })
    }
}
impl From<OperationAcknowledged> for pb::DesktopOperationAcknowledged {
    fn from(v: OperationAcknowledged) -> Self {
        Self {
            revision: v.revision,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientReplyPayload {
    Failure(Box<OperationFailure>),
    Acknowledged(Box<OperationAcknowledged>),
    Snapshot(Box<DesktopSnapshot>),
    Settings(Box<HostSettingsSnapshot>),
    SettingsUpdate(Box<SettingsUpdateOutcome>),
    Conversation(Box<ConversationDetail>),
    ToolOutput(Box<ToolOutputPage>),
    PendingDetail(Box<PendingDetailPage>),
    Image(Box<ImagePayload>),
    Queue(Box<QueuePage>),
    SessionConfiguration(Box<SessionConfiguration>),
    Models(Box<ModelOptionsView>),
    AccountUsage(Box<AccountUsageView>),
    Worktrees(Box<WorktreePage>),
    SessionWorktree(Box<SessionWorktree>),
    WorktreeJob(Box<WorktreeJob>),
    Projects(Box<ProjectPage>),
    Workspace(Box<WorkspaceReply>),
    ProjectImport(Box<ProjectImportJob>),
    Runtimes(Box<RuntimeSnapshot>),
    RuntimeJob(Box<RuntimeDetectionJob>),
    Integrations(Box<IntegrationSnapshot>),
    IntegrationJob(Box<IntegrationJob>),
    SessionOpened(Box<SessionOpened>),
    Marks(Box<SessionMarks>),
    Input(Box<InputRecord>),
    FilePreview(Box<FilePreview>),
    DeferredFork(Box<DeferredForkIntent>),
    History(Box<HistoryStatus>),
    HistoryJob(Box<HistoryRefreshJob>),
    Attention(Box<AttentionPage>),
    Subscription(Box<SubscriptionReady>),
    Remote(Box<RemoteStatusSnapshot>),
    Devices(Box<DevicePage>),
    Pairing(Box<PairingSnapshot>),
    AttachmentCapabilities(Box<AttachmentLimits>),
    AttachmentUpload(Box<AttachmentUploadResult>),
    ResourcePrepared(Box<super::ResourcePrepared>),
    MaintenanceLease(Box<MaintenanceLeaseGrant>),
    /// Whether the service manager starts the Host at login.
    AutoStart(bool),
    HostMetrics(Box<HostMetricsView>),
}
impl ClientReplyPayload {
    fn embedded_identity(&self) -> Option<&HostIdentity> {
        match self {
            Self::Snapshot(v) => Some(&v.identity),
            Self::Conversation(v) => Some(&v.identity),
            Self::ToolOutput(v) => Some(&v.context.identity),
            Self::PendingDetail(v) => Some(&v.context.identity),
            Self::Image(v) => Some(&v.context.identity),
            Self::Queue(v) => Some(&v.identity),
            Self::SessionConfiguration(v) => Some(&v.identity),
            Self::Models(v) => Some(&v.identity),
            Self::AccountUsage(v) => Some(&v.identity),
            Self::Worktrees(v) => Some(&v.identity),
            Self::SessionWorktree(v) => Some(&v.identity),
            Self::WorktreeJob(v) => Some(&v.identity),
            Self::Projects(v) => Some(&v.identity),
            Self::ProjectImport(v) => Some(&v.identity),
            Self::Runtimes(v) => Some(&v.identity),
            Self::RuntimeJob(v) => Some(&v.identity),
            Self::Integrations(v) => Some(&v.identity),
            Self::IntegrationJob(v) => Some(&v.identity),
            Self::SessionOpened(v) => Some(&v.identity),
            Self::Marks(v) => Some(&v.context.identity),
            Self::Input(v) => Some(&v.context.identity),
            Self::FilePreview(v) => Some(&v.context.identity),
            Self::DeferredFork(v) => Some(&v.context.identity),
            Self::History(v) => Some(&v.identity),
            Self::HistoryJob(v) => Some(&v.identity),
            Self::Attention(v) => Some(&v.identity),
            Self::Subscription(v) => Some(&v.identity),
            Self::Remote(v) => Some(&v.identity),
            Self::Devices(v) => Some(&v.identity),
            Self::Pairing(v) => Some(&v.identity),
            Self::MaintenanceLease(v) => Some(&v.identity),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientReply {
    pub id: String,
    pub identity: HostIdentity,
    pub host_now_ms: Option<i64>,
    pub payload: ClientReplyPayload,
}
impl TryFrom<pb::DesktopReply> for ClientReply {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopReply) -> Result<Self, Self::Error> {
        if v.encoded_len() > MAX_DESKTOP_REPLY_BYTES {
            return Err(ProtocolError::InvalidField("desktop_reply_bytes"));
        }
        validate_text(&v.id, "request_id", 256)?;
        let identity: HostIdentity = v
            .identity
            .ok_or(ProtocolError::InvalidField("identity"))?
            .try_into()?;
        let payload = match v
            .result
            .ok_or(ProtocolError::InvalidField("reply_result"))?
        {
            pb::desktop_reply::Result::Failure(v) => {
                ClientReplyPayload::Failure(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Acknowledged(v) => {
                ClientReplyPayload::Acknowledged(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Snapshot(v) => {
                ClientReplyPayload::Snapshot(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Settings(v) => {
                ClientReplyPayload::Settings(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::SettingsUpdate(v) => {
                ClientReplyPayload::SettingsUpdate(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Conversation(v) => {
                ClientReplyPayload::Conversation(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::ToolOutput(v) => {
                ClientReplyPayload::ToolOutput(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::PendingDetail(v) => {
                ClientReplyPayload::PendingDetail(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Image(v) => {
                ClientReplyPayload::Image(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Queue(v) => {
                ClientReplyPayload::Queue(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::SessionConfiguration(v) => {
                ClientReplyPayload::SessionConfiguration(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Models(v) => {
                ClientReplyPayload::Models(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::AccountUsage(v) => {
                ClientReplyPayload::AccountUsage(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Worktrees(v) => {
                ClientReplyPayload::Worktrees(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::SessionWorktree(v) => {
                ClientReplyPayload::SessionWorktree(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::WorktreeJob(v) => {
                ClientReplyPayload::WorktreeJob(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Workspace(v) => {
                ClientReplyPayload::Workspace(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Projects(v) => {
                ClientReplyPayload::Projects(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::ProjectImport(v) => {
                ClientReplyPayload::ProjectImport(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Runtimes(v) => {
                ClientReplyPayload::Runtimes(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::RuntimeJob(v) => {
                ClientReplyPayload::RuntimeJob(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Integrations(v) => {
                ClientReplyPayload::Integrations(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::IntegrationJob(v) => {
                ClientReplyPayload::IntegrationJob(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::SessionOpened(v) => {
                ClientReplyPayload::SessionOpened(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Marks(v) => {
                ClientReplyPayload::Marks(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Input(v) => {
                ClientReplyPayload::Input(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::FilePreview(v) => {
                ClientReplyPayload::FilePreview(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::DeferredFork(v) => {
                ClientReplyPayload::DeferredFork(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::History(v) => {
                ClientReplyPayload::History(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::HistoryJob(v) => {
                ClientReplyPayload::HistoryJob(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Attention(v) => {
                ClientReplyPayload::Attention(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Subscription(v) => {
                ClientReplyPayload::Subscription(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Remote(v) => {
                ClientReplyPayload::Remote(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Devices(v) => {
                ClientReplyPayload::Devices(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::Pairing(v) => {
                ClientReplyPayload::Pairing(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::AttachmentCapabilities(v) => {
                ClientReplyPayload::AttachmentCapabilities(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::ResourcePrepared(v) => {
                ClientReplyPayload::ResourcePrepared(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::AttachmentUpload(v) => {
                ClientReplyPayload::AttachmentUpload(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::MaintenanceLease(v) => {
                ClientReplyPayload::MaintenanceLease(Box::new(v.try_into()?))
            }
            pb::desktop_reply::Result::AutoStart(v) => ClientReplyPayload::AutoStart(v.enabled),
            pb::desktop_reply::Result::HostMetrics(v) => {
                ClientReplyPayload::HostMetrics(Box::new(v.try_into()?))
            }
        };
        if payload.embedded_identity().is_some_and(|i| i != &identity) {
            return Err(ProtocolError::InvalidField("reply_resource_identity"));
        }
        Ok(Self {
            id: v.id,
            identity,
            host_now_ms: v.host_now_ms,
            payload,
        })
    }
}
impl From<ClientReply> for pb::DesktopReply {
    fn from(v: ClientReply) -> Self {
        Self {
            id: v.id,
            identity: Some(v.identity.into()),
            host_now_ms: v.host_now_ms,
            result: Some(match v.payload {
                ClientReplyPayload::Failure(v) => pb::desktop_reply::Result::Failure((*v).into()),
                ClientReplyPayload::Acknowledged(v) => {
                    pb::desktop_reply::Result::Acknowledged((*v).into())
                }
                ClientReplyPayload::Snapshot(v) => pb::desktop_reply::Result::Snapshot((*v).into()),
                ClientReplyPayload::Settings(v) => pb::desktop_reply::Result::Settings((*v).into()),
                ClientReplyPayload::SettingsUpdate(v) => {
                    pb::desktop_reply::Result::SettingsUpdate((*v).into())
                }
                ClientReplyPayload::Conversation(v) => {
                    pb::desktop_reply::Result::Conversation((*v).into())
                }
                ClientReplyPayload::ToolOutput(v) => {
                    pb::desktop_reply::Result::ToolOutput((*v).into())
                }
                ClientReplyPayload::PendingDetail(v) => {
                    pb::desktop_reply::Result::PendingDetail((*v).into())
                }
                ClientReplyPayload::Image(v) => pb::desktop_reply::Result::Image((*v).into()),
                ClientReplyPayload::Queue(v) => pb::desktop_reply::Result::Queue((*v).into()),
                ClientReplyPayload::SessionConfiguration(v) => {
                    pb::desktop_reply::Result::SessionConfiguration((*v).into())
                }
                ClientReplyPayload::Models(v) => pb::desktop_reply::Result::Models((*v).into()),
                ClientReplyPayload::AccountUsage(v) => {
                    pb::desktop_reply::Result::AccountUsage((*v).into())
                }
                ClientReplyPayload::Worktrees(v) => {
                    pb::desktop_reply::Result::Worktrees((*v).into())
                }
                ClientReplyPayload::SessionWorktree(v) => {
                    pb::desktop_reply::Result::SessionWorktree((*v).into())
                }
                ClientReplyPayload::WorktreeJob(v) => {
                    pb::desktop_reply::Result::WorktreeJob((*v).into())
                }
                ClientReplyPayload::Workspace(v) => {
                    pb::desktop_reply::Result::Workspace((*v).into())
                }
                ClientReplyPayload::Projects(v) => pb::desktop_reply::Result::Projects((*v).into()),
                ClientReplyPayload::ProjectImport(v) => {
                    pb::desktop_reply::Result::ProjectImport((*v).into())
                }
                ClientReplyPayload::Runtimes(v) => pb::desktop_reply::Result::Runtimes((*v).into()),
                ClientReplyPayload::RuntimeJob(v) => {
                    pb::desktop_reply::Result::RuntimeJob((*v).into())
                }
                ClientReplyPayload::Integrations(v) => {
                    pb::desktop_reply::Result::Integrations((*v).into())
                }
                ClientReplyPayload::IntegrationJob(v) => {
                    pb::desktop_reply::Result::IntegrationJob((*v).into())
                }
                ClientReplyPayload::SessionOpened(v) => {
                    pb::desktop_reply::Result::SessionOpened((*v).into())
                }
                ClientReplyPayload::Marks(v) => pb::desktop_reply::Result::Marks((*v).into()),
                ClientReplyPayload::Input(v) => pb::desktop_reply::Result::Input((*v).into()),
                ClientReplyPayload::FilePreview(v) => {
                    pb::desktop_reply::Result::FilePreview((*v).into())
                }
                ClientReplyPayload::DeferredFork(v) => {
                    pb::desktop_reply::Result::DeferredFork((*v).into())
                }
                ClientReplyPayload::History(v) => pb::desktop_reply::Result::History((*v).into()),
                ClientReplyPayload::HistoryJob(v) => {
                    pb::desktop_reply::Result::HistoryJob((*v).into())
                }
                ClientReplyPayload::Attention(v) => {
                    pb::desktop_reply::Result::Attention((*v).into())
                }
                ClientReplyPayload::Subscription(v) => {
                    pb::desktop_reply::Result::Subscription((*v).into())
                }
                ClientReplyPayload::Remote(v) => pb::desktop_reply::Result::Remote((*v).into()),
                ClientReplyPayload::Devices(v) => pb::desktop_reply::Result::Devices((*v).into()),
                ClientReplyPayload::Pairing(v) => pb::desktop_reply::Result::Pairing((*v).into()),
                ClientReplyPayload::AttachmentCapabilities(v) => {
                    pb::desktop_reply::Result::AttachmentCapabilities((*v).into())
                }
                ClientReplyPayload::ResourcePrepared(v) => {
                    pb::desktop_reply::Result::ResourcePrepared(v.0)
                }
                ClientReplyPayload::AttachmentUpload(v) => {
                    pb::desktop_reply::Result::AttachmentUpload((*v).into())
                }
                ClientReplyPayload::MaintenanceLease(v) => {
                    pb::desktop_reply::Result::MaintenanceLease((*v).into())
                }
                ClientReplyPayload::AutoStart(enabled) => {
                    pb::desktop_reply::Result::AutoStart(pb::DesktopAutoStart { enabled })
                }
                ClientReplyPayload::HostMetrics(v) => {
                    pb::desktop_reply::Result::HostMetrics((*v).into())
                }
            }),
        }
    }
}
