use super::configuration::Setting;
use super::sessions::Receipt;
use super::{ApplicationRequest, ClientState, ConnectionId, Principal, Responder};
use crate::host_core::HostCore;
use crate::remote::control::{Change, CreatePlace, Reply, Request};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReply, ClientReplyPayload, HostIdentity,
    ObservationOperation, OperationAcknowledged, OperationFailure, ProtocolRevision,
    SessionAddress, SessionLocation, SessionOperation, SubmitMode,
};

impl HostCore {
    pub fn connect(&mut self, mut principal: Principal, profile: ClientProfile) -> ConnectionId {
        if let Principal::Device { id, role } = &mut principal {
            *role = self
                .remote
                .devices
                .as_ref()
                .ok()
                .and_then(|devices| devices.iter().find(|d| &d.id == id))
                .map_or(meerkat_protocol::view::DeviceRole::Controller, |d| d.role);
        }
        self.clients.connect(principal, profile)
    }

    /// Releases what was the connection's alone. Turns, queues, approvals and pairing
    /// flows it started stay the Host's.
    pub fn disconnect(&mut self, connection: ConnectionId) {
        // Its waiting reads go unanswered; the reads themselves still finish.
        self.peer_resources.connections.remove(&connection);
        self.deferred_reads.release(connection);
        self.release_connection(connection);
        self.clients.disconnect(connection);
        // What only it subscribed to is no longer followed, and what it showed is let go.
        self.follow_transcripts();
        self.hold_viewed();
    }

    pub fn client(&self, connection: ConnectionId) -> Option<&ClientState> {
        self.clients.get(connection)
    }

    /// Whether `connection` is a desktop's, which is offered what the desktop offers (every
    /// approval choice, folders beside a listed project); a phone's keeps the phone's rules.
    pub(crate) fn desktop_profile(&self, connection: ConnectionId) -> bool {
        self.clients
            .get(connection)
            .is_some_and(|c| c.context.profile == ClientProfile::Desktop)
    }

    /// Why the persistent Host ID is unavailable; replies then carry a temporary one.
    pub fn host_id_error(&self) -> Option<&str> {
        self.host_id_error.as_deref()
    }

    /// The config folder as the handshake shows it; absent when its text is not displayable
    /// (empty, over-long or with control characters), which the protocol would reject.
    fn config_dir_display(&self) -> Option<String> {
        let text = self.config_dir.display().to_string();
        let ok =
            !text.trim().is_empty() && text.len() <= 4096 && !text.chars().any(char::is_control);
        ok.then_some(text)
    }

    pub fn identity(&self) -> HostIdentity {
        let os = crate::system_info::os_info();
        HostIdentity {
            host_id: self.host_id.clone(),
            epoch: meerkat_protocol::view::Epoch::new(self.remote_control_epoch.clone())
                .expect("the epoch is a token"),
            protocol_revision: ProtocolRevision::CURRENT,
            service_version: self.service_version.clone(),
            process_id: Some(std::process::id()),
            os_name: os.name.clone(),
            os_version: os.version.clone(),
            config_dir: self.config_dir_display(),
        }
    }

    /// Carries out one client request under the rules every entry shares, answering it alone
    /// through `reply`: at once, or, for a read that would block the Host's thread, once it
    /// is done off it (see `deferred`).
    pub fn apply(&mut self, request: ApplicationRequest, reply: impl Into<Responder>) {
        let reply = reply.into();
        let ApplicationRequest {
            connection,
            mut request,
        } = request;
        if let ClientOperation::ResourceTransfer(operation) = &request.operation {
            match self.prepare_resource(
                connection,
                &request.id,
                request.epoch.as_ref(),
                operation.clone(),
            ) {
                Ok(operation) => request.operation = operation,
                Err(payload) => {
                    let _ = reply.send(self.reply(request.id, payload));
                    return;
                }
            }
        }
        if let Err(payload) = self.admitted(connection, request.epoch.as_ref(), &request.operation)
        {
            let _ = reply.send(self.reply(request.id, payload));
            return;
        }
        let allowance = match self.preflight_reply(
            connection,
            &request.id,
            &request.operation,
            reply.allowance(),
        ) {
            Ok(a) => a,
            Err(payload) => {
                let _ = reply.send(self.reply(request.id, payload));
                return;
            }
        };
        // The service manager's calls block: answered from a thread of their own.
        if let ClientOperation::Service(operation) = request.operation {
            return self.service_operation(
                connection,
                request.epoch,
                request.id,
                operation,
                reply,
                allowance,
            );
        }
        if let ClientOperation::Projects(meerkat_protocol::view::ProjectOperation::Workspace(
            operation,
        )) = request.operation
        {
            return self
                .start_workspace_request(connection, request.id, operation, reply, allowance);
        }
        if let Some(deferral) = self.deferral(connection, &request) {
            return self.defer(connection, request.id, deferral, reply);
        }
        let payload = self.dispatch(
            connection,
            request.epoch,
            request.id.clone(),
            request.operation,
            allowance,
        );
        // As after the Host's own work: the queues go on, history is listed when due, what a
        // desktop client shows keeps its process, and subscriptions follow what runs.
        self.settle();
        // A caller gone meanwhile wants no answer.
        let payload = self.finish_resource(connection, &request.id, payload);
        let _ = reply.send(self.reply(request.id, payload));
    }

    /// `payload` as the reply to request `id`, under the Host's identity.
    pub(crate) fn reply(&self, id: String, payload: ClientReplyPayload) -> ClientReply {
        ClientReply {
            id,
            identity: self.identity(),
            host_now_ms: None,
            payload,
        }
    }

    /// Whether `connection` may ask for `operation` against `epoch`; the refusal otherwise.
    /// Returns the caller's scope, from its connection, never from the request.
    pub(super) fn admitted(
        &self,
        connection: ConnectionId,
        epoch: Option<&meerkat_protocol::view::Epoch>,
        operation: &ClientOperation,
    ) -> Result<String, ClientReplyPayload> {
        let Some(client) = self.clients.get(connection) else {
            return Err(failure("connection_closed", "This connection is closed"));
        };
        if !super::management::permitted(&client.context.principal, operation.required_role()) {
            return Err(failure("forbidden", "Only the Host's owner may do this"));
        }
        if matches!(client.context.principal, Principal::Device { .. })
            && operation.required_role() == meerkat_protocol::view::DeviceRole::Owner
            && self.remote.pending_device_change.is_some()
        {
            return Err(failure(
                "device_change_busy",
                "Wait for the device change to finish",
            ));
        }
        if let Principal::Device { id, .. } = &client.context.principal
            && !self
                .remote
                .devices
                .as_ref()
                .is_ok_and(|devices| devices.iter().any(|d| &d.id == id))
        {
            return Err(failure("device_revoked", "This device is no longer paired"));
        }
        if operation.requires_epoch()
            && epoch.map(|e| e.as_str()) != Some(self.remote_control_epoch.as_str())
        {
            return Err(failure(
                "host_restarted",
                "The Host restarted since this was read",
            ));
        }
        Ok(client.context.principal.scope())
    }

    fn dispatch(
        &mut self,
        connection: ConnectionId,
        epoch: Option<meerkat_protocol::view::Epoch>,
        id: String,
        operation: ClientOperation,
        allowance: super::reply_budget::ReplyAllowance,
    ) -> ClientReplyPayload {
        let scope = match self.admitted(connection, epoch.as_ref(), &operation) {
            Ok(scope) => scope,
            Err(refused) => return refused,
        };
        let epoch = self.remote_control_epoch.clone();
        // A queue change names the queue it was made against, checked with the change.
        if let ClientOperation::EditQueued {
            session,
            expected_revision,
            ..
        }
        | ClientOperation::CancelQueued {
            session,
            expected_revision,
            ..
        }
        | ClientOperation::SteerQueued {
            session,
            expected_revision,
            ..
        }
        | ClientOperation::ResumeQueue {
            session,
            expected_revision,
        } = &operation
            && let Err(stale) = self.check_queue_revision(session, *expected_revision)
        {
            return stale;
        }
        let receipt = match &operation {
            ClientOperation::Sessions(
                SessionOperation::Create { .. }
                | SessionOperation::Resume { .. }
                | SessionOperation::Join(_)
                | SessionOperation::Fork { .. },
            ) => Receipt::Opened,
            ClientOperation::SubmitInput { session, .. } => Receipt::Input(session.clone()),
            _ => Receipt::Plain,
        };
        let change = match operation {
            ClientOperation::ResourceTransfer(_) => {
                return failure("internal", "Resource preparation was not intercepted");
            }
            ClientOperation::Maintenance(op) => return self.maintenance_operation(connection, op),
            // Answered by `apply`, off this thread.
            ClientOperation::Service(_) => return failure("internal", "Not dispatched here"),
            ClientOperation::Attachments(operation) => {
                return self.attachment_operation(&scope, operation);
            }
            ClientOperation::Projects(operation) => {
                return self.project_operation(&scope, id, operation);
            }
            ClientOperation::Worktrees(operation) => {
                return self.worktree_operation(&scope, id, operation);
            }
            ClientOperation::Integrations(operation) => {
                return self.integration_operation(&scope, id, operation);
            }
            ClientOperation::Observe(
                operation @ (ObservationOperation::DeferFork { .. }
                | ObservationOperation::ReadDeferredFork { .. }
                | ObservationOperation::CancelDeferredFork { .. }
                | ObservationOperation::CommitDeferredFork { .. }
                | ObservationOperation::ReadAttention { .. }
                | ObservationOperation::AcknowledgeAttention { .. }),
            ) => return self.observation_operation(&scope, id, operation),
            ClientOperation::Sessions(SessionOperation::ReadInput { session, input_id }) => {
                return self.read_input(&scope, session, &input_id);
            }
            // A session whose folder is known is read off this thread (see `deferral`).
            ClientOperation::ReadFilePreview { .. }
            | ClientOperation::ReadFilePreviewImage { .. } => return super::details::not_found(),
            ClientOperation::ReadSessionConfiguration(session) => {
                return self.read_session_configuration(session);
            }
            ClientOperation::SetPermission {
                session,
                expected_revision,
                option,
            } => {
                return self.set_configuration(
                    &scope,
                    id,
                    session,
                    expected_revision,
                    Setting::Permission(option),
                );
            }
            ClientOperation::SetModel {
                session,
                expected_revision,
                option,
            } => {
                return self.set_configuration(
                    &scope,
                    id,
                    session,
                    expected_revision,
                    Setting::Model(option),
                );
            }
            ClientOperation::SetEffort {
                session,
                expected_revision,
                option,
            } => {
                return self.set_configuration(
                    &scope,
                    id,
                    session,
                    expected_revision,
                    Setting::Effort(option),
                );
            }
            ClientOperation::ReadModelOptions(provider) => {
                return self.read_model_options(provider, allowance);
            }
            ClientOperation::ReadAccountUsage {
                provider,
                refresh,
                visible,
            } => {
                return self.read_account_usage(provider, refresh, visible);
            }
            ClientOperation::ReadHostMetrics => {
                return ClientReplyPayload::HostMetrics(Box::new(
                    crate::metrics::sample_host_metrics(),
                ));
            }
            ClientOperation::ReadConversation {
                session,
                before,
                limit,
            } => {
                let desktop = self.desktop_profile(connection);
                return self.read_conversation_budgeted(session, before, limit, desktop, allowance);
            }
            ClientOperation::ReadToolOutput { session, .. } => {
                return self.read_tool_output(session);
            }
            ClientOperation::ReadPendingDetail {
                session,
                pending_id,
                cursor,
                max_bytes,
            } => {
                return self.read_pending_detail(&scope, session, pending_id, cursor, max_bytes);
            }
            ClientOperation::ReadImage { session, image_id } => {
                return self.read_image_limited(
                    session,
                    &image_id,
                    self.resource_image_limit(connection, &id)
                        .or_else(|| allowance.image_limit()),
                );
            }
            ClientOperation::Subscriptions(operation) => {
                return self.subscription_operation(connection, operation);
            }
            ClientOperation::Runtimes(operation) => {
                return self.runtime_operation(scope, id, operation);
            }
            ClientOperation::Observe(ObservationOperation::ReadHistoryStatus) => {
                return self.history_status();
            }
            ClientOperation::Observe(ObservationOperation::RefreshHistory) => {
                return self.refresh_history(scope, id);
            }
            ClientOperation::Observe(ObservationOperation::ReadHistoryJob { job_id }) => {
                return self.read_history_job(&scope, job_id);
            }
            ClientOperation::Sessions(SessionOperation::ReadMarks(session)) => {
                return self.read_marks(session);
            }
            ClientOperation::Sessions(SessionOperation::SetMarks {
                session,
                expected_revision,
                archived,
                unread,
            }) => return self.set_marks(session, expected_revision, archived, unread),
            ClientOperation::Sessions(SessionOperation::Create {
                provider,
                location,
                source,
                input,
                permission,
                model,
                effort,
                worktree,
            }) => {
                let permission = match permission
                    .map(|p| crate::remote::control::preset(i32::from(p)))
                    .transpose()
                {
                    Ok(permission) => permission,
                    Err(code) => return failure(code, code),
                };
                // A listed project, as for phones: a client never names a path to run in. A
                // desktop may also start without a project, or beside the session its draft
                // came from, as its new-conversation button does.
                let desktop = self.desktop_profile(connection);
                let (project, place) = match (location, source) {
                    (
                        SessionLocation::Project(project) | SessionLocation::Directory(project),
                        None,
                    ) => (project, CreatePlace::Listed),
                    (SessionLocation::Default, None) if desktop => {
                        (String::new(), CreatePlace::Projectless)
                    }
                    (SessionLocation::Directory(folder), Some(source)) if desktop => {
                        match self.source_folder(&source) {
                            Some(own) if crate::host_core::same_dir(&own, &folder) => {
                                (own, CreatePlace::Source)
                            }
                            _ => return unavailable(),
                        }
                    }
                    _ => return unavailable(),
                };
                Change::Create {
                    place,
                    id,
                    epoch,
                    project,
                    provider: wire_provider(provider).into(),
                    text: input.text,
                    permission,
                    model,
                    effort,
                    attachments: input.attachments,
                    worktree,
                }
            }
            ClientOperation::ReadSettings => {
                return ClientReplyPayload::Settings(Box::new(self.settings_snapshot()));
            }
            ClientOperation::UpdateSettings {
                expected_revision,
                patch,
            } => return self.update_settings(connection, expected_revision, patch),
            ClientOperation::ReadSnapshot {
                cursor,
                limit,
                source_filter,
            } => {
                return self.desktop_snapshot(connection, cursor, limit, source_filter);
            }
            ClientOperation::ReadHistorySnapshot {
                cursor,
                limit,
                source_filter,
                query,
            } => {
                return self.desktop_snapshot_query(
                    connection,
                    cursor,
                    limit,
                    source_filter,
                    Some(query),
                );
            }
            ClientOperation::ReadQueue {
                session,
                cursor,
                limit,
            } => return self.queue_page(session, cursor, limit),
            ClientOperation::Remote(operation) => {
                return self.remote_operation(connection, &id, operation);
            }
            ClientOperation::SetClientLocale(locale) => {
                return self.with_client(connection, |c| c.context.locale = Some(locale));
            }
            ClientOperation::SetClientView(view) => {
                return self.with_client(connection, |c| c.view = view);
            }
            ClientOperation::SetClientPresence {
                list_open,
                notifications_open,
            } => {
                return self.with_client(connection, |c| {
                    c.list_open = list_open;
                    c.notifications_open = notifications_open;
                });
            }
            ClientOperation::SubmitInput {
                session,
                text,
                attachments,
                mode,
            } => {
                let (provider, session_id) = wire_session(session.clone());
                match mode {
                    SubmitMode::Send => Change::Send {
                        id,
                        epoch,
                        provider,
                        session_id,
                        text,
                        attachments,
                    },
                    SubmitMode::Enqueue => Change::Enqueue {
                        id,
                        epoch,
                        provider,
                        session_id,
                        text,
                        attachments,
                    },
                    SubmitMode::Steer => {
                        return self.submit_steer(&scope, id, session, text, attachments);
                    }
                }
            }
            ClientOperation::Interrupt(session) => {
                let (provider, session_id) = wire_session(session);
                Change::Interrupt {
                    id,
                    epoch,
                    provider,
                    session_id,
                }
            }
            // As a phone's `answer`, under the same rules (see `HostCore::answer_pending`).
            ClientOperation::RespondAnswers {
                session,
                pending_id,
                answers,
            } => {
                // A session the Host has not opened holds no pending request of its own.
                if self.conversation_index(&session).is_none() {
                    return self.no_pending(&session);
                }
                let (provider, session_id) = wire_session(session);
                Change::Respond {
                    id,
                    epoch,
                    provider,
                    session_id,
                    pending_id,
                    operation: "answer".into(),
                    review_token: None,
                    feedback: None,
                    answers,
                }
            }
            ClientOperation::RespondChoice {
                session,
                pending_id,
                choice_id,
                review_token,
                feedback,
            } => {
                let (provider, session_id) = wire_session(session);
                Change::Respond {
                    id,
                    epoch,
                    provider,
                    session_id,
                    pending_id,
                    operation: choice_id,
                    review_token,
                    feedback,
                    answers: Vec::new(),
                }
            }
            ClientOperation::Sessions(operation) => match operation {
                SessionOperation::Resume {
                    session,
                    input: None,
                }
                | SessionOperation::Join(session) => {
                    // Joining a live session and resuming a saved one share the occupancy
                    // rule: one execution owner per native session.
                    let (provider, session_id) = wire_session(session);
                    Change::Resume {
                        id,
                        epoch,
                        provider,
                        session_id,
                    }
                }
                SessionOperation::Resume {
                    session,
                    input: Some(input),
                } => {
                    // Sending to a session not joined yet joins it first, under the same rule.
                    let (provider, session_id) = wire_session(session);
                    Change::Send {
                        id,
                        epoch,
                        provider,
                        session_id,
                        text: input.text,
                        attachments: input.attachments,
                    }
                }
                SessionOperation::Fork {
                    session,
                    through,
                    input,
                } if input.attachments.is_empty() => {
                    let (provider, session_id) = wire_session(session);
                    Change::Fork {
                        id,
                        epoch,
                        provider,
                        session_id,
                        fork_id: through,
                        text: input.text,
                    }
                }
                _ => return unsupported(),
            },
            ClientOperation::EditQueued {
                session,
                queue_id,
                text,
                ..
            } => {
                let (provider, session_id) = wire_session(session);
                Change::EditQueued {
                    id,
                    epoch,
                    provider,
                    session_id,
                    queue_id,
                    text,
                }
            }
            ClientOperation::CancelQueued {
                session, queue_id, ..
            } => {
                let (provider, session_id) = wire_session(session);
                Change::CancelQueued {
                    id,
                    epoch,
                    provider,
                    session_id,
                    queue_id,
                }
            }
            ClientOperation::SteerQueued {
                session, queue_id, ..
            } => {
                let (provider, session_id) = wire_session(session);
                Change::Steer {
                    id,
                    epoch,
                    provider,
                    session_id,
                    queue_id,
                }
            }
            ClientOperation::ResumeQueue { session, .. } => {
                let (provider, session_id) = wire_session(session);
                Change::ResumeQueue {
                    id,
                    epoch,
                    provider,
                    session_id,
                }
            }
        };
        // The phone's control rules are the Host's rules: one decision per approval, input
        // IDs deduplicated per principal, one execution owner per native session.
        let reply = self.control(&scope, Request::Change(change));
        self.receipt_payload(receipt, reply)
    }

    /// Fresh input steered into the turn the session runs: queued and steered at once in
    /// this one step on the Host's thread, under the input's own ID, so nothing else goes
    /// between. With no turn running it is sent, as `Send` sends it.
    fn submit_steer(
        &mut self,
        scope: &str,
        id: String,
        session: SessionAddress,
        text: String,
        attachments: Vec<String>,
    ) -> ClientReplyPayload {
        let epoch = self.remote_control_epoch.clone();
        let (provider, session_id) = wire_session(session.clone());
        let index = self.conversation_index(&session);
        let running = index.is_some_and(|index| self.turn_running(index));
        if !running {
            let change = Change::Send {
                id,
                epoch,
                provider,
                session_id,
                text,
                attachments,
            };
            let reply = self.control(scope, Request::Change(change));
            return self.receipt_payload(Receipt::Input(session), reply);
        }
        let enqueue = Change::Enqueue {
            id: id.clone(),
            epoch: epoch.clone(),
            provider: provider.clone(),
            session_id: session_id.clone(),
            text,
            attachments,
        };
        let reply = self.control(scope, Request::Change(enqueue));
        let queued = self.receipt_payload(Receipt::Input(session), reply);
        let ClientReplyPayload::Input(record) = &queued else {
            return queued;
        };
        let Some(queue_id) = record.queue_id.clone() else {
            return queued;
        };
        // Its own change ID: a retry of the same request steers nothing twice.
        let steer = Change::Steer {
            id: format!("{id}#steer"),
            epoch,
            provider,
            session_id,
            queue_id: queue_id.clone(),
        };
        let steered = self.control(scope, Request::Change(steer));
        // Held for the end of a turn that stops, it waits first in the queue.
        let still_queued = index.is_some_and(|index| {
            self.agent_chat.sessions[index]
                .queue
                .iter()
                .any(|item| item.id == queue_id)
        });
        match steered {
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Receipt(done)),
            }) if !still_queued => {
                let mut record = record.clone();
                record.revision = done.revision;
                record.status = meerkat_protocol::view::InputState::Accepted;
                record.queue_id = None;
                ClientReplyPayload::Input(record)
            }
            // Not steered: it waits in the queue, as the receipt of its queueing says.
            _ => queued,
        }
    }

    fn with_client(
        &mut self,
        connection: ConnectionId,
        change: impl FnOnce(&mut ClientState),
    ) -> ClientReplyPayload {
        match self.clients.get_mut(connection) {
            Some(client) => {
                change(client);
                ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: None }))
            }
            None => failure("connection_closed", "This connection is closed"),
        }
    }
}

fn wire_provider(provider: meerkat_protocol::view::Provider) -> &'static str {
    match provider {
        meerkat_protocol::view::Provider::Claude => "claude",
        meerkat_protocol::view::Provider::Antigravity => "antigravity",
        meerkat_protocol::view::Provider::Codex => "codex",
    }
}

pub(super) fn protocol_provider(
    provider: crate::runtime::Provider,
) -> meerkat_protocol::view::Provider {
    match provider {
        crate::runtime::Provider::Claude => meerkat_protocol::view::Provider::Claude,
        crate::runtime::Provider::Antigravity => meerkat_protocol::view::Provider::Antigravity,
        crate::runtime::Provider::Codex => meerkat_protocol::view::Provider::Codex,
    }
}

pub(super) fn wire_session(session: SessionAddress) -> (String, String) {
    (wire_provider(session.provider).into(), session.session_id)
}

pub(super) fn reply_payload(reply: Reply) -> ClientReplyPayload {
    match reply {
        Reply::Refused(code) => failure(&code, &code),
        Reply::Control(pb::ControlReply {
            kind: Some(pb::control_reply::Kind::Failure(failed)),
        }) => {
            let message = if failed.message.is_empty() {
                failed.code.clone()
            } else {
                failed.message
            };
            failure(&failed.code, &message)
        }
        Reply::Control(_) => {
            ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: None }))
        }
    }
}

pub(crate) fn unsupported() -> ClientReplyPayload {
    failure(
        "unsupported_operation",
        "This Host does not serve that request over the service protocol yet",
    )
}

pub(crate) fn failure(code: &str, message: &str) -> ClientReplyPayload {
    ClientReplyPayload::Failure(Box::new(OperationFailure {
        code: code.into(),
        message: message.into(),
    }))
}

/// A new session's folder is none it may start in from here.
fn unavailable() -> ClientReplyPayload {
    failure(
        "project_unavailable",
        "A session starts in a listed project, without a project, or beside the session it came from",
    )
}

/// Whether the Host's user owns the folder at `path`: a folder a session starts in beside its
/// source is never another user's.
fn owned_by_user(path: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() };
        std::fs::metadata(path).is_ok_and(|meta| meta.is_dir() && meta.uid() == uid)
    }
    #[cfg(windows)]
    {
        meerkat_service_manager::win32::directory_owned_by_current_user(std::path::Path::new(path))
            .unwrap_or(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

impl HostCore {
    /// The folder a desktop's new conversation may start in beside `source`, the session its
    /// draft came from, as the desktop offers it: that session's own folder (its main
    /// checkout's when it runs in a Meerkat worktree), still there, the Host user's, and no
    /// folder of conversations without a project (those start in one of their own). `None`
    /// for a session the Host does not know.
    pub(crate) fn source_folder(&self, source: &SessionAddress) -> Option<String> {
        let cwd = match self.conversation_index(source) {
            Some(index) => self.agent_chat.sessions[index].session.cwd.clone(),
            None => self.history_row(source)?.cwd,
        };
        let own = self.worktrees.mapped(&cwd).unwrap_or(cwd);
        (!own.is_empty()
            && crate::agent_chat::usable_cwd(&own)
            && !self.projectless_folder(&own)
            && owned_by_user(&own))
        .then_some(own)
    }
}
