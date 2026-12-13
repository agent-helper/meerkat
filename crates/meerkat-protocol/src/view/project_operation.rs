use super::{DeviceRole, MAX_DESKTOP_PAGE_ITEMS, ProtocolError, Provider, validate_text};
use crate::v1 as pb;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectOperation {
    Workspace(super::WorkspaceOperation),
    Read {
        cursor: Option<String>,
        limit: u32,
    },
    Add {
        path: String,
        name: Option<String>,
        expected_revision: u64,
    },
    Remove {
        project_id: String,
        expected_revision: u64,
    },
    Import {
        sources: Vec<Provider>,
        expected_revision: u64,
    },
    ReadImport {
        job_id: String,
    },
}
impl ProjectOperation {
    pub fn required_role(&self) -> DeviceRole {
        if matches!(self, Self::Read { .. })
            || matches!(self, Self::Workspace(op) if op.is_github_read() && op.project_id().is_some())
        {
            DeviceRole::Controller
        } else {
            DeviceRole::Owner
        }
    }
    pub fn requires_epoch(&self) -> bool {
        if let Self::Workspace(operation) = self {
            return operation.requires_epoch();
        }
        matches!(
            self,
            Self::Add { .. } | Self::Remove { .. } | Self::Import { .. }
        )
    }
}
impl TryFrom<pb::DesktopProjectRequest> for ProjectOperation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopProjectRequest) -> Result<Self, Self::Error> {
        use pb::desktop_project_request::Operation;
        Ok(
            match v
                .operation
                .ok_or(ProtocolError::InvalidField("project_operation"))?
            {
                Operation::Workspace(v) => Self::Workspace(v.try_into()?),
                Operation::Read(read) => {
                    if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&read.limit) {
                        return Err(ProtocolError::InvalidField("page_limit"));
                    }
                    if let Some(cursor) = &read.cursor {
                        validate_text(cursor, "cursor", 4096)?;
                    }
                    Self::Read {
                        cursor: read.cursor,
                        limit: read.limit,
                    }
                }
                Operation::Add(add) => {
                    validate_text(&add.path, "project_path", 32768)?;
                    let name = add.name.map(|name| name.trim().to_owned());
                    if let Some(name) = &name {
                        validate_text(name, "project_name", 480)?;
                        if name.chars().count() > 120 {
                            return Err(ProtocolError::InvalidField("project_name"));
                        }
                    }
                    Self::Add {
                        path: add.path,
                        name,
                        expected_revision: add.expected_revision,
                    }
                }
                Operation::Remove(remove) => {
                    validate_text(&remove.project_id, "project_id", 4096)?;
                    Self::Remove {
                        project_id: remove.project_id,
                        expected_revision: remove.expected_revision,
                    }
                }
                Operation::Import(import) => {
                    let sources = import
                        .sources
                        .into_iter()
                        .map(Provider::try_from)
                        .collect::<Result<Vec<_>, _>>()?;
                    let unique: std::collections::HashSet<_> = sources.iter().copied().collect();
                    if sources.is_empty() || unique.len() != sources.len() {
                        return Err(ProtocolError::InvalidField("import_sources"));
                    }
                    Self::Import {
                        sources,
                        expected_revision: import.expected_revision,
                    }
                }
                Operation::ReadImport(read) => {
                    validate_text(&read.job_id, "job_id", 256)?;
                    Self::ReadImport {
                        job_id: read.job_id,
                    }
                }
            },
        )
    }
}
impl From<ProjectOperation> for pb::DesktopProjectRequest {
    fn from(v: ProjectOperation) -> Self {
        use pb::desktop_project_request::Operation;
        Self {
            operation: Some(match v {
                ProjectOperation::Workspace(v) => Operation::Workspace(v.into()),
                ProjectOperation::Read { cursor, limit } => {
                    Operation::Read(pb::DesktopReadProjects { cursor, limit })
                }
                ProjectOperation::Add {
                    path,
                    name,
                    expected_revision,
                } => Operation::Add(pb::DesktopAddProject {
                    path,
                    name,
                    expected_revision,
                }),
                ProjectOperation::Remove {
                    project_id,
                    expected_revision,
                } => Operation::Remove(pb::DesktopRemoveProject {
                    project_id,
                    expected_revision,
                }),
                ProjectOperation::Import {
                    sources,
                    expected_revision,
                } => Operation::Import(pb::DesktopImportProjects {
                    sources: sources
                        .into_iter()
                        .map(|p| pb::Provider::from(p) as i32)
                        .collect(),
                    expected_revision,
                }),
                ProjectOperation::ReadImport { job_id } => {
                    Operation::ReadImport(pb::DesktopReadProjectImport { job_id })
                }
            }),
        }
    }
}
