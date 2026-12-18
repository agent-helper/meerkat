//! Owned Agent conversations. The UI only changes this model via State/Action;
//! adapters and their process event loops run on background threads.
use crate::{
    agent_history::{
        Body, Message, Notice, Origin, Review, Role, Session, Transcript, codex_item_message,
    },
    domain::{ApprovalId, AttemptContext, CodexPermission, ModelOption, Permission, ProviderEvent},
    language::Locale,
    runtime::{Provider, RuntimePaths},
    worktrees::WorktreePending,
};
use meerkat_presentation::images::Image;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::mpsc;

mod acp;
pub mod approval;
pub use crate::domain::Answers;
use approval::ApprovalChoice;
pub mod model;
pub mod permission;
use permission::{PermissionError, Preset};
mod worker;
pub use worker::{Job, Worker};

/// Part of the failure a held session causes; Codex reports it for `thread/resume`.
pub const ACTIVE_WRITER: &str = "already has an active writer";

/// How long a worker keeps its process once the conversation is idle and the user
/// has left it: none, so a terminal can resume the session at once (Codex refuses
/// while meerkat holds its lock); the next send resumes it in a new process. On Codex's
/// shared daemon the worker leaves the thread (unsubscribes and disconnects) instead,
/// and the next send joins it there again.
pub const RELEASE_AFTER: Duration = Duration::ZERO;

/// What the user sends in one message: its text (empty when it is images alone) and images.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub images: Vec<Image>,
}

impl Prompt {
    /// Whether it has nothing to send: no text but blanks, and no image.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }
    /// This prompt followed by `later`: the texts a blank line apart, the images in turn.
    pub fn then(mut self, later: Prompt) -> Prompt {
        self.text = match (self.text.is_empty(), later.text.is_empty()) {
            (_, true) => self.text,
            (true, false) => later.text,
            (false, false) => format!("{}\n\n{}", self.text, later.text),
        };
        self.images.extend(later.images);
        self
    }
}

/// One of meerkat's conversations: its index in [`Chat::sessions`]. A conversation is
/// never removed (one let go is only marked `dropped`), so an id is not reused while
/// meerkat runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConversationId(pub usize);

/// How many messages a conversation's queue takes from the user, as the phone always could.
pub const QUEUE_LIMIT: usize = 8;

/// A message in a conversation's queue, waiting to go as a turn of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    /// Names it for every client; ids the Host assigns are `desktop:<n>`.
    pub id: String,
    pub prompt: Prompt,
    /// Why the Agent did not take it when it was steered, in the Agent's words.
    pub error: Option<String>,
    /// A send waiting for the turn running to end, not a message queued: it goes once that
    /// turn ends, even while the queue is paused, unless the queue was paused after it came
    /// (a stop, or the worker's failure).
    pub held_send: bool,
}

impl Queued {
    /// Message `id` queued as the user wrote it.
    pub fn new(id: String, prompt: Prompt) -> Self {
        Self {
            id,
            prompt,
            error: None,
            held_send: false,
        }
    }
}

/// Why a conversation's queue waits for the user to resume it.
#[derive(Clone, Debug, PartialEq)]
pub enum Pause {
    /// The user stopped a turn.
    Stopped,
    /// The worker went, for this reason.
    Failed(ChatError),
}

/// The queue holds [`QUEUE_LIMIT`] messages already.
#[derive(Debug, PartialEq)]
pub struct QueueFull;

/// A message steered into the running turn and shown in it.
struct Steering {
    id: String,
    prompt: Prompt,
    /// Where it was in the queue; `None` when it was steered from the draft.
    slot: Option<usize>,
    /// The Agent took it (`Update::Steered`).
    delivered: bool,
    /// A followed Codex turn has told it as a user message, which shows already.
    echoed: bool,
    /// The user stopped the turn after steering it: if it comes back, the queue waits.
    stopped: bool,
}

#[derive(Debug)]
pub enum Command {
    Send(Prompt),
    RemoteSend {
        id: String,
        prompt: Prompt,
    },
    Approval(ApprovalId, bool),
    ApprovalChoice(ApprovalId, ApprovalChoice),
    /// Answers the questions of pending `ApprovalId` (Claude's `AskUserQuestion`, Codex's
    /// `item/tool/requestUserInput`); the adapter writes them as its Agent takes them.
    Answer(ApprovalId, Answers),
    Interrupt,
    /// Writes `prompt` into the running turn, for the Agent to read as it goes on: not a
    /// send, so no turn starts and no setting waiting for one goes with it. `id` names it
    /// in the answer: `Update::Steered`, `SteerRefused` or `SteerWithdrawn`.
    Steer {
        id: String,
        prompt: Prompt,
    },
    /// Whether the user is in the conversation, which keeps its process.
    Hold(bool),
    /// Another process opened the session: let the process go once it is idle, even
    /// while the user is in the conversation.
    Yield,
    /// Run under these settings: Claude from now on, Codex from the next turn it starts.
    SetPermission(Permission),
    /// Run on the model option of this id: Claude from now on, Codex from the next turn
    /// it starts.
    SetModel(String),
    /// Run at this reasoning effort: Claude from now on, Codex from the next turn it starts.
    /// An empty string restores the Agent's configured default (never sent as a level).
    SetEffort(String),
    /// Approves Claude's plan (`ExitPlanMode`), then runs under this Claude mode; when the
    /// approval does not go through, the mode stays.
    ApprovePlan(ApprovalId, String),
    /// Asks the running Claude process for the account's plan usage (`get_usage`), beside
    /// whatever it is doing: answered by `Update::AccountUsage`.
    ReadUsage,
}

/// The user's answer to a plan Claude asks to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanAnswer {
    /// Carry it out under this preset.
    Start(Preset),
    /// Keep planning; what to change, if the user said.
    KeepPlanning(String),
}

/// How a worker opens its native session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    New,
    /// Continue this native session.
    Resume(String),
    /// Branch a new native session off this one, which keeps running unchanged: through
    /// the message or turn the anchor names (see [`Message::anchor`]), else all of it.
    Fork(String, Option<String>),
}

#[derive(Clone, Debug)]
pub enum Update {
    ApprovalFailed {
        context: AttemptContext,
        id: ApprovalId,
        error: String,
    },
    RemoteDelivery {
        context: AttemptContext,
        id: String,
        error: Option<String>,
    },
    Event(ProviderEvent),
    Rejected {
        context: AttemptContext,
        message: String,
        input: Option<Prompt>,
    },
    ApprovalResolved {
        context: AttemptContext,
        id: ApprovalId,
    },
    /// The worker's Claude Code process, by the pid its session registry lists.
    Spawned {
        context: AttemptContext,
        pid: u32,
    },
    /// The worker's native session id, known once it is connected. `daemon`: on Codex's
    /// shared daemon, which holds the thread's writer lock before and after meerkat's
    /// connection, so no process or lock is meerkat's.
    Bound {
        context: AttemptContext,
        native_id: String,
        daemon: bool,
    },
    /// A prompt the worker could not send on Codex's shared daemon because a turn was
    /// running already, one another client started, which the conversation has not seen
    /// yet. It waits first in the queue to go once that turn ends (see
    /// [`Queued::held_send`]); elsewhere such a prompt is `Rejected`.
    Deferred {
        context: AttemptContext,
        input: Prompt,
    },
    /// The worker let its idle process go; prompts sent to it come back as `Rejected`
    /// before its `Closed`.
    Released {
        context: AttemptContext,
    },
    /// The worker has stopped its process and finished; only now may another start.
    Closed {
        context: AttemptContext,
    },
    /// The session runs under `permission` now: Claude took the mode, or a Codex turn
    /// started carrying the settings.
    PermissionApplied {
        context: AttemptContext,
        permission: Permission,
    },
    /// The Agent refused the settings; the session runs under what it ran under before.
    PermissionFailed {
        context: AttemptContext,
        permission: Permission,
        error: String,
    },
    /// What managed policy allows Codex (`configRequirements/read`'s `requirements`), read
    /// once the worker is connected; null when nothing is configured.
    Requirements {
        context: AttemptContext,
        requirements: serde_json::Value,
    },
    /// What a running Claude process answered `Command::ReadUsage`.
    AccountUsage {
        context: AttemptContext,
        read: Result<serde_json::Value, String>,
    },
    /// The models the Agent offers, as the worker's process lists them once connected
    /// (Claude's `initialize` answer).
    Models {
        context: AttemptContext,
        models: Vec<ModelOption>,
    },
    /// The slash commands available for this session once the worker connects.
    SlashCommands {
        context: AttemptContext,
        commands: Vec<meerkat_protocol::view::SlashCommandOption>,
    },
    /// The session runs on model option `model` now: Claude took it, or a Codex turn
    /// started asking for it. `reported`: the model the Agent then said it runs.
    ModelApplied {
        context: AttemptContext,
        model: String,
        reported: Option<String>,
    },
    /// The Agent refused the model; the session runs on what it ran before.
    ModelFailed {
        context: AttemptContext,
        error: String,
    },
    /// The session runs at reasoning effort `effort` now: Claude took it, or a Codex turn
    /// started asking for it. `reported`: the effort the Agent then said it runs at.
    EffortApplied {
        context: AttemptContext,
        effort: String,
        reported: Option<String>,
    },
    /// The Agent did not take the effort; the session runs at what it ran at before.
    EffortFailed {
        context: AttemptContext,
        error: String,
    },
    /// The Agent took steer `id` into its running turn.
    Steered {
        context: AttemptContext,
        id: String,
    },
    /// The Agent did not take steer `id`. `ended`: no turn runs any more (it ended as the
    /// steer came in, or the idle process was let go), so it can go as the next turn.
    SteerRefused {
        context: AttemptContext,
        id: String,
        message: String,
        ended: bool,
    },
    /// A stop dropped steer `id` before the Agent read it.
    SteerWithdrawn {
        context: AttemptContext,
        id: String,
    },
}

/// meerkat's process of a session that has just gone, which the live registry may still
/// list until its next scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gone {
    /// Claude Code's registration by this pid.
    Claude(u32),
    /// The writer lock of this Codex thread.
    Codex(String),
}

/// What the live registry lists for a conversation's running process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holding {
    Claude(u32),
    Codex,
}

/// An image on its way to a draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preparing {
    /// The `ImageJob` (the desktop's) reading it.
    pub job: u64,
    /// Its width and height, when known before it is read: pasted pixels.
    pub size: Option<[u32; 2]>,
}

/// Why images were left out of a draft, or why a draft was not sent with them; localized
/// when drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachError {
    /// More than [`MAX_COUNT`](meerkat_presentation::images::MAX_COUNT) images.
    pub too_many: bool,
    /// Files that are not PNG or JPEG, by name.
    pub unsupported: Vec<String>,
    /// Images that could not be read, by name (empty for pasted pixels), and why.
    pub unreadable: Vec<(String, String)>,
}

impl AttachError {
    pub fn too_many() -> Self {
        Self {
            too_many: true,
            ..Self::default()
        }
    }
    /// One line for each kind of problem; one for each image that could not be read.
    pub fn text(&self, locale: Locale) -> String {
        use meerkat_presentation::images::MAX_COUNT;
        let mut lines = Vec::new();
        if self.too_many {
            lines.push(match locale {
                Locale::English => format!("Up to {MAX_COUNT} images per message"),
                Locale::Chinese => format!("每条消息最多 {MAX_COUNT} 张图片"),
            });
        }
        if !self.unsupported.is_empty() {
            lines.push(match locale {
                Locale::English => format!(
                    "Only PNG and JPEG images can be sent: {}",
                    self.unsupported.join(", ")
                ),
                Locale::Chinese => format!("只支持 PNG 和 JPEG：{}", self.unsupported.join("、")),
            });
        }
        for (name, error) in &self.unreadable {
            let name = match name.as_str() {
                "" => locale.text("the pasted image", "粘贴的图片"),
                name => name,
            };
            lines.push(match locale {
                Locale::English => format!("Cannot read {name}: {error}"),
                Locale::Chinese => format!("无法读取 {name}：{error}"),
            });
        }
        lines.join("\n")
    }
}

/// What a Fork of a session the Host has not opened checks of its place once its first send
/// has read the session as saved.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ForkCheck {
    /// Nothing: its place is known, or it is all of the session.
    Known,
    /// Through the last turn that has ended, which the read finds.
    LastEnded,
    /// Through `fork_at`, which must end a turn: any turn's end when `ended`, else one a
    /// later message follows (the session ran a turn when it was forked).
    Named { ended: bool },
}

/// A composer notice: fixed ones are localized when drawn, Agent text is shown as given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatError {
    /// `cwd` cannot host an Agent: it is `/` (`root`), or missing or relative. A
    /// `started` conversation cannot change its directory any more.
    Directory {
        cwd: String,
        root: bool,
        started: bool,
    },
    Unavailable,
    Exited(Option<i32>),
    /// The connection to Codex's shared daemon, which ran the turn, dropped mid-turn.
    DaemonLost,
    Agent(String),
    /// Joining a thread on Codex's shared daemon failed, for this reason; `None` when
    /// meerkat was not connected to the daemon.
    Join(Option<String>),
    /// A Fork through its original's last ended turn found no turn ended yet.
    NothingToFork,
    /// A Fork through a named place found it ends no turn of the session as saved.
    ForkPointGone,
}

fn native_taken_error() -> ChatError {
    ChatError::Agent("This session is already open in another Meerkat conversation".into())
}

impl ChatError {
    /// The phone protocol's name for it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Directory { root: true, .. } => "directory_root",
            Self::Directory { .. } => "directory_missing",
            Self::Unavailable => "agent_unavailable",
            Self::Exited(_) => "agent_exited",
            Self::DaemonLost => "daemon_lost",
            Self::Agent(_) => "agent_error",
            Self::Join(_) => "join_failed",
            Self::NothingToFork => "fork_unavailable",
            Self::ForkPointGone => "fork_point_unavailable",
        }
    }
    /// What the Agent or Codex said of it, when it said anything: the rest the code says.
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Agent(text) => Some(text),
            Self::Join(error) => error.as_deref(),
            _ => None,
        }
    }
    pub fn text(&self, locale: Locale) -> String {
        match self {
            Self::Directory {
                root: false,
                started: false,
                ..
            } => locale
                .text(
                    "This project folder no longer exists. Choose another project",
                    "该项目目录已不存在，请选择其他项目",
                )
                .into(),
            Self::Directory {
                cwd,
                root: true,
                started: false,
            } => match locale {
                Locale::English => {
                    format!("Agents cannot run in {cwd}. Choose another working directory")
                }
                Locale::Chinese => format!("Agent 不能在根目录 {cwd} 中运行，请选择其他工作目录"),
            },
            Self::Directory {
                cwd,
                root: true,
                started: true,
            } => match locale {
                Locale::English => format!(
                    "This conversation's working directory is {cwd}, where Agents cannot run. To continue, start a new conversation in an existing project"
                ),
                Locale::Chinese => format!(
                    "该会话的工作目录是根目录 {cwd}，Agent 不能在其中运行。如需继续，请在现有项目中新建会话"
                ),
            },
            Self::Directory {
                cwd,
                root: false,
                started: true,
            } => format!(
                "{}{cwd}{}",
                locale.text(
                    "This conversation's working directory no longer exists: ",
                    "该会话的工作目录已不存在：",
                ),
                locale.text(
                    ". To continue, start a new conversation in an existing project",
                    "。如需继续，请在现有项目中新建会话",
                )
            ),
            Self::Unavailable => locale
                .text(
                    "The Agent cannot take commands now",
                    "Agent 当前无法接收指令",
                )
                .into(),
            Self::Exited(code) => {
                let code = code.map_or_else(|| "-".into(), |code| code.to_string());
                match locale {
                    Locale::English => format!("The Agent process exited (code {code})"),
                    Locale::Chinese => format!("Agent 进程已退出（退出码 {code}）"),
                }
            }
            Self::DaemonLost => locale
                .text(
                    "Lost the connection to the Codex background server.",
                    "与 Codex 后台服务的连接已断开。",
                )
                .into(),
            Self::Agent(text) => text.clone(),
            Self::Join(error) => {
                let error = match error {
                    Some(error) => error.as_str(),
                    None => locale.text("not connected", "未连接"),
                };
                match locale {
                    Locale::English => format!(
                        "Can't join this conversation on the Codex background server: {error}"
                    ),
                    Locale::Chinese => format!("无法通过 Codex 后台服务加入这个会话：{error}"),
                }
            }
            Self::NothingToFork => locale
                .text(
                    "No turn of the original session has ended yet: there is nothing to fork",
                    "原会话还没有结束的轮次，没有可分叉的内容",
                )
                .into(),
            Self::ForkPointGone => locale
                .text(
                    "That reply no longer ends a turn of the session: read it again and fork from another",
                    "这条回复已不是会话中某一轮的结尾，请刷新后从其他回复分叉",
                )
                .into(),
        }
    }
}

/// The readable message in an Agent payload, or the payload itself when it has none.
fn agent_text(payload: &serde_json::Value, pointers: &[&str]) -> ChatError {
    let text = pointers
        .iter()
        .find_map(|pointer| payload.pointer(pointer)?.as_str().filter(|s| !s.is_empty()))
        .map_or_else(|| payload.to_string(), str::to_owned);
    ChatError::Agent(text)
}

/// How a turn ended, by its result: Claude's `result` or Codex's `turn/completed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    Completed,
    Interrupted,
    Failed,
}

impl TurnEnd {
    pub fn of(payload: &serde_json::Value) -> Self {
        // Claude Code reports a stopped turn as an error result, with an aborted reason.
        if payload["stopReason"] == "cancelled"
            || payload["params"]["turn"]["status"] == "interrupted"
            || matches!(
                payload["terminal_reason"].as_str(),
                Some("aborted_streaming" | "aborted_tools")
            )
        {
            Self::Interrupted
        } else if payload["is_error"] == true || payload["params"]["turn"]["status"] == "failed" {
            Self::Failed
        } else {
            Self::Completed
        }
    }
}

/// Agents never start in `/` (however spelled) or in a relative or missing directory;
/// `~` is fine.
pub fn usable_cwd(cwd: &str) -> bool {
    cwd_error(cwd, false).is_none()
}

/// Where conversations without a project run, one folder each under `documents`: meerkat's,
/// and Codex Desktop's own.
const SCRATCH_ROOTS: [&str; 2] = ["Meerkat", "Codex"];

/// Whether `cwd` is the folder of a conversation without a project: below one of
/// [`SCRATCH_ROOTS`] in `documents`, or in one of the `temp` folders, where only tests and
/// throwaway runs work.
pub fn projectless(documents: Option<&Path>, temp: &[PathBuf], cwd: &str) -> bool {
    let cwd = Path::new(cwd);
    temp.iter().any(|root| cwd.starts_with(root))
        || documents.is_some_and(|documents| {
            SCRATCH_ROOTS.iter().any(|name| {
                let root = documents.join(name);
                cwd.starts_with(&root) && cwd != root
            })
        })
}

/// The system's temp folders for [`projectless`], each also resolved: a Claude session
/// records its folder with links resolved (`/private/tmp` for `/tmp` on macOS).
pub fn temp_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![std::env::temp_dir()];
    if cfg!(unix) {
        dirs.push("/tmp".into());
    }
    let resolved: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|dir| std::fs::canonicalize(dir).ok())
        .collect();
    for dir in resolved {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Makes the folder a conversation without a project runs in: `Meerkat/<date>/<slug>` in
/// `documents`, the slug the start of its first message and numbered when taken.
pub fn make_scratch(documents: &Path, date: &str, message: &str) -> std::io::Result<PathBuf> {
    let day = documents.join(SCRATCH_ROOTS[0]).join(date);
    std::fs::create_dir_all(&day)?;
    let mut slug = String::new();
    for c in message.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug: String = slug.chars().take(40).collect();
    slug.truncate(slug.trim_end_matches('-').len());
    if slug.is_empty() {
        slug = "chat".into();
    }
    let mut folder = day.join(&slug);
    let mut n = 1;
    loop {
        match std::fs::create_dir(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                n += 1;
                folder = day.join(format!("{slug}-{n}"));
            }
            result => return result.map(|()| folder),
        }
    }
}

/// Why `cwd` cannot host an Agent, if it cannot (see [`usable_cwd`]); `started` when the
/// conversation can no longer change it.
pub fn cwd_error(cwd: &str, started: bool) -> Option<ChatError> {
    let path = Path::new(cwd);
    let real = std::fs::canonicalize(path)
        .ok()
        .filter(|real| path.is_absolute() && real.is_dir());
    match real {
        Some(real) if real.parent().is_some() => None,
        real => Some(ChatError::Directory {
            cwd: cwd.to_owned(),
            root: real.is_some(),
            started,
        }),
    }
}

fn default_slash_commands_for(
    provider: Provider,
) -> Vec<meerkat_protocol::view::SlashCommandOption> {
    match provider {
        Provider::Claude => crate::adapters::claude::default_slash_commands(),
        Provider::Codex => crate::adapters::codex::default_slash_commands(),
        Provider::Antigravity => crate::adapters::antigravity::default_slash_commands(),
    }
}

pub struct Conversation {
    pub session: Session,
    pub provider: Provider,
    pub transcript: Transcript,
    pub busy: bool,
    /// How the last turn ended badly, or why a send or the worker failed.
    pub error: Option<ChatError>,
    /// Why the turn before failed, while the message that waited for its end runs: shown
    /// until this turn ends, whose own outcome `error` then is.
    earlier: Option<ChatError>,
    pub approvals: Vec<(ApprovalId, String)>,
    pub remote_input: Option<String>,
    pub(crate) approval_outcomes: Vec<(ApprovalId, Option<String>)>,
    claimed_approvals: HashMap<ApprovalId, String>,
    /// When each request still pending or claimed began waiting; kept while a claimed one
    /// that failed goes back.
    approval_since: HashMap<ApprovalId, SystemTime>,
    /// When the current turn started: sent, or as the agent says for a followed one.
    running_since: Option<SystemTime>,
    pub(crate) pending_details: HashMap<ApprovalId, serde_json::Value>,
    pub started: bool,
    /// The worker's process has ended; the next send starts another.
    pub(crate) closed: bool,
    /// The provider's own session id, once known.
    pub native_id: Option<String>,
    /// Slash commands available for this conversation (RM-004).
    pub slash_commands: Vec<meerkat_protocol::view::SlashCommandOption>,
    /// The native session is open elsewhere: offer a Fork instead of resuming it.
    pub fork_offer: bool,
    /// How permission asks are decided, as the running session last reported it.
    pub(crate) permission: Option<Permission>,
    /// A mode the user chose that is not in effect yet: before the first message, while
    /// Claude takes it, or until Codex starts its next turn with it. The next worker
    /// launches with it.
    pub(crate) permission_choice: Option<Preset>,
    /// Why the last mode chosen did not take.
    pub(crate) permission_error: Option<PermissionError>,
    /// The preset last put in effect, which tells it apart from another preset with the
    /// same settings (config.toml may say what a named one does).
    permission_applied: Option<Preset>,
    /// The settings a Codex worker launched with none of meerkat's reported first:
    /// config.toml's own, which [`Preset::Config`] stands for once a process runs.
    config_permission: Option<CodexPermission>,
    /// Set as a worker starts, until its first report: the preset it launched with (none
    /// to follow the Agent's own settings).
    launched_with: Option<Option<Preset>>,
    /// What managed policy allows Codex, as the running worker read it.
    requirements: Option<serde_json::Value>,
    /// The Claude mode the session ran under before it went into plan mode.
    pre_plan: Option<String>,
    /// The model the session runs, by the Agent's own id, as it last reported.
    pub(crate) model: Option<String>,
    /// A model option the user chose that is not in effect yet: before the first message,
    /// while Claude takes it, or until Codex starts its next turn with it. The next worker
    /// launches with it.
    pub(crate) model_choice: Option<String>,
    /// Why the last model chosen did not take, as the Agent's SDK said.
    pub(crate) model_error: Option<String>,
    /// The option last put in effect, which tells it apart from another option running
    /// the same model (Claude's `default` and `opus`).
    model_applied: Option<String>,
    /// Set as a worker starts, until its first report of the model: the option it
    /// launched with (none to follow the Agent's own settings).
    model_launched: Option<Option<String>>,
    /// The reasoning effort the session runs at, as it last reported; `None` also under a
    /// model that takes none.
    pub(crate) effort: Option<String>,
    /// An effort the user chose that is not in effect yet, as `model_choice` is.
    /// An empty string explicitly follows the Agent's default.
    pub(crate) effort_choice: Option<String>,
    /// Why the last effort chosen did not take.
    pub(crate) effort_error: Option<String>,
    /// The effort last put in effect, which the next worker launches with.
    effort_applied: Option<String>,
    /// Set as a Claude worker starts with `--effort`, until its first report: the level it
    /// launched with. A Codex worker asks for it with its first turn instead.
    effort_launched: Option<Option<String>>,
    /// Before the first message: the user chose to run the conversation in a new git
    /// worktree of its project, which that message creates (see
    /// `HostCore::begin_worktree`); otherwise it runs in the project folder itself.
    pub(crate) worktree_choice: bool,
    /// The worktree the first message waits for, or why creating it failed.
    pub(crate) worktree_pending: Option<WorktreePending>,
    /// Another process opened the session while meerkat's still runs it: that one goes
    /// once idle, and takes no more messages meanwhile.
    pub elsewhere: bool,
    /// The worker's process as the live registry lists it, once connected.
    holding: Option<Holding>,
    /// The worker is connected to Codex's shared daemon, which runs the thread: there is
    /// no process of meerkat's.
    daemon: bool,
    /// A Fork the user left before its first message: no longer listed or shown.
    pub dropped: bool,
    /// Forked from this native session; the first worker forks it until the fork's id is known.
    fork_from: Option<String>,
    /// The anchor in `fork_from` the Fork keeps the session through; all of it when `None`.
    fork_at: Option<String>,
    /// What a Fork of a session the Host has not opened checks of its place once its first
    /// send has read the session as saved.
    fork_check: ForkCheck,
    pub context: AttemptContext,
    /// Whether a worker was ever started, so the next one gets a new attempt.
    launched: bool,
    /// The worker reported its end but may still be stopping its process.
    closing: bool,
    /// The worker let its idle process go; until it has closed, a send waits in `queued`.
    released: bool,
    /// A prompt in the transcript that goes to the next worker once the released one has closed.
    queued: Option<Prompt>,
    /// What the last worker was started with, for sending `queued` without the UI.
    launch: Option<Launch>,
    /// The ticket of the read of the saved session on its way; one under another ticket
    /// is stale.
    reading: Option<u64>,
    /// The saved session changed while a read of it was out: read it once more after.
    reread_after: Option<Session>,
    commands: Option<mpsc::Sender<Command>>,
    outputs: HashMap<String, usize>,
    /// Claude's replies being written, by message ID, that started a tool call.
    calls: HashSet<String>,
    turn_start: usize,
    /// Messages sent while a turn ran, the desktop's and the phone's, the next first: each
    /// goes as a turn of its own once the turn before has ended (see
    /// [`next_queued`](Self::next_queued)).
    pub queue: Vec<Queued>,
    /// Why the queue waits for the user to resume it.
    pub paused: Option<Pause>,
    /// Messages steered into the turn, in the order steered, until the Agent answers; those
    /// it took stay until the turn ends, for a followed Codex turn's echo of them.
    steering: Vec<Steering>,
    /// The user stopped the turn running: a steer now waits for its end instead.
    stopped_turn: bool,
    /// The user stopped the conversation since it last sent. Unlike `stopped_turn`, a turn
    /// another client starts meanwhile does not clear it: the send coming back deferred
    /// after the stop waits for the user too (see [`defer`](Self::defer)).
    stopped_send: bool,
    /// How many messages at the head of the queue came back there since the turn started
    /// (see [`return_to_head`](Self::return_to_head)); the next goes after them.
    returned: usize,
    /// A send came back deferred: it waits for the turn it ran into to end, which the
    /// conversation may not have heard of yet, so the queue goes on no sooner.
    awaiting_turn_end: bool,
    /// The queued message taken to go as the next turn, until its turn ends: deferred, it
    /// keeps its id; refused before it reached the Agent, it goes back first in the queue
    /// (see [`unsend`](Self::unsend)).
    dispatched: Option<String>,
    /// A turn ended while the user was not in the conversation, not listed then because the
    /// queued message next was to run it on (see [`unlisted_end`](Self::unlisted_end)).
    unseen_end: bool,
    /// The prompt last taken back as never sent, until the next send: told of again (the
    /// worker refused it and failed as well), it is not taken back twice.
    unsent: Option<Prompt>,
    /// Entered while its thread is on Codex's shared daemon: once the thread is read (and
    /// a released worker has closed), a worker joins it there without waiting for a send.
    /// Until that worker is connected, a failure is one to join.
    joining: bool,
    remote_attached: bool,
    /// The turn running is one another client of the shared daemon started, such as a
    /// terminal's: its prompt comes from the daemon, and its end is not meerkat's to review.
    following: bool,
    /// The session's own Claude tool calls by id, for the result that comes back to name
    /// them (see `claude_steps`).
    tools: HashMap<String, (String, serde_json::Value)>,
    /// The files each Codex file change in flight touches, by item id, without their
    /// diffs: Codex's approval of a change names only its item.
    codex_files: HashMap<String, serde_json::Value>,
    /// With no tool call running: the model writes its reply (else it thinks).
    replying: bool,
    /// Main-thread model and input footprint of the last Claude request, awaiting its result.
    claude_last_input: Option<(String, u64)>,
    /// Codex: the tokens of the thread, and of the turn running.
    codex_count: crate::agent_history::usage::CodexCount,
}

/// A conversation's title: as saved or typed (a placeholder while untitled), marked when it
/// is a Fork.
fn title(saved: &str, forked: bool, locale: Locale) -> String {
    let title = match saved {
        "" => locale.text("New conversation", "新会话"),
        title => title,
    };
    if forked {
        format!("{title}{}", locale.text(" (Fork)", "（Fork）"))
    } else {
        title.to_owned()
    }
}

/// The plan Claude asks to carry out, when pending approval `id` is its `ExitPlanMode`: as
/// the CLI read it from the plan file, or as Claude wrote it in the call.
fn plan<'a>(
    provider: Provider,
    details: &'a HashMap<ApprovalId, serde_json::Value>,
    id: &ApprovalId,
) -> Option<&'a str> {
    let detail = details.get(id)?;
    (provider == Provider::Claude && detail["tool"] == "ExitPlanMode")
        .then(|| detail["input"]["plan"].as_str().unwrap_or_default())
}

/// Whether a mode or model chosen now waits for the next turn: Codex takes its settings with
/// a turn, Claude at once (or at launch, which a message starts too).
fn waits_for_turn(provider: Provider, started: bool) -> bool {
    provider == Provider::Codex && started
}

/// The ways to answer pending approval `id`, by its details.
fn approval_options(
    provider: Provider,
    details: &HashMap<ApprovalId, serde_json::Value>,
    id: &ApprovalId,
    locale: Locale,
) -> Vec<approval::ApprovalOption> {
    let Some(detail) = details.get(id) else {
        return Vec::new();
    };
    let tool = detail["tool"].as_str().unwrap_or_default();
    let request = detail.get("request").unwrap_or(&detail["input"]);
    approval::options(provider, tool, request, locale)
}

impl crate::view::ChatFacts for Conversation {
    fn session(&self) -> &Session {
        &self.session
    }
    fn provider(&self) -> Provider {
        self.provider
    }
    fn native_id(&self) -> Option<&str> {
        self.native_id.as_deref()
    }
    fn busy(&self) -> bool {
        self.busy
    }
    fn started(&self) -> bool {
        self.started
    }
    fn dropped(&self) -> bool {
        self.dropped
    }
    fn fork_offer(&self) -> bool {
        self.fork_offer
    }
    fn asks(&self) -> bool {
        !self.approvals.is_empty()
    }
    fn ended(&self) -> bool {
        Conversation::ended(self)
    }
    fn closing(&self) -> bool {
        Conversation::closing(self)
    }
}

/// Whether native session `id` is a plain file name, as the transcript and lock files
/// named by it are: never a path that leaves their directory.
pub fn plain_id(id: &str) -> bool {
    let name = format!("{id}.jsonl");
    !id.is_empty() && std::path::Path::new(&name).file_name() == Some(name.as_ref())
}

/// ACP identifiers are opaque and hashed before use in a filesystem path.
pub fn valid_native_id(provider: Provider, id: &str) -> bool {
    if provider == Provider::Antigravity {
        !id.is_empty()
    } else {
        plain_id(id)
    }
}

/// The saved session of a native session `native_id` meerkat created itself, which no
/// history listing may show: Claude's transcript file under the config directory `root`
/// gives (the most recently modified when several projects hold one), or Codex's thread,
/// read through app-server by its id alone (`root` is not asked for). An id that is not
/// a valid native identifier has none.
pub fn saved_session(
    provider: Provider,
    root: impl FnOnce() -> Option<PathBuf>,
    native_id: &str,
    cwd: &str,
) -> Option<Session> {
    if !valid_native_id(provider, native_id) {
        return None;
    }
    let origin = match provider {
        Provider::Antigravity => {
            return crate::agent_history::antigravity::saved(&root()?, native_id);
        }
        Provider::Codex => Origin::AppServer,
        Provider::Claude => {
            let name = format!("{native_id}.jsonl");
            let file = std::fs::read_dir(root()?.join("projects"))
                .ok()?
                .flatten()
                .map(|project| project.path().join(&name))
                .filter_map(|file| {
                    let modified = std::fs::metadata(&file).ok()?.modified().ok()?;
                    Some((modified, file))
                })
                .max_by_key(|(modified, _)| *modified)?
                .1;
            Origin::File(file)
        }
    };
    Some(Session {
        provider,
        id: native_id.to_owned(),
        title: String::new(),
        cwd: cwd.to_owned(),
        source: None,
        source_raw: None,
        origin,
        updated: std::time::UNIX_EPOCH,
    })
}

#[derive(Clone)]
struct Launch {
    paths: RuntimePaths,
    cache: RuntimePaths,
    config: PathBuf,
}

#[derive(Default)]
pub struct Chat {
    pub sessions: Vec<Conversation>,
    pending: Vec<Job>,
    /// Reads of conversations' saved sessions, run as history jobs.
    reads: Vec<crate::agent_history::Job>,
    /// The last read ticket handed out.
    tickets: u64,
    /// The conversation whose worker was last told the user is in it.
    held: Option<usize>,
    /// The models each Agent offers, as the last of its workers, or a read of them,
    /// listed them.
    models: Arc<HashMap<Provider, Vec<ModelOption>>>,
    /// Agents whose models are to be read without a session, not handed out yet.
    model_reads: Vec<Provider>,
    /// Agents whose models are being read.
    reading_models: HashSet<Provider>,
    /// Why the last read of an Agent's models found none, until one does.
    model_errors: HashMap<Provider, String>,
    /// The last id handed out for a message the desktop queues.
    queue_ids: u64,
}
impl Chat {
    /// Adds a conversation without a process.
    fn push(
        &mut self,
        provider: Provider,
        session: Session,
        transcript: Transcript,
    ) -> ConversationId {
        let index = self.sessions.len();
        self.sessions.push(Conversation {
            session,
            provider,
            transcript,
            busy: false,
            error: None,
            earlier: None,
            approvals: Vec::new(),
            pending_details: HashMap::new(),
            remote_input: None,
            approval_outcomes: Vec::new(),
            claimed_approvals: HashMap::new(),
            approval_since: HashMap::new(),
            running_since: None,
            tools: HashMap::new(),
            codex_files: HashMap::new(),
            replying: false,
            claude_last_input: None,
            codex_count: Default::default(),
            started: false,
            closed: false,
            native_id: None,
            slash_commands: default_slash_commands_for(provider),
            fork_offer: false,
            permission: None,
            permission_choice: None,
            permission_error: None,
            permission_applied: None,
            config_permission: None,
            launched_with: None,
            requirements: None,
            pre_plan: None,
            model: None,
            model_choice: None,
            model_error: None,
            model_applied: None,
            model_launched: None,
            effort: None,
            effort_choice: None,
            effort_error: None,
            effort_applied: None,
            effort_launched: None,
            worktree_choice: false,
            worktree_pending: None,
            elsewhere: false,
            holding: None,
            daemon: false,
            dropped: false,
            fork_from: None,
            fork_at: None,
            fork_check: ForkCheck::Known,
            context: AttemptContext {
                session_id: index.to_string(),
                attempt: 1,
            },
            launched: false,
            closing: false,
            released: false,
            queued: None,
            launch: None,
            reading: None,
            reread_after: None,
            commands: None,
            outputs: HashMap::new(),
            calls: HashSet::new(),
            turn_start: 0,
            queue: Vec::new(),
            paused: None,
            steering: Vec::new(),
            stopped_turn: false,
            stopped_send: false,
            returned: 0,
            awaiting_turn_end: false,
            dispatched: None,
            unseen_end: false,
            unsent: None,
            joining: false,
            remote_attached: false,
            following: false,
        });
        ConversationId(index)
    }
    pub fn new_session(&mut self, provider: Provider, cwd: String) -> ConversationId {
        let id = self.sessions.len();
        let session = Session {
            provider,
            id: format!("live-{id}"),
            // Untitled until the first message; the UI shows a localized placeholder.
            title: String::new(),
            cwd,
            source: Some(crate::agent_history::SessionSource::Meerkat),
            source_raw: Some("meerkat".into()),
            origin: Origin::AppServer,
            updated: SystemTime::now(),
        };
        self.push(provider, session, Transcript::default())
    }
    /// The conversation merged with `provider`'s native session `id`, if any.
    pub fn native(&self, provider: Provider, id: &str) -> Option<usize> {
        crate::view::native(&self.sessions, provider, id)
    }
    /// The conversation of a history session, creating one without a process (its next
    /// send resumes the session) when there is none yet.
    pub fn open_history(
        &mut self,
        provider: Provider,
        session: &Session,
        transcript: Transcript,
    ) -> ConversationId {
        if let Some(index) = self.native(provider, &session.id) {
            return ConversationId(index);
        }
        let session = Session {
            provider,
            ..session.clone()
        };
        let id = self.push(provider, session, transcript);
        let chat = &mut self.sessions[id.0];
        chat.native_id = Some(chat.session.id.clone());
        chat.started = true;
        id
    }
    /// [`attach`](Self::attach), for the phone: the join does not wait for the user to be
    /// in the conversation.
    pub fn attach_remote(&mut self, provider: Provider, session: &Session) -> ConversationId {
        let id = self.attach(provider, session);
        self.sessions[id.0].remote_attached = true;
        id
    }
    /// Joins `provider`'s `session` where it runs: a Codex thread on the shared daemon.
    /// Returns meerkat's conversation of it, else one made for it. Unless a worker of
    /// meerkat's runs it (or is about to), the session is read as `session` says (the
    /// rollout the daemon names) and then joined, held, while the user is still in it,
    /// before anything is sent (see [`reloaded`](Self::reloaded)); a released worker closes
    /// first.
    pub fn attach(&mut self, provider: Provider, session: &Session) -> ConversationId {
        let index = match self.native(provider, &session.id) {
            Some(index) => index,
            None => {
                self.open_history(provider, session, Transcript::default())
                    .0
            }
        };
        let chat = &mut self.sessions[index];
        if chat.commands.is_some() || chat.queued.is_some() || chat.joining {
            return ConversationId(index);
        }
        chat.joining = true;
        // Where it runs, it may be continued: not held elsewhere.
        chat.fork_offer = false;
        // Read once it has closed, the view is the closing worker's own.
        if !chat.closing {
            self.read(index, session.clone());
        }
        ConversationId(index)
    }
    /// The worker of attempt `context`, which was to join a session where it runs, is not
    /// started: meerkat did not reach the daemon when it was due.
    pub fn unreached(&mut self, context: &AttemptContext) {
        if let Some(chat) = self.sessions.iter_mut().find(|s| &s.context == context) {
            chat.error = Some(ChatError::Join(None));
            // A prompt that was to go with the join never went.
            chat.hand_back_unsent(Pause::Failed(ChatError::Join(None)));
            chat.end(Some(ChatError::Join(None)));
            // No worker ran, so none is closing.
            chat.closing = false;
        }
    }
    pub(crate) fn inherit_shared_permission(&mut self, context: &AttemptContext) {
        if let Some(index) = self.attempt_of(context) {
            self.sessions[index].clear_permission();
        }
    }
    /// A new conversation that forks `index`'s native session when it first sends.
    pub fn fork(&mut self, index: usize) -> ConversationId {
        let original = &self.sessions[index];
        // A Fork not sent yet is forked where it branches.
        let at = original
            .fork_at
            .clone()
            .filter(|_| original.native_id.is_none());
        self.fork_of(index, original.transcript.clone(), at)
    }
    /// [`fork`](Self::fork) through anchor `at` (see [`Transcript::through`]); `None` when
    /// no message of the conversation names it.
    pub fn fork_through(&mut self, index: usize, at: &str) -> Option<ConversationId> {
        let transcript = self.sessions[index].transcript.through(at)?;
        Some(self.fork_of(index, transcript, Some(at.to_owned())))
    }
    fn fork_of(
        &mut self,
        index: usize,
        transcript: Transcript,
        at: Option<String>,
    ) -> ConversationId {
        let original = &self.sessions[index];
        let from = original.native_id.clone().or(original.fork_from.clone());
        let (provider, session) = (original.provider, original.session.clone());
        self.branch(provider, &session, transcript, from, at)
    }
    /// A new conversation that forks `session`, which meerkat does not run (it runs
    /// elsewhere), when it first sends, through anchor `at` when given; `transcript` is
    /// what is known of it so far.
    pub fn fork_session(
        &mut self,
        provider: Provider,
        session: &Session,
        transcript: Transcript,
        at: Option<String>,
    ) -> ConversationId {
        self.branch(provider, session, transcript, Some(session.id.clone()), at)
    }
    /// [`fork_session`](Self::fork_session) of a session that runs a turn elsewhere: through
    /// its last turn that has ended, which the first send finds once it has read the session
    /// as saved. With none ended, that send has nothing to fork.
    pub fn fork_session_through_ended(
        &mut self,
        provider: Provider,
        session: &Session,
    ) -> ConversationId {
        let fork = self.fork_session(provider, session, Transcript::default(), None);
        self.sessions[fork.0].fork_check = ForkCheck::LastEnded;
        fork
    }
    /// [`fork_session`](Self::fork_session) through anchor `at`, which the first send checks
    /// ends a turn once it has read the session as saved: one that had ended then, unless
    /// `ended` (nothing ran it when it was forked).
    pub fn fork_session_through(
        &mut self,
        provider: Provider,
        session: &Session,
        at: String,
        ended: bool,
    ) -> ConversationId {
        let fork = self.fork_session(provider, session, Transcript::default(), Some(at));
        self.sessions[fork.0].fork_check = ForkCheck::Named { ended };
        fork
    }
    /// A new conversation in `original`'s directory and under its title that forks native
    /// session `from` (through anchor `at`) when it first sends.
    fn branch(
        &mut self,
        provider: Provider,
        original: &Session,
        transcript: Transcript,
        from: Option<String>,
        at: Option<String>,
    ) -> ConversationId {
        let session = Session {
            provider,
            id: format!("live-{}", self.sessions.len()),
            updated: SystemTime::now(),
            source: Some(crate::agent_history::SessionSource::Meerkat),
            source_raw: Some("meerkat".into()),
            origin: Origin::AppServer,
            ..original.clone()
        };
        let fork = self.push(provider, session, transcript);
        let chat = &mut self.sessions[fork.0];
        chat.fork_from = from;
        chat.fork_at = at;
        chat.started = true;
        fork
    }
    pub fn get(&self, id: ConversationId) -> Option<&Conversation> {
        self.sessions.get(id.0)
    }
    pub fn get_mut(&mut self, id: ConversationId) -> Option<&mut Conversation> {
        self.sessions.get_mut(id.0)
    }
    /// Tells conversation `id`'s worker, when it runs, to let its process go once idle (the
    /// folder it runs in is about to be removed). True when the worker was told.
    pub(crate) fn release(&mut self, id: ConversationId) -> bool {
        self.get_mut(id)
            .filter(|chat| chat.running())
            .and_then(|chat| chat.commands.as_ref())
            .is_some_and(|commands| commands.try_send(Command::Yield).is_ok())
    }
    /// The conversation whose current attempt sent `event`; an earlier attempt's has none.
    /// Whether a live conversation other than `index` already runs the same Agent's native
    /// session `id`: a native session has one execution owner.
    fn native_taken(&self, index: usize, id: &str) -> bool {
        self.native_ids_besides(index)
            .iter()
            .any(|other| other == id)
    }

    fn native_ids_besides(&self, index: usize) -> Vec<String> {
        let provider = self.sessions[index].provider;
        self.sessions
            .iter()
            .enumerate()
            .filter(|(i, chat)| *i != index && !chat.dropped && chat.provider == provider)
            .filter_map(|(_, chat)| chat.native_id.clone())
            .collect()
    }

    pub fn conversation_of(&self, event: &ProviderEvent) -> Option<usize> {
        let context = match event {
            ProviderEvent::Message { context, .. }
            | ProviderEvent::TurnResult { context, .. }
            | ProviderEvent::Failure { context, .. }
            | ProviderEvent::ProcessExited { context, .. }
            | ProviderEvent::ApprovalRequested { context, .. }
            | ProviderEvent::ApprovalCancelled { context, .. }
            | ProviderEvent::TurnFollowed { context, .. }
            | ProviderEvent::SteerResult { context, .. }
            | ProviderEvent::InputWithdrawn { context, .. }
            | ProviderEvent::PermissionChanged { context, .. }
            | ProviderEvent::ModelChanged { context, .. }
            | ProviderEvent::EffortChanged { context, .. } => context,
        };
        self.attempt_of(context)
    }
    /// The conversation whose current attempt is `context`.
    pub fn attempt_of(&self, context: &AttemptContext) -> Option<usize> {
        self.sessions.iter().position(|s| &s.context == context)
    }
    /// Tells workers whether the user is in their conversation: `viewing`, the one the
    /// user looks at (see `HostCore::held_conversation`). A conversation the user is in
    /// keeps its process. True when the user has just entered a conversation.
    pub fn hold(&mut self, viewing: Option<ConversationId>) -> bool {
        let held = viewing.map(|id| id.0);
        if held == self.held {
            return false;
        }
        for (index, hold) in [(self.held, false), (held, true)] {
            if let Some(chat) = index.and_then(|index| self.sessions.get_mut(index)) {
                chat.hold(hold);
                // Entered, the end of its last turn is seen.
                chat.unseen_end &= !hold;
            }
        }
        self.held = held;
        held.is_some()
    }
    /// Reads conversation `index`'s saved `session` again, as a terminal may have continued
    /// it, unless meerkat runs it (see [`Conversation::ended`]). One read is out at a time:
    /// a read still queued reads the file as it is then, and one taken already is followed
    /// by one more read once it is back.
    pub fn reread(&mut self, index: usize, session: Session) {
        if self.sessions.get(index).is_some_and(Conversation::ended) {
            self.read_again(index, session);
        }
    }
    /// See [`reread`](Self::reread): one read of conversation `index` is out at a time.
    fn read_again(&mut self, index: usize, session: Session) {
        use crate::agent_history::Job as Read;
        let chat = &mut self.sessions[index];
        match chat.reading {
            None => self.read(index, session),
            Some(ticket)
                if self
                    .reads
                    .iter()
                    .any(|job| matches!(job, Read::Conversation(_, t, _) if *t == ticket)) => {}
            Some(_) => chat.reread_after = Some(session),
        }
    }
    /// Asks for a read of `session` for conversation `index`, superseding one on its way.
    fn read(&mut self, index: usize, session: Session) {
        use crate::agent_history::Job as Read;
        self.tickets += 1;
        let ticket = self.tickets;
        let chat = &mut self.sessions[index];
        let stale = chat.reading.replace(ticket);
        self.reads
            .retain(|job| !matches!(job, Read::Conversation(_, t, _) if Some(*t) == stale));
        self.reads
            .push(Read::Conversation(chat.provider, ticket, session));
    }
    /// A saved session read under `ticket`: shown unless a later read was asked for or a
    /// worker has started since, whose view is newer. A prompt waiting for it then goes.
    pub fn reloaded(&mut self, ticket: u64, result: Result<Transcript, String>) {
        let Some(index) = self
            .sessions
            .iter()
            .position(|chat| chat.reading == Some(ticket))
        else {
            return;
        };
        let hold = self.held == Some(index);
        let chat = &mut self.sessions[index];
        chat.reading = None;
        let again = chat.reread_after.take();
        if chat.commands.is_some() || chat.closing {
            return;
        }
        match result {
            Ok(transcript) => chat.show(transcript),
            // The view so far stays; a send goes ahead with it.
            Err(error) => log::warn!("Cannot read the saved session again: {error}"),
        }
        if chat.joining {
            // A prompt sent meanwhile goes with the join.
            self.pending.extend(chat.join(hold));
        } else if let Some(prompt) = chat.queued.take() {
            self.pending.extend(chat.send_queued(prompt, hold));
        } else if let Some(session) = again {
            // What changed while this read was out.
            self.reread(index, session);
        }
    }
    pub fn has_pending_reads(&self) -> bool {
        !self.reads.is_empty()
    }
    pub fn take_reads(&mut self) -> Vec<crate::agent_history::Job> {
        std::mem::take(&mut self.reads)
    }
    /// [`send_after_reading`](Self::send_after_reading) with no saved session to read.
    #[cfg(any(test, feature = "test-support"))]
    pub fn send(
        &mut self,
        id: ConversationId,
        prompt: Prompt,
        paths: RuntimePaths,
        cache: RuntimePaths,
        config: PathBuf,
    ) {
        self.send_after_reading(id, prompt, paths, cache, config, None);
    }
    /// The tests' shorthand for a message of the user's: sends `prompt` as conversation
    /// `id`'s next turn, starting a worker in `config` (the provider's config directory) when
    /// the conversation has none; the worker learns whether the user is in its conversation
    /// from the last [`hold`](Self::hold). A conversation continuing a native session (Resume
    /// or Fork) first reads it as `saved`, which a terminal may have continued, and starts its
    /// worker once that transcript is shown. While a turn runs, it is queued instead (see
    /// [`enqueue`](Self::enqueue)). A prompt that does not go is dropped. The Host sends a
    /// client's message with [`send_remote`](Self::send_remote).
    #[cfg(any(test, feature = "test-support"))]
    pub fn send_after_reading(
        &mut self,
        id: ConversationId,
        prompt: Prompt,
        paths: RuntimePaths,
        cache: RuntimePaths,
        config: PathBuf,
        saved: Option<Session>,
    ) {
        let Some(chat) = self.sessions.get(id.0) else {
            return;
        };
        if chat.busy && !prompt.is_empty() {
            let _full = self.enqueue(id, prompt);
            return;
        }
        self.send_at(id.0, prompt, paths, cache, config, saved);
    }
    /// Queues `prompt` last in conversation `id`, under a queue id of its own, as
    /// [`send_after_reading`](Self::send_after_reading) does while a turn runs. A full queue
    /// refuses it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn enqueue(&mut self, id: ConversationId, prompt: Prompt) -> Result<(), QueueFull> {
        let queue_id = self.next_queue_id();
        // No such conversation: there is no queue.
        let Some(chat) = self.sessions.get_mut(id.0) else {
            return Ok(());
        };
        chat.enqueue_prompt(queue_id, prompt)
    }
    /// Sends `prompt` as conversation `index`'s next turn. `id`: the client's input, which its
    /// delivery is reported under; `None` for a message no receipt follows. False when it did
    /// not go.
    pub fn send_remote(
        &mut self,
        index: usize,
        id: Option<String>,
        prompt: Prompt,
        runtimes: (RuntimePaths, RuntimePaths),
        config: PathBuf,
        saved: Option<Session>,
    ) -> bool {
        self.sessions[index].remote_input = id;
        let sent = self.send_at(index, prompt, runtimes.0, runtimes.1, config, saved);
        if !sent {
            self.sessions[index].remote_input = None;
        }
        sent
    }
    /// Sends `typed` as conversation `index`'s next turn, its text trimmed. False when it did
    /// not go: a turn runs, the worker cannot take it, the directory is unusable, or there is
    /// nothing to send.
    fn send_at(
        &mut self,
        index: usize,
        typed: Prompt,
        paths: RuntimePaths,
        cache: RuntimePaths,
        config: PathBuf,
        saved: Option<Session>,
    ) -> bool {
        let hold = self.held == Some(index);
        let chat = &mut self.sessions[index];
        if chat.busy || chat.closing() || chat.elsewhere || typed.is_empty() {
            return false;
        }
        if let Some(error) = cwd_error(&chat.session.cwd, chat.started) {
            chat.error = Some(error);
            return false;
        }
        let prompt = Prompt {
            text: typed.text.trim().to_owned(),
            images: typed.images,
        };
        let launch = Launch {
            paths,
            cache,
            config,
        };
        let continues = matches!(chat.next_start(), Some(Start::Resume(_) | Start::Fork(..)));
        let sent = if chat.released {
            // The released process is still closing: the next one sends this.
            chat.launch = Some(launch);
            chat.queued = Some(prompt.clone());
            true
        } else if chat.joining && chat.commands.is_none() {
            // A join is on its way (its read, or a worker closing first): the worker that
            // joins sends this; see `join`.
            chat.launch = Some(launch);
            chat.queued = Some(prompt.clone());
            true
        } else if let Some(saved) = saved.filter(|_| continues) {
            // The worker starts once the saved session is shown; see `reloaded`.
            chat.launch = Some(launch);
            chat.queued = Some(prompt.clone());
            self.read(index, saved);
            true
        } else {
            if let Some(start) = chat.next_start() {
                self.pending.push(chat.start_worker(start, launch, hold));
            }
            chat.command(Command::Send(prompt.clone()))
        };
        if sent {
            self.sessions[index].prompt(prompt);
        }
        sent
    }
    /// Tells the worker of each conversation whose Claude session the live registry
    /// (`claude`) shows open in another process, such as a terminal that resumed it, to
    /// let its process go once idle: two processes writing one session fork it silently.
    /// True if any was told.
    pub fn yield_to(&mut self, claude: &[crate::live::ClaudeLive]) -> bool {
        let mut told = false;
        for chat in &mut self.sessions {
            let (Some(pid), Some(id)) = (chat.pid(), chat.native_id.as_deref()) else {
                continue;
            };
            if chat.elsewhere
                || !claude
                    .iter()
                    .any(|live| live.session_id == id && live.pid != pid)
            {
                continue;
            }
            chat.elsewhere = match &chat.commands {
                // Dropped only behind 16 waiting commands; then the next scan asks again.
                Some(commands) => commands.try_send(Command::Yield).is_ok(),
                // Released already: the process is on its way out.
                None => true,
            };
            told |= chat.elsewhere;
        }
        told
    }
    pub fn has_pending_jobs(&self) -> bool {
        !self.pending.is_empty()
    }
    /// The models `provider` offers, once a worker or a read listed them.
    pub fn models(&self, provider: Provider) -> Option<&[ModelOption]> {
        self.models.get(&provider).map(Vec::as_slice)
    }
    /// Reads the models `provider` offers without a session, unless they are known or
    /// being read already.
    pub fn want_models(&mut self, provider: Provider) {
        if !self.models.contains_key(&provider) && self.reading_models.insert(provider) {
            self.model_reads.push(provider);
        }
    }
    pub fn take_model_reads(&mut self) -> Vec<Provider> {
        std::mem::take(&mut self.model_reads)
    }
    /// Asks a Claude process meerkat runs for the account's usage, the conversation at
    /// `preferred` first; false when none runs.
    pub(crate) fn read_claude_usage(&self, preferred: Option<usize>) -> bool {
        let preferred = preferred.and_then(|index| self.sessions.get(index));
        preferred
            .into_iter()
            .chain(self.sessions.iter())
            .any(Conversation::read_account_usage)
    }
    /// What a read of `provider`'s models found. A worker's own list, read with the
    /// user's settings, is not replaced by it.
    pub fn models_read(&mut self, provider: Provider, read: Result<Vec<ModelOption>, String>) {
        self.reading_models.remove(&provider);
        match read {
            Ok(models) if !models.is_empty() => {
                self.model_errors.remove(&provider);
                Arc::make_mut(&mut self.models)
                    .entry(provider)
                    .or_insert(models);
            }
            Ok(_) => {
                log::warn!("{provider:?} lists no models");
                self.model_errors
                    .insert(provider, "The Agent lists no models".into());
            }
            Err(error) => {
                log::warn!("Cannot read {provider:?}'s models: {error}");
                self.model_errors.insert(provider, error);
            }
        }
    }
    /// Whether `provider`'s models are being read now.
    pub(crate) fn reading_models(&self, provider: Provider) -> bool {
        self.reading_models.contains(&provider)
    }
    /// Why the last read of `provider`'s models found none, taken: reported once, the next
    /// want reads them again.
    pub(crate) fn take_model_error(&mut self, provider: Provider) -> Option<String> {
        self.model_errors.remove(&provider)
    }
    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.pending)
    }
    /// The id of the next message the Host queues.
    pub fn next_queue_id(&mut self) -> String {
        self.queue_ids += 1;
        format!("desktop:{}", self.queue_ids)
    }
    /// Applies a worker's update. Returns the process that has just gone, if the live
    /// registry listed it.
    pub fn update(&mut self, update: Update) -> Option<Gone> {
        match update {
            Update::ApprovalFailed { context, id, error } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.approval_outcomes
                        .push((id.clone(), Some(error.clone())));
                    // A plan not approved after all leaves the mode as it was.
                    if chat.plan(&id).is_some() {
                        chat.permission_choice = None;
                    }
                    if let Some(content) = chat.claimed_approvals.remove(&id) {
                        chat.approvals.push((id, content));
                    }
                    chat.error = Some(ChatError::Agent(error));
                }
            }
            Update::RemoteDelivery { .. } => {}
            // The app routes events through the Host (`Input::AgentEvent`), which marks
            // finished turns; an event that comes this way marks none.
            Update::Event(event) => {
                let _unmarked = self.accept(event);
            }
            Update::Rejected {
                context,
                message,
                input,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    match input {
                        // Sent as the process was released: it goes to the next one.
                        Some(input) if chat.released => chat.queued = Some(input),
                        // Told again, a prompt taken back already changes nothing.
                        Some(input) if chat.unsent.as_ref() == Some(&input) => {}
                        input => {
                            let reason = ChatError::Agent(message);
                            chat.error = Some(reason.clone());
                            if let Some(input) = input {
                                chat.unsend(input, Pause::Failed(reason));
                            }
                        }
                    }
                }
            }
            Update::ApprovalResolved { context, id } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.approvals.retain(|(pending, _)| pending != &id);
                    chat.claimed_approvals.remove(&id);
                    chat.approval_since.remove(&id);
                    chat.pending_details.remove(&id);
                    chat.approval_outcomes.push((id, None));
                }
            }
            Update::Spawned { context, pid } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.holding = Some(Holding::Claude(pid));
                }
            }
            // Codex binds once connected; a private app-server then holds the writer lock.
            Update::Bound {
                context,
                native_id,
                daemon,
            } => {
                let index = self.sessions.iter().position(|s| s.context == context);
                if let Some(index) = index
                    && self.native_taken(index, &native_id)
                {
                    self.sessions[index].error = Some(native_taken_error());
                } else if let Some(chat) = index.map(|index| &mut self.sessions[index]) {
                    chat.native_id = Some(native_id);
                    // The daemon's lock is not meerkat's: it stays when meerkat leaves.
                    chat.holding =
                        (chat.provider == Provider::Codex && !daemon).then_some(Holding::Codex);
                    chat.daemon = daemon;
                    chat.joining = false;
                    // Listed apart from the session: a slow `model/list` on its connection
                    // would time out and close it.
                    let provider = chat.provider;
                    if provider == Provider::Codex {
                        self.want_models(provider);
                    }
                }
            }
            Update::Deferred { context, input } => {
                if let Some(index) = self.attempt_of(&context) {
                    // A queued message keeps its id; a message sent from the draft gets one.
                    let id = match self.sessions[index].dispatched.take() {
                        Some(id) => id,
                        None => self.next_queue_id(),
                    };
                    self.sessions[index].defer(id, input);
                }
            }
            Update::Released { context } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    // A clean end: no error, and the native id stays for the next send's
                    // Resume. A prompt still on its way comes back as `Rejected`.
                    chat.released = true;
                    chat.closed = true;
                    chat.closing = true;
                    chat.commands = None;
                    chat.approvals.clear();
                    chat.claimed_approvals.clear();
                    chat.approval_since.clear();
                    chat.pending_details.clear();
                }
            }
            Update::Closed { context } => {
                let index = self.sessions.iter().position(|s| s.context == context)?;
                let hold = self.held == Some(index);
                let chat = &mut self.sessions[index];
                // A worker stopped without reporting an end (shutdown) has ended too.
                if chat.commands.is_some() {
                    chat.end(None);
                }
                // A choice still waiting on the ACP worker goes with the next launch.
                // With no pending choice, resume reads the native session's current mode.
                let pending = chat
                    .permission_choice
                    .filter(|_| chat.provider == Provider::Antigravity);
                chat.clear_permission();
                chat.permission_choice = pending;
                // A released one answers steers sent as it let go, unless it stopped first.
                chat.take_back_steers();
                chat.closing = false;
                chat.elsewhere = false;
                let gone = match chat.holding.take() {
                    Some(Holding::Claude(pid)) => Some(Gone::Claude(pid)),
                    Some(Holding::Codex) => chat.native_id.clone().map(Gone::Codex),
                    None => None,
                };
                if std::mem::take(&mut chat.released) {
                    match chat.queued.take() {
                        // Entered again meanwhile: it goes with the join below.
                        Some(prompt) if chat.joining => chat.queued = Some(prompt),
                        Some(prompt) => self.pending.extend(chat.send_queued(prompt, hold)),
                        None => chat.busy = false,
                    }
                }
                // Entered while it was closing: it joins now.
                if chat.joining && chat.commands.is_none() {
                    self.pending.extend(chat.join(hold));
                }
                return gone;
            }
            Update::PermissionApplied {
                context,
                permission,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.runs_under(permission);
                }
            }
            Update::PermissionFailed {
                context,
                permission,
                error,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context)
                    && chat.permission_choice.is_some_and(|choice| {
                        choice.matches(&permission, chat.config_permission.as_ref())
                    })
                {
                    chat.permission_choice = None;
                    chat.permission_error = Some(PermissionError::Refused(error));
                }
            }
            Update::Requirements {
                context,
                requirements,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.requirements = Some(requirements);
                }
            }
            // The Host's account usage takes it before it gets here.
            Update::AccountUsage { .. } => {}
            Update::Models { context, models } => {
                if let Some(chat) = self.sessions.iter().find(|s| s.context == context)
                    && !models.is_empty()
                {
                    Arc::make_mut(&mut self.models).insert(chat.provider, models);
                }
            }
            Update::SlashCommands { context, commands } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.slash_commands = commands;
                }
            }
            Update::ModelApplied {
                context,
                model,
                reported,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.model_runs(model, reported);
                }
            }
            Update::ModelFailed { context, error } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.model_choice = None;
                    chat.model_error = Some(error);
                }
            }
            Update::EffortApplied {
                context,
                effort,
                reported,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.effort_runs(effort, reported);
                }
            }
            Update::EffortFailed { context, error } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.effort_choice = None;
                    chat.effort_error = Some(error);
                }
            }
            Update::Steered { context, id } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.steered(&id);
                }
            }
            Update::SteerRefused {
                context,
                id,
                message,
                ended,
            } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.steer_refused(&id, message, ended);
                }
            }
            Update::SteerWithdrawn { context, id } => {
                if let Some(chat) = self.sessions.iter_mut().find(|s| s.context == context) {
                    chat.steer_withdrawn(&id);
                }
            }
        }
        None
    }
    /// Applies a provider event. Returns the provider and native id of a conversation whose
    /// turn just ended while the user was not in it: that turn waits to be reviewed.
    #[must_use = "a turn that ended unseen must be marked to review"]
    pub fn accept(&mut self, event: ProviderEvent) -> Option<(Provider, String)> {
        let index = self.conversation_of(&event)?;
        let unviewed = self.held != Some(index);
        let taken = self.native_ids_besides(index);
        let chat = &mut self.sessions[index];
        let was_busy = chat.busy;
        // Only a turn meerkat started is one to review.
        let followed = chat.following;
        let mut undelivered = false;
        match event {
            ProviderEvent::Message {
                provider, payload, ..
            } => {
                let before = chat.native_id.clone();
                chat.message(provider, &payload);
                // The Agent named a session another conversation runs: keep this one apart.
                if chat.native_id != before
                    && chat.native_id.as_ref().is_some_and(|id| taken.contains(id))
                {
                    chat.native_id = before;
                    chat.error = Some(native_taken_error());
                }
            }
            ProviderEvent::TurnResult {
                provider, payload, ..
            } => {
                let failed = TurnEnd::of(&payload) == TurnEnd::Failed;
                // The turn shows its prompt alone: no reply came before the result. One the
                // CLI started itself has no prompt, and what it shows is its reply.
                let messages = &chat.transcript.messages;
                let unanswered = messages.len() == chat.turn_start + 1
                    && messages[chat.turn_start].role == Role::User;
                if provider == "claude"
                    && !failed
                    && unanswered
                    && let Some(text) = payload["result"].as_str().filter(|s| !s.is_empty())
                {
                    chat.output("result", text, false, None);
                }
                if failed {
                    // Claude's error results other than `success` carry `errors`, not `result`.
                    let errors = payload["errors"]
                        .as_array()
                        .map(|errors| {
                            errors
                                .iter()
                                .filter_map(|e| e.as_str())
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .filter(|text| !text.is_empty());
                    chat.error = Some(errors.map_or_else(
                        || agent_text(&payload, &["/result", "/params/turn/error/message"]),
                        ChatError::Agent,
                    ));
                }
                let after = chat.transcript.messages.len();
                let turn = match provider {
                    "antigravity" => acp::turn(&payload, after, chat.running_since),
                    "claude" => {
                        chat.claude_context(&payload);
                        crate::agent_history::usage::claude_result(&payload, after)
                    }
                    _ => {
                        let tokens = chat.codex_count.take_turn();
                        crate::agent_history::usage::codex_result(&payload, tokens, after)
                    }
                };
                chat.transcript.turns.extend(turn);
                chat.busy = false;
                chat.settle();
                chat.following = false;
                chat.approvals.clear();
                chat.claimed_approvals.clear();
                chat.approval_since.clear();
                chat.pending_details.clear();
                chat.earlier = None;
                // A desktop continuation has its own delivery, never the preceding phone ID.
                chat.remote_input = None;
                // What the turn took is done with; a steer not answered yet may still come
                // back (its turn ended as it went), and goes first then.
                chat.steering.retain(|steer| !steer.delivered);
                // The turn a deferred send waited for has ended: it goes now.
                chat.awaiting_turn_end = false;
                chat.dispatched = None;
            }
            ProviderEvent::Failure { message, .. } => {
                let reason = if chat.joining {
                    ChatError::Join(Some(message.clone()))
                } else {
                    ChatError::Agent(message.clone())
                };
                if chat.joining {
                    chat.error = Some(reason.clone());
                    // Not joined: a prompt that was to go with the join never went.
                    chat.hand_back_unsent(Pause::Failed(reason.clone()));
                } else if message.contains(ACTIVE_WRITER) {
                    // Held elsewhere: the prompt was never delivered, so hand it back.
                    chat.hand_back_unsent(Pause::Failed(reason.clone()));
                    chat.fork_offer = true;
                    undelivered = true;
                } else {
                    chat.error = Some(reason.clone());
                }
                chat.end(Some(reason));
            }
            ProviderEvent::ProcessExited { code, .. } => {
                let reason = if chat.daemon && chat.provider == Provider::Codex {
                    ChatError::DaemonLost
                } else {
                    ChatError::Exited(code)
                };
                if chat.busy {
                    chat.error = Some(reason.clone());
                }
                chat.end(Some(reason));
            }
            ProviderEvent::ApprovalRequested {
                id,
                tool_name,
                mut input,
                request,
                ..
            } => {
                // Codex asks to apply a change by its item alone: name the files it touches.
                if tool_name == "item/fileChange/requestApproval"
                    && let Some(files) = input["itemId"]
                        .as_str()
                        .and_then(|item| chat.codex_files.get(item))
                    && let Some(fields) = input.as_object_mut()
                {
                    fields.entry("changes").or_insert_with(|| files.clone());
                }
                // Codex says when the request began; it may predate joining the turn.
                let since = request["startedAtMs"]
                    .as_u64()
                    .map(|ms| std::time::UNIX_EPOCH + Duration::from_millis(ms))
                    .unwrap_or_else(SystemTime::now);
                chat.approval_since.entry(id.clone()).or_insert(since);
                chat.pending_details.insert(
                    id.clone(),
                    serde_json::json!({"tool":tool_name,"input":input,"request":request}),
                );
                chat.approvals.push((id, format!("{tool_name}\n{input}")));
            }
            ProviderEvent::ApprovalCancelled { id, .. } => {
                chat.claimed_approvals.remove(&id);
                chat.approval_since.remove(&id);
                chat.pending_details.remove(&id);
                chat.approvals.retain(|(pending, _)| pending != &id)
            }
            ProviderEvent::TurnFollowed { started_at, .. } => chat.follow(started_at),
            // The worker tells it by the steer's own id (`Update::SteerWithdrawn`).
            ProviderEvent::SteerResult { id, error, .. } => match error {
                Some(message) => chat.steer_refused(&id, message, false),
                None => chat.steered(&id),
            },
            ProviderEvent::InputWithdrawn { .. } => {}
            ProviderEvent::PermissionChanged { permission, .. } => {
                chat.permission_reported(permission)
            }
            ProviderEvent::ModelChanged { model, .. } => chat.model_reported(model),
            ProviderEvent::EffortChanged { effort, .. } => chat.effort_reported(effort),
        }
        let ran = was_busy && !chat.busy && !undelivered && !followed;
        let ended = ran && unviewed;
        // A queued message going next runs the conversation on: no turn waits to be
        // reviewed, unless that message does not go after all (see `unlisted_end`).
        let runs_on = ended && chat.next_queued().is_some();
        // A turn of meerkat's own that ran ended: its end, listed now, seen, or left for the
        // message next, is the one to list. One that never ran (a queued message that did
        // not reach the Agent) leaves the end before it to list.
        if ran {
            chat.unseen_end = runs_on;
        }
        let id = chat.native_id.clone()?;
        (ended && !runs_on).then_some((chat.provider, id))
    }
}
impl Conversation {
    pub(crate) fn running_local_turn(&self) -> bool {
        self.busy && !self.following && !self.elsewhere
    }

    pub fn answer_approval(&mut self, id: ApprovalId, allow: bool) -> bool {
        self.answer_approval_choice(id, allow.into())
    }

    pub fn approval_options(
        &self,
        id: &ApprovalId,
        locale: Locale,
    ) -> Vec<approval::ApprovalOption> {
        approval_options(self.provider, &self.pending_details, id, locale)
    }

    /// Gives the conversation a command channel nothing reads, as a connected worker has.
    #[cfg(any(test, feature = "test-support"))]
    pub fn connect_for_test(&mut self) -> mpsc::Receiver<Command> {
        let (tx, rx) = mpsc::channel(8);
        self.commands = Some(tx);
        rx
    }

    pub fn answer_approval_choice(&mut self, id: ApprovalId, choice: ApprovalChoice) -> bool {
        let command = match choice {
            ApprovalChoice::Once(allow) => Command::Approval(id.clone(), allow),
            choice => {
                if !self
                    .approval_options(&id, Locale::English)
                    .iter()
                    .any(|o| o.choice == choice)
                {
                    return false;
                }
                Command::ApprovalChoice(id.clone(), choice)
            }
        };
        self.claim_approval(id, command)
    }
    /// Sends `answers` to the questions of pending `id`, which waits for its outcome
    /// meanwhile, as an approval answered does.
    pub fn answer_question(&mut self, id: ApprovalId, answers: Answers) -> bool {
        let asks = self
            .pending_details
            .get(&id)
            .is_some_and(|d| approval::asks_questions(d["tool"].as_str().unwrap_or_default()));
        asks && self.claim_approval(id.clone(), Command::Answer(id, answers))
    }
    /// Sends the answer to pending approval `id`, which waits for its outcome meanwhile.
    fn claim_approval(&mut self, id: ApprovalId, command: Command) -> bool {
        let Some(at) = self.approvals.iter().position(|(p, _)| p == &id) else {
            return false;
        };
        if !self.command(command) {
            return false;
        }
        let (_, content) = self.approvals.remove(at);
        self.claimed_approvals.insert(id, content);
        true
    }
    /// The plan Claude asks to carry out, when approval `id` is its `ExitPlanMode`: as the
    /// CLI read it from the plan file, or as Claude wrote it in the call.
    pub fn plan(&self, id: &ApprovalId) -> Option<&str> {
        plan(self.provider, &self.pending_details, id)
    }
    /// The presets a plan can be carried out under, the first the one to suggest: the
    /// mode before planning when that was auto, then accepting edits, then asking.
    pub fn plan_starts(&self) -> Vec<Preset> {
        let auto = (self.pre_plan.as_deref() == Some("auto")).then_some(Preset::Auto);
        auto.into_iter()
            .chain([Preset::AcceptEdits, Preset::Manual])
            .collect()
    }
    /// Answers the plan of approval `id`. Starting it approves it, then switches to the
    /// preset; keeping on planning declines it, with what to change.
    pub fn answer_plan(&mut self, id: ApprovalId, answer: PlanAnswer) -> bool {
        if self.plan(&id).is_none() {
            return false;
        }
        match answer {
            PlanAnswer::Start(preset) => {
                let Some(mode) = preset
                    .claude_mode()
                    .filter(|_| self.plan_starts().contains(&preset))
                else {
                    return false;
                };
                if !self.claim_approval(id.clone(), Command::ApprovePlan(id, mode.into())) {
                    return false;
                }
                self.permission_choice = Some(preset);
                self.permission_error = None;
                true
            }
            PlanAnswer::KeepPlanning(feedback) => {
                let feedback = feedback.trim();
                let message = if feedback.is_empty() {
                    "The user wants to keep planning and has not approved this plan.".to_owned()
                } else {
                    format!(
                        "The user wants to keep planning and has not approved this plan. Their feedback: {feedback}"
                    )
                };
                let decision = claude_code_sdk::ApprovalDecision::Deny { message };
                let command = Command::ApprovalChoice(id.clone(), ApprovalChoice::Claude(decision));
                self.claim_approval(id, command)
            }
        }
    }

    pub fn remote_waiting_send(&self) -> bool {
        self.commands.is_none() && self.queued.is_some()
    }
    pub fn remote_connecting(&self) -> bool {
        self.joining
    }
    pub fn remote_interrupt_available(&self) -> bool {
        self.busy
            && (self.remote_waiting_send()
                || self.commands.as_ref().is_some_and(|tx| !tx.is_closed()))
    }

    /// Why a Fork whose place its read was to find or check has none to go from.
    fn fork_unchecked(&self) -> Option<ChatError> {
        if self.native_id.is_some() {
            return None;
        }
        match self.fork_check {
            ForkCheck::Known => None,
            ForkCheck::LastEnded => Some(ChatError::NothingToFork),
            ForkCheck::Named { .. } => Some(ChatError::ForkPointGone),
        }
    }
    /// The native session this Fork branches off until its own id is known.
    pub fn fork_from(&self) -> Option<&str> {
        self.fork_from
            .as_deref()
            .filter(|_| self.native_id.is_none())
    }
    /// How the next send starts a worker, or `None` while one is running or closing.
    pub fn next_start(&self) -> Option<Start> {
        if self.commands.is_some() || self.closing {
            return None;
        }
        Some(match (&self.native_id, &self.fork_from) {
            (Some(id), _) => Start::Resume(id.clone()),
            (None, Some(id)) => Start::Fork(id.clone(), self.fork_at.clone()),
            (None, None) => Start::New,
        })
    }
    /// Its first message waits for the worktree being created for it.
    pub(crate) fn worktree_creating(&self) -> bool {
        self.worktree_pending == Some(WorktreePending::Creating)
    }
    /// A worker of meerkat's runs the session, or is connecting to it.
    fn running(&self) -> bool {
        self.commands.is_some() && !self.released
    }
    /// Asks the Claude process this conversation runs for the account's usage; false when
    /// none runs it.
    fn read_account_usage(&self) -> bool {
        self.provider == Provider::Claude
            && self.running()
            && !self.closed
            && self
                .commands
                .as_ref()
                .is_some_and(|tx| tx.try_send(Command::ReadUsage).is_ok())
    }
    /// The preset the session runs under, as far as it has said.
    pub fn permission_preset(&self) -> Option<Preset> {
        let reported = self.permission.as_ref()?;
        let config = self.config_permission.as_ref();
        self.permission_applied
            .filter(|preset| preset.matches(reported, config))
            .or_else(|| Preset::reported(reported, config))
            .filter(|&preset| preset != Preset::Config || !self.daemon || config.is_some())
    }
    /// The preset to show as in effect: what the session said, else for Codex that has
    /// said nothing yet, config.toml's own settings, which it launches with.
    pub fn permission_current(&self) -> Option<Preset> {
        self.permission_preset()
            .or((self.provider == Provider::Codex
                && self.permission.is_none()
                && !self.joining
                && !self.daemon)
                .then_some(Preset::Config))
    }
    /// The presets to choose from, each with why it cannot be chosen now.
    pub fn permission_options(&self) -> Vec<(Preset, Option<PermissionError>)> {
        Preset::of(self.provider)
            .iter()
            .map(|&preset| {
                let why = if preset.disallowed(self.requirements.as_ref()) {
                    Some(PermissionError::Disallowed)
                } else if preset == Preset::Config
                    && self.running()
                    && self.config_permission.is_none()
                {
                    Some(PermissionError::ConfigUnknown)
                } else {
                    None
                };
                (preset, why)
            })
            .collect()
    }
    /// Whether a mode chosen now waits for the next turn: Codex takes its settings with a
    /// turn, Claude at once (or at launch, which a message starts too).
    pub fn permission_waits_for_turn(&self) -> bool {
        waits_for_turn(self.provider, self.started)
    }
    fn clear_permission(&mut self) {
        self.permission = None;
        self.permission_choice = None;
        self.permission_applied = None;
        self.permission_error = None;
        self.config_permission = None;
        self.launched_with = None;
        self.pre_plan = None;
    }
    /// Chooses how permission asks are decided. A running process takes it (Codex from its
    /// next turn); otherwise the next one launches with it.
    pub fn set_permission(&mut self, preset: Preset) -> bool {
        if !Preset::of(self.provider).contains(&preset) {
            return false;
        }
        self.permission_error = None;
        let options = self.permission_options();
        if let Some((_, Some(why))) = options.into_iter().find(|(p, _)| *p == preset) {
            self.permission_error = Some(why);
            return false;
        }
        // In effect already, and nothing else on its way to replace it.
        if self.permission_choice.is_none()
            && self.permission_preset() == Some(preset)
            && (self.provider != Provider::Antigravity || self.running())
        {
            return true;
        }
        if self.running()
            && let Some(permission) =
                preset.permission(self.provider, self.config_permission.as_ref())
            && !self.command(Command::SetPermission(permission))
        {
            return false;
        }
        self.permission_choice = Some(preset);
        true
    }
    /// The settings to launch the next worker with, if any of meerkat's: what was chosen,
    /// else what the session ran under. `Config` launches with none.
    fn launch_permission(&mut self) -> Option<Permission> {
        let preset = self.permission_choice.or(self.permission_preset());
        self.launched_with = Some(preset);
        preset
            .filter(|&preset| preset != Preset::Config)
            .and_then(|preset| preset.permission(self.provider, None))
    }
    /// The session reports the settings it runs under: as its worker starts, and on each
    /// change, whoever made it.
    fn permission_reported(&mut self, permission: Permission) {
        if let Some(launched) = self.launched_with.take() {
            // Launched with none of meerkat's settings: these are the Agent's own.
            if let (None | Some(Preset::Config), Permission::Codex(own)) = (launched, &permission) {
                self.config_permission = Some(own.clone());
            }
            self.permission_applied =
                launched.or((self.provider == Provider::Codex).then_some(Preset::Config));
            if self.provider != Provider::Antigravity && self.permission_choice == launched {
                self.permission_choice = None;
            }
        }
        self.runs_under(permission);
    }
    /// The session runs under `permission` now; the mode it leaves for plan mode is kept.
    fn runs_under(&mut self, permission: Permission) {
        if let (Some(Permission::Claude(was)), Permission::Claude(now)) =
            (&self.permission, &permission)
            && now == "plan"
            && was != "plan"
        {
            self.pre_plan = Some(was.clone());
        }
        self.permission = Some(permission);
        self.settle_permission();
    }
    /// A choice the session now runs under is in effect.
    fn settle_permission(&mut self) {
        let Some(reported) = &self.permission else {
            return;
        };
        if let Some(choice) = self
            .permission_choice
            .filter(|choice| choice.matches(reported, self.config_permission.as_ref()))
        {
            self.permission_applied = Some(choice);
            self.permission_choice = None;
        }
    }
    /// The option of `options` the session runs, as far as it has said.
    pub fn model_current<'a>(&self, options: &'a [ModelOption]) -> Option<&'a ModelOption> {
        model::current(
            options,
            self.model.as_deref()?,
            self.model_applied.as_deref(),
        )
    }
    /// Whether a model chosen now waits for the next turn: Codex takes it with a turn,
    /// Claude at once (or at launch, which a message starts too).
    pub fn model_waits_for_turn(&self) -> bool {
        self.permission_waits_for_turn()
    }
    /// Chooses the model `option` of `options`, the Agent's list. A running process takes
    /// it (Codex from its next turn); otherwise the next one launches with it.
    pub fn set_model(&mut self, option: &ModelOption, options: &[ModelOption]) {
        self.model_error = None;
        // In effect already, and nothing else on its way to replace it.
        if self.model_choice.is_none()
            && self
                .model_current(options)
                .is_some_and(|o| o.id == option.id)
        {
            return;
        }
        self.model_choice = Some(option.id.clone());
        // An effort the new model does not take goes: the Agent picks the new model's.
        let takes = |effort: &Option<String>| {
            effort
                .as_ref()
                .is_none_or(|e| e.is_empty() || option.efforts.contains(e))
        };
        if !takes(&self.effort_choice) {
            self.effort_choice = None;
        }
        if !takes(&self.effort_applied) {
            self.effort_applied = None;
        }
        if self.running() {
            self.command(Command::SetModel(option.id.clone()));
            // A restored Codex default was resolved for the previous model; resolve it
            // again after changing model instead of carrying that model's fixed level.
            if self
                .effort_choice
                .as_ref()
                .or(self.effort_applied.as_ref())
                .is_some_and(|e| e.is_empty())
            {
                self.effort_choice = Some(String::new());
                self.command(Command::SetEffort(String::new()));
            }
        }
    }
    /// The model an effort is chosen for: the one chosen, else the one running, else, before
    /// the session says, the Agent's default.
    pub fn model_target<'a>(&self, options: &'a [ModelOption]) -> Option<&'a ModelOption> {
        match &self.model_choice {
            Some(choice) => options.iter().find(|o| &o.id == choice),
            None if self.model.is_none() => options.iter().find(|o| o.default),
            None => self.model_current(options),
        }
    }
    /// The reasoning efforts that can be chosen: those the target model takes.
    pub fn effort_options<'a>(&self, options: &'a [ModelOption]) -> &'a [String] {
        self.model_target(options).map_or(&[], |o| &o.efforts)
    }
    /// Chooses reasoning effort `level`, one of [`effort_options`](Self::effort_options). A
    /// running process takes it (Codex from its next turn); otherwise the next one launches
    /// with it.
    pub fn set_effort(&mut self, level: &str, options: &[ModelOption]) {
        if self.effort_options(options).is_empty()
            || (!level.is_empty() && !self.effort_options(options).iter().any(|l| l == level))
        {
            return;
        }
        self.effort_error = None;
        // In effect already, and nothing else on its way to replace it.
        if self.effort_choice.is_none()
            && self.effort.as_deref() == Some(level)
            && self.effort_applied.as_deref() == Some(level)
        {
            return;
        }
        self.effort_choice = Some(level.to_owned());
        if self.running() {
            self.command(Command::SetEffort(level.to_owned()));
        }
    }
    /// The effort to launch the next worker with, if any: what was chosen, else what was put
    /// in effect before.
    fn launch_effort(&mut self) -> Option<String> {
        let level = self.effort_choice.clone().or(self.effort_applied.clone());
        // Codex takes it with the first turn, which reports it applied.
        self.effort_launched = (self.provider == Provider::Claude).then(|| level.clone());
        level
    }
    /// The session reports the effort it runs at: as a Claude worker starts, and on each
    /// change.
    fn effort_reported(&mut self, effort: Option<String>) {
        if let Some(launched) = self.effort_launched.take() {
            if launched.as_deref() == Some("") || (launched.is_some() && launched == effort) {
                self.effort_applied.clone_from(&launched);
            }
            if self.effort_choice == launched {
                self.effort_choice = None;
            }
        }
        self.effort = effort;
    }
    /// The session runs at `level` now, and `reported` is the effort the Agent said.
    fn effort_runs(&mut self, level: String, reported: Option<String>) {
        if self.effort_choice.as_ref() == Some(&level) {
            self.effort_choice = None;
        }
        self.effort_applied = Some(level);
        self.effort = reported;
    }
    /// The model option to launch the next worker with, if any: what was chosen, else what
    /// was put in effect before.
    fn launch_model(&mut self) -> Option<String> {
        let id = self.model_choice.clone().or(self.model_applied.clone());
        self.model_launched = Some(id.clone());
        id
    }
    /// The session reports the model it runs: as its worker starts, and on each change.
    fn model_reported(&mut self, model: String) {
        if let Some(launched) = self.model_launched.take() {
            if launched.is_some() {
                self.model_applied.clone_from(&launched);
            }
            if self.model_choice == launched {
                self.model_choice = None;
            }
        }
        if self
            .model
            .as_ref()
            .is_some_and(|previous| previous != &model)
        {
            self.transcript.context_window = None;
            self.claude_last_input = None;
        }
        self.model = Some(model);
    }
    /// The session runs on option `id` now, and `reported` is the model the Agent said.
    fn model_runs(&mut self, id: String, reported: Option<String>) {
        if self.model_choice.as_ref() == Some(&id) {
            self.model_choice = None;
        }
        if self.model_applied.as_ref() != Some(&id) {
            self.transcript.context_window = None;
            self.claude_last_input = None;
        }
        self.model_applied = Some(id);
        if reported.is_some() {
            self.model = reported;
        }
    }
    pub fn title(&self, locale: Locale) -> String {
        title(&self.session.title, self.fork_from.is_some(), locale)
    }
    /// While true, the ended worker is still stopping its process; sending waits for
    /// its `Closed` so two processes never run the same session. A released worker's
    /// conversation takes the send and delivers it once the process has closed.
    pub fn closing(&self) -> bool {
        self.closing && !self.released
    }
    /// No worker of meerkat's runs the session or is closing, and no prompt or join waits
    /// for one: the saved session is all there is, and a terminal may continue it.
    pub fn ended(&self) -> bool {
        self.commands.is_none() && !self.closing && self.queued.is_none() && !self.joining
    }
    /// A native session opened with nothing shown yet while its saved session is read:
    /// until then, what is saved is what it says.
    pub fn unread(&self) -> bool {
        self.native_id.is_some() && self.reading.is_some() && self.transcript.messages.is_empty()
    }
    /// The error the composer shows: `error`, else why the turn before failed while the
    /// message that waited for it runs.
    pub fn shown_error(&self) -> Option<&ChatError> {
        self.error.as_ref().or(self.earlier.as_ref())
    }
    /// The pid of the worker's Claude Code process, while it runs.
    pub fn pid(&self) -> Option<u32> {
        match self.holding {
            Some(Holding::Claude(pid)) => Some(pid),
            _ => None,
        }
    }
    /// Replaces the transcript with the saved one; a prompt waiting to be sent stays last.
    /// A Fork not sent yet shows its original through where it branches, and keeps what it
    /// shows when the saved session no longer names that.
    fn show(&mut self, transcript: Transcript) {
        if self.native_id.is_none() {
            match self.fork_check {
                ForkCheck::Known => {}
                ForkCheck::LastEnded => {
                    if let Some((_, at)) = transcript.fork_points(false).last() {
                        self.fork_at = Some(at.to_owned());
                        self.fork_check = ForkCheck::Known;
                    }
                }
                ForkCheck::Named { ended } => {
                    let at = self.fork_at.as_deref();
                    if transcript.fork_points(ended).any(|(_, a)| Some(a) == at) {
                        self.fork_check = ForkCheck::Known;
                    }
                }
            }
        }
        let transcript = match self.fork_at.as_deref().filter(|_| self.native_id.is_none()) {
            Some(at) => match transcript.through(at) {
                Some(kept) => kept,
                None => return,
            },
            None => transcript,
        };
        self.transcript = transcript;
        self.outputs.clear();
        self.turn_start = self.transcript.messages.len();
        if let Some(prompt) = &self.queued {
            let message = Message::new(Role::User, prompt.text.clone());
            self.transcript
                .messages
                .push(Arc::new(message.with_images(prompt.images.clone())));
            self.transcript.plan.prompt();
        }
    }
    /// Tells the worker, if any, whether the user is in this conversation.
    fn hold(&mut self, hold: bool) {
        // Dropped only behind 16 waiting commands; the worker then keeps its previous
        // hold until the next change, and a release is undone by the next send.
        if let Some(commands) = &self.commands {
            let _ = commands.try_send(Command::Hold(hold));
        }
    }
    /// A worker for this conversation's next attempt; commands go to it from now on.
    fn start_worker(&mut self, start: Start, launch: Launch, hold: bool) -> Job {
        if std::mem::replace(&mut self.launched, true) {
            self.context.attempt += 1;
        }
        let (tx, rx) = mpsc::channel(16);
        self.commands = Some(tx);
        self.closed = false;
        // A leftover finding of a send that never had a worker is outdated now.
        if matches!(self.error, Some(ChatError::Unavailable)) {
            self.error = None;
        }
        // From now on the worker's view is newer than any read on its way.
        self.reading = None;
        self.reread_after = None;
        self.launch = Some(launch.clone());
        // This worker runs it, whatever else was to; where, it says once connected.
        self.joining = false;
        self.following = false;
        self.daemon = false;
        // Read again by this worker: the last one's may be stale, and it may not be Codex's.
        self.requirements = None;
        // Background agents run in the process that launched them; this one runs none of
        // them until its events say otherwise.
        use crate::agent_history::{activity::Step, subagents::Status};
        let running =
            |step: &Step| matches!(step, Step::Subagent(agent) if agent.status == Status::Running);
        // Rows with none running stay shared, not copied.
        for row in &mut self.transcript.activity {
            if !row.steps.iter().any(running) {
                continue;
            }
            for step in &mut Arc::make_mut(row).steps {
                if let Step::Subagent(agent) = step
                    && agent.status == Status::Running
                {
                    agent.status = Status::Unknown;
                }
            }
        }
        Job {
            provider: self.provider,
            cwd: PathBuf::from(&self.session.cwd),
            context: self.context.clone(),
            start,
            paths: launch.paths,
            cache: launch.cache,
            commands: rx,
            config: launch.config,
            hold,
            release_after: RELEASE_AFTER,
            daemon: None,
            attach: false,
            permission: self.launch_permission(),
            model: self.launch_model(),
            effort: self.launch_effort(),
            instructions: None,
        }
    }
    /// Sends a prompt that waited for the released process to close, in a new one that
    /// resumes the session. The prompt is in the transcript already.
    fn send_queued(&mut self, prompt: Prompt, hold: bool) -> Option<Job> {
        let launch = self.next_start().zip(self.launch.clone());
        let error = cwd_error(&self.session.cwd, self.started)
            .or_else(|| self.fork_unchecked())
            .or_else(|| launch.is_none().then_some(ChatError::Unavailable));
        let Some((start, launch)) = launch.filter(|_| error.is_none()) else {
            let reason = error.unwrap_or(ChatError::Unavailable);
            self.error = Some(reason.clone());
            self.unsend(prompt, Pause::Failed(reason));
            return None;
        };
        let job = self.start_worker(start, launch, hold);
        self.command(Command::Send(prompt));
        Some(job)
    }
    /// The worker that joins this conversation's session where it runs: a Codex thread on
    /// the shared daemon. It joins while the user is still in it (`hold`), for the phone, or
    /// for a prompt sent while the join was on its way, which goes with it; held only by the
    /// first two. Otherwise there is no join.
    fn join(&mut self, hold: bool) -> Option<Job> {
        let keep = hold || self.remote_attached;
        let Some(id) = self
            .native_id
            .clone()
            .filter(|_| keep || self.queued.is_some())
        else {
            self.joining = false;
            // No session to join: what was to go with it is the user's again.
            if let Some(prompt) = self.queued.take() {
                self.unsend(prompt, Pause::Failed(ChatError::Join(None)));
            }
            return None;
        };
        // Nothing is launched on the daemon: no runtime is resolved, and the config
        // directory is the one known at dispatch.
        let launch = self.launch.clone().unwrap_or_else(|| Launch {
            paths: RuntimePaths::default(),
            cache: RuntimePaths::default(),
            config: PathBuf::new(),
        });
        self.clear_permission();
        let mut job = self.start_worker(Start::Resume(id), launch, keep);
        // The first report is the shared thread's state, not a default we applied.
        self.launched_with = None;
        job.attach = true;
        self.joining = true;
        // Joining again, what ended it last time is past.
        self.error = None;
        self.earlier = None;
        // Sent while joining, shown already: it goes once the worker has joined.
        if let Some(prompt) = self.queued.take() {
            self.command(Command::Send(prompt));
        }
        Some(job)
    }
    /// Queues `typed` last as message `id`, its text trimmed, as the tests' shorthand. A full
    /// queue refuses it. A client's message is queued as it came (see
    /// [`enqueue`](Self::enqueue)).
    #[cfg(any(test, feature = "test-support"))]
    pub fn enqueue_prompt(&mut self, id: String, typed: Prompt) -> Result<(), QueueFull> {
        if self.queue.len() >= QUEUE_LIMIT {
            return Err(QueueFull);
        }
        let prompt = Prompt {
            text: typed.text.trim().to_owned(),
            images: typed.images,
        };
        self.insert_queued(self.queue.len(), Queued::new(id, prompt));
        Ok(())
    }
    /// Queues `item` last.
    pub fn enqueue(&mut self, item: Queued) -> Result<(), QueueFull> {
        if self.queue.len() >= QUEUE_LIMIT {
            return Err(QueueFull);
        }
        self.queue.push(item);
        Ok(())
    }
    /// Takes queued message `id` out of the queue.
    pub fn remove_queued(&mut self, id: &str) -> Option<Queued> {
        let at = self.queue.iter().position(|item| item.id == id)?;
        Some(self.unqueue(at))
    }
    /// Replaces queued message `id`'s text where it is; its images stay, and why it was
    /// refused before is past.
    pub fn replace_queued_text(&mut self, id: &str, text: String) -> bool {
        let Some(item) = self.queue.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        item.prompt.text = text;
        item.error = None;
        true
    }
    /// Steers `prompt`, message `id`, into the running turn: it shows in the turn at once,
    /// and the Agent takes it as it goes on. `slot`: where it was in the queue, `None` when
    /// it comes from the draft. After a stop, or before a worker takes commands (a read, a
    /// closing process or a join on its way), it is not steered but waits first in the
    /// queue, to go once this turn has ended. False when it was not steered (no turn runs,
    /// or the worker cannot take it): it is back in the queue where it came from, and one
    /// from the draft is dropped.
    pub fn steer(&mut self, id: String, prompt: Prompt, slot: Option<usize>) -> bool {
        if !self.busy {
            self.give_back(id, prompt, slot);
            return false;
        }
        if self.stopped_turn || self.commands.is_none() {
            let item = Queued {
                held_send: true,
                ..Queued::new(id, prompt)
            };
            self.return_to_head(item, None);
        } else {
            let message = Message::new(Role::User, prompt.text.clone());
            let message = message.with_images(prompt.images.clone());
            self.transcript.messages.push(Arc::new(message));
            self.transcript.plan.prompt();
            let command = Command::Steer {
                id: id.clone(),
                prompt: prompt.clone(),
            };
            if !self.command(command) {
                self.retract(&prompt);
                self.give_back(id, prompt, slot);
                return false;
            }
            self.session.updated = SystemTime::now();
            self.steering.push(Steering {
                id,
                prompt,
                slot,
                delivered: false,
                echoed: false,
                stopped: false,
            });
        }
        true
    }
    /// Puts message `id`, not steered, back in the queue at `slot`, where it came from; one
    /// from the draft (no slot) is dropped.
    fn give_back(&mut self, id: String, prompt: Prompt, slot: Option<usize>) {
        if let Some(at) = slot {
            self.insert_queued(at, Queued::new(id, prompt));
        }
    }
    /// Stops the running turn. What is queued then waits for the user to resume the queue,
    /// sends held for the turn's end included, and so does what was steered into the turn
    /// and comes back unread. False when the worker could not be told.
    pub fn stop(&mut self) -> bool {
        // A stop the worker was not told of stops nothing: the turn and the queue go on.
        if !self.command(Command::Interrupt) {
            return false;
        }
        if !self.queue.is_empty() {
            self.paused = Some(Pause::Stopped);
            // Held before this stop, a send waits for the user too; one held after it goes.
            self.hold_none();
        }
        if self.busy {
            self.stopped_turn = true;
            self.stopped_send = true;
        }
        for steer in &mut self.steering {
            steer.stopped = true;
        }
        true
    }
    /// Lets the queue go on by itself again.
    pub fn resume_queue(&mut self) {
        self.paused = None;
    }
    /// Queued message `id` goes as the next turn, even while the queue is paused, as soon as
    /// no turn runs (see [`Queued::held_send`]): first, after sends already held so; why it
    /// was refused before is past. False when it is not in the queue.
    pub fn send_first(&mut self, id: &str) -> bool {
        let Some(at) = self.queue.iter().position(|item| item.id == id) else {
            return false;
        };
        let item = self.unqueue(at);
        let item = Queued {
            error: None,
            held_send: true,
            ..item
        };
        let held = self.queue.iter().take_while(|q| q.held_send).count();
        self.insert_queued(held, item);
        true
    }
    /// The queued message to send as the next turn once no turn runs: the first, unless the
    /// queue is paused and it is no held send. None while a steer waits for the Agent's
    /// answer (refused because its turn ended, it goes first), and while a deferred send
    /// waits for the turn it ran into to end.
    pub fn next_queued(&self) -> Option<&Queued> {
        if self.awaiting_turn_end || self.steering.iter().any(|steer| !steer.delivered) {
            return None;
        }
        let first = self.queue.first()?;
        (self.paused.is_none() || first.held_send).then_some(first)
    }
    /// Takes [`next_queued`](Self::next_queued) to send as the next turn. Why the turn before
    /// failed, if it did, stays shown while it runs: the user may not have seen it yet.
    pub fn take_next_queued(&mut self) -> Option<Queued> {
        self.next_queued()?;
        let item = self.unqueue(0);
        self.earlier = self.error.take();
        self.dispatched = Some(item.id.clone());
        Some(item)
    }
    /// Puts `item`, just taken from the head of the queue, back there: it did not go. With a
    /// `pause`, the queue waits for the user for that reason. As nothing is dropped, it may
    /// take the queue past [`QUEUE_LIMIT`].
    pub fn put_back_queued(&mut self, item: Queued, pause: Option<Pause>) {
        self.insert_queued(0, item);
        if pause.is_some() {
            self.paused = pause;
            // It and any send held with it wait for the user, not to be tried again at once.
            self.hold_none();
        }
        self.restore_failure();
        self.dispatched = None;
    }
    /// Makes the sends held in the queue wait like the rest, for the user to resume it.
    fn hold_none(&mut self) {
        for queued in &mut self.queue {
            queued.held_send = false;
        }
    }
    /// Puts `item` back at the head of the queue, after what came back there before it since
    /// the turn started, and with sends held for the turn's end ahead of the rest: they keep
    /// the order they were sent in. With a `pause`, the queue waits for the user for that
    /// reason. As nothing is dropped, it may take the queue past [`QUEUE_LIMIT`].
    fn return_to_head(&mut self, item: Queued, pause: Option<Pause>) {
        let held = self
            .queue
            .iter()
            .take_while(|queued| queued.held_send)
            .count();
        let at = if item.held_send {
            held
        } else {
            self.returned.max(held)
        };
        self.insert_queued(at, item);
        self.returned = self.returned.max(at + 1);
        if pause.is_some() {
            self.paused = pause;
        }
    }
    /// The message a failure of the turn before was kept for (see
    /// [`take_next_queued`](Self::take_next_queued)) has not run: that failure is the error
    /// shown again, unless another is.
    fn restore_failure(&mut self) {
        if self.error.is_none() {
            self.error = self.earlier.take();
        }
        self.earlier = None;
    }
    /// Puts `item` in the queue at `at`, its end at most; one coming back may take the queue
    /// past [`QUEUE_LIMIT`]. The messages come back to the head grow by one coming in among
    /// them.
    fn insert_queued(&mut self, at: usize, item: Queued) {
        let at = at.min(self.queue.len());
        if at < self.returned {
            self.returned += 1;
        }
        self.queue.insert(at, item);
    }
    /// Takes queue item `at` out; the messages come back to the head move up when it was
    /// ahead of them. An emptied queue has nothing left to pause.
    fn unqueue(&mut self, at: usize) -> Queued {
        let item = self.queue.remove(at);
        if at < self.returned {
            self.returned -= 1;
        }
        if self.queue.is_empty() {
            self.paused = None;
        }
        item
    }
    /// The Agent took steer `id`.
    fn steered(&mut self, id: &str) {
        if let Some(steer) = self.steering.iter_mut().find(|steer| steer.id == id) {
            steer.delivered = true;
        }
    }
    /// The Agent did not take steer `id`, saying `message`; `ended`: no turn ran any more.
    /// It leaves the turn: refused while the turn ran, it goes back in the queue where it came
    /// from, with the reason (one from the draft is dropped); once the turn ended, it goes
    /// first as the next turn, a steer being for now. Back from a turn the user stopped, the
    /// queue waits for the user.
    fn steer_refused(&mut self, id: &str, message: String, ended: bool) {
        let Some(steer) = self.unsteer(id) else {
            return;
        };
        let item = Queued::new(steer.id, steer.prompt);
        if ended {
            let item = Queued {
                held_send: !steer.stopped,
                ..item
            };
            self.return_to_head(item, steer.stopped.then_some(Pause::Stopped));
        } else if let Some(at) = steer.slot {
            let item = Queued {
                error: Some(message),
                ..item
            };
            self.insert_queued(at, item);
            if steer.stopped {
                self.paused = Some(Pause::Stopped);
            }
        }
    }
    /// A stop dropped steer `id` before the Agent read it: it leaves the turn and waits first
    /// in the queue for the user to resume it.
    fn steer_withdrawn(&mut self, id: &str) {
        if let Some(steer) = self.unsteer(id) {
            let item = Queued::new(steer.id, steer.prompt);
            self.return_to_head(item, Some(Pause::Stopped));
        }
    }
    /// Steer `id`, which the Agent did not take, out of the turn it shows in.
    fn unsteer(&mut self, id: &str) -> Option<Steering> {
        let at = self.steering.iter().position(|steer| steer.id == id)?;
        let steer = self.steering.remove(at);
        self.retract(&steer.prompt);
        Some(steer)
    }
    /// Takes the last user message showing `prompt` out of the transcript; what is shown
    /// after it moves up.
    fn retract(&mut self, prompt: &Prompt) {
        if let Some(index) = self.transcript.messages.iter().rposition(|m| {
            m.role == Role::User && m.text == prompt.text && m.images == prompt.images
        }) {
            self.remove_message(index);
        }
    }
    /// Takes Claude's reply `key` out of the transcript; what is shown after it moves up.
    fn withdraw(&mut self, key: &str) {
        if let Some(index) = self.outputs.remove(key) {
            self.remove_message(index);
        }
    }
    fn remove_message(&mut self, index: usize) {
        self.transcript.messages.remove(index);
        let positions = self.outputs.values_mut();
        for at in positions.chain(std::iter::once(&mut self.turn_start)) {
            if *at > index {
                *at -= 1;
            }
        }
        for activity in &mut self.transcript.activity {
            if activity.after > index {
                Arc::make_mut(activity).after -= 1;
            }
        }
    }
    /// A prompt shown as sent that the worker found a turn running for: it leaves the
    /// transcript and waits first in the queue, as message `id`, to go once that turn ends.
    /// Stopped since it was sent, it waits for the user instead, as the queue does.
    fn defer(&mut self, id: String, input: Prompt) {
        self.retract(&input);
        // The turn it waits for may not be known yet; it comes next.
        if !self.following {
            self.busy = false;
        }
        // Not before that turn's end: sent again, it would only come back.
        self.awaiting_turn_end = true;
        self.restore_failure();
        let stopped = self.stopped_send;
        let item = Queued {
            held_send: !stopped,
            ..Queued::new(id, input)
        };
        self.return_to_head(item, stopped.then_some(Pause::Stopped));
    }
    /// A turn another client started at `started_at` runs: it is shown as it goes, its
    /// prompt included.
    fn follow(&mut self, started_at: Option<SystemTime>) {
        self.busy = true;
        self.settle();
        self.running_since = started_at;
        self.following = true;
        self.stopped_turn = false;
        self.returned = 0;
        // The turn a deferred send waited for, or one before it: busy covers it now.
        self.awaiting_turn_end = false;
        self.outputs.clear();
        // Joined after its prompt (read as saved), the reply that follows starts the turn.
        let len = self.transcript.messages.len();
        let prompted = self
            .transcript
            .messages
            .last()
            .is_some_and(|m| m.role == Role::User);
        self.turn_start = if prompted { len - 1 } else { len };
        if prompted && let Some(started_at) = started_at {
            self.session.updated = self.session.updated.max(started_at);
        }
    }
    /// With no tool call running: whether the model writes its reply, not thinks.
    pub fn replying(&self) -> bool {
        self.replying
    }
    /// A turn starts or ends: no tool call of the one before runs on.
    fn settle(&mut self) {
        self.transcript.inflight.clear();
        if self.provider == Provider::Antigravity {
            self.tools.clear();
        }
        self.replying = false;
        // A turn that ended with no result counts nothing toward the next.
        self.codex_count.take_turn();
    }
    /// Shows a prompt on its way to the Agent and waits for its reply.
    fn prompt(&mut self, prompt: Prompt) {
        self.claude_last_input = None;
        if !self.started {
            self.session.title = match prompt.text.lines().next() {
                Some(line) => line.chars().take(80).collect(),
                // No text: images alone.
                None => "[Image]".into(),
            };
        }
        self.started = true;
        self.busy = true;
        self.settle();
        self.running_since = Some(SystemTime::now());
        self.error = None;
        // A failure kept for a queued message's turn (see `take_next_queued`) stays shown,
        // and so does an end before it left unlisted, until that turn ends (see
        // `unlisted_end`); a message of the user's own starts afresh.
        if self.dispatched.is_none() {
            self.earlier = None;
            self.unseen_end = false;
        }
        self.unsent = None;
        self.stopped_turn = false;
        self.stopped_send = false;
        self.returned = 0;
        self.turn_start = self.transcript.messages.len();
        self.outputs.clear();
        let message = Message::new(Role::User, prompt.text).with_images(prompt.images);
        self.transcript.messages.push(Arc::new(message));
        self.transcript.plan.prompt();
        self.session.updated = SystemTime::now();
    }
    /// When the current turn started, while one runs and that is known.
    pub fn running_since(&self) -> Option<SystemTime> {
        self.running_since.filter(|_| self.busy)
    }
    /// When the oldest request still pending began waiting.
    pub fn waiting_since(&self) -> Option<SystemTime> {
        self.approvals
            .iter()
            .filter_map(|(id, _)| self.approval_since.get(id))
            .min()
            .copied()
    }
    /// Whether message `id` was steered into the turn and the Agent has not answered yet: it
    /// may still come back to the queue.
    pub fn steering(&self, id: &str) -> bool {
        self.steering
            .iter()
            .any(|steer| steer.id == id && !steer.delivered && !steer.echoed)
    }
    /// Whether the turn that ended unseen, left unlisted because a queued message was to run
    /// the conversation on (see [`Chat::accept`]), is to be listed after all: no turn runs,
    /// and the queue goes on no more (that message did not reach the Agent, before or after
    /// it was sent, and the queue paused). True once.
    pub fn unlisted_end(&mut self) -> bool {
        let due = self.unseen_end && !self.busy && self.next_queued().is_none();
        self.unseen_end &= !due;
        due
    }
    /// Takes back the prompt shown as sent when the worker that was to deliver it never
    /// took it: it did not run, or could not open the session (see [`unsend`](Self::unsend)).
    fn hand_back_unsent(&mut self, pause: Pause) {
        if !self.busy {
            return;
        }
        // What was steered into its turn went no further either: it leaves the turn first.
        self.take_back_steers();
        if self.transcript.messages.len() == self.turn_start + 1 {
            let message = &self.transcript.messages[self.turn_start];
            let prompt = Prompt {
                text: message.text.clone(),
                images: message.images.clone(),
            };
            self.unsend(prompt, pause);
        }
    }
    /// The worker ended, for `reason` when the event that ended it gave one; once it has
    /// closed, the next send starts another. What was steered that the Agent never took
    /// leaves the turn and goes first in the queue, as it was steered; the queue then waits
    /// for the user, saying why the worker went.
    fn end(&mut self, reason: Option<ChatError>) {
        self.busy = false;
        self.settle();
        self.closed = true;
        self.closing = true;
        self.commands = None;
        self.approvals.clear();
        self.claimed_approvals.clear();
        self.approval_since.clear();
        self.pending_details.clear();
        self.joining = false;
        self.following = false;
        self.earlier = None;
        self.awaiting_turn_end = false;
        self.dispatched = None;
        self.take_back_steers();
        // Stopped by the user, it waits for the user as it was.
        if !self.queue.is_empty() && self.paused != Some(Pause::Stopped) {
            let reason = reason.unwrap_or(ChatError::Unavailable);
            self.paused = Some(Pause::Failed(reason));
            self.hold_none();
        }
    }
    /// The worker that was to answer for what was steered is gone, and may have dropped it
    /// unsaid: what the Agent never took leaves the turn and goes first in the queue, in the
    /// order it was steered, held for the user when the turn was stopped. True when any
    /// came back.
    fn take_back_steers(&mut self) -> bool {
        let mut back = false;
        for steer in std::mem::take(&mut self.steering) {
            // Codex tells a steer it took as a user message before it answers.
            if !steer.delivered && !steer.echoed {
                self.retract(&steer.prompt);
                let pause = steer.stopped.then_some(Pause::Stopped);
                self.return_to_head(Queued::new(steer.id, steer.prompt), pause);
                back = true;
            }
        }
        back
    }
    /// Takes back a prompt that never reached the Agent. A message the queue sent goes back
    /// first in the queue, which then waits for the user for `pause`: not into a draft, nor away, when the phone sent it. Another is
    /// dropped: the phone's receipt says what became of it, and a client keeps its draft until
    /// its message is taken.
    fn unsend(&mut self, input: Prompt, pause: Pause) {
        // Told again (the worker refused it and failed as well), it is taken back once.
        if self.unsent.as_ref() == Some(&input) {
            return;
        }
        self.unsent = Some(input.clone());
        self.busy = false;
        self.settle();
        // What was steered into the turn it was to start went no further either: it leaves
        // the turn first, and waits in the queue for the user, not to go ahead of it.
        if self.take_back_steers() && self.paused != Some(Pause::Stopped) {
            self.paused = Some(pause.clone());
            self.hold_none();
        }
        if self.transcript.messages.len() == self.turn_start + 1 {
            self.transcript.messages.pop();
        }
        match self.dispatched.take() {
            Some(id) => self.put_back_queued(Queued::new(id, input), Some(pause)),
            None => {
                // The turn the earlier failure was shown for never ran.
                self.earlier = None;
            }
        }
    }
    pub fn command(&mut self, command: Command) -> bool {
        // Stop while the send still waits for a read or a closing process: no turn runs,
        // so the send is cancelled (see `unsend`).
        if matches!(command, Command::Interrupt)
            && self.commands.is_none()
            && let Some(prompt) = self.queued.take()
        {
            // A join on its way goes on without it.
            if !self.joining {
                self.reading = None;
            }
            self.unsend(prompt, Pause::Stopped);
            return true;
        }
        let command = match command {
            Command::Send(prompt) if self.remote_input.is_some() => Command::RemoteSend {
                id: self.remote_input.clone().unwrap(),
                prompt,
            },
            other => other,
        };
        if self
            .commands
            .as_ref()
            .is_some_and(|tx| tx.try_send(command).is_ok())
        {
            return true;
        }
        self.error = Some(ChatError::Unavailable);
        false
    }
    /// Shows the reply `key` as `text`, or with `text` added when `append`; `anchor` is what
    /// a Fork names to keep the session through it. Each delta parses the whole reply again:
    /// in release that is ~45 µs at 8 KB (the longest Claude reply seen) and ~350 µs at
    /// 100 KB (2026-10-26), well inside a frame, so it is not deferred to one per frame.
    fn output(&mut self, key: &str, text: &str, append: bool, anchor: Option<&str>) {
        let existing = self.outputs.get(key).copied();
        let text = match existing.filter(|_| append) {
            Some(i) => format!("{}{text}", self.transcript.messages[i].text),
            None => text.to_owned(),
        };
        if !text.trim().is_empty()
            && existing.is_none_or(|index| self.transcript.messages[index].text != text)
        {
            self.session.updated = SystemTime::now();
        }
        let mut message = Message::new(Role::Assistant, text);
        let index = existing.unwrap_or(self.transcript.messages.len());
        // The turn's first reply, whatever notices (a review) came before it.
        message.turn_start = self
            .transcript
            .messages
            .get(self.turn_start + 1..index)
            .is_some_and(|before| before.iter().all(|m| matches!(m.body, Body::Notice(_))));
        message.anchor = anchor.map(str::to_owned);
        if let Some(index) = existing {
            self.transcript.messages[index] = Arc::new(message);
        } else {
            self.outputs.insert(key.to_owned(), index);
            self.transcript.messages.push(Arc::new(message));
        }
    }
    /// A notice where it happens in the turn; one under the same `key` again (a review's
    /// result) replaces it.
    fn notice(&mut self, key: Option<String>, notice: Notice, text: String) {
        let message = Message {
            role: Role::Assistant,
            text,
            body: Body::Notice(notice),
            turn_start: false,
            anchor: None,
            images: Vec::new(),
            annotations: Vec::new(),
        };
        match key.as_ref().and_then(|key| self.outputs.get(key).copied()) {
            Some(index) => self.transcript.messages[index] = Arc::new(message),
            None => {
                if let Some(key) = key {
                    self.outputs.insert(key, self.transcript.messages.len());
                }
                self.transcript.messages.push(Arc::new(message));
            }
        }
    }
    /// The tool calls of the session's own thread (a background agent's carry
    /// `parent_tool_use_id`) start and end: the status line follows them, and what their
    /// results changed joins the activity and the task list.
    fn claude_tools(&mut self, payload: &serde_json::Value) {
        use crate::agent_history::{activity, claude_steps, plan, subagents};
        if !payload["parent_tool_use_id"].is_null() {
            return;
        }
        let blocks = payload["message"]["content"].as_array();
        let blocks = blocks.into_iter().flatten();
        match payload["type"].as_str() {
            Some("assistant") => {
                let message = &payload["message"];
                self.claude_last_input = message["model"]
                    .as_str()
                    .zip(message["usage"]["input_tokens"].as_u64().and_then(|input| {
                        input
                            .checked_add(
                                message["usage"]["cache_read_input_tokens"]
                                    .as_u64()
                                    .unwrap_or(0),
                            )?
                            .checked_add(
                                message["usage"]["cache_creation_input_tokens"]
                                    .as_u64()
                                    .unwrap_or(0),
                            )
                    }))
                    .map(|(model, used)| (model.to_owned(), used));
                for block in blocks.filter(|b| b["type"] == "tool_use") {
                    let Some(id) = block["id"].as_str() else {
                        continue;
                    };
                    let name = block["name"].as_str().unwrap_or("");
                    let input = &block["input"];
                    self.tools
                        .insert(id.to_owned(), (name.to_owned(), input.clone()));
                    let doing = activity::claude_doing(name, input);
                    self.transcript.inflight.start(id, doing);
                    self.replying = false;
                }
            }
            Some("user") => {
                for step in claude_steps(payload, &self.tools) {
                    let after = self.transcript.messages.len();
                    subagents::push(&mut self.transcript.activity, after, step);
                }
                for update in plan::claude(payload, &self.tools) {
                    self.transcript.plan.apply(update);
                }
                // A result comes once: its call is not needed to name another.
                for block in blocks.filter(|b| b["type"] == "tool_result") {
                    if let Some(id) = block["tool_use_id"].as_str() {
                        self.transcript.inflight.finish(id);
                        self.tools.remove(id);
                    }
                }
            }
            _ => {}
        }
    }
    fn claude_context(&mut self, payload: &serde_json::Value) {
        if let Some((model, used)) = self.claude_last_input.take() {
            self.transcript.context_window = payload["modelUsage"][&model]["contextWindow"]
                .as_u64()
                .and_then(|capacity| meerkat_protocol::view::ContextWindow::new(used, capacity));
        }
    }
    fn message(&mut self, provider: &str, payload: &serde_json::Value) {
        if provider == "antigravity" {
            self.acp_update(payload);
            return;
        }
        if provider == "claude" {
            use crate::agent_history::{activity::Step, subagents::Status};
            if payload["type"] == "result" {
                self.claude_context(payload);
            }
            self.claude_tools(payload);
            // A launch seen as it happens has no time of its own to read: take now.
            let launched = payload["type"] == "assistant"
                || (payload["type"] == "system" && payload["subtype"] == "task_started");
            for mut step in crate::agent_history::subagents::claude(payload) {
                if let (true, Step::Subagent(agent)) = (launched, &mut step)
                    && agent.started_at.is_none()
                    && agent.status == Status::Running
                {
                    agent.started_at = Some(crate::agent_history::utc_text(SystemTime::now()));
                }
                crate::agent_history::subagents::push(
                    &mut self.transcript.activity,
                    self.transcript.messages.len(),
                    step,
                );
            }
        }
        if provider == "codex" {
            let params = &payload["params"];
            let turn = params["turnId"].as_str().filter(|id| !id.is_empty());
            if payload["method"] == "item/completed"
                && let Some(id) = params["item"]["id"].as_str()
            {
                self.codex_files.remove(id);
            }
            match payload["method"].as_str() {
                Some("item/started") => {
                    let item = &params["item"];
                    if item["type"] == "fileChange"
                        && let (Some(id), Some(changes)) =
                            (item["id"].as_str(), item["changes"].as_array())
                    {
                        let files = changes
                            .iter()
                            .map(|change| {
                                serde_json::json!({"path": change["path"], "kind": change["kind"]})
                            })
                            .collect();
                        self.codex_files
                            .insert(id.to_owned(), serde_json::Value::Array(files));
                    }
                    match item["type"].as_str() {
                        Some("reasoning") => self.replying = false,
                        Some("agentMessage") => self.replying = true,
                        _ => {}
                    }
                    if let (Some(id), Some(doing)) = (
                        item["id"].as_str(),
                        crate::agent_history::activity::codex_doing(item),
                    ) {
                        self.transcript.inflight.start(id, doing);
                        self.replying = false;
                    }
                }
                Some("item/agentMessage/delta") => {
                    if let (Some(id), Some(text)) =
                        (params["itemId"].as_str(), params["delta"].as_str())
                    {
                        self.output(id, text, true, turn);
                    }
                }
                // Another client's prompt; meerkat's own shows already, and so does what it
                // steered into the turn, told once.
                Some("item/completed")
                    if self.following && params["item"]["type"] == "userMessage" =>
                {
                    if let Some(mut message) = codex_item_message(&params["item"]) {
                        let steered = self.steering.iter_mut().find(|steer| {
                            !steer.echoed
                                && steer.prompt.text.trim() == message.text
                                && steer.prompt.images.len() == message.images.len()
                        });
                        match steered {
                            Some(steer) => steer.echoed = true,
                            None => {
                                message.anchor = turn.map(str::to_owned);
                                self.turn_start = self.transcript.messages.len();
                                self.transcript.messages.push(Arc::new(message));
                                self.transcript.plan.prompt();
                                self.session.updated = SystemTime::now();
                            }
                        }
                    }
                }
                Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                    let item = &params["item"];
                    if let (Some(id), Some(text)) = (item["id"].as_str(), item["text"].as_str()) {
                        self.output(id, text, false, turn);
                        // Questions it asks show as a card, as history shows them.
                        if let Some(Message { body, .. }) = codex_item_message(item)
                            .filter(|m| matches!(m.body, Body::Questions { .. }))
                        {
                            let index = self.outputs[id];
                            Arc::make_mut(&mut self.transcript.messages[index]).body = body;
                        }
                    }
                }
                // Any other item that ended: what it changed joins the activity.
                Some("item/completed") => {
                    let item = &params["item"];
                    for step in crate::agent_history::activity::codex_steps(item) {
                        let after = self.transcript.messages.len();
                        crate::agent_history::subagents::push(
                            &mut self.transcript.activity,
                            after,
                            step,
                        );
                    }
                    if let Some(id) = item["id"].as_str() {
                        self.transcript.inflight.finish(id);
                    }
                }
                Some("turn/plan/updated") => {
                    if let Some(update) = crate::agent_history::plan::codex(params) {
                        self.transcript.plan.apply(update);
                    }
                }
                Some("thread/tokenUsage/updated") => {
                    self.codex_count.update(params);
                    let usage = &params["tokenUsage"];
                    self.transcript.context_window = crate::agent_history::usage::context_window(
                        &usage["last"]["totalTokens"],
                        &usage["modelContextWindow"],
                    );
                }
                // A retried request is not an outcome yet.
                Some("error") if params["willRetry"] != true => {
                    self.error = Some(agent_text(params, &["/error/message"]));
                }
                // "Approve for me": the reviewer agent on an action, then its decision in
                // the same row. The payload is unstable upstream; one without a status shows
                // nothing.
                Some("item/autoApprovalReview/started" | "item/autoApprovalReview/completed") => {
                    if let Some(review) = Review::codex(params) {
                        let key = params["reviewId"].as_str().map(|id| format!("review:{id}"));
                        let text = review.text();
                        self.notice(key, Notice::Review(review), text);
                    }
                }
                Some("guardianWarning") => {
                    if let Some(text) = params["message"].as_str().filter(|s| !s.trim().is_empty())
                    {
                        self.notice(None, Notice::Warning(text.to_owned()), text.to_owned());
                    }
                }
                _ => {}
            }
        } else if payload["type"] == "system" && payload["subtype"] == "init" {
            // Claude names its session (a new one for a fork) when a turn starts.
            if let Some(id) = payload["session_id"].as_str().filter(|id| !id.is_empty()) {
                self.native_id = Some(id.to_owned());
            }
        } else if payload["type"] == "stream_event" {
            // Reply text shows as it streams; the whole message, keyed alike, replaces it.
            let event = &payload["event"];
            // A background agent's blocks are not the session's own.
            if event["type"] == "content_block_start" && payload["parent_tool_use_id"].is_null() {
                match event["content_block"]["type"].as_str() {
                    Some("thinking") => self.replying = false,
                    Some("text") => self.replying = true,
                    _ => {}
                }
            }
            let Some(key) = payload["api_message_id"].as_str() else {
                return;
            };
            match event["type"].as_str() {
                // A later text block follows the earlier, as the whole message joins them.
                Some("content_block_start")
                    if event["content_block"]["type"] == "text"
                        && self.outputs.contains_key(key) =>
                {
                    self.output(key, "\n\n", true, None);
                }
                Some("content_block_start") if event["content_block"]["type"] == "tool_use" => {
                    self.calls.insert(key.to_owned());
                }
                Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                    if let Some(text) = event["delta"]["text"].as_str() {
                        self.output(key, text, true, None);
                    }
                }
                // A reply that stopped to call a tool but holds no call (the call written out
                // as text) is retried: the CLI drops it from its transcript with a tombstone it
                // does not send, and so does this one.
                Some("message_delta") if !event["delta"]["stop_reason"].is_null() => {
                    let called = self.calls.remove(key);
                    if event["delta"]["stop_reason"] == "tool_use" && !called {
                        self.withdraw(key);
                    }
                }
                _ => {}
            }
        } else if payload["type"] == "assistant" {
            let message = &payload["message"];
            if let Some(content) = message["content"].as_array() {
                let text = content
                    .iter()
                    .filter(|v| v["type"] == "text")
                    .filter_map(|v| v["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.is_empty() {
                    // A sub-agent's message is not in the session a Fork resumes.
                    let anchor = payload["uuid"]
                        .as_str()
                        .filter(|_| payload["parent_tool_use_id"].is_null());
                    let key = message["id"].as_str().unwrap_or("assistant");
                    self.output(key, &text, false, anchor);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The conversation a test works on when it made only one, or the last one.
    fn newest(chat: &Chat) -> ConversationId {
        ConversationId(chat.sessions.len() - 1)
    }

    #[test]
    fn chat_errors_name_a_code_for_the_phone_and_keep_only_the_agents_words() {
        let directory = |root| ChatError::Directory {
            cwd: "/".into(),
            root,
            started: true,
        };
        for (error, code, message) in [
            (directory(false), "directory_missing", None),
            (directory(true), "directory_root", None),
            (ChatError::Unavailable, "agent_unavailable", None),
            (ChatError::Exited(Some(1)), "agent_exited", None),
            (ChatError::DaemonLost, "daemon_lost", None),
            (
                ChatError::Agent("Overloaded".into()),
                "agent_error",
                Some("Overloaded"),
            ),
            (
                ChatError::Join(Some("no thread".into())),
                "join_failed",
                Some("no thread"),
            ),
            (ChatError::NothingToFork, "fork_unavailable", None),
            (ChatError::ForkPointGone, "fork_point_unavailable", None),
            (ChatError::Join(None), "join_failed", None),
        ] {
            assert_eq!(
                (error.code(), error.message()),
                (code, message),
                "{error:?}"
            );
        }
    }

    #[test]
    fn native_permission_suggestions_reach_choices_and_selected_worker_command() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, "/project".into());
        let (tx, mut rx) = mpsc::channel(8);
        let conversation = chat.get_mut(conv).unwrap();
        conversation.commands = Some(tx);
        let context = conversation.context.clone();
        let update = json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test:*"}],"behavior":"allow","destination":"localSettings"});
        let mut mapper = crate::adapters::claude::ClaudeEventMapper::new(context);
        let _ = chat.accept(mapper.map(claude_code_sdk::Event::Approval {
            token: claude_code_sdk::ApprovalToken { request_id: "r-1".into(), generation: 1 },
            request: json!({"tool_name":"Bash","input":{"command":"cargo test"},"permission_suggestions":[update.clone()]}),
        }));
        let conversation = chat.get_mut(conv).unwrap();
        let id = conversation.approvals[0].0.clone();
        let choices = conversation.approval_options(&id, Locale::English);
        assert_eq!(choices.len(), 3);
        let choice = choices
            .into_iter()
            .find(|o| matches!(o.choice, ApprovalChoice::Claude(_)))
            .unwrap()
            .choice;
        assert!(!conversation.answer_approval_choice(
            id.clone(),
            ApprovalChoice::Claude(claude_code_sdk::ApprovalDecision::AllowWithPermissions {
                updates: vec![json!({})]
            })
        ));
        assert!(conversation.answer_approval_choice(id.clone(), choice.clone()));
        assert!(conversation.approvals.is_empty());
        assert!(
            matches!(rx.try_recv().unwrap(), Command::ApprovalChoice(answered, result) if answered == id && result == choice)
        );
        assert!(!conversation.answer_approval_choice(id, choice));
    }

    #[test]
    fn claude_reply_result_failure_and_approval_cancellation() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.send(
            conv,
            words("Question"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let context = chat.get(conv).unwrap().context.clone();
        let event = |payload| ProviderEvent::Message {
            context: context.clone(),
            provider: "claude",
            payload,
        };
        let _ = chat.accept(event(json!({"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"Answer"},{"type":"tool_use","name":"Read"}]}})));
        let _ = chat.accept(ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"result","result":"Answer"}),
        });
        assert_eq!(chat.get(conv).unwrap().transcript.messages.len(), 2);
        assert!(!chat.get(conv).unwrap().busy);
        chat.send(
            conv,
            words("Again"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let _ = chat.accept(ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"result","is_error":true,"result":"Permission denied"}),
        });
        assert_eq!(
            chat.get(conv).unwrap().error,
            Some(ChatError::Agent("Permission denied".into()))
        );
        assert_eq!(chat.get(conv).unwrap().transcript.messages.len(), 3);
        assert!(!chat.get(conv).unwrap().busy);
        let _ = chat.accept(ProviderEvent::ProcessExited {
            context,
            code: Some(1),
            forced: false,
        });
        assert!(chat.get(conv).unwrap().closed);
    }

    #[test]
    fn claude_result_ends_the_turn_with_its_time_and_tokens() {
        let (mut chat, _commands) = running(Provider::Claude);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let _unmarked = chat.accept(ProviderEvent::Message {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"assistant","message":{"id":"m","model":"test-model","usage":{"input_tokens":12,"cache_creation_input_tokens":8,"cache_read_input_tokens":20},"content":
                [{"type":"text","text":"Answer"}]}}),
        });
        let _unmarked = chat.accept(ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"result","subtype":"success","result":"Answer",
                "modelUsage":{"test-model":{"contextWindow":100}},"duration_ms":5517,"usage":{"input_tokens":4,"cache_read_input_tokens":47901,
                "cache_creation_input_tokens":15648,"output_tokens":113}}),
        });
        let turns = &chat.get(newest(&chat)).unwrap().transcript.turns;
        assert_eq!(
            chat.get(newest(&chat))
                .unwrap()
                .transcript
                .context_window
                .unwrap()
                .percent(),
            40.
        );
        assert_eq!(turns.len(), 1);
        assert_eq!((turns[0].after, turns[0].duration_ms), (2, Some(5517)));
        assert_eq!(
            turns[0].tokens.map(|t| (t.input, t.output)),
            Some((63553, 113))
        );
    }

    #[test]
    fn codex_turn_ends_with_what_the_thread_count_grew_by_during_it() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let count = |total: u64, last: u64| ProviderEvent::Message {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th",
                "turnId":"tu","tokenUsage":{
                    "total":{"inputTokens":total - 10,"cachedInputTokens":0,"outputTokens":10},
                    "modelContextWindow":2000,"last":{"totalTokens":last,"inputTokens":last - 10,"cachedInputTokens":0,"outputTokens":10}}}}),
        };
        let completed = || ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method":"turn/completed","params":{"turn":{"id":"tu",
                "status":"completed","durationMs":5170}}}),
        };
        let _unmarked = chat.accept(count(1000, 1000));
        let _unmarked = chat.accept(count(1500, 500));
        assert_eq!(
            chat.get(newest(&chat))
                .unwrap()
                .transcript
                .context_window
                .unwrap()
                .percent(),
            25.
        );
        let _unmarked = chat.accept(completed());
        let shown = |chat: &Chat| {
            let turns = &chat.get(newest(chat)).unwrap().transcript.turns;
            turns
                .iter()
                .map(|t| (t.duration_ms, t.tokens.map(|t| t.total())))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&chat), [(Some(5170), Some(1500))]);
        // The next turn counts from where the last left off.
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        let _unmarked = chat.accept(count(1800, 300));
        let _unmarked = chat.accept(completed());
        assert_eq!(
            shown(&chat),
            [(Some(5170), Some(1500)), (Some(5170), Some(300))]
        );
    }

    #[test]
    fn claude_result_shows_only_a_reply_the_turn_did_not_show() {
        let (mut chat, _commands) = running(Provider::Claude);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let result = |text: &str| ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"result","subtype":"success","result":text}),
        };
        // Meerkat's turn streamed no reply: its result is the reply.
        let _unmarked = chat.accept(result("Answer"));
        assert_eq!(texts(chat.get(newest(&chat)).unwrap()), ["first", "Answer"]);
        // A background task wakes the CLI into a turn of its own, with no prompt; its one
        // reply streams, and the result repeats it.
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        let _unmarked = chat.accept(ProviderEvent::Message {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"assistant","message":{"id":"m-2","content":
                [{"type":"text","text":"background done"}]}}),
        });
        let _unmarked = chat.accept(result("background done"));
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first", "Answer", "background done"]);
        assert!(!conversation.busy);
    }

    #[test]
    fn stopped_claude_turn_ends_without_error() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.send(
            conv,
            words("Question"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let context = chat.get(conv).unwrap().context.clone();
        // Claude Code reports a stopped turn as an error result, aborted.
        let _ = chat.accept(ProviderEvent::TurnResult {
            context,
            provider: "claude",
            payload: json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming","errors":[]}),
        });
        let stopped = chat.get(conv).unwrap();
        assert_eq!(stopped.error, None);
        assert!(!stopped.busy);
    }

    #[test]
    fn claude_error_result_shows_its_errors() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.send(
            conv,
            words("Question"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let context = chat.get(conv).unwrap().context.clone();
        let _ = chat.accept(ProviderEvent::TurnResult {
            context,
            provider: "claude",
            payload: json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"model_error","errors":["Model unavailable","Try again"]}),
        });
        assert_eq!(
            chat.get(conv).unwrap().error,
            Some(ChatError::Agent("Model unavailable; Try again".into()))
        );
    }

    #[test]
    fn a_rejected_send_leaves_the_transcript_and_ends_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("first prompt"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let context = chat.get(conv).unwrap().context.clone();
        chat.update(Update::Rejected {
            context,
            message: "too large".into(),
            input: Some(Prompt {
                text: "first prompt".into(),
                images: Vec::new(),
            }),
        });
        let session = chat.get(conv).unwrap();
        assert!(session.transcript.messages.is_empty());
        assert!(!session.busy && !session.closed);
    }

    /// A 1×1 PNG of `shade`, as the desktop or the phone attaches one.
    fn picture(shade: u8) -> Image {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([shade, 0, 0, 255]));
        Image::from_bytes(meerkat_presentation::images::encode_png(&pixels).into())
    }

    /// Sends `text` and `images` in the newest conversation, as the composer does.
    fn send_draft(chat: &mut Chat, text: &str, images: Vec<Image>) {
        let prompt = Prompt {
            text: text.into(),
            images,
        };
        chat.send(
            newest(chat),
            prompt,
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
    }

    /// Sends conversation `index`'s next queued message as its next turn, as `State` does
    /// once no turn runs; the draft stays as typed.
    fn send_next_queued(chat: &mut Chat, index: usize) {
        let next = chat.sessions[index]
            .take_next_queued()
            .expect("a message to send");
        let runtimes = (RuntimePaths::default(), RuntimePaths::default());
        let sent = chat.send_remote(index, None, next.prompt, runtimes, PathBuf::new(), None);
        assert!(sent, "the queued message goes");
    }

    #[test]
    fn desktop_send_carries_draft_images_and_shows_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        send_draft(&mut chat, "look", vec![picture(1)]);
        let mut job = chat.take_jobs().remove(0);
        let sent = job.commands.try_recv();
        assert!(
            matches!(&sent, Ok(Command::Send(Prompt { text, images }))
                if text == "look" && *images == [picture(1)]),
            "{sent:?}"
        );
        let shown = chat.get(conv).unwrap();
        let last = shown.transcript.messages.last().unwrap();
        assert_eq!((last.role, last.text.as_str()), (Role::User, "look"));
        assert_eq!(last.images, [picture(1)]);
    }

    #[test]
    fn image_only_draft_sends_with_empty_text() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        send_draft(&mut chat, "", vec![picture(1)]);
        let mut job = chat.take_jobs().remove(0);
        let sent = job.commands.try_recv();
        assert!(
            matches!(&sent, Ok(Command::Send(Prompt { text, images }))
                if text.is_empty() && images.len() == 1),
            "{sent:?}"
        );
        let shown = chat.get(conv).unwrap();
        assert!(shown.busy);
        assert_eq!(shown.session.title, "[Image]");
    }

    #[test]
    fn queued_message_keeps_its_images() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        send_draft(&mut chat, "first", Vec::new());
        let _jobs = chat.take_jobs();
        // Sent while the turn runs, an image alone waits for its end.
        send_draft(&mut chat, "", vec![picture(1)]);
        let waiting = chat.get(conv).unwrap();
        let queued = Prompt {
            text: String::new(),
            images: vec![picture(1)],
        };
        assert_eq!(waiting.queue.len(), 1);
        assert_eq!(waiting.queue[0].prompt, queued);
        assert_eq!(texts(waiting), ["first"]);
    }

    #[test]
    fn deferred_prompts_wait_first_with_their_images() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        send_draft(&mut chat, "one", vec![picture(1)]);
        // Kept, so that the worker's commands go through.
        let jobs = chat.take_jobs();
        let context = jobs[0].context.clone();
        let one = Prompt {
            text: "one".into(),
            images: vec![picture(1)],
        };
        chat.update(Update::Deferred {
            context: context.clone(),
            input: one,
        });
        send_draft(&mut chat, "two", vec![picture(2)]);
        assert_eq!(texts(chat.get(conv).unwrap()), ["two"]);
        let two = Prompt {
            text: "two".into(),
            images: vec![picture(2)],
        };
        chat.update(Update::Deferred {
            context,
            input: two.clone(),
        });
        let waiting = chat.get(conv).unwrap();
        assert!(texts(waiting).is_empty());
        let one = Prompt {
            text: "one".into(),
            images: vec![picture(1)],
        };
        // In the order they were sent.
        let prompts: Vec<_> = waiting.queue.iter().map(|q| &q.prompt).collect();
        assert_eq!(prompts, [&one, &two]);
        assert!(waiting.queue.iter().all(|q| q.held_send));
    }

    /// A prompt of `text` alone.
    fn words(text: &str) -> Prompt {
        Prompt {
            text: text.into(),
            images: Vec::new(),
        }
    }

    /// Queued message `id` of `text` alone.
    fn queued(id: &str, text: &str) -> Queued {
        Queued {
            id: id.into(),
            prompt: words(text),
            error: None,
            held_send: false,
        }
    }

    /// The ids of `conversation`'s queue, in order.
    fn queue_ids(conversation: &Conversation) -> Vec<&str> {
        conversation.queue.iter().map(|q| q.id.as_str()).collect()
    }

    /// A conversation of `provider` whose first turn ("first") runs; the receiver reads the
    /// commands it sends from now on.
    fn running(provider: Provider) -> (Chat, mpsc::Receiver<Command>) {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            provider,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let mut commands = chat.get_mut(conv).unwrap().connect_for_test();
        send_draft(&mut chat, "first", Vec::new());
        assert!(matches!(commands.try_recv(), Ok(Command::Send(_))));
        (chat, commands)
    }

    /// The end of conversation `index`'s turn, as `status` (Codex's).
    fn turn_end(chat: &Chat, index: usize, status: &str) -> ProviderEvent {
        ProviderEvent::TurnResult {
            context: chat.sessions[index].context.clone(),
            provider: "codex",
            payload: json!({"method": "turn/completed", "params": {"turn": {"status": status}}}),
        }
    }

    #[test]
    fn release_tells_a_running_worker_to_yield_and_others_nothing() {
        let (mut chat, mut commands) = running(Provider::Claude);
        assert!(chat.release(ConversationId(0)));
        assert!(matches!(commands.try_recv(), Ok(Command::Yield)));
        assert!(!chat.release(ConversationId(7)));
        let other = chat.new_session(Provider::Codex, String::new());
        assert!(!chat.release(other));
    }

    #[test]
    fn enqueue_keeps_order_and_stops_at_the_limit() {
        // Sent while a turn runs, a message queues, whichever the Agent.
        let (mut chat, mut commands) = running(Provider::Claude);
        for n in 1..=QUEUE_LIMIT {
            send_draft(&mut chat, &format!("message {n}"), Vec::new());
        }
        assert!(commands.try_recv().is_err(), "nothing goes meanwhile");
        let conv = newest(&chat);
        let conversation = chat.get_mut(conv).unwrap();
        let ids: Vec<_> = (1..=QUEUE_LIMIT).map(|n| format!("desktop:{n}")).collect();
        assert_eq!(queue_ids(conversation), ids);
        let texts: Vec<_> = conversation.queue.iter().map(|q| &q.prompt.text).collect();
        assert_eq!(texts[0], "message 1");
        assert_eq!(texts[QUEUE_LIMIT - 1], &format!("message {QUEUE_LIMIT}"));
        // Full: refused.
        let one_more = Prompt {
            text: "one more ".into(),
            images: vec![picture(1)],
        };
        assert_eq!(
            conversation.enqueue_prompt("desktop:99".into(), one_more.clone()),
            Err(QueueFull)
        );
        assert_eq!(conversation.queue.len(), QUEUE_LIMIT);
        assert_eq!(
            conversation.enqueue(queued("phone:1", "from the phone")),
            Err(QueueFull)
        );
        // With room again it goes last, trimmed.
        let conversation = chat.get_mut(conv).unwrap();
        assert!(conversation.remove_queued("desktop:1").is_some());
        assert_eq!(
            conversation.enqueue_prompt("desktop:99".into(), one_more),
            Ok(())
        );
        assert_eq!(queue_ids(conversation).last(), Some(&"desktop:99"));
        let last = &conversation.queue[QUEUE_LIMIT - 1].prompt;
        assert_eq!(
            (last.text.as_str(), &last.images),
            ("one more", &vec![picture(1)])
        );
    }

    /// A queued message edited in place (a client's edit): its images stay, its old failure
    /// goes.
    #[test]
    fn a_message_edited_in_place_keeps_its_images_and_drops_its_failure() {
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        send_draft(&mut chat, "b", vec![picture(1)]);
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.queue[1].error = Some("refused".into());
        assert!(conversation.replace_queued_text("desktop:2", "b, again".into()));
        assert_eq!(queue_ids(conversation), ["desktop:1", "desktop:2"]);
        assert_eq!(conversation.queue[1].prompt.text, "b, again");
        assert_eq!(conversation.queue[1].prompt.images, [picture(1)]);
        assert_eq!(conversation.queue[1].error, None);
        assert!(!conversation.replace_queued_text("desktop:9", "gone".into()));
    }

    #[test]
    fn stop_pauses_only_a_non_empty_queue() {
        let (mut chat, mut commands) = running(Provider::Claude);
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.stop();
        assert!(matches!(commands.try_recv(), Ok(Command::Interrupt)));
        assert_eq!(conversation.paused, None);
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        conversation.stop();
        assert!(matches!(commands.try_recv(), Ok(Command::Interrupt)));
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        assert_eq!(conversation.next_queued(), None);
        assert_eq!(conversation.take_next_queued(), None);
        conversation.resume_queue();
        assert_eq!(conversation.paused, None);
        assert_eq!(conversation.next_queued(), Some(&queued("desktop:1", "a")));
    }

    #[test]
    fn emptying_the_queue_lifts_the_pause() {
        for way in ["remove", "take"] {
            let (mut chat, _commands) = running(Provider::Codex);
            let conversation = chat.get_mut(newest(&chat)).unwrap();
            conversation.enqueue(queued("desktop:1", "a")).unwrap();
            conversation.stop();
            assert_eq!(conversation.paused, Some(Pause::Stopped), "{way}");
            match way {
                "remove" => assert!(conversation.remove_queued("desktop:1").is_some()),
                _ => {
                    // A steer held after the stop goes despite the pause; it goes last.
                    assert!(conversation.steer("desktop:2".into(), words("now"), None));
                    assert!(conversation.remove_queued("desktop:1").is_some());
                    assert_eq!(conversation.paused, Some(Pause::Stopped));
                    assert!(conversation.take_next_queued().is_some());
                }
            }
            assert!(conversation.queue.is_empty(), "{way}");
            assert_eq!(conversation.paused, None, "{way}");
        }
        // With more left, it stays paused.
        let (mut chat, _commands) = running(Provider::Codex);
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        conversation.enqueue(queued("desktop:2", "b")).unwrap();
        conversation.stop();
        assert!(conversation.remove_queued("desktop:1").is_some());
        assert_eq!(conversation.paused, Some(Pause::Stopped));
    }

    #[test]
    fn steer_shows_the_message_and_sends_the_command() {
        let (mut chat, mut commands) = running(Provider::Claude);
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        assert!(conversation.steer("desktop:1".into(), words("x"), None));
        let last = conversation.transcript.messages.last().unwrap();
        assert_eq!((last.role, last.text.as_str()), (Role::User, "x"));
        assert_eq!(texts(conversation), ["first", "x"]);
        assert!(conversation.busy);
        let sent = commands.try_recv();
        assert!(
            matches!(&sent, Ok(Command::Steer { id, prompt })
                if id == "desktop:1" && *prompt == words("x")),
            "{sent:?}"
        );
        // A queued one in its turn: the next waits for the Agent's answer.
        conversation.enqueue(queued("desktop:2", "y")).unwrap();
        assert_eq!(conversation.next_queued(), None);

        // The worker cannot take it: it leaves the turn, and one from the queue goes back
        // there.
        drop(commands);
        let conv = newest(&chat);
        let conversation = chat.get_mut(conv).unwrap();
        assert!(!conversation.steer("desktop:3".into(), words("z"), None));
        assert_eq!(texts(conversation), ["first", "x"]);
        assert_eq!(conversation.error, Some(ChatError::Unavailable));
        assert!(!conversation.steer("desktop:4".into(), words("w"), Some(0)));
        assert_eq!(queue_ids(conversation), ["desktop:4", "desktop:2"]);
        assert_eq!(texts(conversation), ["first", "x"]);
        // No turn runs: nothing to steer into.
        let (mut chat, mut commands) = running(Provider::Codex);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let conv = newest(&chat);
        let conversation = chat.get_mut(conv).unwrap();
        assert!(!conversation.steer("desktop:5".into(), words("v"), None));
        assert_eq!(texts(conversation), ["first"]);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn steer_refused_puts_it_back_with_the_reason() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        for (id, text) in [("desktop:1", "a"), ("desktop:2", "b"), ("desktop:3", "c")] {
            conversation.enqueue(queued(id, text)).unwrap();
        }
        let b = conversation.remove_queued("desktop:2").unwrap();
        assert!(conversation.steer(b.id, b.prompt, Some(1)));
        // The reply goes on after it, and keeps going on once it has left.
        let delta = |text: &str| ProviderEvent::Message {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method": "item/agentMessage/delta", "params":
                {"itemId": "reply", "turnId": "t-1", "delta": text}}),
        };
        let _unmarked = chat.accept(delta("working"));
        assert_eq!(
            texts(chat.get(newest(&chat)).unwrap()),
            ["first", "b", "working"]
        );
        chat.update(Update::SteerRefused {
            context: context.clone(),
            id: "desktop:2".into(),
            message: "This turn cannot be steered".into(),
            ended: false,
        });
        let _unmarked = chat.accept(delta(" on it"));
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first", "working on it"]);
        assert_eq!(
            queue_ids(conversation),
            ["desktop:1", "desktop:2", "desktop:3"]
        );
        let back = &conversation.queue[1];
        assert_eq!(back.prompt, words("b"));
        assert_eq!(back.error.as_deref(), Some("This turn cannot be steered"));
        assert!(!back.held_send);
        assert_eq!(conversation.paused, None);
        assert_eq!(conversation.next_queued(), Some(&conversation.queue[0]));
    }

    #[test]
    fn steer_refused_because_the_turn_ended_goes_first() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        conversation.enqueue(queued("desktop:2", "b")).unwrap();
        let b = conversation.remove_queued("desktop:2").unwrap();
        assert!(conversation.steer(b.id, b.prompt, Some(1)));
        // Paused for some other reason, it still goes next: a steer is for now.
        conversation.paused = Some(Pause::Failed(ChatError::Unavailable));
        chat.update(Update::SteerRefused {
            context,
            id: "desktop:2".into(),
            message: "no active turn to steer".into(),
            ended: true,
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(queue_ids(conversation), ["desktop:2", "desktop:1"]);
        assert!(conversation.queue[0].held_send);
        assert_eq!(conversation.queue[0].error, None);
        assert_eq!(conversation.error, None, "not a failure to show");
        assert_eq!(
            conversation.next_queued().map(|q| q.id.as_str()),
            Some("desktop:2")
        );
    }

    #[test]
    fn a_draft_steer_refused_leaves_the_turn_and_the_queue() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        let steered = Prompt {
            text: "x".into(),
            images: vec![picture(1)],
        };
        assert!(conversation.steer("desktop:1".into(), steered, None));
        chat.update(Update::SteerRefused {
            context,
            id: "desktop:1".into(),
            message: "This turn cannot be steered".into(),
            ended: false,
        });
        let conv = newest(&chat);
        let conversation = chat.get(conv).unwrap();
        assert_eq!(texts(conversation), ["first"]);
        assert!(conversation.queue.is_empty());
    }

    #[test]
    fn withdrawn_steer_returns_to_the_head_of_the_paused_queue() {
        let (mut chat, mut commands) = running(Provider::Claude);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        conversation.enqueue(queued("desktop:2", "b")).unwrap();
        let b = conversation.remove_queued("desktop:2").unwrap();
        assert!(conversation.steer(b.id, b.prompt, Some(1)));
        chat.update(Update::Steered {
            context: context.clone(),
            id: "desktop:2".into(),
        });
        chat.get_mut(newest(&chat)).unwrap().stop();
        assert!(matches!(commands.try_recv(), Ok(Command::Steer { .. })));
        assert!(matches!(commands.try_recv(), Ok(Command::Interrupt)));
        // Claude had not read it yet: the stop drops it.
        chat.update(Update::SteerWithdrawn {
            context,
            id: "desktop:2".into(),
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(queue_ids(conversation), ["desktop:2", "desktop:1"]);
        assert!(!conversation.queue[0].held_send);
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        // The stopped turn ends: nothing goes by itself.
        let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
        assert_eq!(chat.get(newest(&chat)).unwrap().next_queued(), None);
    }

    #[test]
    fn worker_gone_pauses_the_queue_with_its_reason() {
        let (mut chat, _commands) = running(Provider::Claude);
        send_draft(&mut chat, "a", Vec::new());
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let _unmarked = chat.accept(ProviderEvent::ProcessExited {
            context,
            code: Some(1),
            forced: false,
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert!(!conversation.busy);
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert_eq!(
            conversation.paused,
            Some(Pause::Failed(ChatError::Exited(Some(1))))
        );
        assert_eq!(conversation.next_queued(), None);
        // A worker that fails without a reason of its own: the Agent is unavailable.
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        chat.update(Update::Closed { context });
        assert_eq!(
            chat.get(newest(&chat)).unwrap().paused,
            Some(Pause::Failed(ChatError::Unavailable))
        );
        // The reason is the worker's end, not a failure shown from a turn before it.
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(ProviderEvent::TurnResult {
            context: chat.sessions[0].context.clone(),
            provider: "codex",
            payload: json!({"method": "turn/completed", "params": {"turn":
                {"status": "failed", "error": {"message": "Overloaded"}}}}),
        });
        let failed = chat.get(newest(&chat)).unwrap();
        assert_eq!(failed.error, Some(ChatError::Agent("Overloaded".into())));
        let _unmarked = chat.accept(ProviderEvent::ProcessExited {
            context: chat.sessions[0].context.clone(),
            code: Some(0),
            forced: false,
        });
        assert_eq!(
            chat.get(newest(&chat)).unwrap().paused,
            Some(Pause::Failed(ChatError::Exited(Some(0))))
        );
        // A queue the user stopped stays stopped.
        let (mut chat, _commands) = running(Provider::Claude);
        send_draft(&mut chat, "a", Vec::new());
        chat.get_mut(newest(&chat)).unwrap().stop();
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: chat.sessions[0].context.clone(),
            message: "CLI rejected a control request".into(),
        });
        assert_eq!(
            chat.get(newest(&chat)).unwrap().paused,
            Some(Pause::Stopped)
        );
        // Else a failure's own words are why.
        let (mut chat, _commands) = running(Provider::Claude);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: chat.sessions[0].context.clone(),
            message: "CLI rejected a control request".into(),
        });
        let rejected = ChatError::Agent("CLI rejected a control request".into());
        assert_eq!(
            chat.get(newest(&chat)).unwrap().paused,
            Some(Pause::Failed(rejected))
        );
    }

    #[test]
    fn deferred_send_waits_first_and_ignores_the_pause() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("phone:1", "a")).unwrap();
        assert!(conversation.stop());
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
        // Sent while the queue waits, a message goes all the same. The daemon ran another
        // client's turn when it went: it waits for that turn, first, despite the pause.
        send_draft(&mut chat, "next", Vec::new());
        chat.update(Update::Deferred {
            context,
            input: words("next"),
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(queue_ids(conversation), ["desktop:1", "phone:1"]);
        assert_eq!(conversation.queue[0].prompt, words("next"));
        assert!(conversation.queue[0].held_send);
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        // Not before the turn it ran into has ended: sent again, it would only come back.
        assert!(!conversation.busy);
        assert_eq!(conversation.next_queued(), None);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(conversation.next_queued(), Some(&conversation.queue[0]));
    }

    #[test]
    fn a_deferred_queued_message_keeps_its_id_and_waits_for_the_turn_it_ran_into() {
        let (mut chat, mut commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("phone:7", "a")).unwrap();
        send_next_queued(&mut chat, 0);
        assert!(matches!(commands.try_recv(), Ok(Command::Send(_))));
        // The daemon runs another client's turn the conversation has not heard of yet.
        chat.update(Update::Deferred {
            context: context.clone(),
            input: words("a"),
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(queue_ids(conversation), ["phone:7"]);
        assert!(conversation.queue[0].held_send && !conversation.busy);
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(conversation.next_queued(), None);
        // That turn shows, then ends: now it goes.
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context,
            started_at: None,
        });
        assert!(chat.get(newest(&chat)).unwrap().busy);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let next = chat
            .get(newest(&chat))
            .unwrap()
            .next_queued()
            .map(|q| q.id.as_str());
        assert_eq!(next, Some("phone:7"));
    }

    #[test]
    fn steering_a_followed_codex_turn_shows_the_message_once() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, "/project".into());
        let mut commands = chat.get_mut(conv).unwrap().connect_for_test();
        let context = chat.get(conv).unwrap().context.clone();
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert!(conversation.busy);
        assert!(conversation.steer("desktop:1".into(), words("x"), None));
        assert!(matches!(commands.try_recv(), Ok(Command::Steer { .. })));
        chat.update(Update::Steered {
            context: context.clone(),
            id: "desktop:1".into(),
        });
        // The daemon tells every client of it, as of another client's prompt.
        let echo = |text: &str| ProviderEvent::Message {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method": "item/completed", "params": {"turnId": "tui-1",
                "item": {"type": "userMessage", "id": "u-1",
                    "content": [{"type": "text", "text": text}]}}}),
        };
        let _unmarked = chat.accept(echo("x"));
        assert_eq!(texts(chat.get(conv).unwrap()), ["x"]);
        // Another client's message of the same text is its own.
        let _unmarked = chat.accept(echo("x"));
        assert_eq!(texts(chat.get(conv).unwrap()), ["x", "x"]);
    }

    #[test]
    fn a_steer_refused_after_its_turn_ended_still_leaves_it_and_goes_first() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        assert!(conversation.steer("desktop:2".into(), words("now"), None));
        // The turn's end was on its way as the steer went.
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let conversation = chat.get(newest(&chat)).unwrap();
        assert!(!conversation.busy);
        assert_eq!(texts(conversation), ["first", "now"]);
        assert_eq!(conversation.next_queued(), None, "waits for the answer");
        chat.update(Update::SteerRefused {
            context,
            id: "desktop:2".into(),
            message: "no active turn to steer".into(),
            ended: true,
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(queue_ids(conversation), ["desktop:2", "desktop:1"]);
        assert!(conversation.queue[0].held_send);
        assert_eq!(
            conversation.next_queued().map(|q| q.id.as_str()),
            Some("desktop:2")
        );
    }

    #[test]
    fn a_steer_a_stop_sends_back_waits_even_with_nothing_queued() {
        for withdrawn in [true, false] {
            let (mut chat, _commands) = running(Provider::Claude);
            let context = chat.get(newest(&chat)).unwrap().context.clone();
            let conversation = chat.get_mut(newest(&chat)).unwrap();
            assert!(conversation.steer("desktop:1".into(), words("x"), None));
            conversation.stop();
            assert_eq!(conversation.paused, None, "nothing queued at the stop");
            chat.update(if withdrawn {
                Update::SteerWithdrawn {
                    context: context.clone(),
                    id: "desktop:1".into(),
                }
            } else {
                // The turn ended before the stop reached it, and before the steer did.
                Update::SteerRefused {
                    context: context.clone(),
                    id: "desktop:1".into(),
                    message: "no turn is running".into(),
                    ended: true,
                }
            });
            let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
            let conversation = chat.get(newest(&chat)).unwrap();
            assert_eq!(texts(conversation), ["first"], "{withdrawn}");
            assert_eq!(queue_ids(conversation), ["desktop:1"], "{withdrawn}");
            assert!(!conversation.queue[0].held_send, "{withdrawn}");
            assert_eq!(conversation.paused, Some(Pause::Stopped), "{withdrawn}");
            assert_eq!(conversation.next_queued(), None, "{withdrawn}");
        }
    }

    #[test]
    fn a_steer_after_a_stop_waits_to_go_first() {
        for provider in [Provider::Claude, Provider::Codex] {
            let (mut chat, mut commands) = running(provider);
            let conversation = chat.get_mut(newest(&chat)).unwrap();
            conversation.enqueue(queued("desktop:1", "a")).unwrap();
            conversation.stop();
            assert!(matches!(commands.try_recv(), Ok(Command::Interrupt)));
            // The stopped turn still winds down: the steer waits for its end.
            assert!(conversation.steer("desktop:2".into(), words("now"), None));
            assert!(commands.try_recv().is_err(), "{provider:?}: not steered");
            assert_eq!(texts(conversation), ["first"], "{provider:?}");
            assert_eq!(queue_ids(conversation), ["desktop:2", "desktop:1"]);
            assert!(conversation.queue[0].held_send, "{provider:?}");
            let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
            let conversation = chat.get_mut(newest(&chat)).unwrap();
            let next = conversation.take_next_queued().map(|q| q.id);
            assert_eq!(next.as_deref(), Some("desktop:2"), "{provider:?}");
            assert_eq!(conversation.next_queued(), None, "{provider:?}: paused");
        }
    }

    #[test]
    fn a_steer_the_worker_never_answered_comes_back_when_it_goes() {
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        assert!(conversation.steer("desktop:2".into(), words("x"), None));
        assert!(conversation.steer("desktop:3".into(), words("y"), None));
        assert!(conversation.steer("desktop:4".into(), words("z"), None));
        chat.update(Update::Steered {
            context: context.clone(),
            id: "desktop:3".into(),
        });
        let _unmarked = chat.accept(ProviderEvent::ProcessExited {
            context,
            code: None,
            forced: false,
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        // What the Agent took stays; the rest goes first, in the order it was steered.
        assert_eq!(texts(conversation), ["first", "y"]);
        assert_eq!(
            queue_ids(conversation),
            ["desktop:2", "desktop:4", "desktop:1"]
        );
        assert!(matches!(conversation.paused, Some(Pause::Failed(_))));
    }

    #[test]
    fn a_steer_a_released_worker_never_answered_comes_back_as_it_closes() {
        for stopped in [false, true] {
            let (mut chat, _commands) = running(Provider::Claude);
            let context = chat.get(newest(&chat)).unwrap().context.clone();
            let conversation = chat.get_mut(newest(&chat)).unwrap();
            assert!(conversation.steer("desktop:1".into(), words("x"), None));
            if stopped {
                conversation.stop();
            }
            let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
            // Idle, the worker lets its process go, and stops before it answers the steer.
            chat.update(Update::Released {
                context: context.clone(),
            });
            chat.update(Update::Closed { context });
            let conversation = chat.get(newest(&chat)).unwrap();
            assert_eq!(texts(conversation), ["first"], "{stopped}");
            assert_eq!(queue_ids(conversation), ["desktop:1"], "{stopped}");
            if stopped {
                // The user stopped its turn: it waits for the user.
                assert_eq!(conversation.paused, Some(Pause::Stopped));
                assert_eq!(conversation.next_queued(), None);
            } else {
                assert_eq!(conversation.paused, None, "a clean end");
                assert_eq!(conversation.next_queued(), Some(&queued("desktop:1", "x")));
            }
        }
    }

    #[test]
    fn a_steer_codex_told_back_stays_when_its_worker_goes() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, "/project".into());
        let _commands = chat.get_mut(conv).unwrap().connect_for_test();
        let context = chat.get(conv).unwrap().context.clone();
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        assert!(
            chat.get_mut(conv)
                .unwrap()
                .steer("desktop:1".into(), words("x"), None)
        );
        // Codex tells it back as the turn's user message, then the daemon drops before the
        // answer to the steer comes.
        let _unmarked = chat.accept(ProviderEvent::Message {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method": "item/completed", "params": {"turnId": "tui-1",
                "item": {"type": "userMessage", "id": "u-1",
                    "content": [{"type": "text", "text": "x"}]}}}),
        });
        let _unmarked = chat.accept(ProviderEvent::ProcessExited {
            context,
            code: None,
            forced: false,
        });
        let conversation = chat.get(conv).unwrap();
        assert_eq!(texts(conversation), ["x"]);
        assert!(conversation.queue.is_empty());
    }

    #[test]
    fn what_comes_back_to_the_head_keeps_the_order_it_was_sent_in() {
        let (mut chat, mut commands) = running(Provider::Claude);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        assert!(conversation.steer("desktop:2".into(), words("x"), None));
        assert!(conversation.steer("desktop:3".into(), words("y"), None));
        for id in ["desktop:2", "desktop:3"] {
            let id = id.into();
            let context = context.clone();
            chat.update(Update::Steered { context, id });
        }
        chat.get_mut(newest(&chat)).unwrap().stop();
        // After the stop, a steer waits to go first.
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        assert!(conversation.steer("desktop:4".into(), words("now"), None));
        // The stop drops both steers unread, in the order they went.
        for id in ["desktop:2", "desktop:3"] {
            let id = id.into();
            let context = context.clone();
            chat.update(Update::SteerWithdrawn { context, id });
        }
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(
            queue_ids(conversation),
            ["desktop:4", "desktop:2", "desktop:3", "desktop:1"]
        );
        assert!(conversation.queue[0].held_send);
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        // The held steer goes once the stopped turn ends, despite the pause.
        let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
        let next = chat
            .get(newest(&chat))
            .unwrap()
            .next_queued()
            .map(|q| q.id.as_str());
        assert_eq!(next, Some("desktop:4"));
        let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
        assert_eq!(sent.len(), 3, "two steers and the stop: {sent:?}");

        // Two steers the turn ended before reading come back as they went too.
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.enqueue(queued("desktop:1", "a")).unwrap();
        assert!(conversation.steer("desktop:2".into(), words("x"), None));
        assert!(conversation.steer("desktop:3".into(), words("y"), None));
        for id in ["desktop:2", "desktop:3"] {
            chat.update(Update::SteerRefused {
                context: context.clone(),
                id: id.into(),
                message: "no active turn to steer".into(),
                ended: true,
            });
        }
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(
            queue_ids(conversation),
            ["desktop:2", "desktop:3", "desktop:1"]
        );
        assert!(conversation.queue[..2].iter().all(|q| q.held_send));

        // A steer held after the stop goes ahead of one the stop sent back before it.
        let (mut chat, _commands) = running(Provider::Claude);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        assert!(conversation.steer("desktop:1".into(), words("x"), None));
        conversation.stop();
        chat.update(Update::SteerWithdrawn {
            context,
            id: "desktop:1".into(),
        });
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        assert!(conversation.steer("desktop:2".into(), words("now"), None));
        assert_eq!(queue_ids(conversation), ["desktop:2", "desktop:1"]);
        let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
        let next = chat
            .get(newest(&chat))
            .unwrap()
            .next_queued()
            .map(|q| q.id.as_str());
        assert_eq!(next, Some("desktop:2"));
    }

    #[test]
    fn a_queued_message_put_back_unsent_shows_the_failure_before_it_again() {
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(ProviderEvent::TurnResult {
            context: chat.sessions[0].context.clone(),
            provider: "codex",
            payload: json!({"method": "turn/completed", "params": {"turn":
                {"status": "failed", "error": {"message": "Overloaded"}}}}),
        });
        let overloaded = ChatError::Agent("Overloaded".into());
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        let next = conversation.take_next_queued().unwrap();
        assert_eq!(conversation.error, None);
        assert_eq!(conversation.shown_error(), Some(&overloaded));
        // It cannot go after all: back first, the queue paused, the failure shown again.
        let pause = Pause::Failed(ChatError::Unavailable);
        conversation.put_back_queued(next, Some(pause.clone()));
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert_eq!(conversation.paused, Some(pause));
        assert_eq!(conversation.error, Some(overloaded));
    }

    #[test]
    fn a_send_stopped_before_it_came_back_deferred_waits_for_the_user() {
        // A queued message goes, the user stops, then another client's turn turns out to be
        // running on the daemon: the message does not run by itself once that turn ends.
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_next_queued(&mut chat, 0);
        assert!(chat.sessions[0].stop());
        let context = chat.sessions[0].context.clone();
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        chat.update(Update::Deferred {
            context: context.clone(),
            input: words("a"),
        });
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let stopped = &chat.sessions[0];
        assert_eq!(queue_ids(stopped), ["desktop:1"]);
        assert!(!stopped.queue[0].held_send);
        assert_eq!(stopped.paused, Some(Pause::Stopped));
        assert_eq!(stopped.next_queued(), None);

        // So does a message sent from the draft.
        let (mut chat, _commands) = running(Provider::Codex);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_draft(&mut chat, "b", Vec::new());
        assert!(chat.sessions[0].stop());
        let context = chat.sessions[0].context.clone();
        chat.update(Update::Deferred {
            context,
            input: words("b"),
        });
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let stopped = &chat.sessions[0];
        assert_eq!(stopped.paused, Some(Pause::Stopped));
        assert_eq!(stopped.next_queued(), None);

        // Not stopped, it goes once that turn ends, as before.
        let (mut chat, _commands) = running(Provider::Codex);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_draft(&mut chat, "c", Vec::new());
        let context = chat.sessions[0].context.clone();
        chat.update(Update::Deferred {
            context,
            input: words("c"),
        });
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        assert!(chat.sessions[0].next_queued().is_some_and(|q| q.held_send));
    }

    #[test]
    fn a_prompt_taken_back_once_is_not_taken_back_again() {
        // The worker fails for it, then refuses it too: one copy, where it went first.
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_next_queued(&mut chat, 0);
        let context = chat.sessions[0].context.clone();
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: context.clone(),
            message: format!("Session {ACTIVE_WRITER}"),
        });
        let refused = Update::Rejected {
            context: context.clone(),
            message: "refused".into(),
            input: Some(words("a")),
        };
        chat.update(refused.clone());
        let held = &chat.sessions[0];
        assert_eq!(queue_ids(held), ["desktop:1"]);
        let reason = ChatError::Agent(format!("Session {ACTIVE_WRITER}"));
        assert_eq!(held.paused, Some(Pause::Failed(reason)));
        assert_eq!(held.error, None, "the second telling changes nothing");

        // A message sent from the draft, refused twice: taken back once.
        let (mut chat, _commands) = running(Provider::Codex);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_draft(&mut chat, "b", Vec::new());
        let context = chat.sessions[0].context.clone();
        let refused = |message: &str| Update::Rejected {
            context: context.clone(),
            message: message.into(),
            input: Some(words("b")),
        };
        chat.update(refused("first"));
        chat.update(refused("again"));
        let conv = ConversationId(0);
        assert_eq!(
            chat.sessions[0].error,
            Some(ChatError::Agent("first".into()))
        );
        // Sent again, it can be taken back again.
        chat.send(
            conv,
            words("b"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert!(chat.sessions[0].busy);
        chat.update(refused("third"));
        assert_eq!(
            chat.sessions[0].error,
            Some(ChatError::Agent("third".into()))
        );
        assert!(!chat.sessions[0].busy);
    }

    #[test]
    fn a_stop_the_worker_cannot_take_changes_nothing() {
        let (mut chat, commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        drop(commands);
        assert!(!chat.sessions[0].stop());
        let running = &chat.sessions[0];
        assert!(running.busy);
        assert_eq!(running.paused, None);
        assert!(!running.stopped_turn && !running.stopped_send);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        assert!(
            chat.sessions[0].next_queued().is_some(),
            "the queue goes on"
        );
    }

    #[test]
    fn a_message_of_the_users_own_starts_without_a_failure_kept_for_a_queued_one() {
        let (mut chat, _commands) = running(Provider::Codex);
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        // However it was left, a failure kept to show while a queued message ran is past
        // once the user sends.
        let stale = ChatError::Agent("Overloaded".into());
        chat.sessions[0].earlier = Some(stale);
        send_draft(&mut chat, "mine", Vec::new());
        assert!(chat.sessions[0].busy);
        assert_eq!(chat.sessions[0].shown_error(), None);
    }

    #[test]
    fn a_queued_message_that_never_reached_the_agent_goes_back_first_not_to_the_draft() {
        // The worker finds the session held elsewhere before it delivers the message.
        let (mut chat, _commands) = running(Provider::Claude);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_next_queued(&mut chat, 0);
        let message = format!("Session {ACTIVE_WRITER}");
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: chat.sessions[0].context.clone(),
            message: message.clone(),
        });
        let held = &chat.sessions[0];
        assert_eq!(queue_ids(held), ["desktop:1"]);
        let reason = Pause::Failed(ChatError::Agent(message));
        assert_eq!(held.paused, Some(reason));
        assert_eq!(texts(held), ["first"]);
        assert!(held.fork_offer && !held.busy);

        // Stopped while it waits for the released process to close, it never went.
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let context = chat.sessions[0].context.clone();
        chat.update(Update::Released { context });
        send_next_queued(&mut chat, 0);
        assert!(chat.sessions[0].remote_waiting_send());
        assert!(chat.sessions[0].stop());
        let stopped = &chat.sessions[0];
        assert_eq!(queue_ids(stopped), ["desktop:1"]);
        assert_eq!(stopped.paused, Some(Pause::Stopped));
        assert_eq!(texts(stopped), ["first"]);
        assert!(!stopped.busy);

        // The next process cannot start once the released one has closed: its folder is gone.
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, project.to_string_lossy().into_owned());
        let _commands = chat.get_mut(conv).unwrap().connect_for_test();
        send_draft(&mut chat, "first", Vec::new());
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let context = chat.sessions[0].context.clone();
        chat.update(Update::Released {
            context: context.clone(),
        });
        send_next_queued(&mut chat, 0);
        std::fs::remove_dir_all(&project).unwrap();
        chat.update(Update::Closed { context });
        let gone = &chat.sessions[0];
        assert_eq!(queue_ids(gone), ["desktop:1"]);
        assert!(
            matches!(
                &gone.paused,
                Some(Pause::Failed(ChatError::Directory { .. }))
            ),
            "{:?}",
            gone.paused
        );
        assert_eq!(texts(gone), ["first"]);
    }

    #[test]
    fn a_steer_into_a_turn_held_elsewhere_waits_in_the_queue() {
        let message = format!("Session {ACTIVE_WRITER}");
        let held = Pause::Failed(ChatError::Agent(message.clone()));
        // Sent from the draft, steered into, and the session is held elsewhere: neither went.
        let (mut chat, _commands) = running(Provider::Claude);
        let context = chat.sessions[0].context.clone();
        assert!(chat.sessions[0].steer("desktop:1".into(), words("x"), None));
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: context.clone(),
            message: message.clone(),
        });
        let conversation = &chat.sessions[0];
        assert!(texts(conversation).is_empty(), "{:?}", texts(conversation));
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert_eq!(conversation.paused, Some(held.clone()));
        assert!(conversation.fork_offer && !conversation.busy);
        // An answer that still comes for the steer changes nothing.
        chat.update(Update::SteerRefused {
            context,
            id: "desktop:1".into(),
            message: "no active turn".into(),
            ended: true,
        });
        assert_eq!(queue_ids(&chat.sessions[0]), ["desktop:1"]);
        assert_eq!(chat.sessions[0].next_queued(), None);

        // Sent from the queue: it goes back first, the steer after it.
        let (mut chat, _commands) = running(Provider::Codex);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_next_queued(&mut chat, 0);
        assert!(chat.sessions[0].steer("desktop:2".into(), words("x"), None));
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: chat.sessions[0].context.clone(),
            message: message.clone(),
        });
        let conversation = &chat.sessions[0];
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(queue_ids(conversation), ["desktop:1", "desktop:2"]);
        assert_eq!(conversation.paused, Some(held));

        // Stopped first, the steer waits for the user as the stop left it.
        let (mut chat, _commands) = running(Provider::Codex);
        assert!(chat.sessions[0].steer("desktop:1".into(), words("x"), None));
        assert!(chat.sessions[0].stop());
        let _unmarked = chat.accept(ProviderEvent::Failure {
            context: chat.sessions[0].context.clone(),
            message,
        });
        let conversation = &chat.sessions[0];
        assert!(texts(conversation).is_empty(), "{:?}", texts(conversation));
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert_eq!(conversation.paused, Some(Pause::Stopped));
    }

    #[test]
    fn a_steer_into_a_turn_whose_prompt_was_refused_leaves_no_ghost() {
        let refused = |chat: &Chat, text: &str| Update::Rejected {
            context: chat.sessions[0].context.clone(),
            message: "too large".into(),
            input: Some(words(text)),
        };
        let failed = Pause::Failed(ChatError::Agent("too large".into()));
        // Sent from the draft: it does not go; the steer waits first in the queue, not to go
        // before it.
        let (mut chat, _commands) = running(Provider::Codex);
        assert!(chat.sessions[0].steer("desktop:1".into(), words("x"), None));
        chat.update(refused(&chat, "first"));
        let conversation = &chat.sessions[0];
        assert!(texts(conversation).is_empty(), "{:?}", texts(conversation));
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert_eq!(conversation.paused, Some(failed.clone()));
        assert_eq!(conversation.next_queued(), None);
        assert!(!conversation.busy);
        // Told again, nothing changes.
        chat.update(refused(&chat, "first"));
        assert_eq!(queue_ids(&chat.sessions[0]), ["desktop:1"]);

        // Sent from the queue: it goes back first, the steer after it.
        let (mut chat, _commands) = running(Provider::Claude);
        send_draft(&mut chat, "a", Vec::new());
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        send_next_queued(&mut chat, 0);
        assert!(chat.sessions[0].steer("desktop:2".into(), words("x"), None));
        chat.update(refused(&chat, "a"));
        let conversation = &chat.sessions[0];
        assert_eq!(texts(conversation), ["first"]);
        assert_eq!(queue_ids(conversation), ["desktop:1", "desktop:2"]);
        assert_eq!(conversation.paused, Some(failed));
    }

    #[test]
    fn a_steer_before_the_worker_takes_commands_waits_to_go_first() {
        // Sent to continue a saved session, the turn waits for its read: no worker yet.
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let session = saved("t-1", "Saved", dir.path());
        let index = chat.open_history(Provider::Codex, &session, earlier_turn());
        chat.send_after_reading(
            index,
            words("continue"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
            Some(session),
        );
        let conversation = &mut chat.sessions[index.0];
        assert!(conversation.busy && conversation.remote_waiting_send());
        assert!(conversation.steer("desktop:1".into(), words("now"), None));
        assert_eq!(conversation.error, None);
        assert_eq!(texts(conversation), ["earlier", "reply", "continue"]);
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert!(conversation.queue[0].held_send);
        // Stopped then, it waits for the user like the rest.
        conversation.stop();
        assert!(!conversation.busy);
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        assert_eq!(conversation.next_queued(), None);
    }

    #[test]
    fn a_stop_holds_back_the_sends_held_before_it() {
        // A send deferred to the end of another client's turn, which the user stops.
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        chat.update(Update::Deferred {
            context,
            input: words("first"),
        });
        chat.get_mut(newest(&chat)).unwrap().stop();
        let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert!(!conversation.queue[0].held_send);
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        assert_eq!(conversation.next_queued(), None);

        // A steer held after one stop waits for the user after a second.
        let (mut chat, _commands) = running(Provider::Claude);
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        conversation.stop();
        assert!(conversation.steer("desktop:1".into(), words("now"), None));
        assert!(conversation.queue[0].held_send);
        conversation.stop();
        assert_eq!(conversation.paused, Some(Pause::Stopped));
        let _unmarked = chat.accept(turn_end(&chat, 0, "interrupted"));
        assert_eq!(chat.get(newest(&chat)).unwrap().next_queued(), None);
    }

    #[test]
    fn a_failure_holds_back_the_sends_held_in_the_queue() {
        // A held send that cannot go after all is not tried again until the user resumes.
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        chat.update(Update::Deferred {
            context,
            input: words("first"),
        });
        let _unmarked = chat.accept(turn_end(&chat, 0, "completed"));
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        let next = conversation.take_next_queued().unwrap();
        assert!(next.held_send);
        let pause = Pause::Failed(ChatError::Unavailable);
        conversation.put_back_queued(next, Some(pause.clone()));
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert_eq!(conversation.paused, Some(pause));
        assert_eq!(conversation.next_queued(), None);
        conversation.resume_queue();
        assert!(conversation.next_queued().is_some());

        // Nor when the worker goes while it waits.
        let (mut chat, _commands) = running(Provider::Codex);
        let context = chat.get(newest(&chat)).unwrap().context.clone();
        let _unmarked = chat.accept(ProviderEvent::TurnFollowed {
            context: context.clone(),
            started_at: None,
        });
        chat.update(Update::Deferred {
            context: context.clone(),
            input: words("first"),
        });
        let _unmarked = chat.accept(ProviderEvent::ProcessExited {
            context,
            code: Some(1),
            forced: false,
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(queue_ids(conversation), ["desktop:1"]);
        assert!(matches!(conversation.paused, Some(Pause::Failed(_))));
        assert_eq!(conversation.next_queued(), None);
    }

    /// A Codex approval request numbered `n`, with `request` as its params.
    fn codex_approval(n: i64, request: serde_json::Value) -> codex_app_server::Event {
        codex_app_server::Event::Approval {
            token: codex_app_server::ApprovalToken {
                request_id: codex_app_server::RequestId::Number(n),
                generation: 1,
                sequence: n as u64,
            },
            method: "item/commandExecution/requestApproval".into(),
            request,
        }
    }

    #[test]
    fn sending_starts_the_turn_clock() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let before = SystemTime::now();
        chat.send(
            conv,
            words("Question"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let since = chat.get(conv).unwrap().running_since().unwrap();
        assert!(before <= since && since <= SystemTime::now());
        let context = chat.get(conv).unwrap().context.clone();
        let _ = chat.accept(ProviderEvent::TurnResult {
            context,
            provider: "claude",
            payload: json!({"type":"result","result":"Answer"}),
        });
        assert_eq!(chat.get(conv).unwrap().running_since(), None);
    }

    #[test]
    fn followed_turn_uses_the_agent_start_time() {
        let mut chat = Chat::default();
        chat.new_session(Provider::Codex, "/project".into());
        chat.new_session(Provider::Codex, "/other".into());
        let started = std::time::UNIX_EPOCH + Duration::from_secs(1_761_350_400);
        for (index, started_at) in [(0, Some(1_761_350_400)), (1, None)] {
            let context = chat.sessions[index].context.clone();
            let mut mapper = crate::adapters::codex::CodexEventMapper::new(context);
            let _ = chat.accept(mapper.map(codex_app_server::Event::Followed {
                turn_id: "tui-1".into(),
                started_at,
            }));
        }
        assert_eq!(chat.sessions[0].running_since(), Some(started));
        // Busy, but nothing says since when: no time rather than a guess.
        assert!(chat.sessions[1].busy);
        assert_eq!(chat.sessions[1].running_since(), None);
    }

    #[test]
    fn queued_message_restarts_the_turn_clock() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("first"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let _rx = chat.get_mut(conv).unwrap().connect_for_test();
        let first = chat.get(conv).unwrap().running_since().unwrap();
        send_draft(&mut chat, "next", Vec::new());
        assert_eq!(chat.get(conv).unwrap().queue.len(), 1);
        std::thread::sleep(Duration::from_millis(5));
        let context = chat.get(conv).unwrap().context.clone();
        let _ = chat.accept(ProviderEvent::TurnResult {
            context,
            provider: "codex",
            payload: json!({"method":"turn/completed","params":{"turn":{"status":"completed"}}}),
        });
        send_next_queued(&mut chat, 0);
        let session = chat.get(conv).unwrap();
        assert!(session.busy);
        assert!(session.running_since().unwrap() > first);
    }

    #[test]
    fn approval_put_back_keeps_its_wait_start() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, "/project".into());
        let conversation = chat.get_mut(conv).unwrap();
        let _rx = conversation.connect_for_test();
        let context = conversation.context.clone();
        let mut mapper = crate::adapters::claude::ClaudeEventMapper::new(context.clone());
        let _ = chat.accept(mapper.map(claude_code_sdk::Event::Approval {
            token: claude_code_sdk::ApprovalToken {
                request_id: "r-1".into(),
                generation: 1,
            },
            request: json!({"tool_name":"Bash","input":{"command":"pwd"}}),
        }));
        let conversation = chat.get_mut(conv).unwrap();
        let waited = conversation.waiting_since().unwrap();
        let id = conversation.approvals[0].0.clone();
        assert!(conversation.answer_approval_choice(id.clone(), ApprovalChoice::Once(true)));
        assert_eq!(conversation.waiting_since(), None);
        std::thread::sleep(Duration::from_millis(5));
        chat.update(Update::ApprovalFailed {
            context,
            id,
            error: "not delivered".into(),
        });
        assert_eq!(chat.get(conv).unwrap().waiting_since(), Some(waited));
    }

    #[test]
    fn codex_approval_uses_its_started_at_ms() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, "/project".into());
        let context = chat.get(conv).unwrap().context.clone();
        let mut mapper = crate::adapters::codex::CodexEventMapper::new(context);
        let _ = chat.accept(mapper.map(codex_approval(
            1,
            json!({"command":"ls","startedAtMs":1_761_350_400_123u64}),
        )));
        assert_eq!(
            chat.get(conv).unwrap().waiting_since(),
            Some(std::time::UNIX_EPOCH + Duration::from_millis(1_761_350_400_123))
        );
    }

    #[test]
    fn resolved_and_cancelled_requests_stop_waiting() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, "/project".into());
        let context = chat.get(conv).unwrap().context.clone();
        let mut mapper = crate::adapters::codex::CodexEventMapper::new(context.clone());
        for (n, at) in [(1, 1_000u64), (2, 2_000)] {
            let _ = chat
                .accept(mapper.map(codex_approval(n, json!({"command":"ls","startedAtMs":at}))));
        }
        let at = |ms| Some(std::time::UNIX_EPOCH + Duration::from_millis(ms));
        assert_eq!(chat.get(conv).unwrap().waiting_since(), at(1_000));
        let _ = chat.accept(mapper.map(codex_app_server::Event::ApprovalCancelled {
            token: codex_app_server::ApprovalToken {
                request_id: codex_app_server::RequestId::Number(1),
                generation: 1,
                sequence: 1,
            },
        }));
        assert_eq!(chat.get(conv).unwrap().waiting_since(), at(2_000));
        let id = chat.get(conv).unwrap().approvals[0].0.clone();
        chat.update(Update::ApprovalResolved { context, id });
        assert_eq!(chat.get(conv).unwrap().waiting_since(), None);
    }

    #[test]
    fn codex_questions_show_as_history_shows_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("ask me"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let context = chat.get(conv).unwrap().context.clone();
        let completed = |item| ProviderEvent::Message {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method": "item/completed", "params": {"item": item}}),
        };
        let _ = chat.accept(completed(json!({"type": "agentMessage", "id": "call_1",
            "text": "Cats or dogs?\n- Cats\n- Dogs", "delivery": "async",
            "questions": [{"title": "Cats or dogs?", "options": ["Cats", "Dogs"]}]})));
        let _ = chat.accept(completed(
            json!({"type": "agentMessage", "id": "m-2", "text": "Asked."}),
        ));
        let messages = &chat.get(conv).unwrap().transcript.messages;
        assert!(matches!(&messages[1].body, Body::Questions { id, .. } if id == "call_1"));
        assert!(messages[1].turn_start);
        assert!(matches!(messages[2].body, Body::Markdown(_)));
    }

    #[test]
    fn directory_errors_name_the_problem_and_the_way_on() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(cwd_error(&dir.path().to_string_lossy(), true), None);
        let missing = dir.path().join("renamed").to_string_lossy().into_owned();
        // A started conversation keeps its directory: it needs a new conversation.
        let gone = cwd_error(&missing, true).unwrap();
        for locale in [Locale::English, Locale::Chinese] {
            assert!(gone.text(locale).contains(&missing), "{locale:?}");
        }
        assert!(
            gone.text(Locale::English)
                .contains("start a new conversation in an existing project")
        );
        assert!(
            gone.text(Locale::Chinese)
                .contains("请在现有项目中新建会话")
        );
        let native_root = dir.path().ancestors().last().unwrap().to_string_lossy();
        let dotted_root = format!("{native_root}.");
        for root in [native_root.as_ref(), dotted_root.as_str()] {
            let error = cwd_error(root, true).unwrap();
            assert!(matches!(error, ChatError::Directory { root: true, .. }));
            assert!(
                error
                    .text(Locale::English)
                    .contains(&format!("is {root}, where Agents cannot run"))
            );
            assert!(
                error
                    .text(Locale::Chinese)
                    .contains(&format!("根目录 {root}"))
            );
            assert!(
                cwd_error(root, false)
                    .unwrap()
                    .text(Locale::English)
                    .starts_with(&format!("Agents cannot run in {root}"))
            );
        }
        // A new conversation can still change its project.
        assert_eq!(
            cwd_error(&missing, false).unwrap().text(Locale::English),
            "This project folder no longer exists. Choose another project"
        );
        assert!(
            !cwd_error("relative", true)
                .unwrap()
                .text(Locale::English)
                .is_empty()
        );
    }

    #[test]
    fn a_conversation_without_a_project_gets_a_folder_named_after_its_first_message() {
        let documents = tempfile::tempdir().unwrap();
        let day = documents.path().join("Meerkat/2026-10-18");
        let make = |message: &str| make_scratch(documents.path(), "2026-10-18", message).unwrap();
        let first = make("Fix the login bug, please!\nMore details");
        assert_eq!(first, day.join("fix-the-login-bug-please-more-details"));
        assert!(first.is_dir());
        assert_eq!(
            make("Fix the login bug, please!\nMore details"),
            day.join("fix-the-login-bug-please-more-details-2"),
            "a taken name is numbered"
        );
        assert_eq!(make("修复 登录问题"), day.join("修复-登录问题"));
        assert_eq!(make("???"), day.join("chat"));
        let long = make(&"word ".repeat(30));
        let name = long.file_name().unwrap().to_str().unwrap();
        assert!(name.chars().count() <= 40 && !name.ends_with('-'), "{name}");
    }

    #[test]
    fn folders_of_conversations_without_a_project_are_no_projects() {
        let documents = Some(Path::new("/Users/u/Documents"));
        let temp = [PathBuf::from("/tmp"), PathBuf::from("/private/tmp")];
        for cwd in [
            "/Users/u/Documents/Meerkat/2026-10-18/chat",
            "/Users/u/Documents/Codex/2026-09-14/f-z",
            "/tmp",
            "/tmp/.tmpAbc123",
            "/private/tmp/claude-501/p/s/scratchpad/spike/proj-a",
        ] {
            assert!(projectless(documents, &temp, cwd), "{cwd}");
        }
        for cwd in [
            "/Users/u/Documents/Codex",
            "/Users/u/Documents/Meerkat-desktop",
            "/Users/u/Documents/Projects/meerkat",
            "/tmpfiles/x",
            "",
        ] {
            assert!(!projectless(documents, &temp, cwd), "{cwd}");
        }
        assert!(!projectless(
            None,
            &[],
            "/Users/u/Documents/Meerkat/2026-10-18/chat"
        ));
        assert!(projectless(None, &temp, "/tmp/.tmpAbc123"));
    }

    #[test]
    fn temp_dirs_are_listed_both_as_given_and_resolved() {
        let dirs = temp_dirs();
        let temp = std::env::temp_dir();
        assert!(dirs.contains(&temp), "{dirs:?}");
        assert!(
            dirs.contains(&std::fs::canonicalize(&temp).unwrap()),
            "{dirs:?}"
        );
        #[cfg(unix)]
        assert!(dirs.contains(&PathBuf::from("/tmp")), "{dirs:?}");
        // Claude records its folder resolved: `/tmp` is a link to `/private/tmp` there.
        #[cfg(target_os = "macos")]
        assert!(dirs.contains(&PathBuf::from("/private/tmp")), "{dirs:?}");
    }

    #[test]
    fn workers_release_their_process_once_idle_and_left() {
        assert_eq!(RELEASE_AFTER, Duration::ZERO);
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.send(
            conv,
            words("hello"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        // `start_worker` builds every job, the auto-Resume after a release included.
        assert_eq!(chat.take_jobs()[0].release_after, RELEASE_AFTER);
    }

    #[test]
    fn an_invalid_directory_never_starts_a_worker() {
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, "relative".into());
        chat.send(
            conv,
            words("Keep this prompt"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert!(!chat.has_pending_jobs());
        assert!(chat.get(conv).unwrap().error.is_some());
    }

    fn saved(id: &str, title: &str, cwd: &std::path::Path) -> Session {
        Session {
            provider: Provider::Codex,
            id: id.into(),
            title: title.into(),
            cwd: cwd.to_string_lossy().into_owned(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        }
    }

    fn earlier_turn() -> Transcript {
        Transcript {
            context_window: None,
            activity: Vec::new(),
            messages: vec![
                Message::new(Role::User, "earlier".into()).into(),
                Message::new(Role::Assistant, "reply".into()).into(),
            ],
            warning: None,
            turns: Vec::new(),
            inflight: Default::default(),
            plan: Default::default(),
        }
    }

    #[test]
    fn codex_bind_and_claude_init_set_native_id() {
        let mut chat = Chat::default();
        chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let codex = chat.sessions[0].context.clone();
        let claude = chat.sessions[1].context.clone();
        chat.update(Update::Bound {
            context: codex,
            native_id: "t-1".into(),
            daemon: false,
        });
        assert_eq!(chat.sessions[0].native_id.as_deref(), Some("t-1"));
        assert_eq!(chat.sessions[1].native_id, None, "bound by context only");
        let _ = chat.accept(ProviderEvent::Message {
            context: claude.clone(),
            provider: "claude",
            payload: json!({"type":"system","subtype":"status","session_id":"not-init"}),
        });
        assert_eq!(chat.sessions[1].native_id, None);
        let _ = chat.accept(ProviderEvent::Message {
            context: claude,
            provider: "claude",
            payload: json!({"type":"system","subtype":"init","session_id":"s-1"}),
        });
        assert_eq!(chat.sessions[1].native_id.as_deref(), Some("s-1"));
        assert!(chat.sessions[1].transcript.messages.is_empty());
    }

    #[test]
    fn ended_conversation_resumes_on_next_send() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let session = saved("t-1", "Saved", dir.path());
        let index = chat.open_history(Provider::Codex, &session, earlier_turn());
        let opened = &chat.sessions[index.0];
        assert!(opened.started && !opened.busy);
        assert_eq!(opened.native_id.as_deref(), Some("t-1"));
        assert_eq!(opened.session.title, "Saved");
        assert_eq!(opened.transcript.messages.len(), 2);
        assert_eq!(
            chat.open_history(Provider::Codex, &session, Transcript::default()),
            index,
            "opening the same session again gives its conversation"
        );
        assert_eq!(chat.sessions.len(), 1);
        assert_ne!(
            chat.open_history(Provider::Claude, &session, Transcript::default()),
            index,
            "the same id under another Agent is another session"
        );

        chat.send(
            index,
            words("continue"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Resume("t-1".into()));
        assert_eq!(job.context.attempt, 1);
        assert_eq!(chat.get(index).unwrap().session.title, "Saved");
        let _ = chat.accept(ProviderEvent::TurnResult {
            context: job.context.clone(),
            provider: "codex",
            payload: json!({"params":{"turn":{"status":"completed"}}}),
        });
        let _ = chat.accept(ProviderEvent::ProcessExited {
            context: job.context.clone(),
            code: Some(0),
            forced: false,
        });
        let ended = chat.get(index).unwrap();
        assert!(!ended.busy && ended.error.is_none());
        // The worker sends Closed once it has stopped the process, as it does after any end.
        chat.update(Update::Closed {
            context: job.context.clone(),
        });

        chat.send(
            index,
            words("again"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Resume("t-1".into()));
        assert_eq!(job.context.attempt, 2);
        let resumed = chat.get(index).unwrap();
        assert!(resumed.busy);
        assert_eq!(resumed.transcript.messages.len(), 4);
        // Events of the ended attempt no longer reach the conversation.
        let _ = chat.accept(ProviderEvent::Failure {
            context: AttemptContext {
                session_id: index.0.to_string(),
                attempt: 1,
            },
            message: "stale".into(),
        });
        assert!(chat.get(index).unwrap().busy);

        // Without a native id a failed conversation starts over instead.
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("first"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::New);
        let _ = chat.accept(ProviderEvent::Failure {
            context: job.context.clone(),
            message: "Agent unavailable".into(),
        });
        chat.update(Update::Closed {
            context: job.context,
        });
        chat.send(
            conv,
            words("retry"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::New);
        assert_eq!(job.context.attempt, 2);
    }

    #[test]
    fn failed_worker_must_close_before_the_next_send_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let index = chat.open_history(
            Provider::Claude,
            &saved("s-1", "Saved", dir.path()),
            earlier_turn(),
        );
        let send = |chat: &mut Chat, text: &str| {
            chat.send(
                index,
                words(text),
                RuntimePaths::default(),
                RuntimePaths::default(),
                dir.path().into(),
            );
            chat.take_jobs()
        };
        let job = send(&mut chat, "first").remove(0);
        // A mid-turn fault: the worker reports it, then still has to stop its process.
        let _ = chat.accept(ProviderEvent::Failure {
            context: job.context.clone(),
            message: "unsupported control request".into(),
        });
        let failed = &chat.sessions[index.0];
        assert!(!failed.busy && failed.closing());
        assert_eq!(failed.next_start(), None);
        assert!(
            send(&mut chat, "second").is_empty(),
            "no second process while the first one is closing"
        );
        assert_eq!(chat.sessions[index.0].transcript.messages.len(), 3);
        // A Closed from an older attempt does not count.
        chat.update(Update::Closed {
            context: AttemptContext {
                session_id: index.0.to_string(),
                attempt: 0,
            },
        });
        assert!(chat.sessions[index.0].closing());
        assert!(send(&mut chat, "second").is_empty());
        chat.update(Update::Closed {
            context: job.context.clone(),
        });
        assert!(!chat.sessions[index.0].closing());
        let jobs = send(&mut chat, "second");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].start, Start::Resume("s-1".into()));
        assert_eq!(jobs[0].context.attempt, 2);
        assert!(chat.sessions[index.0].busy);
        // A worker that closes without a terminal event (shutdown) also ends the conversation.
        chat.update(Update::Closed {
            context: jobs[0].context.clone(),
        });
        let closed = &chat.sessions[index.0];
        assert!(!closed.busy && !closed.closing() && closed.closed);
        assert_eq!(closed.next_start(), Some(Start::Resume("s-1".into())));
    }

    /// The ticket of the one saved-session read `chat` asked for.
    fn read_ticket(chat: &mut Chat) -> u64 {
        let mut reads = chat.take_reads();
        assert_eq!(reads.len(), 1);
        let Some(crate::agent_history::Job::Conversation(_, ticket, _)) = reads.pop() else {
            panic!("a conversation read")
        };
        ticket
    }

    #[test]
    fn a_queued_message_never_sent_leaves_no_earlier_failure_behind() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        let send = |chat: &mut Chat, text: &str| {
            chat.send(
                conv,
                words(text),
                RuntimePaths::default(),
                RuntimePaths::default(),
                PathBuf::new(),
            );
        };
        send(&mut chat, "earlier");
        // Kept, so that the worker's commands go through.
        let jobs = chat.take_jobs();
        let context = jobs[0].context.clone();
        chat.update(Update::Bound {
            context: context.clone(),
            native_id: "t-1".into(),
            daemon: true,
        });
        // Sent during the turn, a message waits for its end; the turn fails, and it goes.
        send(&mut chat, "then this");
        let _unmarked = chat.accept(ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method": "turn/completed", "params": {"turn":
                {"status": "failed", "error": {"message": "Overloaded"}}}}),
        });
        send_next_queued(&mut chat, 0);
        let overloaded = ChatError::Agent("Overloaded".into());
        assert!(chat.sessions[0].busy);
        assert_eq!(chat.sessions[0].shown_error(), Some(&overloaded));
        // Its turn never starts: refused, it goes back first in the queue, which waits for
        // the user, saying why.
        let refusal = ChatError::Agent("CLI rejected a control request".into());
        chat.update(Update::Rejected {
            context: context.clone(),
            message: "CLI rejected a control request".into(),
            input: Some(Prompt {
                text: "then this".into(),
                images: Vec::new(),
            }),
        });
        let refused = &chat.sessions[0];
        assert_eq!(queue_ids(refused), ["desktop:1"]);
        assert_eq!(refused.paused, Some(Pause::Failed(refusal.clone())));
        assert_eq!(refused.shown_error(), Some(&refusal));
        // Left, the worker lets the thread go; entered again, it joins again, and nothing
        // that ended a turn before shows.
        chat.update(Update::Released {
            context: context.clone(),
        });
        chat.update(Update::Closed { context });
        chat.attach(Provider::Codex, &saved("t-1", "Saved", dir.path()));
        let ticket = read_ticket(&mut chat);
        chat.reloaded(ticket, Ok(earlier_turn()));
        assert_eq!(chat.take_jobs().len(), 1, "joins");
        assert_eq!(chat.sessions[0].shown_error(), None);
        drop(jobs);
    }

    #[test]
    fn a_message_sent_while_joining_goes_with_the_join_after_the_user_left() {
        let provider = Provider::Codex;
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let session = Session {
            provider,
            ..saved("t-1", "Saved", dir.path())
        };
        let index = chat.attach(provider, &session);
        chat.hold(Some(index));
        // Sent while the read is out: the join takes it.
        chat.send(
            index,
            words("go"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert!(chat.sessions[index.0].busy, "{provider:?}");
        // The user leaves before the read is back.
        chat.hold(None);
        let ticket = read_ticket(&mut chat);
        chat.reloaded(ticket, Ok(earlier_turn()));
        let mut jobs = chat.take_jobs();
        assert_eq!(jobs.len(), 1, "{provider:?}: the message still goes");
        let job = &mut jobs[0];
        assert!(job.attach && job.start == Start::Resume("t-1".into()));
        assert!(!job.hold, "{provider:?}: nobody is in it");
        let sent = job.commands.try_recv();
        assert!(
            matches!(&sent, Ok(Command::Send(prompt)) if prompt.text == "go"),
            "{provider:?}: {sent:?}"
        );
        let joined = &chat.sessions[index.0];
        assert_eq!(texts(joined), ["earlier", "reply", "go"], "{provider:?}");
    }

    #[test]
    fn a_read_back_after_a_worker_started_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let session = saved("t-1", "Saved", dir.path());
        let index = chat.open_history(Provider::Codex, &session, earlier_turn());
        chat.reread(index.0, session.clone());
        let ticket = read_ticket(&mut chat);
        // A worker starts before the read is back, e.g. from a send that did not wait.
        chat.send(
            index,
            words("next"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let context = chat.take_jobs().remove(0).context;
        let stale = || {
            Ok(Transcript {
                context_window: None,
                activity: Vec::new(),
                messages: vec![Message::new(Role::User, "stale".into()).into()],
                warning: None,
                turns: Vec::new(),
                inflight: Default::default(),
                plan: Default::default(),
            })
        };
        chat.reloaded(ticket, stale());
        let texts = |chat: &Chat| {
            chat.sessions[index.0]
                .transcript
                .messages
                .iter()
                .map(|m| m.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&chat), ["earlier", "reply", "next"]);
        assert!(chat.sessions[index.0].busy);
        // Not even once that worker has ended: its turn is newer than the read.
        let _ = chat.accept(ProviderEvent::ProcessExited {
            context: context.clone(),
            code: Some(0),
            forced: false,
        });
        chat.update(Update::Closed { context });
        chat.reloaded(ticket, stale());
        assert_eq!(texts(&chat), ["earlier", "reply", "next"]);
        // Nor is an ended conversation read twice at once.
        chat.reread(index.0, session.clone());
        chat.reread(index.0, session);
        assert_eq!(chat.take_reads().len(), 1);
    }

    #[test]
    fn a_failed_read_still_sends_with_the_view_so_far() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let session = saved("t-1", "Saved", dir.path());
        let index = chat.open_history(Provider::Codex, &session, earlier_turn());
        chat.send_after_reading(
            index,
            words("next"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
            Some(session),
        );
        assert!(!chat.has_pending_jobs(), "the Resume waits for the read");
        assert!(chat.sessions[index.0].busy);
        let ticket = read_ticket(&mut chat);
        chat.reloaded(ticket, Err("Cannot read session".into()));
        let jobs = chat.take_jobs();
        assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
        let chat = &chat.sessions[index.0];
        assert_eq!(chat.transcript.messages.len(), 3);
        assert_eq!(chat.transcript.messages[2].text, "next");
        assert!(chat.busy && chat.error.is_none());
    }

    #[test]
    fn interrupt_while_waiting_for_read_cancels_send_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let session = saved("t-1", "Saved", dir.path());
        let index = chat.open_history(Provider::Codex, &session, earlier_turn());
        chat.send_after_reading(
            index,
            words("next"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
            Some(session),
        );
        assert!(chat.sessions[index.0].busy);
        let ticket = read_ticket(&mut chat);
        chat.sessions[index.0].command(Command::Interrupt);
        let stopped = &chat.sessions[index.0];
        assert!(stopped.error.is_none(), "{:?}", stopped.error);
        assert!(!stopped.busy);
        assert_eq!(stopped.transcript.messages.len(), 2);
        // The read coming back no longer sends anything.
        chat.reloaded(ticket, Ok(earlier_turn()));
        assert!(!chat.has_pending_jobs());
        assert_eq!(chat.sessions[index.0].transcript.messages.len(), 2);
    }

    #[test]
    fn saved_session_reads_plain_ids_only_and_needs_a_root_for_claude_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("projects/p")).unwrap();
        std::fs::write(root.join("projects/p/c-1.jsonl"), "").unwrap();
        std::fs::write(root.join("escaped.jsonl"), "").unwrap();
        let claude = |id: &str| saved_session(Provider::Claude, || Some(root.clone()), id, "/w");
        assert_eq!(
            claude("c-1").unwrap().origin,
            Origin::File(root.join("projects/p/c-1.jsonl"))
        );
        // `projects/p/../../escaped.jsonl` exists, but an id is no path.
        assert!(claude("../../escaped").is_none());
        assert!(claude("").is_none());
        // Codex reads a thread by its id through app-server: no root is resolved.
        let codex = saved_session(Provider::Codex, || panic!("not needed"), "t-1", "/w").unwrap();
        assert_eq!(
            (codex.id.as_str(), codex.origin),
            ("t-1", Origin::AppServer)
        );
        assert!(saved_session(Provider::Claude, || None, "c-1", "/w").is_none());
    }

    #[test]
    fn fork_copies_transcript_and_titles_with_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let index = chat.open_history(
            Provider::Claude,
            &saved("s-1", "Fix the build", dir.path()),
            earlier_turn(),
        );
        let fork = chat.fork(index.0);
        assert_ne!(fork, index);
        let original = &chat.sessions[index.0];
        let forked = &chat.sessions[fork.0];
        assert!(forked.title(Locale::Chinese).ends_with("（Fork）"));
        assert_eq!(forked.title(Locale::Chinese), "Fix the build（Fork）");
        assert_eq!(forked.title(Locale::English), "Fix the build (Fork)");
        assert_eq!(original.title(Locale::Chinese), "Fix the build");
        assert_eq!(forked.session.cwd, original.session.cwd);
        assert_eq!(forked.provider, Provider::Claude);
        assert_eq!(forked.transcript.messages, original.transcript.messages);
        assert_eq!(forked.native_id, None, "the fork learns its own id");
        assert!(forked.started && !forked.busy);

        chat.send(
            fork,
            words("try another way"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Fork("s-1".into(), None));
        assert_eq!(
            chat.get(fork).unwrap().title(Locale::English),
            "Fix the build (Fork)",
            "the first message does not retitle a fork"
        );
        assert_eq!(chat.sessions[index.0].transcript.messages.len(), 2);
    }

    #[test]
    fn fork_session_forks_a_session_meerkat_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        // Running in a terminal: meerkat has no conversation of it.
        let original = saved("s-1", "Fix the build", dir.path());
        let fork = chat.fork_session(Provider::Claude, &original, earlier_turn(), None);
        assert_eq!(chat.sessions.len(), 1, "no conversation for the original");
        let forked = &chat.sessions[fork.0];
        assert_eq!(forked.title(Locale::English), "Fix the build (Fork)");
        assert_eq!(forked.session.cwd, original.cwd);
        assert_eq!(forked.provider, Provider::Claude);
        assert_eq!(forked.transcript.messages, earlier_turn().messages);
        assert_eq!(forked.native_id, None);
        assert_ne!(forked.session.id, "s-1");
        assert!(forked.started && !forked.busy);
        assert_eq!(chat.native(Provider::Claude, "s-1"), None);

        chat.send(
            fork,
            words("try another way"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Fork("s-1".into(), None));
    }

    /// Two turns of a session whose replies name `a1` and `a2`.
    fn two_turns() -> Transcript {
        let reply = |text: &str, anchor: &str| Message {
            anchor: Some(anchor.into()),
            ..Message::new(Role::Assistant, text.into())
        };
        Transcript {
            context_window: None,
            activity: Vec::new(),
            messages: vec![
                Message::new(Role::User, "first".into()).into(),
                reply("one", "a1").into(),
                Message::new(Role::User, "second".into()).into(),
                reply("two", "a2").into(),
            ],
            warning: None,
            turns: Vec::new(),
            inflight: Default::default(),
            plan: Default::default(),
        }
    }

    #[test]
    fn fork_through_a_turn_keeps_the_session_up_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let original = saved("s-1", "Fix the build", dir.path());
        let index = chat.open_history(Provider::Claude, &original, two_turns());
        assert_eq!(
            chat.fork_through(index.0, "a9"),
            None,
            "no message names it"
        );
        let fork = chat.fork_through(index.0, "a1").unwrap();
        assert_eq!(texts(&chat.sessions[fork.0]), ["first", "one"]);
        assert_eq!(
            texts(&chat.sessions[index.0]).len(),
            4,
            "the original stays"
        );
        // A Fork of that Fork, not sent yet, branches where it does.
        let again = chat.fork(fork.0);
        assert_eq!(texts(&chat.sessions[again.0]), ["first", "one"]);
        assert_eq!(
            chat.sessions[again.0].next_start(),
            Some(Start::Fork("s-1".into(), Some("a1".into())))
        );
        // Its first message reads the original as saved, shown through where it branches.
        chat.send_after_reading(
            fork,
            words("another way"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
            Some(original),
        );
        let reads = chat.take_reads();
        let crate::agent_history::Job::Conversation(_, ticket, _) = &reads[0] else {
            panic!("a read of the original: {reads:?}")
        };
        let mut later = two_turns();
        later
            .messages
            .push(Message::new(Role::User, "third".into()).into());
        chat.reloaded(*ticket, Ok(later));
        assert_eq!(
            texts(&chat.sessions[fork.0]),
            ["first", "one", "another way"]
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Fork("s-1".into(), Some("a1".into())));
    }

    #[test]
    fn a_fork_keeps_what_it_shows_when_the_saved_session_lacks_its_anchor() {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = Chat::default();
        let original = saved("s-1", "", dir.path());
        let fork = chat.fork_session(Provider::Codex, &original, two_turns(), Some("a2".into()));
        chat.send_after_reading(
            fork,
            words("go"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            dir.path().into(),
            Some(original),
        );
        let reads = chat.take_reads();
        let crate::agent_history::Job::Conversation(_, ticket, _) = &reads[0] else {
            panic!("a read of the original: {reads:?}")
        };
        chat.reloaded(*ticket, Ok(Transcript::default()));
        assert_eq!(
            texts(&chat.sessions[fork.0]),
            ["first", "one", "second", "two", "go"]
        );
    }

    #[test]
    fn live_replies_name_what_a_fork_keeps() {
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        let claude = chat.sessions[0].context.clone();
        chat.new_session(Provider::Codex, "/p".into());
        let codex = chat.sessions[1].context.clone();
        let message = |context: &AttemptContext, provider, payload| ProviderEvent::Message {
            context: context.clone(),
            provider,
            payload,
        };
        let _ = chat.accept(message(
            &claude,
            "claude",
            json!({"type":"assistant","uuid":"u-1","parent_tool_use_id":null,
            "message":{"id":"m-1","content":[{"type":"text","text":"Answer"}]}}),
        ));
        // A sub-agent's message is not in the session a Fork resumes.
        let _ = chat.accept(message(
            &claude,
            "claude",
            json!({"type":"assistant","uuid":"u-2","parent_tool_use_id":"t",
            "message":{"id":"m-2","content":[{"type":"text","text":"Inner"}]}}),
        ));
        let _ = chat.accept(message(
            &codex,
            "codex",
            json!({"method":"item/agentMessage/delta",
            "params":{"turnId":"turn-1","itemId":"i-1","delta":"Rep"}}),
        ));
        let _ = chat.accept(message(
            &codex,
            "codex",
            json!({"method":"item/completed",
            "params":{"turnId":"turn-1","item":{"type":"agentMessage","id":"i-1","text":"Reply"}}}),
        ));
        let anchors = |index: usize| -> Vec<Option<String>> {
            let messages = &chat.sessions[index].transcript.messages;
            messages.iter().map(|m| m.anchor.clone()).collect()
        };
        assert_eq!(anchors(0), [Some("u-1".into()), None]);
        assert_eq!(anchors(1), [Some("turn-1".into())]);
    }

    #[test]
    fn claude_reply_text_streams_until_the_whole_message_replaces_it() {
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        let context = chat.sessions[0].context.clone();
        let accept = |chat: &mut Chat, payload| {
            let _ = chat.accept(ProviderEvent::Message {
                context: context.clone(),
                provider: "claude",
                payload,
            });
        };
        // As the CLI sends them with --include-partial-messages.
        let stream = |chat: &mut Chat, event| {
            accept(
                chat,
                json!({"type":"stream_event","api_message_id":"m-1","uuid":"e",
                "parent_tool_use_id":null,"event":event}),
            )
        };
        let starts = |index, kind| json!({"type":"content_block_start","index":index,"content_block":{"type":kind}});
        let text = |index, text| {
            json!({"type":"content_block_delta","index":index,
            "delta":{"type":"text_delta","text":text}})
        };
        let shown = |chat: &Chat| -> Vec<(String, Option<String>)> {
            let messages = &chat.sessions[0].transcript.messages;
            messages
                .iter()
                .map(|m| (m.text.clone(), m.anchor.clone()))
                .collect()
        };
        stream(&mut chat, starts(0, "thinking"));
        stream(
            &mut chat,
            json!({"type":"content_block_delta","index":0,
            "delta":{"type":"thinking_delta","thinking":"Hm"}}),
        );
        stream(&mut chat, starts(1, "text"));
        stream(&mut chat, text(1, "Hi"));
        stream(&mut chat, text(1, " there"));
        assert_eq!(shown(&chat), [("Hi there".into(), None)]);
        accept(
            &mut chat,
            json!({"type":"assistant","uuid":"u-1","parent_tool_use_id":null,
            "message":{"id":"m-1","content":[{"type":"text","text":"Hi there"}]}}),
        );
        assert_eq!(shown(&chat), [("Hi there".into(), Some("u-1".into()))]);
        stream(&mut chat, starts(2, "text"));
        stream(&mut chat, text(2, "More"));
        assert_eq!(shown(&chat), [("Hi there\n\nMore".into(), None)]);
        // Without the message ID there is nothing to show it under.
        accept(
            &mut chat,
            json!({"type":"stream_event","event":text(0, "Lost")}),
        );
        assert_eq!(chat.sessions[0].transcript.messages.len(), 1);
    }

    #[test]
    fn claude_reply_whose_tool_call_could_not_be_read_is_taken_back() {
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        let stream = |chat: &mut Chat, id: &str, event| {
            feed(
                chat,
                "claude",
                json!({"type":"stream_event","api_message_id":id,"uuid":"e",
                "parent_tool_use_id":null,"event":event}),
            )
        };
        let starts = |index, kind| json!({"type":"content_block_start","index":index,"content_block":{"type":kind}});
        let text = |index, text| {
            json!({"type":"content_block_delta","index":index,
            "delta":{"type":"text_delta","text":text}})
        };
        let stops = |reason| json!({"type":"message_delta","delta":{"stop_reason":reason}});
        let shown = |chat: &Chat| -> Vec<String> {
            let messages = &chat.sessions[0].transcript.messages;
            messages.iter().map(|m| m.text.clone()).collect()
        };
        stream(&mut chat, "m-1", starts(0, "text"));
        stream(&mut chat, "m-1", text(0, "Looking."));
        stream(&mut chat, "m-1", stops("end_turn"));
        // The call written out as text: the CLI asks again, and drops it from its own
        // transcript with a tombstone it does not send.
        let leaked =
            "<invoke name=\"Skill\">\n<parameter name=\"skill\">debugging</parameter>\n</invoke>";
        stream(&mut chat, "m-2", starts(0, "text"));
        stream(&mut chat, "m-2", text(0, leaked));
        feed(
            &mut chat,
            "claude",
            json!({"type":"assistant","uuid":"u-2","parent_tool_use_id":null,
            "message":{"id":"m-2","content":[{"type":"text","text":leaked}]}}),
        );
        assert_eq!(shown(&chat), ["Looking.", leaked]);
        stream(&mut chat, "m-2", stops("tool_use"));
        assert_eq!(shown(&chat), ["Looking."]);
        // The retry calls the tool: what it says stays.
        stream(&mut chat, "m-3", starts(0, "text"));
        stream(&mut chat, "m-3", text(0, "Checking."));
        stream(&mut chat, "m-3", starts(1, "tool_use"));
        stream(&mut chat, "m-3", stops("tool_use"));
        assert_eq!(shown(&chat), ["Looking.", "Checking."]);
    }

    #[test]
    fn live_codex_reply_advances_recency_but_tool_completion_does_not() {
        let mut chat = Chat::default();
        chat.new_session(Provider::Codex, "/project".into());
        chat.sessions[0].prompt(words("Question"));
        chat.sessions[0].session.updated = std::time::UNIX_EPOCH;
        let mut history = saved("external", "External", Path::new("/project"));
        history.updated = std::time::UNIX_EPOCH + Duration::from_secs(100);
        let newest = |chat: &Chat| {
            crate::session_list::rows(
                std::slice::from_ref(&history),
                &chat.sessions,
                &Default::default(),
                &Default::default(),
                &Default::default(),
                &Default::default(),
                SystemTime::now(),
            )
            .into_iter()
            .max_by_key(|row| row.updated)
            .unwrap()
            .key
            .1
        };
        assert_eq!(newest(&chat), "external");

        feed(
            &mut chat,
            "codex",
            json!({"method":"item/completed","params":{"item":{
                "type":"agentMessage","id":"reply","text":"Answer"
            }}}),
        );
        let reply_time = chat.sessions[0].session.updated;
        assert!(reply_time > history.updated);
        assert_eq!(newest(&chat), "live-0");

        feed(
            &mut chat,
            "codex",
            json!({"method":"item/completed","params":{"item":{
                "type":"commandExecution","id":"late","command":"ls","status":"completed"
            }}}),
        );
        assert_eq!(chat.sessions[0].session.updated, reply_time);
        assert_eq!(newest(&chat), "live-0");
    }

    /// Feeds `payload` to `chat`'s first conversation as the provider's message.
    fn feed(chat: &mut Chat, provider: &'static str, payload: serde_json::Value) {
        let context = chat.sessions[0].context.clone();
        let _ = chat.accept(ProviderEvent::Message {
            context,
            provider,
            payload,
        });
    }

    fn claude_calls(id: &str, calls: &[(&str, &str, serde_json::Value)]) -> serde_json::Value {
        let blocks: Vec<_> = calls
            .iter()
            .map(|(id, name, input)| json!({"type":"tool_use","id":id,"name":name,"input":input}))
            .collect();
        json!({"type":"assistant","uuid":id,"parent_tool_use_id":null,
            "message":{"id":format!("m-{id}"),"content":blocks}})
    }

    fn plan_texts(chat: &Chat) -> Vec<(String, crate::agent_history::plan::Status)> {
        let plan = &chat.sessions[0].transcript.plan;
        plan.steps
            .iter()
            .map(|s| (s.text.clone(), s.status))
            .collect()
    }

    #[test]
    fn claude_tasks_build_the_list_and_a_prompt_hides_it() {
        use crate::agent_history::plan::Status;
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        feed(
            &mut chat,
            "claude",
            claude_calls("a", &[("c", "TaskCreate", json!({"subject":"Build"}))]),
        );
        feed(
            &mut chat,
            "claude",
            json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"c","content":"Task #1 created successfully: Build"}]},"tool_use_result":{"task":{"id":"1","subject":"Build"}}}),
        );
        feed(
            &mut chat,
            "claude",
            claude_calls(
                "b",
                &[(
                    "u",
                    "TaskUpdate",
                    json!({"taskId":"1","status":"in_progress"}),
                )],
            ),
        );
        // A background agent's own calls are not the session's list.
        feed(
            &mut chat,
            "claude",
            json!({"type":"user","parent_tool_use_id":"agent","message":{"content":[{"type":"tool_result","tool_use_id":"u","content":"ok"}]},"tool_use_result":{"success":true}}),
        );
        assert_eq!(plan_texts(&chat), [("Build".into(), Status::Pending)]);
        feed(
            &mut chat,
            "claude",
            json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"u","content":"Updated task #1 status"}]},"tool_use_result":{"success":true,"taskId":"1"}}),
        );
        assert_eq!(plan_texts(&chat), [("Build".into(), Status::InProgress)]);
        assert!(!chat.sessions[0].transcript.plan.prompted);
        chat.send(
            conv,
            words("Something else"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert!(chat.sessions[0].transcript.plan.prompted);
    }

    #[test]
    fn codex_plan_updates_replace_the_list() {
        use crate::agent_history::plan::Status;
        let mut chat = Chat::default();
        chat.new_session(Provider::Codex, "/project".into());
        feed(
            &mut chat,
            "codex",
            json!({"method":"turn/plan/updated","params":{"threadId":"t","turnId":"u","explanation":null,
                "plan":[{"step":"alpha","status":"completed"},{"step":"beta","status":"inProgress"}]}}),
        );
        assert_eq!(
            plan_texts(&chat),
            [
                ("alpha".into(), Status::Completed),
                ("beta".into(), Status::InProgress)
            ]
        );
    }

    fn doing(chat: &Chat) -> Option<(crate::agent_history::activity::Doing, usize)> {
        let inflight = &chat.sessions[0].transcript.inflight;
        inflight
            .latest()
            .map(|(doing, others)| (doing.clone(), others))
    }

    #[test]
    fn claude_tool_calls_run_and_record_steps_as_they_happen() {
        use crate::agent_history::activity::{Doing, Step};
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        let patch =
            json!([{"oldStart":1,"oldLines":1,"newStart":1,"newLines":1,"lines":["-a","+b"]}]);
        feed(
            &mut chat,
            "claude",
            claude_calls(
                "a0",
                &[
                    ("e", "Edit", json!({"file_path":"/p/a.rs"})),
                    ("b", "Bash", json!({"command":"cargo test"})),
                ],
            ),
        );
        // A background agent's own calls are not the session's.
        feed(
            &mut chat,
            "claude",
            json!({"type":"assistant","uuid":"s0","parent_tool_use_id":"agent","message":{"id":"n","content":[
                {"type":"tool_use","id":"x","name":"Bash","input":{"command":"rm -rf /"}}]}}),
        );
        assert_eq!(doing(&chat), Some((Doing::Running("cargo test".into()), 1)));
        feed(
            &mut chat,
            "claude",
            json!({"type":"user","uuid":"r0","parent_tool_use_id":null,
                "message":{"content":[{"type":"tool_result","tool_use_id":"e","content":"ok"}]},
                "tool_use_result":{"filePath":"/p/a.rs","structuredPatch":patch}}),
        );
        assert_eq!(doing(&chat), Some((Doing::Running("cargo test".into()), 0)));
        let activity = &chat.sessions[0].transcript.activity;
        assert!(matches!(&activity[0].steps[..],
            [Step::File(f)] if f.path == "/p/a.rs" && f.added == 1 && f.removed == 1));
        // A call whose result is in is forgotten.
        let tools = &chat.sessions[0].tools;
        assert!(!tools.contains_key("e") && tools.contains_key("b"));
    }

    #[test]
    fn a_turn_that_stops_or_fails_leaves_no_tool_running() {
        let ends: [fn(&Chat) -> ProviderEvent; 4] = [
            |chat| ProviderEvent::TurnResult {
                context: chat.sessions[0].context.clone(),
                provider: "claude",
                payload: json!({"type":"result","result":"x"}),
            },
            |chat| ProviderEvent::TurnResult {
                context: chat.sessions[0].context.clone(),
                provider: "claude",
                payload: json!({"type":"result","subtype":"error_during_execution","is_error":true}),
            },
            |chat| ProviderEvent::ProcessExited {
                context: chat.sessions[0].context.clone(),
                code: Some(1),
                forced: false,
            },
            |chat| ProviderEvent::Failure {
                context: chat.sessions[0].context.clone(),
                message: "boom".into(),
            },
        ];
        for end in ends {
            let mut chat = Chat::default();
            chat.new_session(Provider::Claude, "/p".into());
            send_draft(&mut chat, "go", Vec::new());
            feed(
                &mut chat,
                "claude",
                claude_calls("a0", &[("b", "Bash", json!({"command":"cargo test"}))]),
            );
            assert!(doing(&chat).is_some());
            feed(
                &mut chat,
                "claude",
                json!({"type":"stream_event","api_message_id":"m","event":
                    {"type":"content_block_start","index":0,"content_block":{"type":"text"}}}),
            );
            assert!(chat.sessions[0].replying());
            let event = end(&chat);
            let _ = chat.accept(event);
            assert_eq!(doing(&chat), None);
            assert!(!chat.sessions[0].replying());
        }
    }

    #[test]
    fn claude_says_thinking_or_replying_by_the_block_it_streams() {
        use crate::agent_history::activity::Doing;
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        let block = |kind| {
            json!({"type":"stream_event","api_message_id":"m","event":
            {"type":"content_block_start","index":0,"content_block":{"type":kind}}})
        };
        feed(&mut chat, "claude", block("thinking"));
        assert!(!chat.sessions[0].replying());
        feed(&mut chat, "claude", block("text"));
        assert!(chat.sessions[0].replying());
        // Without the message id there is no reply to show, but the block still says it.
        feed(&mut chat, "claude", block("thinking"));
        // A background agent's text is not the session replying.
        feed(
            &mut chat,
            "claude",
            json!({"type":"stream_event","api_message_id":"n","parent_tool_use_id":"agent","event":
                {"type":"content_block_start","index":0,"content_block":{"type":"text"}}}),
        );
        assert!(!chat.sessions[0].replying());
        feed(
            &mut chat,
            "claude",
            json!({"type":"stream_event","event":
                {"type":"content_block_start","index":1,"content_block":{"type":"text"}}}),
        );
        assert!(chat.sessions[0].replying());
        feed(
            &mut chat,
            "claude",
            claude_calls("a0", &[("b", "Bash", json!({"command":"ls"}))]),
        );
        assert!(!chat.sessions[0].replying());
        assert_eq!(doing(&chat), Some((Doing::Running("ls".into()), 0)));
    }

    #[test]
    fn live_agent_launch_gets_the_time_it_was_seen() {
        use crate::agent_history::activity::Step;
        let started = |chat: &Chat| match &chat.sessions[0].transcript.activity[0].steps[0] {
            Step::Subagent(agent) => agent.started_at.clone(),
            other => panic!("not a background agent: {other:?}"),
        };
        let launch = json!({"type":"tool_use","id":"g","name":"Agent",
            "input":{"description":"Look","run_in_background":true}});
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        feed(
            &mut chat,
            "claude",
            json!({"type":"assistant","uuid":"a0","parent_tool_use_id":null,
                "message":{"id":"m","content":[launch.clone()]}}),
        );
        let seen = crate::live::utc(&started(&chat).expect("a start time")).unwrap();
        let gap = SystemTime::now()
            .duration_since(seen)
            .unwrap_or_else(|e| e.duration());
        assert!(gap < Duration::from_secs(2));
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, "/p".into());
        feed(
            &mut chat,
            "claude",
            json!({"type":"assistant","uuid":"a0","parent_tool_use_id":null,
                "timestamp":"2026-10-27T01:02:03.000Z",
                "message":{"id":"m","content":[launch]}}),
        );
        assert_eq!(started(&chat).as_deref(), Some("2026-10-27T01:02:03.000Z"));
    }

    /// A background agent runs in the process that launched it: on past the turn that
    /// launched it, and in none started for a later message once that process ended.
    #[test]
    fn a_new_process_runs_none_of_the_agents_of_the_last() {
        use crate::agent_history::{activity::Step, subagents::Status};
        let status = |chat: &Chat| match &chat.sessions[0].transcript.activity[0].steps[0] {
            Step::Subagent(agent) => agent.status,
            other => panic!("not a background agent: {other:?}"),
        };
        let (mut chat, _commands) = running(Provider::Claude);
        feed(
            &mut chat,
            "claude",
            json!({"type":"assistant","uuid":"a0","parent_tool_use_id":null,
                "message":{"id":"m","content":[{"type":"tool_use","id":"g","name":"Agent",
                    "input":{"description":"Look","run_in_background":true}}]}}),
        );
        let context = chat.sessions[0].context.clone();
        let _ = chat.accept(ProviderEvent::TurnResult {
            context: context.clone(),
            provider: "claude",
            payload: json!({"type":"result","result":"done"}),
        });
        assert!(!chat.sessions[0].busy);
        assert_eq!(status(&chat), Status::Running, "its process runs it on");
        let _ = chat.accept(ProviderEvent::ProcessExited {
            context: context.clone(),
            code: Some(0),
            forced: false,
        });
        chat.update(Update::Closed { context });
        assert!(chat.sessions[0].ended());
        // Sent again: a new process, which runs none of them.
        send_draft(&mut chat, "again", Vec::new());
        assert!(chat.sessions[0].busy && !chat.sessions[0].ended());
        assert_eq!(status(&chat), Status::Unknown);
    }

    #[test]
    fn codex_items_run_and_record_steps_as_they_happen() {
        use crate::agent_history::activity::{Doing, Step};
        let mut chat = Chat::default();
        chat.new_session(Provider::Codex, "/p".into());
        let item =
            |method: &str, item| json!({"method":method,"params":{"turnId":"t","item":item}});
        let command = |status| json!({"type":"commandExecution","id":"c","command":"cargo test","status":status});
        feed(
            &mut chat,
            "codex",
            item("item/started", command("inProgress")),
        );
        assert_eq!(doing(&chat), Some((Doing::Running("cargo test".into()), 0)));
        feed(
            &mut chat,
            "codex",
            item("item/started", json!({"type":"reasoning","id":"r"})),
        );
        assert!(!chat.sessions[0].replying());
        feed(
            &mut chat,
            "codex",
            item(
                "item/started",
                json!({"type":"agentMessage","id":"m","text":""}),
            ),
        );
        assert!(chat.sessions[0].replying());
        feed(
            &mut chat,
            "codex",
            item("item/completed", command("completed")),
        );
        assert_eq!(doing(&chat), None);
        let activity = &chat.sessions[0].transcript.activity;
        assert!(matches!(activity.last().unwrap().steps.last(),
            Some(Step::Command(c)) if c.command == "cargo test"));
        feed(
            &mut chat,
            "codex",
            item(
                "item/completed",
                json!({"type":"fileChange","id":"f","status":"completed","changes":[
                    {"path":"/p/a.rs","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-a\n+b\n"}]}),
            ),
        );
        let activity = &chat.sessions[0].transcript.activity;
        assert!(matches!(
            activity.last().unwrap().steps.last(),
            Some(Step::File(_))
        ));
    }

    #[test]
    fn a_codex_file_approval_names_the_files_its_change_touches() {
        let mut chat = Chat::default();
        chat.new_session(Provider::Codex, "/p".into());
        let item = |method: &str, status: &str| {
            json!({"method": method, "params": {"turnId": "t", "item": {
            "type": "fileChange", "id": "f", "status": status, "changes": [
                {"path": "/p/a.rs", "kind": {"type": "update", "move_path": null},
                 "diff": "@@ -1 +1 @@\n-a\n+b\n"},
                {"path": "/p/n.rs", "kind": {"type": "add"}, "diff": "+new\n"},
            ]}}})
        };
        let ask = |chat: &mut Chat| {
            let request = json!({"threadId": "th", "turnId": "t", "itemId": "f",
                "reason": "outside the workspace"});
            let context = chat.sessions[0].context.clone();
            let _ = chat.accept(ProviderEvent::ApprovalRequested {
                context,
                id: ApprovalId::allocate(),
                tool_name: "item/fileChange/requestApproval".into(),
                input: request.clone(),
                request,
            });
        };
        feed(&mut chat, "codex", item("item/started", "inProgress"));
        ask(&mut chat);
        // Codex's request names only the item; the files come from it, without the diff.
        let conversation = &chat.sessions[0];
        let detail = conversation.pending_details.values().next().unwrap();
        assert_eq!(
            detail["input"]["changes"],
            json!([
                {"path": "/p/a.rs", "kind": {"type": "update", "move_path": null}},
                {"path": "/p/n.rs", "kind": {"type": "add"}},
            ])
        );
        assert_eq!(detail["input"]["reason"], "outside the workspace");
        assert!(detail["request"]["changes"].is_null(), "as Codex sent it");
        assert!(conversation.approvals[0].1.contains("/p/n.rs"));
        // Done, the item is forgotten: a later request for it names nothing.
        feed(&mut chat, "codex", item("item/completed", "completed"));
        ask(&mut chat);
        let conversation = &chat.sessions[0];
        let (last, _) = conversation.approvals.last().unwrap();
        assert!(conversation.pending_details[last]["input"]["changes"].is_null());
    }

    #[test]
    fn live_steps_match_what_reading_the_saved_session_gives() {
        use crate::agent_history::{self, Origin};
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &Path, rows: &[serde_json::Value]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let lines: Vec<_> = rows.iter().map(|row| row.to_string()).collect();
            std::fs::write(path, lines.join("\n") + "\n").unwrap();
        };
        // Claude: the events carry `tool_use_result`, the file `toolUseResult`.
        let patch =
            json!([{"oldStart":1,"oldLines":1,"newStart":1,"newLines":1,"lines":["-a","+b"]}]);
        let calls = [
            ("e", "Edit", json!({"file_path":"/p/a.rs"})),
            ("b", "Bash", json!({"command":"cargo test"})),
        ];
        let edited = json!({"filePath":"/p/a.rs","structuredPatch":patch});
        let results = |key: &str| {
            [("e", "a0", edited.clone()), ("b", "r-e", json!({}))].map(|(id, parent, result)| {
                json!({"type":"user","uuid":format!("r-{id}"),"parentUuid":parent,"sessionId":"s",
                    "parent_tool_use_id":null,
                    "message":{"content":[{"type":"tool_result","tool_use_id":id,"content":"ok"}]},
                    key:result})
            })
        };
        let mut chat = Chat::default();
        chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        send_draft(&mut chat, "go", Vec::new());
        feed(&mut chat, "claude", claude_calls("a0", &calls));
        for row in results("tool_use_result") {
            feed(&mut chat, "claude", row);
        }
        let path = dir.path().join("projects/p/s.jsonl");
        let mut rows = vec![
            json!({"type":"user","uuid":"u0","parentUuid":null,"sessionId":"s","message":{"content":"go"}}),
            claude_calls("a0", &calls),
        ];
        rows[1]["parentUuid"] = json!("u0");
        rows.extend(results("toolUseResult"));
        write(&path, &rows);
        let session = Session {
            provider: Provider::Claude,
            id: "s".into(),
            title: String::new(),
            cwd: "/p".into(),
            source: None,
            source_raw: None,
            origin: Origin::File(path),
            updated: std::time::UNIX_EPOCH,
        };
        let saved = agent_history::read(Provider::Claude, &session).unwrap();
        assert!(!saved.activity.is_empty());
        assert_eq!(chat.sessions[0].transcript.activity, saved.activity);
        // Codex: app-server items against a rollout's `item_completed` rows.
        let mut chat = Chat::default();
        chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        send_draft(&mut chat, "go", Vec::new());
        let diff = "@@ -1 +1 @@\n-a\n+b\n";
        for item in [
            json!({"type":"fileChange","id":"f","status":"completed","changes":[
                {"path":"/p/a","kind":{"type":"update"},"diff":diff}]}),
            json!({"type":"commandExecution","id":"c","command":"ls","status":"completed"}),
        ] {
            feed(
                &mut chat,
                "codex",
                json!({"method":"item/completed","params":{"turnId":"t","item":item}}),
            );
        }
        let item = |item: serde_json::Value| json!({"type":"event_msg","payload":{"type":"item_completed","item":item}});
        write(
            &dir.path().join("sessions/rollout-id.jsonl"),
            &[
                json!({"type":"session_meta","payload":{"id":"id","source":"cli"}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"go"}}),
                item(
                    json!({"type":"FileChange","status":"completed","changes":{"/p/a":{"type":"update","unified_diff":diff}}}),
                ),
                item(json!({"type":"CommandExecution","status":"completed","command":"ls"})),
            ],
        );
        let listing = agent_history::list(Provider::Codex, dir.path()).unwrap();
        let saved = agent_history::read(Provider::Codex, &listing.sessions[0]).unwrap();
        assert!(!saved.activity.is_empty());
        assert_eq!(chat.sessions[0].transcript.activity, saved.activity);
    }

    /// Writes a fake `provider` CLI into `dir` (the Codex peer reads `mode` there).
    #[cfg(unix)]
    fn fake_cli(provider: Provider, dir: &std::path::Path, mode: &str) -> RuntimePaths {
        use std::os::unix::fs::PermissionsExt;
        let cli = dir.join("agent");
        let source = match provider {
            Provider::Antigravity => include_str!("adapters/antigravity/peer.py").into(),
            Provider::Codex => include_str!("../../codex-app-server/tests/peer.py").replacen(
                "import json, sys, os, subprocess, signal, time",
                "import json, sys, os, subprocess, signal, time\nif '--version' in sys.argv: print('codex-cli 1.0'); sys.exit(0)", 1)
                .replacen("assert v['params']['approvalPolicy']=='on-request'", "assert 'approvalPolicy' not in v['params']", 1)
                .replacen("assert v['params']['sandbox']=='read-only'", "assert 'sandbox' not in v['params']", 1)
                // Codex rejects resuming a thread another process writes to.
                .replacen("        assert ready\n", "        assert ready\n        if mode=='held' and not v['params'].get('ephemeral'):\n            send(dict(id=ident,error=dict(code=-32600,message='thread already has an active writer')))\n            continue\n", 1)
                // Progress follows a stop Codex was not ready for, on which the worker retries it.
                .replacen("message='no active turn to interrupt')))\n", "message='no active turn to interrupt')))\n            notice('item/agentMessage/delta',dict(threadId=thread,turnId='turn-'+str(turn),itemId='item-1',delta='still going'))\n", 1),
            Provider::Claude => r#"#!/usr/bin/python3
import sys, json
if '--version' in sys.argv:
    print('1.0 (Claude Code)'); sys.exit(0)
session = 'new-session'
if '--resume' in sys.argv:
    session = sys.argv[sys.argv.index('--resume') + 1]
if '--fork-session' in sys.argv:
    session = 'forked-thread'
# 'busy': a turn runs until it is interrupted. 'steer-cancel': so does the first; a
# message written while it runs waits, and the interrupt drops it unread.
mode = open('mode').read()
if mode == 'fork-at':
    assert sys.argv[sys.argv.index('--resume-session-at') + 1] == 'turn-2'
# As Claude Code does, a result lists the user messages it settled.
uuid = None
steered = []
def result():
    print(json.dumps({'type':'result','subtype':'success','is_error':False,'result':'hello','user_message_uuids':[uuid]}), flush=True)
# 'plan': each prompt asks to carry out a plan; what comes back is logged in order.
def log(entry):
    open('order', 'a').write(entry + '\n')
asked = 0
for line in sys.stdin:
    v = json.loads(line)
    if v.get('type') == 'control_request':
        if mode == 'steer-cancel' and v['request'].get('subtype') == 'interrupt':
            assert v['request'].get('cancel_queued') is True
            for queued in steered:
                print(json.dumps({'type':'command_lifecycle','command_uuid':queued,'state':'cancelled'}), flush=True)
        print(json.dumps({'type':'control_response','response':{'subtype':'success','request_id':v['request_id'],'response':{}}}), flush=True)
        if mode in ('busy', 'steer-cancel') and v['request'].get('subtype') == 'interrupt':
            # As Claude Code reports a stopped turn.
            print(json.dumps({'type':'result','subtype':'error_during_execution','is_error':True,'terminal_reason':'aborted_streaming','errors':[],'user_message_uuids':[uuid]}), flush=True)
        if v['request'].get('subtype') == 'set_permission_mode':
            log('mode:' + v['request']['mode'])
            print(json.dumps({'type':'system','subtype':'status','status':None,'permissionMode':v['request']['mode']}), flush=True)
            result()
    elif v.get('type') == 'control_response':
        answer = v['response']['response']
        log('approval:' + answer['behavior'])
        if answer['behavior'] == 'deny':
            log('message:' + answer['message'])
            result()
    elif v.get('type') == 'user':
        if mode == 'steer-cancel' and uuid is not None:
            steered.append(v['uuid'])
            print(json.dumps({'type':'command_lifecycle','command_uuid':v['uuid'],'state':'queued'}), flush=True)
            continue
        uuid = v['uuid']
        init = {'type':'system','subtype':'init','session_id':session}
        if mode == 'plan':
            init['permissionMode'] = 'plan'
        print(json.dumps(init), flush=True)
        if mode == 'plan':
            asked += 1
            print(json.dumps({'type':'control_request','request_id':'plan-%d' % asked,'request':{'subtype':'can_use_tool','tool_name':'ExitPlanMode','tool_use_id':'t','input':{'plan':'# Plan\n- one step','planFilePath':'/plans/p.md'}}}), flush=True)
            continue
        print(json.dumps({'type':'assistant','message':{'id':'answer','content':[{'type':'text','text':'hello'}]}}), flush=True)
        if mode not in ('busy', 'steer-cancel'):
            result()
"#.into(),
        };
        std::fs::write(&cli, source).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("mode"), mode).unwrap();
        let mut paths = RuntimePaths::default();
        paths.set(provider, Some(cli));
        paths
    }

    #[cfg(unix)]
    #[test]
    fn worker_roundtrips_two_turns_for_all_adapters_and_closes_on_drop() {
        use std::time::Duration;
        for provider in [Provider::Codex, Provider::Claude, Provider::Antigravity] {
            let dir = tempfile::tempdir().unwrap();
            let paths = fake_cli(provider, dir.path(), "normal");
            let mut chat = Chat::default();
            let conv = chat.new_session(provider, dir.path().to_string_lossy().into_owned());
            // The user stays in it, so the process lasts between the turns.
            chat.hold(Some(conv));
            chat.send(
                conv,
                words("hello"),
                paths.clone(),
                RuntimePaths::default(),
                dir.path().into(),
            );
            let job = chat.take_jobs().remove(0);
            let (tx, rx) = std::sync::mpsc::channel();
            let worker = job.spawn(move |event| {
                tx.send(event).unwrap();
            });
            for turn in 0..2 {
                if turn == 1 {
                    chat.send(
                        conv,
                        words("follow up"),
                        paths.clone(),
                        RuntimePaths::default(),
                        dir.path().into(),
                    );
                    assert!(
                        !chat.has_pending_jobs(),
                        "follow-up must reuse the running adapter"
                    );
                }
                while chat.get(conv).unwrap().busy {
                    let event = rx
                        .recv_timeout(Duration::from_secs(10))
                        .expect("worker reply");
                    assert!(
                        !matches!(
                            event,
                            Update::Event(
                                ProviderEvent::Failure { .. } | ProviderEvent::ProcessExited { .. }
                            ) | Update::Rejected { .. }
                        ),
                        "{event:?}"
                    );
                    chat.update(event);
                }
                if turn == 0 {
                    let large_prompt = "x".repeat(2 * 1024 * 1024);
                    chat.send(
                        conv,
                        words(&large_prompt),
                        paths.clone(),
                        RuntimePaths::default(),
                        dir.path().into(),
                    );
                    while chat.get(conv).unwrap().busy {
                        chat.update(rx.recv_timeout(Duration::from_secs(10)).unwrap());
                    }
                    assert!(!chat.get(conv).unwrap().closed);
                    assert!(chat.get(conv).unwrap().error.is_none());
                }
                assert_eq!(
                    chat.get(conv).unwrap().transcript.messages.len(),
                    (turn + 2) * 2
                );
                assert_eq!(
                    chat.get(conv)
                        .unwrap()
                        .transcript
                        .messages
                        .last()
                        .unwrap()
                        .text,
                    "hello"
                );
            }
            // Shutdown must close the owned process even while UI senders remain alive.
            drop(worker);
            if provider != Provider::Claude {
                let pid: i32 = std::fs::read_to_string(dir.path().join("pid"))
                    .unwrap()
                    .parse()
                    .unwrap();
                // SAFETY: signal 0 only checks whether the fake process still exists.
                assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
            }
            drop(chat);
        }
    }

    #[test]
    fn antigravity_plan_and_file_activity_follow_partial_updates() {
        use crate::agent_history::{
            activity::{Doing, Step},
            plan::Status,
        };
        use serde_json::json;
        let mut chat = Chat::default();
        let id = chat.new_session(Provider::Antigravity, "/project".into());
        let conv = chat.get_mut(id).unwrap();
        conv.acp_update(&json!({"sessionUpdate":"plan","entries":[{"content":"Edit file","status":"in_progress"}]}));
        assert_eq!(
            conv.transcript.plan.steps.first().map(|s| s.status),
            Some(Status::InProgress)
        );
        conv.acp_update(&json!({"sessionUpdate":"tool_call","toolCallId":"a","kind":"edit","locations":[{"path":"/project/a"}],"content":[{"type":"diff","path":"/project/a","oldText":"same\nold\n","newText":"same\nnew\n"}]}));
        assert!(
            matches!(conv.transcript.inflight.latest(),Some((Doing::Editing(p), _)) if p == "/project/a")
        );
        conv.acp_update(
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed"}),
        );
        assert!(
            matches!(&conv.transcript.activity[0].steps[..], [Step::File(f)] if f.added == 1 && f.removed == 1)
        );
        assert!(conv.transcript.inflight.latest().is_none());
    }

    #[test]
    fn antigravity_keeps_attachments_between_text_chunks_and_reports_only_known_turn_usage() {
        use serde_json::json;
        let mut chat = Chat::default();
        let id = chat.new_session(Provider::Antigravity, "/project".into());
        let conv = chat.get_mut(id).unwrap();
        conv.prompt(words("Show me"));
        conv.acp_update(&json!({"sessionUpdate":"usage_update","used":40,"size":200}));
        assert_eq!(conv.transcript.context_window.unwrap().percent(), 20.);
        for content in [
            json!({"type":"text","text":"before"}),
            json!({"type":"image","data":"YWJj"}),
            json!({"type":"text","text":" after"}),
        ] {
            conv.acp_update(&json!({"sessionUpdate":"agent_message_chunk","messageId":"first","content":content}));
        }
        conv.acp_update(&json!({"sessionUpdate":"agent_message_chunk","messageId":"second","content":{"type":"text","text":"another message"}}));
        assert_eq!(conv.transcript.messages[1].text, "before after");
        assert_eq!(conv.transcript.messages[1].images.len(), 1);
        assert_eq!(conv.transcript.messages[2].text, "another message");
        let turn = acp::turn(&json!({"stopReason":"end_turn"}), 3, conv.running_since).unwrap();
        assert_eq!(turn.after, 3);
        assert!(turn.duration_ms.is_some());
        assert!(turn.tokens.is_none());
        let counts = acp::turn(&json!({"usage":{"inputTokens":80,"outputTokens":20,"cachedReadTokens":40,"thoughtTokens":5}}), 3, None).unwrap().tokens.unwrap();
        assert_eq!(
            (counts.total(), counts.cache_read, counts.reasoning),
            (100, 40, 5)
        );
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_read_failure_ends_running_turn() {
        let dir = tempfile::tempdir().unwrap();
        let provider = Provider::Antigravity;
        let paths = fake_cli(provider, dir.path(), "normal");
        let mut chat = Chat::default();
        let conv = chat.new_session(provider, dir.path().display().to_string());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("broken"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = chat
            .take_jobs()
            .remove(0)
            .spawn(move |update| tx.send(update).unwrap());
        loop {
            let update = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            let closed = matches!(update, Update::Closed { .. });
            chat.update(update);
            if closed {
                break;
            }
        }
        let conversation = chat.get(conv).unwrap();
        assert!(!conversation.busy);
        assert!(
            matches!(&conversation.error, Some(ChatError::Agent(error)) if error.contains("Invalid Antigravity ACP JSON"))
        );
        drop(worker);
    }

    #[cfg(unix)]
    #[test]
    fn codex_deny_cancels_when_decline_is_not_offered() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        // The peer offers only accept/cancel and asserts that it receives cancel.
        let paths = fake_cli(Provider::Codex, dir.path(), "accept-cancel");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("run it"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        let (tx, rx) = std::sync::mpsc::channel();
        let _worker = job.spawn(move |update| {
            let _ = tx.send(update);
        });
        while chat.get(conv).unwrap().approvals.is_empty() {
            chat.update(rx.recv_timeout(Duration::from_secs(10)).expect("approval"));
        }
        let id = chat.get(conv).unwrap().approvals[0].0.clone();
        assert!(
            chat.get_mut(conv)
                .unwrap()
                .command(Command::Approval(id, false))
        );
        while chat.get(conv).unwrap().busy {
            let update = rx.recv_timeout(Duration::from_secs(10)).expect("turn end");
            assert!(
                !matches!(
                    update,
                    Update::Rejected { .. }
                        | Update::Event(
                            ProviderEvent::Failure { .. } | ProviderEvent::ProcessExited { .. }
                        )
                ),
                "{update:?}"
            );
            chat.update(update);
        }
        let chat = chat.get(conv).unwrap();
        assert!(chat.approvals.is_empty() && chat.error.is_none() && !chat.closed);
    }

    #[cfg(unix)]
    #[test]
    fn busy_private_app_server_refuses_the_prompt() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        // The turn waits on an approval: the private app-server runs it until answered.
        let paths = fake_cli(Provider::Codex, dir.path(), "approval");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("run it"),
            paths.clone(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        while chat.get(conv).unwrap().approvals.is_empty() {
            chat.update(
                job.rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("approval"),
            );
        }
        // Should the conversation send while the private app-server still counts a turn
        // (made to here), no other client started that turn and no turn the conversation
        // hears of would end it: the prompt is refused rather than wait.
        chat.get_mut(conv).unwrap().busy = false;
        let soon = words("too soon");
        chat.send(
            conv,
            soon,
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let update = job
            .rx
            .recv_timeout(Duration::from_secs(10))
            .expect("refusal");
        assert!(
            matches!(&update, Update::Rejected { input: Some(input), .. } if input.text == "too soon"),
            "{update:?}"
        );
        chat.update(update);
        let refused = chat.get(conv).unwrap();
        assert_eq!(
            refused.error,
            Some(ChatError::Agent("a turn is already active".into()))
        );
        assert!(refused.queue.is_empty());
        assert_eq!(texts(refused), ["run it"]);
    }

    #[cfg(unix)]
    #[test]
    fn worker_resumes_and_forks_with_the_native_id() {
        use std::time::Duration;
        for provider in [Provider::Codex, Provider::Claude] {
            for (mode, bound) in [
                ("resume", "saved-thread"),
                ("fork", "forked-thread"),
                ("fork-at", "forked-thread"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let paths = fake_cli(provider, dir.path(), mode);
                let mut chat = Chat::default();
                let session = saved("saved-thread", "Saved", dir.path());
                let saved_turn = Transcript {
                    messages: vec![
                        Message {
                            anchor: Some("turn-2".into()),
                            ..Message::new(Role::Assistant, "earlier".into())
                        }
                        .into(),
                    ],
                    ..Transcript::default()
                };
                let mut index = chat.open_history(provider, &session, saved_turn);
                match mode {
                    "fork" => index = chat.fork(index.0),
                    "fork-at" => index = chat.fork_through(index.0, "turn-2").unwrap(),
                    _ => {}
                }
                chat.send(
                    index,
                    words("hello"),
                    paths,
                    RuntimePaths::default(),
                    dir.path().into(),
                );
                let job = chat.take_jobs().remove(0);
                let (tx, rx) = std::sync::mpsc::channel();
                let worker = job.spawn(move |update| {
                    let _ = tx.send(update);
                });
                while chat.sessions[index.0].busy {
                    let update = rx.recv_timeout(Duration::from_secs(10)).expect("reply");
                    assert!(
                        !matches!(
                            update,
                            Update::Rejected { .. }
                                | Update::Event(
                                    ProviderEvent::Failure { .. }
                                        | ProviderEvent::ProcessExited { .. }
                                )
                        ),
                        "{provider:?} {mode}: {update:?}"
                    );
                    chat.update(update);
                }
                assert_eq!(
                    chat.sessions[index.0].native_id.as_deref(),
                    Some(bound),
                    "{provider:?} {mode}"
                );
                assert_eq!(chat.sessions[index.0].transcript.messages.len(), 3);
                drop(worker);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_cold_resume_with_unconfirmed_permissions_returns_the_unsent_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Codex, dir.path(), "resume-wrong-permissions");
        let mut chat = Chat::default();
        let index = chat.open_history(
            Provider::Codex,
            &saved("saved-thread", "Saved", dir.path()),
            earlier_turn(),
        );
        chat.send(
            index,
            words("keep this prompt"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        until_closed(&mut chat, &job.rx);
        let conversation = chat.get(index).unwrap();
        assert_eq!(
            conversation
                .unsent
                .as_ref()
                .map(|prompt| prompt.text.as_str()),
            Some("keep this prompt")
        );
        assert!(conversation.error.is_some() && !conversation.busy);
        assert!(
            !texts(conversation)
                .iter()
                .any(|text| text == "keep this prompt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn worker_closes_after_a_mid_turn_failure_before_another_starts() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        // The peer answers the turn with a malformed frame: a protocol fault mid-turn.
        let paths = fake_cli(Provider::Codex, dir.path(), "malformed");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        // Held, the failure ends the process rather than a release.
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("hello"),
            paths.clone(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = chat.take_jobs().remove(0).spawn(move |update| {
            let _ = tx.send(update);
        });
        let mut updates = Vec::new();
        let mut waited = false;
        loop {
            let update = rx.recv_timeout(Duration::from_secs(10)).expect("update");
            let closed = matches!(update, Update::Closed { .. });
            if !closed {
                updates.push(format!("{update:?}"));
            }
            chat.update(update);
            if closed {
                break;
            }
            if chat.get(conv).unwrap().closing() {
                // Ended but not closed yet: a send must wait instead of starting another.
                chat.send(
                    conv,
                    words("again"),
                    paths.clone(),
                    RuntimePaths::default(),
                    dir.path().into(),
                );
                assert!(!chat.has_pending_jobs());
                waited = true;
            }
        }
        assert!(waited, "Closed arrives after the Failure: {updates:?}");
        assert!(updates.iter().any(|u| u.contains("Failure")), "{updates:?}");
        drop(worker);
        let chat_now = chat.get(conv).unwrap();
        assert!(!chat_now.closing() && chat_now.closed);
        assert_eq!(chat_now.native_id.as_deref(), Some("thread-1"));
        let again = words("again");
        chat.send(
            conv,
            again,
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Resume("thread-1".into()));
    }

    /// A started job: what it was told, its worker and its updates.
    #[cfg(unix)]
    struct Spawned {
        start: Start,
        hold: bool,
        context: AttemptContext,
        _worker: Worker,
        rx: std::sync::mpsc::Receiver<Update>,
    }

    /// Starts the one queued job with a short release delay.
    #[cfg(unix)]
    fn spawn_job(chat: &mut Chat, release_after: std::time::Duration) -> Spawned {
        let mut jobs = chat.take_jobs();
        assert_eq!(jobs.len(), 1, "one worker per send");
        let mut job = jobs.remove(0);
        job.release_after = release_after;
        let (start, hold, context) = (job.start.clone(), job.hold, job.context.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = job.spawn(move |update| {
            let _ = tx.send(update);
        });
        Spawned {
            start,
            hold,
            context,
            _worker: worker,
            rx,
        }
    }

    /// Applies updates until the conversation is no longer busy; none may be a failure.
    #[cfg(unix)]
    fn finish_turn(chat: &mut Chat, index: usize, rx: &std::sync::mpsc::Receiver<Update>) {
        while chat.sessions[index].busy {
            let update = rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("turn update");
            assert!(
                !matches!(
                    update,
                    Update::Released { .. }
                        | Update::Rejected { .. }
                        | Update::Event(
                            ProviderEvent::Failure { .. } | ProviderEvent::ProcessExited { .. }
                        )
                ),
                "{update:?}"
            );
            chat.update(update);
        }
    }

    #[cfg(unix)]
    #[test]
    fn idle_unheld_conversation_is_released_and_resumes_later() {
        use std::time::Duration;
        for (provider, native) in [
            (Provider::Codex, "thread-1"),
            (Provider::Claude, "new-session"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let paths = fake_cli(provider, dir.path(), "normal");
            let mut chat = Chat::default();
            let conv = chat.new_session(provider, dir.path().to_string_lossy().into_owned());
            // The chat window shows the conversation.
            chat.hold(Some(conv));
            chat.send(
                conv,
                words("hello"),
                paths.clone(),
                RuntimePaths::default(),
                dir.path().into(),
            );
            let job = spawn_job(&mut chat, Duration::from_millis(50));
            assert!(job.hold, "{provider:?}: the shown conversation starts held");
            finish_turn(&mut chat, 0, &job.rx);
            let pid = std::fs::read_to_string(dir.path().join("pid")).ok();

            // Leaving it lets the idle process go after the delay.
            chat.hold(None);
            let mut updates = Vec::new();
            loop {
                let update = job
                    .rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("release");
                let closed = matches!(update, Update::Closed { .. });
                updates.push(format!("{update:?}"));
                chat.update(update);
                if closed {
                    break;
                }
            }
            assert_eq!(updates.len(), 2, "{provider:?}: {updates:?}");
            assert!(updates[0].starts_with("Released"), "{updates:?}");
            drop(job);
            let released = &chat.sessions[0];
            assert!(released.closed && !released.closing() && !released.busy);
            assert_eq!(released.error, None, "a release is not an error");
            assert_eq!(released.native_id.as_deref(), Some(native));
            assert_eq!(released.transcript.messages.len(), 2);
            if let Some(pid) = pid {
                // SAFETY: signal 0 only checks whether the fake process still exists.
                assert_eq!(unsafe { libc::kill(pid.parse().unwrap(), 0) }, -1);
            }

            // Coming back and sending resumes the same native session in a new process.
            chat.hold(Some(conv));
            chat.send(
                conv,
                words("again"),
                paths,
                RuntimePaths::default(),
                dir.path().into(),
            );
            let job = spawn_job(&mut chat, Duration::from_millis(50));
            assert_eq!(job.start, Start::Resume(native.into()), "{provider:?}");
            assert_eq!(job.context.attempt, 2);
            assert!(job.hold);
            finish_turn(&mut chat, 0, &job.rx);
            let resumed = &chat.sessions[0];
            assert_eq!(resumed.transcript.messages.len(), 4, "{provider:?}");
            assert_eq!(resumed.transcript.messages[3].text, "hello");
            drop(job);
        }
    }

    /// Claude Code's registration of session `id` by process `pid`.
    #[cfg(unix)]
    fn registered(id: &str, pid: u32) -> crate::live::ClaudeLive {
        crate::live::ClaudeLive {
            pid,
            session_id: id.into(),
            cwd: String::new(),
            busy: false,
            ..Default::default()
        }
    }

    /// Applies updates until the worker has closed; returns what they were.
    #[cfg(unix)]
    fn until_closed(chat: &mut Chat, rx: &std::sync::mpsc::Receiver<Update>) -> Vec<String> {
        let mut updates = Vec::new();
        loop {
            let update = rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("worker update");
            let closed = matches!(update, Update::Closed { .. });
            updates.push(format!("{update:?}"));
            chat.update(update);
            if closed {
                return updates;
            }
        }
    }

    #[test]
    fn conversation_opened_elsewhere_takes_no_more_messages() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.send(
            conv,
            words("hello"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert_eq!(chat.take_jobs().len(), 1);
        let conversation = chat.get_mut(conv).unwrap();
        conversation.busy = false;
        conversation.elsewhere = true;
        chat.send(
            conv,
            words("more"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert_eq!(chat.get(conv).unwrap().transcript.messages.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn conversation_opened_elsewhere_lets_its_idle_process_go() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Claude, dir.path(), "normal");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("hello"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        finish_turn(&mut chat, 0, &job.rx);
        let pid = chat.sessions[0].pid().expect("the worker names its CLI");
        // Its own registration is not another process; the user is in it, so it stays.
        assert!(!chat.yield_to(&[registered("new-session", pid)]));
        assert!(job.rx.recv_timeout(Duration::from_millis(200)).is_err());

        // A terminal resumes the session: the idle process goes though the user is in it.
        let terminal = [
            registered("new-session", pid),
            registered("new-session", pid + 1),
        ];
        assert!(chat.yield_to(&terminal));
        assert!(chat.sessions[0].elsewhere);
        assert!(!chat.yield_to(&terminal), "asked once");
        let updates = until_closed(&mut chat, &job.rx);
        assert!(updates[0].starts_with("Released"), "{updates:?}");
        let ended = &chat.sessions[0];
        assert!(ended.ended() && !ended.elsewhere && ended.error.is_none());
        assert_eq!(ended.pid(), None);
    }

    #[cfg(unix)]
    #[test]
    fn conversation_opened_elsewhere_mid_turn_keeps_its_process_until_the_turn_ends() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        // 'busy': the turn runs until it is interrupted.
        let paths = fake_cli(Provider::Claude, dir.path(), "busy");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("hello"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        // Running: the CLI is named and the session bound, the reply under way.
        while chat.sessions[0].native_id.is_none() || chat.sessions[0].pid().is_none() {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("turn update");
            chat.update(update);
        }
        let pid = chat.sessions[0].pid().unwrap();
        assert!(chat.yield_to(&[registered("new-session", pid + 1)]));
        // The reply may still come in; the process does not go.
        while let Ok(update) = job.rx.recv_timeout(Duration::from_millis(200)) {
            assert!(
                !matches!(update, Update::Released { .. } | Update::Closed { .. }),
                "the running turn keeps its process: {update:?}"
            );
            chat.update(update);
        }
        assert!(chat.sessions[0].busy);
        assert!(chat.sessions[0].command(Command::Interrupt));
        let updates = until_closed(&mut chat, &job.rx);
        let released = updates.iter().position(|u| u.starts_with("Released"));
        let result = updates.iter().position(|u| u.contains("TurnResult"));
        assert!(result < released && result.is_some(), "{updates:?}");
        assert!(chat.sessions[0].ended());
    }

    #[cfg(unix)]
    #[test]
    fn held_or_busy_conversation_is_not_released() {
        use std::time::Duration;
        let timeout = Duration::from_millis(40);
        // Held: an idle conversation the user is in keeps its process.
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Codex, dir.path(), "normal");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("hello"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, timeout);
        finish_turn(&mut chat, 0, &job.rx);
        assert!(
            job.rx.recv_timeout(timeout * 3).is_err(),
            "no update while held"
        );
        // Switching to another conversation is leaving this one.
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        let update = job
            .rx
            .recv_timeout(Duration::from_secs(10))
            .expect("released");
        assert!(matches!(update, Update::Released { .. }), "{update:?}");
        drop(job);

        // Busy: a running turn keeps the process of a conversation not shown.
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Claude, dir.path(), "busy");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("think"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, timeout);
        assert!(!job.hold, "the chat window is closed");
        while chat.sessions[0].transcript.messages.len() < 2 {
            chat.update(job.rx.recv_timeout(Duration::from_secs(10)).expect("reply"));
        }
        assert!(
            job.rx.recv_timeout(timeout * 3).is_err(),
            "no update while the turn runs"
        );
        assert!(chat.sessions[0].busy);
        // Once the turn ends, the idle process goes.
        assert!(chat.sessions[0].command(Command::Interrupt));
        loop {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("release");
            let released = matches!(update, Update::Released { .. });
            chat.update(update);
            if released {
                break;
            }
        }
        assert!(!chat.sessions[0].busy && chat.sessions[0].error.is_none());
        drop(job);

        // Pending: a turn waiting for an approval keeps the process of a conversation not shown.
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Codex, dir.path(), "accept-cancel");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("run it"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, timeout);
        assert!(!job.hold, "the chat window is closed");
        while chat.sessions[0].approvals.is_empty() {
            chat.update(
                job.rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("approval"),
            );
        }
        let waited = std::time::Instant::now();
        while waited.elapsed() < timeout * 3 {
            if let Ok(update) = job.rx.recv_timeout(timeout) {
                assert!(!matches!(update, Update::Released { .. }), "{update:?}");
                chat.update(update);
            }
        }
        assert!(chat.sessions[0].busy && !chat.sessions[0].approvals.is_empty());
        // Once the approval is answered and the turn ends, the idle process goes.
        let id = chat.sessions[0].approvals[0].0.clone();
        assert!(chat.sessions[0].command(Command::Approval(id, false)));
        loop {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("release");
            let released = matches!(update, Update::Released { .. });
            chat.update(update);
            if released {
                break;
            }
        }
        assert!(!chat.sessions[0].busy && chat.sessions[0].error.is_none());
        drop(job);
    }

    #[cfg(unix)]
    #[test]
    fn claude_takes_a_steered_message_and_a_stop_withdraws_it_unread() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Claude, dir.path(), "steer-cancel");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("hello"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        // The reply is under way: the turn runs.
        while chat.sessions[0].transcript.messages.len() < 2 {
            chat.update(job.rx.recv_timeout(Duration::from_secs(10)).expect("reply"));
        }
        let prompt = Prompt {
            text: "never mind".into(),
            images: Vec::new(),
        };
        let steer = Command::Steer {
            id: "desktop:1".into(),
            prompt,
        };
        assert!(chat.sessions[0].command(steer));
        let answer = loop {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("steered");
            if !matches!(update, Update::Event(ProviderEvent::Message { .. })) {
                break update;
            }
            chat.update(update);
        };
        assert!(
            matches!(&answer, Update::Steered { id, .. } if id == "desktop:1"),
            "{answer:?}"
        );
        chat.update(answer);
        assert!(chat.sessions[0].command(Command::Interrupt));
        let mut updates = Vec::new();
        while chat.sessions[0].busy {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("turn end");
            updates.push(update.clone());
            chat.update(update);
        }
        let withdrawn = updates
            .iter()
            .position(|u| matches!(u, Update::SteerWithdrawn { id, .. } if id == "desktop:1"));
        let ended = updates
            .iter()
            .position(|u| matches!(u, Update::Event(ProviderEvent::TurnResult { .. })));
        assert!(withdrawn.is_some() && withdrawn < ended, "{updates:?}");
        // The worker tells the withdrawal by the steer's id; the CLI's uuid stays with it.
        assert!(
            !updates.iter().any(|u| matches!(
                u,
                Update::Event(ProviderEvent::InputWithdrawn { .. })
                    | Update::Rejected { .. }
                    | Update::SteerRefused { .. }
            )),
            "{updates:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn claude_refuses_a_steer_once_its_turn_has_ended() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Claude, dir.path(), "normal");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("hello"),
            paths.clone(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        finish_turn(&mut chat, 0, &job.rx);
        // Steered as the turn ended, before the conversation heard of it.
        let prompt = Prompt {
            text: "too late".into(),
            images: Vec::new(),
        };
        let steer = Command::Steer {
            id: "desktop:1".into(),
            prompt,
        };
        assert!(chat.sessions[0].command(steer));
        let answer = loop {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("answer");
            if matches!(update, Update::Steered { .. } | Update::SteerRefused { .. }) {
                break update;
            }
            chat.update(update);
        };
        assert!(
            matches!(&answer, Update::SteerRefused { id, ended: true, .. } if id == "desktop:1"),
            "{answer:?}"
        );
        // Nothing was written, so no turn runs for it: the next send goes as usual.
        chat.send(
            conv,
            words("again"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        finish_turn(&mut chat, 0, &job.rx);
        assert!(chat.sessions[0].error.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_steer_waiting_on_a_stop_is_withdrawn_once_the_stop_goes_through() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        // Codex is not ready for the first stop; the worker retries it as progress comes in.
        let paths = fake_cli(Provider::Codex, dir.path(), "interrupt-starting");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        chat.send(
            conv,
            words("run it"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        assert!(chat.sessions[0].command(Command::Interrupt));
        let prompt = Prompt {
            text: "also this".into(),
            images: Vec::new(),
        };
        let steer = Command::Steer {
            id: "desktop:1".into(),
            prompt,
        };
        assert!(chat.sessions[0].command(steer));
        let mut updates = Vec::new();
        while chat.sessions[0].busy {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("turn end");
            updates.push(update.clone());
            chat.update(update);
        }
        // Stopped: the steer neither went into the stopped turn nor comes back to run after it.
        let withdrawn = updates
            .iter()
            .position(|u| matches!(u, Update::SteerWithdrawn { id, .. } if id == "desktop:1"));
        let ended = updates
            .iter()
            .position(|u| matches!(u, Update::Event(ProviderEvent::TurnResult { .. })));
        assert!(withdrawn.is_some() && withdrawn < ended, "{updates:?}");
        assert!(
            !updates.iter().any(|u| matches!(
                u,
                Update::Steered { .. } | Update::SteerRefused { .. } | Update::Rejected { .. }
            )),
            "{updates:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn codex_takes_a_steered_message_while_its_turn_runs_and_refuses_it_once_ended() {
        use std::time::Duration;
        // 'approval': the turn runs, waiting on an approval. 'steer-race': it ends as the
        // steer comes in, which Codex answers with no active turn.
        for (mode, ended) in [("approval", false), ("steer-race", true)] {
            let dir = tempfile::tempdir().unwrap();
            let paths = fake_cli(Provider::Codex, dir.path(), mode);
            let mut chat = Chat::default();
            let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
            chat.hold(Some(conv));
            chat.send(
                conv,
                words("run it"),
                paths,
                RuntimePaths::default(),
                dir.path().into(),
            );
            let job = spawn_job(&mut chat, RELEASE_AFTER);
            // The worker takes it once the send has started the turn.
            let prompt = Prompt {
                text: "also this".into(),
                images: Vec::new(),
            };
            let steer = Command::Steer {
                id: "desktop:1".into(),
                prompt,
            };
            assert!(chat.sessions[0].command(steer));
            let answer = loop {
                let update = job
                    .rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("answer");
                if matches!(
                    update,
                    Update::Steered { .. } | Update::SteerRefused { .. } | Update::Rejected { .. }
                ) {
                    break update;
                }
                chat.update(update);
            };
            if ended {
                assert!(
                    matches!(&answer, Update::SteerRefused { id, ended: true, .. } if id == "desktop:1"),
                    "{mode}: {answer:?}"
                );
            } else {
                assert!(
                    matches!(&answer, Update::Steered { id, .. } if id == "desktop:1"),
                    "{mode}: {answer:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn send_during_release_is_not_lost() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Codex, dir.path(), "normal");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.send(
            conv,
            words("hello"),
            paths.clone(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        let job = spawn_job(&mut chat, Duration::from_millis(30));
        finish_turn(&mut chat, 0, &job.rx);
        let count = |chat: &Chat, text: &str| {
            chat.sessions[0]
                .transcript
                .messages
                .iter()
                .filter(|message| message.text == text)
                .count()
        };

        // The worker has released its process, but the UI has not seen it yet.
        let released = job
            .rx
            .recv_timeout(Duration::from_secs(10))
            .expect("released");
        assert!(matches!(released, Update::Released { .. }), "{released:?}");
        chat.send(
            conv,
            words("late"),
            paths.clone(),
            RuntimePaths::default(),
            dir.path().into(),
        );
        assert!(
            !chat.has_pending_jobs(),
            "sent to the worker it still knows"
        );
        assert!(chat.sessions[0].busy);
        chat.update(released);
        loop {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("closed");
            let closed = matches!(update, Update::Closed { .. });
            chat.update(update);
            if closed {
                break;
            }
        }
        let waiting = &chat.sessions[0];
        assert!(waiting.busy && waiting.error.is_none());
        // No second click: the returned prompt goes to a resumed process.
        let job = spawn_job(&mut chat, Duration::from_millis(30));
        assert_eq!(job.start, Start::Resume("thread-1".into()));
        finish_turn(&mut chat, 0, &job.rx);
        assert_eq!(count(&chat, "late"), 1);
        assert_eq!(chat.sessions[0].transcript.messages.len(), 4);
        assert_eq!(chat.sessions[0].transcript.messages[3].text, "hello");

        // The UI has seen the release while the process is still closing: sending waits.
        let released = job
            .rx
            .recv_timeout(Duration::from_secs(10))
            .expect("released");
        assert!(matches!(released, Update::Released { .. }), "{released:?}");
        chat.update(released);
        assert!(
            !chat.sessions[0].closing(),
            "a released conversation takes input"
        );
        chat.send(
            conv,
            words("later"),
            paths,
            RuntimePaths::default(),
            dir.path().into(),
        );
        assert!(
            !chat.has_pending_jobs(),
            "never two processes for one session"
        );
        assert!(chat.sessions[0].busy);
        assert_eq!(count(&chat, "later"), 1);
        let closed = job
            .rx
            .recv_timeout(Duration::from_secs(10))
            .expect("closed");
        assert!(matches!(closed, Update::Closed { .. }), "{closed:?}");
        chat.update(closed);
        let job = spawn_job(&mut chat, Duration::from_secs(60));
        assert_eq!(job.start, Start::Resume("thread-1".into()));
        assert_eq!(job.context.attempt, 3);
        finish_turn(&mut chat, 0, &job.rx);
        assert_eq!(count(&chat, "later"), 1);
        assert_eq!(chat.sessions[0].transcript.messages.len(), 6);
        assert_eq!(chat.sessions[0].error, None);
    }

    #[test]
    fn release_holds_follow_the_shown_conversation() {
        let mut chat = Chat::default();
        let first = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let second = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let mut receivers = Vec::new();
        for chat in &mut chat.sessions {
            let (tx, rx) = mpsc::channel(16);
            chat.commands = Some(tx);
            receivers.push(rx);
        }
        let mut holds = |chat: &mut Chat, viewing: Option<ConversationId>| {
            chat.hold(viewing);
            receivers
                .iter_mut()
                .map(|rx| {
                    std::iter::from_fn(|| rx.try_recv().ok())
                        .map(|command| match command {
                            Command::Hold(hold) => hold,
                            other => panic!("{other:?}"),
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        const NONE: Vec<bool> = Vec::new();
        // The second conversation is selected; nothing is shown while the window is closed.
        assert_eq!(holds(&mut chat, None), [NONE, NONE]);
        assert_eq!(holds(&mut chat, Some(second)), [NONE, vec![true]]);
        assert_eq!(holds(&mut chat, Some(second)), [NONE, NONE], "no repeats");
        assert_eq!(holds(&mut chat, Some(first)), [vec![true], vec![false]]);
        assert_eq!(holds(&mut chat, None), [vec![false], NONE]);
        assert_eq!(holds(&mut chat, Some(second)), [NONE, vec![true]]);
        assert_eq!(holds(&mut chat, None), [NONE, vec![false]]);
    }

    #[cfg(unix)]
    #[test]
    fn worker_turns_a_held_session_into_a_fork_offer() {
        use std::time::Duration;
        for provider in [Provider::Codex, Provider::Claude] {
            let dir = tempfile::tempdir().unwrap();
            let paths = fake_cli(provider, dir.path(), "held");
            // Hold the session the way each Agent does.
            let lock = match provider {
                Provider::Antigravity => {
                    unreachable!("this test covers providers with writer locks")
                }
                Provider::Codex => {
                    let locks = dir.path().join("thread-writer-locks");
                    std::fs::create_dir(&locks).unwrap();
                    let lock = std::fs::File::create(locks.join("saved-thread.lock")).unwrap();
                    lock.lock().unwrap();
                    Some(lock)
                }
                Provider::Claude => {
                    let sessions = dir.path().join("sessions");
                    std::fs::create_dir(&sessions).unwrap();
                    let pid = std::process::id();
                    std::fs::write(
                        sessions.join(format!("{pid}.json")),
                        json!({"pid": pid, "sessionId": "saved-thread"}).to_string(),
                    )
                    .unwrap();
                    None
                }
            };
            let mut chat = Chat::default();
            let session = saved("saved-thread", "Saved", dir.path());
            let index = chat.open_history(provider, &session, earlier_turn());
            let send = |chat: &mut Chat| {
                chat.send(
                    index,
                    words("hello"),
                    paths.clone(),
                    RuntimePaths::default(),
                    dir.path().into(),
                );
                let (tx, rx) = std::sync::mpsc::channel();
                let worker = chat.take_jobs().remove(0).spawn(move |update| {
                    let _ = tx.send(update);
                });
                let update = rx.recv_timeout(Duration::from_secs(10)).expect("failure");
                assert!(
                    matches!(update, Update::Event(ProviderEvent::Failure { .. })),
                    "{provider:?}: {update:?}"
                );
                chat.update(update);
                let closed = rx.recv_timeout(Duration::from_secs(10)).expect("closed");
                assert!(matches!(closed, Update::Closed { .. }), "{closed:?}");
                chat.update(closed);
                drop(worker);
            };
            send(&mut chat);
            let held = &chat.sessions[index.0];
            assert!(held.fork_offer, "{provider:?}");
            assert!(held.error.is_none() && !held.busy);
            assert_eq!(held.transcript.messages.len(), 2, "the prompt was not sent");
            if let Some(lock) = lock {
                // Any other rejection stays an error.
                drop(lock);
                // A child forked by a concurrent test shares the lock until it execs.
                let free = || {
                    crate::occupancy::codex(dir.path(), "saved-thread")
                        == crate::occupancy::Holder::Free
                };
                assert!(
                    (0..200).any(|_| free() || {
                        std::thread::sleep(Duration::from_millis(10));
                        false
                    }),
                    "the test released the lock"
                );
                chat.sessions[index.0].fork_offer = false;
                send(&mut chat);
                let rejected = &chat.sessions[index.0];
                assert!(!rejected.fork_offer);
                assert_eq!(
                    rejected.error,
                    Some(ChatError::Agent("CLI rejected a control request".into()))
                );
            }
        }
    }

    /// What a fake daemon is told to do with the client connected to it.
    #[cfg(unix)]
    enum Push {
        Frame(serde_json::Value),
        /// Drop the connection without a closing handshake, as a stopped daemon does.
        HangUp,
    }

    /// Codex's shared daemon, faked in-process: a WebSocket server on the control socket of
    /// a temporary `CODEX_HOME` short enough for a socket path (macOS caps one at 104
    /// bytes). A new thread is `thread-1`; a turn echoes its prompt as a `userMessage` item,
    /// as the daemon does, and replies `hello`, unless its prompt is `wait`: then it runs
    /// until interrupted. Resuming a thread it has not loaded fails. Everything clients
    /// send is logged.
    #[cfg(unix)]
    struct FakeDaemon {
        root: tempfile::TempDir,
        socket: PathBuf,
        log: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        push: tokio::sync::mpsc::UnboundedSender<Push>,
        /// Clients connected now.
        connected: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    #[cfg(unix)]
    impl FakeDaemon {
        /// A daemon with no thread loaded yet.
        fn new() -> Self {
            let root = tempfile::Builder::new()
                .prefix("mk-")
                .tempdir_in("/tmp")
                .unwrap();
            let socket = crate::daemon::control_socket(root.path());
            std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
            // Bound now: a client may connect as soon as this returns.
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let (push, mut pushes) = tokio::sync::mpsc::unbounded_channel();
            let threads = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
            let logged = log.clone();
            let connected = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = connected.clone();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async move {
                    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                    // Each client is served on its own, as the daemon does; pushes go to
                    // the one connected last.
                    let mut clients = Vec::new();
                    loop {
                        tokio::select! {
                            accepted = listener.accept() => {
                                let Ok((stream, _)) = accepted else { continue };
                                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                                clients.push(tx);
                                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                let (logged, threads, counted) = (logged.clone(), threads.clone(), counted.clone());
                                tokio::spawn(async move {
                                    Self::serve(stream, rx, logged, threads).await;
                                    counted.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                                });
                            }
                            push = pushes.recv() => match (push, clients.last()) {
                                (Some(push), Some(client)) => {
                                    let _ = client.send(push);
                                }
                                (Some(_), None) => {}
                                (None, _) => return,
                            },
                        }
                    }
                });
            });
            Self {
                root,
                socket,
                log,
                push,
                connected,
            }
        }
        /// Answers one client until it or a `Push::HangUp` ends the connection.
        async fn serve(
            stream: tokio::net::UnixStream,
            mut pushes: tokio::sync::mpsc::UnboundedReceiver<Push>,
            log: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
            threads: std::sync::Arc<std::sync::Mutex<(std::collections::HashSet<String>, u32)>>,
        ) {
            use futures_util::{SinkExt, StreamExt};
            use tokio_tungstenite::{accept_async, tungstenite::Message};
            let Ok(mut ws) = accept_async(stream).await else {
                return;
            };
            loop {
                let frames = tokio::select! {
                    frame = ws.next() => {
                        let v: serde_json::Value = match frame {
                            Some(Ok(Message::Text(text))) => serde_json::from_str(&text).unwrap(),
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                            Some(Ok(_)) => continue,
                        };
                        log.lock().unwrap().push(v.clone());
                        let (loaded, turns) = &mut *threads.lock().unwrap();
                        Self::answer(&v, loaded, turns)
                    }
                    push = pushes.recv() => match push {
                        Some(Push::Frame(v)) => vec![v],
                        Some(Push::HangUp) | None => return,
                    },
                };
                for frame in frames {
                    let _ = ws.send(Message::text(frame.to_string())).await;
                }
            }
        }
        /// The frames the daemon sends for client frame `v`.
        fn answer(
            v: &serde_json::Value,
            loaded: &mut std::collections::HashSet<String>,
            turns: &mut u32,
        ) -> Vec<serde_json::Value> {
            let thread = |id: &str| json!({"id": id, "status": {"type": "idle"}, "turns": []});
            let notice = |method: &str, params| json!({"method": method, "params": params});
            let reply = |result| json!({"id": v["id"], "result": result});
            let params = &v["params"];
            let id = params["threadId"].clone();
            match v["method"].as_str().filter(|_| v.get("id").is_some()) {
                Some("initialize") => vec![reply(json!({"userAgent": "fake-daemon"}))],
                Some("thread/start") if params["ephemeral"] == true => vec![reply(json!({
                    "thread": {"id": "probe", "ephemeral": true},
                    "approvalPolicy": "on-request", "approvalsReviewer": "user",
                    "sandbox": {"type": "readOnly", "networkAccess": false},
                }))],
                Some("thread/start") => {
                    loaded.insert("thread-1".into());
                    vec![reply(json!({"thread": thread("thread-1")}))]
                }
                Some("thread/resume") if loaded.contains(id.as_str().unwrap()) => {
                    assert!(
                        params.get("approvalPolicy").is_none() && params.get("sandbox").is_none()
                    );
                    vec![reply(json!({
                        "thread": thread(id.as_str().unwrap()),
                        "approvalPolicy": "never", "approvalsReviewer": "user",
                        "sandbox": {"type": "dangerFullAccess"},
                    }))]
                }
                Some("thread/resume") => vec![json!({"id": v["id"], "error":
                    {"code": -32600, "message": "no rollout found for thread id"}})],
                Some("turn/start") => {
                    *turns += 1;
                    let turn = format!("turn-{turns}");
                    let mut frames = vec![
                        reply(json!({"turn": {"id": turn, "status": "inProgress"}})),
                        notice(
                            "turn/started",
                            json!({"threadId": id, "turn": {"id": turn, "status": "inProgress"}}),
                        ),
                        notice(
                            "item/completed",
                            json!({"threadId": id, "turnId": turn,
                            "item": {"type": "userMessage", "id": format!("{turn}-prompt"),
                                "content": [{"type": "text", "text": params["input"][0]["text"]}]}}),
                        ),
                    ];
                    if params["input"][0]["text"] != "wait" {
                        frames.push(notice("item/completed", json!({"threadId": id, "turnId": turn,
                            "item": {"type": "agentMessage", "id": format!("{turn}-reply"), "text": "hello"}})));
                        frames.push(notice(
                            "turn/completed",
                            json!({"threadId": id, "turn": {"id": turn, "status": "completed"}}),
                        ));
                    }
                    frames
                }
                Some("turn/interrupt") => vec![
                    reply(json!({})),
                    notice(
                        "turn/completed",
                        json!({"threadId": id, "turn": {"id": params["turnId"], "status": "interrupted"}}),
                    ),
                ],
                Some("thread/unsubscribe") => vec![reply(json!({"status": "unsubscribed"}))],
                // No managed policy, as on a machine without requirements.toml.
                Some("configRequirements/read") => vec![reply(json!({"requirements": null}))],
                Some("skills/list") => vec![reply(json!({"data": []}))],
                _ => Vec::new(),
            }
        }
        /// The requests clients sent, method and params; never a reply or a notification.
        fn requests(&self) -> Vec<(String, serde_json::Value)> {
            let log = self.log.lock().unwrap();
            log.iter()
                .filter(|v| v.get("id").is_some())
                .filter_map(|v| Some((v["method"].as_str()?.to_owned(), v["params"].clone())))
                .collect()
        }
        fn methods(&self) -> Vec<String> {
            self.requests()
                .into_iter()
                .map(|(method, _)| method)
                .collect()
        }
        /// Everything clients sent, in order.
        fn log(&self) -> Vec<serde_json::Value> {
            self.log.lock().unwrap().clone()
        }
        /// A frame from another client's doing on the thread, such as a terminal's turn, to
        /// the client connected last; one must be connected.
        fn send(&self, frame: serde_json::Value) {
            let connected = self.connected.load(std::sync::atomic::Ordering::SeqCst);
            assert!(connected > 0, "no client to send {frame} to");
            self.push.send(Push::Frame(frame)).unwrap();
        }
        fn hang_up(&self) {
            self.push.send(Push::HangUp).unwrap();
        }
        fn home(&self) -> PathBuf {
            self.root.path().to_path_buf()
        }
    }

    /// A new Codex conversation in the fake daemon's `CODEX_HOME`, shown when `held`.
    #[cfg(unix)]
    fn daemon_chat(daemon: &FakeDaemon, held: bool) -> Chat {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            daemon.home().to_string_lossy().into_owned(),
        );
        chat.hold(held.then_some(conv));
        chat
    }

    /// Sends `text` as the dispatch does while the daemon is connected: the one job it
    /// queues runs on `daemon`. The Codex CLI configured does not exist, so nothing may
    /// resolve or launch it.
    #[cfg(unix)]
    fn send_on(
        chat: &mut Chat,
        daemon: &FakeDaemon,
        text: &str,
        release_after: std::time::Duration,
    ) -> Spawned {
        let mut missing = RuntimePaths::default();
        missing.set(Provider::Codex, Some(daemon.home().join("no-codex")));
        chat.send(
            newest(chat),
            words(text),
            missing,
            RuntimePaths::default(),
            daemon.home(),
        );
        let mut jobs = chat.take_jobs();
        assert_eq!(jobs.len(), 1, "one worker per send");
        let job = &mut jobs[0];
        job.daemon = Some(daemon.socket.clone());
        if matches!(&job.start, Start::Resume(id) if id == "thread-1") {
            // The fake daemon retains its thread after unsubscribe.
            job.attach = true;
            job.permission = None;
            chat.inherit_shared_permission(&job.context);
        }
        chat.pending = jobs;
        spawn_job(chat, release_after)
    }

    /// Applies updates until a frame `method` from the daemon has arrived.
    #[cfg(unix)]
    fn until_message(chat: &mut Chat, rx: &std::sync::mpsc::Receiver<Update>, method: &str) {
        loop {
            let update = rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("worker update");
            let found = matches!(&update,
                Update::Event(ProviderEvent::Message { payload, .. }) if payload["method"] == method);
            chat.update(update);
            if found {
                return;
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn codex_worker_runs_on_the_daemon_without_a_runtime_or_overrides() {
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let job = send_on(&mut chat, &daemon, "hello", RELEASE_AFTER);
        assert_eq!(job.start, Start::New);
        finish_turn(&mut chat, 0, &job.rx);
        let conversation = &chat.sessions[0];
        assert_eq!(conversation.native_id.as_deref(), Some("thread-1"));
        assert_eq!(conversation.transcript.messages.len(), 2);
        assert_eq!(conversation.transcript.messages[1].text, "hello");
        assert_eq!(conversation.error, None);
        let requests = daemon.requests();
        assert_eq!(requests[0].0, "initialize");
        assert_eq!(
            requests[0].1["capabilities"],
            json!({"experimentalApi": true})
        );
        // The thread is shared: no sandbox, approval policy or model of meerkat's applies
        // unless the user chose one here.
        assert_eq!(
            requests[1],
            (
                "thread/start".into(),
                json!({"cwd": daemon.home().to_string_lossy()})
            )
        );
        // Read for slash commands and the mode picker; then the prompt, which carries no settings either.
        assert_eq!(requests[2].0, "skills/list");
        assert_eq!(requests[3].0, "configRequirements/read");
        assert_eq!(requests[4].0, "turn/start");
        assert!(requests[4].1.get("approvalPolicy").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn codex_worker_passes_worktree_instructions_on_the_daemon() {
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let mut missing = RuntimePaths::default();
        missing.set(Provider::Codex, Some(daemon.home().join("no-codex")));
        chat.send(
            newest(&chat),
            words("hello"),
            missing,
            RuntimePaths::default(),
            daemon.home(),
        );
        let mut jobs = chat.take_jobs();
        jobs[0].daemon = Some(daemon.socket.clone());
        jobs[0].instructions = Some("note".into());
        chat.pending = jobs;
        let job = spawn_job(&mut chat, RELEASE_AFTER);
        finish_turn(&mut chat, 0, &job.rx);
        let requests = daemon.requests();
        assert_eq!(requests[1].0, "thread/start");
        assert_eq!(requests[1].1["developerInstructions"], "note");
    }

    #[cfg(unix)]
    #[test]
    fn quit_interrupts_only_own_turns_on_the_daemon() {
        // meerkat's own turn still runs: quitting stops it, then leaves the thread.
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let job = send_on(&mut chat, &daemon, "wait", RELEASE_AFTER);
        until_message(&mut chat, &job.rx, "turn/started");
        assert!(chat.sessions[0].busy);
        drop(job);
        let requests = daemon.requests();
        let after: Vec<_> = requests.iter().skip(5).collect();
        assert_eq!(requests[4].0, "turn/start");
        assert_eq!(
            after,
            [
                &(
                    "turn/interrupt".into(),
                    json!({"threadId": "thread-1", "turnId": "turn-1"})
                ),
                &("thread/unsubscribe".into(), json!({"threadId": "thread-1"})),
            ]
        );

        // The terminal's turn runs on, its approval unanswered: quitting only leaves.
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let job = send_on(&mut chat, &daemon, "hello", RELEASE_AFTER);
        finish_turn(&mut chat, 0, &job.rx);
        daemon.send(json!({"method": "turn/started", "params":
            {"threadId": "thread-1", "turn": {"id": "tui-1", "status": "inProgress"}}}));
        daemon.send(json!({"id": "tui-approval", "method": "item/commandExecution/requestApproval",
            "params": {"threadId": "thread-1", "turnId": "tui-1", "itemId": "item-1", "command": "ls",
                "availableDecisions": ["accept", "decline", "cancel"]}}));
        while chat.sessions[0].approvals.is_empty() {
            let update = job
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("approval");
            chat.update(update);
        }
        drop(job);
        assert_eq!(
            daemon.methods(),
            [
                "initialize",
                "thread/start",
                "skills/list",
                "configRequirements/read",
                "turn/start",
                "thread/unsubscribe"
            ]
        );
        assert!(
            !daemon.log().iter().any(|v| v["id"] == "tui-approval"),
            "{:?}",
            daemon.log()
        );
    }

    #[cfg(unix)]
    #[test]
    fn daemon_disconnect_ends_attached_conversation() {
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let job = send_on(&mut chat, &daemon, "wait", RELEASE_AFTER);
        until_message(&mut chat, &job.rx, "turn/started");
        // The daemon stops mid-turn: the conversation ends as if its process exited, but
        // says the connection went, as there was no process of meerkat's.
        daemon.hang_up();
        let updates = until_closed(&mut chat, &job.rx);
        assert!(
            updates.iter().any(|u| u.contains("ProcessExited")),
            "{updates:?}"
        );
        assert!(
            !updates.iter().any(|u| u.contains("Failure")),
            "{updates:?}"
        );
        let ended = &chat.sessions[0];
        assert!(ended.ended() && ended.closed && !ended.busy);
        assert_eq!(ended.error, Some(ChatError::DaemonLost));
        assert_eq!(ended.next_start(), Some(Start::Resume("thread-1".into())));
        drop(job);

        // It is back: the next send joins the thread on it again.
        let job = send_on(&mut chat, &daemon, "again", RELEASE_AFTER);
        assert_eq!(job.start, Start::Resume("thread-1".into()));
        finish_turn(&mut chat, 0, &job.rx);
        let resumed = &chat.sessions[0];
        assert_eq!(resumed.error, None);
        assert_eq!(resumed.transcript.messages.last().unwrap().text, "hello");
        let resume = daemon
            .requests()
            .into_iter()
            .find(|(method, _)| method == "thread/resume")
            .expect("joined again");
        assert_eq!(resume.1["threadId"], "thread-1");

        // Stopped while idle: the conversation just ends.
        daemon.hang_up();
        until_closed(&mut chat, &job.rx);
        let ended = &chat.sessions[0];
        assert!(ended.ended() && ended.error.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn released_daemon_worker_leaves_the_thread_and_resumes_it_there() {
        use std::time::Duration;
        let daemon = FakeDaemon::new();
        // The chat window is closed: once idle, the worker lets the thread go.
        let mut chat = daemon_chat(&daemon, false);
        let job = send_on(&mut chat, &daemon, "hello", Duration::from_millis(30));
        finish_turn(&mut chat, 0, &job.rx);
        let updates = until_closed(&mut chat, &job.rx);
        assert!(updates[0].starts_with("Released"), "{updates:?}");
        assert_eq!(daemon.methods().last().unwrap(), "thread/unsubscribe");
        drop(job);
        let released = &chat.sessions[0];
        assert!(released.ended() && released.error.is_none());

        // The daemon keeps the thread loaded and holds its writer lock, as the test does
        // here; the next send joins it there instead of offering a Fork.
        let locks = daemon.home().join("thread-writer-locks");
        std::fs::create_dir_all(&locks).unwrap();
        let lock = std::fs::File::create(locks.join("thread-1.lock")).unwrap();
        lock.lock().unwrap();
        let job = send_on(&mut chat, &daemon, "again", Duration::from_secs(60));
        assert_eq!(job.start, Start::Resume("thread-1".into()));
        finish_turn(&mut chat, 0, &job.rx);
        let resumed = &chat.sessions[0];
        assert!(!resumed.fork_offer && resumed.error.is_none());
        assert_eq!(resumed.transcript.messages.len(), 4);
        assert_eq!(resumed.permission_current(), Some(Preset::FullAccess));
        // The thread is the terminal's as much as meerkat's: no overrides on joining.
        let resume = daemon
            .requests()
            .into_iter()
            .find(|(method, _)| method == "thread/resume")
            .unwrap();
        assert_eq!(
            resume.1,
            json!({"cwd": daemon.home().to_string_lossy(), "threadId": "thread-1"})
        );

        // A resume the daemon rejects is an error, not a Fork offer: the daemon holding the
        // writer lock says nothing about another process.
        let locked = std::fs::File::create(locks.join("saved-thread.lock")).unwrap();
        locked.lock().unwrap();
        let index = chat.open_history(
            Provider::Codex,
            &saved("saved-thread", "Saved", &daemon.home()),
            earlier_turn(),
        );
        let job = send_on(&mut chat, &daemon, "hello", RELEASE_AFTER);
        until_closed(&mut chat, &job.rx);
        let rejected = &chat.sessions[index.0];
        assert!(!rejected.fork_offer);
        assert_eq!(
            rejected.error,
            Some(ChatError::Agent("CLI rejected a control request".into()))
        );
    }

    /// The texts of `conversation`'s transcript, in order.
    fn texts(conversation: &Conversation) -> Vec<String> {
        let messages = conversation.transcript.messages.iter();
        messages.map(|m| m.text.clone()).collect()
    }

    /// A terminal's frame for its turn `turn` on `thread-1`.
    #[cfg(unix)]
    fn tui(method: &str, turn: &str, status: &str) -> serde_json::Value {
        json!({"method": method, "params":
            {"threadId": "thread-1", "turn": {"id": turn, "status": status}}})
    }

    /// The prompts meerkat started turns with on the daemon, in order.
    #[cfg(unix)]
    fn prompts(daemon: &FakeDaemon) -> Vec<String> {
        let requests = daemon.requests().into_iter();
        let starts = requests.filter(|(method, _)| method == "turn/start");
        starts
            .map(|(_, params)| params["input"][0]["text"].as_str().unwrap().to_owned())
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn tui_turns_show_their_prompt_and_spin() {
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        // meerkat's own turn: its prompt shows once, though the daemon echoes it.
        let job = send_on(&mut chat, &daemon, "mine", RELEASE_AFTER);
        finish_turn(&mut chat, 0, &job.rx);
        assert_eq!(texts(&chat.sessions[0]), ["mine", "hello"]);

        // The terminal starts a turn: its prompt shows as the user's, and the turn spins.
        daemon.send(tui("turn/started", "tui-1", "inProgress"));
        daemon.send(
            json!({"method": "item/completed", "params": {"threadId": "thread-1",
            "turnId": "tui-1", "item": {"type": "userMessage", "id": "tui-1-prompt",
                "content": [{"type": "text", "text": "from the terminal"}]}}}),
        );
        until_message(&mut chat, &job.rx, "item/completed");
        let running = &chat.sessions[0];
        assert!(running.busy, "the terminal's turn runs");
        assert_eq!(texts(running), ["mine", "hello", "from the terminal"]);
        assert_eq!(running.transcript.messages[2].role, Role::User);

        // The user leaves while it runs: the worker stays for the turn, and its end, unseen,
        // is not one to review: meerkat did not start it.
        chat.hold(None);
        assert!(
            job.rx
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "the terminal's turn keeps the thread joined"
        );
        daemon.send(
            json!({"method": "item/completed", "params": {"threadId": "thread-1",
            "turnId": "tui-1", "item": {"type": "agentMessage", "id": "tui-1-reply",
                "text": "terminal reply"}}}),
        );
        daemon.send(tui("turn/completed", "tui-1", "completed"));
        while chat.sessions[0].busy {
            let update = job
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("turn update");
            match update {
                Update::Event(event) => assert_eq!(chat.accept(event), None),
                update => panic!("the turn keeps the worker: {update:?}"),
            }
        }
        let ended = &chat.sessions[0];
        assert_eq!(
            texts(ended),
            ["mine", "hello", "from the terminal", "terminal reply"]
        );
        assert!(ended.transcript.messages[3].turn_start);
        assert_eq!(ended.error, None);
        // Then, idle and left, it leaves the thread; the terminal's turn was never stopped.
        let updates = until_closed(&mut chat, &job.rx);
        assert!(updates[0].starts_with("Released"), "{updates:?}");
        assert!(!daemon.methods().contains(&"turn/interrupt".to_owned()));
        assert_eq!(prompts(&daemon), ["mine"]);
    }

    #[cfg(unix)]
    #[test]
    fn send_during_turn_queues_for_its_end_and_a_cancelled_one_never_goes() {
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let send = |chat: &mut Chat, text: &str| {
            chat.send(
                newest(chat),
                words(text),
                RuntimePaths::default(),
                RuntimePaths::default(),
                PathBuf::new(),
            );
        };
        let queued = |chat: &Chat| -> Vec<String> {
            let queue = chat.sessions[0].queue.iter();
            queue.map(|q| q.prompt.text.clone()).collect()
        };
        let job = send_on(&mut chat, &daemon, "wait", RELEASE_AFTER);
        until_message(&mut chat, &job.rx, "turn/started");
        // Sent while meerkat's own turn runs: queued until it ends, in order.
        send(&mut chat, "after the stop");
        send(&mut chat, "one more");
        assert_eq!(queued(&chat), ["after the stop", "one more"]);
        let waiting = &chat.sessions[0];
        assert_eq!(texts(waiting), ["wait"]);
        assert!(waiting.busy && !chat.has_pending_jobs());
        // Stopped, the turn ends interrupted, and the queue waits for the user.
        chat.sessions[0].stop();
        finish_turn(&mut chat, 0, &job.rx);
        assert_eq!(chat.sessions[0].next_queued(), None);
        assert_eq!(prompts(&daemon), ["wait"]);
        // Resumed, one message goes per turn.
        chat.sessions[0].resume_queue();
        for _ in 0..2 {
            send_next_queued(&mut chat, 0);
            finish_turn(&mut chat, 0, &job.rx);
        }
        assert_eq!(
            texts(&chat.sessions[0]),
            ["wait", "after the stop", "hello", "one more", "hello"]
        );
        assert!(chat.sessions[0].queue.is_empty());

        // A terminal's turn, however it ends (finished, Esc in the terminal, failed).
        for (n, status) in ["completed", "interrupted", "failed"].iter().enumerate() {
            let turn = format!("tui-{n}");
            daemon.send(tui("turn/started", &turn, "inProgress"));
            until_message(&mut chat, &job.rx, "turn/started");
            let text = format!("after a {status} turn");
            send(&mut chat, &text);
            assert_eq!(queued(&chat), std::slice::from_ref(&text));
            assert_eq!(prompts(&daemon).len(), 3 + n, "nothing sent meanwhile");
            let mut ended = tui("turn/completed", &turn, status);
            if *status == "failed" {
                ended["params"]["turn"]["error"] = json!({"message": "Overloaded"});
            }
            daemon.send(ended);
            finish_turn(&mut chat, 0, &job.rx);
            assert!(chat.sessions[0].next_queued().is_some(), "it goes next");
            // Why the turn failed shows while the message's turn runs; that turn's own
            // outcome is the conversation's error.
            send_next_queued(&mut chat, 0);
            let failure = (*status == "failed").then(|| ChatError::Agent("Overloaded".into()));
            let running = &chat.sessions[0];
            assert!(running.busy, "the message goes");
            assert_eq!(running.error, None);
            assert_eq!(running.shown_error(), failure.as_ref());
            // It ends well: the failure before it is past.
            finish_turn(&mut chat, 0, &job.rx);
            assert_eq!(prompts(&daemon).last(), Some(&text));
            let ended = &chat.sessions[0];
            let last = &ended.transcript.messages;
            assert_eq!(last[last.len() - 2].text, text);
            assert_eq!((&ended.error, ended.shown_error()), (&None, None));
        }

        // Cancelled from the queue, the message never goes.
        send(&mut chat, "wait");
        until_message(&mut chat, &job.rx, "turn/started");
        send(&mut chat, "never mind");
        let id = chat.sessions[0].queue[0].id.clone();
        assert!(chat.sessions[0].remove_queued(&id).is_some());
        assert!(chat.sessions[0].queue.is_empty());
        chat.sessions[0].stop();
        finish_turn(&mut chat, 0, &job.rx);
        assert!(!prompts(&daemon).contains(&"never mind".to_owned()));
    }

    #[cfg(unix)]
    #[test]
    fn send_racing_a_terminal_turn_waits_for_it() {
        let daemon = FakeDaemon::new();
        let mut chat = daemon_chat(&daemon, true);
        let job = send_on(&mut chat, &daemon, "mine", RELEASE_AFTER);
        finish_turn(&mut chat, 0, &job.rx);
        // The terminal's turn has started, but the conversation has not heard yet.
        daemon.send(tui("turn/started", "tui-1", "inProgress"));
        let followed = loop {
            let update = job
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("update");
            if matches!(update, Update::Event(ProviderEvent::TurnFollowed { .. })) {
                break update;
            }
            chat.update(update);
        };
        chat.send(
            newest(&chat),
            words("raced"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        assert!(chat.sessions[0].busy, "sent as if idle");
        chat.update(followed);
        while chat.sessions[0].queue.is_empty() {
            let update = job
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("update");
            assert!(!matches!(update, Update::Rejected { .. }), "{update:?}");
            chat.update(update);
        }
        // It waits first for the terminal's turn, which it never joined.
        let waiting = &chat.sessions[0];
        assert!(waiting.busy && waiting.error.is_none());
        assert!(waiting.queue[0].held_send);
        assert_eq!(texts(waiting), ["mine", "hello"]);
        daemon.send(tui("turn/completed", "tui-1", "completed"));
        finish_turn(&mut chat, 0, &job.rx);
        send_next_queued(&mut chat, 0);
        finish_turn(&mut chat, 0, &job.rx);
        assert_eq!(prompts(&daemon), ["mine", "raced"]);
        assert_eq!(
            texts(&chat.sessions[0]),
            ["mine", "hello", "raced", "hello"]
        );
    }

    #[test]
    fn daemon_texts_read_in_both_languages() {
        let joining = ChatError::Join(Some("CLI rejected a control request".into()));
        assert_eq!(
            joining.text(Locale::English),
            "Can't join this conversation on the Codex background server: CLI rejected a control request"
        );
        assert_eq!(
            joining.text(Locale::Chinese),
            "无法通过 Codex 后台服务加入这个会话：CLI rejected a control request"
        );
        let unreached = ChatError::Join(None);
        assert_eq!(
            unreached.text(Locale::English),
            "Can't join this conversation on the Codex background server: not connected"
        );
        assert_eq!(
            unreached.text(Locale::Chinese),
            "无法通过 Codex 后台服务加入这个会话：未连接"
        );
        let lost = ChatError::DaemonLost;
        assert_eq!(
            lost.text(Locale::English),
            "Lost the connection to the Codex background server."
        );
        assert_eq!(
            lost.text(Locale::Chinese),
            "与 Codex 后台服务的连接已断开。"
        );
    }

    #[test]
    fn exit_mid_turn_names_the_process_or_the_daemon_connection() {
        let mut chat = Chat::default();
        chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        for (index, daemon) in [(0, false), (1, true)] {
            let context = chat.sessions[index].context.clone();
            chat.update(Update::Bound {
                context: context.clone(),
                native_id: format!("t-{index}"),
                daemon,
            });
            chat.sessions[index].busy = true;
            let _unmarked = chat.accept(ProviderEvent::ProcessExited {
                context,
                code: Some(1),
                forced: false,
            });
            let expected = if daemon {
                ChatError::DaemonLost
            } else {
                ChatError::Exited(Some(1))
            };
            assert_eq!(
                chat.sessions[index].error,
                Some(expected),
                "daemon: {daemon}"
            );
        }
    }

    #[test]
    fn the_daemon_keeps_the_writer_lock_meerkat_leaves() {
        let mut chat = Chat::default();
        chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        for (index, daemon) in [(0, false), (1, true)] {
            let context = chat.sessions[index].context.clone();
            chat.update(Update::Bound {
                context: context.clone(),
                native_id: format!("t-{index}"),
                daemon,
            });
            let gone = chat.update(Update::Closed { context });
            // A private app-server's lock goes with it; the daemon's stays.
            let expected = (!daemon).then(|| Gone::Codex(format!("t-{index}")));
            assert_eq!(gone, expected, "daemon: {daemon}");
        }
    }

    /// Sends a first message in the current conversation; returns its context and job.
    fn first_send(chat: &mut Chat) -> (AttemptContext, Job) {
        chat.send(
            newest(chat),
            words("Go"),
            RuntimePaths::default(),
            RuntimePaths::default(),
            PathBuf::new(),
        );
        let job = chat.take_jobs().pop().expect("a worker");
        (chat.get(newest(chat)).unwrap().context.clone(), job)
    }
    fn reported(context: &AttemptContext, permission: Permission) -> ProviderEvent {
        ProviderEvent::PermissionChanged {
            context: context.clone(),
            permission,
        }
    }
    fn codex_settings(policy: &str, sandbox: serde_json::Value) -> Permission {
        Permission::Codex(CodexPermission {
            approval_policy: json!(policy),
            reviewer: "user".into(),
            sandbox,
            profile: None,
        })
    }

    fn option(id: &str, resolved: Option<&str>) -> ModelOption {
        ModelOption {
            id: id.into(),
            name: id.to_uppercase(),
            description: String::new(),
            resolved: resolved.map(String::from),
            ..Default::default()
        }
    }
    fn claude_models() -> Vec<ModelOption> {
        vec![
            option("default", Some("claude-opus-1")),
            option("opus", Some("claude-opus-1")),
            option("sonnet", Some("claude-sonnet-1")),
        ]
    }
    fn model_reported(context: &AttemptContext, model: &str) -> ProviderEvent {
        ProviderEvent::ModelChanged {
            context: context.clone(),
            model: model.into(),
        }
    }
    fn current_model(chat: &Chat, options: &[ModelOption]) -> Option<String> {
        let current = chat.get(newest(chat)).unwrap().model_current(options);
        current.map(|option| option.id.clone())
    }

    #[test]
    fn a_model_chosen_before_the_first_message_launches_the_worker() {
        let models = claude_models();
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_model(&models[2], &models);
        assert_eq!(conversation.model_choice.as_deref(), Some("sonnet"));
        assert!(!conversation.model_waits_for_turn());
        let (context, job) = first_send(&mut chat);
        assert_eq!(job.model.as_deref(), Some("sonnet"));
        let _ = chat.accept(model_reported(&context, "claude-sonnet-1"));
        assert_eq!(chat.get(conv).unwrap().model_choice, None);
        assert_eq!(current_model(&chat, &models).as_deref(), Some("sonnet"));
    }

    #[test]
    fn claude_switches_the_model_at_once_and_keeps_it_for_the_next_process() {
        let models = claude_models();
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, mut job) = first_send(&mut chat);
        assert_eq!(job.model, None, "the settings decide");
        let _ = job.commands.try_recv();
        let _ = chat.accept(model_reported(&context, "claude-opus-1"));
        // Named rather than the default that resolves to the same model.
        assert_eq!(current_model(&chat, &models).as_deref(), Some("opus"));
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_model(&models[1], &models);
        assert!(job.commands.try_recv().is_err(), "in effect already");

        conversation.set_model(&models[2], &models);
        assert!(matches!(
            job.commands.try_recv(),
            Ok(Command::SetModel(id)) if id == "sonnet"
        ));
        chat.update(Update::ModelFailed {
            context: context.clone(),
            error: "CLI rejected a control request".into(),
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.model_choice, None);
        assert!(conversation.model_error.is_some());
        assert_eq!(current_model(&chat, &models).as_deref(), Some("opus"));

        // Choosing again clears the error; Claude says it runs the model now.
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_model(&models[2], &models);
        assert_eq!(conversation.model_error, None);
        let _ = job.commands.try_recv();
        chat.update(Update::ModelApplied {
            context: context.clone(),
            model: "sonnet".into(),
            reported: Some("claude-sonnet-1".into()),
        });
        assert_eq!(current_model(&chat, &models).as_deref(), Some("sonnet"));
        assert_eq!(chat.get(conv).unwrap().model_choice, None);

        // The default, chosen, shows as such though Opus runs it too.
        chat.get_mut(conv).unwrap().set_model(&models[0], &models);
        chat.update(Update::ModelApplied {
            context: context.clone(),
            model: "default".into(),
            reported: Some("claude-opus-1".into()),
        });
        assert_eq!(current_model(&chat, &models).as_deref(), Some("default"));

        // The next process, after this one is let go, launches on the model it ran.
        chat.update(Update::Released {
            context: context.clone(),
        });
        let _ = chat.update(Update::Closed { context });
        let (_, job) = first_send(&mut chat);
        assert_eq!(job.model.as_deref(), Some("default"));
    }

    #[test]
    fn codex_takes_a_model_with_its_next_turn() {
        let models = vec![option("gpt-a", None), option("gpt-b", None)];
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, mut job) = first_send(&mut chat);
        let _ = job.commands.try_recv();
        let _ = chat.accept(model_reported(&context, "gpt-a"));
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_model(&models[1], &models);
        assert!(conversation.model_waits_for_turn());
        assert!(matches!(
            job.commands.try_recv(),
            Ok(Command::SetModel(id)) if id == "gpt-b"
        ));
        // The thread still runs the old one until the next turn.
        let _ = chat.accept(model_reported(&context, "gpt-a"));
        assert_eq!(
            chat.get(conv).unwrap().model_choice.as_deref(),
            Some("gpt-b")
        );
        assert_eq!(current_model(&chat, &models).as_deref(), Some("gpt-a"));
        chat.update(Update::ModelApplied {
            context,
            model: "gpt-b".into(),
            reported: Some("gpt-b".into()),
        });
        assert_eq!(chat.get(conv).unwrap().model_choice, None);
        assert_eq!(current_model(&chat, &models).as_deref(), Some("gpt-b"));
    }

    fn leveled(id: &str, resolved: Option<&str>, efforts: &[&str], default: bool) -> ModelOption {
        ModelOption {
            efforts: efforts.iter().map(|e| e.to_string()).collect(),
            default,
            ..option(id, resolved)
        }
    }
    fn effort_reported(context: &AttemptContext, effort: Option<&str>) -> ProviderEvent {
        ProviderEvent::EffortChanged {
            context: context.clone(),
            effort: effort.map(String::from),
        }
    }

    #[test]
    fn default_effort_clears_a_choice_and_restores_the_running_agents_settings() {
        let models = vec![leveled(
            "default",
            Some("claude-opus-1"),
            &["low", "high"],
            true,
        )];
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_effort("high", &models);
        conversation.set_effort("", &models);
        let (context, mut job) = first_send(&mut chat);
        assert_eq!(
            job.effort.as_deref(),
            Some(""),
            "default must replace the explicit choice"
        );
        let _ = job.commands.try_recv();
        let _ = chat.accept(model_reported(&context, "claude-opus-1"));
        let _ = chat.accept(effort_reported(&context, Some("low")));
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.effort_applied.as_deref(), Some(""));
        conversation.set_effort("high", &models);
        conversation.set_effort("", &models);
        assert!(
            matches!(job.commands.try_recv(), Ok(Command::SetEffort(level)) if level == "high")
        );
        assert!(
            matches!(job.commands.try_recv(), Ok(Command::SetEffort(level)) if level.is_empty())
        );
        chat.update(Update::EffortApplied {
            context,
            effort: String::new(),
            reported: Some("low".into()),
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.effort_applied.as_deref(), Some(""));
        assert_eq!(conversation.effort.as_deref(), Some("low"));
        assert_eq!(conversation.launch_effort().as_deref(), Some(""));
        let other = leveled("sonnet", Some("claude-sonnet-1"), &["low"], false);
        let models = vec![models[0].clone(), other.clone()];
        conversation.set_model(&other, &models);
        assert!(
            matches!(job.commands.try_recv(), Ok(Command::SetModel(model)) if model == "sonnet")
        );
        assert!(
            matches!(job.commands.try_recv(), Ok(Command::SetEffort(level)) if level.is_empty())
        );
        // Choosing the same resolved level still pins it explicitly instead of following default.
        conversation.set_effort("low", &models);
        assert_eq!(conversation.effort_choice.as_deref(), Some("low"));
    }

    #[test]
    fn claude_launches_at_an_effort_switches_it_at_once_and_drops_it_with_a_model() {
        let models = vec![
            leveled("default", Some("claude-opus-1"), &["low", "high"], true),
            leveled("sonnet", Some("claude-sonnet-1"), &["low"], false),
            leveled("haiku", Some("claude-haiku-1"), &[], false),
        ];
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let conversation = chat.get_mut(conv).unwrap();
        // Nothing said yet: the default model's.
        assert_eq!(conversation.effort_options(&models), ["low", "high"]);
        conversation.set_effort("high", &models);
        let (context, mut job) = first_send(&mut chat);
        assert_eq!(job.effort.as_deref(), Some("high"));
        let _ = job.commands.try_recv();
        let _ = chat.accept(model_reported(&context, "claude-opus-1"));
        let _ = chat.accept(effort_reported(&context, Some("high")));
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.effort_choice, None);
        assert_eq!(conversation.effort.as_deref(), Some("high"));

        // One the model does not take is no choice.
        conversation.set_effort("max", &models);
        assert!(job.commands.try_recv().is_err());
        conversation.set_effort("low", &models);
        assert!(matches!(
            job.commands.try_recv(),
            Ok(Command::SetEffort(level)) if level == "low"
        ));
        chat.update(Update::EffortFailed {
            context: context.clone(),
            error: "Claude Code runs at high".into(),
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.effort_choice, None);
        assert!(conversation.effort_error.is_some());
        conversation.set_effort("low", &models);
        assert_eq!(conversation.effort_error, None);
        chat.update(Update::EffortApplied {
            context: context.clone(),
            effort: "low".into(),
            reported: Some("low".into()),
        });
        assert_eq!(chat.get(conv).unwrap().effort.as_deref(), Some("low"));

        // Sonnet takes it; Haiku takes none, so it goes, and the next process is not
        // launched with it.
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_model(&models[1], &models);
        assert_eq!(conversation.effort_options(&models), ["low"]);
        conversation.set_model(&models[2], &models);
        assert!(conversation.effort_options(&models).is_empty());
        chat.update(Update::Released {
            context: context.clone(),
        });
        let _ = chat.update(Update::Closed { context });
        let (_, job) = first_send(&mut chat);
        assert_eq!(job.model.as_deref(), Some("haiku"));
        assert_eq!(job.effort, None);
    }

    #[test]
    fn codex_asks_for_an_effort_with_its_first_turn_and_after() {
        let models = vec![
            leveled("gpt-a", None, &["low", "high"], true),
            leveled("gpt-b", None, &["low"], false),
        ];
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.get_mut(conv).unwrap().set_effort("high", &models);
        let (context, mut job) = first_send(&mut chat);
        assert_eq!(job.effort.as_deref(), Some("high"));
        let _ = job.commands.try_recv();
        // The thread's own, before the first turn asks for the chosen one.
        let _ = chat.accept(model_reported(&context, "gpt-a"));
        let _ = chat.accept(effort_reported(&context, Some("low")));
        assert_eq!(
            chat.get(conv).unwrap().effort_choice.as_deref(),
            Some("high")
        );
        chat.update(Update::EffortApplied {
            context: context.clone(),
            effort: "high".into(),
            reported: Some("high".into()),
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.effort_choice, None);
        assert_eq!(conversation.effort.as_deref(), Some("high"));

        // The model chosen next is the one an effort is for.
        conversation.set_model(&models[1], &models);
        assert!(conversation.model_waits_for_turn());
        conversation.set_effort("high", &models);
        assert_eq!(conversation.effort_choice, None, "gpt-b takes only low");
        conversation.set_effort("low", &models);
        let commands: Vec<_> = std::iter::from_fn(|| job.commands.try_recv().ok()).collect();
        assert!(
            matches!(&commands[..], [Command::SetModel(m), Command::SetEffort(e)]
            if m == "gpt-b" && e == "low")
        );
    }

    #[test]
    fn models_are_read_once_and_a_workers_own_list_wins() {
        let mut chat = Chat::default();
        chat.want_models(Provider::Claude);
        chat.want_models(Provider::Claude);
        assert_eq!(chat.take_model_reads(), [Provider::Claude]);
        chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, _job) = first_send(&mut chat);
        let own = claude_models();
        chat.update(Update::Models {
            context,
            models: own.clone(),
        });
        // The read without settings comes back after the worker listed its own.
        chat.models_read(Provider::Claude, Ok(vec![option("haiku", None)]));
        assert_eq!(chat.models(Provider::Claude), Some(own.as_slice()));
        chat.want_models(Provider::Claude);
        assert!(chat.take_model_reads().is_empty(), "known");

        // A failed read may be tried again.
        chat.want_models(Provider::Codex);
        let _ = chat.take_model_reads();
        chat.models_read(Provider::Codex, Err("no Codex".into()));
        assert_eq!(chat.models(Provider::Codex), None);
        chat.want_models(Provider::Codex);
        assert_eq!(chat.take_model_reads(), [Provider::Codex]);
    }

    #[test]
    fn a_mode_chosen_before_the_first_message_launches_the_worker() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_permission(Preset::FullAccess);
        assert_eq!(conversation.permission_choice, Some(Preset::FullAccess));
        // Nothing runs yet: the choice is the launch's, not the next turn's.
        assert!(!conversation.permission_waits_for_turn());
        let (context, job) = first_send(&mut chat);
        let Some(Permission::Codex(settings)) = &job.permission else {
            panic!("launched with {:?}", job.permission)
        };
        assert_eq!(settings.approval_policy, "never");
        assert_eq!(settings.sandbox["type"], "dangerFullAccess");
        let _ = chat.accept(reported(&context, job.permission.clone().unwrap()));
        let conversation = chat.get(conv).unwrap();
        assert_eq!(conversation.permission_choice, None);
        assert_eq!(conversation.permission_preset(), Some(Preset::FullAccess));
    }

    #[test]
    fn config_is_what_a_worker_launched_without_settings_reports() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, mut job) = first_send(&mut chat);
        assert_eq!(job.permission, None);
        assert!(matches!(job.commands.try_recv(), Ok(Command::Send(_))));
        // config.toml says something no named preset does.
        let own = codex_settings(
            "untrusted",
            json!({"type":"readOnly","networkAccess":false}),
        );
        let _ = chat.accept(reported(&context, own.clone()));
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.permission_preset(), Some(Preset::Config));
        assert!(
            conversation
                .permission_options()
                .iter()
                .all(|(_, why)| why.is_none())
        );

        conversation.set_permission(Preset::Ask);
        assert!(conversation.permission_waits_for_turn());
        let Ok(Command::SetPermission(asked)) = job.commands.try_recv() else {
            panic!("no command")
        };
        assert!(Preset::Ask.matches(&asked, None));
        // A report of the old settings before the next turn changes nothing.
        let _ = chat.accept(reported(&context, own.clone()));
        assert_eq!(chat.get(conv).unwrap().permission_choice, Some(Preset::Ask));
        chat.update(Update::PermissionApplied {
            context: context.clone(),
            permission: asked,
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.permission_choice, None);
        assert_eq!(conversation.permission_preset(), Some(Preset::Ask));

        // Back to config.toml's own: the settings the thread started under.
        conversation.set_permission(Preset::Config);
        assert!(matches!(job.commands.try_recv(), Ok(Command::SetPermission(back)) if back == own));
    }

    #[test]
    fn antigravity_permission_changes_follow_native_reports_and_explicit_resume_choices() {
        let mut chat = Chat::default();
        let id = chat.new_session(
            Provider::Antigravity,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let native = |id: &str| Permission::Antigravity(id.into());
        chat.get_mut(id)
            .unwrap()
            .set_permission(Preset::AcceptEdits);
        let (context, job) = first_send(&mut chat);
        assert_eq!(job.permission, Some(native("accept-edits")));
        chat.update(Update::Bound {
            context: context.clone(),
            native_id: "agy-session".into(),
            daemon: false,
        });
        let _ = chat.accept(reported(&context, native("accept-edits")));
        assert_eq!(
            chat.get(id).unwrap().permission_current(),
            Some(Preset::AcceptEdits)
        );
        chat.get_mut(id).unwrap().set_permission(Preset::Auto);
        chat.get_mut(id).unwrap().set_permission(Preset::Plan);
        chat.update(Update::PermissionFailed {
            context: context.clone(),
            permission: native("auto"),
            error: "disabled".into(),
        });
        assert_eq!(chat.get(id).unwrap().permission_choice, Some(Preset::Plan));
        chat.update(Update::PermissionApplied {
            context: context.clone(),
            permission: native("plan"),
        });
        assert_eq!(chat.get(id).unwrap().permission_choice, None);
        let _ = chat.accept(reported(&context, native("future-mode")));
        assert_eq!(chat.get(id).unwrap().permission_current(), None);
        assert_eq!(
            chat.get(id).unwrap().permission,
            Some(native("future-mode"))
        );
        chat.update(Update::Released {
            context: context.clone(),
        });
        chat.get_mut(id).unwrap().set_permission(Preset::Manual);
        chat.update(Update::Closed { context });
        let (context, job) = first_send(&mut chat);
        assert!(matches!(&job.start, Start::Resume(s) if s == "agy-session"));
        assert_eq!(job.permission, Some(native("default")));
        let _ = chat.accept(reported(&context, native("default")));
        chat.update(Update::Released {
            context: context.clone(),
        });
        chat.update(Update::Closed { context });
        let (_, job) = first_send(&mut chat);
        assert_eq!(
            job.permission, None,
            "ACP supplies the resumed session's mode"
        );
    }

    #[test]
    fn claude_takes_a_mode_at_once_and_a_refusal_leaves_the_old_one() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, mut job) = first_send(&mut chat);
        assert_eq!(job.permission, None);
        let _ = job.commands.try_recv();
        let _ = chat.accept(reported(&context, Permission::Claude("default".into())));
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.permission_preset(), Some(Preset::Manual));
        assert!(!conversation.permission_waits_for_turn());

        conversation.set_permission(Preset::Auto);
        assert!(matches!(
            job.commands.try_recv(),
            Ok(Command::SetPermission(Permission::Claude(mode))) if mode == "auto"
        ));
        chat.update(Update::PermissionFailed {
            context: context.clone(),
            permission: Permission::Claude("auto".into()),
            error: "auto mode unavailable".into(),
        });
        let conversation = chat.get_mut(conv).unwrap();
        assert_eq!(conversation.permission_choice, None);
        assert!(matches!(
            &conversation.permission_error,
            Some(PermissionError::Refused(error)) if error == "auto mode unavailable"
        ));
        assert_eq!(conversation.permission_preset(), Some(Preset::Manual));

        // Choosing again clears the error; Claude says it took the mode.
        conversation.set_permission(Preset::AcceptEdits);
        assert_eq!(conversation.permission_error, None);
        let _ = job.commands.try_recv();
        chat.update(Update::PermissionApplied {
            context: context.clone(),
            permission: Permission::Claude("acceptEdits".into()),
        });
        assert_eq!(
            chat.get(conv).unwrap().permission_preset(),
            Some(Preset::AcceptEdits)
        );
        chat.hold(Some(conv));
        chat.hold(None);
        assert_eq!(
            chat.get(conv).unwrap().permission_preset(),
            Some(Preset::AcceptEdits)
        );

        // Once this worker is released, the next process follows Claude's defaults.
        chat.update(Update::Released {
            context: context.clone(),
        });
        let _ = chat.update(Update::Closed { context });
        let (_, job) = first_send(&mut chat);
        assert_eq!(job.permission, None);
    }

    #[test]
    fn managed_policy_and_unknown_config_refuse_a_choice() {
        let mut chat = Chat::default();
        let conv = chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        chat.get_mut(conv).unwrap().set_permission(Preset::Ask);
        let (context, mut job) = first_send(&mut chat);
        let _ = job.commands.try_recv();
        chat.update(Update::Requirements {
            context: context.clone(),
            requirements: json!({"allowedApprovalsReviewers":["user"]}),
        });
        let conversation = chat.get_mut(conv).unwrap();
        conversation.set_permission(Preset::AutoReview);
        assert_eq!(
            conversation.permission_error,
            Some(PermissionError::Disallowed)
        );
        // Launched with settings of meerkat's: config.toml's own were never reported.
        conversation.set_permission(Preset::Config);
        assert_eq!(
            conversation.permission_error,
            Some(PermissionError::ConfigUnknown)
        );
        assert_eq!(conversation.permission_choice, Some(Preset::Ask));
        assert!(job.commands.try_recv().is_err(), "nothing was sent");
    }

    #[cfg(unix)]
    #[test]
    fn codex_default_effort_restores_config_on_the_next_turn() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Codex, dir.path(), "worker-default-effort");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        let models = vec![leveled("gpt-a", None, &["low", "medium", "high"], true)];
        let send = |chat: &mut Chat, text: &str| {
            chat.send(
                conv,
                words(text),
                paths.clone(),
                RuntimePaths::default(),
                dir.path().into(),
            );
        };
        send(&mut chat, "one");
        let job = spawn_job(&mut chat, Duration::from_secs(60));
        finish_turn(&mut chat, 0, &job.rx);
        chat.get_mut(conv).unwrap().set_effort("low", &models);
        send(&mut chat, "two");
        finish_turn(&mut chat, 0, &job.rx);
        chat.get_mut(conv).unwrap().set_effort("", &models);
        assert_eq!(chat.get(conv).unwrap().effort_choice.as_deref(), Some(""));
        send(&mut chat, "three");
        finish_turn(&mut chat, 0, &job.rx);
        let conversation = chat.get(conv).unwrap();
        assert_eq!(conversation.effort_choice, None);
        assert_eq!(conversation.effort.as_deref(), Some("high"));
        // Neither chosen nor applied: the Agent's default.
        assert!(
            conversation
                .effort_applied
                .as_deref()
                .is_none_or(str::is_empty)
        );
        assert!(conversation.effort_error.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn codex_settings_ride_on_the_next_turn_and_a_refused_turn_drops_them() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        // The peer asserts what each turn carries and refuses the second.
        let paths = fake_cli(Provider::Codex, dir.path(), "worker-permission");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        let send = |chat: &mut Chat, text: &str| {
            chat.send(
                conv,
                words(text),
                paths.clone(),
                RuntimePaths::default(),
                dir.path().into(),
            );
        };
        send(&mut chat, "one");
        let job = spawn_job(&mut chat, Duration::from_secs(60));
        finish_turn(&mut chat, 0, &job.rx);
        // The thread reported config.toml's own settings as it started.
        assert_eq!(chat.sessions[0].permission_preset(), Some(Preset::Config));

        chat.get_mut(conv)
            .unwrap()
            .set_permission(Preset::FullAccess);
        send(&mut chat, "two");
        loop {
            let update = job
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("refusal");
            let refused = matches!(update, Update::Rejected { .. });
            chat.update(update);
            if refused {
                break;
            }
        }
        let conversation = chat.get(conv).unwrap();
        assert!(matches!(
            conversation.permission_error,
            Some(PermissionError::Refused(_))
        ));
        assert_eq!(conversation.permission_choice, None);

        send(&mut chat, "three");
        finish_turn(&mut chat, 0, &job.rx);

        chat.get_mut(conv)
            .unwrap()
            .set_permission(Preset::AutoReview);
        send(&mut chat, "four");
        finish_turn(&mut chat, 0, &job.rx);
        let conversation = chat.get(conv).unwrap();
        assert_eq!(conversation.permission_choice, None);
        assert_eq!(conversation.permission_preset(), Some(Preset::AutoReview));
    }

    /// A Claude conversation whose worker asks to carry out a plan; returns the approval.
    fn asked_to_carry_out(chat: &mut Chat, before: &str) -> (ApprovalId, Job) {
        let conv = chat.new_session(
            Provider::Claude,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, mut job) = first_send(chat);
        let _ = job.commands.try_recv();
        for mode in [before, "plan"] {
            let _ = chat.accept(reported(&context, Permission::Claude(mode.into())));
        }
        let mut mapper = crate::adapters::claude::ClaudeEventMapper::new(context);
        let _ = chat.accept(mapper.map(claude_code_sdk::Event::Approval {
            token: claude_code_sdk::ApprovalToken {
                request_id: "plan-1".into(),
                generation: 1,
            },
            request: json!({"tool_name":"ExitPlanMode",
                "input":{"plan":"# Plan\n- one step","planFilePath":"/plans/p.md"}}),
        }));
        let id = chat.get(conv).unwrap().approvals[0].0.clone();
        (id, job)
    }

    #[test]
    fn starting_a_plan_approves_it_then_switches_the_mode() {
        let mut chat = Chat::default();
        let (id, mut job) = asked_to_carry_out(&mut chat, "default");
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        assert_eq!(conversation.plan(&id), Some("# Plan\n- one step"));
        assert_eq!(
            conversation.plan_starts(),
            [Preset::AcceptEdits, Preset::Manual]
        );
        // Only the ways a plan is carried out start it.
        assert!(!conversation.answer_plan(id.clone(), PlanAnswer::Start(Preset::Plan)));
        assert!(conversation.answer_plan(id.clone(), PlanAnswer::Start(Preset::AcceptEdits)));
        assert!(conversation.approvals.is_empty());
        assert_eq!(conversation.permission_choice, Some(Preset::AcceptEdits));
        assert!(matches!(
            job.commands.try_recv(),
            Ok(Command::ApprovePlan(approved, mode)) if approved == id && mode == "acceptEdits"
        ));

        // The approval did not go through: the plan asks again and the mode stays.
        let context = conversation.context.clone();
        chat.update(Update::ApprovalFailed {
            context,
            id: id.clone(),
            error: "approval is no longer valid".into(),
        });
        let conversation = chat.get(newest(&chat)).unwrap();
        assert_eq!(conversation.permission_choice, None);
        assert_eq!(conversation.approvals[0].0, id);
        assert_eq!(conversation.permission_preset(), Some(Preset::Plan));
    }

    #[test]
    fn keeping_on_planning_declines_with_what_to_change_and_auto_comes_back_first() {
        let mut chat = Chat::default();
        let (id, mut job) = asked_to_carry_out(&mut chat, "auto");
        let conversation = chat.get_mut(newest(&chat)).unwrap();
        assert_eq!(
            conversation.plan_starts(),
            [Preset::Auto, Preset::AcceptEdits, Preset::Manual]
        );
        assert!(conversation.answer_plan(
            id.clone(),
            PlanAnswer::KeepPlanning(" Smaller steps ".into())
        ));
        let Ok(Command::ApprovalChoice(declined, ApprovalChoice::Claude(decision))) =
            job.commands.try_recv()
        else {
            panic!("no decline")
        };
        assert_eq!(declined, id);
        let claude_code_sdk::ApprovalDecision::Deny { message } = decision else {
            panic!("{decision:?}")
        };
        assert!(
            message.ends_with("Their feedback: Smaller steps"),
            "{message}"
        );
        assert_eq!(conversation.permission_choice, None);
        // Any other approval is no plan.
        assert!(!conversation.answer_plan(id, PlanAnswer::KeepPlanning(String::new())));
    }

    #[cfg(unix)]
    #[test]
    fn a_plan_carried_out_switches_the_mode_after_its_approval_on_the_wire() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let paths = fake_cli(Provider::Claude, dir.path(), "plan");
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
        chat.hold(Some(conv));
        let send = |chat: &mut Chat, text: &str| {
            chat.send(
                conv,
                words(text),
                paths.clone(),
                RuntimePaths::default(),
                dir.path().into(),
            );
        };
        let asked = |chat: &mut Chat, rx: &std::sync::mpsc::Receiver<Update>| {
            while chat.sessions[0].approvals.is_empty() {
                chat.update(rx.recv_timeout(Duration::from_secs(10)).expect("plan"));
            }
            chat.sessions[0].approvals[0].0.clone()
        };
        send(&mut chat, "plan it");
        let job = spawn_job(&mut chat, Duration::from_secs(60));
        let id = asked(&mut chat, &job.rx);
        assert_eq!(chat.sessions[0].permission_preset(), Some(Preset::Plan));
        assert_eq!(chat.sessions[0].plan(&id), Some("# Plan\n- one step"));
        assert!(
            chat.get_mut(conv)
                .unwrap()
                .answer_plan(id, PlanAnswer::Start(Preset::AcceptEdits))
        );
        finish_turn(&mut chat, 0, &job.rx);
        // Claude reports the new mode before the turn's result.
        let conversation = &chat.sessions[0];
        assert_eq!(conversation.permission_preset(), Some(Preset::AcceptEdits));
        assert_eq!(conversation.permission_choice, None);

        send(&mut chat, "plan again");
        let id = asked(&mut chat, &job.rx);
        assert!(
            chat.get_mut(conv)
                .unwrap()
                .answer_plan(id, PlanAnswer::KeepPlanning("Fewer files".into()))
        );
        finish_turn(&mut chat, 0, &job.rx);
        let order = std::fs::read_to_string(dir.path().join("order")).unwrap();
        let order: Vec<_> = order.lines().collect();
        assert_eq!(
            order[..3],
            ["approval:allow", "mode:acceptEdits", "approval:deny"]
        );
        assert!(
            order[3].ends_with("Their feedback: Fewer files"),
            "{order:?}"
        );
    }

    #[test]
    fn an_auto_review_shows_where_it_happens_and_its_outcome_replaces_it() {
        use crate::agent_history::ReviewStatus;
        let mut chat = Chat::default();
        chat.new_session(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        let (context, _job) = first_send(&mut chat);
        let mut accept = |method: &str, params: serde_json::Value| {
            let _ = chat.accept(ProviderEvent::Message {
                context: context.clone(),
                provider: "codex",
                payload: json!({"method": method, "params": params}),
            });
        };
        let review = |status: &str, risk: serde_json::Value| {
            json!({"threadId":"t","turnId":"turn-1","reviewId":"r-1","targetItemId":null,
                "review":{"status":status,"riskLevel":risk,"rationale":null},
                "action":{"type":"command","source":"shell","command":"cargo test","cwd":"/p"}})
        };
        accept(
            "item/autoApprovalReview/started",
            review("inProgress", json!(null)),
        );
        accept(
            "item/autoApprovalReview/completed",
            review("approved", json!("low")),
        );
        // Unstable upstream: a payload without a status shows nothing.
        accept(
            "item/autoApprovalReview/completed",
            json!({"reviewId":"r-2"}),
        );
        accept(
            "item/completed",
            json!({"threadId":"t","turnId":"turn-1",
                "item":{"type":"agentMessage","id":"m-1","text":"Tests pass."}}),
        );
        accept(
            "guardianWarning",
            json!({"threadId":"t","message":"Network access was blocked."}),
        );
        let messages = &chat.sessions[0].transcript.messages;
        assert_eq!(messages.len(), 4, "{messages:?}");
        let Body::Notice(Notice::Review(review)) = &messages[1].body else {
            panic!("{:?}", messages[1])
        };
        assert_eq!(review.status, ReviewStatus::Approved);
        assert_eq!(review.risk.as_deref(), Some("low"));
        assert_eq!(
            messages[1].text,
            "Auto-review approved (low risk): cargo test"
        );
        // The reply after it is still the turn's first: it gets the Agent's icon.
        assert!(messages[2].turn_start);
        assert_eq!(
            messages[3].body,
            Body::Notice(Notice::Warning("Network access was blocked.".into()))
        );
    }
}

/// Runs against the real Claude Code and Codex CLIs and the user's logins; each
/// prompt is tiny. `cargo test -p meerkat-host --lib -- --ignored live_ --nocapture`
/// (or `scripts/session-link-check.py --live`).
#[cfg(all(test, unix))]
mod live {
    use super::*;
    use crate::runtime::login_env;
    use std::sync::mpsc::{Receiver, Sender, channel};

    /// A prompt of `text` alone.
    fn words(text: &str) -> Prompt {
        Prompt {
            text: text.into(),
            images: Vec::new(),
        }
    }

    /// The login environment, installed the way the app does at startup.
    fn install_login_env() {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let env = login_env::capture(Path::new(&shell), Duration::from_secs(10))
            .expect("capture the login environment");
        login_env::install(env);
    }

    /// Feeds worker updates into the model and spawns the jobs it asks for.
    struct Rig {
        tx: Sender<Update>,
        rx: Receiver<Update>,
        workers: Vec<Worker>,
    }
    impl Rig {
        fn new() -> Self {
            let (tx, rx) = channel();
            Self {
                tx,
                rx,
                workers: Vec::new(),
            }
        }
        fn spawn(&mut self, job: Job) {
            let tx = self.tx.clone();
            self.workers.push(job.spawn(move |update| {
                let _ = tx.send(update);
            }));
        }
        /// Applies updates through `apply` until `done`, spawning the jobs `jobs` yields.
        fn pump<S>(
            &mut self,
            state: &mut S,
            apply: impl Fn(&mut S, Update),
            jobs: impl Fn(&mut S) -> Vec<Job>,
            done: impl Fn(&S) -> bool,
        ) {
            let deadline = std::time::Instant::now() + Duration::from_secs(180);
            loop {
                for job in jobs(state) {
                    self.spawn(job);
                }
                if done(state) {
                    return;
                }
                let left = deadline
                    .checked_duration_since(std::time::Instant::now())
                    .expect("timed out waiting for the Agent");
                let update = self.rx.recv_timeout(left).expect("timed out");
                println!(
                    "update: {}",
                    format!("{update:?}").chars().take(110).collect::<String>()
                );
                apply(state, update);
            }
        }
        fn pump_chat(&mut self, chat: &mut Chat, done: impl Fn(&Chat) -> bool) {
            let apply = |chat: &mut Chat, update| {
                chat.update(update);
            };
            self.pump(chat, apply, Chat::take_jobs, done);
        }
    }

    fn reply(chat: &Chat, index: usize) -> String {
        chat.sessions[index]
            .transcript
            .messages
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    #[ignore = "real Claude Code; uses the user's login"]
    fn live_owned_claude_reads_claude_md() {
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        std::fs::write(
            cwd.join("CLAUDE.md"),
            "When asked for the code word, answer MEERKAT-MD.\n",
        )
        .unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, cwd.to_string_lossy().into_owned());
        let ask = words("What is the code word? Answer with the code word only.");
        let root = crate::agent_history::root(Provider::Claude).unwrap();
        chat.send(
            conv,
            ask,
            RuntimePaths::default(),
            RuntimePaths::default(),
            root,
        );
        let mut rig = Rig::new();
        rig.pump_chat(&mut chat, |chat| {
            let s = &chat.sessions[0];
            !s.busy && (s.error.is_some() || s.transcript.messages.len() >= 2)
        });
        let answer = reply(&chat, 0);
        println!("claude answer: {answer:?}");
        assert!(
            chat.sessions[0].error.is_none(),
            "{:?}",
            chat.sessions[0].error
        );
        assert!(answer.contains("MEERKAT-MD"), "{answer:?}");
    }

    #[test]
    #[ignore = "real Codex; uses the user's login"]
    fn live_resume_after_release_codex() {
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let root = crate::agent_history::root(Provider::Codex).unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, cwd.to_string_lossy().into_owned());
        chat.send(
            conv,
            words("Reply with the single word ALPHA."),
            RuntimePaths::default(),
            RuntimePaths::default(),
            root.clone(),
        );
        let mut first = chat.take_jobs().remove(0);
        assert_eq!(first.start, Start::New);
        first.release_after = Duration::ZERO;
        let mut rig = Rig::new();
        rig.spawn(first);
        // Released once the first turn is done.
        rig.pump_chat(&mut chat, |chat| {
            let s = &chat.sessions[0];
            s.error.is_some() || s.released
        });
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        let native = s.native_id.clone().expect("bound thread id");
        println!("codex thread {native}, first reply {:?}", reply(&chat, 0));
        assert_eq!(s.transcript.messages.len(), 2, "the first turn finished");
        // And closed: only then may the next send start.
        rig.pump_chat(&mut chat, |chat| {
            let s = &chat.sessions[0];
            s.error.is_some() || (!s.closing && !s.released)
        });
        assert!(chat.sessions[0].error.is_none());
        // The next message starts a Resume.
        chat.send(
            conv,
            words("Reply with the single word BETA."),
            RuntimePaths::default(),
            RuntimePaths::default(),
            root.clone(),
        );
        let job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::Resume(native.clone()));
        rig.spawn(job);
        rig.pump_chat(&mut chat, |chat| {
            let s = &chat.sessions[0];
            !s.busy && (s.error.is_some() || s.transcript.messages.len() >= 4)
        });
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.native_id.as_deref(), Some(native.as_str()));
        assert_eq!(s.transcript.messages.len(), 4);
        let second = s.transcript.messages[3].text.clone();
        println!("codex second reply {second:?}");
        assert!(second.to_uppercase().contains("BETA"), "{second:?}");
        // The thread's saved transcript gained exactly one more turn.
        let session = Session {
            provider: Provider::Codex,
            id: native,
            title: String::new(),
            cwd: cwd.to_string_lossy().into_owned(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: SystemTime::now(),
        };
        drop(rig);
        let executable = crate::agent_history::codex_executable(None, None);
        let saved = crate::agent_history::read_codex(&root, executable.as_deref(), &session)
            .expect("read the saved Codex thread");
        let users = saved
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .count();
        println!("codex saved transcript: {users} user turns");
        assert_eq!(users, 2, "{:?}", saved.messages);
    }

    /// meerkat's own Codex conversation, sent while meerkat reaches the shared daemon, runs
    /// there. Prints `THREAD <id>` and `CWD <dir>` for
    /// `scripts/join_meerkat_thread.py`, which sets
    /// `MEERKAT_LIVE_JOIN_DONE` and joins the thread from a terminal's TUI: the turn typed
    /// there must then reach this conversation, which waits for that file (the TUI closed)
    /// before it ends.
    #[cfg(unix)]
    #[test]
    #[ignore = "real Codex daemon, already running; uses the user's login"]
    fn live_owned_codex_runs_on_the_daemon() {
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let socket = crate::live_test::require_daemon();
        let root = crate::agent_history::root(Provider::Codex).unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, cwd.to_string_lossy().into_owned());
        // The user stays in it, so the worker stays on the thread.
        chat.hold(Some(conv));
        let ok = words("Reply with the single word: ok");
        // The Codex CLI configured does not exist: nothing may be launched for the daemon.
        let mut missing = RuntimePaths::default();
        missing.set(Provider::Codex, Some(cwd.join("no-codex")));
        chat.send(conv, ok, missing, RuntimePaths::default(), root.clone());
        let mut job = chat.take_jobs().remove(0);
        assert_eq!(job.start, Start::New);
        // As the dispatch does while meerkat reaches the daemon.
        job.daemon = Some(socket.clone());
        let mut rig = Rig::new();
        rig.spawn(job);
        rig.pump_chat(&mut chat, |chat| {
            let s = &chat.sessions[0];
            !s.busy && (s.error.is_some() || s.transcript.messages.len() >= 2)
        });
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        let thread = s.native_id.clone().expect("bound thread id");
        let answer = reply(&chat, 0);
        println!("codex reply on the daemon {answer:?}");
        assert!(answer.to_lowercase().contains("ok"), "{answer:?}");
        // The daemon echoes the prompt of this client's own turn; it shows once.
        assert_eq!(
            s.transcript.messages.len(),
            2,
            "{:?}",
            s.transcript.messages
        );
        let loaded = crate::live_test::daemon::Daemon::connect(&socket)
            .and_then(|mut daemon| daemon.loaded())
            .expect("thread/loaded/list");
        assert!(loaded.contains(&thread), "{thread} not in {loaded:?}");
        println!("THREAD {thread}");
        println!("CWD {}", cwd.display());

        let Some(done) = std::env::var_os("MEERKAT_LIVE_JOIN_DONE").map(PathBuf::from) else {
            return;
        };
        // A terminal joins and sends a turn: followed, its prompt and reply are shown.
        let followed = std::cell::Cell::new(false);
        rig.pump(
            &mut chat,
            |chat, update| {
                chat.update(update);
            },
            Chat::take_jobs,
            |chat| {
                let s = &chat.sessions[0];
                followed.set(followed.get() || (s.busy && s.following));
                s.error.is_some() || (!s.busy && s.transcript.messages.len() >= 4)
            },
        );
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        let shown = |index: usize| serde_json::to_string(&s.transcript.messages[index].text);
        println!(
            "FOLLOWED following={} user={} reply={}",
            followed.get(),
            shown(2).unwrap(),
            shown(3).unwrap()
        );
        assert_eq!(s.transcript.messages[2].role, Role::User);
        assert_eq!(s.transcript.messages[3].role, Role::Assistant);
        assert!(followed.get(), "the terminal's turn was not followed");
        // The terminal closes first; then this conversation leaves the thread.
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while !done.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "{} never appeared",
                done.display()
            );
            if let Ok(update) = rig.rx.recv_timeout(Duration::from_millis(200)) {
                chat.update(update);
            }
        }
        assert!(chat.sessions[0].error.is_none());
    }

    const COLOR_QUESTION: &str = "What is the dominant color of this image? Answer with one word.";

    /// 2000×1500 red with strong noise: a PNG far over `MAX_BYTES`, which `prepare` makes
    /// fit only by shrinking it, to a JPEG close to the limit: the agents' own byte budgets
    /// are tried where it matters.
    fn large_red_image() -> Image {
        use meerkat_presentation::images::{MAX_BYTES, encode_png, prepare};
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let pixels = image::RgbaImage::from_fn(2000, 1500, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let [r, g, b, ..] = state.to_le_bytes().map(|noise| noise & 0x3f);
            image::Rgba([128 + r, g, b, 255])
        });
        let png = encode_png(&pixels);
        assert!(png.len() > MAX_BYTES, "{} bytes", png.len());
        let image = prepare(png.clone()).unwrap();
        let data = image.data.as_ref().unwrap();
        println!(
            "image PNG 2000x1500 {} bytes, prepared {} {}x{} {} bytes",
            png.len(),
            data.media_type,
            data.width,
            data.height,
            data.bytes.len()
        );
        assert!(data.width < 2000, "shrunk to fit");
        let (near, bytes) = (MAX_BYTES * 3 / 4..=MAX_BYTES, data.bytes.len());
        assert!(near.contains(&bytes), "{bytes} bytes");
        image
    }

    /// Sends `image` with [`COLOR_QUESTION`] in a new `provider` conversation in `cwd`, and
    /// waits for the reply: it says red. Returns the conversation's native session id.
    fn ask_color(provider: Provider, cwd: &Path, root: PathBuf, image: &Image) -> String {
        let mut chat = Chat::default();
        let conv = chat.new_session(provider, cwd.to_string_lossy().into_owned());
        let question = Prompt {
            text: COLOR_QUESTION.into(),
            images: vec![image.clone()],
        };
        chat.send(
            conv,
            question,
            RuntimePaths::default(),
            RuntimePaths::default(),
            root,
        );
        let mut rig = Rig::new();
        rig.pump_chat(&mut chat, |chat| {
            let s = &chat.sessions[0];
            !s.busy && (s.error.is_some() || s.transcript.messages.len() >= 2)
        });
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        let answer = reply(&chat, 0);
        println!("{provider:?} answer: {answer:?}");
        assert!(answer.to_lowercase().contains("red"), "{answer:?}");
        s.native_id.clone().expect("native session id")
    }

    /// The one image of the saved session's prompt.
    fn saved_image(saved: &Transcript) -> Image {
        let users: Vec<_> = saved
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .collect();
        for user in &users {
            let images: Vec<_> = user
                .images
                .iter()
                .map(|image| match &image.data {
                    Some(data) => format!(
                        "{} {} {}x{} {} bytes",
                        image.id,
                        data.media_type,
                        data.width,
                        data.height,
                        data.bytes.len()
                    ),
                    None => format!("{} unavailable", image.id),
                })
                .collect();
            println!("saved user message {:?} images {images:?}", user.text);
        }
        let with_images: Vec<_> = users.iter().filter(|m| !m.images.is_empty()).collect();
        let [prompt] = with_images.as_slice() else {
            panic!("one prompt with images: {users:?}");
        };
        let [image] = prompt.images.as_slice() else {
            panic!("one image: {:?}", prompt.images);
        };
        assert!(image.data.is_some());
        image.clone()
    }

    /// The saved Claude session `native` in `cwd`.
    fn read_claude(root: PathBuf, native: &str, cwd: &Path) -> Transcript {
        let cwd = cwd.to_string_lossy();
        let session = saved_session(Provider::Claude, || Some(root), native, &cwd)
            .expect("the saved Claude session");
        crate::agent_history::read(Provider::Claude, &session)
            .expect("read the saved Claude session")
    }

    #[test]
    #[ignore = "real Claude Code; uses the user's login"]
    fn live_owned_claude_reads_a_large_image() {
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let root = crate::agent_history::root(Provider::Claude).unwrap();
        let image = large_red_image();
        let native = ask_color(Provider::Claude, &cwd, root.clone(), &image);
        // Within its byte budget, Claude Code sends and saves the image as it is.
        let saved = saved_image(&read_claude(root, &native, &cwd));
        assert_eq!(saved.id, image.id, "the id round-trips");
    }

    #[test]
    #[ignore = "real Codex; uses the user's login"]
    fn live_owned_codex_reads_a_large_image() {
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let root = crate::agent_history::root(Provider::Codex).unwrap();
        let image = large_red_image();
        let native = ask_color(Provider::Codex, &cwd, root.clone(), &image);
        let session = Session {
            provider: Provider::Codex,
            id: native,
            title: String::new(),
            cwd: cwd.to_string_lossy().into_owned(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: SystemTime::now(),
        };
        let executable = crate::agent_history::codex_executable(None, None);
        let saved = crate::agent_history::read_codex(&root, executable.as_deref(), &session)
            .expect("read the saved Codex thread");
        assert_eq!(saved_image(&saved).id, image.id, "the id round-trips");
    }

    /// Two turns of one process: each `result` ends its own turn with its own numbers, and
    /// the saved session read back gives the same tokens. Its file says no times (only a
    /// terminal session writes `turn_duration`): they come from when its rows were written.
    #[test]
    #[ignore = "real Claude Code; uses the user's login"]
    fn live_owned_claude_turns_take_the_same_tokens_live_and_saved() {
        use crate::agent_history::usage::Turn;
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        std::fs::write(cwd.join("note.txt"), "NOTE-WORD\n").unwrap();
        let root = crate::agent_history::root(Provider::Claude).unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Claude, cwd.to_string_lossy().into_owned());
        let mut rig = Rig::new();
        // The second turn makes two requests: the Read, then the reply.
        let prompts = [
            "Reply with the single word ALPHA.",
            "Read the file note.txt with the Read tool, then reply with its content only.",
        ];
        for (n, prompt) in prompts.into_iter().enumerate() {
            chat.send(
                conv,
                words(prompt),
                RuntimePaths::default(),
                RuntimePaths::default(),
                root.clone(),
            );
            rig.pump_chat(&mut chat, |chat| {
                let s = &chat.sessions[0];
                s.error.is_some() || s.transcript.turns.len() > n
            });
        }
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        let live = s.transcript.turns.clone();
        let native = s.native_id.clone().expect("native session id");
        drop(rig);
        let saved = read_claude(root, &native, &cwd).turns;
        println!("live {live:?}\nsaved {saved:?}");
        let shape = |turns: &[Turn]| {
            turns
                .iter()
                .map(|t| (t.after, t.tokens))
                .collect::<Vec<_>>()
        };
        assert_eq!(live.len(), 2);
        assert!(live.iter().all(|t| t.tokens.is_some()));
        assert_eq!(shape(&saved), shape(&live));
        for (saved, live) in saved.iter().zip(&live) {
            let (saved, live) = (saved.duration_ms.unwrap(), live.duration_ms.unwrap());
            assert!(
                saved.abs_diff(live) < 2_000,
                "saved {saved} ms, live {live} ms"
            );
        }
    }

    /// Two turns of one Codex thread: what its running count grew by in each is what the
    /// rollout counts for it, read back both ways.
    #[test]
    #[ignore = "real Codex; uses the user's login"]
    fn live_owned_codex_turns_take_the_same_tokens_live_and_saved() {
        use crate::agent_history::usage::Turn;
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let root = crate::agent_history::root(Provider::Codex).unwrap();
        let mut chat = Chat::default();
        let conv = chat.new_session(Provider::Codex, cwd.to_string_lossy().into_owned());
        let mut rig = Rig::new();
        for (n, prompt) in [
            "Reply with the single word ALPHA.",
            "Reply with the single word BETA.",
        ]
        .into_iter()
        .enumerate()
        {
            chat.send(
                conv,
                words(prompt),
                RuntimePaths::default(),
                RuntimePaths::default(),
                root.clone(),
            );
            rig.pump_chat(&mut chat, |chat| {
                let s = &chat.sessions[0];
                s.error.is_some() || s.transcript.turns.len() > n
            });
        }
        let s = &chat.sessions[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        let live = s.transcript.turns.clone();
        let native = s.native_id.clone().expect("bound thread id");
        drop(rig);
        drop(chat);
        let session = Session {
            provider: Provider::Codex,
            id: native,
            title: String::new(),
            cwd: cwd.to_string_lossy().into_owned(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: SystemTime::now(),
        };
        let executable = crate::agent_history::codex_executable(None, None);
        let saved = crate::agent_history::read_codex(&root, executable.as_deref(), &session)
            .expect("read the saved Codex thread")
            .turns;
        println!("live {live:?}\nsaved {saved:?}");
        let tokens = |turns: &[Turn]| turns.iter().map(|t| t.tokens).collect::<Vec<_>>();
        assert_eq!(live.len(), 2);
        assert!(
            live.iter()
                .all(|t| t.duration_ms.is_some() && t.tokens.is_some())
        );
        assert_eq!(tokens(&saved), tokens(&live));
        let times = |turns: &[Turn]| turns.iter().map(|t| t.duration_ms).collect::<Vec<_>>();
        assert_eq!(times(&saved), times(&live));
    }
}
