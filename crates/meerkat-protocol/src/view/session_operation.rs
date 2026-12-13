use super::{PermissionSelection, ProtocolError, Provider, SessionAddress, validate_text};
use crate::v1 as pb;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedPrompt {
    pub text: String,
    pub attachments: Vec<String>,
}
impl TryFrom<pb::DesktopSubmittedPrompt> for SubmittedPrompt {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopSubmittedPrompt) -> Result<Self, Self::Error> {
        if value.text.trim().is_empty() && value.attachments.is_empty() {
            return Err(ProtocolError::InvalidField("empty_input"));
        }
        for id in &value.attachments {
            validate_text(id, "attachment_id", 256)?;
        }
        Ok(Self {
            text: value.text,
            attachments: value.attachments,
        })
    }
}
impl From<SubmittedPrompt> for pb::DesktopSubmittedPrompt {
    fn from(value: SubmittedPrompt) -> Self {
        Self {
            text: value.text,
            attachments: value.attachments,
        }
    }
}
/// Where a new session runs: a listed project, a Host folder (a listed project's, or the
/// source session's own), or the Host's folder for sessions without a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionLocation {
    Project(String),
    Directory(String),
    /// A folder of its own under the Host's place for sessions without a project.
    Default,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOperation {
    Create {
        provider: Provider,
        location: SessionLocation,
        /// The session the draft was started from: lets `Directory` be its folder.
        source: Option<SessionAddress>,
        input: SubmittedPrompt,
        permission: Option<PermissionSelection>,
        model: Option<String>,
        effort: Option<String>,
        worktree: bool,
    },
    Resume {
        session: SessionAddress,
        input: Option<SubmittedPrompt>,
    },
    Join(SessionAddress),
    Fork {
        session: SessionAddress,
        through: Option<String>,
        input: SubmittedPrompt,
    },
    SetMarks {
        session: SessionAddress,
        expected_revision: u64,
        archived: Option<bool>,
        unread: Option<bool>,
    },
    ReadMarks(SessionAddress),
    ReadInput {
        session: Option<SessionAddress>,
        input_id: String,
    },
}
impl SessionOperation {
    pub fn requires_epoch(&self) -> bool {
        !matches!(self, Self::ReadMarks(_) | Self::ReadInput { .. })
    }
}
fn session(value: Option<pb::SessionAddress>) -> Result<SessionAddress, ProtocolError> {
    value
        .ok_or(ProtocolError::InvalidField("session"))?
        .try_into()
}
fn input(value: Option<pb::DesktopSubmittedPrompt>) -> Result<SubmittedPrompt, ProtocolError> {
    value
        .ok_or(ProtocolError::InvalidField("input"))?
        .try_into()
}
impl TryFrom<pb::DesktopSessionRequest> for SessionOperation {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopSessionRequest) -> Result<Self, Self::Error> {
        use pb::desktop_session_request::Operation;
        Ok(
            match value
                .operation
                .ok_or(ProtocolError::InvalidField("session_operation"))?
            {
                Operation::Create(create) => {
                    use pb::desktop_create_session::Location;
                    let location = match create
                        .location
                        .ok_or(ProtocolError::InvalidField("session_location"))?
                    {
                        Location::ProjectId(id) => {
                            validate_text(&id, "project_id", 4096)?;
                            SessionLocation::Project(id)
                        }
                        Location::Directory(path) => {
                            validate_text(&path, "session_directory", 32768)?;
                            SessionLocation::Directory(path)
                        }
                        Location::DefaultLocation(_) => SessionLocation::Default,
                    };
                    let source = create.source.map(SessionAddress::try_from).transpose()?;
                    // A source only vouches for a folder named as such.
                    if source.is_some() && !matches!(location, SessionLocation::Directory(_)) {
                        return Err(ProtocolError::InvalidField("create_source"));
                    }
                    if let Some(model) = &create.model {
                        validate_text(model, "model_option", 256)?;
                    }
                    if let Some(effort) = &create.effort {
                        validate_text(effort, "effort_option", 256)?;
                    }
                    Self::Create {
                        provider: create.provider.try_into()?,
                        location,
                        source,
                        input: input(create.input)?,
                        permission: create
                            .permission
                            .map(PermissionSelection::try_from)
                            .transpose()?,
                        model: create.model,
                        effort: create.effort,
                        worktree: create.worktree,
                    }
                }
                Operation::Resume(resume) => Self::Resume {
                    session: session(resume.session)?,
                    input: resume.input.map(SubmittedPrompt::try_from).transpose()?,
                },
                Operation::Join(join) => Self::Join(session(join.session)?),
                Operation::Fork(fork) => {
                    if let Some(through) = &fork.through {
                        validate_text(through, "fork_anchor", 4096)?;
                    }
                    Self::Fork {
                        session: session(fork.session)?,
                        through: fork.through,
                        input: input(fork.input)?,
                    }
                }
                Operation::SetMarks(set) => {
                    if set.archived.is_none() && set.unread.is_none() {
                        return Err(ProtocolError::InvalidField("empty_marks_patch"));
                    }
                    Self::SetMarks {
                        session: session(set.session)?,
                        expected_revision: set.expected_revision,
                        archived: set.archived,
                        unread: set.unread,
                    }
                }
                Operation::ReadMarks(read) => Self::ReadMarks(session(read.session)?),
                Operation::ReadInput(read) => {
                    validate_text(&read.input_id, "input_id", 256)?;
                    Self::ReadInput {
                        session: read.session.map(SessionAddress::try_from).transpose()?,
                        input_id: read.input_id,
                    }
                }
            },
        )
    }
}
impl From<SessionOperation> for pb::DesktopSessionRequest {
    fn from(value: SessionOperation) -> Self {
        use pb::desktop_session_request::Operation;
        Self {
            operation: Some(match value {
                SessionOperation::Create {
                    provider,
                    location,
                    source,
                    input,
                    permission,
                    model,
                    effort,
                    worktree,
                } => {
                    use pb::desktop_create_session::Location;
                    Operation::Create(pb::DesktopCreateSession {
                        provider: pb::Provider::from(provider) as i32,
                        location: Some(match location {
                            SessionLocation::Project(id) => Location::ProjectId(id),
                            SessionLocation::Directory(path) => Location::Directory(path),
                            SessionLocation::Default => {
                                Location::DefaultLocation(pb::DesktopDefaultLocation {})
                            }
                        }),
                        source: source.map(Into::into),
                        input: Some(input.into()),
                        permission: permission.map(i32::from),
                        model,
                        effort,
                        worktree,
                    })
                }
                SessionOperation::Resume { session, input } => {
                    Operation::Resume(pb::DesktopResumeSession {
                        session: Some(session.into()),
                        input: input.map(Into::into),
                    })
                }
                SessionOperation::Join(session) => Operation::Join(pb::DesktopJoinSession {
                    session: Some(session.into()),
                }),
                SessionOperation::Fork {
                    session,
                    through,
                    input,
                } => Operation::Fork(pb::DesktopForkSession {
                    session: Some(session.into()),
                    through,
                    input: Some(input.into()),
                }),
                SessionOperation::SetMarks {
                    session,
                    expected_revision,
                    archived,
                    unread,
                } => Operation::SetMarks(pb::DesktopSetSessionMarks {
                    session: Some(session.into()),
                    expected_revision,
                    archived,
                    unread,
                }),
                SessionOperation::ReadMarks(session) => {
                    Operation::ReadMarks(pb::DesktopReadSessionMarks {
                        session: Some(session.into()),
                    })
                }
                SessionOperation::ReadInput { session, input_id } => {
                    Operation::ReadInput(pb::DesktopReadInput {
                        session: session.map(Into::into),
                        input_id,
                    })
                }
            }),
        }
    }
}
