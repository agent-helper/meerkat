use super::{ProtocolError, validate_text};
use crate::v1 as pb;

// prost conservatively omits Eq for repeated message fields. These wire messages
// contain only integers, booleans, strings and lists of equally comparable messages.
impl Eq for pb::GithubStatus {}
impl Eq for pb::GithubIssues {}
impl Eq for pb::GithubIssue {}
impl Eq for pb::GithubPull {}

pub const MAX_WORKSPACE_PATCH_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BROWSE_TEXT_BYTES: usize = 256 * 1024;
pub type WorkspaceEntry = pb::DesktopWorkspaceEntry;

/// A portable, literal project entry. Reject aliases to metadata and Windows devices.
pub fn workspace_entry_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 255
        && !name.chars().any(char::is_control)
        && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !name.ends_with(['.', ' '])
        && !name.eq_ignore_ascii_case(".git")
        && !name.to_ascii_uppercase().starts_with("GIT~")
        && !matches!(
            stem.as_str(),
            "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|s| {
                matches!(
                    s,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

pub fn workspace_browse_path(path: &str, root_allowed: bool) -> bool {
    (root_allowed && path.is_empty())
        || (path.len() <= 4096 && path.split('/').all(workspace_entry_name))
}

pub const MAX_WORKSPACE_FILES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GithubRepoMode {
    Default,
    MetadataOnly,
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceOperation {
    Roots,
    ListDirectory {
        project_id: String,
        path: String,
    },
    PreviewFile {
        project_id: String,
        path: String,
    },
    FileDiff {
        project_id: String,
        path: String,
    },

    GithubStatus,
    GithubRepo {
        project_id: String,
        mode: GithubRepoMode,
    },
    GithubIssues {
        project_id: String,
        query: String,
        upstream: bool,
    },
    GithubIssue {
        project_id: String,
        number: u32,
        upstream: bool,
    },
    GithubPull {
        project_id: String,
        checkout: String,
    },
    Status {
        project_id: String,
    },
    Fetch {
        project_id: String,
    },
    Pull {
        project_id: String,
    },
    Push {
        project_id: String,
    },
    Verify {
        project_id: String,
    },
    Clone {
        root: String,
        name: String,
        url: String,
        branch: String,
    },
    Diff {
        project_id: String,
        paths: Vec<String>,
    },
    Apply {
        project_id: String,
        base: String,
        patch: Vec<u8>,
    },
}

impl WorkspaceOperation {
    pub fn project_id(&self) -> Option<&str> {
        match self {
            Self::GithubStatus | Self::Roots | Self::Clone { .. } => None,
            Self::ListDirectory { project_id, .. }
            | Self::PreviewFile { project_id, .. }
            | Self::FileDiff { project_id, .. }
            | Self::GithubRepo { project_id, .. }
            | Self::GithubIssues { project_id, .. }
            | Self::GithubIssue { project_id, .. }
            | Self::GithubPull { project_id, .. }
            | Self::Status { project_id }
            | Self::Fetch { project_id }
            | Self::Pull { project_id }
            | Self::Push { project_id }
            | Self::Verify { project_id }
            | Self::Diff { project_id, .. }
            | Self::Apply { project_id, .. } => Some(project_id),
        }
    }

    pub fn is_github_read(&self) -> bool {
        matches!(
            self,
            Self::GithubStatus
                | Self::GithubRepo { .. }
                | Self::GithubIssues { .. }
                | Self::GithubIssue { .. }
                | Self::GithubPull { .. }
        )
    }

    pub fn requires_epoch(&self) -> bool {
        matches!(
            self,
            Self::Fetch { .. }
                | Self::Pull { .. }
                | Self::Push { .. }
                | Self::Clone { .. }
                | Self::Apply { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceFile {
    pub path: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceStatus {
    pub branch: String,
    pub head: String,
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
    pub remote_url: String,
    pub files: Vec<WorkspaceFile>,
    pub worktrees: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceReply {
    GithubStatus(pb::GithubStatus),
    GithubRepo(pb::GithubRepo),
    GithubIssues(pb::GithubIssues),
    GithubIssue(pb::GithubIssue),
    GithubPull(pb::GithubPull),
    Roots(Vec<String>),
    Directory(Vec<WorkspaceEntry>),
    Text(String),
    Status(WorkspaceStatus),
    Message(String),
    Patch { base: String, patch: Vec<u8> },
    Cloned { project_id: String, path: String },
}

fn validate_patch(base: &str, patch: &[u8]) -> Result<(), ProtocolError> {
    if !matches!(base.len(), 40 | 64)
        || !base.bytes().all(|b| b.is_ascii_hexdigit())
        || patch.is_empty()
        || patch.len() > MAX_WORKSPACE_PATCH_BYTES
    {
        return Err(ProtocolError::InvalidField("workspace_patch"));
    }
    Ok(())
}

fn paths(values: &[String]) -> Result<(), ProtocolError> {
    if values.len() > MAX_WORKSPACE_FILES
        || values.iter().map(String::len).sum::<usize>() > MAX_WORKSPACE_PATCH_BYTES
    {
        return Err(ProtocolError::InvalidField("workspace_paths"));
    }
    for value in values {
        validate_text(value, "workspace_path", 32768)?;
    }
    Ok(())
}

impl TryFrom<pb::DesktopWorkspaceOperation> for WorkspaceOperation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorkspaceOperation) -> Result<Self, Self::Error> {
        use pb::desktop_workspace_operation::Operation as O;
        let op = match v
            .operation
            .ok_or(ProtocolError::InvalidField("workspace_operation"))?
        {
            O::GithubStatus(true) => Self::GithubStatus,
            O::GithubStatus(false) => return Err(ProtocolError::InvalidField("github_status")),
            O::GithubRepo(project_id) => Self::GithubRepo {
                project_id,
                mode: if v.github_repo_omit_icon {
                    GithubRepoMode::MetadataOnly
                } else {
                    GithubRepoMode::Default
                },
            },
            O::GithubRepoRefresh(project_id) => Self::GithubRepo {
                project_id,
                mode: GithubRepoMode::Refresh,
            },
            O::GithubIssues(v) => {
                if !v.query.is_empty() {
                    validate_text(&v.query, "github_query", 256)?;
                }
                Self::GithubIssues {
                    project_id: v.project_id,
                    query: v.query,
                    upstream: v.upstream,
                }
            }
            O::GithubIssue(v) => {
                if v.number == 0 {
                    return Err(ProtocolError::InvalidField("github_issue"));
                }
                Self::GithubIssue {
                    project_id: v.project_id,
                    number: v.number,
                    upstream: v.upstream,
                }
            }
            O::GithubPull(v) => {
                if !v.checkout.is_empty() {
                    validate_text(&v.checkout, "github_checkout", 32768)?;
                }
                Self::GithubPull {
                    project_id: v.project_id,
                    checkout: v.checkout,
                }
            }
            O::ListDirectory(v) => {
                if !workspace_browse_path(&v.path, true) {
                    return Err(ProtocolError::InvalidField("workspace_path"));
                }
                Self::ListDirectory {
                    project_id: v.project_id,
                    path: v.path,
                }
            }
            O::PreviewFile(v) => {
                if !workspace_browse_path(&v.path, false) {
                    return Err(ProtocolError::InvalidField("workspace_path"));
                }
                Self::PreviewFile {
                    project_id: v.project_id,
                    path: v.path,
                }
            }
            O::FileDiff(v) => {
                if !workspace_browse_path(&v.path, false) {
                    return Err(ProtocolError::InvalidField("workspace_path"));
                }
                Self::FileDiff {
                    project_id: v.project_id,
                    path: v.path,
                }
            }
            O::Roots(true) => Self::Roots,
            O::Roots(false) => return Err(ProtocolError::InvalidField("workspace_roots")),
            O::Status(project_id) => Self::Status { project_id },
            O::Fetch(project_id) => Self::Fetch { project_id },
            O::Pull(project_id) => Self::Pull { project_id },
            O::Push(project_id) => Self::Push { project_id },
            O::Verify(project_id) => Self::Verify { project_id },
            O::Clone(v) => {
                validate_text(&v.root, "workspace_root", 32768)?;
                validate_text(&v.name, "workspace_name", 255)?;
                validate_text(&v.url, "workspace_url", 8192)?;
                if !v.branch.is_empty() {
                    validate_text(&v.branch, "workspace_branch", 1024)?;
                }
                Self::Clone {
                    root: v.root,
                    name: v.name,
                    url: v.url,
                    branch: v.branch,
                }
            }
            O::Diff(v) => {
                paths(&v.paths)?;
                if v.paths.is_empty() {
                    return Err(ProtocolError::InvalidField("workspace_paths"));
                }
                Self::Diff {
                    project_id: v.project_id,
                    paths: v.paths,
                }
            }
            O::Apply(v) => {
                let p = v
                    .patch
                    .ok_or(ProtocolError::InvalidField("workspace_patch"))?;
                validate_patch(&p.base, &p.patch)?;
                Self::Apply {
                    project_id: v.project_id,
                    base: p.base,
                    patch: p.patch,
                }
            }
        };
        if let Some(id) = op.project_id() {
            validate_text(id, "project_id", 32768)?;
        }
        Ok(op)
    }
}
impl From<WorkspaceOperation> for pb::DesktopWorkspaceOperation {
    fn from(v: WorkspaceOperation) -> Self {
        use WorkspaceOperation as W;
        use pb::desktop_workspace_operation::Operation as O;
        Self {
            github_repo_omit_icon: matches!(
                &v,
                W::GithubRepo {
                    mode: GithubRepoMode::MetadataOnly,
                    ..
                }
            ),
            operation: Some(match v {
                W::GithubStatus => O::GithubStatus(true),
                W::GithubRepo { project_id, mode } => match mode {
                    GithubRepoMode::Default | GithubRepoMode::MetadataOnly => {
                        O::GithubRepo(project_id)
                    }
                    GithubRepoMode::Refresh => O::GithubRepoRefresh(project_id),
                },
                W::GithubIssues {
                    project_id,
                    query,
                    upstream,
                } => O::GithubIssues(pb::GithubIssueSearch {
                    project_id,
                    query,
                    upstream,
                }),
                W::GithubIssue {
                    project_id,
                    number,
                    upstream,
                } => O::GithubIssue(pb::GithubIssueLookup {
                    project_id,
                    number,
                    upstream,
                }),
                W::GithubPull {
                    project_id,
                    checkout,
                } => O::GithubPull(pb::GithubPullLookup {
                    project_id,
                    checkout,
                }),
                W::ListDirectory { project_id, path } => {
                    O::ListDirectory(pb::DesktopWorkspacePath { project_id, path })
                }
                W::PreviewFile { project_id, path } => {
                    O::PreviewFile(pb::DesktopWorkspacePath { project_id, path })
                }
                W::FileDiff { project_id, path } => {
                    O::FileDiff(pb::DesktopWorkspacePath { project_id, path })
                }
                W::Roots => O::Roots(true),
                W::Status { project_id } => O::Status(project_id),
                W::Fetch { project_id } => O::Fetch(project_id),
                W::Pull { project_id } => O::Pull(project_id),
                W::Push { project_id } => O::Push(project_id),
                W::Verify { project_id } => O::Verify(project_id),
                W::Clone {
                    root,
                    name,
                    url,
                    branch,
                } => O::Clone(pb::DesktopWorkspaceClone {
                    root,
                    name,
                    url,
                    branch,
                }),
                W::Diff { project_id, paths } => {
                    O::Diff(pb::DesktopWorkspaceDiff { project_id, paths })
                }
                W::Apply {
                    project_id,
                    base,
                    patch,
                } => O::Apply(pb::DesktopWorkspaceApply {
                    project_id,
                    patch: Some(pb::DesktopWorkspacePatch { base, patch }),
                }),
            }),
        }
    }
}

impl From<WorkspaceReply> for pb::DesktopWorkspaceReply {
    fn from(v: WorkspaceReply) -> Self {
        use WorkspaceReply as W;
        use pb::desktop_workspace_reply::Result as R;
        Self {
            result: Some(match v {
                W::GithubStatus(v) => R::GithubStatus(v),
                W::GithubRepo(v) => R::GithubRepo(v),
                W::GithubIssues(v) => R::GithubIssues(v),
                W::GithubIssue(v) => R::GithubIssue(v),
                W::GithubPull(v) => R::GithubPull(v),
                W::Directory(entries) => R::Directory(pb::DesktopWorkspaceDirectory { entries }),
                W::Text(text) => R::Text(text),
                W::Roots(roots) => R::Roots(pb::DesktopWorkspaceRoots { roots }),
                W::Status(s) => R::Status(pb::DesktopWorkspaceStatus {
                    branch: s.branch,
                    head: s.head,
                    upstream: s.upstream,
                    ahead: s.ahead,
                    behind: s.behind,
                    remote_url: s.remote_url,
                    worktrees: s.worktrees,
                    files: s
                        .files
                        .into_iter()
                        .map(|f| pb::DesktopWorkspaceFile {
                            path: f.path,
                            status: f.status,
                        })
                        .collect(),
                }),
                W::Message(text) => R::Message(text),
                W::Patch { base, patch } => R::Patch(pb::DesktopWorkspacePatch { base, patch }),
                W::Cloned { project_id, path } => {
                    R::Cloned(pb::DesktopWorkspaceCloned { project_id, path })
                }
            }),
        }
    }
}
impl TryFrom<pb::DesktopWorkspaceReply> for WorkspaceReply {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorkspaceReply) -> Result<Self, Self::Error> {
        use pb::desktop_workspace_reply::Result as R;
        Ok(
            match v
                .result
                .ok_or(ProtocolError::InvalidField("workspace_result"))?
            {
                R::GithubStatus(v) => {
                    super::github::status(&v)?;
                    Self::GithubStatus(v)
                }
                R::GithubRepo(v) => {
                    super::github::repo(&v)?;
                    Self::GithubRepo(v)
                }
                R::GithubIssues(v) => {
                    super::github::issues(&v)?;
                    Self::GithubIssues(v)
                }
                R::GithubIssue(v) => {
                    super::github::issue(&v)?;
                    Self::GithubIssue(v)
                }
                R::GithubPull(v) => {
                    super::github::pull(&v)?;
                    Self::GithubPull(v)
                }
                R::Directory(v) => {
                    let mut names = std::collections::HashSet::new();
                    if v.entries.len() > MAX_WORKSPACE_FILES
                        || !v
                            .entries
                            .iter()
                            .all(|e| workspace_entry_name(&e.name) && names.insert(e.name.as_str()))
                    {
                        return Err(ProtocolError::InvalidField("workspace_entries"));
                    }
                    Self::Directory(v.entries)
                }
                R::Text(text) => {
                    if text.len() > MAX_BROWSE_TEXT_BYTES || text.contains('\0') {
                        return Err(ProtocolError::InvalidField("workspace_text"));
                    }
                    Self::Text(text)
                }
                R::Roots(v) => {
                    paths(&v.roots)?;
                    Self::Roots(v.roots)
                }
                R::Message(text) => {
                    validate_text(&text, "workspace_message", 8192)?;
                    Self::Message(text)
                }
                R::Cloned(v) => {
                    validate_text(&v.project_id, "project_id", 32768)?;
                    validate_text(&v.path, "workspace_path", 32768)?;
                    Self::Cloned {
                        project_id: v.project_id,
                        path: v.path,
                    }
                }
                R::Patch(v) => {
                    validate_patch(&v.base, &v.patch)?;
                    Self::Patch {
                        base: v.base,
                        patch: v.patch,
                    }
                }
                R::Status(s) => {
                    for v in [&s.branch, &s.head, &s.upstream, &s.remote_url] {
                        if !v.is_empty() {
                            validate_text(v, "workspace_ref", 8192)?;
                        }
                    }
                    paths(&s.worktrees)?;
                    if s.files.len() > MAX_WORKSPACE_FILES {
                        return Err(ProtocolError::InvalidField("workspace_files"));
                    }
                    let mut files = Vec::with_capacity(s.files.len());
                    for f in s.files {
                        validate_text(&f.path, "workspace_path", 32768)?;
                        validate_text(&f.status, "workspace_status", 32)?;
                        files.push(WorkspaceFile {
                            path: f.path,
                            status: f.status,
                        });
                    }
                    Self::Status(WorkspaceStatus {
                        branch: s.branch,
                        head: s.head,
                        upstream: s.upstream,
                        ahead: s.ahead,
                        behind: s.behind,
                        remote_url: s.remote_url,
                        worktrees: s.worktrees,
                        files,
                    })
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsing_round_trips_literal_paths_and_bounded_results() {
        for op in [
            WorkspaceOperation::ListDirectory {
                project_id: "project".into(),
                path: String::new(),
            },
            WorkspaceOperation::PreviewFile {
                project_id: "project".into(),
                path: "src/雪.txt".into(),
            },
            WorkspaceOperation::FileDiff {
                project_id: "project".into(),
                path: "src/main.rs".into(),
            },
        ] {
            assert!(!op.requires_epoch());
            assert_eq!(
                WorkspaceOperation::try_from(pb::DesktopWorkspaceOperation::from(op.clone()))
                    .unwrap(),
                op
            );
        }
        for path in [
            "",
            "..",
            ".git/HEAD",
            "foo//bar",
            "foo/../bar",
            "GIT~1/config",
            "COM1.log",
            "NUL .txt",
            "D:/file",
            "sub\\file",
            "//server/file",
        ] {
            let wire = pb::DesktopWorkspaceOperation::from(WorkspaceOperation::PreviewFile {
                project_id: "project".into(),
                path: path.into(),
            });
            assert!(WorkspaceOperation::try_from(wire).is_err(), "{path}");
        }
        let list = WorkspaceReply::Directory(vec![WorkspaceEntry {
            name: "source".into(),
            directory: true,
        }]);
        assert_eq!(
            WorkspaceReply::try_from(pb::DesktopWorkspaceReply::from(list.clone())).unwrap(),
            list
        );
        let invalid = WorkspaceReply::Directory(vec![WorkspaceEntry {
            name: "../outside".into(),
            directory: true,
        }]);
        assert!(WorkspaceReply::try_from(pb::DesktopWorkspaceReply::from(invalid)).is_err());
        let entry = WorkspaceEntry {
            name: "src".into(),
            directory: true,
        };
        let duplicate = WorkspaceReply::Directory(vec![entry.clone(), entry]);
        assert!(WorkspaceReply::try_from(pb::DesktopWorkspaceReply::from(duplicate)).is_err());
        let oversized = WorkspaceReply::Text("a".repeat(MAX_BROWSE_TEXT_BYTES + 1));
        assert!(WorkspaceReply::try_from(pb::DesktopWorkspaceReply::from(oversized)).is_err());
    }

    #[test]
    fn github_repo_modes_preserve_the_legacy_read_and_round_trip() {
        use pb::desktop_workspace_operation::Operation as O;
        for (mode, wire) in [
            (GithubRepoMode::Default, O::GithubRepo("toy".into())),
            (GithubRepoMode::MetadataOnly, O::GithubRepo("toy".into())),
            (GithubRepoMode::Refresh, O::GithubRepoRefresh("toy".into())),
        ] {
            let op = WorkspaceOperation::GithubRepo {
                project_id: "toy".into(),
                mode,
            };
            let encoded = pb::DesktopWorkspaceOperation::from(op.clone());
            assert_eq!(encoded.operation, Some(wire));
            assert_eq!(
                encoded.github_repo_omit_icon,
                mode == GithubRepoMode::MetadataOnly
            );
            assert_eq!(WorkspaceOperation::try_from(encoded).unwrap(), op);
        }
    }

    #[test]
    fn workspace_commands_round_trip_and_validate_transfer_bounds() {
        let project_id = "remote-project".to_owned();
        let base = "1".repeat(40);
        let apply = WorkspaceOperation::Apply {
            project_id: project_id.clone(),
            base: base.clone(),
            patch: vec![0, 10, 255],
        };
        let encoded = pb::DesktopWorkspaceOperation::from(apply.clone());
        assert_eq!(WorkspaceOperation::try_from(encoded).unwrap(), apply);
        assert!(apply.requires_epoch());

        let oversized = WorkspaceOperation::Apply {
            project_id: project_id.clone(),
            base,
            patch: vec![0; MAX_WORKSPACE_PATCH_BYTES + 1],
        };
        assert!(
            WorkspaceOperation::try_from(pb::DesktopWorkspaceOperation::from(oversized)).is_err()
        );
        let empty = WorkspaceOperation::Diff {
            project_id,
            paths: Vec::new(),
        };
        assert!(WorkspaceOperation::try_from(pb::DesktopWorkspaceOperation::from(empty)).is_err());
        let patch = WorkspaceReply::Patch {
            base: "1".repeat(40),
            patch: vec![255, 0, 10],
        };
        assert_eq!(
            WorkspaceReply::try_from(pb::DesktopWorkspaceReply::from(patch.clone())).unwrap(),
            patch
        );
    }
}
