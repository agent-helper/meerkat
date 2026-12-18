//! What the Host's own work reports back ([`Input`]): its Agents' workers, watchers, reads
//! and threads. Clients reach the Host over the protocol (see [`crate::application`]), never
//! through here.

use crate::agent_chat::{ConversationId, Update};
use crate::integrations::{Agent, Status, Task};
use crate::session_marks::Key;
use crate::{
    agent_history::Loaded,
    attention::HookEvent,
    daemon::DaemonSnapshot,
    domain::{ModelOption, ProviderEvent},
    live::LiveSnapshot,
    remote::{RemoteEvent, control::Job, updates::history::HistoryChange},
    runtime::{Provider, ResolvedRuntime},
};
use std::{collections::HashMap, path::PathBuf, time::Instant};

/// What the Host's own work reports back: its Agents' workers, watchers, reads and threads.
/// Private to the Host, which takes it on its own thread (see [`crate::host`]).
#[derive(Debug)]
pub enum Input {
    AgentEvent(ProviderEvent),
    AgentUpdate(Update),
    /// What runs in other processes changed: Claude Code terminals, held Codex threads.
    LiveChanged(LiveSnapshot),
    /// Codex's shared daemon was reached or lost, or its threads or their status changed.
    DaemonChanged(DaemonSnapshot),
    CodexTitlesChanged(HashMap<String, String>),
    /// Session history changed on disk (see `HistoryWatch`), no later than the instant.
    HistoryChanged(HistoryChange, Instant),
    AgentHistoryLoaded(Loaded),
    AntigravitySaved(usize, Result<crate::agent_history::Session, String>),
    /// What a read of an Agent's models found.
    ModelsRead(Provider, Result<Vec<ModelOption>, String>),
    /// What a read of an Agent's account usage in a process of its own found.
    AccountUsageRead(
        Provider,
        Result<meerkat_protocol::view::AccountUsage, String>,
    ),
    /// What the read of a protocol client's file preview under this ticket found, unparsed.
    FilePreviewRead(u64, Box<crate::preview::RawPreview>),
    /// What the read of the image file a protocol client's preview links to found.
    FilePreviewImageRead(u64, Box<crate::preview::ImageFile>),
    RuntimeDetected(Provider, u64, Result<ResolvedRuntime, String>),
    HostToolDetected(
        crate::runtime::host_tools::HostTool,
        u64,
        Result<
            crate::runtime::host_tools::ResolvedHostTool,
            crate::runtime::host_tools::HostToolError,
        >,
    ),
    RuntimeDetectionFinished,
    /// The listed project folders that no longer exist, as the check of this generation
    /// found.
    ProjectsChecked(u64, std::collections::BTreeSet<String>),
    /// The result of the owner Git request currently running.
    WorkspaceGit(Box<Result<meerkat_protocol::view::WorkspaceReply, String>>),
    /// What an import found per source, or why it could not.
    ProjectsImported(
        Vec<(
            crate::projects::ProjectSource,
            Result<crate::projects::Imported, String>,
        )>,
    ),
    LoginEnvCaptured(Result<(), String>),
    /// A hook report from `link.sock`, located where its session runs.
    Hook(HookEvent),
    /// The timer of this session's Codex approval with this sequence number elapsed.
    AttentionDue(Key, u64),
    /// An install, removal or check of this kind ended with the plugin in this status,
    /// and with this summary if it failed on the way.
    IntegrationDone(Agent, Task, Status, Option<String>),
    ForwarderDone(Agent, Option<String>),
    HookHealth(Agent, crate::integrations::HookHealth),
    /// What the remote thread reports (payloads are never logged).
    Remote(RemoteEvent),
    /// Whether an authenticated phone is connected: it watches the session list too.
    RemoteOnline(bool),
    /// A phone's request, to answer.
    RemoteControl(Job),
    /// The transcript file of a session followed for clients changed on disk.
    TranscriptChanged(PathBuf),
    /// Creating the worktree of this record id, for this conversation's first message,
    /// ended so.
    WorktreeCreated(
        ConversationId,
        String,
        Result<(), crate::worktrees::git::CreateError>,
    ),
    /// The worktree folders that exist, as the check of this generation found.
    WorktreesChecked(u64, std::collections::BTreeSet<String>),
    /// Removing the worktree of this record id ended so.
    WorktreeRemoved(
        String,
        Result<crate::worktrees::git::Removed, crate::worktrees::git::RemoveError>,
    ),
}

impl Input {
    /// Whether the sessions the phone is told of may change with it.
    pub(super) fn republishes(&self) -> bool {
        use Input::*;
        // A protocol client's read changes nothing a phone is told.
        if matches!(self, AgentHistoryLoaded(Loaded::Detail(..))) {
            return false;
        }
        if let WorkspaceGit(result) = self {
            return matches!(
                result.as_ref(),
                Ok(meerkat_protocol::view::WorkspaceReply::Cloned { .. })
            );
        }
        matches!(
            self,
            RuntimeDetected(..)
                | ProjectsChecked(..)
                | ProjectsImported(..)
                | LoginEnvCaptured(_)
                | CodexTitlesChanged(_)
                | LiveChanged(_)
                | DaemonChanged(_)
                | AgentHistoryLoaded(_)
                | AntigravitySaved(..)
                | AgentEvent(_)
                | AgentUpdate(_)
                | ModelsRead(..)
                | AccountUsageRead(..)
                | Hook(_)
                | AttentionDue(..)
                | TranscriptChanged(_)
                | WorktreeCreated(..)
                | WorktreeRemoved(..)
        )
    }
}
