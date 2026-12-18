//! The Host half of meerkat: the Agents' conversations, the session history, what runs
//! elsewhere, what waits for the user, the phone's remote control and the plugins that report
//! to meerkat. Its clients, the desktop and the phone, ask it over the protocol (requests
//! applied by [`HostCore::apply`], see [`crate::application`]), and its own work reports back
//! ([`Input`]).

pub(crate) mod control;
pub(crate) mod input;
mod remote;
pub mod settings;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod worktrees;

pub(crate) use input::Input;
pub use remote::RemoteState;
pub use settings::HostSettings;

use crate::agent_chat::ConversationId;
use crate::integrations::{Agent, AutoUpdate, IntegrationJob, Status, Task};
use crate::language::Locale;
use crate::session_marks::Mark;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// Whether the login-shell environment has been read yet. Runtime detection,
/// history loading and agent launches wait until it leaves `Pending`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginEnvStatus {
    Pending,
    Ready,
    /// Capture failed; the process environment is used instead. Holds the reason.
    Fallback(String),
}

/// What the receiver of hook reports on `link.sock` needs (see [`HostCore::take_link_start`]).
pub struct LinkStart {
    pub socket: PathBuf,
}

/// A read of the file a link points to, run off the Host thread, for a protocol client's
/// preview.
pub(crate) struct FileRead {
    pub id: u64,
    pub target: String,
    pub base: String,
    pub home: Option<PathBuf>,
    pub kind: FileReadKind,
}

/// What a file read is for, and what it reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileReadKind {
    /// A protocol client's preview: unparsed ([`Input::FilePreviewRead`], `id` the Host's
    /// ticket), for the client to parse.
    Preview,
    /// A protocol client's read of the image file a preview links to
    /// ([`Input::FilePreviewImageRead`], `id` the Host's ticket).
    Image,
}

/// An import of projects from other Agents, run off the Host thread.
pub(crate) struct ImportJob {
    /// The Agents to import from, in the order they are imported.
    pub sources: Vec<crate::projects::ProjectSource>,
    agy_root: Option<PathBuf>,
    pub codex_roots: crate::agent_history::CodexRoots,
    pub listed: crate::projects::ProjectList,
    pub home: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub temp: Vec<PathBuf>,
    pub locale: Locale,
}

impl ImportJob {
    /// Screens each source against the list and what the sources before it gave.
    pub(crate) fn run(self, claude_json: Option<&std::path::Path>) -> Input {
        let mut listed = self.listed.clone();
        let results = self
            .sources
            .iter()
            .map(|&source| {
                let imported = self.candidates(source, claude_json).map(|candidates| {
                    crate::projects::screen(
                        candidates,
                        &listed,
                        self.home.as_deref(),
                        self.documents.as_deref(),
                        &self.temp,
                        |path| {
                            std::fs::canonicalize(path)
                                .ok()
                                .filter(|path| path.is_dir())
                                .map(|path| crate::projects::plain_path(&path.to_string_lossy()))
                        },
                    )
                });
                if let Ok(imported) = &imported {
                    for path in &imported.paths {
                        listed.add(path);
                    }
                }
                (source, imported)
            })
            .collect();
        Input::ProjectsImported(results)
    }

    fn candidates(
        &self,
        source: crate::projects::ProjectSource,
        claude_json: Option<&std::path::Path>,
    ) -> Result<Vec<String>, String> {
        use crate::{agent_history::CodexRoots, projects::ProjectSource};
        match source {
            ProjectSource::Claude => claude_json.map_or_else(
                || {
                    Err(self
                        .locale
                        .text(
                            "The Claude config file is unavailable",
                            "无法找到 Claude 的配置文件",
                        )
                        .to_owned())
                },
                crate::projects::claude_registered,
            ),
            ProjectSource::Antigravity => {
                let root = self.agy_root.as_deref().ok_or_else(|| {
                    self.locale
                        .text(
                            "The agy config directory is unavailable",
                            "无法找到 agy 的配置目录",
                        )
                        .to_owned()
                })?;
                crate::agent_history::antigravity_cli::project_roots(root)
            }
            ProjectSource::Codex => match &self.codex_roots {
                CodexRoots::Roots(roots) => Ok(roots.clone()),
                CodexRoots::Loading => Err(self
                    .locale
                    .text(
                        "Codex history is still loading; try again shortly",
                        "Codex 历史还在加载，请稍后再试",
                    )
                    .to_owned()),
                CodexRoots::Unavailable => Err(self
                    .locale
                    .text(
                        "Codex projects are unavailable: Codex app-server could not be reached",
                        "无法读取 Codex 项目：Codex app-server 不可用",
                    )
                    .to_owned()),
            },
        }
    }
}

/// The last message of `transcript` when it is the Agent's, which a finished turn's
/// notification starts with; empty when the turn ended without a reply.
fn last_reply(transcript: &crate::agent_history::Transcript) -> String {
    let last = transcript.messages.last();
    last.filter(|message| message.role == crate::agent_history::Role::Assistant)
        .map_or_else(String::new, |message| message.text.clone())
}

/// How meerkat's own conversation `chat` ended its turn, as the notification list says it:
/// failed, saying why, else done, with its last reply.
fn turn_end_notice(
    chat: &crate::agent_chat::Conversation,
    locale: crate::language::Locale,
) -> (crate::attention::Kind, String) {
    use crate::attention::Kind;
    match &chat.error {
        Some(error) => (Kind::Failed, error.text(locale)),
        None => (Kind::TurnDone, last_reply(&chat.transcript)),
    }
}

/// What an approval of meerkat's own conversation asks: a question or an approval, and
/// the notification's summary.
fn own_asked(tool: &str, input: &serde_json::Value) -> (crate::attention::Kind, String) {
    use crate::attention::{Kind, own_approval_summary};
    let kind = if crate::agent_chat::approval::asks_questions(tool) {
        Kind::Question
    } else {
        Kind::Approval
    };
    (kind, own_approval_summary(tool, input))
}

/// What `chat` still asks: its latest approval, read back from the description it shows
/// (the tool, then its input as JSON on the next line).
fn still_asked(chat: &crate::agent_chat::Conversation) -> Option<(crate::attention::Kind, String)> {
    let (_, description) = chat.approvals.last()?;
    let (tool, input) = description.split_once('\n').unwrap_or((description, ""));
    Some(own_asked(
        tool,
        &serde_json::from_str(input).unwrap_or_default(),
    ))
}

/// What a Codex session last asked to use, and where its hooks last placed it, from its
/// `PreToolUse` / `PermissionRequest` reports: what its thread on the shared daemon is
/// listed with when the daemon says it waits (see [`HostCore::follow_daemon_waits`]).
#[derive(Default)]
pub(crate) struct CodexAsked {
    summary: String,
    /// The last place a report was located at; `None` until one was. Only reports that
    /// may list are located (`attention::may_raise`): the others leave it.
    location: Option<crate::attention::Location>,
}

/// What a thread on Codex's shared daemon waits for: an approval before an answer when
/// it asks for both.
fn daemon_wait(status: &codex_app_server::ThreadStatus) -> Option<crate::attention::Kind> {
    use crate::attention::Kind;
    use codex_app_server::ThreadStatus;
    match status {
        ThreadStatus::Active { approval: true, .. } => Some(Kind::Approval),
        ThreadStatus::Active { input: true, .. } => Some(Kind::Question),
        _ => None,
    }
}

/// Per Agent ([`Agent::index`]), whether this platform has its reporting plugin. On
/// Windows all providers use the shared forwarder.
pub(crate) fn integrations_supported() -> [bool; Agent::ALL.len()] {
    [cfg!(any(target_os = "macos", target_os = "linux", windows)); Agent::ALL.len()]
}

// The Host's own uses; clients take it from `meerkat_presentation::paths`.
pub(crate) use meerkat_presentation::paths::same_dir;

/// `provider`'s session `id` saved in `file`, as a listing describes it; without a title,
/// in `cwd`, when the file cannot say (not written yet, unreadable).
fn described(
    provider: crate::runtime::Provider,
    id: &str,
    file: PathBuf,
    cwd: &str,
) -> crate::agent_history::Session {
    use crate::agent_history::{Origin, Session, session_file};
    let id = id.to_owned();
    match session_file(provider, &file) {
        Some(session) => Session { id, ..session },
        None => Session {
            provider,
            id,
            title: String::new(),
            cwd: cwd.to_owned(),
            source: None,
            source_raw: None,
            origin: Origin::File(file),
            updated: std::time::UNIX_EPOCH,
        },
    }
}

/// What the Host starts with.
pub struct CoreOptions {
    /// Where the session marks and the remote thread's files are kept.
    pub config_dir: PathBuf,
    /// The per-user directory of `link.sock`.
    pub user_dir: PathBuf,
    pub settings: HostSettings,
    /// Why `settings` could not be read, if so; they are then the defaults, and the file is
    /// left as it is until the user changes a setting.
    pub settings_error: Option<String>,
    /// The user's documents folder, which holds the folders of conversations without a
    /// project.
    pub documents: Option<PathBuf>,
    /// The system's temp folders, whose sessions have no project either.
    pub temp_dirs: Vec<PathBuf>,
    pub locale: Locale,
    /// Where Meerkat creates git worktrees (`<root>/<id>/<repository>`).
    pub worktree_root: PathBuf,
}

/// The Host: what meerkat runs and knows of the Agents' sessions, apart from any window.
///
/// Its state is the Host's own: clients read it and act on it over the protocol. The fields
/// declared twice are public only with the `test-support` feature, for tests that set up or
/// read the Host directly; otherwise they are private to the crate.
pub struct HostCore {
    #[cfg(feature = "test-support")]
    pub login_env: LoginEnvStatus,
    #[cfg(not(feature = "test-support"))]
    pub(crate) login_env: LoginEnvStatus,
    pub(crate) login_env_requested: bool,
    #[cfg(feature = "test-support")]
    pub agent_chat: crate::agent_chat::Chat,
    #[cfg(not(feature = "test-support"))]
    pub(crate) agent_chat: crate::agent_chat::Chat,
    /// The plan usage of the account each Agent is logged in with, as last read.
    pub(crate) account_usage: crate::account_usage::AccountUsages,
    #[cfg(feature = "test-support")]
    pub agent_history: crate::agent_history::Browser,
    #[cfg(not(feature = "test-support"))]
    pub(crate) agent_history: crate::agent_history::Browser,
    /// Sessions running in other processes, as last reported by the live watcher. Shared
    /// with what copies it, as the other `Arc`s here are.
    #[cfg(feature = "test-support")]
    pub live: Arc<crate::live::LiveSnapshot>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) live: Arc<crate::live::LiveSnapshot>,
    /// Codex's shared daemon as last reported by its watcher: whether meerkat reaches it,
    /// and the threads loaded on it.
    #[cfg(feature = "test-support")]
    pub daemon: Arc<crate::daemon::DaemonSnapshot>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) daemon: Arc<crate::daemon::DaemonSnapshot>,
    /// When each session in `live` and thread on `daemon` was first reported: the date of
    /// one the listing lacks, which `now` would change on every catalog publish.
    pub(crate) live_since:
        Arc<std::collections::HashMap<crate::session_marks::Key, std::time::SystemTime>>,
    pub(crate) live_watch_requested: bool,
    /// Sessions waiting for the user, and what they waited for; in memory only.
    #[cfg(feature = "test-support")]
    pub attention: crate::attention::Attention,
    #[cfg(not(feature = "test-support"))]
    pub(crate) attention: crate::attention::Attention,
    /// Timers of Codex approvals for the app to start.
    pub(crate) attention_timers: Vec<crate::attention::Arm>,
    /// See [`CodexAsked`]; dropped when the session ends.
    pub(crate) codex_asked: std::collections::HashMap<crate::session_marks::Key, CodexAsked>,
    /// The per-user directory of `link.sock`, which `main` sets to the single-instance one;
    /// until then the config directory, so a Host made elsewhere (tests) stays in it.
    pub(crate) user_dir: PathBuf,
    pub(crate) link_requested: bool,
    pub(crate) remote_requested: bool,
    pub(crate) remote_commands: Vec<crate::remote::RemoteCommand>,
    /// Remote control: what the remote thread last reported.
    #[cfg(feature = "test-support")]
    pub remote: RemoteState,
    #[cfg(not(feature = "test-support"))]
    pub(crate) remote: RemoteState,
    /// Per-Agent platform support, indexed by Agent::index() (see
    /// [`integrations_supported`]).
    #[cfg(feature = "test-support")]
    pub integrations_supported: [bool; Agent::ALL.len()],
    #[cfg(not(feature = "test-support"))]
    pub(crate) integrations_supported: [bool; Agent::ALL.len()],
    /// What each Agent's reporting plugin is (see [`Agent::index`]); `None` until checked.
    #[cfg(feature = "test-support")]
    pub integrations: [Option<Status>; Agent::ALL.len()],
    #[cfg(not(feature = "test-support"))]
    pub(crate) integrations: [Option<Status>; Agent::ALL.len()],
    /// Agents with an install or removal running.
    #[cfg(feature = "test-support")]
    pub integration_busy: [bool; Agent::ALL.len()],
    #[cfg(not(feature = "test-support"))]
    pub(crate) integration_busy: [bool; Agent::ALL.len()],
    #[cfg(feature = "test-support")]
    pub integration_jobs: Vec<IntegrationJob>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) integration_jobs: Vec<IntegrationJob>,
    /// Replaces both providers' config directories, so tests never touch the real ones
    /// (see [`HostOptions::provider_root`](crate::host::HostOptions::provider_root)).
    #[cfg(feature = "test-support")]
    pub provider_root_override: Option<PathBuf>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) provider_root_override: Option<PathBuf>,
    /// The user's documents folder, which holds the folders of conversations without a
    /// project (see [`crate::agent_chat::make_scratch`]); `None` in tests unless set.
    #[cfg(feature = "test-support")]
    pub documents: Option<PathBuf>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) documents: Option<PathBuf>,
    /// The system's temp folders, whose sessions have no project either
    /// (see [`crate::agent_chat::projectless`]); empty in tests unless set.
    pub(crate) temp_dirs: Arc<[PathBuf]>,
    pub(crate) runtime_results: [Option<Result<crate::runtime::ResolvedRuntime, String>>; 3],
    pub(crate) host_tool_results: [Option<
        Result<
            crate::runtime::host_tools::ResolvedHostTool,
            crate::runtime::host_tools::HostToolError,
        >,
    >; 3],
    pub(crate) runtime_busy: bool,
    pub(crate) runtime_requested: bool,
    pub(crate) runtime_generation: u64,
    #[cfg(feature = "test-support")]
    pub remote_catalog_revision: u64,
    #[cfg(not(feature = "test-support"))]
    pub(crate) remote_catalog_revision: u64,
    /// An authenticated phone is connected; see [`Self::list_watched`].
    pub(crate) remote_online: bool,
    pub(crate) codex_titles: Arc<std::collections::HashMap<String, String>>,
    #[cfg(feature = "test-support")]
    pub remote_control_epoch: String,
    #[cfg(not(feature = "test-support"))]
    pub(crate) remote_control_epoch: String,
    #[cfg(feature = "test-support")]
    pub remote_inputs: Vec<control::RemoteInput>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) remote_inputs: Vec<control::RemoteInput>,
    pub(crate) peer_resources: crate::remote::peer::attachments::Resources,
    pub(crate) remote_attachments: crate::remote::attachments::Store,
    pub(crate) remote_approval_reviews: std::collections::BTreeMap<String, control::ApprovalReview>,
    /// The receipts of the changes each device's ids were carried out for: the newest, each
    /// with a digest of what a retry must repeat.
    pub(crate) remote_receipts: control::Receipts,
    #[cfg(feature = "test-support")]
    pub marks: Arc<crate::session_marks::Marks>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) marks: Arc<crate::session_marks::Marks>,
    /// Why the marks could not be read or saved; shown in Settings and the sidebar.
    pub(crate) marks_error: Option<String>,
    /// Automatic marks are saved after a successful load or an explicit archive edit.
    pub(crate) marks_autosave: bool,
    /// The folders the user keeps as projects.
    pub(crate) projects: Arc<crate::projects::ProjectList>,
    /// Why the project list could not be read or saved.
    pub(crate) projects_error: Option<String>,
    /// The git worktrees Meerkat created.
    pub(crate) worktrees: Arc<crate::worktrees::Worktrees>,
    /// Why the worktree records could not be read or saved.
    pub(crate) worktrees_error: Option<String>,
    /// Whether changes to the records are saved: not while a file that failed to load is
    /// still there (see [`HostCore::change_worktrees`]).
    pub(crate) worktrees_autosave: bool,
    /// Where Meerkat creates git worktrees.
    pub(crate) worktree_root: PathBuf,
    /// Worktree creations, removals and checks no thread has started yet (see
    /// [`HostCore::take_worktree_jobs`]).
    worktree_jobs: Vec<worktrees::WorktreeJob>,
    /// Ids of the worktree records whose folder existed at the last check.
    pub(crate) worktree_present: Arc<std::collections::BTreeSet<String>>,
    /// Where removing each worktree stands.
    pub(crate) worktree_removals:
        Arc<std::collections::BTreeMap<String, crate::worktrees::Removal>>,
    /// The latest worktree check; an older one's result is dropped.
    pub(crate) worktree_check_generation: u64,
    /// The latest generation whose check came back.
    pub(crate) worktree_checked: u64,
    /// First messages parked until their conversation's worktree exists, by conversation.
    worktree_waiting: std::collections::HashMap<ConversationId, worktrees::Waiting>,
    /// Whether automatic additions are saved: not while a file that failed to load is
    /// still there (see [`HostCore::change_projects`]).
    pub(crate) projects_autosave: bool,
    /// Listed project folders that no longer exist, as the last check found.
    pub(crate) project_gone: Arc<std::collections::BTreeSet<String>>,
    /// A project import runs.
    pub(crate) project_importing: bool,
    pub(crate) project_check_requested: bool,
    /// The generation of the latest folder check; an older one's answer is dropped.
    project_check_generation: u64,
    /// An import the user asked for that no thread has started yet.
    project_import_requested: Option<Vec<crate::projects::ProjectSource>>,
    /// The user's home folder, which cannot be a project.
    pub(crate) home: Option<PathBuf>,
    /// File reads protocol clients asked for that no thread has started yet.
    pub(crate) file_reads: Vec<FileRead>,
    /// The language of the Host's own texts.
    pub(crate) locale: Locale,
    #[cfg(feature = "test-support")]
    pub settings: HostSettings,
    #[cfg(not(feature = "test-support"))]
    pub(crate) settings: HostSettings,
    /// Why the settings could not be read or saved; shown in Settings.
    #[cfg(feature = "test-support")]
    pub settings_error: Option<String>,
    #[cfg(not(feature = "test-support"))]
    pub(crate) settings_error: Option<String>,
    /// Automatic detection may save settings after a successful load or an explicit edit.
    settings_autosave: bool,
    /// Since when the settings wait to be saved (see [`save_delay`](Self::save_delay)).
    settings_dirty_since: Option<Instant>,
    /// Where the session marks and the remote thread's files are kept.
    #[cfg(feature = "test-support")]
    pub config_dir: PathBuf,
    #[cfg(not(feature = "test-support"))]
    pub(crate) config_dir: PathBuf,
    /// Protocol connections and what is theirs alone (see [`crate::application`]).
    pub(crate) clients: crate::application::Clients,
    /// The persistent business identity replies carry; see [`crate::application`].
    pub(crate) host_id: meerkat_protocol::view::HostId,
    /// Why the Host ID could not be read or saved; this run then answers with a temporary one.
    pub(crate) host_id_error: Option<String>,
    /// The program version the handshake reports; the embedding executable sets it
    /// (see [`HostOptions::service_version`](crate::host::HostOptions::service_version)).
    pub(crate) service_version: String,
    /// Run under the OS service manager (see
    /// [`HostOptions::supervised`](crate::host::HostOptions::supervised)).
    pub(crate) supervised: bool,
    /// The Host's service registration (see
    /// [`HostOptions::service`](crate::host::HostOptions::service)).
    pub(crate) service: Option<Arc<dyn crate::host::ServiceControl>>,
    /// Whether an outdated Agent plugin is updated without asking (see
    /// [`HostOptions::updates_integrations`](crate::host::HostOptions::updates_integrations)).
    pub(crate) updates_integrations: bool,
    /// At most one owner Git request runs on this Host at a time.
    pub(crate) github_slots: std::sync::Arc<tokio::sync::Semaphore>,
    pub(crate) github_cache: std::sync::Arc<crate::github::RepoCache>,
    pub(crate) workspace_request: Option<crate::application::WorkspaceRequest>,
    /// A service call is out (see [`crate::application`]'s `service_ops`).
    pub(crate) service_busy: Arc<std::sync::atomic::AtomicBool>,
    /// The settings' revision for clients (see [`crate::application::settings`]).
    pub(crate) settings_revision: crate::application::settings::SettingsRevision,
    /// Saved settings that wait for a restart; none of today's settings do.
    pub(crate) settings_pending: Option<HostSettings>,
    /// What clients last saw of the settings, which the revision follows.
    pub(crate) settings_projected: meerkat_protocol::view::HostSettings,
    /// The maintenance lease, when one is granted (see [`crate::application::management`]).
    pub(crate) maintenance: crate::application::Maintenance,
    /// The revisions of the remote management resources clients read and change against.
    pub(crate) remote_revisions: crate::application::RemoteRevisions,
    /// The pairing a protocol client started, which only it reads or cancels.
    pub(crate) pairing_flow: Option<crate::application::PairingFlow>,
    /// The time the maintenance lease runs on; tests set it by hand, else the system's.
    pub(crate) clock: Option<Instant>,
    /// The history refresh a protocol client asked for last.
    pub(crate) antigravity_dirty: std::collections::BTreeSet<usize>,
    pub(crate) antigravity_writing: bool,
    pub(crate) history_job: Option<crate::application::HistoryJob>,
    /// The runtime detection a protocol client asked for last.
    pub(crate) runtime_job: Option<crate::application::HistoryJob>,
    /// What each subscription was last told (see `application::publication`).
    pub(crate) publications: crate::application::Publications,
    /// The Forks protocol clients wait to make (see [`crate::application::DeferredFork`]).
    pub(crate) deferred_forks: Vec<crate::application::DeferredFork>,
    /// Protocol clients' reads answered once done off this thread (see
    /// `application::deferred`).
    pub(crate) deferred_reads: crate::application::DeferredReads,
    /// The transcripts other processes write that clients subscribe to (see
    /// `application::transcripts`).
    pub(crate) followed_transcripts: crate::application::FollowedTranscripts,
    /// The worktree check or removal a protocol client asked for last.
    pub(crate) worktree_job: Option<crate::application::WorktreeJobRecord>,
    /// The project import a protocol client asked for last.
    pub(crate) import_job: Option<crate::application::ImportJobRecord>,
    /// The plugin install, trust or removal a protocol client asked for last.
    pub(crate) integration_job: Option<crate::application::IntegrationJobRecord>,
    /// Why each Agent's last install, trust or removal failed, by [`Agent::index`].
    pub(crate) integration_errors: [Option<String>; Agent::ALL.len()],
    /// Last diagnostics from the background integration check.
    pub(crate) hook_health: [crate::integrations::HookHealth; Agent::ALL.len()],
    /// What the Host's own last change of each Agent's plugin came to, by [`Agent::index`],
    /// until a change of it is asked or ends: no client job reports it.
    pub(crate) integration_updates: [Option<crate::integrations::AutoUpdate>; Agent::ALL.len()],
}

impl HostCore {
    pub fn new(options: CoreOptions) -> Self {
        let CoreOptions {
            config_dir,
            user_dir,
            settings,
            settings_error,
            documents,
            temp_dirs,
            locale,
            worktree_root,
        } = options;
        let mut agent_history = crate::agent_history::Browser::new();
        if config_dir
            .join(crate::agent_history::antigravity::DIRECTORY)
            .is_dir()
        {
            agent_history.load_antigravity();
        }
        agent_history.set_hide_claude_imports(settings.codex.hide_claude_imports);
        let (host_id, host_id_error) = match crate::application::load_host_id(&config_dir) {
            Ok(id) => (id, None),
            Err(error) => {
                log::error!("Host ID unavailable, answering with a temporary one: {error}");
                let temporary = format!("unsaved-{}", crate::remote::protocol::random_token(16));
                (
                    meerkat_protocol::view::HostId::new(temporary).expect("a valid ID"),
                    Some(error),
                )
            }
        };
        let settings_projected = crate::application::settings::project(&settings);
        let mut core = Self {
            clients: Default::default(),
            publications: Default::default(),
            host_id,
            host_id_error,
            service_version: env!("CARGO_PKG_VERSION").into(),
            supervised: false,
            service: None,
            updates_integrations: true,
            github_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(8)),
            github_cache: Default::default(),
            workspace_request: None,
            service_busy: Default::default(),
            remote_catalog_revision: 0,
            remote_online: false,
            codex_titles: Default::default(),
            remote_control_epoch: crate::remote::protocol::random_token(16),
            remote_receipts: Default::default(),
            remote_approval_reviews: Default::default(),
            remote_inputs: Vec::new(),
            peer_resources: Default::default(),
            remote_attachments: Default::default(),
            marks: Default::default(),
            marks_error: None,
            marks_autosave: true,
            projects: Default::default(),
            projects_error: None,
            worktrees: Default::default(),
            worktrees_error: None,
            worktrees_autosave: true,
            worktree_root,
            worktree_jobs: Vec::new(),
            worktree_present: Default::default(),
            worktree_removals: Default::default(),
            worktree_check_generation: 0,
            worktree_checked: 0,
            worktree_waiting: Default::default(),
            projects_autosave: true,
            project_gone: Default::default(),
            project_importing: false,
            project_check_requested: true,
            project_check_generation: 0,
            project_import_requested: None,
            home: dirs::home_dir(),
            file_reads: Vec::new(),
            login_env: LoginEnvStatus::Pending,
            login_env_requested: true,
            agent_chat: crate::agent_chat::Chat::default(),
            account_usage: Default::default(),
            agent_history,
            live: Default::default(),
            daemon: Default::default(),
            live_since: Default::default(),
            live_watch_requested: true,
            attention: Default::default(),
            user_dir,
            attention_timers: Vec::new(),
            codex_asked: Default::default(),
            link_requested: true,
            remote: RemoteState::default(),
            remote_requested: true,
            remote_commands: Vec::new(),
            integrations_supported: integrations_supported(),
            integrations: Default::default(),
            hook_health: Default::default(),
            integration_busy: Default::default(),
            integration_jobs: Vec::new(),
            provider_root_override: None,
            documents,
            temp_dirs: temp_dirs.into(),
            runtime_results: [None, None, None],
            host_tool_results: [None, None, None],
            runtime_busy: false,
            runtime_requested: true,
            runtime_generation: 0,
            locale,
            settings,
            settings_autosave: settings_error.is_none(),
            settings_error,
            settings_dirty_since: None,
            config_dir,
            settings_revision: crate::application::settings::SettingsRevision(1),
            settings_pending: None,
            settings_projected,
            maintenance: Default::default(),
            remote_revisions: Default::default(),
            pairing_flow: None,
            clock: None,
            antigravity_dirty: Default::default(),
            antigravity_writing: false,
            history_job: None,
            runtime_job: None,
            deferred_forks: Vec::new(),
            deferred_reads: Default::default(),
            followed_transcripts: Default::default(),
            worktree_job: None,
            import_job: None,
            integration_job: None,
            integration_errors: Default::default(),
            integration_updates: Default::default(),
        };
        if core.settings_error.is_none() && core.settings.remote.enabled {
            if let Some(peer) = &core.settings.remote.peer {
                core.remote_command(crate::remote::RemoteCommand::ConfigurePeer(
                    Some(peer.clone()),
                    false,
                ));
            } else {
                core.remote_commands
                    .push(crate::remote::RemoteCommand::PeerSetupRequired);
            }
        }
        // A file that failed to load is left untouched until the user adds, imports or
        // removes a project (see `change_projects`); a missing one loads as empty.
        match crate::projects::ProjectList::load(&core.projects_path()) {
            Ok(projects) => core.projects = Arc::new(projects),
            Err(e) => {
                core.projects_error = Some(core.projects_message(&e));
                core.projects_autosave = false;
            }
        }
        // Likewise a worktrees file that failed to load is never overwritten.
        match crate::worktrees::Worktrees::load(&core.worktrees_path()) {
            Ok(worktrees) => core.worktrees = Arc::new(worktrees),
            Err(e) => {
                core.worktrees_error = Some(core.worktrees_message(&e));
                core.worktrees_autosave = false;
            }
        }
        // A file that failed to load is left untouched until the user archives or
        // unarchives a session (see `change_marks`); a missing one loads as empty.
        match crate::session_marks::Marks::load(&core.marks_path()) {
            Ok(marks) => core.marks = Arc::new(marks),
            Err(e) => {
                core.marks_error = Some(core.marks_message(&e));
                core.marks_autosave = false;
            }
        }
        core
    }
    /// The derived questions over what the Host holds (see [`crate::view::Facts`]).
    pub(crate) fn facts(&self) -> crate::view::Facts<'_, crate::agent_chat::Conversation> {
        let history = &self.agent_history;
        crate::view::Facts {
            chats: &self.agent_chat.sessions,
            sessions: &history.sessions,
            project_list: &self.projects,
            worktrees: &self.worktrees,
            project_gone: &self.project_gone,
            live: &self.live,
            daemon: &self.daemon,
            marks: &self.marks,
            live_since: &self.live_since,
            codex_titles: &self.codex_titles,
            documents: self.documents.as_deref(),
            temp_dirs: &self.temp_dirs,
        }
    }
    /// What follows a change the application layer made directly: the phone's catalog is
    /// published again when the change is one it lists, then [`settle`](Self::settle).
    pub(crate) fn after_change(&mut self, republishes: bool) {
        if republishes {
            self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
        }
        self.settle();
        self.note_settings_revision();
    }
    /// One detection at a time: a request meanwhile joins the one running.
    pub(crate) fn detect_runtimes(&mut self) {
        if !self.runtime_busy {
            self.runtime_requested = true;
        }
    }
    /// Starts importing the folders the sources know, unless an import runs already.
    pub(crate) fn request_project_import(&mut self, sources: Vec<crate::projects::ProjectSource>) {
        if !self.project_importing {
            self.project_importing = true;
            self.project_import_requested = Some(sources);
        }
    }
    /// Takes in what the Host's own work reports, then what follows from any change (see
    /// [`settle`](Self::settle)).
    pub(crate) fn input(&mut self, input: Input) {
        if input.republishes() {
            self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
        }
        // A new listing may name the saved session of the conversation the user is in; the
        // folder check follows each history refresh.
        let listed = matches!(
            input,
            Input::AgentHistoryLoaded(crate::agent_history::Loaded::List(..))
        );
        self.project_check_requested |= listed;
        self.observe_remote_input(&input);
        self.run_input(input);
        self.settle();
        if listed {
            self.reread_held();
        }
        self.note_settings_revision();
    }
    /// The settings changed: they are saved soon (see [`save_delay`](Self::save_delay)).
    fn settings_changed(&mut self) {
        // An explicit edit may recover defaults after a load error.
        self.settings_autosave = true;
        self.settings_dirty_since = Some(Instant::now());
    }
    /// Queue a detected runtime change when automatic settings saves are enabled.
    fn settings_found(&mut self) {
        if self.settings_autosave {
            self.settings_dirty_since = Some(Instant::now());
        }
    }
    /// Whether a project import runs.
    pub(crate) fn project_import_running(&self) -> bool {
        self.project_importing
    }
    /// Whether a worktree is being created, removed or checked.
    pub(crate) fn worktree_job_running(&self) -> bool {
        !self.worktree_jobs.is_empty()
            || self
                .worktree_removals
                .values()
                .any(|removal| matches!(removal, crate::worktrees::Removal::Running))
            || self
                .agent_chat
                .sessions
                .iter()
                .any(|chat| !chat.dropped && chat.worktree_creating())
    }
    /// The settings were just saved whole: nothing waits to be, and a file that failed to
    /// load has been replaced on purpose.
    pub(crate) fn settings_saved(&mut self) {
        self.settings_dirty_since = None;
        self.settings_autosave = true;
        self.settings_error = None;
    }
    /// What follows from settings a client changed; `before` is what ran until now.
    pub(crate) fn settings_applied(&mut self, before: &HostSettings) {
        if before.codex.hide_claude_imports != self.settings.codex.hide_claude_imports {
            self.agent_history
                .set_hide_claude_imports(self.settings.codex.hide_claude_imports);
        }
        if before.runtime_paths != self.settings.runtime_paths {
            self.runtime_generation = self.runtime_generation.wrapping_add(1);
            self.runtime_results = [None, None, None];
        }
        if before.remote.enabled != self.settings.remote.enabled {
            self.set_remote_enabled(self.settings.remote.enabled);
            if before.remote.peer.is_none()
                && self.settings.remote.peer.is_some()
                && let Some(crate::remote::RemoteCommand::ConfigurePeer(_, provision)) =
                    self.remote_commands.last_mut()
            {
                *provision = true;
            }
        } else if before.remote.peer != self.settings.remote.peer && self.settings.remote.enabled {
            self.remote_command(crate::remote::RemoteCommand::ConfigurePeer(
                self.settings.remote.peer.clone(),
                before.remote.peer.is_none(),
            ));
        }
        self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
    }
    /// How long until the settings are to be saved; `None` when nothing waits.
    pub(crate) fn save_delay(&self) -> Option<Duration> {
        self.settings_dirty_since
            .map(|t| Duration::from_millis(250).saturating_sub(t.elapsed()))
    }
    /// Saves the settings as the Host stops: whether some waited to be saved, or why they
    /// could not be. A file that failed to load and was not changed on purpose is left as is.
    pub(crate) fn flush_for_shutdown(&mut self) -> Result<bool, String> {
        if self.settings_dirty_since.is_none() {
            return Ok(false);
        }
        self.flush();
        match &self.settings_error {
            Some(error) => Err(error.clone()),
            None => Ok(true),
        }
    }
    /// Saves the settings now if they wait to be.
    pub(crate) fn flush(&mut self) {
        if self.settings_dirty_since.take().is_some() {
            match self.settings.save(&self.config_dir) {
                Ok(()) => {
                    log::debug!("Host settings saved to {}", self.config_dir.display());
                    self.settings_error = None;
                }
                Err(e) => {
                    log::error!(
                        "Cannot save host settings at {}: {e}",
                        self.config_dir.display()
                    );
                    self.settings_error = Some(e);
                }
            }
        }
    }
    /// What follows every client request and input: the queues go on, history is listed when
    /// due, the conversation the user is in keeps its process, and clients' subscriptions
    /// follow what runs elsewhere.
    pub(crate) fn settle(&mut self) {
        self.note_worktree_owners();
        self.advance_queues();
        self.schedule_history();
        // Whatever changed a client's view or presence, the conversation it is in keeps its
        // process and the one left may release it.
        self.hold_viewed();
        // Clients' subscriptions follow what runs elsewhere too.
        self.follow_transcripts();
    }
    /// The conversation the user is in keeps its process and the one left may release it
    /// (see [`held_conversation`](Self::held_conversation)); entered, its finished turns are
    /// seen.
    pub(crate) fn hold_viewed(&mut self) {
        let viewing = self.held_conversation();
        let entered = self.agent_chat.hold(viewing);
        if entered
            && let Some(key) = viewing
                .and_then(|id| self.agent_chat.get(id))
                .and_then(|c| Some((c.provider, c.native_id.clone()?)))
        {
            self.mark_read(key);
        }
        // Entered, a conversation the Host no longer runs is read again: a terminal may
        // have continued it.
        if entered {
            self.reread_held();
        }
    }
    /// Reads the conversation the user is in again, unless the Host runs it; one of a thread
    /// on the shared daemon joins it there instead.
    fn reread_held(&mut self) {
        let Some(ConversationId(index)) = self.held_conversation() else {
            return;
        };
        if self.rejoin(index, false) {
            return;
        }
        if let Some(saved) = self.conversation_saved(index) {
            self.agent_chat.reread(index, saved);
        }
    }
    /// The conversation the user is in: the one a desktop client shows with its list open
    /// (of two, the earlier connection's). The notification list shows none, and a phone's
    /// view holds none.
    pub(crate) fn held_conversation(&self) -> Option<ConversationId> {
        use meerkat_protocol::view::ClientProfile;
        self.clients
            .iter()
            .filter(|c| c.context.profile == ClientProfile::Desktop)
            .filter(|c| c.list_open && !c.notifications_open)
            .filter_map(|c| {
                let index = self.conversation_index(c.view.as_ref()?)?;
                Some((c.context.connection_id, index))
            })
            .min()
            .map(|(_, index)| ConversationId(index))
    }
    /// Conversation `index` was answered: what it still asks is what waits now, else nothing
    /// does.
    pub(crate) fn note_answered(&mut self, index: usize) {
        use crate::attention::Location;
        let chat = &self.agent_chat.sessions[index];
        let Some(native) = chat.native_id.clone() else {
            return;
        };
        let key = (chat.provider, native);
        match still_asked(chat) {
            Some((kind, summary)) => {
                let (cwd, now) = (chat.session.cwd.clone(), std::time::SystemTime::now());
                self.attention
                    .raise(key, kind, summary, cwd, Location::Meerkat, now);
            }
            None => self.attention.settle(&key),
        }
    }
    /// Viewing a session sees its finished turns.
    pub(crate) fn mark_read(&mut self, key: crate::session_marks::Key) {
        self.attention.opened(&key);
        self.change_marks(key, Mark::Unread, false)
    }
    pub(crate) fn mark_unread(&mut self, key: crate::session_marks::Key) {
        self.change_marks(key, Mark::Unread, true)
    }
    fn run_input(&mut self, input: Input) {
        match input {
            Input::RemoteControl(job) => {
                if job.pending() {
                    job.execute(|device, request, allowance| {
                        if self
                            .preflight_mobile_control(device, &request, allowance)
                            .is_err()
                        {
                            crate::remote::control::Reply::Refused("resource_limit".into())
                        } else {
                            self.control(device, request)
                        }
                    });
                }
            }
            Input::AgentEvent(event) => {
                use crate::{attention::Location, domain::ProviderEvent};
                if let ProviderEvent::Message { payload, .. } = &event {
                    self.account_usage
                        .observe(payload, std::time::SystemTime::now());
                }
                self.claude_usage_activity(&event);
                let index = self.agent_chat.conversation_of(&event);
                let was_busy = index.is_some_and(|index| self.agent_chat.sessions[index].busy);
                let confirmed_local_turn = matches!(
                    event,
                    ProviderEvent::Message { .. } | ProviderEvent::TurnResult { .. }
                ) && index
                    .is_some_and(|index| self.agent_chat.sessions[index].running_local_turn());
                let asked = match &event {
                    ProviderEvent::ApprovalRequested {
                        tool_name, input, ..
                    } => Some(own_asked(tool_name, input)),
                    _ => None,
                };
                let withdrawn = matches!(event, ProviderEvent::ApprovalCancelled { .. });
                let turn_finished = matches!(
                    event,
                    ProviderEvent::TurnResult { .. }
                        | ProviderEvent::Failure { .. }
                        | ProviderEvent::ProcessExited { .. }
                );
                let unseen = self.agent_chat.accept(event);
                if turn_finished
                    && was_busy
                    && let Some(index) = index
                {
                    let chat = &self.agent_chat.sessions[index];
                    if !chat.busy {
                        self.account_usage
                            .want(chat.provider, true, std::time::SystemTime::now());
                    }
                    self.queue_antigravity_save(index);
                }
                // What meerkat's own conversation waits for, the user answers in meerkat.
                let locale = self.locale;
                if let Some(chat) = index.map(|index| &self.agent_chat.sessions[index])
                    && let Some(id) = chat.native_id.clone()
                {
                    let key = (chat.provider, id);
                    // An approval listed from the shared daemon's status (where its hooks
                    // placed it: its flag came first, or meerkat joined the thread after) reaches
                    // the conversation: its entry moves to meerkat, which shows it now and can
                    // answer it, and stays one entry.
                    let mut asked = asked;
                    if let Some((kind, summary)) = &asked
                        && self.on_daemon(key.0, &key.1)
                        && self
                            .attention
                            .relocate(&key, *kind, summary.clone(), Location::Meerkat)
                    {
                        asked = None;
                    }
                    // Withdrawn while another still waits: that one is what it asks now.
                    let still = withdrawn.then(|| still_asked(chat)).flatten();
                    let raised = asked.or(still).or_else(|| {
                        unseen.as_ref()?;
                        Some(turn_end_notice(chat, locale))
                    });
                    let cwd = chat.session.cwd.clone();
                    match raised {
                        Some((kind, summary)) => {
                            let now = std::time::SystemTime::now();
                            self.attention
                                .raise(key, kind, summary, cwd, Location::Meerkat, now);
                        }
                        // Withdrawn, or the turn ended in view: nothing waits.
                        None if withdrawn || (was_busy && !chat.busy) => {
                            self.attention.settle(&key)
                        }
                        None => {}
                    }
                }
                if confirmed_local_turn
                    && let Some(chat) = index.map(|index| &self.agent_chat.sessions[index])
                    && let Some(id) = chat.native_id.clone()
                {
                    self.change_marks((chat.provider, id), Mark::Managed, true);
                }
                if let Some(key) = unseen {
                    self.mark_unread(key);
                    self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
                }
            }
            Input::AgentUpdate(update) => {
                use crate::agent_chat::Update;
                self.claude_usage_update(&update);
                let spawned = matches!(update, Update::Spawned { .. });
                let resolved = match &update {
                    Update::ApprovalResolved { context, .. } => Some(context.clone()),
                    _ => None,
                };
                let bound = match &update {
                    Update::Bound { context, .. } => self
                        .agent_chat
                        .attempt_of(context)
                        .filter(|&index| self.agent_chat.sessions[index].native_id.is_none()),
                    _ => None,
                };
                if let Some(gone) = self.agent_chat.update(update) {
                    self.forget(gone);
                }
                if let Some(index) = bound {
                    self.queue_antigravity_save(index);
                }
                // The last answer landed: the conversation waits no more, even when another
                // answered before it landed was still taken for waiting.
                if let Some(chat) = resolved
                    .and_then(|context| self.agent_chat.attempt_of(&context))
                    .map(|index| &self.agent_chat.sessions[index])
                    && chat.approvals.is_empty()
                    && let Some(native) = chat.native_id.clone()
                {
                    self.attention.settle(&(chat.provider, native));
                }
                // A terminal may have opened the session before its pid was known.
                if spawned {
                    self.agent_chat.yield_to(&self.live.claude);
                }
            }
            Input::ModelsRead(provider, read) => self.agent_chat.models_read(provider, read),
            Input::AccountUsageRead(provider, read) => {
                self.account_usage
                    .read(provider, read, std::time::SystemTime::now());
            }
            Input::FilePreviewRead(ticket, preview) => self.preview_read(ticket, *preview),
            Input::FilePreviewImageRead(ticket, image) => self.preview_image_read(ticket, *image),
            Input::LiveChanged(snapshot) => self.live_changed(snapshot),
            Input::DaemonChanged(snapshot) => {
                let previous = std::mem::replace(&mut self.daemon, Arc::new(snapshot));
                self.date_live();
                self.follow_daemon_waits(&previous);
            }
            Input::CodexTitlesChanged(titles) => self.codex_titles = Arc::new(titles),
            Input::HistoryChanged(change, at) => {
                use crate::runtime::Provider;
                if change.claude {
                    self.agent_history.invalidate_before(Provider::Claude, at);
                }
                if change.agy {
                    self.agent_history
                        .invalidate_before(Provider::Antigravity, at);
                }
                if change.codex {
                    self.agent_history.invalidate_before(Provider::Codex, at);
                }
                if change.republish {
                    self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
                }
            }
            Input::RemoteOnline(online) => self.remote_online = online,
            Input::Hook(event) => {
                use crate::{
                    attention::{Location, approval_summary},
                    runtime::Provider,
                };
                let (provider, id) = &event.key;
                let hook = &event.hook;
                let name = hook["hook_event_name"].as_str().unwrap_or_default();
                #[cfg(any(windows, target_os = "linux"))]
                if let Ok(at) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                    self.hook_health[Agent::of(*provider).index()].record(name, at.as_secs());
                }
                // What a Codex session is about to use, and where, is kept for its thread on
                // the shared daemon to be listed with (see `follow_daemon_waits`). Kept
                // whoever runs it: on the daemon, hooks run in the daemon, for meerkat's
                // turns too. A thread may be listed there only once its rollout is written,
                // after its first reports.
                let asks = *provider == Provider::Codex
                    && matches!(name, "PreToolUse" | "PermissionRequest");
                if asks && hook["agent_id"].as_str().is_none() {
                    let asked = self.codex_asked.entry(event.key.clone()).or_default();
                    let tool = hook["tool_name"].as_str().unwrap_or_default();
                    asked.summary = approval_summary(tool, &hook["tool_input"]);
                    if event.location != Location::Unknown {
                        asked.location = Some(event.location.clone());
                    }
                } else if name == "SessionEnd" && hook["agent_id"].as_str().is_none() {
                    self.codex_asked.remove(&event.key);
                }
                // On the daemon its status says when the thread waits: no 6 s guess for an
                // approval, and a question waits for its flag too.
                if asks && self.on_daemon(*provider, id) {
                    return;
                }
                // meerkat's own process reports through its Agent events, though the
                // user's hooks run in it too; a session continued elsewhere reports here.
                if !self.runs(*provider, id) {
                    let now = std::time::SystemTime::now();
                    if let Some(arm) = self.attention.hook(event, now) {
                        self.attention_timers.push(arm);
                    }
                }
            }
            // A timer started before its thread was listed on the shared daemon (on its
            // first turn): the daemon's status says whether it waits.
            Input::AttentionDue(key, seq) => {
                if !self.on_daemon(key.0, &key.1) {
                    self.attention.due(&key, seq, std::time::SystemTime::now())
                }
            }
            Input::AgentHistoryLoaded(crate::agent_history::Loaded::Conversation(
                ticket,
                result,
            )) => self.agent_chat.reloaded(ticket, result),
            Input::AgentHistoryLoaded(crate::agent_history::Loaded::Detail(ticket, result)) => {
                self.transcript_read(ticket, result)
            }
            Input::AgentHistoryLoaded(loaded) => {
                self.agent_history.accept(loaded);
                if self.live.agy_running != self.agent_history.agy_running {
                    Arc::make_mut(&mut self.live).agy_running =
                        self.agent_history.agy_running.clone();
                    self.date_live();
                }
            }
            Input::TranscriptChanged(path) => self.followed_transcript_changed(&path),
            Input::ProjectsChecked(generation, gone) => {
                if generation == self.project_check_generation && *self.project_gone != gone {
                    self.project_gone = Arc::new(gone);
                }
            }
            Input::WorkspaceGit(result) => self.finish_workspace_request(*result),
            Input::ProjectsImported(results) => {
                let mut outcomes = Vec::new();
                self.change_projects(true, |list| {
                    let mut changed = false;
                    for (source, result) in results {
                        let result = result.map(|imported| {
                            let added = imported.paths.iter().filter(|p| list.add(p)).count();
                            changed |= added > 0;
                            // A path not added was listed while the import ran.
                            crate::projects::ImportCounts {
                                added,
                                already_listed: imported.already_listed + imported.paths.len()
                                    - added,
                                unavailable: imported.unavailable,
                            }
                        });
                        if let Err(error) = &result {
                            log::warn!("Importing projects from {source:?} failed: {error}");
                        }
                        outcomes.push(crate::projects::ImportOutcome { source, result });
                    }
                    changed
                });
                // A client's import keeps what it came to, whatever the desktop's dialog does.
                if let Some(job) = self.import_job.as_mut()
                    && job.outcomes.is_none()
                {
                    job.outcomes = Some(outcomes);
                    job.persistence_error = self.projects_error.clone();
                }
                self.project_importing = false;
            }
            Input::RuntimeDetected(provider, generation, result) => {
                if generation == self.runtime_generation {
                    let index = match provider {
                        crate::runtime::Provider::Codex => 0,
                        crate::runtime::Provider::Claude => 1,
                        crate::runtime::Provider::Antigravity => 2,
                    };
                    if self.settings.runtime_paths.get(provider).is_none() {
                        let path = result.as_ref().ok().map(|found| found.executable.clone());
                        if self.settings.runtime_cache.get(provider) != path.as_deref() {
                            self.settings.runtime_cache.set(provider, path);
                            self.settings_found();
                        }
                    }
                    let agent = Agent::of(provider);
                    if self.integrations_supported[agent.index()]
                        && !self.integration_busy[agent.index()]
                        && (result.is_ok() || agent == Agent::Antigravity)
                    {
                        // File-based hooks can be inspected and removed even after agy is gone.
                        let runtime = result
                            .as_ref()
                            .map(|found| found.executable.clone())
                            .unwrap_or_default();
                        self.integration_jobs.push(self.integration_job(
                            agent,
                            Task::Check,
                            runtime,
                        ));
                    }
                    self.runtime_results[index] = Some(result);
                }
            }
            Input::AntigravitySaved(index, result) => {
                self.antigravity_writing = false;
                match result {
                    Ok(session) => self.agent_history.record_antigravity(session),
                    Err(message) => {
                        if let Some(chat) = self.agent_chat.sessions.get_mut(index) {
                            chat.transcript.warning = Some(message);
                        }
                    }
                }
            }
            Input::HostToolDetected(tool, generation, result) => {
                if generation == self.runtime_generation {
                    self.host_tool_results[tool.index()] = Some(result);
                }
            }
            Input::RuntimeDetectionFinished => self.runtime_busy = false,
            Input::ForwarderDone(agent, error) => self.finish_integration(agent, error),
            Input::HookHealth(agent, health) => {
                // The Windows forwarder is shared; a repair affects every card.
                if cfg!(windows) {
                    for slot in &mut self.hook_health {
                        slot.forwarder = health.forwarder;
                    }
                }
                let slot = &mut self.hook_health[agent.index()];
                slot.received = slot.received.max(health.received);
                slot.forwarder = health.forwarder;
            }
            Input::IntegrationDone(agent, task, status, error) => {
                let index = agent.index();
                // What the Host did by itself shows until a change of the plugin is asked
                // or ends; a check that changed nothing leaves it.
                let own = match (task, &status, &error) {
                    (Task::Update, _, Some(error)) => Some(AutoUpdate::Failed(error.clone())),
                    (Task::Update, Status::Installed { .. }, None) => Some(AutoUpdate::Updated),
                    (Task::Update, Status::Outdated, None) => Some(AutoUpdate::StillOutdated),
                    (Task::Check, _, Some(error)) => {
                        Some(AutoUpdate::ForwarderFailed(error.clone()))
                    }
                    _ => None,
                };
                if own.is_some() || task != Task::Check {
                    self.integration_updates[index] = own;
                }
                // A check runs beside an install or removal without being one.
                if task != Task::Check {
                    self.finish_integration(agent, error);
                }
                // The plugin ships with Meerkat, and the user consented when installing it.
                // Only a check updates it, so an update that did not take is not retried.
                // The plugin is the user's, for every instance: only the default one, which
                // owns `meerkat-link`, updates it.
                let update =
                    self.updates_integrations && task == Task::Check && status == Status::Outdated;
                self.integrations[index] = Some(status);
                if update {
                    self.queue_integration(agent, Task::Update);
                }
            }
            Input::LoginEnvCaptured(result) => {
                self.login_env = match result {
                    Ok(()) => LoginEnvStatus::Ready,
                    Err(reason) => LoginEnvStatus::Fallback(reason),
                }
            }
            Input::Remote(event) => self.remote_event(event),
            Input::WorktreeCreated(conversation, record, created) => {
                self.worktree_created(conversation, record, created)
            }
            Input::WorktreesChecked(generation, present) => {
                if generation == self.worktree_check_generation {
                    self.worktree_checked = generation;
                    if *self.worktree_present != present {
                        self.worktree_present = Arc::new(present);
                    }
                }
            }
            Input::WorktreeRemoved(record, removed) => self.worktree_removed(record, removed),
        }
    }
    /// What runs in other processes changed: Claude Code terminals, held Codex threads.
    fn live_changed(&mut self, mut snapshot: crate::live::LiveSnapshot) {
        use crate::runtime::Provider;
        snapshot.agy_running = self.agent_history.agy_running.clone();
        let previous = std::mem::replace(&mut self.live, Arc::new(snapshot));
        self.date_live();
        self.agent_chat.yield_to(&self.live.claude);
        // A session that left has stopped, maybe killed without a word: what it
        // waited for elsewhere is past, while how its turn ended is still unseen.
        // meerkat's own processes are listed too, but their items wait for the
        // user still (an idle one is released unseen).
        let claude = previous.claude.iter();
        let codex = previous.codex.iter();
        let left = claude
            .map(|live| (Provider::Claude, live.session_id.clone()))
            .chain(codex.map(|live| (Provider::Codex, live.thread_id.clone())))
            .filter(|(provider, id)| self.live.status(*provider, id).is_none());
        for key in left {
            self.attention.vanished(&key);
        }
        self.keep_ended(&previous);
    }
    pub(crate) fn marks_path(&self) -> PathBuf {
        self.config_dir.join(crate::storage::FILE)
    }
    pub(crate) fn projects_path(&self) -> PathBuf {
        self.config_dir.join(crate::projects::FILE)
    }
    pub(crate) fn worktrees_path(&self) -> PathBuf {
        self.config_dir.join(crate::worktrees::FILE)
    }
    fn worktrees_message(&self, detail: &str) -> String {
        let lead = self
            .locale
            .text("Worktrees unavailable", "worktree 记录不可用");
        format!("{lead}: {detail}")
    }
    /// Applies `change` to the worktree records (true when it altered them) and saves only
    /// then; never while the file failed to load, so what is there is not overwritten.
    pub(crate) fn change_worktrees(
        &mut self,
        change: impl FnOnce(&mut crate::worktrees::Worktrees) -> bool,
    ) {
        if !change(Arc::make_mut(&mut self.worktrees)) || !self.worktrees_autosave {
            return;
        }
        self.worktrees_error = self
            .worktrees
            .save(&self.worktrees_path())
            .err()
            .map(|e| self.worktrees_message(&e));
    }
    fn projects_message(&self, detail: &str) -> String {
        let lead = self.locale.text("Projects unavailable", "项目列表不可用");
        format!("{lead}: {detail}")
    }
    pub(crate) fn project_refusal(&self, path: &str) -> Option<crate::projects::Refusal> {
        crate::projects::refusal(
            path,
            self.home.as_deref(),
            self.documents.as_deref(),
            &self.temp_dirs,
        )
    }
    /// Applies `change` to the project list (true when it altered it) and saves only then.
    /// If loading the project list failed, only an `explicit` change (the user adding or
    /// removing) replaces it, and from then on every change saves; automatic additions
    /// change what is shown only, as `change_marks` does. A change asks for a folder check.
    pub(crate) fn change_projects(
        &mut self,
        explicit: bool,
        change: impl FnOnce(&mut crate::projects::ProjectList) -> bool,
    ) {
        if !change(Arc::make_mut(&mut self.projects)) {
            return;
        }
        self.project_check_requested = true;
        self.projects_autosave |= explicit;
        if !self.projects_autosave {
            return;
        }
        self.projects_error = self
            .projects
            .save(&self.projects_path())
            .err()
            .map(|e| self.projects_message(&e));
    }
    pub(crate) fn take_project_import(&mut self) -> Option<ImportJob> {
        let sources = self.project_import_requested.take()?;
        Some(ImportJob {
            sources,
            agy_root: self.agy_cli_root(),
            codex_roots: self.agent_history.codex_project_roots(),
            listed: (*self.projects).clone(),
            home: self.home.clone(),
            documents: self.documents.clone(),
            temp: self.temp_dirs.to_vec(),
            locale: self.locale,
        })
    }
    /// The listed folders to check for existence and the check's generation, when a check
    /// is due. An empty list needs none: no folder is gone, at once. Only the start, a
    /// listing or a change of the list asks for a check, and each publishes a view anyway.
    pub(crate) fn take_project_check(&mut self) -> Option<(u64, Vec<String>)> {
        if !std::mem::take(&mut self.project_check_requested) {
            return None;
        }
        // A check still out answers for a list that is no longer.
        self.project_check_generation = self.project_check_generation.wrapping_add(1);
        if self.projects.paths().is_empty() {
            if !self.project_gone.is_empty() {
                self.project_gone = Default::default();
            }
            return None;
        }
        Some((
            self.project_check_generation,
            self.projects.paths().to_vec(),
        ))
    }
    pub(crate) fn marks_message(&self, detail: &str) -> String {
        let lead = self
            .locale
            .text("Session marks unavailable", "会话标记不可用");
        format!("{lead}: {detail}")
    }
    /// Archive edits explicitly recover from invalid stored marks. After a
    /// failed write, the next change saves every pending in-memory edit together.
    pub(crate) fn change_marks(
        &mut self,
        key: crate::session_marks::Key,
        mark: Mark,
        enabled: bool,
    ) {
        if crate::session_marks::placeholder(&key)
            || !mark.set(Arc::make_mut(&mut self.marks), &key, enabled)
        {
            return;
        }
        self.marks_autosave |= mark == Mark::Archived;
        if !self.marks_autosave {
            return;
        }
        let path = self.marks_path();
        let result = if self.marks_error.is_some() {
            self.marks.save(&path)
        } else {
            mark.save(&path, &key, enabled)
        };
        self.marks_error = result.err().map(|e| self.marks_message(&e));
    }
    pub(crate) fn agy_cli_root(&self) -> Option<PathBuf> {
        self.provider_root_override
            .clone()
            .or_else(|| dirs::home_dir().map(|p| p.join(".gemini").join("antigravity-cli")))
    }
    /// The provider's config directory (`CLAUDE_CONFIG_DIR` / `CODEX_HOME` or the default),
    /// shared by history, occupancy checks and agent launches.
    pub(crate) fn provider_root(
        &self,
        provider: crate::runtime::Provider,
    ) -> Result<PathBuf, String> {
        if provider == crate::runtime::Provider::Antigravity {
            return Ok(self.config_dir.clone());
        }
        if let Some(root) = &self.provider_root_override {
            return Ok(root.clone());
        }
        crate::agent_history::root(provider)
    }
    /// The sidebar's sessions: both Agents' history, sessions running elsewhere, threads on
    /// Codex's shared daemon and meerkat's conversations, one row per session.
    /// A live session or daemon thread missing from the listing is dated when it was first
    /// reported (`now` if never).
    pub(crate) fn session_rows(&self, now: std::time::SystemTime) -> Vec<crate::session_list::Row> {
        self.facts().session_rows(now)
    }
    /// Publish the same unarchived rows as the sidebar. No phone request touches UI state.
    pub(crate) fn publish_remote_catalog(&self, catalog: &crate::remote::catalog::Catalog) {
        use crate::session_list::{RowKind, RowStatus};
        use crate::{
            agent_history::{Origin, Session},
            remote::catalog::{Entry, Source, Summary},
            runtime::Provider,
        };
        let now = std::time::SystemTime::now();
        let mut rows = self.session_rows(now);
        rows.retain(|row| row.status != RowStatus::Archived);
        rows.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.key.cmp(&b.key)));
        let saved: std::collections::HashMap<_, _> = self
            .agent_history
            .sessions
            .iter()
            .map(|s| ((s.provider, s.id.as_str()), s))
            .collect();
        let entries = rows
            .into_iter()
            .map(|row| {
                let provider = row.key.0;
                let root = self.provider_root(provider).ok();
                let executable = self
                    .settings
                    .runtime_paths
                    .get(Provider::Codex)
                    .or_else(|| self.settings.runtime_cache.get(Provider::Codex))
                    .map(std::path::Path::to_path_buf);
                let native = || {
                    let Some(root) = root else {
                        return Source::Unavailable;
                    };
                    let saved = saved
                        .get(&(provider, row.key.1.as_str()))
                        .map(|s| (*s).clone());
                    let path = if provider == Provider::Codex {
                        self.live
                            .codex
                            .iter()
                            .find(|t| t.thread_id == row.key.1)
                            .and_then(|t| t.rollout.clone())
                            .or_else(|| {
                                self.daemon
                                    .threads
                                    .iter()
                                    .find(|t| t.id == row.key.1)
                                    .and_then(|t| t.path.clone())
                            })
                    } else {
                        None
                    };
                    if let Some(session) = path
                        .map(|path| Session {
                            provider,
                            id: row.key.1.clone(),
                            title: row.title.clone(),
                            cwd: row.cwd.clone(),
                            source: None,
                            source_raw: None,
                            origin: Origin::File(path),
                            updated: row.updated,
                        })
                        .or(saved)
                    {
                        Source::Native {
                            session,
                            root,
                            executable,
                        }
                    } else {
                        Source::Lookup {
                            provider,
                            id: row.key.1.clone(),
                            cwd: row.cwd.clone(),
                            root,
                            executable,
                        }
                    }
                };
                let source = match row.kind {
                    RowKind::Owned(ConversationId(index))
                        if !self.agent_chat.sessions[index].elsewhere
                            && !self.agent_chat.sessions[index].unread() =>
                    {
                        let transcript = &self.agent_chat.sessions[index].transcript;
                        Source::Owned(crate::agent_history::Transcript {
                            context_window: transcript.context_window,
                            activity: transcript.activity.clone(),
                            messages: transcript
                                .messages
                                .iter()
                                .map(|m| crate::agent_history::Message {
                                    role: m.role,
                                    text: m.text.clone(),
                                    // Questions, answers and notices go to the phone as
                                    // fields, and a notice ends no turn a Fork goes
                                    // through. Markdown is the desktop's alone.
                                    body: match &m.body {
                                        body @ (crate::agent_history::Body::Questions {
                                            ..
                                        }
                                        | crate::agent_history::Body::Answers(_)
                                        | crate::agent_history::Body::Notice(_)) => body.clone(),
                                        _ => crate::agent_history::Body::Plain,
                                    },
                                    turn_start: false,
                                    anchor: m.anchor.clone(),
                                    images: m.images.clone(),
                                    annotations: m.annotations.clone(),
                                })
                                .map(std::sync::Arc::new)
                                .collect(),
                            turns: transcript.turns.clone(),
                            warning: transcript.warning.clone(),
                            inflight: Default::default(),
                            plan: transcript.plan.clone(),
                        })
                    }
                    _ => native(),
                };
                Entry {
                    summary: Summary {
                        source: row.source,
                        source_info: Some(row.source_info),
                        provider,
                        session_id: match row.kind {
                            RowKind::Owned(ConversationId(index)) => self.control_id(index),
                            _ => row.key.1.clone(),
                        },
                        states: match row.kind {
                            RowKind::Owned(ConversationId(index)) => {
                                self.owned_control_states(index)
                            }
                            _ => self.external_control_states(provider, &row.key.1, row.status),
                        },
                        capabilities: match row.kind {
                            RowKind::Owned(ConversationId(index)) => self.owned_capabilities(index),
                            _ => self.external_capabilities(provider, &row.key.1, &row.cwd),
                        },
                        title: row.title,
                        cwd: row.cwd,
                        updated: row.updated,
                        kind: match row.kind {
                            RowKind::Owned(_) => "owned",
                            RowKind::Shared => "shared",
                            RowKind::External(_) => "external",
                            RowKind::Ended => "history",
                        }
                        .into(),
                        status: match row.status {
                            RowStatus::Running => "running",
                            RowStatus::NeedsInput => "needs_input",
                            RowStatus::ToReview => "to_review",
                            RowStatus::Done => "done",
                            RowStatus::Archived => "archived",
                        }
                        .into(),
                    },
                    source,
                    alive: match row.kind {
                        RowKind::Owned(ConversationId(index)) => {
                            self.facts().conversation_alive(index)
                        }
                        RowKind::Shared | RowKind::External(_) => true,
                        RowKind::Ended => false,
                    },
                }
            })
            .collect();
        let controls = self
            .agent_chat
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, chat)| !chat.dropped)
            .map(|(index, chat)| {
                let snapshot = meerkat_protocol::v1::Snapshot {
                    revision: 0,
                    ..self.control_state(index)
                };
                // Include unabridged approval details, even when not present in a clipped snapshot.
                let approvals = serde_json::json!({
                    "details": chat
                        .pending_details
                        .iter()
                        .map(|(id, detail)| (self.pending_key(index, id), detail))
                        .collect::<std::collections::BTreeMap<_, _>>(),
                    "contents": chat
                        .approvals
                        .iter()
                        .map(|(id, content)| (self.pending_key(index, id), content))
                        .collect::<Vec<_>>(),
                });
                let value = crate::remote::catalog::Control {
                    snapshot,
                    approvals,
                };
                ((chat.provider, self.control_id(index)), value)
            })
            .collect();
        catalog.publish_controls(controls);
        catalog.publish_with_projects(
            entries,
            self.agent_history.first_loading(),
            self.agent_history.list_error.clone(),
            crate::remote::catalog::ProjectsContext {
                projects: self.projects.clone(),
                worktrees: self.worktrees.clone(),
                gone: self.project_gone.clone(),
                documents: self.documents.clone(),
                temp_dirs: self.temp_dirs.clone(),
            },
        );
    }

    /// `provider`'s saved session `id` to read: as listed, or as held by the conversation
    /// opened from its history row.
    pub(crate) fn saved_session(
        &self,
        provider: crate::runtime::Provider,
        id: &str,
        cwd: &str,
    ) -> Option<crate::agent_history::Session> {
        let root = || self.provider_root(provider).ok();
        self.facts().saved_session(provider, id, cwd, root)
    }
    /// `provider`'s session `id`, running in another process, as viewed read-only: read
    /// from the transcript file that process writes, so its changes can be watched.
    /// Claude: as listed, else its file wherever it is, else where the terminal's project
    /// keeps it once written. Codex: the held thread's rollout, never app-server unless
    /// the live info names no rollout.
    pub(crate) fn external_session(
        &self,
        provider: crate::runtime::Provider,
        id: &str,
    ) -> Option<crate::agent_history::Session> {
        use crate::{
            agent_history::{Origin, Session},
            runtime::Provider,
        };
        let listed = self.facts().listed(provider, id).cloned();
        match provider {
            Provider::Codex => {
                let rollout = self
                    .live
                    .codex
                    .iter()
                    .find(|live| live.thread_id == id)
                    .and_then(|live| live.rollout.clone());
                match (rollout, listed) {
                    (Some(rollout), Some(listed)) => Some(Session {
                        source: None,
                        origin: Origin::File(rollout),
                        ..listed
                    }),
                    (Some(rollout), None) => Some(described(provider, id, rollout, "")),
                    (None, listed) => listed.or_else(|| self.saved_session(provider, id, "")),
                }
            }
            Provider::Antigravity => listed,
            Provider::Claude => listed.or_else(|| {
                let cwd = self
                    .live
                    .claude
                    .iter()
                    .find(|live| live.session_id == id)
                    .map_or("", |live| live.cwd.as_str());
                // The id is joined into a path below.
                if !crate::agent_chat::plain_id(id) {
                    return None;
                }
                let root = self.provider_root(provider).ok()?;
                let found =
                    crate::agent_chat::saved_session(provider, || Some(root.clone()), id, cwd);
                found.or_else(|| {
                    // Not written yet: Claude Code keeps it under the project's directory,
                    // named by the cwd with every other character than [A-Za-z0-9] a '-'.
                    let project: String = cwd
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                        .collect();
                    let file = root
                        .join("projects")
                        .join(project)
                        .join(format!("{id}.jsonl"));
                    Some(Session {
                        provider,
                        id: id.to_owned(),
                        title: String::new(),
                        cwd: cwd.to_owned(),
                        source: None,
                        source_raw: None,
                        origin: Origin::File(file),
                        updated: std::time::UNIX_EPOCH,
                    })
                })
            }),
        }
    }
    /// Whether `provider`'s session `id` is a thread on Codex's shared daemon, which meerkat
    /// reaches. Any of the daemon's clients may continue such a thread: it is shareable,
    /// though the daemon holds its writer lock.
    pub(crate) fn on_daemon(&self, provider: crate::runtime::Provider, id: &str) -> bool {
        self.facts().on_daemon(provider, id)
    }
    /// Thread `id` on the shared daemon as read before joining it: the rollout the daemon
    /// names, titled as listed, else by its preview; without one, as listed or found by id.
    pub(crate) fn daemon_session(&self, id: &str) -> Option<crate::agent_history::Session> {
        let root = || self.provider_root(crate::runtime::Provider::Codex).ok();
        self.facts().daemon_session(id, root)
    }
    /// Joins the shared daemon's thread of conversation `index` again when the Host runs
    /// nothing for it, for the client in it (`remote`: for a client's explicit request, held
    /// or not). Whether it is such a thread.
    pub(crate) fn rejoin(&mut self, index: usize, remote: bool) -> bool {
        let chat = &self.agent_chat.sessions[index];
        let Some(id) = chat.native_id.clone().filter(|_| chat.ended()) else {
            return false;
        };
        let provider = chat.provider;
        let Some(session) = self
            .on_daemon(provider, &id)
            .then(|| self.daemon_session(&id))
            .flatten()
        else {
            return false;
        };
        if remote {
            self.agent_chat.attach_remote(provider, &session);
        } else {
            self.agent_chat.attach(provider, &session);
        }
        true
    }
    /// Whether meerkat runs a process for `provider`'s session `id`, or a worker on its
    /// thread on the shared daemon: its Agent events report it.
    pub(crate) fn runs(&self, provider: crate::runtime::Provider, id: &str) -> bool {
        self.agent_chat
            .native(provider, id)
            .is_some_and(|index| !self.agent_chat.sessions[index].ended())
    }
    /// Whether meerkat's conversation of `provider`'s session `id` shows an approval waiting
    /// for the user's answer, listed already from its events.
    pub(crate) fn shows_approval(&self, provider: crate::runtime::Provider, id: &str) -> bool {
        self.agent_chat
            .native(provider, id)
            .is_some_and(|index| !self.agent_chat.sessions[index].approvals.is_empty())
    }
    /// Lists what the threads on Codex's shared daemon wait for by its status, not by
    /// hooks and timers. A thread that starts waiting on an approval or an answer (since
    /// `previous`, or since meerkat reached the daemon) is listed with what its hooks last
    /// said it would use (else unnamed) and where they placed it (else in a terminal); one
    /// that stops waiting (its flag cleared, the thread gone from the daemon, the daemon
    /// unreachable) is settled.
    ///
    /// Not listed: what the user looks at in meerkat; and an approval of a thread whose
    /// conversation in meerkat shows one already. meerkat lists what its conversation shows
    /// from that conversation's events, at [`Location::Meerkat`]: a terminal on the thread
    /// can answer it too, but the entry points at meerkat, where it is shown and a jump
    /// always lands, while a daemon TUI's pane is seldom known (attention spec §12). A wait
    /// listed here first (the flag came before the request, meerkat joined the thread later,
    /// or the request is one meerkat never shows, such as a permission grant) moves to
    /// meerkat once meerkat shows it (see `Input::AgentEvent`): one entry per wait,
    /// whichever arrives first.
    ///
    /// [`Location::Meerkat`]: crate::attention::Location::Meerkat
    pub(crate) fn follow_daemon_waits(&mut self, previous: &crate::daemon::DaemonSnapshot) {
        use crate::{
            attention::{Kind, Location},
            daemon::DaemonSnapshot,
            runtime::Provider,
        };
        use std::collections::BTreeMap;
        let waits = |snapshot: &DaemonSnapshot| -> BTreeMap<String, (Kind, String)> {
            let threads = snapshot.threads.iter().filter(|_| snapshot.connected);
            threads
                .filter_map(|thread| {
                    let kind = daemon_wait(&thread.status)?;
                    Some((thread.id.clone(), (kind, thread.cwd.clone())))
                })
                .collect()
        };
        let (before, after) = (waits(previous), waits(&self.daemon));
        for (id, (kind, _)) in &before {
            if after.get(id).map(|(now, _)| now) != Some(kind) {
                self.attention
                    .stopped_waiting(&(Provider::Codex, id.clone()));
            }
        }
        let now = std::time::SystemTime::now();
        for (id, (kind, cwd)) in after {
            if before.get(&id).map(|(was, _)| *was) == Some(kind)
                || (kind == Kind::Approval && self.shows_approval(Provider::Codex, &id))
            {
                continue;
            }
            let key = (Provider::Codex, id);
            let asked = self.codex_asked.get(&key);
            let summary = asked.map_or_else(String::new, |asked| asked.summary.clone());
            let location = asked.and_then(|asked| asked.location.clone());
            let location = location.unwrap_or(Location::Terminal);
            self.attention.raise(key, kind, summary, cwd, location, now);
        }
    }
    /// The saved session of conversation `index`, to read: while it runs elsewhere, as
    /// viewed read-only (see [`external_session`](Self::external_session): a Codex
    /// rollout, never app-server).
    pub(crate) fn conversation_saved(&self, index: usize) -> Option<crate::agent_history::Session> {
        let chat = self.agent_chat.sessions.get(index)?;
        let id = chat.native_id.as_deref()?;
        self.continued_session(chat.provider, id, &chat.session.cwd)
    }
    /// The saved session `id` that a conversation continues or forks: while it runs
    /// elsewhere, read from the file that process writes.
    pub(crate) fn continued_session(
        &self,
        provider: crate::runtime::Provider,
        id: &str,
        cwd: &str,
    ) -> Option<crate::agent_history::Session> {
        if self.live.status(provider, id).is_some() {
            self.external_session(provider, id)
        } else {
            self.saved_session(provider, id, cwd)
        }
    }
    /// What a watch of the followed transcript at `path` may not climb above: its Agent's
    /// config directory, else (unknown) the transcript's own directory.
    pub(crate) fn watch_boundary(&self, path: &std::path::Path) -> PathBuf {
        self.followed_provider(path)
            .and_then(|provider| self.provider_root(provider).ok())
            .or_else(|| path.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| path.to_path_buf())
    }
    /// meerkat's process that has just gone may stay listed until the live watcher's next
    /// scan; it is dropped now, so its session is not taken for one running elsewhere.
    pub(crate) fn forget(&mut self, gone: crate::agent_chat::Gone) {
        use crate::agent_chat::Gone;
        let mut live = (*self.live).clone();
        match gone {
            Gone::Claude(pid) => live.claude.retain(|entry| entry.pid != pid),
            Gone::Codex(id) => live.codex.retain(|entry| entry.thread_id != id),
        }
        if live != *self.live {
            self.live_changed(live);
        }
    }
    /// Dates the sessions newly in `live` and threads newly on `daemon` now, and forgets
    /// those gone.
    pub(crate) fn date_live(&mut self) {
        use crate::runtime::Provider;
        let live: std::collections::HashSet<_> = self
            .live
            .claude
            .iter()
            .map(|live| (Provider::Claude, live.session_id.clone()))
            .chain(
                self.live
                    .codex
                    .iter()
                    .map(|live| (Provider::Codex, live.thread_id.clone())),
            )
            .chain(
                self.live
                    .agy_running
                    .iter()
                    .map(|id| (Provider::Antigravity, id.clone())),
            )
            .chain(
                self.daemon
                    .threads
                    .iter()
                    .map(|thread| (Provider::Codex, thread.id.clone())),
            )
            .collect();
        // Unchanged, it stays shared.
        if self.live_since.len() == live.len()
            && live.iter().all(|key| self.live_since.contains_key(key))
        {
            return;
        }
        let since = Arc::make_mut(&mut self.live_since);
        since.retain(|key, _| live.contains(key));
        let now = std::time::SystemTime::now();
        for key in live {
            since.entry(key).or_insert(now);
        }
    }
    /// Keeps listing the sessions in `previous` live info that have stopped running
    /// elsewhere and that the listing lacks (it predates them): as ended history, instead of
    /// vanishing until the next listing.
    pub(crate) fn keep_ended(&mut self, previous: &crate::live::LiveSnapshot) {
        use crate::runtime::Provider;
        let ended: Vec<(Provider, &str, &str, Option<&PathBuf>)> = previous
            .claude
            .iter()
            .map(|live| {
                (
                    Provider::Claude,
                    live.session_id.as_str(),
                    live.cwd.as_str(),
                    None,
                )
            })
            .chain(previous.codex.iter().map(|live| {
                (
                    Provider::Codex,
                    live.thread_id.as_str(),
                    "",
                    live.rollout.as_ref(),
                )
            }))
            .filter(|&(provider, id, ..)| self.live.status(provider, id).is_none())
            .collect();
        for (provider, id, cwd, rollout) in ended {
            let known = self.agent_chat.native(provider, id).is_some()
                || self
                    .agent_history
                    .sessions
                    .iter()
                    .any(|session| session.provider == provider && session.id == id);
            if known {
                continue;
            }
            let session = match provider {
                Provider::Antigravity => None,
                Provider::Claude => {
                    let root = || self.provider_root(provider).ok();
                    crate::agent_chat::saved_session(provider, root, id, cwd).map(|mut session| {
                        if let crate::agent_history::Origin::File(path) = &session.origin
                            && let Some(saved) = crate::agent_history::session_file(provider, path)
                        {
                            session.updated = saved.updated;
                        }
                        session
                    })
                }
                Provider::Codex => {
                    rollout.map(|rollout| described(provider, id, rollout.clone(), cwd))
                }
            };
            if let Some(session) = session {
                self.agent_history.insert(session);
            }
        }
    }
    /// Both Agents' config directories (Claude's, then Codex's) for the watcher of
    /// sessions running elsewhere, once the login environment that names them is known.
    /// Yields at most once.
    pub(crate) fn take_live_watch(&mut self) -> Option<(PathBuf, PathBuf)> {
        use crate::runtime::Provider;
        if self.login_env == LoginEnvStatus::Pending
            || !std::mem::take(&mut self.live_watch_requested)
        {
            return None;
        }
        match (
            self.provider_root(Provider::Claude),
            self.provider_root(Provider::Codex),
        ) {
            (Ok(claude), Ok(codex)) => Some((claude, codex)),
            (Err(error), _) | (_, Err(error)) => {
                log::warn!("Cannot watch sessions running elsewhere: {error}");
                None
            }
        }
    }
    /// Steers queued message `id` of conversation `index`: into the turn that runs, else as
    /// the next turn, whatever pauses the queue. Nothing happens when it is not queued, or
    /// the conversation is not managed here.
    /// Whether it goes: `false` when the worker takes no command, the message then back in its
    /// place in the queue.
    pub(super) fn steer_queued_in(&mut self, index: usize, id: &str) -> bool {
        let chat = &mut self.agent_chat.sessions[index];
        if chat.fork_offer || chat.elsewhere {
            return false;
        }
        if !chat.busy {
            // The queue sends it once this command is done (see `advance_queues`).
            chat.send_first(id);
            return true;
        }
        let Some(slot) = chat.queue.iter().position(|item| item.id == id) else {
            return false;
        };
        let Some(item) = chat.remove_queued(id) else {
            return false;
        };
        if !chat.steer(item.id, item.prompt, Some(slot)) {
            return false;
        }
        self.steer_receipt(index, id);
        true
    }
    /// Lists the end of conversation `index`'s last turn, which the user has not seen, by how
    /// it ended, and marks its session unread.
    pub(crate) fn list_turn_end(&mut self, index: usize) {
        use crate::attention::Location;
        let locale = self.locale;
        let chat = &self.agent_chat.sessions[index];
        let Some(id) = chat.native_id.clone() else {
            return;
        };
        let key = (chat.provider, id);
        let (kind, summary) = turn_end_notice(chat, locale);
        let cwd = chat.session.cwd.clone();
        let now = std::time::SystemTime::now();
        self.attention
            .raise(key.clone(), kind, summary, cwd, Location::Meerkat, now);
        self.mark_unread(key);
    }
    /// Gives `conversation`, new and without a project, the folder it starts in: one of its
    /// own in the documents folder, named after `text`, its first message's, else home.
    /// False, showing why, when the folder cannot be made.
    pub(crate) fn make_projectless_folder(
        &mut self,
        conversation: ConversationId,
        text: &str,
    ) -> bool {
        use crate::agent_history::{local_date, utc_offset};
        let documents = self.documents.clone();
        let Some(chat) = self.agent_chat.get_mut(conversation) else {
            return false;
        };
        let folder = match documents {
            Some(documents) => {
                let date = local_date(std::time::SystemTime::now(), utc_offset());
                match crate::agent_chat::make_scratch(&documents, &date, text) {
                    Ok(folder) => folder,
                    Err(e) => {
                        chat.error = Some(crate::agent_chat::ChatError::Agent(format!(
                            "Cannot create a folder for this conversation: {e} / 无法为该会话创建文件夹：{e}"
                        )));
                        return false;
                    }
                }
            }
            // Its missing directory is then the error shown.
            None => match dirs::home_dir() {
                Some(home) => home,
                None => return true,
            },
        };
        chat.session.cwd = folder.to_string_lossy().into_owned();
        true
    }
    /// Someone looks at the session list: a client says its list is open, or a phone is
    /// connected.
    pub(crate) fn list_watched(&self) -> bool {
        self.remote_online || self.clients.iter().any(|c| c.list_open)
    }
    /// Coalesces the snapshots due while a previous write is in flight.
    pub(crate) fn queue_antigravity_save(&mut self, index: usize) {
        if self.agent_chat.sessions.get(index).is_some_and(|chat| {
            chat.provider == crate::runtime::Provider::Antigravity
                && chat.native_id.is_some()
                && !chat.unread()
        }) {
            self.antigravity_dirty.insert(index);
        }
    }
    /// Starts due listings and returns the delay until a throttled listing.
    pub(crate) fn schedule_history(&mut self) -> Option<Duration> {
        self.schedule_history_at(Instant::now())
    }
    pub(crate) fn schedule_history_at(&mut self, now: Instant) -> Option<Duration> {
        let watched = self.list_watched()
            || self.agent_chat.sessions.iter().any(|chat| {
                chat.provider == crate::runtime::Provider::Antigravity && !chat.queue.is_empty()
            });
        self.agent_history.schedule(watched, now)
    }
    /// `key`'s session as it is viewed read-only: running elsewhere (maybe started after
    /// the list was read), from the file that process writes; else as listed.
    pub(crate) fn viewable_session(
        &self,
        (provider, id): &crate::session_marks::Key,
    ) -> Option<crate::agent_history::Session> {
        if self.live.status(*provider, id).is_some() {
            self.external_session(*provider, id)
        } else {
            self.facts().listed(*provider, id).cloned()
        }
    }
    pub(crate) fn take_runtime_detection(
        &mut self,
    ) -> Option<(
        u64,
        crate::runtime::RuntimePaths,
        crate::runtime::RuntimePaths,
    )> {
        if self.login_env == LoginEnvStatus::Pending
            || self.runtime_busy
            || !std::mem::take(&mut self.runtime_requested)
        {
            return None;
        }
        self.runtime_busy = true;
        self.runtime_results = [None, None, None];
        Some((
            self.runtime_generation,
            self.settings.runtime_paths.clone(),
            self.settings.runtime_cache.clone(),
        ))
    }
    /// The executable of `agent`'s CLI, once runtime detection found it.
    pub(crate) fn integration_runtime(&self, agent: Agent) -> Option<PathBuf> {
        crate::view::integration_runtime(&self.runtime_results, agent)
    }
    pub(crate) fn integration_job(
        &self,
        agent: Agent,
        task: Task,
        runtime: PathBuf,
    ) -> IntegrationJob {
        IntegrationJob {
            agent,
            task,
            runtime,
            user_dir: self.user_dir.clone(),
            antigravity_hooks: self
                .provider_root_override
                .clone()
                .or_else(dirs::home_dir)
                .map(|home| home.join(".gemini/config/hooks.json")),
            codex_home: self
                .provider_root(crate::runtime::Provider::Codex)
                .unwrap_or_default(),
        }
    }
    fn finish_integration(&mut self, agent: Agent, error: Option<String>) {
        let index = agent.index();
        self.integration_busy[index] = false;
        self.integration_errors[index] = error.clone();
        if let Some(job) = self.integration_job.as_mut()
            && job.agent == agent
            && job.done.is_none()
        {
            job.done = Some(error);
        }
    }
    pub(crate) fn queue_integration(&mut self, agent: Agent, task: Task) {
        if !self.integrations_supported[agent.index()] || self.integration_busy[agent.index()] {
            return;
        }
        self.integration_updates[agent.index()] = None;
        if let Some(runtime) = self.integration_runtime(agent).or_else(|| {
            ((agent == Agent::Antigravity && task == Task::Remove)
                || matches!(task, Task::TestForwarder | Task::RepairForwarder))
            .then(PathBuf::new)
        }) {
            self.integration_busy[agent.index()] = true;
            let job = self.integration_job(agent, task, runtime);
            self.integration_jobs.push(job);
        }
    }
    /// Plugin installs, removals and checks for the app to run off the UI thread; each
    /// comes back as `IntegrationDone`.
    pub(crate) fn take_integration_jobs(&mut self) -> Vec<IntegrationJob> {
        std::mem::take(&mut self.integration_jobs)
    }
    /// True once, at startup: the caller should capture the login environment.
    pub(crate) fn take_login_env_capture(&mut self) -> bool {
        std::mem::take(&mut self.login_env_requested)
    }
    /// What the receiver of hook reports on `link.sock` needs, once the login environment
    /// has been captured. Yields at most once.
    pub(crate) fn take_link_start(&mut self) -> Option<LinkStart> {
        if self.login_env == LoginEnvStatus::Pending || !std::mem::take(&mut self.link_requested) {
            return None;
        }
        // A named pipe stands for `link.sock` on Windows (`link::pipe_name`).
        if cfg!(not(any(unix, windows))) {
            return None;
        }
        Some(LinkStart {
            socket: crate::link::socket_path(&self.user_dir),
        })
    }
    /// The remote thread's options, once; the app spawns it then. The thread names the
    /// computer itself (`host_name` is empty): asking the system may block.
    pub(crate) fn take_remote_start(&mut self) -> Option<crate::remote::RemoteOptions> {
        std::mem::take(&mut self.remote_requested)
            .then(|| crate::remote::RemoteOptions::new(self.config_dir.clone(), String::new()))
    }
    /// Commands for the remote thread, in order.
    pub(crate) fn take_remote_commands(&mut self) -> Vec<crate::remote::RemoteCommand> {
        std::mem::take(&mut self.remote_commands)
    }
    /// Codex approvals to call due after `CODEX_APPROVAL_DELAY`, as `AttentionDue`.
    pub(crate) fn take_attention_timers(&mut self) -> Vec<crate::attention::Arm> {
        std::mem::take(&mut self.attention_timers)
    }
    /// Queued chat jobs stay queued until the login environment is known; each then takes
    /// its provider's config directory from it, whenever it was sent. A Codex job runs on
    /// Codex's shared daemon of that directory if meerkat reaches it now (New, Resume and
    /// Fork alike); otherwise in a private app-server. A join of a thread on the daemon
    /// runs there or not at all: resumed in a private app-server, the thread would be
    /// taken from whoever runs it on the daemon.
    pub(crate) fn take_agent_chat_jobs(&mut self) -> Vec<crate::agent_chat::Job> {
        use crate::{agent_chat::Start, daemon::control_socket, runtime::Provider};
        if self.login_env == LoginEnvStatus::Pending {
            return Vec::new();
        }
        let mut jobs = self.agent_chat.take_jobs();
        for job in &mut jobs {
            if let Ok(root) = self.provider_root(job.provider) {
                job.daemon = (job.provider == Provider::Codex && self.daemon.connected)
                    .then(|| control_socket(&root));
                job.config = root;
            }
            // A send can queue while a worker is releasing. If its thread is still
            // loaded when the replacement job goes out, inherit the daemon's settings.
            if !job.attach
                && job.daemon.is_some()
                && let Start::Resume(id) = &job.start
                && self.on_daemon(job.provider, id)
            {
                job.attach = true;
                job.permission = None;
                self.agent_chat.inherit_shared_permission(&job.context);
            }
            job.instructions = self.worktree_note(job.cwd());
        }
        let (jobs, unreached): (Vec<_>, Vec<_>) = jobs
            .into_iter()
            .partition(|job| !job.attach || job.daemon.is_some());
        for job in unreached {
            self.agent_chat.unreached(&job.context);
        }
        jobs
    }
    /// Reads of Agents' models without a session wait for the login environment, which
    /// decides the config dirs and the runtime's environment.
    pub(crate) fn take_model_reads(&mut self) -> Vec<crate::runtime::Provider> {
        if self.login_env == LoginEnvStatus::Pending {
            return Vec::new();
        }
        self.agent_chat.take_model_reads()
    }
    /// Reads of Agents' account usage in processes of their own, which wait for the login
    /// environment as model reads do.
    pub(crate) fn take_account_usage_reads(&mut self) -> Vec<crate::runtime::Provider> {
        if self.login_env == LoginEnvStatus::Pending {
            return Vec::new();
        }
        self.account_usage.take_reads()
    }
    /// Something happened in a Claude session Meerkat runs while a client watches Claude's
    /// account usage: once that is out of date, the session's own process reads it again
    /// (none is started for it). A plan's shares move slowly, so a long task reads it at
    /// most every [`FRESH_FOR`](crate::account_usage::FRESH_FOR).
    fn claude_usage_activity(&mut self, event: &crate::domain::ProviderEvent) {
        use crate::runtime::Provider;
        let Some(index) = self.agent_chat.conversation_of(event) else {
            return;
        };
        if self.agent_chat.sessions[index].provider != Provider::Claude
            || !self.usage_watched(Provider::Claude)
        {
            return;
        }
        if self
            .account_usage
            .start(Provider::Claude, false, std::time::SystemTime::now())
            && !self.agent_chat.read_claude_usage(Some(index))
        {
            self.account_usage.queue(Provider::Claude);
        }
    }
    /// A Claude process answered `get_usage`, or one asked may be gone without answering.
    fn claude_usage_update(&mut self, update: &crate::agent_chat::Update) {
        use crate::{agent_chat::Update, runtime::Provider};
        match update {
            Update::AccountUsage { read, .. } => {
                let now = std::time::SystemTime::now();
                let read = read
                    .clone()
                    .map_err(|e| format!("Claude Code: {e}"))
                    .and_then(|answer| crate::account_usage::from_claude(&answer, now));
                self.account_usage.read(Provider::Claude, read, now);
            }
            Update::Closed { context }
                if self.agent_chat.attempt_of(context).is_some_and(|index| {
                    self.agent_chat.sessions[index].provider == Provider::Claude
                }) =>
            {
                self.account_usage.lost(Provider::Claude);
            }
            _ => {}
        }
    }
    /// File reads to run off the Host thread; they need nothing the login environment
    /// decides.
    pub(crate) fn take_file_reads(&mut self) -> Vec<FileRead> {
        std::mem::take(&mut self.file_reads)
    }
    /// History loading, for the browser and for conversations' saved sessions, waits
    /// for the login environment (it decides the config dirs).
    pub(crate) fn take_agent_history_jobs(&mut self) -> Vec<crate::agent_history::Job> {
        if self.login_env == LoginEnvStatus::Pending {
            return Vec::new();
        }
        let mut jobs = self.agent_history.take_jobs();
        jobs.extend(self.agent_chat.take_reads());
        jobs.extend(self.deferred_reads.take_jobs());
        jobs
    }
}
