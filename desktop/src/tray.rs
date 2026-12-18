use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
/// What the user adds to a draft: a file dropped on the window or copied, or pixels pasted.
#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    File(std::path::PathBuf),
    #[cfg_attr(not(test), allow(dead_code))] // Retained State action covered by model regressions.
    Pixels(image::RgbaImage),

    EncodedImage(Vec<u8>),
}
/// What the user does, and what the desktop's own work reports back. What goes to a Host
/// is a protocol request ([`Action::HostOperation`] and the Actions that compose one);
/// what a Host tells back comes from the Host worker ([`Action::ClientEvent`],
/// [`Action::HostReply`]). The rest acts on the desktop's state first: what is shown, the
/// composers, the windows.
#[derive(Clone, Debug)]
pub enum Action {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    ScanBuddy,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    PairBuddy(String),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CancelBuddyPairing,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    ReconnectBuddy(String),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    SelectBuddy(String),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    ForgetBuddy(String),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    RemoveBuddyPairing(String),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    SetBuddyVolume(String, u8),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    BuddyEvent(u64, u64, crate::buddy::Event),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    SetBuddyApprovalSound(String, bool),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    SetBuddyCompletionSound(String, bool),
    // Hosts through the protocol client (`hosts`, `host_setup`): the Host worker sends what
    // a client reported. The windows compose their requests through their own Actions;
    // `HostOperation` and `UpdateHostSettings` are the raw entry points tests and the
    // diagnostics self-test send (marked `allow(dead_code)` outside tests).
    /// Asks about the local Host service's installation: connect to it (installing and
    /// starting it when needed), or start it at login. Never a Host business setting.
    SetupLocalHost(crate::host_setup::LocalSetupAction),
    /// Checks the bundled Host against the installed local Host service, from Settings.
    CheckHostRelease,
    /// Install the independent Host executable delivered with desktop.
    InstallBundledHost,
    HostUpdateNoticeShown(String),
    DismissHostUpdateNotice,
    DesktopUpdateReady(String),
    DesktopUpdateChoice(bool),
    UpdateHostFromNotice,
    /// Gets a Host program: bundled, from a file, a staged file the user confirmed, or
    /// a staged one declined (dropped).
    AcquireHost(crate::host_package::Acquire),
    /// The user confirmed replacing the Host with a staged program that is not newer than
    /// the one running.
    ReplaceHostAnyway,
    /// The user leaves a busy Host as it is: the page returns to what it showed before.
    CancelHostBusy,
    /// The user chose to cancel the work keeping the Host busy: the change is asked again.
    ForceHostBusy,
    /// Stop or restart a remote Host this desktop is the owner of; `cancel_running` after
    /// the busy confirmation.
    MaintainRemoteHost {
        host_id: meerkat_protocol::view::HostId,
        action: crate::hosts::RemoteMaintenance,
        cancel_running: bool,
    },
    /// The user leaves a busy remote Host as it is.
    DismissRemoteBusy(meerkat_protocol::view::HostId),
    /// The user chose to cancel the work keeping a remote Host busy: asked again.
    ForceRemoteBusy(meerkat_protocol::view::HostId),
    /// Start at login on or off, on a remote Host this desktop is the owner of.
    SetRemoteAutoStart {
        host_id: meerkat_protocol::view::HostId,
        enabled: bool,
    },
    /// How a remote stop or restart ended, from the Host worker.
    RemoteMaintenance(
        meerkat_protocol::view::HostId,
        crate::hosts::MaintenanceOutcome,
    ),
    /// What bringing up the local Host came to, from the Host worker.
    LocalSetup(crate::host_setup::LocalSetupEvent),
    /// How a Host release check or acquisition ended, from the Host worker.
    HostRelease(crate::hosts::ReleaseEvent),
    /// What a Host's client reported, with what it re-read, from the Host worker.
    ClientEvent {
        host_id: meerkat_protocol::view::HostId,
        event: crate::hosts::ClientUpdate,
    },
    /// A protocol request for Host `host_id`; refused while it is offline.
    #[cfg_attr(not(test), allow(dead_code))]
    HostOperation {
        host_id: meerkat_protocol::view::HostId,
        operation: meerkat_protocol::view::ClientOperation,
    },
    /// Changes Host `host_id`'s business settings from the revision its read model holds.
    #[cfg_attr(not(test), allow(dead_code))]
    UpdateHostSettings {
        host_id: meerkat_protocol::view::HostId,
        patch: meerkat_protocol::view::HostSettingsPatch,
    },
    /// Pairs with a remote Host from its pairing string (its QR code's text). `address` is
    /// one typed for it (empty when the link's will do); `relay`, as typed, the relay to
    /// reach it through when its addresses do not answer (empty: none).
    PreparePeerIdentity,
    ResetConfiguration,
    ConfigurationRecovered(Result<Box<meerkat::config::Config>, String>, u64),
    PairRemoteHost {
        link: String,
        address: String,
        relay: String,
    },
    /// Reaches saved remote Host `host_id` at `address` first and through the relay at
    /// `relay` when that does not answer (empty: direct only); it reconnects.
    SetRemoteConnection {
        host_id: meerkat_protocol::view::HostId,
        address: String,
        relay: String,
    },
    /// Puts away why the last connection change was refused.
    DismissConnectionError,
    /// What the Host worker reports of pairing and of remote Hosts not connected yet.
    RemoteHost(crate::hosts::RemoteHostEvent),
    /// Forgets a paired remote Host here (the Host keeps the device until revoked there).
    ForgetRemoteHost(meerkat_protocol::view::HostId),
    /// Stops connecting to a saved remote Host from here, and closes its connection; the
    /// pairing stays, and so it stays after a restart.
    DisconnectRemote(meerkat_protocol::view::HostId),
    /// Connects a remote Host disconnected here again.
    ConnectRemote(meerkat_protocol::view::HostId),
    /// Starts giving a saved remote Host a name of this desktop's own (its alias).
    BeginHostRename(meerkat_protocol::view::HostId),
    EditHostAlias(String),
    /// Saves the alias as typed; blank goes back to the name its computer reports.
    SaveHostAlias,
    #[cfg_attr(not(test), allow(dead_code))] // Retained State action covered by model regressions.
    CancelHostRename,
    /// Settings' Host pages manage a remote Host, or this machine's for `None`.
    SetSettingsHost(Option<meerkat_protocol::view::HostId>),
    /// Opens Settings on a page: a Host's opens on its overview.
    OpenSettingsPage(crate::state::SettingsPage),
    /// Shows a part of the Host page.
    SetHostTab(crate::state::HostTab),
    ToggleSettingsHost(crate::state::HostKey),
    OpenHostSection(crate::state::HostKey, crate::state::HostTab),
    RefreshTrustedDirectories,
    /// Whether this machine's Host service is used: off disconnects this desktop's client
    /// to it (the service runs on), on connects again.
    SetUseLocalHost(bool),
    /// Whether starting the desktop starts a stopped local Host service.
    SetLaunchLocalHost(bool),
    /// Whether quitting the desktop stops the local Host service.
    SetStopLocalHostOnQuit(bool),
    /// How a request State queued for Host `host_id` ended, from the Host worker.
    HostReply {
        host_id: meerkat_protocol::view::HostId,
        ticket: crate::hosts::Ticket,
        reply: crate::hosts::HostReply,
    },
    /// The user edited the path of an Agent's runtime: the field shows the edit until the
    /// Host's settings have it.
    EditRuntimePath(meerkat_protocol::view::Provider, String),
    /// The field of an Agent's runtime path was left: an edit goes to the Host's settings.
    RuntimePathLeft(meerkat_protocol::view::Provider),
    /// A runtime picked in the file panel: it goes to the Host's settings, then the Host
    /// detects the runtimes again.
    ChooseRuntimePath(meerkat_protocol::view::Provider, String),
    /// Asks the local Host to detect the Agents' runtimes again.
    DetectRuntimes,
    /// Whether the local Host lists Codex's copies of Claude sessions.
    SetHideClaudeImports(bool),
    /// Installs, trusts or removes an Agent's plugin on the local Host.
    ChangeIntegration(
        meerkat_protocol::view::Provider,
        meerkat_protocol::view::IntegrationAction,
    ),
    /// What the sidebar's search narrows the list to; empty for everything.
    SetSessionQuery(String),
    SetSidebarWorkspaces(bool),
    ToggleWorkspaceProject(u64),
    ToggleWorkspaceHost(u64, String),
    SelectWorkspace(u64),
    WorkspaceGit(crate::state::workspace_git::Action),
    GithubProject(crate::state::github_projects::GithubProjectAction),
    RefreshGithubQuota,
    EditProjectWorkspace(meerkat::config::project_workspaces::Edit),
    /// Opens the search center on a page, or puts the keyboard back in its field.
    OpenSearch(crate::state::SearchTab),
    /// Focuses the sidebar's history on a project, or drops the focus.
    FocusHistory(Option<(meerkat_protocol::view::HostId, String)>),
    CloseQuickOpen,
    /// Opens the search result in a kept tab or beside the current pane.
    SelectQuickOpen(crate::state::Selection, Option<crate::state::Side>),
    /// What the panel's field holds; the first match is chosen.
    SetQuickOpenQuery(String),
    LoadMoreHistorySearch,
    /// Opens the find bar over the conversation shown, or puts the keyboard back in it.
    OpenFind,
    CloseFind,
    /// The next match of the find bar's text, or with `true` the one before.
    FindStep(bool),
    SetFilter(crate::session_list::Filter),
    SetRestoreSessions(bool),
    SetShowHistory(bool),
    SetSessionFoldStrategy(meerkat::config::SessionFoldStrategy),

    SetSystemNotifications(bool),

    SetNotificationSound(bool),
    SetExternalSessions(meerkat::config::ExternalSessions),
    SetLanguage(meerkat_presentation::language::Language),
    /// The appearance, from the app menu (Settings edit the config in place).
    SetAppearance(meerkat::config::Appearance),
    SetFontSizes(meerkat::config::FontSizes),
    SetTheme(&'static str),
    SetInputStyle(meerkat::config::InputStyle),
    /// Opens the dialog pairing with another Host.
    /// Chooses the Agent of the new session's draft shown, which new sessions use from now
    /// on (the Host's default).
    SetChatAgent(meerkat_protocol::view::Provider),
    /// Shows a session, or a draft not sent yet; a thread on Codex's shared daemon is joined.
    Select(crate::state::Selection),
    /// Shows one Host in the sidebar, or every one, coming back to what it showed last
    /// unless tabs are kept.
    SwitchHost(crate::state::HostScope),
    /// Shows a tab, without moving the sidebar's Host.
    ShowTab(crate::state::Selection),
    OpenProjectFiles(meerkat_protocol::view::HostId, String),
    OpenProjectFile(
        std::path::PathBuf,
        std::path::PathBuf,
        Option<crate::project_files::git::Diff>,
    ),
    ShowProjectFiles(std::path::PathBuf),
    CloseProjectFiles(std::path::PathBuf),
    /// Opens Mission Control over the conversations, or closes it.
    ToggleMission,
    CloseMission,
    /// Stops a pane's alert: the user clicked or scrolled in it, or typed in it selected.
    ClearPaneAlert(crate::state::Selection),
    /// Moves Mission Control's choice by that many items, wrapping around.
    MissionStep(i32),
    /// Moves Mission Control's choice a row up (`delta` < 0) or down, the cards laid out
    /// `columns` to a row.
    MissionRow {
        delta: i32,
        columns: usize,
    },
    /// Goes to what Mission Control's choice stands for, and closes it.
    MissionOpen(crate::state::MissionTarget),
    /// Keeps the tab shown (the preview) as a tab.
    PinTab,
    CloseTab(crate::state::Selection),
    CloseOtherTabs(crate::state::Selection),
    CloseTabsRight(crate::state::Selection),
    /// Opens again the last tab closed.
    ReopenTab,
    /// Shows the tab this many places from the one shown (1 the next, -1 the one before).
    StepTab(i32),
    /// Shows the tab at this place (from 1); 9 the last.
    NthTab(usize),
    /// A new thread in a tab of its own.
    NewTab,
    /// Splits the selected pane with a new thread draft.
    NewPane(crate::state::Side),
    FoldTabGroup(crate::state::TabGroup),
    /// Puts a session (or draft) beside the pane selected, in the tab shown, and selects it;
    /// one already in a tab is selected there instead.
    #[cfg_attr(not(test), allow(dead_code))]
    // Retained State action covered by model regressions.
    SplitPane {
        pane: crate::state::Selection,
        side: crate::state::Side,
    },
    /// Moves a pane of a split tab beside another pane of the same tab.
    MovePane {
        pane: crate::state::Selection,
        target: crate::state::Selection,
        side: crate::state::Side,
    },
    ReorderTab {
        tab: crate::state::Selection,
        target: crate::state::Selection,
        after: bool,
    },
    MergeTab {
        tab: crate::state::Selection,
        target: crate::state::Selection,
        side: crate::state::Side,
    },
    /// Takes a pane out of its split tab into a tab of its own.
    PaneToTab(crate::state::Selection),
    PaneToTabAt {
        pane: crate::state::Selection,
        target: crate::state::Selection,
        after: bool,
    },
    /// Selects a pane, showing its tab.
    SelectPane(crate::state::Selection),
    /// Closes the pane selected; the tab with it when it is the tab's only pane.
    ClosePane,
    /// Sets the share of the split at `path` in `tab`.
    SetPaneRatio {
        tab: crate::state::Selection,
        path: crate::state::SplitPath,
        ratio: f32,
    },
    /// Selects the pane next to the one selected in that direction.
    StepPane(crate::state::Dir),
    /// Moves the divider nearest the pane selected one step in that direction.
    NudgePane(crate::state::Dir),
    /// Archives (or with `false` unarchives) a session, from its row's menu.
    SetMarks {
        host_id: meerkat_protocol::view::HostId,
        address: meerkat_protocol::view::SessionAddress,
        archived: bool,
    },
    /// Lists both Agents' history again, on every Host listed.
    RefreshHistory,
    /// Marks handled what Mission Control lists of the sessions in no tab (忽略全部).
    DismissOutside,
    /// Reads the messages before those the session shown shows.
    ReadEarlier,
    /// Retries fetching an image of the selected conversation.
    RetryImage(String),
    /// A new thread's draft in place of the one shown (an unsent draft is reused). The
    /// window starts new threads in tabs (`NewTab`); tests drive drafts with it.
    #[cfg(test)]
    NewAgentSession,
    ToggleSidebar,
    ToggleSessionSidebar,
    UseSessionProject,
    ChooseSidebarProject,
    BrowseSidebarProject(meerkat_protocol::view::HostId, String),
    /// Opens the project import dialog for Host `HostId`, with both sources checked.
    OpenProjectImport(meerkat_protocol::view::HostId),
    /// Closes the project import dialog, forgetting what its import came to here.
    CloseProjectImport,
    /// Imports the projects these Agents know into the project list of the dialog's Host.
    ImportProjects(Vec<meerkat_protocol::view::Provider>),
    /// Asks before removing the project of this folder and name from Host `HostId`'s list.
    AskRemoveProject(meerkat_protocol::view::HostId, String, String),
    /// Closes the removal confirmation without removing.
    CloseRemoveProject,
    /// Removes the project of this ID (the folder its list keeps) from the list of the
    /// confirmation's Host; the confirmation closes once the Host took it.
    RemoveProject(String),
    /// Adds this folder (a path on that Host) to Host `HostId`'s project list, once the
    /// list is read.
    AddProject {
        host: meerkat_protocol::view::HostId,
        path: String,
        name: Option<String>,
    },
    /// A new session's draft on Host `HostId`, in its project of this ID.
    NewProjectSession(meerkat_protocol::view::HostId, String),
    /// Opens the diffs of a run's file changes in the side panel or closes that same view.
    ShowFiles(Vec<meerkat_protocol::view::FileChange>),
    /// Opens the background agent list, focused on the Agent call with this
    /// `tool_use_id`; with `None` while the list is open, closes it.
    ShowAgents(Option<String>),
    /// Closes the side panel.
    ClosePanel,
    SetPreviewExpanded(bool),
    /// Opens what a file link points to in the side panel, read by the Host: relative to
    /// `base`, the folder of the file previewed (a link inside the preview), else to the
    /// session's folder (a link in a message).
    PreviewFile {
        target: String,
        base: Option<String>,
    },
    /// Goes back to the file previewed before the link followed inside the preview.
    PreviewBack,
    /// Switches a Markdown preview between rendered and source.
    TogglePreviewSource,
    /// Opens a folder or file of Host `host_id` outside meerkat (a project's or session's,
    /// from the sidebar); only this computer's Host's are here.
    OpenHostFile {
        host_id: meerkat_protocol::view::HostId,
        open: crate::system::FileOpen,
    },
    /// Opens a previewed file outside meerkat; a failure comes back as `EditorFailed`.
    #[cfg_attr(not(test), allow(dead_code))]
    // Retained State action covered by model regressions.
    OpenFile(crate::system::FileOpen),
    /// Opens a previewed file with what the side panel's Open menu chose, which the menu's
    /// button then opens files with; a failure comes back as `EditorFailed`.
    OpenFileWith {
        opener: crate::system::Opener,
        path: String,
        line: Option<usize>,
    },
    /// What the side panel's Open menu offers, as found off the UI thread.
    AppsFound(Vec<crate::system::App>),
    SetAgentDraft(String),
    /// Adds images to the current conversation's draft, once read and made fit to send off
    /// the UI thread (see [`ImageJob`](crate::state::ImageJob)).
    AttachImages(Vec<Attachment>),
    /// Takes the image at this index out of the current conversation's draft.
    RemoveDraftImage(usize),
    /// Adds a context reference (quoted message, file snippet, or review annotation) to the
    /// current conversation's draft.
    AddDraftReference(crate::drafts::ContextReference),
    /// Removes a context reference by id from the current conversation's draft.
    RemoveDraftReference(u64),
    /// Clears all context references from the current conversation's draft.
    ClearDraftReferences,
    /// Saves a new review annotation for a source file, document, or diff selection (RM-008).
    AddReviewAnnotation {
        project_root: String,
        path: String,
        lines: Option<(usize, usize)>,
        is_diff: bool,
        excerpt: String,
        comment: String,
    },
    /// Updates the comment text of an existing review annotation.
    UpdateReviewAnnotation {
        id: u64,
        comment: String,
    },
    /// Deletes a saved review annotation by id.
    RemoveReviewAnnotation(u64),
    /// Attaches a saved review annotation to the active conversation's draft.
    AttachAnnotationToDraft(u64),
    /// Attaches all saved review annotations to the active conversation's draft.
    AttachAllAnnotationsToDraft,
    /// The images made ready by the [`ImageJob`](crate::state::ImageJob) `job` for the draft
    /// written under `conversation`, each under its file's name (empty for pasted pixels).
    ImagesPrepared {
        conversation: crate::state::Selection,
        job: u64,
        results: Vec<(
            String,
            Result<meerkat_presentation::images::Image, meerkat_presentation::images::PrepareError>,
        )>,
    },
    /// Where the new session's draft runs: a project's folder, a folder chosen from disk, or
    /// empty for none.
    SetAgentCwd(String),
    SendAgentMessage,
    /// Hides the Fork offer of the session shown; the draft stays.
    DismissFork,
    /// Opens a Fork of the session shown, with its draft; its first message forks it.
    ForkExternal,
    /// Opens a Fork of the session shown that keeps it through the reply this Fork ID
    /// names (`MessageView::fork_id`); its first message forks it. The original's draft
    /// stays.
    ForkThrough(String),
    /// Opens a Fork of the session viewed read-only once it stops running.
    ForkWhenFinished,
    /// Stops waiting to fork; the draft goes back to the composer.
    CancelPendingFork,
    /// Opens a Fork of this session, from its row's menu, with its draft; the Fork's first
    /// message forks it.
    ForkSession(
        meerkat_protocol::view::HostId,
        meerkat_protocol::view::SessionAddress,
    ),
    /// Answers a pending request of the session shown with one of its choices; `feedback`
    /// goes with a plan kept planning.
    Respond {
        pending_id: String,
        choice_id: String,
        feedback: Option<String>,
    },
    /// Changes the answer put together for question `question` (its index) of the session
    /// shown's pending request `pending_id`.
    EditAnswer {
        pending_id: String,
        question: usize,
        edit: crate::state::answers::AnswerEdit,
    },
    /// Answers the questions of the session shown's pending request `pending_id`, one
    /// answer each.
    AnswerQuestion {
        pending_id: String,
        answers: Vec<meerkat_protocol::view::QuestionAnswer>,
    },
    /// Stops the current conversation's turn; what is queued then waits to be resumed.
    InterruptAgent,
    /// Steers the current conversation's draft into the turn running (⌘/Ctrl+Enter); with
    /// none running, sends it as `SendAgentMessage` does.
    SteerAgentMessage,
    /// Steers the current conversation's queued message of this id into the turn running;
    /// with none running, it goes as the next turn now, even while the queue is paused.
    SteerQueued(String),
    /// Takes the current conversation's queued message of this id into its draft to edit:
    /// sending the draft changes it where it waits.
    EditQueued(String),
    /// Drops the current conversation's queued message of this id.
    DeleteQueued(String),
    /// Lets the current conversation's paused queue go on.
    ResumeQueue,
    /// How the current conversation's permission asks are decided: its process takes it
    /// now (Codex with its next turn), else the next one launches with it.
    SetAgentPermission(meerkat_protocol::view::PermissionSelection),
    /// Which model the current conversation runs, by the option's id: its process takes
    /// it now (Codex with its next turn), else the next one launches with it.
    SetAgentModel(String),
    /// Whether the current conversation, not sent yet, runs in a new git worktree of its
    /// project (`true`) or in the project folder itself.
    SetAgentWorktree(bool),
    /// The reasoning effort the current conversation runs at, one its model takes: its
    /// process takes it now (Codex with its next turn), else the next one launches with it.
    SetAgentEffort(String),
    /// The model list of the current conversation's Agent is wanted: read it unless known.
    WantAgentModels,
    // Sent by the remote control settings tab, which keeps what they edit; they go to the
    // local Host's remote management.
    /// Turns the local Host's remote control on or off, a Host business setting.
    SetRemoteEnabled(bool),
    /// Starts pairing a phone; the code shows once the Host has it.
    StartPairing,
    /// Closes the pairing code or its result, which cancels the pairing.
    ClosePairing,
    ExpandConnectionSettings(bool),
    EditPeer(crate::state::PeerDraft),
    SavePeer,
    RetryPeer,
    RevokeDevice(String),
    BeginDeviceRename(String),
    EditDeviceName(String),
    SaveDeviceName,
    /// Asks the local Host which of its worktree folders exist.
    CheckWorktrees,
    /// Deletes a worktree of the local Host; `force` despite uncommitted changes.
    RemoveWorktree {
        id: String,
        force: bool,
    },
    PrefetchAccountUsage(meerkat_protocol::view::HostId),
    /// Opens the Agents' account usage: its submenu in ☰ shows.
    ShowUsage,
    CloseUsage,
    /// Has the Hosts the usage shows read it now, however recent their last read: the
    /// answers arrive as the watched usage changes.
    RefreshAccountUsage,
    /// Opens or closes the Status Monitor panel showing Desktop and Host resource usage.
    ToggleStatusMonitor,
    /// Closes the Status Monitor panel.
    CloseStatusMonitor,
    /// Refreshes Desktop and visible target Host resource metrics on demand.
    RefreshStatusMonitor,
    /// Opens a code block of a message in the first installed code editor.
    OpenInEditor {
        language: String,
        code: String,
    },
    /// Opening a code block in an editor failed for this reason.
    EditorFailed(String),
    /// Opens a web or mail link of a message in the default browser or mail app; a failure
    /// comes back as `EditorFailed`.
    OpenUrl(String),
    /// Requests forwarding a remote Host's loopback URL to local `127.0.0.1` and opening it.
    RequestPortForward {
        host_id: meerkat_protocol::view::HostId,
        url: String,
        remote_port: u16,
    },
    /// Confirms establishing a local loopback port forward and opening the rewritten URL.
    ConfirmPortForward {
        host_id: meerkat_protocol::view::HostId,
        remote_port: u16,
        url: String,
    },
    /// Starts a local loopback forward to `remote_port` on remote Host `host_id` (from Settings).
    StartPortForward {
        host_id: meerkat_protocol::view::HostId,
        remote_port: u16,
    },
    /// Stops an active port forward on `host_id`.
    StopPortForward {
        host_id: meerkat_protocol::view::HostId,
        remote_port: u16,
    },
    /// Worker notification carrying the current active port forwards for `host_id`.
    PortForwardsUpdated {
        host_id: meerkat_protocol::view::HostId,
        forwards: Vec<crate::hosts::ActivePortForward>,
        error: Option<String>,
        open_url: Option<String>,
    },
    /// Puts the install offer off until the next run.
    IntegrationLater(meerkat_protocol::view::Provider),
    /// Stops offering to install the plugin, for good.
    IntegrationNever(meerkat_protocol::view::Provider),
    /// Installs an Agent's plugin from the offer above the conversation window, which then
    /// says what the install came to.
    InstallIntegration(meerkat_protocol::view::Provider),
    /// Puts away what the offer's install came to.
    DismissIntegrationNotice(meerkat_protocol::view::Provider),
    OpenChat,
    /// Launching the app again or clicking the desktop pet: brings the main window forward
    /// as it is, or opens it as [`Action::OpenChat`] does when closed.
    ShowChat,
    CloseChat,
    CloseSettings,
    SetLaunchAtLogin(bool),
    /// Login item status read back from the OS, with the error of a failed change.
    LoginItemChecked(crate::system::LoginItem, Option<String>),
    Settings,
    #[cfg(any(target_os = "macos", feature = "diagnostics", test))]
    #[cfg_attr(not(test), allow(dead_code))]
    // Retained State action covered by model regressions.
    CloseWindows,
    ToggleDesktop,
    ToggleDesktopAnimation,

    SetDesktopFps(u32),

    // Used by the native self-test.
    #[cfg_attr(not(any(feature = "diagnostics", test)), allow(dead_code))]
    SetTrayStatus(meerkat::config::Status),
    SetDesktopAnimation(meerkat::config::DesktopAnimation),
    SetDesktopSpriteFps(u32),
    CancelDesktopSprite,
    SaveDesktopSprite,
    SetDesktopSpritePlayback(meerkat::custom_sprite::Playback),
    PlayDesktopSprite,
    /// Quit from the tray or menu: stops the local Host first when the setting says so.
    Quit,
    /// macOS logout, restart or shutdown: exits at once, without a question or a Host stop.
    #[cfg(any(target_os = "macos", test))]
    #[cfg_attr(not(test), allow(dead_code))]
    // Retained State action covered by model regressions.
    SystemQuit,
    /// The answer to the busy question a quit asked.
    QuitChoice(crate::state::QuitChoice),
    WindowMoved(
        meerkat::positions::WindowKind,
        meerkat::positions::WindowPosition,
    ),
    /// Inner size of the main window in logical points, recorded for its next opening.
    MainWindowResized([f32; 2]),
    MainWindowMaximized(bool),
    ResetDesktopPosition,
}
static MENU_HIDES_MAIN_WINDOW: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn create(icon: Icon, dispatch: impl Fn(Action) + Send + Sync + 'static) -> (TrayIcon, Menu) {
    let dispatch = std::sync::Arc::new(dispatch);
    #[cfg(target_os = "windows")]
    {
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        let dispatch = dispatch.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                dispatch(Action::OpenChat);
            }
        }));
    }
    let menu = Menu::new();
    // The app sets the words, which follow the language and what the pet does.
    let [chat, settings, desktop, play_desktop, quit] = labels(
        meerkat_presentation::language::Locale::English,
        false,
        true,
        true,
    )
    .map(|label| MenuItem::new(label, true, None));
    let separator = || tray_icon::menu::PredefinedMenuItem::separator();
    menu.append_items(&[
        &chat,
        &settings,
        &separator(),
        &desktop,
        &play_desktop,
        &separator(),
        &quit,
    ])
    .expect("create tray menu");
    let ids = [
        chat.id().clone(),
        settings.id().clone(),
        desktop.id().clone(),
        play_desktop.id().clone(),
        quit.id().clone(),
    ];
    // The tray and desktop pet share this event handler.
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        #[cfg(target_os = "macos")]
        if desktop_menu_secondary_activation() {
            return;
        }
        if let Some(i) = ids.iter().position(|id| *id == event.id) {
            dispatch(
                [
                    if MENU_HIDES_MAIN_WINDOW.load(std::sync::atomic::Ordering::Relaxed) {
                        Action::CloseChat
                    } else {
                        Action::ShowChat
                    },
                    Action::Settings,
                    Action::ToggleDesktop,
                    Action::ToggleDesktopAnimation,
                    Action::Quit,
                ][i]
                    .clone(),
            );
        }
    })));
    let builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_tooltip("Meerkat · Idle");
    #[cfg(target_os = "windows")]
    let builder = builder.with_menu_on_left_click(false);
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon);
    let tray = builder.build().expect("create tray icon");
    (tray, menu)
}

/// The tray menu's words: each item says the one thing it does now, so the pet's items
/// follow whether it shows (`desktop_shown`) and moves (`animating`).
pub fn labels(
    locale: meerkat_presentation::language::Locale,
    main_visible: bool,
    desktop_shown: bool,
    animating: bool,
) -> [&'static str; 5] {
    [
        if main_visible {
            locale.text("Hide Meerkat", "隐藏 Meerkat")
        } else {
            locale.text("Show Meerkat", "显示 Meerkat")
        },
        locale.text("Settings…", "设置…"),
        if desktop_shown {
            locale.text("Hide desktop pet", "隐藏桌面宠物")
        } else {
            locale.text("Show desktop pet", "显示桌面宠物")
        },
        if animating {
            locale.text("Pause desktop animation", "暂停桌面动画")
        } else {
            locale.text("Play desktop animation", "播放桌面动画")
        },
        locale.text("Quit Meerkat", "退出 Meerkat"),
    ]
}

/// Invoked by app logic on the native main thread only; separators are not menu items.
pub fn set_labels(
    menu: &Menu,
    locale: meerkat_presentation::language::Locale,
    main_visible: bool,
    desktop_shown: bool,
    animating: bool,
) {
    MENU_HIDES_MAIN_WINDOW.store(main_visible, std::sync::atomic::Ordering::Relaxed);
    let labels = labels(locale, main_visible, desktop_shown, animating);
    for (item, label) in menu
        .items()
        .iter()
        .filter_map(|item| item.as_menuitem())
        .zip(labels)
    {
        item.set_text(label);
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    static DESKTOP_MENU_TRACKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(target_os = "macos")]
fn desktop_menu_secondary_activation() -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventType};

    if !DESKTOP_MENU_TRACKING.get() {
        return false;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    NSApplication::sharedApplication(mtm)
        .currentEvent()
        .is_some_and(|event| {
            matches!(
                event.r#type(),
                NSEventType::RightMouseDown
                    | NSEventType::RightMouseUp
                    | NSEventType::RightMouseDragged
                    | NSEventType::OtherMouseDown
                    | NSEventType::OtherMouseUp
                    | NSEventType::OtherMouseDragged
            )
        })
}

#[cfg(target_os = "windows")]
pub(crate) fn show_windows_context_menu(menu: &Menu, hwnd: isize) {
    use tray_icon::menu::ContextMenu;
    // SAFETY: Called on the UI thread after checking the native window is alive.
    unsafe { menu.show_context_menu_for_hwnd(hwnd, None) };
}

#[cfg(target_os = "macos")]
pub(crate) fn show_appkit_context_menu(menu: &Menu, view: &objc2_app_kit::NSView) {
    use tray_icon::menu::ContextMenu;
    // AppKit also activates hovered items with a secondary click. Reject those
    // synchronous actions, while retaining primary clicks and keyboard selection.
    struct Tracking(bool);
    impl Drop for Tracking {
        fn drop(&mut self) {
            DESKTOP_MENU_TRACKING.set(self.0);
        }
    }
    let _tracking = Tracking(DESKTOP_MENU_TRACKING.replace(true));
    let _cursor = crate::macos::claim_pet_menu_cursor(view);
    // SAFETY: The borrowed view is attached to its window during the popup.
    unsafe {
        menu.show_context_menu_for_nsview((view as *const objc2_app_kit::NSView).cast(), None)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_presentation::language::Locale;

    #[test]
    fn tray_items_say_the_one_thing_they_do_now() {
        assert_eq!(
            labels(Locale::Chinese, true, true, true),
            [
                "隐藏 Meerkat",
                "设置…",
                "隐藏桌面宠物",
                "暂停桌面动画",
                "退出 Meerkat"
            ]
        );
        assert_eq!(
            labels(Locale::Chinese, false, false, false)[0],
            "显示 Meerkat"
        );
        assert_eq!(
            labels(Locale::Chinese, false, false, false)[2..4],
            ["显示桌面宠物", "播放桌面动画"]
        );
        assert_eq!(
            labels(Locale::English, false, true, false)[2..4],
            ["Hide desktop pet", "Play desktop animation"]
        );
        assert_eq!(
            labels(Locale::English, true, false, true)[2..4],
            ["Show desktop pet", "Pause desktop animation"]
        );
    }
}
