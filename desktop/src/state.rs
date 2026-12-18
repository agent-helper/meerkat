use crate::drafts::Composer;
use crate::system::{FileOpen, LoginItem, LoginItemRequest, Opener};
use crate::tray::{Action, Attachment};
#[cfg(test)]
use meerkat::positions::{Monitor, capture, fit, restore};
use meerkat::positions::{WindowKind, WindowPosition, WindowSnapshot};
use meerkat::{animation::Sentry, config::Config};
use meerkat_protocol::view::{ClientOperation, ObservationOperation};
pub use quit::{QuitChoice, QuitFlow};
mod alerts;
pub use alerts::{AlertKind, FINISH as ALERT_FINISH, PaneAlert};
pub(crate) mod annotations;
pub(crate) mod answers;
#[cfg(test)]
mod client_tests;
#[cfg(test)]
pub(crate) mod fixtures;
mod host_prepare;
mod host_scope;
#[cfg(test)]
mod host_scope_tests;
mod host_update;
#[cfg(test)]
mod hosts_tests;
mod mission;
#[cfg(test)]
pub(crate) mod multi_host_tests;
pub use mission::{Mission, MissionStatus, MissionTarget, PaneTone, TabPlaceLabel, WaitKind};
mod panes;
pub use panes::{Axis, DIVIDER_CENTER_SNAP, Dir, Half, PaneNode, Side, SplitPath};
pub(crate) mod port_forwards;
mod preview;
mod project_files;
pub(crate) use project_files::{ProjectFileTab, WindowTab};
pub(crate) mod github_projects;
pub(crate) mod github_quota;
mod project_workspaces;
mod projects;
mod quit;
#[cfg(test)]
mod quit_tests;
mod remote;
mod remote_hosts;
pub(crate) mod workspace_git;
pub(crate) use remote_hosts::MAX_HOST_ALIAS_CHARS;
#[cfg(test)]
mod remote_hosts_tests;
mod session_actions;
pub(crate) mod sessions;
mod settings_page;
mod tabs;
#[cfg(test)]
mod tabs_tests;
mod workspace;
pub use settings_page::{HostTab, SettingsPage};
pub mod monitor;
#[cfg(test)]
mod sessions_tests;
mod settings;
#[cfg(test)]
pub(crate) mod settings_fixtures;
#[cfg(test)]
mod settings_tests;
pub(crate) mod toasts;
mod usage;
mod worktrees;
pub use host_scope::{HostKey, HostScope};
pub(crate) use preview::{Panel, Preview, PreviewContent, PreviewPanel};
pub(crate) use projects::Importing;
pub(crate) use remote::{PairingShown, PeerDraft, RemotePage};
pub(crate) use sessions::{NewSession, Origin, Selection};
pub(crate) use settings::Asked;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[cfg(test)]
pub(crate) use tabs::TabRun;
pub(crate) use tabs::{TabGroup, TabHostRun, Tabs};
pub(crate) use usage::USAGE_AGENTS;
pub(crate) use worktrees::{Removing, WorktreePage};

/// Attachments to make ready for the draft of `conversation`, read and shrunk off the UI
/// thread.
pub struct ImageJob {
    /// Told apart from the others on their way to the same draft.
    pub id: u64,
    /// What the draft they are for is written under.
    pub conversation: Selection,
    pub attachments: Vec<Attachment>,
}

impl ImageJob {
    /// Reads each attachment and makes it fit to send (see [`meerkat_presentation::images::prepare`]),
    /// named by its file's name; comes back as `ImagesPrepared`.
    pub fn run(self) -> Action {
        use meerkat_presentation::images::{PrepareError, encode_png, prepare};
        let results = self
            .attachments
            .into_iter()
            .map(|attachment| match attachment {
                Attachment::File(path) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    let name = name.to_string_lossy().into_owned();
                    (name, read_image(&path).and_then(prepare))
                }
                // Pasted pixels have no name. None at all cannot be encoded.
                Attachment::Pixels(pixels) if pixels.width() == 0 || pixels.height() == 0 => {
                    (String::new(), Err(PrepareError::Unreadable("empty".into())))
                }
                Attachment::Pixels(pixels) => (String::new(), prepare(encode_png(&pixels))),

                Attachment::EncodedImage(bytes) => {
                    let result = if matches!(
                        image::guess_format(&bytes),
                        Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg)
                    ) {
                        prepare(bytes)
                    } else {
                        meerkat_presentation::images::decode(&bytes)
                            .map_err(|error| PrepareError::Unreadable(error.to_string()))
                            .and_then(|image| prepare(encode_png(&image.to_rgba8())))
                    };
                    (String::new(), result)
                }
            });
        Action::ImagesPrepared {
            conversation: self.conversation,
            job: self.id,
            results: results.collect(),
        }
    }
}

/// The first bytes of `file`, enough to tell a PNG or JPEG by; whether it is one.
fn image_header(file: &mut std::fs::File) -> std::io::Result<(Vec<u8>, bool)> {
    use image::ImageFormat;
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(16).read_to_end(&mut bytes)?;
    let image = matches!(
        image::guess_format(&bytes),
        Ok(ImageFormat::Png | ImageFormat::Jpeg)
    );
    Ok((bytes, image))
}

/// Whether the file at `path` is a PNG or JPEG, by its first bytes.
pub fn is_image_file(path: &Path) -> bool {
    std::fs::File::open(path)
        .and_then(|mut file| image_header(&mut file))
        .is_ok_and(|(_, image)| image)
}

/// The bytes of the file at `path` when it is a PNG or JPEG: a file of another kind, which
/// may be large (a video), is not read past its first bytes.
fn read_image(path: &Path) -> Result<Vec<u8>, meerkat_presentation::images::PrepareError> {
    use meerkat_presentation::images::PrepareError;
    use std::io::Read;
    let unreadable = |error: std::io::Error| PrepareError::Unreadable(error.to_string());
    let mut file = std::fs::File::open(path).map_err(unreadable)?;
    let (mut bytes, image) = image_header(&mut file).map_err(unreadable)?;
    if !image {
        return Err(PrepareError::Unsupported);
    }
    file.read_to_end(&mut bytes).map_err(unreadable)?;
    Ok(bytes)
}

/// The locale `config` asks for; the system's while it follows the system.
fn locale_of(
    config: &Config,
    system_locale: meerkat_presentation::language::Locale,
) -> meerkat_presentation::language::Locale {
    use meerkat_presentation::language::Language;
    match config.language {
        Language::Auto => system_locale,
        language => language.resolve(None),
    }
}

/// The sources the project import dialog has checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectImportChoice {
    pub antigravity: bool,
    pub claude: bool,
    pub codex: bool,
}

/// Text sought in the messages of the conversation shown, from the find bar over them;
/// not persisted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Find {
    pub query: String,
    /// The match lit as current, counted in the order the messages draw them; `None` until
    /// a frame picks the first in view, as after the query changed.
    pub current: Option<usize>,
    /// The matches the messages drew last frame.
    pub count: usize,
    /// The current match scrolls into view as it next draws.
    pub reveal: bool,
    /// The field takes the keyboard next frame, its text selected.
    pub focus: bool,
    /// What the main window showed when it opened: showing another closes it.
    pub shown: Option<Selection>,
}

impl Find {
    /// The next match, or with `back` the one before, round the ends.
    pub fn step(&mut self, back: bool) {
        let count = self.count;
        if count == 0 {
            return;
        }
        self.current = Some(match (self.current, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        });
        self.reveal = true;
    }
}

/// The search center's views of the session history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTab {
    #[default]
    Recent,
    History,
    Workspaces,
    Commands,
}

/// The search center (⌘P): its own search, apart from the sidebar's. Not persisted.
#[derive(Clone, Debug, Default)]
pub struct QuickOpen {
    /// Matched against titles and project names, as the sidebar's search is.
    pub query: String,
    /// The row Enter opens, in the order listed.
    pub selected: usize,
    pub additional_history_pages: u32,
    /// Puts the keyboard in the field on the next frame.
    pub focus: bool,
    pub tab: SearchTab,
    /// 历史's focused project: only its sessions list.
    pub project: Option<(meerkat_protocol::view::HostId, String)>,
}

pub struct State {
    /// The conversation window's sessions: the selection, its watches, the composers and
    /// drafts, and what each Host was told of what this connection looks at.
    pub chat: sessions::Chat,
    /// The Agents' account usage is open in ☰'s menu.
    pub usage_open: bool,
    /// The Hosts whose account usage is watched, while it shows.
    usage_watched: Vec<meerkat_protocol::view::HostId>,
    /// On-demand status monitor panel and Desktop self-metrics state; not persisted.
    pub monitor: monitor::MonitorState,
    /// The project import dialog over the main window, with what it has checked; not persisted.
    pub project_import_dialog: Option<ProjectImportChoice>,
    /// The project whose removal from the list awaits confirmation, as folder and display
    /// name; not persisted.
    pub project_removal: Option<(String, String)>,
    /// The sidebar's search: it narrows the list to sessions whose title or project holds
    /// it. Kept across Host switches; not persisted.
    pub session_query: String,
    pub(crate) folded_workspace_projects: std::collections::HashSet<u64>,
    pub(crate) folded_workspace_hosts: std::collections::HashSet<(u64, String)>,
    pub(crate) sidebar_workspaces: bool,
    sidebar_workspace: Option<u64>,
    pub(crate) project_workspaces_revision: u64,
    pub(crate) workspace_git: workspace_git::WorkspaceGit,
    pub(crate) github_projects: github_projects::GithubProjects,
    pub(crate) github_quota: github_quota::GithubQuotaPage,
    pub(crate) project_workspace_error: Option<String>,
    /// The sidebar's focused project: only its sessions list. A Host switch drops it.
    pub history_focus: Option<(meerkat_protocol::view::HostId, String)>,
    pub quick_open: Option<QuickOpen>,
    /// Mission Control is open over the conversations; not persisted.
    pub mission: Option<Mission>,
    pub find: Option<Find>,
    /// Session-local layout preference.
    pub sidebar_collapsed: bool,
    pub session_sidebar_open: bool,
    session_sidebar_choosing: bool,
    pub session_sidebar_project: Option<github_projects::ProjectKey>,
    /// The Host the sidebar lists (see `host_scope`); not persisted.
    host_scope: HostScope,
    /// The title bar's tabs; restored from the client-only workspace when enabled.
    pub tabs: Tabs,
    project_files: project_files::ProjectFiles,
    pub annotations: annotations::Annotations,
    port_forward_prompt: Option<port_forwards::PortForwardPrompt>,
    startup_session_pending: bool,
    /// What each scope showed last, to come back to.
    last_selection: std::collections::HashMap<HostScope, Option<Selection>>,
    /// Code blocks, as language and code, for the app to open in an editor.
    editor_opens: Vec<(String, String)>,
    /// Why the last code block could not be opened in an editor; shown in the chat window.
    pub editor_error: Option<String>,
    /// Previewed files for the app to open outside meerkat.
    file_opens: Vec<crate::system::FileOpen>,
    /// Web and mail links for the app to open in the default browser or mail app.
    url_opens: Vec<String>,
    /// What the side panel's Open menu offers; none until found.
    pub apps: Option<Vec<crate::system::App>>,
    /// Whether the apps were asked for, once, when a file was first previewed.
    apps_asked: bool,
    /// The apps are asked for and the app has not taken the lookup yet.
    apps_lookup: bool,
    /// The id of the last file read asked of the Host.
    preview_requests: u64,
    /// Images for drafts, for the app to make ready off the UI thread.
    image_jobs: Vec<ImageJob>,
    /// The id of the last image job queued.
    last_image_job: u64,
    /// What the remote control page is in the middle of.
    pub remote_page: RemotePage,
    /// The dialog pairing with another Host is open; not persisted.
    /// The Settings page chosen and the part of a Host's page (see `settings_page`).
    pub(crate) settings_page: SettingsPage,
    pub(crate) host_tab: HostTab,
    pub(crate) expanded_settings_host: Option<HostKey>,
    /// Why the last change of how a remote Host is reached was refused, and whose.
    pub connection_error: Option<(meerkat_protocol::view::HostId, String)>,
    /// Startup fallback is not a loaded configuration and must never be saved.
    pub(crate) configuration_load_failed: bool,
    /// The worker exclusively owns config storage until its correlated result arrives.
    pub(crate) configuration_recovery_pending: bool,
    deferred_configuration_actions: Vec<Action>,
    configuration_save_failed: bool,
    configuration_recovery_generation: u64,
    /// The remote Host whose alias is being edited here, with the alias as typed.
    pub host_rename: Option<(meerkat_protocol::view::HostId, String)>,
    pub worktree_page: WorktreePage,
    /// Runtime paths as the user typed them, until the Host's view has them (or their field
    /// is left): a frame drawn before the Host's answer shows what was typed, not what was.
    runtime_path_drafts: std::collections::HashMap<meerkat_protocol::view::Provider, String>,
    /// Agents whose install offer was put off until the next run.
    pub integration_later: std::collections::HashSet<meerkat_protocol::view::Provider>,
    pub chat_open: bool,
    pub main_window_visible: bool,
    pub toasts: toasts::Toasts,
    /// The panes on screen flashing for their session, by pane (see `alerts`); not
    /// persisted.
    pub pane_alerts: std::collections::HashMap<Selection, PaneAlert>,
    /// The number the last alert raised took.
    alert_seq: u64,
    pub chat_focus_requested: bool,
    system_locale: meerkat_presentation::language::Locale,
    /// Last status read from the OS; `None` until the first check.
    pub login_item: Option<LoginItem>,
    login_item_request: Option<LoginItemRequest>,
    /// Failure of an OS integration such as launch at login or opening a folder.
    pub system_error: Option<String>,
    pub config: Config,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) buddy: Option<crate::buddy::Devices>,
    pub settings_open: bool,
    /// The side panel beside the chat; closed whenever the session shown changes or
    /// Settings opens.
    pub panel: Option<Panel>,
    pub preview_expanded: bool,
    settings_focus_requested: bool,
    pub error: Option<String>,
    /// Which sidebar rows show; not persisted.
    pub filter: crate::session_list::Filter,
    pub config_path: PathBuf,
    pub animation: Sentry,
    pub(crate) custom_pet: crate::pet::CustomPet,
    dirty_since: Option<Instant>,
    desktop_snapshot: Option<WindowSnapshot>,
    settings_snapshot: Option<WindowSnapshot>,
    desktop_restore: Option<WindowPosition>,
    settings_restore: Option<WindowPosition>,
    /// Cached fitted window dimensions for placement model regression tests.
    main_window_size: Option<[f32; 2]>,
    position_autosave: bool,
    /// The Hosts used through the protocol client and the local Host's setup (see `hosts`).
    pub hosts: crate::hosts::Hosts,
    pub host_update_notice: Option<crate::host_package::HostPackage>,
    pub(crate) local_host_auto_prepare: bool,
    local_host_prepare_attempted: bool,
    /// A quit that stops the local Host, while it is under way.
    pub quit: QuitFlow,
    /// The main window's answer ended the quit flow: the root exits (it alone can).
    pub quit_ready: bool,
    pub desktop_update: Option<String>,
    pub restart_for_update: bool,
    /// What the Settings window and the project dialogs asked of the local Host.
    pub(crate) settings_client: settings::SettingsClient,
}

impl State {
    /// Accept a completed background import without binding business state to a toolkit.
    pub(crate) fn desktop_sprite_imported(
        &mut self,
        result: Result<meerkat::custom_sprite::Sprite, String>,
    ) {
        self.custom_pet.stage_import_result(result);
    }

    /// Opens the search center on `tab`; open already, puts the keyboard back in its field.
    fn open_search(&mut self, tab: SearchTab) {
        match &mut self.quick_open {
            Some(open) => {
                open.focus = true;
                if open.tab != tab {
                    open.additional_history_pages = 0;
                }
                open.tab = tab;
            }
            None => {
                self.quick_open = Some(QuickOpen {
                    focus: true,
                    tab,
                    ..Default::default()
                });
            }
        }
    }

    /// Whether the sidebar is out of the window: switched off in Settings (the default), or
    /// folded.
    pub fn history_folded(&self) -> bool {
        !self.config.show_history || self.sidebar_collapsed
    }

    /// The state the desktop starts with. Its Hosts are reached apart from it, through the
    /// Host worker ([`start_hosts`](Self::start_hosts)), and tell it what they hold.
    pub fn new(
        config: Config,
        config_path: PathBuf,
        settings_open: bool,
        error: Option<String>,
    ) -> Self {
        let local_host_auto_prepare =
            !cfg!(any(debug_assertions, feature = "diagnostics")) && error.is_none();
        let system_locale = crate::locale::system_locale();
        let sidebar_workspaces = config.sidebar_workspaces;
        let sidebar_workspace = config
            .sidebar_workspace
            .filter(|id| config.project_workspaces.get(*id).is_some());
        let mut state = Self {
            filter: Default::default(),
            chat: Default::default(),
            usage_open: false,
            usage_watched: Vec::new(),
            monitor: Default::default(),
            project_import_dialog: None,
            project_removal: None,
            session_query: String::new(),
            folded_workspace_projects: Default::default(),
            folded_workspace_hosts: Default::default(),
            sidebar_workspaces,
            sidebar_workspace,
            project_workspaces_revision: 0,
            workspace_git: Default::default(),
            github_projects: Default::default(),
            github_quota: Default::default(),
            project_workspace_error: None,
            history_focus: None,
            quick_open: None,
            mission: None,
            find: None,
            sidebar_collapsed: false,
            session_sidebar_open: false,
            session_sidebar_choosing: false,
            session_sidebar_project: None,
            host_scope: HostScope::default(),
            tabs: Tabs::default(),
            project_files: Default::default(),
            annotations: Default::default(),
            port_forward_prompt: None,
            startup_session_pending: true,
            last_selection: Default::default(),
            editor_opens: Vec::new(),
            file_opens: Vec::new(),
            url_opens: Vec::new(),
            apps: None,
            apps_asked: false,
            apps_lookup: false,
            preview_requests: 0,
            editor_error: None,
            image_jobs: Vec::new(),
            last_image_job: 0,
            remote_page: RemotePage::default(),
            settings_page: SettingsPage::default(),
            host_tab: HostTab::default(),
            expanded_settings_host: Some(HostKey::Local),
            connection_error: None,
            configuration_load_failed: error.is_some(),
            configuration_recovery_pending: false,
            deferred_configuration_actions: Vec::new(),
            configuration_save_failed: false,
            configuration_recovery_generation: 0,
            host_rename: None,
            worktree_page: WorktreePage::default(),
            runtime_path_drafts: Default::default(),
            integration_later: Default::default(),
            chat_open: settings_open,
            main_window_visible: false,
            toasts: Default::default(),
            pane_alerts: Default::default(),
            alert_seq: 0,
            chat_focus_requested: false,
            system_locale,
            login_item: None,
            login_item_request: Some(LoginItemRequest::Refresh),
            system_error: None,
            main_window_size: None,
            custom_pet: crate::pet::CustomPet::load(&config_path, &config),
            config,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            buddy: None,
            config_path,
            animation: Sentry::new(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as u64,
            ),
            settings_open,
            panel: None,
            preview_expanded: false,
            settings_focus_requested: settings_open,
            position_autosave: error.is_none(),
            error,
            dirty_since: None,
            desktop_snapshot: None,
            settings_snapshot: None,
            desktop_restore: None,
            settings_restore: None,
            hosts: Default::default(),
            host_update_notice: None,
            local_host_auto_prepare,
            local_host_prepare_attempted: false,
            quit: Default::default(),
            quit_ready: false,
            desktop_update: None,
            restart_for_update: false,
            settings_client: Default::default(),
        };
        state.restore_workspace();
        // Hosts are connected later; restored selections retain their stable identity.
        state.tell_host();
        state
    }
    /// Brings the local Host up through the Host worker, unless only remote Hosts are used,
    /// and connects the saved remote Hosts.
    pub fn start_hosts(&mut self, policy: crate::host_setup::LocalHostPolicy) {
        let filter = self.config.external_sessions.source_filter();
        if filter != Default::default() {
            self.hosts.set_session_source_filter(filter);
        }
        self.hosts.start(policy);
        for remote in self.config.remote_hosts.clone() {
            self.hosts.connect_remote(remote);
        }
        let chosen = self.config.settings_host.clone();
        self.hosts.choose_settings_host(
            chosen.and_then(|id| meerkat_protocol::view::HostId::new(id).ok()),
        );
    }
    /// How this machine's Host is used, as the config says.
    pub fn local_policy(&self) -> crate::host_setup::LocalHostPolicy {
        if self.config.use_local_host {
            crate::host_setup::LocalHostPolicy::Managed
        } else {
            crate::host_setup::LocalHostPolicy::RemoteOnly
        }
    }
    /// Whether `host_id` is a Host on another machine: its paths are not this one's.
    pub fn is_remote_host(&self, host_id: &meerkat_protocol::view::HostId) -> bool {
        self.hosts.local_id() != Some(host_id)
    }
    /// Whether the files the window names are this machine's: those of the file previewed,
    /// else of the session shown, are its own Host's. Nothing shown vouches for no path.
    fn files_here(&self) -> bool {
        let host = match &self.panel {
            Some(Panel::Preview(open)) => Some(&open.host_id),
            _ => self.shown().map(|shown| shown.host_id),
        };
        host.is_some_and(|host| self.is_local(host))
    }
    /// What the desktop calls `host_id`: this computer, else the alias given to it here,
    /// else the name its computer reports.
    pub fn host_name(&self, host_id: &meerkat_protocol::view::HostId) -> String {
        if !self.is_remote_host(host_id) {
            return self.locale().text("This computer", "本机").into();
        }
        self.hosts
            .remotes()
            .iter()
            .find(|remote| remote.host_id == host_id.as_str())
            .map_or_else(
                || host_id.as_str().to_owned(),
                |remote| remote.alias.as_ref().unwrap_or(&remote.name).clone(),
            )
    }
    /// Whether saved remote Host `host_id` was disconnected here by the user.
    pub fn remote_disconnected(&self, host_id: &meerkat_protocol::view::HostId) -> bool {
        self.hosts.remote_disconnected(host_id)
    }

    /// Persist an explicit configuration change before returning to the caller.
    fn save_now(&mut self) {
        self.changed();
        self.flush();
    }
    /// What the Host worker is to do, in order: the app's frame hands it over.
    #[cfg(test)]
    pub fn take_worker_commands(&mut self) -> Vec<crate::hosts::WorkerCommand> {
        self.hosts.take_commands()
    }
    #[cfg(any(target_os = "macos", test))]
    pub fn operation_windows_open(&self) -> bool {
        self.chat_open || self.settings_open
    }
    /// Size in logical points to open the main window at: the last or `default` size,
    /// shrunk to the work area its placement restores onto.
    #[cfg(test)]
    pub fn main_window_size(
        &mut self,
        default: [f32; 2],
        zoom: f32,
        monitors: impl FnOnce() -> Vec<Monitor>,
    ) -> [f32; 2] {
        *self.main_window_size.get_or_insert_with(|| {
            let size = self.config.main_window_size.unwrap_or(default);
            let logical = size.map(|v| v * zoom);
            fit(logical, self.config.settings_position.as_ref(), &monitors()).map(|v| v / zoom)
        })
    }
    /// A newly opened main window restores its saved placement and size.
    fn reset_main_window(&mut self) {
        self.settings_snapshot = None;
        self.settings_restore = None;
        self.main_window_size = None;
    }
    /// The conversations take Settings' place again; a pairing shown is cancelled.
    fn close_settings(&mut self) {
        self.settings_open = false;
        self.settings_focus_requested = false;
        self.cancel_pairing_if_showing();
    }
    pub fn locale(&self) -> meerkat_presentation::language::Locale {
        locale_of(&self.config, self.system_locale)
    }
    /// Why this machine's Host service could not be brought up, in the desktop's language,
    /// until it is asked again; `None` while it comes up or once connected.
    #[cfg(test)]
    pub fn local_host_problem(&self) -> Option<String> {
        let setup = &self.hosts.local_setup;
        crate::operation_text::local_setup_failed(setup)
            .then(|| crate::operation_text::local_setup(setup, self.locale()))
            .flatten()
    }
    /// Queues `attachments` to be made ready for the draft shown: as many as fit beside the
    /// images it holds and those on their way. Any left out are said.
    fn attach_images(&mut self, attachments: Vec<Attachment>) {
        if !self.takes_input() {
            return;
        }
        let Some(selection) = self.chat.selection.clone() else {
            return;
        };
        let composer = self.chat.composers.entry(selection.clone()).or_default();
        let room = meerkat_presentation::images::MAX_COUNT
            .saturating_sub(composer.images.len() + composer.preparing.len());
        // A new attach starts afresh: what the last one said is past.
        composer.attach_error =
            (attachments.len() > room).then(crate::drafts::AttachError::too_many);
        let attachments: Vec<_> = attachments.into_iter().take(room).collect();
        if attachments.is_empty() {
            return;
        }
        self.last_image_job += 1;
        let job = self.last_image_job;
        // Pasted pixels are shaped while they are read; a file is not known until then.
        composer.preparing.extend(
            attachments
                .iter()
                .map(|attachment| crate::drafts::Preparing {
                    job,
                    size: match attachment {
                        Attachment::Pixels(pixels) => Some([pixels.width(), pixels.height()]),
                        Attachment::File(_) => None,

                        Attachment::EncodedImage(_) => None,
                    },
                }),
        );
        self.image_jobs.push(ImageJob {
            id: job,
            conversation: selection,
            attachments,
        });
    }
    /// Adds the images made ready to the draft they were for, while it has room, and says why
    /// any others were left out. A draft that opened into its session meanwhile took them
    /// along to that session's composer.
    fn images_prepared(
        &mut self,
        conversation: Selection,
        job: u64,
        results: Vec<(
            String,
            Result<meerkat_presentation::images::Image, meerkat_presentation::images::PrepareError>,
        )>,
    ) {
        use meerkat_presentation::images::{MAX_COUNT, PrepareError};
        let waits = |composer: &Composer| composer.preparing.iter().any(|p| p.job == job);
        let key = if self.chat.composers.get(&conversation).is_some_and(waits) {
            conversation
        } else {
            match self
                .chat
                .composers
                .iter()
                .find(|(_, composer)| waits(composer))
            {
                Some((key, _)) => key.clone(),
                None => return,
            }
        };
        let Some(composer) = self.chat.composers.get_mut(&key) else {
            return;
        };
        composer.preparing.retain(|preparing| preparing.job != job);
        let mut error = composer.attach_error.take().unwrap_or_default();
        for (name, result) in results {
            match result {
                Ok(image) if composer.images.len() < MAX_COUNT => composer.images.push(image),
                // A prompt put back meanwhile took the room.
                Ok(_) => error.too_many = true,
                Err(PrepareError::Unsupported) => error.unsupported.push(name),
                Err(PrepareError::Unreadable(why)) => error.unreadable.push((name, why)),
            }
        }
        composer.attach_error = (error != Default::default()).then_some(error);
    }
    pub fn changed(&mut self) {
        if self.configuration_load_failed {
            return;
        }
        self.position_autosave = true;
        self.configuration_save_failed = false;
        self.dirty_since = Some(Instant::now());
    }
    pub fn apply(&mut self, action: Action) -> bool {
        if self.configuration_recovery_pending {
            if matches!(action, Action::ResetConfiguration) {
                return false;
            }
            // Only configuration writers wait; Host updates and shutdown keep running.

            let notification_edit = matches!(
                &action,
                Action::SetSystemNotifications(_)
                    | Action::SetNotificationSound(_)
                    | Action::SetDesktopFps(_)
                    | Action::SetTrayStatus(_)
            );
            if matches!(
                &action,
                Action::SetUseLocalHost(_)
                    | Action::SetLaunchLocalHost(_)
                    | Action::SetStopLocalHostOnQuit(_)
                    | Action::SetSettingsHost(_)
                    | Action::SetRemoteConnection { .. }
                    | Action::ForgetRemoteHost(_)
                    | Action::DisconnectRemote(_)
                    | Action::ConnectRemote(_)
                    | Action::SaveHostAlias
                    | Action::SetRestoreSessions(_)
                    | Action::SetShowHistory(_)
                    | Action::SetSessionFoldStrategy(_)
                    | Action::SetExternalSessions(_)
                    | Action::SetLanguage(_)
                    | Action::SetAppearance(_)
                    | Action::SetTheme(_)
                    | Action::SetFontSizes(_)
                    | Action::SetInputStyle(_)
                    | Action::ToggleDesktop
                    | Action::ToggleDesktopAnimation
                    | Action::SetDesktopAnimation(_)
                    | Action::SaveDesktopSprite
                    | Action::SetDesktopSpritePlayback(_)
                    | Action::ResetDesktopPosition
                    | Action::WindowMoved(..)
                    | Action::MainWindowResized(_)
                    | Action::MainWindowMaximized(_)
                    | Action::IntegrationNever(_)
                    | Action::HostUpdateNoticeShown(_)
                    | Action::OpenFileWith { .. }
                    | Action::Select(_)
                    | Action::SelectQuickOpen(..)
                    | Action::MissionOpen(_)
                    | Action::SwitchHost(_)
                    | Action::ShowTab(_)
                    | Action::PinTab
                    | Action::CloseTab(_)
                    | Action::CloseOtherTabs(_)
                    | Action::CloseTabsRight(_)
                    | Action::ReopenTab
                    | Action::StepTab(_)
                    | Action::NthTab(_)
                    | Action::NewTab
                    | Action::NewPane(_)
                    | Action::FoldTabGroup(_)
                    | Action::SplitPane { .. }
                    | Action::MovePane { .. }
                    | Action::ReorderTab { .. }
                    | Action::MergeTab { .. }
                    | Action::PaneToTab(_)
                    | Action::PaneToTabAt { .. }
                    | Action::SelectPane(_)
                    | Action::ClosePane
                    | Action::SetPaneRatio { .. }
                    | Action::StepPane(_)
                    | Action::NudgePane(_)
                    | Action::NewProjectSession(..)
                    | Action::GithubProject(github_projects::GithubProjectAction::Draft(_))
                    | Action::SetAgentDraft(_)
                    | Action::SetChatAgent(_)
                    | Action::SetAgentCwd(_)
                    | Action::SetAgentPermission(_)
                    | Action::SetAgentModel(_)
                    | Action::SetAgentEffort(_)
                    | Action::SetAgentWorktree(_)
                    | Action::RemoteHost(crate::hosts::RemoteHostEvent::Paired(_))
            ) || notification_edit
            {
                if self.deferred_configuration_actions.len() < 64 {
                    self.deferred_configuration_actions.push(action);
                } else {
                    self.error = Some(
                        "Configuration recovery is busy; retry this edit after it finishes".into(),
                    );
                }
                return false;
            }
        }
        // Native move/resize events can arrive for every pointer step. They
        // only update placement configuration, so do not reconcile sessions,
        // subscriptions, notifications, or serialize the workspace for them.
        // Keep this after recovery handling so deferred edits stay protected.
        if matches!(
            &action,
            Action::WindowMoved(..) | Action::MainWindowResized(_) | Action::MainWindowMaximized(_)
        ) {
            return self.apply_action(action);
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if matches!(
            &action,
            Action::ScanBuddy
                | Action::PairBuddy(_)
                | Action::CancelBuddyPairing
                | Action::ReconnectBuddy(_)
                | Action::SelectBuddy(_)
                | Action::ForgetBuddy(_)
                | Action::RemoveBuddyPairing(_)
                | Action::SetBuddyVolume(..)
                | Action::SetBuddyApprovalSound(..)
                | Action::SetBuddyCompletionSound(..)
                | Action::BuddyEvent(..)
        ) {
            self.apply_buddy_action(action);
            self.sync_buddy();
            self.sync_usage_watches();
            return false;
        }
        let shown_before = self.chat.selection.clone();
        let settings_before = self.settings_open;
        let managed_before = self.settings_host_id();
        let quit = self.apply_action(action);
        // Chosen, or another took its place (connected, forgotten, turned off).
        if self.settings_host_id() != managed_before {
            self.settings_host_changed(managed_before.as_ref());
        }
        if self.chat.selection != shown_before {
            self.panel = None;
            self.preview_expanded = false;
            self.left(shown_before);
            self.follow_selection();
        }
        if self.settings_open && !settings_before {
            self.panel = None;
            self.preview_expanded = false;
        }
        // Whatever stopped showing Settings (closing, or "Open chat" in the same window)
        // drops what the remote control page was in the middle of, such as a pairing
        // code: it lasts only while the page is shown.
        if settings_before && !self.settings_open {
            self.left_remote_page();
            self.left_worktree_page();
        }
        self.sync_settings();
        self.sync_usage_watches();
        self.retain_open_tabs();
        self.tell_host();
        self.sync_toasts();
        self.save_workspace();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.sync_buddy();
        quit
    }
    /// Tells the Hosts what changed of what they follow: the language, and what the user
    /// looks at; marks what is viewed read.
    fn tell_host(&mut self) {
        self.tell_hosts();
        self.read_viewed();
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn apply_buddy_action(&mut self, action: Action) {
        let Some(mut buddy) = self.buddy.take() else {
            return;
        };
        let writable = !self.configuration_load_failed && !self.configuration_recovery_pending;
        match action {
            Action::ScanBuddy if writable => buddy.scan(),
            Action::PairBuddy(id) if writable => buddy.pair(id),
            Action::CancelBuddyPairing => buddy.cancel(),
            Action::ReconnectBuddy(id) => buddy.reconnect(&id),
            Action::SelectBuddy(id) => buddy.select(id),
            Action::ForgetBuddy(id) if writable => buddy.forget(self, &id),
            Action::RemoveBuddyPairing(id) if writable => buddy.remove_local(self, &id),
            Action::SetBuddyVolume(id, volume) => buddy.set_volume(&id, volume),
            Action::SetBuddyApprovalSound(id, enabled) if writable && buddy.connected(&id) => {
                if let Some(device) = self
                    .config
                    .buddy_devices
                    .iter_mut()
                    .find(|device| device.id == id)
                {
                    device.approval_sound = enabled;
                    self.changed();
                }
            }
            Action::SetBuddyCompletionSound(id, enabled) if writable && buddy.connected(&id) => {
                if let Some(device) = self
                    .config
                    .buddy_devices
                    .iter_mut()
                    .find(|device| device.id == id)
                {
                    device.completion_sound = enabled;
                    self.changed();
                }
            }
            Action::BuddyEvent(route, generation, event) => {
                buddy.event(self, route, generation, event)
            }
            _ => {}
        }
        self.buddy = Some(buddy);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) fn sync_buddy(&mut self) {
        if let Some(mut buddy) = self.buddy.take() {
            buddy.sync(self);
            self.buddy = Some(buddy);
        }
    }

    fn apply_action(&mut self, action: Action) -> bool {
        match action {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Action::ScanBuddy
            | Action::PairBuddy(_)
            | Action::CancelBuddyPairing
            | Action::ReconnectBuddy(_)
            | Action::SelectBuddy(_)
            | Action::ForgetBuddy(_)
            | Action::RemoveBuddyPairing(_)
            | Action::SetBuddyVolume(..)
            | Action::SetBuddyApprovalSound(..)
            | Action::SetBuddyCompletionSound(..)
            | Action::BuddyEvent(..) => unreachable!("Buddy actions are dispatched separately"),
            Action::SetupLocalHost(action) => self.hosts.setup(action),
            Action::InstallBundledHost => self.hosts.acquire(crate::host_package::Acquire::Bundled),
            Action::CheckHostRelease => self.hosts.check_release(),
            Action::AcquireHost(request) => self.hosts.acquire(request),
            Action::ReplaceHostAnyway => self.hosts.replace_anyway(),
            Action::CancelHostBusy => {
                self.hosts.cancel_busy();
                return self.quit_after_setup();
            }
            Action::ForceHostBusy => {
                self.hosts.force_busy();
                return self.quit_after_setup();
            }
            Action::MaintainRemoteHost {
                host_id,
                action,
                cancel_running,
            } => self.hosts.maintain(&host_id, action, cancel_running),
            Action::DismissRemoteBusy(host_id) => self.hosts.dismiss_remote_busy(&host_id),
            Action::ForceRemoteBusy(host_id) => self.hosts.force_remote_busy(&host_id),
            Action::SetRemoteAutoStart { host_id, enabled } => {
                self.hosts.set_remote_auto_start(&host_id, enabled)
            }
            Action::RemoteMaintenance(host_id, outcome) => {
                self.hosts.on_maintenance(&host_id, outcome)
            }
            Action::LocalSetup(event) => {
                let connected =
                    matches!(event, crate::host_setup::LocalSetupEvent::Connected { .. });
                self.hosts.on_setup(event);
                self.prepare_local_host_if_needed(connected);
                if self.quit_after_setup() {
                    return true;
                }
                if connected {
                    self.hosts.check_release_once();
                }
                if connected && let Some(host) = self.hosts.local_id().cloned() {
                    self.workspace_git.reconnected(&host);
                    self.github_projects.reconnected(&host);
                    self.client_changed(&host, true);
                }
            }
            Action::HostRelease(event) => {
                let bundled = matches!(event, crate::host_package::ReleaseEvent::BundleChecked(_));
                self.hosts.on_release(event);
                if bundled {
                    self.offer_host_update_notice();
                }
            }
            Action::HostUpdateNoticeShown(hash) => self.host_update_notice_shown(hash),
            Action::DismissHostUpdateNotice => self.host_update_notice = None,
            Action::UpdateHostFromNotice => self.update_host_from_notice(),
            Action::ClientEvent { host_id, event } => {
                // Disconnected here: what its closed client still sent on its way is not
                // heard, by Hosts nor here (no name taken, nothing watched or told).
                if self.hosts.local_id() != Some(&host_id) && self.remote_disconnected(&host_id) {
                    return false;
                }
                let connected = matches!(event, crate::hosts::ClientUpdate::Connected { .. });
                if connected {
                    self.workspace_git.reconnected(&host_id);
                    self.github_projects.reconnected(&host_id);
                }
                if let crate::hosts::ClientUpdate::Connected { welcome, .. } = &event
                    && let Some(managed) = &welcome.managed_connection
                {
                    self.save_managed_welcome(&host_id, managed);
                }
                if let crate::hosts::ClientUpdate::Connected {
                    machine: Some(machine),
                    ..
                } = &event
                {
                    self.machine_named(&host_id, &machine.name);
                }
                self.refresh_image_failures(&host_id, &event);
                self.hosts.on_client(host_id.clone(), event);
                self.client_changed(&host_id, connected);
            }
            Action::HostOperation { host_id, operation } => {
                if let Err(refusal) = self.hosts.submit(&host_id, operation) {
                    log::debug!("Not sent to Host {}: {refusal:?}", host_id.as_str());
                }
            }
            Action::UpdateHostSettings { host_id, patch } => {
                if let Err(refusal) = self.hosts.update_settings(&host_id, patch) {
                    log::debug!(
                        "Settings not sent to Host {}: {refusal:?}",
                        host_id.as_str()
                    );
                }
            }
            Action::HostReply {
                host_id,
                ticket,
                reply,
            } => {
                self.hosts.on_reply(&host_id, ticket, reply);
                self.replied(&host_id, ticket);
            }
            Action::ResetConfiguration => {
                if self.configuration_load_failed {
                    let generation = self.begin_configuration_recovery();
                    self.hosts
                        .reset_configuration(self.config_path.clone(), generation);
                }
            }
            Action::ConfigurationRecovered(result, generation) => {
                self.configuration_recovered(result, generation);
            }
            Action::PreparePeerIdentity => {
                if !self.configuration_load_failed && !self.configuration_recovery_pending {
                    self.hosts.prepare_peer_identity();
                }
            }
            Action::PairRemoteHost {
                link,
                address,
                relay,
            } => {
                if self.configuration_load_failed || self.configuration_recovery_pending {
                    self.hosts.pair_failed(
                        self.locale()
                            .text(
                                "Recover configuration before pairing.",
                                "请先恢复配置再配对。",
                            )
                            .into(),
                    );
                    return false;
                }
                let typed = |text: String| {
                    let text = text.trim();
                    (!text.is_empty()).then(|| text.to_owned())
                };
                match typed(link) {
                    None => self.hosts.pair_failed(
                        self.locale()
                            .text("Paste the pairing link first.", "请先粘贴配对链接。")
                            .into(),
                    ),
                    Some(link) => self.hosts.pair(crate::hosts::PairRequest {
                        link,
                        address: typed(address),
                        relay: typed(relay),
                        known: self
                            .config
                            .remote_hosts
                            .iter()
                            .map(|host| host.peer.clone())
                            .collect(),
                    }),
                }
            }
            Action::SetRemoteConnection {
                host_id,
                address,
                relay,
            } => self.set_connection(host_id, &address, &relay),
            Action::DismissConnectionError => self.connection_error = None,
            Action::RemoteHost(event) => self.remote_host(event),
            Action::ForgetRemoteHost(host_id) => {
                self.config
                    .remote_hosts
                    .retain(|remote| remote.host_id != host_id.as_str());
                if self.config.settings_host.as_deref() == Some(host_id.as_str()) {
                    self.config.settings_host = None;
                }
                if self
                    .host_rename
                    .as_ref()
                    .is_some_and(|(id, _)| id == &host_id)
                {
                    self.host_rename = None;
                }
                self.save_now();
                if self.expanded_settings_host.as_ref() == Some(&HostKey::Remote(host_id.clone())) {
                    self.expanded_settings_host = Some(HostKey::Local);
                }
                self.hosts.forget_remote(&host_id);
                self.leave_host(&host_id);
                self.forget_host_views(&host_id);
            }
            Action::DisconnectRemote(host_id) => self.set_remote_disconnected(&host_id, true),
            Action::ConnectRemote(host_id) => self.set_remote_disconnected(&host_id, false),
            Action::BeginHostRename(..)
            | Action::EditHostAlias(..)
            | Action::SaveHostAlias
            | Action::CancelHostRename => self.rename_host(action),
            Action::SetSettingsHost(host_id) => {
                self.hosts.choose_settings_host(host_id);
                self.config.settings_host = self.hosts.chosen().map(|id| id.as_str().to_owned());
                self.save_now();
            }
            Action::SetUseLocalHost(used) => {
                self.config.use_local_host = used;
                self.save_now();
                self.activate_local_host_policy(used);
            }
            Action::SetLaunchLocalHost(launch) => {
                self.config.launch_local_host = launch;
                self.save_now();
            }
            Action::SetStopLocalHostOnQuit(stop) => {
                self.config.stop_local_host_on_quit = stop;
                self.save_now();
            }
            Action::EditRuntimePath(provider, path) => {
                self.runtime_path_drafts.insert(provider, path);
            }
            Action::RuntimePathLeft(provider) => {
                self.commit_runtime_path(provider);
            }
            Action::ChooseRuntimePath(provider, path) => self.choose_runtime_path(provider, path),
            Action::DetectRuntimes => self.detect_runtimes(),
            Action::SetHideClaudeImports(hide) => self.set_hide_claude_imports(hide),
            Action::ChangeIntegration(provider, action) => {
                self.change_integration(provider, action)
            }
            Action::CheckWorktrees => self.check_worktrees(),
            Action::RemoveWorktree { id, force } => self.remove_worktree(id, force),
            Action::SetExternalSessions(settings) => {
                let previous = self.config.external_sessions.source_filter();
                self.config.external_sessions = settings;
                let filter = settings.source_filter();
                if previous != filter {
                    self.change_session_source_filter(filter);
                }
                self.changed();
            }
            Action::SetRestoreSessions(enabled) => {
                self.config.restore_sessions = enabled;
                self.save_workspace();
                self.changed();
            }
            Action::SetSessionFoldStrategy(strategy) => {
                if self.config.session_fold_strategy != strategy {
                    self.config.session_fold_strategy = strategy;
                    self.changed();
                }
            }
            #[cfg(test)]
            Action::NewAgentSession => self.new_session(None),
            Action::NewProjectSession(host, project) => {
                self.show_conversations();
                self.new_session(Some((host, project)));
            }
            Action::SetAgentDraft(text) => {
                if let Some(composer) = self.shown_composer_mut() {
                    composer.draft = text;
                    composer.changed();
                }
            }
            Action::AttachImages(attachments) => self.attach_images(attachments),
            Action::RemoveDraftImage(index) => {
                if let Some(composer) = self.shown_composer_mut()
                    && index < composer.images.len()
                {
                    composer.images.remove(index);
                    composer.changed();
                }
            }
            Action::AddDraftReference(mut reference) => {
                if reference.id == 0 {
                    self.chat.next_reference += 1;
                    reference.id = self.chat.next_reference;
                }
                if let Some(composer) = self.shown_composer_mut() {
                    composer.references.push(reference);
                    composer.changed();
                }
            }
            Action::RemoveDraftReference(id) => {
                if let Some(composer) = self.shown_composer_mut() {
                    let before = composer.references.len();
                    composer.references.retain(|item| item.id != id);
                    if composer.references.len() != before {
                        composer.changed();
                    }
                }
            }
            Action::ClearDraftReferences => {
                if let Some(composer) = self.shown_composer_mut()
                    && !composer.references.is_empty()
                {
                    composer.references.clear();
                    composer.changed();
                }
            }
            Action::AddReviewAnnotation {
                project_root,
                path,
                lines,
                is_diff,
                excerpt,
                comment,
            } => {
                self.annotations
                    .add(project_root, path, lines, is_diff, excerpt, comment);
            }
            Action::UpdateReviewAnnotation { id, comment } => {
                if self.annotations.update(id, comment.clone()) {
                    for composer in self.chat.composers.values_mut() {
                        for reference in &mut composer.references {
                            if matches!(
                                reference.source,
                                crate::drafts::ReferenceSource::Annotation { annotation_id, .. }
                                    if annotation_id == id
                            ) {
                                reference.comment = Some(comment.clone());
                            }
                        }
                    }
                }
            }
            Action::RemoveReviewAnnotation(id) => {
                self.annotations.remove(id);
            }
            Action::AttachAnnotationToDraft(id) => {
                if let Some(annotation) = self.annotations.get(id).cloned() {
                    let mut reference = annotation.to_reference();
                    self.chat.next_reference += 1;
                    reference.id = self.chat.next_reference;
                    if let Some(composer) = self.shown_composer_mut() {
                        if let Some(existing) = composer.references.iter_mut().find(|item| {
                            matches!(
                                item.source,
                                crate::drafts::ReferenceSource::Annotation { annotation_id, .. }
                                    if annotation_id == id
                            )
                        }) {
                            existing.comment = reference.comment;
                            existing.excerpt = reference.excerpt;
                        } else {
                            composer.references.push(reference);
                        }
                        composer.changed();
                    }
                }
            }
            Action::AttachAllAnnotationsToDraft => {
                let items: Vec<_> = self.annotations.items().to_vec();
                if !items.is_empty() {
                    let mut new_refs = Vec::new();
                    for item in items {
                        self.chat.next_reference += 1;
                        let mut reference = item.to_reference();
                        reference.id = self.chat.next_reference;
                        new_refs.push((item.id, reference));
                    }
                    if let Some(composer) = self.shown_composer_mut() {
                        for (annotation_id, reference) in new_refs {
                            if let Some(existing) = composer.references.iter_mut().find(|item| {
                                matches!(
                                    item.source,
                                    crate::drafts::ReferenceSource::Annotation {
                                        annotation_id: existing_id,
                                        ..
                                    } if existing_id == annotation_id
                                )
                            }) {
                                existing.comment = reference.comment;
                                existing.excerpt = reference.excerpt;
                            } else {
                                composer.references.push(reference);
                            }
                        }
                        composer.changed();
                    }
                }
            }
            Action::ImagesPrepared {
                conversation,
                job,
                results,
            } => self.images_prepared(conversation, job, results),
            Action::SetAgentCwd(cwd) => self.set_draft_folder(cwd),
            Action::SendAgentMessage => self.send_draft(false),
            Action::SteerAgentMessage => self.send_draft(true),
            Action::ForkSession(host_id, address) => {
                self.show_conversations();
                self.fork(host_id, address, None, true);
            }
            Action::ForkExternal => {
                if let Some(Selection::Session { host_id, address }) = self.chat.selection.clone() {
                    self.fork(host_id, address, None, true);
                }
            }
            Action::ForkThrough(through) => {
                if let Some((host_id, address)) = self.shown_source() {
                    self.fork(host_id, address, Some(through), false);
                }
            }
            Action::DismissFork => {
                if let Some(Selection::Session { host_id, address }) = self.chat.selection.clone() {
                    self.chat.dismissed.insert((host_id, address));
                }
            }
            Action::ForkWhenFinished => self.fork_when_finished(),
            Action::CancelPendingFork => self.cancel_deferred(),
            Action::Respond {
                pending_id,
                choice_id,
                feedback,
            } => self.respond(pending_id, choice_id, feedback),
            Action::EditAnswer {
                pending_id,
                question,
                edit,
            } => self.edit_answer(pending_id, question, edit),
            Action::AnswerQuestion {
                pending_id,
                answers,
            } => self.answer_question(pending_id, answers),
            Action::InterruptAgent => {
                self.session_write(|address, _| ClientOperation::Interrupt(address.clone()))
            }
            Action::SteerQueued(queue_id) => {
                self.queue_write(|session, revision| ClientOperation::SteerQueued {
                    session,
                    queue_id,
                    expected_revision: revision,
                })
            }
            Action::DeleteQueued(queue_id) => {
                self.queue_write(|session, revision| ClientOperation::CancelQueued {
                    session,
                    queue_id,
                    expected_revision: revision,
                })
            }
            Action::ResumeQueue => {
                self.queue_write(|session, revision| ClientOperation::ResumeQueue {
                    session,
                    expected_revision: revision,
                })
            }
            Action::EditQueued(queue_id) => self.edit_queued(queue_id),
            Action::SetAgentPermission(option) => {
                if !self.set_draft(|draft| draft.permission = Some(option)) {
                    self.configuration_write(|session, revision| ClientOperation::SetPermission {
                        session,
                        expected_revision: revision,
                        option,
                    });
                }
            }
            Action::SetAgentModel(model) => {
                let pick = model.clone();
                if !self.set_draft(|draft| {
                    draft.model = Some(pick);
                    draft.effort = None;
                }) {
                    self.configuration_write(|session, revision| ClientOperation::SetModel {
                        session,
                        expected_revision: revision,
                        option: model,
                    });
                }
            }
            Action::SetAgentEffort(level) => {
                let pick = (!level.is_empty()).then(|| level.clone());
                if !self.set_draft(|draft| draft.effort = pick) {
                    self.configuration_write(|session, revision| ClientOperation::SetEffort {
                        session,
                        expected_revision: revision,
                        option: level,
                    });
                }
            }
            Action::SetAgentWorktree(on) => {
                self.set_draft(|draft| draft.worktree = on);
            }
            Action::WantAgentModels => self.want_models(),
            Action::ReadEarlier => self.read_earlier(),
            Action::RetryImage(id) => self.retry_image(&id),
            Action::SetSessionQuery(query) => self.session_query = query,
            Action::ToggleWorkspaceProject(id) => {
                if !self.folded_workspace_projects.remove(&id) {
                    self.folded_workspace_projects.insert(id);
                }
            }
            Action::ToggleWorkspaceHost(id, host) => {
                let key = (id, host);
                if !self.folded_workspace_hosts.remove(&key) {
                    self.folded_workspace_hosts.insert(key);
                }
            }
            Action::SetSidebarWorkspaces(show) => self.set_sidebar_workspaces(show),
            Action::SelectWorkspace(id) => self.select_project_workspace(id),
            Action::WorkspaceGit(action) => self.workspace_git_action(action),
            Action::GithubProject(action) => self.apply_github_project(action),
            Action::RefreshGithubQuota => self.refresh_github_quota(),
            Action::EditProjectWorkspace(edit) => self.edit_project_workspace(edit),
            // Open already, it keeps what was typed and takes the keyboard back.
            Action::OpenSearch(tab) => self.open_search(tab),
            Action::FocusHistory(focus) => self.history_focus = focus,
            Action::CloseQuickOpen => self.quick_open = None,
            Action::SelectQuickOpen(selection, side) => {
                if let Some(side) = side.filter(|_| self.chat.selection.is_some()) {
                    if !self.place_beside_selection(selection, side) {
                        return false;
                    }
                } else {
                    self.pin(selection.clone());
                    self.reveal_tab(&selection);
                    self.open_selection(selection);
                }
                self.show_conversations();
                self.quick_open = None;
            }
            Action::SetQuickOpenQuery(query) => {
                if let Some(open) = &mut self.quick_open {
                    if query.starts_with('>') {
                        open.tab = SearchTab::Commands;
                    }
                    if open.query != query {
                        open.additional_history_pages = 0;
                    }
                    open.query = query;
                    open.selected = 0;
                }
            }
            Action::LoadMoreHistorySearch => {
                if let Some(open) = &mut self.quick_open {
                    open.additional_history_pages = open.additional_history_pages.saturating_add(1);
                }
            }
            Action::OpenFind => match &mut self.find {
                Some(find) => find.focus = true,
                None => {
                    self.find = Some(Find {
                        focus: true,
                        shown: self.chat.selection.clone(),
                        ..Default::default()
                    })
                }
            },
            Action::CloseFind => self.find = None,
            Action::FindStep(back) => {
                if let Some(find) = &mut self.find {
                    find.step(back);
                }
            }
            Action::SetFilter(filter) => {
                if self.filter != filter
                    && let Some(open) = &mut self.quick_open
                {
                    open.additional_history_pages = 0;
                }
                self.filter = filter;
            }

            Action::SetChatAgent(provider) => self.set_draft_agent(provider),
            Action::Select(selection) => {
                self.show_conversations();
                self.open_selection(selection);
            }
            Action::SwitchHost(scope) => {
                // A focus is on one Host's project.
                self.history_focus = None;
                if let Some(open) = &mut self.quick_open {
                    open.project = None;
                    open.additional_history_pages = 0;
                }
                self.switch_host(scope);
            }
            Action::ToggleMission => self.toggle_mission(),
            Action::CloseMission => self.mission = None,
            Action::ClearPaneAlert(pane) => {
                self.pane_alerts.remove(&pane);
            }
            Action::MissionStep(delta) => self.step_mission(delta),
            Action::MissionRow { delta, columns } => self.step_mission_row(delta, columns),
            Action::MissionOpen(target) => {
                self.show_conversations();
                self.open_mission_target(target);
            }
            Action::ShowTab(tab) => self.show_window_tab(WindowTab::Conversation(tab)),
            Action::OpenProjectFiles(host, project) => self.open_project_files(&host, &project),
            Action::OpenProjectFile(root, path, diff) => self.open_project_file(root, path, diff),
            Action::ShowProjectFiles(root) => self.show_project_files(root),
            Action::CloseProjectFiles(root) => self.close_project_files(&root),
            Action::PinTab if self.active_project_files().is_some() => self.pin_file_tab(),
            Action::PinTab => self.pin_shown(),
            Action::CloseTab(tab) => self.close_tabs(&[tab], true),
            Action::CloseOtherTabs(tab) => self.close_other_tabs(tab),
            Action::CloseTabsRight(tab) => self.close_tabs_right(tab),
            Action::ReopenTab => {
                self.show_conversations();
                self.reopen_tab();
            }
            Action::StepTab(delta) => self.step_tab(delta),
            Action::NthTab(n) => self.nth_tab(n),
            Action::NewTab => {
                self.show_conversations();
                self.new_tab();
            }
            Action::NewPane(side) => self.new_pane(side),
            Action::FoldTabGroup(group) => self.fold_tab_group(group),
            Action::SplitPane { pane, side } => self.split_pane(pane, side),
            Action::MovePane { pane, target, side } => self.move_pane(pane, &target, side),
            Action::ReorderTab { tab, target, after } => self.reorder_tab(tab, &target, after),
            Action::MergeTab { tab, target, side } => self.merge_tab(tab, &target, side),
            Action::PaneToTab(pane) => self.pane_to_tab(pane, None),
            Action::PaneToTabAt {
                pane,
                target,
                after,
            } => self.pane_to_tab(pane, Some((target, after))),
            Action::SelectPane(pane) => self.select_pane(pane),
            Action::ClosePane => {
                if let Some(root) = self
                    .active_project_file_tab()
                    .map(|tab| tab.path().to_owned())
                {
                    self.close_project_files(&root);
                } else {
                    self.close_pane();
                }
            }
            Action::SetPaneRatio { tab, path, ratio } => self.set_pane_ratio(&tab, &path, ratio),
            Action::StepPane(dir) => self.step_pane(dir),
            Action::NudgePane(dir) => self.nudge_pane(dir),
            Action::SetMarks {
                host_id,
                address,
                archived,
            } => self.set_marks(&host_id, &address, Some(archived), None),
            Action::RefreshHistory => {
                let hosts: Vec<_> = self.hosts.listed().map(|s| s.host_id.clone()).collect();
                for host in hosts {
                    let refresh = ClientOperation::Observe(ObservationOperation::RefreshHistory);
                    let _ = self.hosts.submit(&host, refresh);
                }
            }
            Action::DismissOutside => self.dismiss_outside(),

            Action::SetSystemNotifications(enabled) => {
                self.config.system_notify = enabled;
                self.changed();
            }

            Action::SetNotificationSound(enabled) => {
                self.config.notify_sound = enabled;
                self.changed();
            }
            Action::SetShowHistory(show) => {
                if self.config.show_history != show {
                    self.config.show_history = show;
                    if show {
                        self.sidebar_collapsed = false;
                    }
                    self.changed();
                }
            }
            Action::ToggleSessionSidebar => self.session_sidebar_open = !self.session_sidebar_open,
            Action::ChooseSidebarProject => {
                self.session_sidebar_choosing = true;
                self.session_sidebar_project = None;
            }
            Action::BrowseSidebarProject(host, id) => {
                if self
                    .local_file_projects()
                    .any(|(h, p)| *h == host && p.id == id)
                {
                    self.session_sidebar_choosing = false;
                    self.session_sidebar_project = Some((host, id));
                }
            }
            Action::UseSessionProject => self.use_session_project(),
            Action::ToggleSidebar => self.sidebar_collapsed = !self.sidebar_collapsed,
            Action::PrefetchAccountUsage(host) => self.hosts.prefetch_account_usage(&host),
            Action::ShowUsage => self.usage_open = true,
            Action::CloseUsage => self.usage_open = false,
            Action::RefreshAccountUsage => self.refresh_account_usage(),
            Action::ToggleStatusMonitor => {
                self.monitor.open = !self.monitor.open;
                if self.monitor.open {
                    self.refresh_status_monitor();
                }
            }
            Action::CloseStatusMonitor => {
                self.monitor.open = false;
            }
            Action::RefreshStatusMonitor => self.refresh_status_monitor(),
            Action::SetInputStyle(style) => {
                if self.config.input_style != style {
                    self.config.input_style = style;
                    self.changed();
                }
            }
            Action::SetFontSizes(sizes) => {
                if sizes.is_valid() && sizes != self.config.font_sizes {
                    self.config.font_sizes = sizes;
                    self.changed();
                }
            }
            Action::SetTheme(id) => {
                if let Some(theme) = crate::theme::BUILTINS.iter().find(|theme| theme.id == id)
                    && theme.remember(&mut self.config.themes)
                {
                    self.changed();
                }
            }
            Action::SetAppearance(appearance) => {
                if self.config.appearance != appearance {
                    self.config.appearance = appearance;
                    self.changed();
                }
            }
            Action::OpenProjectImport(host) => {
                self.project_import_dialog = Some(ProjectImportChoice {
                    antigravity: true,
                    claude: true,
                    codex: true,
                });
                self.forget_import();
                self.projects_on(host);
            }
            Action::AskRemoveProject(host, cwd, name) => {
                self.project_removal = Some((cwd, name));
                self.forget_removal();
                self.projects_on(host);
            }
            Action::CloseRemoveProject => {
                self.project_removal = None;
                self.forget_removal();
            }
            Action::CloseProjectImport => {
                self.project_import_dialog = None;
                self.forget_import();
            }
            Action::ImportProjects(sources) => self.import_projects(sources),
            Action::RemoveProject(id) => self.remove_project(id),
            Action::AddProject { host, path, name } => self.add_project(host, path, name),
            Action::OpenInEditor { language, code } => {
                self.editor_error = None;
                self.editor_opens.push((language, code));
            }
            Action::EditorFailed(error) => self.editor_error = Some(error),
            Action::OpenUrl(url) => {
                self.editor_error = None;
                self.url_opens.push(url);
            }
            Action::RequestPortForward {
                host_id,
                url,
                remote_port,
            } => {
                if self.is_local(&host_id) {
                    self.url_opens.push(url);
                } else if let Some(existing) = self.hosts.slot(&host_id).and_then(|slot| {
                    slot.port_forwards
                        .iter()
                        .find(|f| f.remote_port == remote_port)
                        .cloned()
                }) {
                    let rewritten = port_forwards::rewrite_loopback_url(&url, existing.local_port);
                    self.url_opens.push(rewritten);
                } else {
                    let host_name = self.host_name(&host_id);
                    self.port_forward_prompt = Some(port_forwards::PortForwardPrompt {
                        host_id,
                        host_name,
                        url,
                        remote_port,
                    });
                }
            }
            Action::ConfirmPortForward {
                host_id,
                remote_port,
                url,
            } => {
                self.hosts
                    .start_port_forward(host_id, remote_port, Some(url));
            }
            Action::StartPortForward {
                host_id,
                remote_port,
            } => {
                self.hosts.start_port_forward(host_id, remote_port, None);
            }
            Action::StopPortForward {
                host_id,
                remote_port,
            } => {
                self.hosts.stop_port_forward(host_id, remote_port);
            }
            Action::PortForwardsUpdated {
                host_id,
                forwards,
                error,
                open_url,
            } => {
                self.hosts.port_forwards_updated(&host_id, forwards, error);
                if let Some(url) = open_url {
                    self.url_opens.push(url);
                }
            }
            Action::ShowChat if self.chat_open => self.chat_focus_requested = true,
            Action::OpenChat | Action::ShowChat => {
                self.settings_open = false;
                self.settings_focus_requested = false;
                if !self.chat_open {
                    self.reset_main_window();
                }
                self.chat_open = true;
                self.chat_focus_requested = true;
            }
            Action::CloseChat => {
                self.chat_open = false;
                self.chat_focus_requested = false;
                self.settings_open = false;
                self.settings_focus_requested = false;
                self.cancel_pairing_if_showing();
            }
            Action::SetRemoteEnabled(..)
            | Action::StartPairing
            | Action::ClosePairing
            | Action::ExpandConnectionSettings(_)
            | Action::EditPeer(..)
            | Action::SavePeer
            | Action::RetryPeer
            | Action::BeginDeviceRename(..)
            | Action::EditDeviceName(..)
            | Action::SaveDeviceName
            | Action::RevokeDevice(..) => self.apply_remote(action),
            Action::SetLanguage(language) => {
                if self.config.language != language {
                    self.config.language = language;
                    self.changed();
                }
            }
            Action::IntegrationLater(provider) => {
                self.integration_later.insert(provider);
            }
            Action::InstallIntegration(provider) => {
                self.chat.integration_asked.insert(provider);
                self.change_integration(
                    provider,
                    meerkat_protocol::view::IntegrationAction::Install,
                );
            }
            Action::DismissIntegrationNotice(provider) => {
                self.chat.integration_asked.remove(&provider);
                let own = self.integration_status(provider);
                if let Some(update) = own.and_then(|status| status.auto_update.clone()) {
                    self.chat.update_dismissed.insert(provider, update);
                }
            }
            Action::IntegrationNever(provider) => {
                use meerkat_protocol::view::Provider;
                let prompts = &mut self.config.integration_prompts;
                match provider {
                    Provider::Antigravity => return false,
                    Provider::Claude => prompts.claude = meerkat::config::Prompt::Never,
                    Provider::Codex => prompts.codex = meerkat::config::Prompt::Never,
                }
                self.changed();
            }
            Action::SetLaunchAtLogin(enabled) => {
                self.login_item_request = Some(LoginItemRequest::Set(enabled));
            }
            Action::LoginItemChecked(status, error) => {
                self.login_item = Some(status);
                self.system_error = error;
            }
            Action::OpenSettingsPage(page) => {
                self.open_settings_page(page);
                self.apply(Action::Settings);
            }
            Action::ToggleSettingsHost(key) => {
                if self.expanded_settings_host.as_ref() == Some(&key) {
                    self.expanded_settings_host = None;
                } else if self.settings_page == SettingsPage::Host(key.clone()) {
                    self.expanded_settings_host = Some(key);
                } else {
                    self.apply(Action::OpenSettingsPage(SettingsPage::Host(key)));
                }
            }
            Action::OpenHostSection(key, tab) => {
                self.manage_host(&key);
                self.expanded_settings_host = Some(key.clone());
                self.settings_page = SettingsPage::Host(key);
                self.apply(Action::SetHostTab(tab));
                self.usage_open = tab == HostTab::Usage;
                if tab == HostTab::Worktrees && self.settings_online() {
                    self.check_worktrees();
                }
            }
            Action::SetHostTab(tab) => {
                self.host_tab = tab;
                if tab == HostTab::Overview {
                    self.refresh_trusted_directories();
                    self.refresh_status_monitor();
                }
            }
            Action::RefreshTrustedDirectories => self.refresh_trusted_directories(),
            Action::Settings => {
                self.system_locale = crate::locale::system_locale();
                // The user may have changed the login item in System Settings meanwhile.
                self.login_item_request
                    .get_or_insert(LoginItemRequest::Refresh);
                if !self.chat_open {
                    self.reset_main_window();
                }
                self.chat_open = true;
                self.settings_open = true;
                if self.host_tab == HostTab::Overview {
                    self.refresh_trusted_directories();
                    self.refresh_status_monitor();
                }
                self.settings_focus_requested = true;
                // Settings take the content area; Mission Control has no place over them.
                self.mission = None;
            }
            Action::ShowFiles(files) => {
                self.panel = match &self.panel {
                    Some(Panel::Files { files: open }) if *open == files => None,
                    _ => (!files.is_empty()).then_some(Panel::Files { files }),
                };
            }
            Action::ShowAgents(focus) => {
                self.panel = match (&self.panel, focus) {
                    (Some(Panel::Agents { .. }), None) => None,
                    (_, focus) => Some(Panel::Agents { focus }),
                };
            }
            Action::ClosePanel => {
                self.panel = None;
                self.preview_expanded = false;
            }
            Action::SetPreviewExpanded(expanded) => {
                self.preview_expanded = expanded && matches!(self.panel, Some(Panel::Preview(_)));
            }
            Action::PreviewFile { target, base } => {
                let mut back = Vec::new();
                // A link inside the preview: back returns to the file it was in.
                if base.is_some()
                    && let Some(Panel::Preview(open)) = self.panel.take()
                {
                    back = open.back;
                    back.push((open.target, open.base));
                }
                self.preview(target, base, back);
            }
            Action::PreviewBack => {
                if let Some(Panel::Preview(open)) = &mut self.panel
                    && let Some((target, base)) = open.back.pop()
                {
                    let back = std::mem::take(&mut open.back);
                    self.preview(target, Some(base), back);
                }
            }
            Action::TogglePreviewSource => {
                if let Some(Panel::Preview(open)) = &mut self.panel {
                    open.source = !open.source;
                }
            }
            Action::OpenHostFile { host_id, open } => {
                if self.is_local(&host_id) {
                    self.file_opens.push(open);
                } else {
                    self.editor_error = Some(
                        self.locale()
                            .text(
                                "This file is on the remote Host; open it on that computer.",
                                "该文件在远程 Host 上，请在那台电脑上打开。",
                            )
                            .into(),
                    );
                }
            }
            Action::OpenFile(_) | Action::OpenFileWith { .. } if !self.files_here() => {
                // A path of another machine: what it names is not here (its preview is the
                // Host's to read).
                self.editor_error = Some(
                    self.locale()
                        .text(
                            "This file is on the remote Host; open it on that computer.",
                            "该文件在远程 Host 上，请在那台电脑上打开。",
                        )
                        .into(),
                );
            }
            Action::OpenFile(open) => self.file_opens.push(open),
            Action::OpenFileWith { opener, path, line } => {
                // Showing a file in its folder is no way to open it.
                let key = opener.key();
                if opener != Opener::Reveal && self.config.open_with.as_deref() != Some(key) {
                    self.config.open_with = Some(key.to_owned());
                    self.changed();
                }
                self.file_opens.push(FileOpen::new(opener, path, line));
            }
            Action::AppsFound(apps) => self.apps = Some(apps),
            Action::CloseSettings => self.close_settings(),
            #[cfg(any(target_os = "macos", feature = "diagnostics", test))]
            Action::CloseWindows => {
                self.chat_open = false;
                self.chat_focus_requested = false;
                self.settings_open = false;
                self.settings_focus_requested = false;
                self.cancel_pairing_if_showing();
            }
            Action::ToggleDesktop => {
                self.config.show_desktop = !self.config.show_desktop;
                self.changed();
            }

            Action::SetDesktopFps(fps) => {
                self.config.fps = fps.clamp(1, 30);
                self.changed();
            }

            Action::SetTrayStatus(status) => {
                self.config.status = status;
                self.changed();
            }
            Action::ToggleDesktopAnimation => {
                self.config.animate_desktop = !self.config.animate_desktop;
                self.changed();
            }
            Action::SetDesktopAnimation(animation) => {
                if self.config.desktop_animation != animation {
                    self.config.desktop_animation = animation;
                    self.custom_pet.reset();
                    self.save_now();
                }
            }
            Action::SetDesktopSpriteFps(fps) => self.custom_pet.set_sequence_fps(fps),
            Action::CancelDesktopSprite => self.custom_pet.discard(),
            Action::SaveDesktopSprite => {
                if !self.configuration_load_failed {
                    self.save_custom_sprite();
                }
            }
            Action::SetDesktopSpritePlayback(playback) => {
                if self.config.custom_sprite_playback != playback {
                    self.config.custom_sprite_playback = playback;
                    self.custom_pet.reset();
                    self.changed();
                }
            }
            Action::PlayDesktopSprite => self.custom_pet.start(self.animation.active_time()),
            Action::WindowMoved(kind, placement) => {
                // Never replace a failed-to-load configuration merely because a window moved.
                if !self.position_autosave {
                    return false;
                }
                let saved = match kind {
                    WindowKind::Desktop => &mut self.config.desktop_position,
                    WindowKind::Settings => &mut self.config.settings_position,
                    WindowKind::Main => &mut self.config.main_window_position,
                };
                if saved.as_ref() != Some(&placement) {
                    *saved = Some(placement);
                    self.changed();
                }
            }
            Action::MainWindowMaximized(maximized) => {
                if self.position_autosave && self.config.main_window_maximized != maximized {
                    self.config.main_window_maximized = maximized;
                    self.changed();
                }
            }
            Action::MainWindowResized(size) => {
                if self.position_autosave && self.config.main_window_size != Some(size) {
                    self.config.main_window_size = Some(size);
                    self.changed();
                }
            }
            Action::ResetDesktopPosition => {
                self.config.position = [100., 200.];
                self.config.desktop_position = None;
                self.desktop_snapshot = None;
                self.desktop_restore = None;
                self.changed();
            }
            Action::DesktopUpdateReady(version) => self.desktop_update = Some(version),
            Action::DesktopUpdateChoice(restart) => {
                if self.desktop_update.take().is_some() && restart && self.quit == QuitFlow::None {
                    self.restart_for_update = true;
                    return self.request_quit();
                }
            }
            Action::Quit => return self.request_quit(),
            // The system ends the session: nothing is asked, the Host is left running.
            #[cfg(any(target_os = "macos", test))]
            Action::SystemQuit => return true,
            Action::QuitChoice(choice) => return self.quit_choice(choice),
        }
        self.sync_session_sidebar();
        false
    }
    /// Whether the main window offers to install `agent`'s plugin: the platform has the
    /// plugins, its CLI is found and the plugin is missing, and the user has neither put
    /// the offer off nor refused it.
    pub fn integration_prompt(&self, provider: meerkat_protocol::view::Provider) -> bool {
        use meerkat_protocol::view::{IntegrationState, Provider};
        let prompts = &self.config.integration_prompts;
        let asking = match provider {
            Provider::Antigravity => return false,
            Provider::Claude => prompts.claude,
            Provider::Codex => prompts.codex,
        } == meerkat::config::Prompt::Ask;
        let found = self
            .runtime_probe(provider)
            .is_some_and(|probe| matches!(probe.result, Some(Ok(_))));
        self.integration_status(provider)
            .is_some_and(|status| status.supported && status.state == IntegrationState::Missing)
            && asking
            && !self.integration_later.contains(&provider)
            && !self.integration_busy(provider)
            && found
    }
    /// Code blocks to open off the UI thread; a failure comes back as `EditorFailed`.
    pub fn take_editor_opens(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.editor_opens)
    }
    /// Previewed files to open outside meerkat, off the UI thread; a failure comes back as
    /// `EditorFailed`.
    pub fn take_file_opens(&mut self) -> Vec<crate::system::FileOpen> {
        std::mem::take(&mut self.file_opens)
    }
    /// Web and mail links to open off the UI thread; a failure comes back as `EditorFailed`.
    pub fn take_url_opens(&mut self) -> Vec<String> {
        std::mem::take(&mut self.url_opens)
    }

    pub fn take_port_forward_prompt(&mut self) -> Option<port_forwards::PortForwardPrompt> {
        self.port_forward_prompt.take()
    }
    /// Whether the apps of the side panel's Open menu are to be found, off the UI thread;
    /// they come back as `AppsFound`.
    pub fn take_apps_lookup(&mut self) -> bool {
        std::mem::take(&mut self.apps_lookup)
    }
    /// What the side panel's Open button opens files with, as last chosen from its menu.
    pub fn opener(&self) -> Option<Opener> {
        self.config.open_with.as_deref().and_then(Opener::from_key)
    }
    /// Images to make ready off the UI thread; each job comes back as `ImagesPrepared`.
    pub fn take_image_jobs(&mut self) -> Vec<ImageJob> {
        std::mem::take(&mut self.image_jobs)
    }
    pub fn take_login_item_request(&mut self) -> Option<LoginItemRequest> {
        self.login_item_request.take()
    }
    #[cfg(test)]
    pub fn needs_position_update(&self, kind: WindowKind, snapshot: WindowSnapshot) -> bool {
        let previous = match kind {
            WindowKind::Desktop => self.desktop_snapshot,
            WindowKind::Settings => self.settings_snapshot,
            WindowKind::Main => return true,
        };
        previous != Some(snapshot)
    }
    /// Native event snapshots also arrive outside interactive drags.
    /// Return a native desktop position to restore on the first observation.
    #[cfg(test)]
    pub fn observe_position(
        &mut self,
        kind: WindowKind,
        snapshot: WindowSnapshot,
        monitors: &[Monitor],
    ) -> Option<[f32; 2]> {
        if !snapshot.scale.is_finite()
            || snapshot.scale <= 0.
            || snapshot
                .position
                .iter()
                .chain(snapshot.size.iter())
                .any(|x| !x.is_finite())
            || !self.needs_position_update(kind, snapshot)
        {
            return None;
        }
        let previous = match kind {
            WindowKind::Desktop => self.desktop_snapshot.replace(snapshot),
            WindowKind::Settings => self.settings_snapshot.replace(snapshot),
            WindowKind::Main => {
                if let Some(placement) = capture(snapshot.position, monitors) {
                    self.apply(Action::WindowMoved(kind, placement));
                }
                return None;
            }
        };
        let pending = match kind {
            WindowKind::Desktop => &mut self.desktop_restore,
            WindowKind::Settings => &mut self.settings_restore,
            WindowKind::Main => unreachable!("main position is restored at window creation"),
        };
        if let Some(saved) = pending.as_ref() {
            let target = restore(saved, snapshot.size, monitors)?;
            if target
                .iter()
                .zip(snapshot.position)
                .any(|(a, b)| (a - b).abs() > 0.5)
            {
                // Scale/decoration events can precede the asynchronous native move.
                // Reissue only on a new native snapshot; never schedule a retry timer.
                return Some(target);
            }
            *pending = None;
        }
        if previous.is_none() {
            let saved = match kind {
                WindowKind::Desktop => self.config.desktop_position.clone().or_else(|| {
                    capture(self.config.position.map(|v| v * snapshot.scale), monitors)
                }),
                WindowKind::Settings => self.config.settings_position.clone(),
                WindowKind::Main => unreachable!("main position is restored at window creation"),
            };
            if let Some(target) = saved
                .as_ref()
                .and_then(|saved| restore(saved, snapshot.size, monitors))
                && target
                    .iter()
                    .zip(snapshot.position)
                    .any(|(a, b)| (a - b).abs() > 0.5)
            {
                *pending = saved;
                return Some(target);
            }
        }
        if let Some(placement) = capture(snapshot.position, monitors) {
            self.apply(Action::WindowMoved(kind, placement));
        }
        None
    }
    #[cfg(test)]
    pub fn take_settings_focus_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_focus_requested)
    }

    fn save_custom_sprite(&mut self) {
        let result = self
            .custom_pet
            .save_draft(&self.config_path)
            .and_then(|(id, staged)| {
                let mut config = self.config.clone();
                config.desktop_animation = meerkat::config::DesktopAnimation::Custom;
                config.custom_sprite_id = Some(id.clone());
                if let Err(error) = config.save(&self.config_path) {
                    if let Some(path) = staged
                        && let Err(cleanup) = std::fs::remove_file(&path)
                    {
                        log::warn!(
                            "Cannot remove staged desktop sprite {}: {cleanup}",
                            path.display()
                        );
                    }
                    return Err(error);
                }
                self.config = config;
                self.position_autosave = true;
                self.custom_pet.accept_draft(id.clone());
                self.configuration_saved();
                meerkat::custom_sprite::prune_assets(&self.config_path, &id);
                Ok(())
            });
        if let Err(error) = result {
            self.custom_pet.error = Some(error);
        }
    }

    fn configuration_saved(&mut self) {
        self.configuration_save_failed = false;
        self.dirty_since = None;
        self.error = None;
    }

    pub fn save_delay(&self) -> Option<Duration> {
        if self.configuration_load_failed
            || self.configuration_recovery_pending
            || self.configuration_save_failed
        {
            return None;
        }
        self.dirty_since
            .map(|t| Duration::from_millis(250).saturating_sub(t.elapsed()))
    }
    pub fn flush(&mut self) {
        if self.configuration_load_failed || self.configuration_recovery_pending {
            return;
        }
        if self.dirty_since.is_some() {
            match self.config.save(&self.config_path) {
                Ok(()) => {
                    log::debug!("Configuration saved to {}", self.config_path.display());
                    self.configuration_saved();
                }
                Err(e) => {
                    log::error!(
                        "Cannot save configuration at {}: {e}",
                        self.config_path.display()
                    );
                    self.configuration_save_failed = true;
                    self.error = Some(e);
                }
            }
        }
    }
    /// Whether take_worker_commands, take_editor_opens, take_file_opens,
    /// take_url_opens, take_apps_lookup or take_image_jobs would yield work now: the main
    /// window wakes the root, which alone sends it.
    #[cfg(test)]
    pub fn has_dispatchable_jobs(&self) -> bool {
        self.hosts.has_commands()
            || !self.editor_opens.is_empty()
            || !self.file_opens.is_empty()
            || !self.url_opens.is_empty()
            || self.apps_lookup
            || !self.image_jobs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_sprite_save_keeps_the_previous_asset_and_draft_when_settings_cannot_be_saved() {
        use meerkat::{
            config::DesktopAnimation,
            custom_sprite::{asset_path, storage_dir},
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut state = State::new(Config::default(), path.clone(), true, None);
        let stage = |state: &mut State, filename, color| {
            let image = directory.path().join(filename);
            image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
                .save(&image)
                .unwrap();
            state.desktop_sprite_imported(meerkat::custom_sprite::Sprite::import(vec![image]));
            assert!(state.custom_pet.has_draft(), "{:?}", state.custom_pet.error);
        };

        stage(&mut state, "first.png", [0, 200, 0, 255]);
        state.apply(Action::SaveDesktopSprite);
        let first = Config::load(&path).unwrap();
        let id = first.custom_sprite_id.as_deref().unwrap();
        assert_eq!(first.desktop_animation, DesktopAnimation::Custom);
        assert!(crate::pet::CustomPet::load(&path, &first).available());

        let previous_settings = path.with_extension("original");
        std::fs::rename(&path, &previous_settings).unwrap();
        std::fs::create_dir(&path).unwrap();
        stage(&mut state, "second.png", [200, 0, 0, 255]);
        state.apply(Action::SaveDesktopSprite);
        assert_eq!(state.config.custom_sprite_id.as_deref(), Some(id));
        assert!(state.custom_pet.has_draft());
        assert!(state.custom_pet.error.is_some());
        assert_eq!(std::fs::read_dir(storage_dir(&path)).unwrap().count(), 1);

        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(previous_settings, &path).unwrap();
        state.apply(Action::SaveDesktopSprite);
        let second = Config::load(&path).unwrap();
        assert_ne!(second.custom_sprite_id.as_deref(), Some(id));
        assert!(!asset_path(&path, id).unwrap().exists());
        assert!(!state.custom_pet.has_draft());
    }

    #[test]
    fn language_action_switches_immediately_and_persists() {
        use meerkat_presentation::language::{Language, Locale};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path.clone(),
            true,
            None,
        );
        state.apply(Action::SetLanguage(Language::Chinese));
        assert_eq!(state.locale(), Locale::Chinese);
        state.flush();
        assert_eq!(Config::load(&path).unwrap().language, Language::Chinese);
        state.apply(Action::SetLanguage(Language::English));
        assert_eq!(state.locale(), Locale::English);
        state.apply(Action::SetLanguage(Language::Auto));
        assert_eq!(state.locale(), state.system_locale);
        state.flush();
        assert_eq!(Config::load(&path).unwrap().language, Language::Auto);
        state.apply(Action::SetLanguage(Language::Auto));
        assert_eq!(state.save_delay(), None);
    }

    #[test]
    fn animation_switch_persists_without_changing_visibility_or_pause() {
        use meerkat::config::DesktopAnimation;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let config = Config {
            show_desktop: false,
            animate_desktop: false,
            ..Default::default()
        };
        let mut state = State::new(
            crate::state::fixtures::with_history(config),
            path.clone(),
            true,
            None,
        );
        state.apply(Action::SetDesktopAnimation(DesktopAnimation::Otter));
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.desktop_animation, DesktopAnimation::Otter);
        assert!(!saved.show_desktop);
        assert!(!saved.animate_desktop);
        state.apply(Action::SetDesktopAnimation(DesktopAnimation::Meerkat));
        assert_eq!(
            Config::load(&path).unwrap().desktop_animation,
            DesktopAnimation::Meerkat
        );
    }

    #[test]
    fn every_settings_action_requests_focus_without_changing_config() {
        let directory = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            directory.path().join("settings.json"),
            true,
            None,
        );
        let before = state.config.clone();
        assert!(state.take_settings_focus_request());
        assert!(!state.take_settings_focus_request());
        for _ in 0..2 {
            assert!(!state.apply(Action::Settings));
            assert!(state.settings_open);
            assert!(state.take_settings_focus_request());
            assert!(!state.take_settings_focus_request());
        }
        state.apply(Action::Settings);
        state.apply(Action::CloseWindows);
        assert!(!state.take_settings_focus_request());
        assert_eq!(state.config, before);
        assert_eq!(state.save_delay(), None);
    }

    #[test]
    fn closing_operation_windows_keeps_companion_running_and_can_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            directory.path().join("settings.json"),
            true,
            None,
        );
        let before = state.config.clone();
        assert!(!state.apply(Action::CloseWindows));
        assert!(!state.settings_open);
        assert_eq!(state.config, before);
        assert_eq!(state.save_delay(), None);
        assert!(!state.apply(Action::Settings));
        assert!(state.settings_open);
        assert!(state.apply(Action::Quit));
    }

    #[test]
    fn opening_settings_rereads_the_login_item_the_user_may_have_changed() {
        use crate::system::{LoginItem, LoginItemRequest};
        let directory = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            directory.path().join("settings.json"),
            false,
            None,
        );
        assert_eq!(
            state.take_login_item_request(),
            Some(LoginItemRequest::Refresh)
        );
        assert_eq!(state.take_login_item_request(), None);
        state.apply(Action::LoginItemChecked(LoginItem::Enabled, None));
        assert_eq!(state.login_item, Some(LoginItem::Enabled));
        state.apply(Action::Settings);
        assert_eq!(
            state.take_login_item_request(),
            Some(LoginItemRequest::Refresh)
        );
    }

    #[test]
    fn login_item_toggle_is_a_system_request_not_a_saved_setting() {
        use crate::system::{LoginItem, LoginItemRequest};
        let directory = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            directory.path().join("settings.json"),
            true,
            None,
        );
        state.take_login_item_request();
        let before = state.config.clone();
        state.apply(Action::SetLaunchAtLogin(true));
        // Reopening Settings must not downgrade a pending change to a refresh.
        state.apply(Action::Settings);
        assert_eq!(
            state.take_login_item_request(),
            Some(LoginItemRequest::Set(true))
        );
        assert_eq!(state.config, before);
        assert_eq!(state.save_delay(), None);
        state.apply(Action::LoginItemChecked(
            LoginItem::Disabled,
            Some("Operation not permitted".into()),
        ));
        assert_eq!(state.login_item, Some(LoginItem::Disabled));
        assert_eq!(
            state.system_error.as_deref(),
            Some("Operation not permitted")
        );
        state.apply(Action::LoginItemChecked(LoginItem::Enabled, None));
        assert_eq!(state.system_error, None);
    }

    /// Launching the app again (the Dock, Finder, Spotlight, a repeated launch) brings the
    /// main window forward as it is; only from closed does it open as Open Meerkat does.
    #[test]
    fn launching_again_brings_the_main_window_forward_as_it_is() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path,
            false,
            None,
        );
        state.apply(Action::OpenChat);
        let shown = shown_session();
        state.apply(Action::Select(shown.clone()));
        state.apply(Action::Settings);
        state.chat_focus_requested = false;
        state.apply(Action::ShowChat);
        assert_eq!(state.chat.selection, Some(shown));
        assert!(state.settings_open, "Settings stay");
        assert!(state.chat_focus_requested, "brought forward");
        state.apply(Action::CloseChat);
        state.apply(Action::ShowChat);
        assert!(state.chat_open && state.chat_focus_requested);
    }

    /// A session of the Host the tests stand for.
    fn shown_session() -> Selection {
        Selection::session(&fixtures::host(), &fixtures::address("s"))
    }

    /// The main window opens again on what it showed, from any entry, closed or open.
    #[test]
    fn opening_the_main_window_returns_to_what_it_showed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path,
            false,
            None,
        );
        state.apply(Action::OpenChat);
        let shown = shown_session();
        state.apply(Action::Select(shown.clone()));
        for open in [Action::OpenChat, Action::ShowChat] {
            state.apply(Action::CloseChat);
            state.apply(open);
            assert!(state.chat_open);
            assert_eq!(state.chat.selection, Some(shown.clone()));
        }
        state.apply(Action::OpenChat);
        assert_eq!(state.chat.selection, Some(shown), "open already");
    }

    #[test]
    fn find_opens_on_what_is_shown_and_reopening_keeps_its_text() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path,
            true,
            None,
        );
        let shown = shown_session();
        state.apply(Action::Select(shown.clone()));
        state.apply(Action::OpenFind);
        let find = state.find.as_mut().expect("open");
        assert!(find.focus, "the field takes the keyboard");
        assert_eq!(find.shown, Some(shown));
        find.query = "cargo".into();
        find.focus = false;
        state.apply(Action::OpenFind);
        let find = state.find.as_ref().unwrap();
        assert_eq!(find.query, "cargo");
        assert!(find.focus, "back in the field");
        state.apply(Action::CloseFind);
        assert!(state.find.is_none());
    }

    #[test]
    fn find_steps_round_the_ends_and_reveals_where_it_lands() {
        let step = |current: Option<usize>, count: usize, back: bool| {
            let mut find = Find {
                current,
                count,
                ..Default::default()
            };
            find.step(back);
            (find.current, find.reveal)
        };
        assert_eq!(step(Some(0), 3, false), (Some(1), true));
        assert_eq!(step(Some(2), 3, false), (Some(0), true));
        assert_eq!(step(Some(0), 3, true), (Some(2), true));
        assert_eq!(step(Some(2), 3, true), (Some(1), true));
        // Not picked yet: from the ends.
        assert_eq!(step(None, 3, false), (Some(0), true));
        assert_eq!(step(None, 3, true), (Some(2), true));
        assert_eq!(
            step(Some(0), 0, false),
            (Some(0), false),
            "nothing to go to"
        );
    }
}

#[cfg(test)]
mod position_tests {
    use super::*;
    use meerkat::positions::{Monitor, WindowKind, WindowSnapshot};
    fn snapshot(position: [f32; 2]) -> WindowSnapshot {
        WindowSnapshot {
            position,
            size: [128., 128.],
            scale: 1.,
        }
    }
    #[test]
    fn native_movement_saves_without_a_drag_response_and_unchanged_events_stay_idle() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path.clone(),
            false,
            None,
        );
        let monitors = [Monitor {
            id: "main".into(),
            origin: [0., 0.],
            size: [1920., 1080.],
            scale: 1.,
        }];
        state.observe_position(WindowKind::Desktop, snapshot([100., 200.]), &monitors);
        state.flush();
        state.observe_position(WindowKind::Desktop, snapshot([300., 400.]), &monitors);
        state.observe_position(WindowKind::Settings, snapshot([600., 500.]), &monitors);
        state.flush();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.desktop_position.unwrap().offset, [300., 400.]);
        assert_eq!(loaded.settings_position.unwrap().offset, [600., 500.]);
        assert!(!state.needs_position_update(WindowKind::Desktop, snapshot([300., 400.])));
        assert_eq!(state.save_delay(), None);
        state.apply(Action::CloseWindows);
        state.apply(Action::Settings);
        assert_eq!(
            state.observe_position(WindowKind::Settings, snapshot([0., 0.]), &monitors),
            Some([600., 500.])
        );
        // A stale event after issuing restoration must not overwrite the saved position.
        state.observe_position(WindowKind::Settings, snapshot([0., 0.]), &monitors);
        assert_eq!(
            state.config.settings_position.as_ref().unwrap().offset,
            [600., 500.]
        );
    }
    #[test]
    fn automatic_position_capture_preserves_a_config_that_failed_loading() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, "corrupt but recoverable source").unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path.clone(),
            true,
            Some("Invalid settings".into()),
        );
        let monitors = [Monitor {
            id: "main".into(),
            origin: [0., 0.],
            size: [1920., 1080.],
            scale: 1.,
        }];
        state.observe_position(WindowKind::Desktop, snapshot([100., 200.]), &monitors);
        state.apply(Action::MainWindowResized([1400., 900.]));
        state.flush();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "corrupt but recoverable source"
        );
        assert_eq!(state.error.as_deref(), Some("Invalid settings"));
        assert_eq!(state.save_delay(), None);
    }
    #[test]
    fn main_window_reopens_at_its_last_size_fitted_to_the_screen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let default = [1280., 800.];
        let screen = |size| {
            move || {
                vec![Monitor {
                    id: "main".into(),
                    origin: [0., 0.],
                    size,
                    scale: 1.,
                }]
            }
        };
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            path.clone(),
            false,
            None,
        );
        state.apply(Action::OpenChat);
        assert_eq!(
            state.main_window_size(default, 1., screen([1920., 1080.])),
            default
        );
        state.apply(Action::MainWindowResized([1400., 900.]));
        state.apply(Action::MainWindowMaximized(true));
        // A changed builder size would become a resize command fighting the user's drag;
        // monitors are queried once per opening, not every frame.
        assert_eq!(
            state.main_window_size(default, 1., || unreachable!()),
            default
        );
        state.flush();
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.main_window_size, Some([1400., 900.]));
        assert!(saved.main_window_maximized);
        state.apply(Action::MainWindowMaximized(false));
        state.flush();
        assert!(!Config::load(&path).unwrap().main_window_maximized);
        state.apply(Action::CloseChat);
        state.apply(Action::Settings);
        assert_eq!(
            state.main_window_size(default, 1., screen([1920., 1080.])),
            [1400., 900.]
        );
        let mut restarted = State::new(
            crate::state::fixtures::with_history(saved),
            path,
            false,
            None,
        );
        restarted.apply(Action::OpenChat);
        assert_eq!(
            restarted.main_window_size(default, 1., screen([1280., 770.])),
            [1280., 770.]
        );
        // Zoomed logical points are larger, so fewer of them fit on the same screen.
        restarted.apply(Action::CloseChat);
        restarted.apply(Action::OpenChat);
        assert_eq!(
            restarted.main_window_size(default, 2., screen([1280., 770.])),
            [640., 385.]
        );
    }
    #[test]
    fn dpi_event_during_restore_does_not_save_the_initial_os_placement() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            settings_position: Some(meerkat::positions::WindowPosition {
                monitor: "main".into(),
                offset: [600., 500.],
            }),
            ..Default::default()
        };
        let mut state = State::new(
            crate::state::fixtures::with_history(config),
            directory.path().join("settings.json"),
            true,
            None,
        );
        let monitors = [Monitor {
            id: "main".into(),
            origin: [0., 0.],
            size: [1920., 1080.],
            scale: 1.,
        }];
        assert_eq!(
            state.observe_position(WindowKind::Settings, snapshot([0., 0.]), &monitors),
            Some([600., 500.])
        );
        let mut changed = snapshot([0., 0.]);
        changed.scale = 2.;
        changed.size = [130., 130.];
        state.observe_position(WindowKind::Settings, changed, &monitors);
        assert_eq!(
            state.config.settings_position.as_ref().unwrap().offset,
            [600., 500.]
        );
        assert_eq!(state.save_delay(), None);
        state.observe_position(WindowKind::Settings, snapshot([600., 500.]), &monitors);
        state.observe_position(WindowKind::Settings, snapshot([700., 550.]), &monitors);
        assert_eq!(
            state.config.settings_position.as_ref().unwrap().offset,
            [700., 550.]
        );
    }
    #[test]
    fn restoration_reclamps_after_window_size_changes_at_screen_edge() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            settings_position: Some(meerkat::positions::WindowPosition {
                monitor: "main".into(),
                offset: [1800., 900.],
            }),
            ..Default::default()
        };
        let mut state = State::new(
            crate::state::fixtures::with_history(config),
            directory.path().join("settings.json"),
            true,
            None,
        );
        let monitors = [Monitor {
            id: "main".into(),
            origin: [0., 0.],
            size: [1920., 1080.],
            scale: 1.,
        }];
        assert_eq!(
            state.observe_position(WindowKind::Settings, snapshot([0., 0.]), &monitors),
            Some([1792., 900.])
        );
        let changed = WindowSnapshot {
            position: [1792., 900.],
            size: [150., 150.],
            scale: 1.,
        };
        assert_eq!(
            state.observe_position(WindowKind::Settings, changed, &monitors),
            Some([1770., 900.])
        );
        assert_eq!(state.save_delay(), None);
    }
}

#[cfg(test)]
mod chat_tests {
    use super::*;

    #[test]
    fn close_operation_windows_preserves_companion() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            dir.path().join("settings.json"),
            false,
            None,
        );
        state.apply(Action::OpenChat);
        state.apply(Action::Settings);
        state.apply(Action::CloseWindows);
        assert!(!state.chat_open && !state.settings_open);
        assert!(state.config.show_desktop);
        state.apply(Action::OpenChat);
        assert!(state.chat_open);
    }
}

#[cfg(test)]
mod chat_window_tests {
    use super::*;
    #[test]
    fn settings_entry_opens_main_window_and_close_returns_to_chat() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            dir.path().join("settings.json"),
            false,
            None,
        );
        state.apply(Action::Settings);
        assert!(state.chat_open && state.settings_open);
        state.apply(Action::CloseSettings);
        assert!(state.chat_open && !state.settings_open);
        state.apply(Action::Settings);
        state.apply(Action::CloseChat);
        assert!(!state.operation_windows_open());
        state.apply(Action::Settings);
        state.apply(Action::OpenChat);
        assert!(state.chat_open && !state.settings_open);
    }

    #[test]
    fn settings_startup_uses_main_window() {
        let dir = tempfile::tempdir().unwrap();
        let state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            dir.path().join("settings.json"),
            true,
            None,
        );
        assert!(state.chat_open && state.settings_open);
    }

    #[test]
    fn closing_settings_keeps_chat_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = State::new(
            crate::state::fixtures::with_history(Config::default()),
            dir.path().join("settings.json"),
            true,
            None,
        );
        state.apply(Action::OpenChat);
        state.apply(Action::CloseSettings);
        assert!(state.chat_open);
        assert!(!state.settings_open);
        assert!(state.operation_windows_open());
    }
}
