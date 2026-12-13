//! Owner-authorized Git requests run on the Host's effect worker. A clone joins the
//! catalog on the Host thread after checkout succeeds, even if the client disconnected.
use super::{
    ConnectionId, Principal, Responder, failure, projection::project_id,
    reply_budget::ReplyAllowance,
};
use crate::{host_core::HostCore, workspace_git as git};
use meerkat_protocol::view::{
    ClientReplyPayload, WorkspaceFile, WorkspaceOperation as Op, WorkspaceReply as Reply,
    WorkspaceStatus,
};
use meerkat_service_manager::trusted_directories as trust;
use std::path::{Path, PathBuf};

pub(crate) struct WorkspaceJob {
    config: PathBuf,
    project: Option<PathBuf>,
    needs_directory_grant: bool,
    operation: Op,
}

pub(crate) struct WorkspaceRequest {
    pub(crate) job: Option<WorkspaceJob>,
    id: String,
    reply: Responder,
}

fn path_text(path: PathBuf) -> Result<String, String> {
    path.into_os_string()
        .into_string()
        .map_err(|_| "The workspace path is not UTF-8".into())
}

impl WorkspaceJob {
    pub(crate) fn run(self) -> Result<Reply, String> {
        let config = &self.config;
        let authorize = |path: &Path| trust::authorize(config, path).map_err(|e| e.to_string());
        let dir = match &self.operation {
            Op::Roots => {
                let roots = trust::list(config).map_err(|e| e.to_string())?;
                return Ok(Reply::Roots(
                    roots.into_iter().map(path_text).collect::<Result<_, _>>()?,
                ));
            }
            Op::Clone {
                root,
                name,
                url,
                branch,
            } => {
                let dir = authorize(Path::new(root))?;
                if !trust::list(config)
                    .map_err(|e| e.to_string())?
                    .contains(&dir)
                {
                    return Err("Select a trusted clone destination listed by this Host".into());
                }
                let path = path_text(git::clone_into(&dir, url, name, branch)?)?;
                return Ok(Reply::Cloned {
                    project_id: project_id(&path),
                    path,
                });
            }
            _ => {
                let project = self.project.as_deref().ok_or("No registered project")?;
                if self.needs_directory_grant {
                    authorize(project)?
                } else {
                    project.canonicalize().map_err(|e| e.to_string())?
                }
            }
        };
        // Plain file browsing also works in projects without Git metadata.
        match &self.operation {
            Op::ListDirectory { path, .. } => {
                return git::browse::directory(&dir, path).map(Reply::Directory);
            }
            Op::PreviewFile { path, .. } => {
                return git::browse::preview(&dir, path).map(Reply::Text);
            }
            _ => {}
        }
        // A linked worktree or a redirected .git directory may store writable Git
        // metadata elsewhere. Every storage location must belong to a granted root.
        if self.needs_directory_grant {
            for metadata in git::metadata_dirs(&dir)? {
                authorize(&metadata)?;
            }
        }
        match self.operation {
            Op::FileDiff { path, .. } => git::browse::diff(&dir, &path).map(Reply::Text),
            Op::Status { .. } => {
                let s = git::status(&dir)?;
                Ok(Reply::Status(WorkspaceStatus {
                    branch: s.branch,
                    head: s.head,
                    upstream: s.upstream,
                    ahead: s.ahead,
                    behind: s.behind,
                    remote_url: s.remote_url,
                    worktrees: s
                        .worktrees
                        .into_iter()
                        .filter(|p| !self.needs_directory_grant || authorize(Path::new(p)).is_ok())
                        .collect(),
                    files: s
                        .changes
                        .into_iter()
                        .map(|f| WorkspaceFile {
                            path: f.path,
                            status: f.status,
                        })
                        .collect(),
                }))
            }
            Op::Diff { paths, .. } => {
                let (base, patch) = git::export(&dir, &paths)?;
                Ok(Reply::Patch { base, patch })
            }
            Op::Fetch { .. } => git::fetch(&dir).map(|()| Reply::Message("Fetched".into())),
            Op::Pull { .. } => git::pull(&dir).map(|()| Reply::Message("Pulled".into())),
            Op::Push { .. } => git::push(&dir).map(|()| Reply::Message("Pushed".into())),
            Op::Verify { .. } => git::verify(&dir).map(|()| Reply::Message("Verified".into())),
            Op::Apply { base, patch, .. } => {
                git::apply(&dir, &base, &patch).map(|()| Reply::Message("Applied".into()))
            }
            Op::Roots | Op::Clone { .. } => unreachable!("handled before project lookup"),
            _ => Err("Invalid workspace operation".into()),
        }
    }
}

impl HostCore {
    pub(super) fn start_workspace_request(
        &mut self,
        connection: ConnectionId,
        id: String,
        operation: Op,
        reply: Responder,
        mut allowance: ReplyAllowance,
    ) {
        if !operation.is_github_read() && self.workspace_request.is_some() {
            reply.send(self.reply(
                id,
                failure(
                    "workspace_busy",
                    "Another workspace Git operation is running",
                ),
            ));
            return;
        }
        // The reply is constructed on a bounded worker. Reserve scratch and output
        // before starting a read, while the transport holds its exchange permit.
        let needed = match operation {
            ref op if op.is_github_read() => 8 * 1024 * 1024,
            Op::ListDirectory { .. }
            | Op::PreviewFile { .. }
            | Op::FileDiff { .. }
            | Op::Status { .. }
            | Op::Diff { .. }
            | Op::Roots => 3 * meerkat_protocol::view::MAX_WORKSPACE_PATCH_BYTES,
            _ => 64 * 1024,
        };
        if let Err(refused) = allowance.charge(needed) {
            reply.send(self.reply(id, refused));
            return;
        }
        let project = if let Some(id_on_host) = operation.project_id() {
            let Some(path) = self
                .projects
                .paths()
                .iter()
                .find(|path| project_id(path) == id_on_host)
            else {
                reply.send(self.reply(id, failure("not_found", "No such project on this Host")));
                return;
            };
            Some(PathBuf::from(path))
        } else {
            None
        };
        // The transport authenticates LocalUser from IPC peer credentials. A desktop
        // profile on a paired connection still requires the Host's directory grant.
        let local_user = self
            .client(connection)
            .is_some_and(|c| c.context.principal == Principal::LocalUser);
        let needs_directory_grant =
            !local_user || matches!(operation, Op::Apply { .. } | Op::Clone { .. });
        if operation.is_github_read() {
            let Ok(slot) = self.github_slots.clone().try_acquire_owned() else {
                reply.send(self.reply(
                    id,
                    failure("github_busy", "Too many GitHub reads in progress"),
                ));
                return;
            };
            let identity = self.identity();
            let config = self.config_dir.clone();
            let cache = self.github_cache.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("github-read".into())
                .spawn(move || {
                    let _slot = slot;
                    let payload = match crate::github::read(
                        &config,
                        project.as_deref(),
                        needs_directory_grant,
                        operation,
                        &cache,
                    ) {
                        Ok(result) => ClientReplyPayload::Workspace(Box::new(result)),
                        Err(message) => failure("github_read_failed", &message),
                    };
                    reply.send(meerkat_protocol::view::ClientReply {
                        id,
                        identity,
                        host_now_ms: None,
                        payload,
                    });
                })
            {
                log::error!("Could not start GitHub read: {error}");
            }
            return;
        }
        self.workspace_request = Some(WorkspaceRequest {
            id,
            reply,
            job: Some(WorkspaceJob {
                config: self.config_dir.clone(),
                project,
                needs_directory_grant,
                operation,
            }),
        });
    }

    pub(crate) fn finish_workspace_request(&mut self, result: Result<Reply, String>) {
        let Some(waiting) = self.workspace_request.take() else {
            return;
        };
        let payload = match result {
            Ok(Reply::Cloned { path, .. }) => {
                self.change_projects(true, |list| list.add(&path));
                if let Some(error) = &self.projects_error {
                    failure(
                        "projects_unsaved",
                        &format!(
                            "Cloned into {path}, but could not save the project catalog: {error}"
                        ),
                    )
                } else if let Some(registered) = self
                    .projects
                    .paths()
                    .iter()
                    .find(|p| crate::host_core::same_dir(p, &path))
                {
                    ClientReplyPayload::Workspace(Box::new(Reply::Cloned {
                        project_id: project_id(registered),
                        path,
                    }))
                } else {
                    failure(
                        "project_unavailable",
                        "The cloned project could not be registered",
                    )
                }
            }
            Ok(result) => ClientReplyPayload::Workspace(Box::new(result)),
            Err(error) => failure("workspace_git_failed", &error),
        };
        waiting.reply.send(self.reply(waiting.id, payload));
    }
}
