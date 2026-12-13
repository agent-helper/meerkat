//! Client-facing types. These validate wire data and do not depend on Host state or GUI.

mod detail;
mod github;
mod history;
mod identity;
mod management_operation;
mod operation;
mod project_operation;
mod queue;
mod service;
mod session;
mod session_source;
mod settings;
mod snapshot;
mod worktree_operation;

pub use history::{
    HistoryGroup, HistoryPreview, HistoryQuery, HistoryScope, HistorySessionFilter, HistorySlice,
};
pub use identity::{Epoch, HostId, HostIdentity, ProtocolRevision};
pub use operation::{
    ClientLocale, ClientOperation, ClientRequest, MAX_DESKTOP_PAGE_ITEMS, QuestionAnswer,
    SubmitMode,
};
pub use service::{ClientProfile, DeviceRole, ServiceCapabilities, ServiceWelcome};
pub use session::{Provider, SessionAddress, SessionKey};
pub use session_source::{
    SessionSource, SessionSourceCategory, SessionSourceFilter, SessionSourceInfo,
};
pub use settings::{
    HostSettings, HostSettingsPatch, HostSettingsSnapshot, OperationFailure,
    PeerConnectivitySettings, PeerDirectAddress, RuntimePaths, SettingsUpdateOutcome,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("invalid or missing field: {0}")]
    InvalidField(&'static str),
    #[error("protocol revision {requested} is incompatible with {supported}")]
    RevisionMismatch { requested: u32, supported: u32 },
    #[error("unsupported client profile")]
    UnsupportedProfile,
}

pub(crate) fn validate_text(
    value: &str,
    field: &'static str,
    max_bytes: usize,
) -> Result<(), ProtocolError> {
    if value.trim().is_empty() || value.len() > max_bytes || value.chars().any(char::is_control) {
        return Err(ProtocolError::InvalidField(field));
    }
    Ok(())
}

pub use snapshot::{
    AttentionItem, AttentionKind, DesktopProject, DesktopSnapshot, ProjectAvailability,
    SessionCapabilities, SessionState, SessionSummary,
};

pub use detail::*;

pub use queue::{QueuePage, QueuedInput};

pub use worktree_operation::WorktreeOperation;

pub use project_operation::ProjectOperation;

pub use management_operation::{IntegrationAction, IntegrationOperation, RuntimeOperation};

mod session_operation;
pub use session_operation::{SessionLocation, SessionOperation, SubmittedPrompt};

mod observation_operation;
pub use observation_operation::ObservationOperation;

mod subscriptions;
pub use subscriptions::*;

mod remote_operation;
pub use remote_operation::{RemoteOperation, SecretString};

mod maintenance_operation;
mod service_operation;
pub use maintenance_operation::{LeaseRef, MaintenanceLeaseGrant, MaintenanceOperation};
pub use service_operation::ServiceOperation;

mod attachments;
pub use attachments::*;

mod reply;
pub use reply::*;

mod resource;
pub use resource::*;

mod workspace_git;
pub use workspace_git::*;
