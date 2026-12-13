//! Transient read-only browser for one authenticated workspace location.
use super::{Binding, HostId, Op, State, Task, WorkspaceReply};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug)]
pub(crate) enum Browse {
    Open(u64, Binding),
    Close,
    Files,
    Changes,
    Toggle(String),
    Preview(String),
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Read {
    Directory(String),
    Changes,
    Text(String, bool),
}

#[derive(Clone)]
pub(crate) struct Row {
    pub path: String,
    pub label: String,
    pub depth: usize,
    pub folder: bool,
    pub expanded: bool,
}

pub(crate) struct Document {
    pub text: String,
    pub lines: Vec<usize>,
    pub widest_line: Option<usize>,
}

impl Document {
    fn new(text: String) -> Self {
        let mut offset = 0;
        let lines: Vec<_> = text
            .split_inclusive('\n')
            .map(|line| {
                let start = offset;
                offset += line.len();
                start
            })
            .collect();
        let widest_line = crate::ui_support::preview::widest_line(&text, &lines);
        Self {
            text,
            lines,
            widest_line,
        }
    }
}

pub(crate) struct Browser {
    pub workspace: u64,
    pub binding: Binding,
    pub changes: bool,
    pub rows: Arc<[Row]>,
    pub selected: Option<String>,
    pub document: Option<Arc<Document>>,
    pub error: Option<String>,
    directories: HashMap<String, Vec<meerkat_protocol::view::WorkspaceEntry>>,
    pending: HashMap<Read, u64>,
}

impl Browser {
    pub fn loading(&self) -> bool {
        !self.pending.is_empty()
    }

    fn tree(&mut self) {
        let mut rows = Vec::new();
        if let Some(entries) = self.directories.get("") {
            // Push individual siblings in reverse, then descend before the next sibling.
            let mut pending = entries.iter().rev().map(|e| ("", 0, e)).collect::<Vec<_>>();
            while let Some((parent, depth, entry)) = pending.pop() {
                let path = if parent.is_empty() {
                    entry.name.clone()
                } else {
                    format!("{parent}/{}", entry.name)
                };
                let children = self.directories.get_key_value(&path);
                rows.push(Row {
                    path,
                    label: entry.name.clone(),
                    depth,
                    folder: entry.directory,
                    expanded: children.is_some(),
                });
                if let Some((parent, children)) = children {
                    pending.extend(
                        children
                            .iter()
                            .rev()
                            .map(|e| (parent.as_str(), depth + 1, e)),
                    );
                }
            }
        }
        self.rows = rows.into();
    }

    pub(super) fn finish(&mut self, id: u64, read: Read, result: Result<WorkspaceReply, String>) {
        if self.pending.get(&read) != Some(&id) {
            return;
        }
        self.pending.remove(&read);
        match (read, result) {
            (Read::Directory(path), Ok(WorkspaceReply::Directory(entries))) => {
                self.directories.insert(path, entries);
                self.tree();
            }
            (Read::Changes, Ok(WorkspaceReply::Status(status))) => {
                self.rows = status
                    .files
                    .into_iter()
                    .map(|file| Row {
                        label: format!("{}  {}", file.status, file.path),
                        path: file.path,
                        depth: 0,
                        folder: false,
                        expanded: false,
                    })
                    .collect();
            }
            (Read::Text(_, _), Ok(WorkspaceReply::Text(text))) => {
                self.document = Some(Arc::new(Document::new(text)))
            }
            (_, Err(error)) => self.error = Some(error),
            _ => self.error = Some("Unexpected Host response".into()),
        }
    }
}

impl State {
    pub(super) fn browse_workspace(&mut self, action: Browse) {
        if matches!(action, Browse::Close) {
            self.workspace_git.browser = None;
            self.workspace_git
                .queued
                .retain(|job| !matches!(job.task, Task::Browse(..)));
            return;
        }
        if let Browse::Open(workspace, binding) = &action {
            self.workspace_git.browser = Some(Browser {
                workspace: *workspace,
                binding: binding.clone(),
                changes: false,
                rows: Arc::default(),
                selected: None,
                document: None,
                error: None,
                directories: HashMap::new(),
                pending: HashMap::new(),
            });
        }
        let Some(browser) = &mut self.workspace_git.browser else {
            return;
        };
        let read = match action {
            Browse::Close => unreachable!("handled before browser lookup"),
            Browse::Files | Browse::Changes | Browse::Refresh | Browse::Open(..) => {
                match action {
                    Browse::Changes => browser.changes = true,
                    Browse::Files => browser.changes = false,
                    _ => {}
                }
                browser.selected = None;
                browser.document = None;
                browser.rows = Arc::default();
                browser.directories.clear();
                browser.pending.clear();
                if browser.changes {
                    Read::Changes
                } else {
                    Read::Directory(String::new())
                }
            }
            Browse::Toggle(path) => {
                if browser.directories.remove(&path).is_some() {
                    let descendants = format!("{path}/");
                    browser
                        .directories
                        .retain(|key, _| !key.starts_with(&descendants));
                    browser.pending.retain(
                        |read, _| !matches!(read,Read::Directory(p) if p.starts_with(&descendants)),
                    );
                    browser.tree();
                    return;
                }
                let read = Read::Directory(path);
                if browser.pending.contains_key(&read) {
                    return;
                }
                read
            }
            Browse::Preview(path) => {
                browser
                    .pending
                    .retain(|read, _| !matches!(read, Read::Text(..)));
                browser.selected = Some(path.clone());
                browser.document = None;
                Read::Text(path, browser.changes)
            }
        };
        let (host, project) = browser.binding.key();
        let host = HostId::new(host).expect("workspace binding has a valid Host");
        let project_id = project.to_owned();
        let op = match &read {
            Read::Directory(path) => Op::ListDirectory {
                project_id,
                path: path.clone(),
            },
            Read::Changes => Op::Status { project_id },
            Read::Text(path, false) => Op::PreviewFile {
                project_id,
                path: path.clone(),
            },
            Read::Text(path, true) => Op::FileDiff {
                project_id,
                path: path.clone(),
            },
        };
        browser.error = None;
        let id = self.workspace_git.browser_revision.wrapping_add(1);
        self.workspace_git.browser_revision = id;
        browser.pending.insert(read.clone(), id);
        self.workspace_git
            .queued
            .retain(|job| !matches!(&job.task, Task::Browse(id,read) if browser.pending.get(read) != Some(id)));
        self.queue_workspace_git(host, op, Task::Browse(id, read));
    }
}
