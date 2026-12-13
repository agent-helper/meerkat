//! What the Host's tests share: a Host as the service starts it, its clients' requests (what
//! they look at, what the user does there), and what the Host's own work reports back.

use super::*;
use crate::application::{ApplicationRequest, ConnectionId, Principal};
use crate::session_marks::Key;
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReply, ClientReplyPayload, ClientRequest, Epoch,
    HostSettingsPatch, ProjectOperation, ProjectPage, QueuePage, SessionAddress, SessionLocation,
    SessionMarks, SessionOperation, SubmitMode, SubmittedPrompt,
};
use std::path::Path;

/// A connection of the local user's desktop client, as local IPC authenticates it.
pub fn connect(core: &mut HostCore) -> ConnectionId {
    core.connect(Principal::LocalUser, ClientProfile::Desktop)
}

/// Hands `request` to the dispatcher; its reply arrives on the receiver, at once or later.
pub fn submit(
    core: &mut HostCore,
    request: ApplicationRequest,
) -> tokio::sync::oneshot::Receiver<ClientReply> {
    let (reply, receiver) = tokio::sync::oneshot::channel();
    core.apply(request, reply);
    receiver
}

/// The reply `request` was answered with at once.
pub fn answer(core: &mut HostCore, request: ApplicationRequest) -> ClientReply {
    submit(core, request)
        .try_recv()
        .expect("answered on the Host's thread at once")
}

/// `operation` as request `id` of `connection`, with the Host's epoch when it needs one;
/// what it was answered with at once.
pub fn request(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    operation: ClientOperation,
) -> ClientReplyPayload {
    let epoch = operation
        .requires_epoch()
        .then(|| Epoch::new(core.remote_control_epoch.clone()).unwrap());
    let reply = answer(
        core,
        ApplicationRequest {
            connection,
            request: ClientRequest {
                id: id.into(),
                epoch,
                operation,
            },
        },
    );
    assert_eq!(reply.id, id, "the reply answers its own request");
    reply.payload
}

/// Taken: acknowledged, or answered with what it opened or accepted.
pub fn acknowledged(payload: &ClientReplyPayload) -> bool {
    !matches!(payload, ClientReplyPayload::Failure(_))
}

/// The code `payload` refused with, which must be a failure.
pub fn failure(payload: &ClientReplyPayload) -> &str {
    match payload {
        ClientReplyPayload::Failure(failure) => &failure.code,
        other => panic!("not a failure: {other:?}"),
    }
}

/// `operation` as request `id` of connection `c`, with the Host's epoch.
pub fn request_of(
    core: &HostCore,
    c: ConnectionId,
    id: &str,
    operation: ClientOperation,
) -> ApplicationRequest {
    ApplicationRequest {
        connection: c,
        request: ClientRequest {
            id: id.into(),
            epoch: Some(Epoch::new(core.remote_control_epoch.clone()).unwrap()),
            operation,
        },
    }
}

/// Checks `reply` answers request `id` and survives the wire.
pub fn checked(reply: ClientReply, id: &str) -> ClientReplyPayload {
    assert_eq!(reply.id, id);
    let wire = pb::DesktopReply::from(reply.clone());
    let back = ClientReply::try_from(wire).expect("a reply valid on the wire");
    assert_eq!(back, reply);
    reply.payload
}

/// Sends `operation`, answered at once, and checks the reply answers it and survives the
/// wire.
pub fn ask(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    operation: ClientOperation,
) -> ClientReplyPayload {
    let request = request_of(core, c, id, operation);
    checked(answer(core, request), id)
}

/// A connection of the phone paired as `id` (recorded now if it is not yet).
pub fn phone_device(core: &mut HostCore, id: &str) -> ConnectionId {
    let devices = core.remote.devices.as_mut().unwrap();
    if !devices.iter().any(|d| d.id == id) {
        devices.push(crate::remote::devices::Device {
            id: id.into(),
            name: "Fixture".into(),
            display_name: None,
            model: "Phone".into(),
            public_key: "fixture-key".into(),
            paired_at: 1,
            last_connected_at: None,
            role: meerkat_protocol::view::DeviceRole::Controller,
            kind: meerkat_protocol::view::ManagedDeviceKind::Mobile,
        });
    }
    core.connect(
        Principal::Device {
            id: id.into(),
            role: meerkat_protocol::view::DeviceRole::Controller,
        },
        ClientProfile::Mobile,
    )
}

/// The address clients name the Host's conversation at `index` by.
pub fn owned(core: &HostCore, index: usize) -> SessionAddress {
    let chat = &core.agent_chat.sessions[index];
    let id = format!("remote:{}:{}", core.remote_control_epoch, chat.session.id);
    SessionAddress::new(wire_provider(chat.provider), id).unwrap()
}

/// `provider` as the protocol names it.
pub fn wire_provider(provider: crate::runtime::Provider) -> meerkat_protocol::view::Provider {
    match provider {
        crate::runtime::Provider::Claude => meerkat_protocol::view::Provider::Claude,
        crate::runtime::Provider::Antigravity => meerkat_protocol::view::Provider::Antigravity,
        crate::runtime::Provider::Codex => meerkat_protocol::view::Provider::Codex,
    }
}

/// The address clients know `provider`'s native session `id` by.
pub fn address(provider: crate::runtime::Provider, id: &str) -> SessionAddress {
    SessionAddress::new(wire_provider(provider), id).unwrap()
}

/// `text` as a client submits it, with no attachment.
pub fn submitted(text: &str) -> SubmittedPrompt {
    SubmittedPrompt {
        text: text.into(),
        attachments: Vec::new(),
    }
}

/// The Conversation page of `session`, which a subscription names.
pub fn conversation_key(session: SessionAddress) -> meerkat_protocol::view::ResourceKey {
    meerkat_protocol::view::ResourceKey::Session {
        session,
        resource: meerkat_protocol::view::SessionResource::Conversation,
    }
}

/// Runs the history worker's reads for protocol clients of sessions the Host has not opened,
/// as it runs them: the sessions read.
pub fn run_detail_reads(core: &mut HostCore) -> Vec<crate::agent_history::Session> {
    use crate::agent_history::Job;
    let root = core.provider_root_override.clone();
    let mut read = Vec::new();
    for job in core.deferred_reads.take_jobs() {
        let Job::Detail(_, _, session) = &job else {
            panic!("a read for a client: {job:?}")
        };
        read.push(session.clone());
        let loaded = job.run_in(&Default::default(), &Default::default(), root.as_deref());
        core.input(Input::AgentHistoryLoaded(loaded));
    }
    read
}

/// `connection` reads the newest page of `session`, which the Host has not opened, off the
/// Host's thread: the sessions the history worker read for it, and the reply, checked to
/// survive the wire.
pub fn read_unopened(
    core: &mut HostCore,
    connection: ConnectionId,
    session: SessionAddress,
) -> (Vec<crate::agent_history::Session>, ClientReplyPayload) {
    let page = ClientOperation::ReadConversation {
        session,
        before: None,
        limit: 50,
    };
    let request = request_of(core, connection, "page", page);
    let mut reply = submit(core, request);
    let read = run_detail_reads(core);
    (read, checked(reply.try_recv().expect("answered"), "page"))
}

/// The texts of the messages a Conversation reply pages.
pub fn page_texts(payload: ClientReplyPayload) -> Vec<String> {
    match payload {
        ClientReplyPayload::Conversation(detail) => detail
            .transcript
            .messages
            .iter()
            .map(|m| m.text.clone())
            .collect(),
        other => panic!("not a conversation: {other:?}"),
    }
}

/// A desktop client with its list open, as the main window open on the session list tells
/// the Host.
pub fn desktop(core: &mut HostCore) -> ConnectionId {
    let connection = connect(core);
    set_presence(core, connection, true, false);
    connection
}

/// `connection` tells the Host whether its session list is open (`list_open`: its main
/// window, minimized or on Settings included) and whether the notification list covers
/// what it shows.
pub fn set_presence(
    core: &mut HostCore,
    connection: ConnectionId,
    list_open: bool,
    notifications_open: bool,
) {
    let presence = ClientOperation::SetClientPresence {
        list_open,
        notifications_open,
    };
    let reply = request(core, connection, "presence", presence);
    assert!(acknowledged(&reply), "{reply:?}");
}

/// `connection` looks at `session` now (none: at no session).
pub fn look_at(core: &mut HostCore, connection: ConnectionId, session: Option<SessionAddress>) {
    let reply = request(
        core,
        connection,
        "view",
        ClientOperation::SetClientView(session),
    );
    assert!(acknowledged(&reply), "{reply:?}");
}

/// The request for a new session of `provider` at `location`, started with `text`; in a new
/// git worktree of its project when `worktree`.
pub fn create_operation(
    provider: meerkat_protocol::view::Provider,
    location: SessionLocation,
    text: &str,
    worktree: bool,
) -> ClientOperation {
    ClientOperation::Sessions(SessionOperation::Create {
        provider,
        location,
        source: None,
        input: SubmittedPrompt {
            text: text.into(),
            attachments: Vec::new(),
        },
        permission: None,
        model: None,
        effort: None,
        worktree,
    })
}

/// A new session of `provider` at `location`, started with `text` by `connection`: the
/// address it opened at.
pub fn create(
    core: &mut HostCore,
    connection: ConnectionId,
    provider: meerkat_protocol::view::Provider,
    location: SessionLocation,
    text: &str,
) -> SessionAddress {
    let operation = create_operation(provider, location, text, false);
    match request(core, connection, "create", operation) {
        ClientReplyPayload::SessionOpened(opened) => opened.session,
        other => panic!("not opened: {other:?}"),
    }
}

/// The Host's snapshot as `connection` reads it, checked to survive the wire.
pub fn snapshot(
    core: &mut HostCore,
    connection: ConnectionId,
) -> meerkat_protocol::view::DesktopSnapshot {
    let read = ClientOperation::ReadSnapshot {
        source_filter: Default::default(),
        cursor: None,
        limit: 200,
    };
    match ask(core, connection, "snapshot", read) {
        ClientReplyPayload::Snapshot(snapshot) => *snapshot,
        other => panic!("not a snapshot: {other:?}"),
    }
}

/// The row of session `id` (its address, or its native id) in `snapshot`.
pub fn row<'a>(
    snapshot: &'a meerkat_protocol::view::DesktopSnapshot,
    id: &str,
) -> &'a meerkat_protocol::view::SessionSummary {
    snapshot
        .sessions
        .iter()
        .find(|s| s.address.session_id == id || s.native_id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("{id} not in {:?}", snapshot.sessions))
}

/// The revision of the settings as `connection` reads them, which a change names.
pub fn settings_revision(core: &mut HostCore, connection: ConnectionId) -> u64 {
    match request(core, connection, "settings", ClientOperation::ReadSettings) {
        ClientReplyPayload::Settings(settings) => settings.revision,
        other => panic!("not settings: {other:?}"),
    }
}

/// `connection` changes the settings by `patch`, against the revision it reads first.
pub fn update_settings(
    core: &mut HostCore,
    connection: ConnectionId,
    patch: HostSettingsPatch,
) -> ClientReplyPayload {
    let expected_revision = settings_revision(core, connection);
    request(
        core,
        connection,
        "update-settings",
        ClientOperation::UpdateSettings {
            expected_revision,
            patch,
        },
    )
}

/// `connection` turns remote control on or off, as a client changes the settings.
pub fn remote_enabled(core: &mut HostCore, connection: ConnectionId, on: bool) {
    let patch = HostSettingsPatch {
        remote_enabled: Some(on),
        ..Default::default()
    };
    let reply = update_settings(core, connection, patch);
    assert!(
        matches!(reply, ClientReplyPayload::SettingsUpdate(_)),
        "{reply:?}"
    );
}

/// The project list as `connection` reads it.
pub fn projects(core: &mut HostCore, connection: ConnectionId) -> ProjectPage {
    let read = ClientOperation::Projects(ProjectOperation::Read {
        cursor: None,
        limit: meerkat_protocol::view::MAX_DESKTOP_PAGE_ITEMS,
    });
    match request(core, connection, "projects", read) {
        ClientReplyPayload::Projects(page) => *page,
        other => panic!("not projects: {other:?}"),
    }
}

/// `connection` adds `path` to the project list, against the revision it reads first: the
/// reply (the list, or the refusal).
pub fn add_project(
    core: &mut HostCore,
    connection: ConnectionId,
    path: &str,
) -> ClientReplyPayload {
    let expected_revision = projects(core, connection).revision;
    let add = ClientOperation::Projects(ProjectOperation::Add {
        path: path.into(),
        name: None,
        expected_revision,
    });
    request(core, connection, "add-project", add)
}

/// `connection` removes `path` from the project list, against the revision it reads first:
/// the reply (the list, or the refusal).
pub fn remove_project(
    core: &mut HostCore,
    connection: ConnectionId,
    path: &str,
) -> ClientReplyPayload {
    let expected_revision = projects(core, connection).revision;
    let remove = ClientOperation::Projects(ProjectOperation::Remove {
        project_id: path.into(),
        expected_revision,
    });
    request(core, connection, "remove-project", remove)
}

/// The owner lists `path` as a project, on a connection of its own.
pub fn list_project(core: &mut HostCore, path: &str) {
    let owner = connect(core);
    let added = add_project(core, owner, path);
    assert!(
        matches!(added, ClientReplyPayload::Projects(_)),
        "{added:?}"
    );
}

/// `connection` submits `text` to `session` in `mode`, as request `id`: the reply (the
/// input's record, or the refusal).
pub fn submit_input(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    session: &SessionAddress,
    text: &str,
    mode: SubmitMode,
) -> ClientReplyPayload {
    let submit = ClientOperation::SubmitInput {
        session: session.clone(),
        text: text.into(),
        attachments: Vec::new(),
        mode,
    };
    request(core, connection, id, submit)
}

/// What became of `connection`'s input `input_id` to `session`, as it reads it.
pub fn input_record(
    core: &mut HostCore,
    connection: ConnectionId,
    session: &SessionAddress,
    input_id: &str,
) -> meerkat_protocol::view::InputRecord {
    let lookup = ClientOperation::Sessions(SessionOperation::ReadInput {
        session: Some(session.clone()),
        input_id: input_id.into(),
    });
    match request(core, connection, "read-input", lookup) {
        ClientReplyPayload::Input(record) => *record,
        other => panic!("not an input: {other:?}"),
    }
}

/// `session`'s queue as `connection` reads it.
pub fn queue(core: &mut HostCore, connection: ConnectionId, session: &SessionAddress) -> QueuePage {
    let read = ClientOperation::ReadQueue {
        session: session.clone(),
        cursor: None,
        limit: 10,
    };
    match request(core, connection, "read-queue", read) {
        ClientReplyPayload::Queue(page) => *page,
        other => panic!("not a queue: {other:?}"),
    }
}

/// `connection` steers `session`'s queued input `queue_id` as request `id`, against the
/// queue it reads first: the reply.
pub fn steer_queued(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    session: &SessionAddress,
    queue_id: &str,
) -> ClientReplyPayload {
    let expected_revision = queue(core, connection, session).revision;
    let steer = ClientOperation::SteerQueued {
        session: session.clone(),
        queue_id: queue_id.into(),
        expected_revision,
    };
    request(core, connection, id, steer)
}

/// `connection` cancels `session`'s queued input `queue_id` as request `id`, against the
/// queue it reads first: the reply.
pub fn cancel_queued(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    session: &SessionAddress,
    queue_id: &str,
) -> ClientReplyPayload {
    let expected_revision = queue(core, connection, session).revision;
    let cancel = ClientOperation::CancelQueued {
        session: session.clone(),
        queue_id: queue_id.into(),
        expected_revision,
    };
    request(core, connection, id, cancel)
}

/// `connection` archives or unarchives (`archived`) the session with `key`, or marks it
/// unread or read (`unread`), against the marks it reads first: what they are then.
pub fn set_marks(
    core: &mut HostCore,
    connection: ConnectionId,
    key: &Key,
    archived: Option<bool>,
    unread: Option<bool>,
) -> SessionMarks {
    let session = SessionAddress::new(wire_provider(key.0), key.1.clone()).unwrap();
    let read = ClientOperation::Sessions(SessionOperation::ReadMarks(session.clone()));
    let expected_revision = match request(core, connection, "read-marks", read) {
        ClientReplyPayload::Marks(marks) => marks.revision,
        other => panic!("not marks: {other:?}"),
    };
    let set = ClientOperation::Sessions(SessionOperation::SetMarks {
        session,
        expected_revision,
        archived,
        unread,
    });
    match request(core, connection, "set-marks", set) {
        ClientReplyPayload::Marks(marks) => *marks,
        other => panic!("not marks: {other:?}"),
    }
}

/// What the desktop starts the Host with, its files kept in `dir`: default settings, the
/// system's language, and no documents or temp folders, so no conversation runs in a real
/// one.
pub fn options(dir: &Path) -> CoreOptions {
    CoreOptions {
        config_dir: dir.to_owned(),
        user_dir: dir.to_owned(),
        settings: HostSettings::default(),
        settings_error: None,
        documents: None,
        temp_dirs: Vec::new(),
        locale: crate::language::system_locale(),
        worktree_root: dir.join("worktrees"),
    }
}

/// A Host as the service starts it, its files kept in `dir`, with no client yet.
pub fn core(dir: &Path) -> HostCore {
    HostCore::new(options(dir))
}

/// The settings the Host saved since last asked, as the file holds them, if it saved any:
/// the ones waiting to be are saved now.
pub fn saved_settings(core: &mut HostCore) -> Option<HostSettings> {
    core.save_delay()?;
    core.flush();
    assert_eq!(core.settings_error, None);
    Some(HostSettings::load(&core.config_dir).unwrap())
}

/// Answers the listing jobs of a refresh with `sessions`, each Agent its own, as the history
/// workers would.
pub fn load(core: &mut HostCore, sessions: &[crate::agent_history::Session]) {
    use crate::agent_history::{Job, Listing, Loaded};
    core.agent_history.refresh();
    for job in core.agent_history.take_jobs() {
        let Job::List(provider, generation) = job else {
            panic!("refresh queues listings")
        };
        let sessions = sessions
            .iter()
            .filter(|session| session.provider == provider)
            .cloned()
            .collect();
        core.input(Input::AgentHistoryLoaded(Loaded::List(
            provider,
            generation,
            Ok(Listing {
                sessions,
                warning: None,
                ..Default::default()
            }),
        )));
    }
}

/// Answers the folder check the Host asked for, as its thread would: of the listed folders,
/// `gone` no longer exist.
pub fn check_projects(core: &mut HostCore, gone: &[String]) {
    let (generation, _) = core.take_project_check().expect("a folder check is due");
    core.input(Input::ProjectsChecked(
        generation,
        gone.iter().cloned().collect(),
    ));
}

/// Shows `session` in the listing too (see `Browser::show_for_test`).
pub fn list(core: &mut HostCore, session: crate::agent_history::Session) {
    core.agent_history.show_for_test(session);
}

/// A saved transcript of `texts`, alternately the user's and the Agent's.
pub fn saved(texts: &[&str]) -> crate::agent_history::Transcript {
    use crate::agent_history::{Message, Role, Transcript};
    let role = |i: usize| [Role::User, Role::Assistant][i % 2];
    Transcript {
        context_window: None,
        activity: Vec::new(),
        messages: texts
            .iter()
            .enumerate()
            .map(|(i, text)| std::sync::Arc::new(Message::new(role(i), (*text).into())))
            .collect(),
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    }
}

/// Runs the conversations' reads of saved sessions, which read files only, as the history
/// worker would; returns the sessions read.
pub fn run_conversation_reads(core: &mut HostCore) -> Vec<crate::agent_history::Session> {
    use crate::agent_history::{Job, Origin};
    let mut read = Vec::new();
    for job in core.agent_chat.take_reads() {
        let Job::Conversation(_, _, session) = &job else {
            panic!("a conversation read: {job:?}")
        };
        assert!(matches!(session.origin, Origin::File(_)), "{session:?}");
        read.push(session.clone());
        let loaded = job.run(&Default::default(), &Default::default());
        core.input(Input::AgentHistoryLoaded(loaded));
    }
    read
}

/// Answers the conversations' reads of saved sessions with `transcript`, as the history
/// worker would (one through Codex's app-server included); returns the sessions read.
pub fn answer_reads(
    core: &mut HostCore,
    transcript: &crate::agent_history::Transcript,
) -> Vec<crate::agent_history::Session> {
    use crate::agent_history::{Job, Loaded};
    let mut read = Vec::new();
    for job in core.agent_chat.take_reads() {
        let Job::Conversation(_, ticket, session) = job else {
            panic!("a conversation read")
        };
        let loaded = Loaded::Conversation(ticket, Ok(transcript.clone()));
        core.input(Input::AgentHistoryLoaded(loaded));
        read.push(session);
    }
    read
}

/// What runs in other processes now: these Claude Code terminals and Codex threads.
pub fn live(claude: Vec<crate::live::ClaudeLive>, codex: Vec<crate::live::CodexLive>) -> Input {
    Input::LiveChanged(crate::live::LiveSnapshot {
        claude,
        codex,
        ..Default::default()
    })
}

/// A Claude Code terminal running session `id` in `cwd`, in a turn when `busy`.
pub fn terminal(id: &str, cwd: impl AsRef<Path>, busy: bool) -> crate::live::ClaudeLive {
    crate::live::ClaudeLive {
        pid: 1,
        session_id: id.into(),
        cwd: cwd.as_ref().to_string_lossy().into_owned(),
        busy,
        place: crate::live::Place::Terminal,
        ..Default::default()
    }
}

/// Codex's shared daemon reached, with these threads in `cwd`.
pub fn daemon(cwd: impl AsRef<Path>, threads: &[(&str, codex_app_server::ThreadStatus)]) -> Input {
    let cwd = cwd.as_ref().to_string_lossy().into_owned();
    let threads = threads
        .iter()
        .map(|&(id, status)| codex_app_server::DaemonThread {
            originator: None,
            id: id.into(),
            cwd: cwd.clone(),
            path: None,
            preview: String::new(),
            status,
        })
        .collect();
    Input::DaemonChanged(crate::daemon::DaemonSnapshot {
        connected: true,
        threads,
    })
}

/// `connection` starts a session of `provider` in `<dir>/project` (listed first) with the
/// message `text`, as request `start-<n>` (`n`: the sessions the Host had), and looks at
/// it: the session's index.
pub fn start(
    core: &mut HostCore,
    connection: ConnectionId,
    dir: &Path,
    provider: crate::runtime::Provider,
    text: &str,
) -> usize {
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.to_string_lossy().into_owned();
    let listed = add_project(core, connection, &path);
    assert!(
        matches!(listed, ClientReplyPayload::Projects(_)),
        "{listed:?}"
    );
    let id = format!("start-{}", core.agent_chat.sessions.len());
    let location = SessionLocation::Project(path);
    let create = create_operation(wire_provider(provider), location, text, false);
    let session = match request(core, connection, &id, create) {
        ClientReplyPayload::SessionOpened(opened) => opened.session,
        other => panic!("not opened: {other:?}"),
    };
    look_at(core, connection, Some(session.clone()));
    core.conversation_index(&session)
        .expect("the Host holds the session it started")
}

/// A turn of `provider` running in `<dir>/project`, started by a desktop client with its
/// list open (see [`start`]) that looks at it, with its worker's job; the login environment
/// is known, so the queue goes on by itself.
pub fn running(
    dir: &Path,
    provider: crate::runtime::Provider,
) -> (HostCore, usize, crate::agent_chat::Job) {
    let mut core = core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    let viewer = desktop(&mut core);
    let index = start(&mut core, viewer, dir, provider, "go");
    let job = core.agent_chat.take_jobs().remove(0);
    assert!(core.agent_chat.sessions[index].busy);
    (core, index, job)
}

/// The `options` the paired phone reads.
pub fn phone_options(core: &mut HostCore) -> meerkat_protocol::v1::OptionsResult {
    use meerkat_protocol::v1::control_reply::Kind;
    match core.control("phone", crate::remote::control::Request::Options {}) {
        crate::remote::control::Reply::Control(meerkat_protocol::v1::ControlReply {
            kind: Some(Kind::Options(options)),
        }) => options,
        other => panic!("not options: {other:?}"),
    }
}

/// `photo` uploaded whole, in one chunk, by phone `device` in the current epoch: the put's
/// result, or the code it was refused with.
pub fn phone_put(
    core: &mut HostCore,
    device: &str,
    upload_id: &str,
    photo: &[u8],
) -> Result<meerkat_protocol::v1::attachment_result::Put, String> {
    use meerkat_protocol::v1 as pb;
    let sha256 = ring::digest::digest(&ring::digest::SHA256, photo)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let request = pb::AttachmentRequest {
        epoch: core.remote_control_epoch.clone(),
        kind: Some(pb::attachment_request::Kind::Put(
            pb::attachment_request::Put {
                upload_id: upload_id.into(),
                media_type: "image/png".into(),
                bytes: photo.len() as u64,
                sha256,
                offset: 0,
                chunk: photo.to_vec(),
            },
        )),
    };
    let request = crate::remote::control::Request::try_from(pb::ControlRequest {
        kind: Some(pb::control_request::Kind::Attachment(request)),
    })
    .unwrap();
    match core.control(device, request) {
        crate::remote::control::Reply::Control(pb::ControlReply {
            kind:
                Some(pb::control_reply::Kind::Attachment(pb::AttachmentResult {
                    kind: Some(pb::attachment_result::Kind::Put(put)),
                })),
        }) => Ok(put),
        crate::remote::control::Reply::Refused(code) => Err(code),
        other => panic!("not a put: {other:?}"),
    }
}

/// Phone `device`'s read `request` (`conversation`, `message`, `pending_detail`), as the
/// Host answers it in protobuf; the code it was refused with otherwise.
pub fn read(
    core: &mut HostCore,
    device: &str,
    request: crate::remote::control::Request,
) -> Result<meerkat_protocol::v1::control_reply::Kind, String> {
    use crate::remote::control::Reply;
    match core.control(device, request) {
        Reply::Control(meerkat_protocol::v1::ControlReply { kind: Some(kind) }) => Ok(kind),
        Reply::Refused(code) => Err(code),
        other => panic!("not a read: {other:?}"),
    }
}

/// The snapshot of session `session_id` the phone reads, only what follows what `since`
/// holds of its messages; the code it was refused with otherwise.
pub fn conversation_since(
    core: &mut HostCore,
    provider: &str,
    session_id: &str,
    since: Option<crate::remote::delta::Since>,
) -> Result<meerkat_protocol::v1::Snapshot, String> {
    use meerkat_protocol::v1::control_reply::Kind;
    let request = crate::remote::control::Request::Conversation {
        provider: provider.into(),
        session_id: session_id.into(),
        since,
    };
    match read(core, "phone", request)? {
        Kind::Conversation(snapshot) => Ok(snapshot),
        other => panic!("not a snapshot: {other:?}"),
    }
}

/// The snapshot of session `session_id` the phone reads; the code it was refused with
/// otherwise.
pub fn conversation(
    core: &mut HostCore,
    provider: &str,
    session_id: &str,
) -> Result<meerkat_protocol::v1::Snapshot, String> {
    conversation_since(core, provider, session_id, None)
}

impl HostCore {
    /// Phone `device`'s `change`, as it reaches the Host in protobuf, and the Host's answer.
    pub fn phone_change(
        &mut self,
        device: &str,
        change: crate::remote::control::Change,
    ) -> crate::remote::control::Answer {
        let request = crate::remote::control::through_wire(change);
        crate::remote::control::Answer(self.control(device, request))
    }
}

/// The snapshot a change's receipt carries.
pub fn receipt(answer: &crate::remote::control::Answer) -> meerkat_protocol::v1::Snapshot {
    answer.snapshot()
}

/// Phone `device`'s message `message_id` of session `session_id`, as `message` reads it.
pub fn message(
    core: &mut HostCore,
    device: &str,
    provider: &str,
    session_id: &str,
    message_id: &str,
) -> Result<meerkat_protocol::v1::MessageResult, String> {
    use meerkat_protocol::v1::control_reply::Kind;
    let request = crate::remote::control::Request::Message {
        provider: provider.into(),
        session_id: session_id.into(),
        message_id: message_id.into(),
    };
    match read(core, device, request)? {
        Kind::Message(result) => Ok(result),
        other => panic!("not a message: {other:?}"),
    }
}

/// The page of pending request `pending_id`'s full text that phone `device` reads from
/// `offset` under `review_token`, in the current epoch.
pub fn pending_detail(
    core: &mut HostCore,
    device: &str,
    provider: &str,
    session_id: &str,
    pending_id: &str,
    offset: usize,
    review_token: Option<&str>,
) -> Result<meerkat_protocol::v1::PendingDetailResult, String> {
    use meerkat_protocol::v1::control_reply::Kind;
    let request = crate::remote::control::Request::PendingDetail {
        epoch: core.remote_control_epoch.clone(),
        provider: provider.into(),
        session_id: session_id.into(),
        pending_id: pending_id.into(),
        offset,
        review_token: review_token.map(str::to_owned),
    };
    match read(core, device, request)? {
        Kind::PendingDetail(result) => Ok(result),
        other => panic!("not a pending detail: {other:?}"),
    }
}

/// The text of each message of `snapshot`, in order ("" for an item with none).
pub fn texts(snapshot: &meerkat_protocol::v1::Snapshot) -> Vec<&str> {
    snapshot.messages.iter().map(text).collect()
}

/// The text of a snapshot `item`: a message's, or the text an append adds.
pub fn text(item: &meerkat_protocol::v1::Item) -> &str {
    use meerkat_protocol::v1::item::Kind;
    match &item.kind {
        Some(Kind::Message(message)) => &message.text,
        Some(Kind::Append(append)) => &append.text,
        _ => "",
    }
}

/// `snapshot`'s message `item`, which must be one.
pub fn message_of(item: &meerkat_protocol::v1::Item) -> &meerkat_protocol::v1::Message {
    match &item.kind {
        Some(meerkat_protocol::v1::item::Kind::Message(message)) => message,
        other => panic!("not a message: {other:?}"),
    }
}

/// Whether `capabilities` allows `operation`, named as `control.json` names it.
pub fn allows(capabilities: &meerkat_protocol::v1::Capabilities, operation: &str) -> bool {
    let c = capabilities;
    match operation {
        "images" => c.images,
        "send" => c.send,
        "resume" => c.resume,
        "steer" => c.steer,
        "enqueue" => c.enqueue,
        "interrupt" => c.interrupt,
        "approve" => c.approve,
        "answer" => c.answer,
        "fork" => c.fork,
        "set_permission" => c.set_permission,
        "set_model" => c.set_model,
        "set_effort" => c.set_effort,
        _ => panic!("no operation {operation}"),
    }
}

/// Why `capabilities` refuses `operation`, named as `control.json` names it.
pub fn reason<'a>(
    capabilities: &'a meerkat_protocol::v1::Capabilities,
    operation: &str,
) -> Option<&'a str> {
    let r = capabilities.reasons.as_ref().unwrap();
    match operation {
        "send" => r.send.as_deref(),
        "resume" => r.resume.as_deref(),
        "steer" => r.steer.as_deref(),
        "enqueue" => r.enqueue.as_deref(),
        "interrupt" => r.interrupt.as_deref(),
        "approve" => r.approve.as_deref(),
        "answer" => r.answer.as_deref(),
        "fork" => r.fork.as_deref(),
        "set_permission" => r.set_permission.as_deref(),
        "set_model" => r.set_model.as_deref(),
        "set_effort" => r.set_effort.as_deref(),
        _ => panic!("no operation {operation}"),
    }
}

pub(super) fn pairing_event(
    core: &HostCore,
    view: crate::remote::PairingView,
) -> crate::remote::RemoteEvent {
    crate::remote::RemoteEvent::Pairing(core.remote.pairing_generation, view)
}
pub(super) fn remote_commands(core: &mut HostCore) -> Vec<crate::remote::RemoteCommand> {
    core.take_remote_commands()
        .into_iter()
        .map(|command| match command {
            crate::remote::RemoteCommand::StartPairingTracked { role, .. } => {
                crate::remote::RemoteCommand::StartPairingWith(role)
            }
            crate::remote::RemoteCommand::CancelPairingTracked(_) => {
                crate::remote::RemoteCommand::CancelPairing
            }
            other => other,
        })
        .collect()
}
