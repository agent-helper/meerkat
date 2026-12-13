use super::super::{
    DesktopProject, HostIdentity, MAX_DESKTOP_PAGE_ITEMS, OperationFailure, ProtocolError,
    Provider, validate_text,
};
use super::ManagementJobState;
use crate::v1 as pb;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectPage {
    pub identity: HostIdentity,
    pub revision: u64,
    pub projects: Vec<DesktopProject>,
    pub next_cursor: Option<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopProjectPage> for ProjectPage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopProjectPage) -> Result<Self, Self::Error> {
        if v.projects.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("page_limit"));
        }
        if let Some(cursor) = &v.next_cursor {
            validate_text(cursor, "cursor", 4096)?;
            if v.projects.is_empty() {
                return Err(ProtocolError::InvalidField("empty_project_continuation"));
            }
        }
        let mut seen = HashSet::new();
        let projects = v
            .projects
            .into_iter()
            .map(|project| {
                if !seen.insert(project.id.clone()) {
                    return Err(ProtocolError::InvalidField("duplicate_project_id"));
                }
                project.try_into()
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            revision: v.revision,
            projects,
            next_cursor: v.next_cursor,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<ProjectPage> for pb::DesktopProjectPage {
    fn from(v: ProjectPage) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            projects: v.projects.into_iter().map(Into::into).collect(),
            next_cursor: v.next_cursor,
            error: v.error.map(Into::into),
        }
    }
}
/// What became of each folder a source offered: added, listed already, or not there or
/// not allowed as a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectImportCounts {
    pub added: u64,
    pub already_listed: u64,
    pub unavailable: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectImportOutcome {
    pub provider: Provider,
    pub result: Result<ProjectImportCounts, OperationFailure>,
}
impl TryFrom<pb::DesktopProjectImportOutcome> for ProjectImportOutcome {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopProjectImportOutcome) -> Result<Self, Self::Error> {
        use pb::desktop_project_import_outcome::Result;
        Ok(Self {
            provider: v.provider.try_into()?,
            result: match v
                .result
                .ok_or(ProtocolError::InvalidField("import_outcome"))?
            {
                Result::Counts(counts) => Ok(ProjectImportCounts {
                    added: counts.added,
                    already_listed: counts.already_listed,
                    unavailable: counts.unavailable,
                }),
                Result::Error(error) => Err(error.try_into()?),
            },
        })
    }
}
impl From<ProjectImportOutcome> for pb::DesktopProjectImportOutcome {
    fn from(v: ProjectImportOutcome) -> Self {
        use pb::desktop_project_import_outcome::Result;
        Self {
            provider: pb::Provider::from(v.provider) as i32,
            result: Some(match v.result {
                Ok(counts) => Result::Counts(pb::DesktopProjectImportCounts {
                    added: counts.added,
                    already_listed: counts.already_listed,
                    unavailable: counts.unavailable,
                }),
                Err(error) => Result::Error(error.into()),
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectImportJob {
    pub identity: HostIdentity,
    pub id: String,
    pub revision: u64,
    pub state: ManagementJobState,
    pub sources: Vec<Provider>,
    pub outcomes: Vec<ProjectImportOutcome>,
    pub error: Option<OperationFailure>,
    pub persistence_error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopProjectImportJob> for ProjectImportJob {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopProjectImportJob) -> Result<Self, Self::Error> {
        validate_text(&v.id, "job_id", 256)?;
        let sources = v
            .sources
            .into_iter()
            .map(Provider::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let allowed: HashSet<_> = sources.iter().copied().collect();
        if allowed.is_empty() || allowed.len() != sources.len() {
            return Err(ProtocolError::InvalidField("import_sources"));
        }
        let mut seen = HashSet::new();
        let outcomes = v
            .outcomes
            .into_iter()
            .map(|outcome| {
                let outcome = ProjectImportOutcome::try_from(outcome)?;
                if !allowed.contains(&outcome.provider) || !seen.insert(outcome.provider) {
                    return Err(ProtocolError::InvalidField("import_outcome_source"));
                }
                Ok(outcome)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let state = ManagementJobState::from(v.state);
        if state == ManagementJobState::Succeeded
            && (outcomes.len() != sources.len()
                || outcomes.iter().any(|o| o.result.is_err())
                || v.error.is_some())
        {
            return Err(ProtocolError::InvalidField("import_success"));
        }
        if matches!(
            state,
            ManagementJobState::Failed | ManagementJobState::Rejected
        ) && v.error.is_none()
        {
            return Err(ProtocolError::InvalidField("job_failure"));
        }
        if matches!(
            state,
            ManagementJobState::Queued | ManagementJobState::Running
        ) && v.error.is_some()
        {
            return Err(ProtocolError::InvalidField("job_error"));
        }
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            id: v.id,
            revision: v.revision,
            state,
            sources,
            outcomes,
            error: v.error.map(TryInto::try_into).transpose()?,
            persistence_error: v.persistence_error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<ProjectImportJob> for pb::DesktopProjectImportJob {
    fn from(v: ProjectImportJob) -> Self {
        Self {
            identity: Some(v.identity.into()),
            id: v.id,
            revision: v.revision,
            state: v.state.into(),
            sources: v
                .sources
                .into_iter()
                .map(|p| pb::Provider::from(p) as i32)
                .collect(),
            outcomes: v.outcomes.into_iter().map(Into::into).collect(),
            error: v.error.map(Into::into),
            persistence_error: v.persistence_error.map(Into::into),
        }
    }
}
