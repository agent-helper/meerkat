//! Tracks user-initiated workspace operations on authenticated Host connections.
pub(crate) mod browser;
use super::{SettingsPage, State, settings::Asked};
use crate::hosts::Ticket;
use meerkat::config::project_workspaces::{Binding, Edit};
use meerkat_client::ConnectionState;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, Epoch, HostId, ProjectOperation, WorkspaceOperation as Op,
    WorkspaceReply, WorkspaceStatus,
};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Command {
    Refresh,
    Fetch,
    Pull,
    Push,
    Verify,
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Browse(browser::Browse),
    Command(u64, Binding, Command),
    RefreshAll(u64),
    FetchAll(u64),
    ClearLog(u64),
    Roots(HostId),
    Clone {
        workspace: u64,
        project: u64,
        host: HostId,
        root: String,
        name: String,
        url: String,
        branch: String,
    },
    Copy {
        workspace: u64,
        source: Binding,
        files: Vec<String>,
        targets: Vec<Binding>,
    },
}
#[derive(Clone, Debug)]
enum Task {
    Browse(u64, browser::Read),
    Roots,
    Status(Binding),
    Command(u64, Binding),
    Clone {
        workspace: u64,
        project: u64,
        name: String,
    },
    Export {
        workspace: u64,
        source: Binding,
        targets: Vec<Binding>,
    },
}
enum Request {
    Single(Op),
    Apply {
        project_id: String,
        base: String,
        patch: Arc<[u8]>,
    },
}
struct Queued {
    host: HostId,
    epoch: Epoch,
    request: Request,
    task: Task,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogEntry {
    pub text: String,
    pub is_error: bool,
}

#[derive(Default)]
pub(crate) struct WorkspaceGit {
    pub browser: Option<browser::Browser>,
    browser_revision: u64,
    pub statuses: HashMap<Binding, WorkspaceStatus>,
    pub roots: HashMap<HostId, Vec<String>>,
    pub errors: HashMap<Binding, String>,
    pub log: HashMap<u64, VecDeque<LogEntry>>,
    pub root_errors: HashMap<HostId, String>,
    pending: Vec<(Ticket, HostId, Task)>,
    queued: VecDeque<Queued>,
    page: Option<(u64, u64)>,
}
impl WorkspaceGit {
    pub fn busy(&self, binding: &Binding) -> bool {
        self.pending
            .iter()
            .map(|(_, _, t)| t)
            .chain(self.queued.iter().map(|q| &q.task))
            .any(|task| matches!(task, Task::Command(_, item)|Task::Status(item)|Task::Export { source:item, .. } if item==binding))
    }
    pub(super) fn reconnected(&mut self, host: &HostId) {
        self.page = None;
        if self
            .browser
            .as_ref()
            .is_some_and(|b| b.binding.key().0 == host.as_str())
        {
            self.browser = None;
        }
        self.roots.remove(host);
        self.root_errors.remove(host);
        self.statuses
            .retain(|binding, _| binding.key().0 != host.as_str());
    }
    fn report(&mut self, workspace: u64, text: String, is_error: bool) {
        let log = self.log.entry(workspace).or_default();
        log.push_front(LogEntry { text, is_error });
        log.truncate(256);
    }
}

impl State {
    pub(crate) fn workspace_online(&self, host: &HostId) -> bool {
        self.hosts
            .slot(host)
            .is_some_and(|s| s.connection_state == ConnectionState::Connected)
    }
    pub(crate) fn workspace_owner(&self, host: &HostId) -> bool {
        self.workspace_online(host)
            && self.hosts.slot(host).is_some_and(|slot| {
                slot.client.welcome.role == meerkat_protocol::view::DeviceRole::Owner
            })
    }
    pub(crate) fn workspace_error_text(&self, error: &str) -> String {
        if error.contains("invalid or missing field: project_operation")
            || error.contains("invalid or missing field: workspace_operation")
        {
            self.locale().text("This Host does not recognize workspace Git requests. Update its Host service and reconnect.", "此主机无法识别工作区 Git 请求，请更新该主机的 Host 服务并重新连接。").to_owned()
        } else {
            error.to_owned()
        }
    }
    fn workspace_failure(&mut self, host: &HostId, task: Task, error: String) {
        let error = self.workspace_error_text(&error);
        let (workspace, context) = match task {
            Task::Browse(id, read) => {
                if let Some(browser) = &mut self.workspace_git.browser {
                    browser.finish(id, read, Err(error));
                }
                return;
            }
            Task::Roots => {
                self.workspace_git.roots.remove(host);
                self.workspace_git.root_errors.insert(host.clone(), error);
                return;
            }
            Task::Status(binding) => {
                self.workspace_git.statuses.remove(&binding);
                self.workspace_git.errors.insert(binding, error);
                return;
            }
            Task::Clone {
                workspace, name, ..
            } => (workspace, name),
            Task::Command(workspace, binding)
            | Task::Export {
                workspace,
                source: binding,
                ..
            } => (
                workspace,
                meerkat_presentation::paths::plain_path(binding.path()),
            ),
        };
        let name = self
            .used_hosts()
            .into_iter()
            .find(|h| h.known_id() == Some(host))
            .map(|h| h.name)
            .unwrap_or_else(|| self.locale().text("Host", "主机").to_owned());
        self.workspace_git
            .report(workspace, format!("{name} · {context} · {error}"), true);
    }
    fn queue_workspace_git(&mut self, host: HostId, op: Op, task: Task) {
        self.enqueue_git_request(host, Request::Single(op), task);
    }
    fn enqueue_git_request(&mut self, host: HostId, request: Request, task: Task) {
        let Some(slot) = self
            .hosts
            .slot(&host)
            .filter(|s| s.connection_state == ConnectionState::Connected)
        else {
            self.workspace_failure(
                &host,
                task,
                self.locale().text("Host disconnected", "主机已断开").into(),
            );
            return;
        };
        self.workspace_git.queued.push_back(Queued {
            host,
            epoch: slot.client.epoch().clone(),
            request,
            task,
        });
    }
    fn start_git_requests(&mut self) {
        let mut busy: std::collections::HashSet<_> = self
            .workspace_git
            .pending
            .iter()
            .map(|(_, id, _)| id.clone())
            .collect();
        for job in std::mem::take(&mut self.workspace_git.queued) {
            if busy.contains(&job.host) {
                self.workspace_git.queued.push_back(job);
                continue;
            }
            let op = match job.request {
                Request::Single(op) => op,
                Request::Apply {
                    project_id,
                    base,
                    patch,
                } => Op::Apply {
                    project_id,
                    base,
                    patch: patch.to_vec(),
                },
            };
            match self.hosts.submit_from(
                &job.host,
                ClientOperation::Projects(ProjectOperation::Workspace(op)),
                &job.epoch,
            ) {
                Ok(ticket) => {
                    busy.insert(job.host.clone());
                    self.workspace_git
                        .pending
                        .push((ticket, job.host, job.task));
                }
                Err(e) => self.workspace_failure(&job.host, job.task, format!("{e:?}")),
            }
        }
    }
    pub(super) fn workspace_git_action(&mut self, action: Action) {
        match action {
            Action::Browse(action) => self.browse_workspace(action),
            Action::RefreshAll(workspace) => {
                let bindings: Vec<_> = self
                    .config
                    .project_workspaces
                    .get(workspace)
                    .into_iter()
                    .flat_map(|w| w.projects())
                    .flat_map(|p| p.bindings())
                    .cloned()
                    .collect();
                for binding in bindings {
                    if HostId::new(binding.key().0).is_ok_and(|id| self.workspace_owner(&id)) {
                        self.workspace_git_action(Action::Command(
                            workspace,
                            binding,
                            Command::Refresh,
                        ));
                    }
                }
            }
            Action::FetchAll(workspace) => {
                let bindings: Vec<_> = self
                    .config
                    .project_workspaces
                    .get(workspace)
                    .into_iter()
                    .flat_map(|w| w.projects())
                    .flat_map(|p| p.bindings())
                    .cloned()
                    .collect();
                for binding in bindings {
                    let has_remote = self
                        .workspace_git
                        .statuses
                        .get(&binding)
                        .is_some_and(|s| !s.remote_url.is_empty());
                    if has_remote
                        && HostId::new(binding.key().0).is_ok_and(|id| self.workspace_owner(&id))
                    {
                        self.workspace_git_action(Action::Command(
                            workspace,
                            binding,
                            Command::Fetch,
                        ));
                    }
                }
            }
            Action::ClearLog(workspace) => {
                self.workspace_git.log.remove(&workspace);
            }
            Action::Roots(host) => {
                if !self
                    .workspace_git
                    .queued
                    .iter()
                    .any(|q| q.host == host && matches!(q.task, Task::Roots))
                    && !self
                        .workspace_git
                        .pending
                        .iter()
                        .any(|(_, id, t)| id == &host && matches!(t, Task::Roots))
                {
                    self.workspace_git.root_errors.remove(&host);
                    self.workspace_git.roots.remove(&host);
                    self.queue_workspace_git(host, Op::Roots, Task::Roots);
                }
            }
            Action::Clone {
                workspace,
                project,
                host,
                root,
                name,
                url,
                branch,
            } => {
                if !self
                    .workspace_git
                    .roots
                    .get(&host)
                    .is_some_and(|roots| roots.contains(&root))
                {
                    return;
                }
                self.queue_workspace_git(
                    host,
                    Op::Clone {
                        root,
                        name: name.clone(),
                        url,
                        branch,
                    },
                    Task::Clone {
                        workspace,
                        project,
                        name,
                    },
                );
            }
            Action::Command(workspace, binding, command) => {
                if self.workspace_git.busy(&binding) {
                    return;
                }
                let Ok(host) = HostId::new(binding.key().0) else {
                    return;
                };
                let project_id = binding.key().1.to_owned();
                let op = match command {
                    Command::Refresh => Op::Status { project_id },
                    Command::Fetch => Op::Fetch { project_id },
                    Command::Pull => Op::Pull { project_id },
                    Command::Push => Op::Push { project_id },
                    Command::Verify => Op::Verify { project_id },
                };
                let task = if matches!(command, Command::Refresh) {
                    Task::Status(binding)
                } else {
                    Task::Command(workspace, binding)
                };
                self.queue_workspace_git(host, op, task);
            }
            Action::Copy {
                workspace,
                source,
                targets,
                files,
            } => {
                let Ok(source_host) = HostId::new(source.key().0) else {
                    return;
                };
                if !self.workspace_owner(&source_host) || targets.is_empty() || files.is_empty() {
                    return;
                }
                self.queue_workspace_git(
                    source_host,
                    Op::Diff {
                        project_id: source.key().1.into(),
                        paths: files,
                    },
                    Task::Export {
                        workspace,
                        source,
                        targets,
                    },
                );
            }
        }
    }
    pub(super) fn sync_workspace_git(&mut self) {
        if self.workspace_git.page.is_some() || self.settings_open {
            let page = if self.settings_open
                && let SettingsPage::Workspace(id) = self.settings_page()
            {
                Some((id, self.project_workspaces_revision))
            } else {
                None
            };
            if page != self.workspace_git.page {
                self.workspace_git.page = page;
                if let Some((id, _)) = page {
                    let bindings = self
                        .config
                        .project_workspaces
                        .get(id)
                        .into_iter()
                        .flat_map(|w| w.projects())
                        .flat_map(|p| p.bindings())
                        .cloned()
                        .collect::<Vec<_>>();
                    for binding in bindings {
                        if HostId::new(binding.key().0).is_ok_and(|id| self.workspace_owner(&id)) {
                            self.workspace_git_action(Action::Command(
                                id,
                                binding,
                                Command::Refresh,
                            ));
                        }
                    }
                }
            }
        }
        let pending = std::mem::take(&mut self.workspace_git.pending);
        for (ticket, host, task) in pending {
            let reply = match self.asked(ticket) {
                Some(Asked::Waiting) => {
                    self.workspace_git.pending.push((ticket, host, task));
                    continue;
                }
                Some(Asked::Answered(ClientReplyPayload::Workspace(reply))) => {
                    Ok(reply.as_ref().clone())
                }
                Some(Asked::Failed(f)) => Err(f.message.clone()),
                Some(Asked::Error(e)) => Err(e.to_owned()),
                Some(Asked::NotSent(e)) => Err(format!("{e:?}")),
                _ => Err(self
                    .locale()
                    .text(
                        "Outcome unknown; refresh before retrying.",
                        "结果未知，请刷新后再重试。",
                    )
                    .into()),
            };
            self.hosts.forget_operation(ticket);
            match (task, reply) {
                (Task::Browse(id, read), Ok(reply)) => {
                    if let Some(browser) = &mut self.workspace_git.browser {
                        browser.finish(id, read, Ok(reply));
                    }
                }
                (Task::Roots, Ok(WorkspaceReply::Roots(roots))) => {
                    self.workspace_git.root_errors.remove(&host);
                    self.workspace_git.roots.insert(host, roots);
                }
                (Task::Status(binding), Ok(WorkspaceReply::Status(status))) => {
                    self.workspace_git.errors.remove(&binding);
                    self.workspace_git.statuses.insert(binding, status);
                }
                (
                    Task::Clone {
                        workspace, project, ..
                    },
                    Ok(WorkspaceReply::Cloned { project_id, path }),
                ) => {
                    self.workspace_git.report(
                        workspace,
                        format!("Clone · {}", meerkat_presentation::paths::plain_path(&path)),
                        false,
                    );
                    self.edit_project_workspace(Edit::Attach {
                        workspace,
                        project,
                        bindings: vec![Binding::new(host, project_id, path)],
                    });
                    if let Some(e) = self.project_workspace_error.clone() {
                        self.workspace_git.report(workspace, e, true);
                    }
                }
                (
                    Task::Export {
                        workspace, targets, ..
                    },
                    Ok(WorkspaceReply::Patch { base, patch }),
                ) => {
                    let patch: Arc<[u8]> = patch.into();
                    for target in targets {
                        let Ok(id) = HostId::new(target.key().0) else {
                            continue;
                        };
                        self.enqueue_git_request(
                            id,
                            Request::Apply {
                                project_id: target.key().1.into(),
                                base: base.clone(),
                                patch: patch.clone(),
                            },
                            Task::Command(workspace, target),
                        );
                    }
                }
                (Task::Command(workspace, binding), Ok(WorkspaceReply::Message(message))) => {
                    self.workspace_git.report(
                        workspace,
                        format!(
                            "{} · {message}",
                            meerkat_presentation::paths::plain_path(binding.path())
                        ),
                        false,
                    );
                    self.workspace_git_action(Action::Command(
                        workspace,
                        binding,
                        Command::Refresh,
                    ));
                }
                (task, Err(error)) => self.workspace_failure(&host, task, error),
                (task, Ok(_)) => self.workspace_failure(
                    &host,
                    task,
                    self.locale()
                        .text("Unexpected Host response", "主机响应异常")
                        .into(),
                ),
            }
        }
        self.start_git_requests();
    }
}
