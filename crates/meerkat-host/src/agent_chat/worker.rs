//! Background runtime and process ownership for interactive conversations.
use super::{
    ACTIVE_WRITER, Command, Prompt, Start, Update, approval::ApprovalChoice, model, permission,
};
use crate::{
    adapters::{antigravity::AntigravityAdapter, claude::ClaudeAdapter, codex::CodexAdapter},
    domain::{AttemptContext, Permission, ProviderEvent},
    occupancy::{self, Holder},
    runtime::{Provider, RuntimePaths, RuntimeResolver},
};
use base64::Engine as _;
use codex_app_server::{CliOptions, SdkError, Transport};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};
use tokio::sync::mpsc;

pub struct Job {
    pub(crate) provider: Provider,
    pub(super) cwd: PathBuf,
    pub context: AttemptContext,
    pub start: Start,
    pub(super) paths: RuntimePaths,
    pub(super) cache: RuntimePaths,
    pub commands: mpsc::Receiver<Command>,
    /// The provider's config directory: history, occupancy and launch all use it.
    /// Set again when the job is dispatched, from the login environment known then.
    pub(crate) config: PathBuf,
    /// Whether the user is in this conversation at spawn; `Command::Hold` changes it.
    pub hold: bool,
    /// How long an idle process the user has left stays: `RELEASE_AFTER`.
    pub(super) release_after: Duration,
    /// Codex's shared daemon, by its control socket, when meerkat reached it as the job
    /// was dispatched: the thread runs there instead of in a private app-server, and no
    /// runtime is resolved. Released or stopped (meerkat quits), the worker leaves the
    /// thread to the daemon, interrupting only a turn of its own that still runs.
    pub(crate) daemon: Option<PathBuf>,
    /// Rejoins a loaded Codex thread with its current permissions. Runs on the daemon
    /// or not at all (see `HostCore::take_agent_chat_jobs`).
    pub attach: bool,
    /// Settings of meerkat's to launch with; `None` leaves them to the Agent's own
    /// configuration (or, when rejoining a loaded thread, to that thread).
    pub(crate) permission: Option<Permission>,
    /// The model option to launch with; `None` leaves it to the Agent's own configuration
    /// (or, on the daemon, to the thread), as Claude's `default` does.
    pub(crate) model: Option<String>,
    /// The reasoning effort to launch with, likewise. Codex's thread requests take none: its
    /// first turn asks for it.
    pub(crate) effort: Option<String>,
    /// What the Agent is told at launch beside its own instructions (English): where its
    /// Meerkat worktree is. Claude takes it as `--append-system-prompt`, Codex as
    /// `developerInstructions`.
    pub(crate) instructions: Option<String>,
}

/// A command the Agent did not carry out.
struct Refused {
    message: String,
    /// A turn was running already; on Codex's daemon, one another client started.
    busy: bool,
    starting: bool,
    /// No turn runs to steer into: it ended, or none had started.
    ended: bool,
}
impl Refused {
    fn antigravity(message: String) -> Self {
        Self {
            message,
            busy: false,
            starting: false,
            ended: false,
        }
    }
    fn codex(error: codex_app_server::SdkError) -> Self {
        use codex_app_server::SdkError;
        Self {
            busy: error == SdkError::Busy,
            starting: error == SdkError::TurnStarting,
            ended: error == SdkError::NotRunning,
            message: error.to_string(),
        }
    }
    fn claude(error: claude_code_sdk::SdkError) -> Self {
        Self {
            busy: false,
            starting: false,
            ended: error == claude_code_sdk::SdkError::NotRunning,
            message: error.to_string(),
        }
    }
}

enum Backend {
    Codex(Box<CodexAdapter>),
    Claude(Box<ClaudeAdapter>),
    Antigravity(Box<AntigravityAdapter>),
}
impl Backend {
    async fn next(&mut self) -> Option<ProviderEvent> {
        match self {
            Self::Codex(a) => a.next_event().await,
            Self::Claude(a) => a.next_event().await,
            Self::Antigravity(a) => a.next_event().await,
        }
    }
    async fn command(&mut self, context: &AttemptContext, command: Command) -> Result<(), Refused> {
        match self {
            Self::Antigravity(a) => match command {
                Command::Send(prompt) | Command::RemoteSend { prompt, .. } => a.send(prompt).await,
                Command::Interrupt => a.interrupt().await,
                Command::Approval(id, allow) => a.approve(&id, allow).await,
                _ => Err("Unsupported Antigravity command".into()),
            }
            .map_err(Refused::antigravity),
            Self::Codex(a) => match command {
                // Kept by the worker loop, never sent to the CLI.
                Command::Hold(_)
                | Command::Yield
                | Command::SetPermission(_)
                | Command::SetModel(_)
                | Command::SetEffort(_)
                | Command::ReadUsage
                // Steered by the worker loop, through `steer`.
                | Command::Steer { .. } => Ok(()),
                Command::Send(prompt) | Command::RemoteSend { prompt, .. } => {
                    if prompt.images.is_empty() {
                        a.send_text(prompt.text).await
                    } else {
                        a.send_content(prompt_content(prompt, true)).await
                    }
                }
                Command::Interrupt => a.interrupt().await,
                Command::ApprovalChoice(id, ApprovalChoice::Codex(decision)) => {
                    a.resolve_approval(context, &id, decision).await
                }
                Command::Answer(id, answers) => a.answer(context, &id, answers).await,
                Command::ApprovalChoice(..) | Command::ApprovePlan(..) => {
                    Err(codex_app_server::SdkError::ControlRejected)
                }
                Command::Approval(id, true) => {
                    a.resolve_approval(context, &id, codex_app_server::ApprovalDecision::Accept)
                        .await
                }
                Command::Approval(id, false) => {
                    // Requests may offer only accept/cancel (Codex 0.163 does); then deny cancels.
                    match a
                        .resolve_approval(context, &id, codex_app_server::ApprovalDecision::Decline)
                        .await
                    {
                        Err(codex_app_server::SdkError::ControlRejected) => {
                            a.resolve_approval(
                                context,
                                &id,
                                codex_app_server::ApprovalDecision::Cancel,
                            )
                            .await
                        }
                        other => other,
                    }
                }
            }
            .map_err(Refused::codex),
            Self::Claude(a) => match command {
                Command::Hold(_)
                | Command::Yield
                | Command::SetPermission(_)
                | Command::SetModel(_)
                | Command::SetEffort(_)
                | Command::ReadUsage
                | Command::Steer { .. } => Ok(()),
                Command::Send(prompt) | Command::RemoteSend { prompt, .. } => {
                    if prompt.images.is_empty() {
                        a.send_text(prompt.text).await
                    } else {
                        a.send_content(prompt_content(prompt, false)).await
                    }
                }
                Command::Interrupt => a.interrupt().await,
                Command::ApprovalChoice(id, ApprovalChoice::Claude(decision)) => {
                    a.resolve_approval(context, &id, decision).await
                }
                Command::Answer(id, answers) => a.answer(context, &id, answers).await,
                // The worker loop answers the plan's approval itself (see `then` there).
                Command::ApprovalChoice(..) | Command::ApprovePlan(..) => {
                    Err(claude_code_sdk::SdkError::ControlRejected)
                }
                Command::Approval(id, allow) => {
                    a.resolve_approval(
                        context,
                        &id,
                        if allow {
                            claude_code_sdk::ApprovalDecision::AllowOriginal
                        } else {
                            claude_code_sdk::ApprovalDecision::Deny {
                                message: "Declined by user".into(),
                            }
                        },
                    )
                    .await
                }
            }
            .map_err(Refused::claude),
        }
    }
    /// Writes `prompt` into the running turn, as a send would write it: `Some(uuid)` once
    /// Claude took it, by the uuid a stop that drops it names. ACP reports acceptance in a later event.
    async fn steer(&mut self, id: &str, prompt: Prompt) -> Result<Option<String>, Refused> {
        let images = !prompt.images.is_empty();
        match self {
            Self::Antigravity(a) => a
                .steer(id.to_owned(), prompt)
                .await
                .map(|()| None)
                .map_err(Refused::antigravity),
            Self::Codex(a) => if images {
                a.steer_content(prompt_content(prompt, true)).await
            } else {
                a.steer_text(prompt.text).await
            }
            .map(|()| None)
            .map_err(Refused::codex),
            Self::Claude(a) => if images {
                a.steer_content(prompt_content(prompt, false)).await
            } else {
                a.steer_text(prompt.text).await
            }
            .map(Some)
            .map_err(Refused::claude),
        }
    }
    /// Puts `permission` in effect: `Ok(true)` once Claude or Antigravity acknowledged it, `Ok(false)` when Codex
    /// keeps it for the next turn this worker starts.
    async fn set_permission(&mut self, permission: &Permission) -> Result<bool, String> {
        match (self, permission) {
            (Self::Antigravity(a), Permission::Antigravity(mode)) => {
                a.set_mode(mode).await.map(|()| true)
            }
            (Self::Claude(a), Permission::Claude(mode)) => a
                .commands()
                .set_permission_mode(mode)
                .await
                .map(|()| true)
                .map_err(|e| e.to_string()),
            (Self::Codex(a), Permission::Codex(settings)) => a
                .commands()
                .set_permission(permission::codex(settings))
                .await
                .map(|()| false)
                .map_err(|e| e.to_string()),
            _ => Err("Settings of the other Agent".into()),
        }
    }
    /// Drops Codex settings left for the next turn.
    async fn clear_permission(&self) {
        if let Self::Codex(a) = self {
            let _ = a.commands().clear_permission().await;
        }
    }
    /// Puts model option `id` in effect: `Ok(Some(reported))` once Claude took it, with the
    /// model it then runs if it said; `Ok(None)` when Codex keeps it for the next turn this
    /// worker starts.
    async fn set_model(&mut self, id: &str) -> Result<Option<Option<String>>, String> {
        match self {
            Self::Antigravity(a) => a.set_model(id).await.map(|()| Some(Some(id.into()))),
            Self::Claude(a) => a
                .commands()
                .set_model(id)
                .await
                .map(Some)
                .map_err(|e| e.to_string()),
            Self::Codex(a) => a
                .commands()
                .set_model(id.to_owned())
                .await
                .map(|()| None)
                .map_err(|e| e.to_string()),
        }
    }
    /// Drops a Codex model left for the next turn.
    async fn clear_model(&self) {
        if let Self::Codex(a) = self {
            let _ = a.commands().clear_model().await;
        }
    }
    /// Returns whether the setting applied immediately, and the resolved effort. An empty
    /// `level` restores configuration; Codex keeps the resolved level for the next turn.
    async fn set_effort(
        &self,
        level: &str,
        cwd: &std::path::Path,
        model: Option<&str>,
    ) -> Result<(bool, Option<String>), String> {
        match self {
            Self::Antigravity(_) => Err("Antigravity effort selection is unavailable".into()),
            Self::Claude(a) => a
                .commands()
                .set_effort(level)
                .await
                .map(|reported| (true, reported))
                .map_err(|e| e.to_string()),
            Self::Codex(a) if level.is_empty() => a
                .commands()
                .reset_effort(cwd, model)
                .await
                .map(|reported| (false, reported))
                .map_err(|e| e.to_string()),
            Self::Codex(a) => a
                .commands()
                .set_effort(level.to_owned())
                .await
                .map(|()| (false, Some(level.to_owned())))
                .map_err(|e| e.to_string()),
        }
    }
    /// Drops a Codex effort left for the next turn.
    async fn clear_effort(&self) {
        if let Self::Codex(a) = self {
            let _ = a.commands().clear_effort().await;
        }
    }
    /// The effort Claude runs at now, which a model switch may change before the next
    /// turn's `system/init` says; Codex's thread reports its own.
    async fn claude_effort(&self) -> Option<Option<String>> {
        match self {
            Self::Claude(a) => a.commands().effort().await.ok(),
            Self::Codex(_) | Self::Antigravity(_) => None,
        }
    }
    async fn close(&mut self) {
        match self {
            Self::Antigravity(a) => a.close().await,
            Self::Codex(a) => {
                let _ = a.close().await;
            }
            Self::Claude(a) => {
                let _ = a.close().await;
            }
        }
    }
}
/// The steers a worker wrote or has yet to write.
#[derive(Default)]
struct Steering {
    /// Claude's uuid of each steer it took this turn, to the steer's id: a stop may still
    /// withdraw it unread.
    withdrawable: HashMap<String, String>,
    /// Steers waiting, as Codex's turn had no id yet or a stop waits: tried again in order
    /// as the next event comes in, as an interrupt is, or withdrawn once the stop goes
    /// through.
    pending: Vec<(String, Prompt)>,
}
impl Steering {
    /// Steers `prompt` in as steer `id`, after those still waiting, and tells the
    /// conversation how each went.
    async fn steer(
        &mut self,
        backend: &mut Backend,
        context: &AttemptContext,
        id: String,
        prompt: Prompt,
        emit: &impl Fn(Update),
    ) {
        self.pending.push((id, prompt));
        self.retry(backend, context, emit).await;
    }
    /// Tries the steers waiting, in order, until Codex's turn still has no id.
    async fn retry(
        &mut self,
        backend: &mut Backend,
        context: &AttemptContext,
        emit: &impl Fn(Update),
    ) {
        let mut waiting = std::mem::take(&mut self.pending).into_iter();
        while let Some((id, prompt)) = waiting.next() {
            match backend.steer(&id, prompt.clone()).await {
                Ok(_) if matches!(backend, Backend::Antigravity(_)) => {} // ACP acknowledges by RPC id.
                Ok(uuid) => {
                    self.withdrawable
                        .extend(uuid.map(|uuid| (uuid, id.clone())));
                    emit(Update::Steered {
                        context: context.clone(),
                        id,
                    });
                }
                Err(Refused { starting: true, .. }) => {
                    self.pending.push((id, prompt));
                    self.pending.extend(waiting);
                    break;
                }
                Err(Refused { message, ended, .. }) => emit(Update::SteerRefused {
                    context: context.clone(),
                    id,
                    message,
                    ended,
                }),
            }
        }
    }
    /// A stop went through: the steers waiting go unread, as those the Agent took do, and
    /// none runs after it.
    fn withdraw(&mut self, context: &AttemptContext, emit: &impl Fn(Update)) {
        for (id, _) in self.pending.drain(..) {
            emit(Update::SteerWithdrawn {
                context: context.clone(),
                id,
            });
        }
    }
}
impl Job {
    /// The folder the Agent runs in.
    pub(crate) fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }
    /// The failure for resuming a session that another process holds, which the
    /// conversation turns into a Fork offer.
    fn held(&self) -> Option<String> {
        let Start::Resume(id) = &self.start else {
            return None;
        };
        // The daemon holds the writer lock of every thread it runs; any of its clients may
        // continue one, so its lock tells nothing about another process.
        if self.daemon.is_some() {
            return None;
        }
        let holder = match self.provider {
            Provider::Antigravity => return None,
            Provider::Codex => occupancy::codex(&self.config, id),
            Provider::Claude => occupancy::claude(&self.config, id),
        };
        (holder != Holder::Free).then(|| format!("Session {id} {ACTIVE_WRITER}"))
    }
    pub fn spawn(self, emit: impl Fn(Update) + Send + 'static) -> Worker {
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let thread = std::thread::spawn(move || {
            let context = self.context.clone();
            self.run(stopped, &emit);
            // Sent last, after the process is gone: the conversation may now start another.
            emit(Update::Closed { context });
        });
        Worker {
            stop: Some(stop),
            thread: Some(thread),
        }
    }
    fn run(mut self, mut stopped: tokio::sync::oneshot::Receiver<()>, emit: impl Fn(Update)) {
        let result = tokio::runtime::Builder::new_current_thread().enable_all().build()
            .map_err(|e| e.to_string()).and_then(|runtime| runtime.block_on(async {
                let resolver = RuntimeResolver::default();
                // Only Codex has a daemon. Nothing is launched there, so there is no runtime
                // to resolve: `runtime` is `None` exactly then.
                let daemon = self.daemon.clone().filter(|_| self.provider == Provider::Codex);
                let runtime = match daemon {
                    Some(_) => None,
                    None => Some(tokio::select! {
                        _ = &mut stopped => return Ok(()),
                        runtime = resolver.resolve_cached(self.provider, self.paths.get(self.provider), self.cache.get(self.provider)) => runtime?,
                    }),
                };
                // Use the provider's native config/auth directory, as history browsing does.
                let mut backend = match self.provider {
                    Provider::Antigravity => {
                        let runtime = runtime.ok_or("No Antigravity runtime")?;
                        let mut adapter = tokio::select! {
                            _ = &mut stopped => return Ok(()),
                            result = AntigravityAdapter::connect(&runtime.executable, &self.cwd, &self.start, self.context.clone()) => result?,
                        };
                        emit(Update::Bound { context: self.context.clone(), native_id:adapter.session_id.clone(), daemon:false });
                        emit(Update::SlashCommands { context: self.context.clone(), commands: adapter.slash_commands() });
                        let reject_input = |commands: &mut mpsc::Receiver<Command>, error: &str| {
                            let input = std::iter::from_fn(|| commands.try_recv().ok()).find_map(|command| match command {
                                Command::Send(prompt) | Command::RemoteSend { prompt, .. } => Some(prompt),
                                _ => None,
                            });
                            emit(Update::Rejected { context: self.context.clone(), message: error.to_owned(), input });
                        };
                        if let Some(permission @ Permission::Antigravity(mode)) = &self.permission {
                            tokio::select! {
                                _ = &mut stopped => return Ok(()),
                                result = adapter.set_mode(mode) => if let Err(error) = result {
                                    emit(Update::PermissionFailed { context: self.context.clone(), permission: permission.clone(), error: error.clone() });
                                    reject_input(&mut self.commands, &error);
                                    return Err(error);
                                },
                            }
                            emit(Update::Event(ProviderEvent::PermissionChanged { context: self.context.clone(), permission: permission.clone() }));
                        }
                        if let Some(model) = &self.model {
                            if let Err(error) = adapter.set_model(model).await {
                                reject_input(&mut self.commands, &error);
                                emit(Update::ModelFailed { context: self.context.clone(), error: error.clone() });
                                return Err(error);
                            }
                            emit(Update::ModelApplied { context: self.context.clone(), model: model.clone(), reported: Some(model.clone()) });
                        }
                        for event in adapter.drain_pending() {
                            emit(Update::Event(event));
                        }
                        Backend::Antigravity(Box::new(adapter))
                    },
                    Provider::Codex => {
                        let mut options = match &daemon {
                            Some(socket) => {
                                let mut options = CliOptions::new(PathBuf::new(), self.cwd.clone(), self.config.clone());
                                options.transport = Transport::Daemon(socket.clone());
                                // The thread may be a terminal's too: only settings and a
                                // model the user chose here apply to it.
                                options
                            }
                            None => {
                                std::fs::create_dir_all(&self.config).map_err(|e| e.to_string())?;
                                runtime.ok_or("No Codex runtime")?.codex_options(self.cwd.clone(), self.config.clone())?
                            }
                        };
                        options.limits.init_timeout = std::time::Duration::from_secs(10);
                        options.limits.control_timeout = std::time::Duration::from_secs(10);
                        match &self.start {
                            Start::New => {}
                            Start::Resume(id) => options.resume = Some(id.clone()),
                            Start::Fork(id, at) => {
                                options.fork = Some(id.clone());
                                options.last_turn = at.clone();
                            }
                        }
                        // A cold resume resolves fresh defaults. An attachment leaves the
                        // shared thread's settings in place and reports what the server says.
                        options.permission = match &self.permission {
                            Some(Permission::Codex(settings)) => Some(permission::codex(settings)),
                            _ => None,
                        };
                        options.resume_with_defaults =
                            options.resume.is_some() && !self.attach && options.permission.is_none();
                        options.model = self.model.clone();
                        options.developer_instructions = self.instructions.clone();
                        // Codex keeps `update_plan`, the task list views show, off by default.
                        // A thread on the shared daemon takes no override of meerkat's.
                        if daemon.is_none() {
                            options.config = Some(serde_json::json!({"tools.update_plan.enabled": true}));
                        }
                        let mut adapter = match CodexAdapter::connect(options, self.context.clone()).await {
                            Ok(adapter) => adapter,
                            Err(error @ SdkError::ResumePermissions) => {
                                let message = error.to_string();
                                let input = std::iter::from_fn(|| self.commands.try_recv().ok())
                                    .find_map(|command| match command {
                                        Command::Send(prompt) | Command::RemoteSend { prompt, .. } => Some(prompt),
                                        _ => None,
                                    });
                                emit(Update::Rejected {
                                    context: self.context.clone(),
                                    message: message.clone(),
                                    input,
                                });
                                return Err(message);
                            }
                            // The SDK withholds the rejection's text; the writer lock tells
                            // whether another process holds the thread.
                            Err(error @ SdkError::ControlRejected) => {
                                return Err(self.held().unwrap_or_else(|| error.to_string()))
                            }
                            Err(error) => return Err(error.to_string()),
                        };
                        // A fork gets a new thread id; a resume keeps the old one.
                        emit(Update::Bound { context: self.context.clone(), native_id: adapter.thread_id().to_owned(), daemon: daemon.is_some() });
                        if let Some(permission) = adapter.take_initial_permission() {
                            emit(Update::Event(permission));
                        }
                        // What managed policy allows, for the mode picker; a server without
                        // the call allows everything.
                        if let Ok(read) = adapter.commands().config_requirements().await {
                            emit(Update::Requirements { context: self.context.clone(), requirements: read["requirements"].clone() });
                        }
                        emit(Update::SlashCommands { context: self.context.clone(), commands: adapter.slash_commands() });
                        Backend::Codex(Box::new(adapter))
                    },
                    Provider::Claude => {
                        let runtime = runtime.ok_or("No Claude Code runtime")?;
                        // Claude Code takes no lock: check its registry again right before resuming.
                        if let Some(held) = self.held() {
                            return Err(held);
                        }
                        // Naming CLAUDE_CONFIG_DIR, even as ~/.claude, moves Claude Code's global
                        // config and keychain login, so only pass on a directory the user chose.
                        let config = crate::runtime::login_env::var_os("CLAUDE_CONFIG_DIR")
                            .filter(|dir| !dir.is_empty())
                            .map(|_| self.config.clone());
                        let mut options = runtime.claude_options(self.cwd.clone(), config)?;
                        options.limits.init_timeout = std::time::Duration::from_secs(10);
                        options.limits.control_timeout = std::time::Duration::from_secs(10);
                        match &self.start {
                            Start::New => {}
                            Start::Resume(id) => options.resume = Some(id.clone()),
                            Start::Fork(id, at) => {
                                options.resume = Some(id.clone());
                                options.fork_session = true;
                                options.resume_session_at = at.clone();
                            }
                        }
                        // None leaves the mode to Claude Code's settings.
                        if let Some(Permission::Claude(mode)) = &self.permission {
                            options.permission_mode = Some(mode.clone());
                        }
                        // The session's default is what Claude Code's settings say.
                        options.model = self.model.clone().filter(|id| id != model::DEFAULT);
                        options.effort = self.effort.clone().filter(|level| !level.is_empty());
                        options.append_system_prompt = self.instructions.clone();
                        // Claude Code offers current models no task-list tools unless asked; the
                        // views show the list they keep. A user's own setting stands.
                        options
                            .env
                            .entry("CLAUDE_CODE_ENABLE_TODO_TOOLS".into())
                            .or_insert_with(|| "1".into());
                        // Claude reports its session id in the first turn's `system/init`.
                        let adapter = ClaudeAdapter::connect(options, self.context.clone()).await.map_err(|e| e.to_string())?;
                        emit(Update::Spawned { context: self.context.clone(), pid: adapter.pid() });
                        emit(Update::Models { context: self.context.clone(), models: adapter.models() });
                        emit(Update::SlashCommands { context: self.context.clone(), commands: adapter.slash_commands() });
                        Backend::Claude(Box::new(adapter))
                    },
                };
                // The process goes once it has been idle, and the user away (or another
                // process opened the session), for `release_after`: no turn running, no
                // approval pending, nothing queued.
                let mut hold = self.hold;
                let mut yielded = false;
                let mut turn = false;
                let mut interrupt_pending = false;
                let mut steering = Steering::default();
                // Codex settings, model and effort the next turn this worker starts carries.
                let mut pending_permission = None;
                let mut pending_model: Option<String> = None;
                let mut pending_effort: Option<(String, Option<String>)> = None;
                let mut current_model = self.model.clone();
                // Codex's thread requests take no effort: the first turn asks for it.
                if let (Backend::Codex(_), Some(level)) = (&backend, &self.effort)
                {
                    match backend.set_effort(level, &self.cwd, current_model.as_deref()).await {
                        Ok((_, reported)) => pending_effort = Some((level.clone(), reported)),
                        Err(error) => emit(Update::EffortFailed { context: self.context.clone(), error }),
                    }
                }
                let mut approvals = HashSet::new();
                // `get_usage` answers arrive here: asked from a task of their own, so the
                // events of a running turn never wait for them.
                let (usage_tx, mut usage_rx) = tokio::sync::mpsc::unbounded_channel();
                let mut idle = false;
                let mut release = std::pin::pin!(tokio::time::sleep(self.release_after));
                let result = loop {
                    let can_release = !matches!(&backend, Backend::Antigravity(a) if !a.resumable);
                    let now_idle = can_release && (!hold || yielded) && !turn && approvals.is_empty();
                    if now_idle && !idle {
                        release.as_mut().reset(tokio::time::Instant::now() + self.release_after);
                    }
                    idle = now_idle;
                    tokio::select! {
                        // Queued commands go first, so the release never wins over them.
                        biased;
                        _ = &mut stopped => break Ok(false),
                        Some(read) = usage_rx.recv() => emit(Update::AccountUsage { context: self.context.clone(), read }),
                        command = self.commands.recv() => {
                            let Some(command) = command else { break Ok(false) };
                            // A plan's approval goes as any other; the mode follows only once
                            // it went through.
                            let (command, then) = match command {
                                Command::ApprovePlan(id, mode) => (Command::ApprovalChoice(id, ApprovalChoice::Claude(claude_code_sdk::ApprovalDecision::AllowOriginal)), Some(Permission::Claude(mode))),
                                command => (command, None),
                            };
                            let remote_id = if let Command::RemoteSend { id, .. } = &command { Some(id.clone()) } else { None };
                            let input = if let Command::Send(prompt) | Command::RemoteSend { prompt, .. } = &command { Some(prompt.clone()) } else { None };
                            let interrupt = matches!(command,Command::Interrupt);
                            let approval = if let Command::Approval(id, _) | Command::ApprovalChoice(id, _) | Command::Answer(id, _) = &command { Some(id.clone()) } else { None };
                            match command {
                                Command::Hold(value) => hold = value,
                                Command::Yield => yielded = true,
                                Command::ReadUsage => if let Backend::Claude(a) = &backend {
                                    let (commands, answer) = (a.commands(), usage_tx.clone());
                                    tokio::spawn(async move {
                                        let _ = answer.send(commands.usage().await.map_err(|e| e.to_string()));
                                    });
                                },
                                Command::SetPermission(permission) => match backend.set_permission(&permission).await {
                                    Ok(true) => emit(Update::PermissionApplied { context: self.context.clone(), permission }),
                                    // Codex takes it with the next turn this worker starts.
                                    Ok(false) => pending_permission = Some(permission),
                                    Err(error) => emit(Update::PermissionFailed { context: self.context.clone(), permission, error }),
                                },
                                Command::SetModel(id) => match backend.set_model(&id).await {
                                    Ok(Some(reported)) => {
                                        emit(Update::ModelApplied { context: self.context.clone(), model: id, reported });
                                        // Claude keeps an effort per model: say the new one's now.
                                        if let Some(effort) = backend.claude_effort().await {
                                            emit(Update::Event(ProviderEvent::EffortChanged { context: self.context.clone(), effort }));
                                        }
                                    }
                                    // Codex takes it with the next turn this worker starts.
                                    Ok(None) => pending_model = Some(id),
                                    Err(error) => emit(Update::ModelFailed { context: self.context.clone(), error }),
                                },
                                Command::SetEffort(level) => match backend.set_effort(&level, &self.cwd, pending_model.as_deref().or(current_model.as_deref())).await {
                                    Ok((true, reported)) if level.is_empty() || reported.as_deref() == Some(&level) => emit(Update::EffortApplied { context: self.context.clone(), effort: level, reported }),
                                    // Claude answers success to a level it does not take: it
                                    // still runs at what it says.
                                    Ok((true, reported)) => {
                                        let error = format!("Claude Code runs at {}", reported.as_deref().unwrap_or("no effort level"));
                                        emit(Update::Event(ProviderEvent::EffortChanged { context: self.context.clone(), effort: reported }));
                                        emit(Update::EffortFailed { context: self.context.clone(), error });
                                    }
                                    // Codex takes it with the next turn this worker starts.
                                    Ok((false, reported)) => pending_effort = Some((level, reported)),
                                    Err(error) => emit(Update::EffortFailed { context: self.context.clone(), error }),
                                },
                                // Not a send: no turn starts, and settings waiting for one stay.
                                // While a stop waits, the steer waits on it.
                                Command::Steer { id, prompt } if interrupt_pending => steering.pending.push((id, prompt)),
                                Command::Steer { id, prompt } => steering.steer(&mut backend, &self.context, id, prompt, &emit).await,
                                command => {
                                  let result = backend.command(&self.context, command).await;
                                  if let Some(id) = &remote_id {
                                    emit(Update::RemoteDelivery { context: self.context.clone(), id: id.clone(), error: result.as_ref().err().map(|e|e.message.clone()) });
                                  }
                                  match result {
                                    Err(Refused {starting:true,..}) if interrupt => interrupt_pending=true,
                                    // On the daemon, a turn another client started runs, which the
                                    // conversation has yet to hear of: the prompt waits for its end.
                                    // Over stdio no other client starts one: it comes back.
                                    Err(Refused { busy: true, .. }) if daemon.is_some() && remote_id.is_none() && let Some(input) = input => emit(Update::Deferred { context: self.context.clone(), input }),
                                    Err(Refused { message, busy, .. }) => {
                                        if let Some(id)=approval { emit(Update::ApprovalFailed {context:self.context.clone(),id,error:message.clone()}); }
                                        // The turn that was to carry the settings was refused: they
                                        // are dropped rather than tried with every message after.
                                        if input.is_some() && !busy && let Some(permission) = pending_permission.take() {
                                            backend.clear_permission().await;
                                            emit(Update::PermissionFailed { context: self.context.clone(), permission, error: message.clone() });
                                        }
                                        if input.is_some() && !busy && pending_model.take().is_some() {
                                            backend.clear_model().await;
                                            emit(Update::ModelFailed { context: self.context.clone(), error: message.clone() });
                                        }
                                        if input.is_some() && !busy && pending_effort.take().is_some() {
                                            backend.clear_effort().await;
                                            emit(Update::EffortFailed { context: self.context.clone(), error: message.clone() });
                                        }
                                        emit(Update::Rejected { context: self.context.clone(), message, input });
                                    },
                                    Ok(()) => {
                                        if interrupt {
                                            steering.withdraw(&self.context, &emit);
                                        }
                                        // Busy from a delivered prompt until its turn result.
                                        turn |= input.is_some();
                                        if input.is_some() && let Some(permission) = pending_permission.take() {
                                            emit(Update::PermissionApplied { context: self.context.clone(), permission });
                                        }
                                        if input.is_some() && let Some(model) = pending_model.take() {
                                            current_model = Some(model.clone());
                                            emit(Update::ModelApplied { context: self.context.clone(), reported: Some(model.clone()), model });
                                        }
                                        if input.is_some() && let Some((effort, reported)) = pending_effort.take() {
                                            emit(Update::EffortApplied { context: self.context.clone(), reported, effort });
                                        }
                                        if let Some(id) = approval {
                                            approvals.remove(&id);
                                            emit(Update::ApprovalResolved { context: self.context.clone(), id });
                                        }
                                        if let Some(permission) = then {
                                            match backend.set_permission(&permission).await {
                                                Ok(true) => emit(Update::PermissionApplied { context: self.context.clone(), permission }),
                                                Ok(false) => pending_permission = Some(permission),
                                                Err(error) => emit(Update::PermissionFailed { context: self.context.clone(), permission, error }),
                                            }
                                        }
                                    }
                                }
                            }
                            }
                        }
                        event = backend.next() => {
                            let Some(event) = event else { break Err("Agent event stream closed".into()) };
                            match &event {
                                ProviderEvent::ModelChanged { model, .. } => current_model = Some(model.clone()),
                                ProviderEvent::TurnResult { .. } => {
                                    turn = false;
                                    approvals.clear();
                                    // What the turn did not read is withdrawn by now.
                                    steering.withdrawable.clear();
                                }
                                // Another client's turn keeps the thread joined until it ends.
                                ProviderEvent::TurnFollowed { .. } => turn = true,
                                ProviderEvent::ApprovalRequested { id, .. } => {
                                    approvals.insert(id.clone());
                                }
                                ProviderEvent::ApprovalCancelled { id, .. } => {
                                    approvals.remove(id);
                                }
                                _ => {}
                            }
                            let terminal = matches!(event, ProviderEvent::ProcessExited { .. } | ProviderEvent::Failure { .. });
                            let ended = matches!(event, ProviderEvent::TurnResult { .. });
                            // The turn a stop waited on ended: steers waiting on it go unread.
                            if ended && interrupt_pending { steering.withdraw(&self.context, &emit); }
                            if ended || terminal {interrupt_pending=false;}
                            // Gone with the process: the conversation takes them back as it ends.
                            if terminal { steering.pending.clear(); }
                            // Codex can ACK turn/start before its engine accepts interrupt. Retry
                            // only that specific race on incoming progress, with no polling wakeups.
                            if interrupt_pending {
                                match backend.command(&self.context,Command::Interrupt).await {
                                    Ok(())=>{
                                        interrupt_pending=false;
                                        steering.withdraw(&self.context, &emit);
                                    }
                                    Err(Refused{starting:true,..})=>{},
                                    Err(Refused{message,..})=>{
                                        interrupt_pending=false;
                                        emit(Update::Rejected{context:self.context.clone(),message,input:None});
                                    }
                                }
                            }
                            // The turn may have its id by now; once it ended, Codex answers
                            // that none runs, and the steer can go as the next turn. While a
                            // stop waits, steers wait on it.
                            if !interrupt_pending && !steering.pending.is_empty() {
                                steering.retry(&mut backend, &self.context, &emit).await;
                            }
                            match event {
                                // Told by the steer's own id. A uuid of no steer is a send's,
                                // which the conversation hears of as the turn ends.
                                ProviderEvent::SteerResult { context, id, error } => match error {
                                    Some(message) => emit(Update::SteerRefused { context, id, message, ended: false }),
                                    None => emit(Update::Steered { context, id }),
                                },
                                ProviderEvent::InputWithdrawn { id: uuid, .. } => {
                                    if let Some(id) = steering.withdrawable.remove(&uuid) {
                                        emit(Update::SteerWithdrawn { context: self.context.clone(), id });
                                    }
                                }
                                event => emit(Update::Event(event)),
                            }
                            if terminal { break Ok(false); }
                        }
                        () = &mut release, if idle => break Ok(true),
                    }
                };
                let released = result == Ok(true);
                if released {
                    // The conversation drops its sender on seeing this; what it sent
                    // until then is handed back below for the next process.
                    emit(Update::Released { context: self.context.clone() });
                }
                backend.close().await;
                if released {
                    loop {
                        tokio::select! {
                            biased;
                            _ = &mut stopped => break,
                            command = self.commands.recv() => match command {
                                Some(Command::RemoteSend {prompt,..}) => {
                                    // Released precedes this update: Conversation retains the same
                                    // remote ID and retries only after Closed, with a fresh worker.
                                    emit(Update::Rejected {context:self.context.clone(),message:"worker_released".into(),input:Some(prompt)});
                                }
                                Some(Command::Send(prompt)) => emit(Update::Rejected {
                                    context: self.context.clone(),
                                    message: "The idle Agent process was released".into(),
                                    input: Some(prompt),
                                }),
                                // Idle when released: no turn ran to steer into.
                                Some(Command::Steer { id, .. }) => emit(Update::SteerRefused {
                                    context: self.context.clone(),
                                    id,
                                    message: "The idle Agent process was released".into(),
                                    ended: true,
                                }),
                                Some(_) => {}
                                None => break,
                            },
                        }
                    }
                }
                result.map(|_| ())
            }));
        if let Err(message) = result {
            emit(Update::Event(ProviderEvent::Failure {
                context: self.context,
                message,
            }));
        }
    }
}

/// Keeps the owned CLI alive until explicit shutdown, then waits for SDK process-group cleanup.
pub struct Worker {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// `prompt` as the content blocks of one user message: its text, if any, then its images,
/// inline as base64. An image without data is left out.
fn prompt_content(prompt: Prompt, codex: bool) -> Vec<serde_json::Value> {
    use serde_json::json;
    let mut content = Vec::new();
    if !prompt.text.is_empty() {
        content.push(json!({"type":"text","text":prompt.text}));
    }
    for image in prompt.images.into_iter().filter_map(|image| image.data) {
        let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
        content.push(if codex {
            json!({"type":"image","url":format!("data:{};base64,{data}",image.media_type)})
        } else {
            json!({"type":"image","source":{"type":"base64","media_type":image.media_type,"data":data}})
        });
    }
    content
}

#[cfg(test)]
mod photo_tests {
    use super::*;
    use meerkat_presentation::images::Image;
    #[test]
    fn provider_image_blocks_and_text_are_encoded_without_local_paths() {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 0, 0, 255]));
        let png = meerkat_presentation::images::encode_png(&pixels);
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        let image = Image::from_bytes(png.into());
        let prompt = |text: &str| Prompt {
            text: text.into(),
            images: vec![image.clone()],
        };
        let codex = prompt_content(prompt(""), true);
        assert_eq!(
            codex,
            [serde_json::json!({"type":"image","url":format!("data:image/png;base64,{data}")})]
        );
        let claude = prompt_content(prompt("look"), false);
        assert_eq!(
            claude,
            [
                serde_json::json!({"type":"text","text":"look"}),
                serde_json::json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}),
            ]
        );
    }
}
