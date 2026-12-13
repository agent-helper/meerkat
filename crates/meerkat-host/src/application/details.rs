//! A conversation's detail as a protocol client reads it: transcript pages counted in
//! messages, its pending requests (with the questions it asks) and their full text in
//! chunks, the images it carries, and the files its links point to, read where the Host
//! runs.
//!
//! Messages and activity are converted as the phone's are ([`message_pb`], the history's
//! steps), without the phone's trimming; pending text is paged and reviewed under the
//! phone's review rules. A listed session the Host has not opened is paged the same way
//! from its transcript, read off the Host's thread (see `deferred`); so is a file preview.
//!
//! [`message_pb`]: crate::remote::catalog::message_pb

use super::failure;
use super::reply_budget::{ReplyAllowance, message_sources};
use super::sessions::fingerprint;
use crate::agent_history::Transcript;
use crate::host_core::HostCore;
use crate::session_list::{Row, RowKind, RowStatus};
use meerkat_presentation::images::Image;
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    self as wire, ActivityStep, ActivityView, ApprovalChoice, ClientReplyPayload,
    ConversationDetail, FilePreview, FilePreviewContent, ImagePayload, ImageReference,
    InFlightCall, InFlightKind, MAX_DESKTOP_PAGE_ITEMS, MAX_DESKTOP_REPLY_BYTES,
    MAX_DETAIL_CHUNK_BYTES, MessageView, OperationFailure, PendingDetailPage, PendingKind,
    PendingRequest, PreviewLines, PreviewText, PreviewTextFormat, PreviewUnavailable,
    ResourceContext, SessionAddress, TaskPlan, TokenUsage, TranscriptPage, TurnUsage,
};
use prost::Message as _;

/// What a transcript page's messages may take of a reply, leaving room for the rest.
const PAGE_BYTES: usize = MAX_DESKTOP_REPLY_BYTES / 2;

pub(super) fn not_found() -> ClientReplyPayload {
    failure("not_found", "No such session on this Host")
}

fn internal(error: impl std::fmt::Display) -> ClientReplyPayload {
    failure("internal", &error.to_string())
}

/// The most recent messages and activity rows a fingerprint takes whole: where a running
/// turn writes (a reply streaming, a review's status, a tool call finishing). Older ones
/// count by their size.
const TRANSCRIPT_TAIL: usize = 4;

/// Everything every reader of transcript `t` sees change: its messages, activity, turns,
/// plan, warning and the tool calls in flight. Cheap enough to take after every Host batch
/// a client watches the conversation through.
pub(super) fn transcript_fingerprint(t: &Transcript) -> u64 {
    use super::sessions::debug_hash;
    let tail = |len: usize| len.saturating_sub(TRANSCRIPT_TAIL);
    fingerprint((
        t.messages
            .iter()
            .map(|m| (m.text.len(), m.images.len()))
            .collect::<Vec<_>>(),
        debug_hash(&&t.messages[tail(t.messages.len())..]),
        t.activity
            .iter()
            .map(|a| (a.after, a.steps.len()))
            .collect::<Vec<_>>(),
        debug_hash(&&t.activity[tail(t.activity.len())..]),
        t.context_window.map(|w| (w.used, w.capacity)),
        debug_hash(&t.turns),
        debug_hash(&t.plan),
        &t.warning,
        debug_hash(&t.inflight),
    ))
}

/// The tool calls of `t` still running, oldest first, as the desktop's status line reads
/// them.
fn in_flight(t: &Transcript) -> Vec<InFlightCall> {
    use crate::agent_history::activity::Doing;
    t.inflight
        .calls()
        .map(|(id, doing)| {
            let (kind, target) = match doing {
                Doing::Running(command) => (InFlightKind::Running, command.as_str()),
                Doing::Editing(path) => (InFlightKind::Editing, path.as_str()),
                Doing::Creating(path) => (InFlightKind::Creating, path.as_str()),
                Doing::Reading(path) => (InFlightKind::Reading, path.as_str()),
                Doing::Searching(query) => (InFlightKind::Searching, query.as_str()),
                Doing::SearchingWeb(query) => (InFlightKind::SearchingWeb, query.as_str()),
                Doing::OpeningWeb(url) => (InFlightKind::OpeningWeb, url.as_str()),
                Doing::LaunchingAgent => (InFlightKind::LaunchingAgent, ""),
                Doing::Calling(tool) => (InFlightKind::Calling, tool.as_str()),
            };
            InFlightCall {
                id: super::observation::clip(id, 256),
                kind,
                target: super::observation::clip(target, 32768),
            }
        })
        // A call id the wire cannot carry is not shown rather than refused whole.
        .filter(|call| !call.id.trim().is_empty() && !call.id.chars().any(char::is_control))
        .collect()
}

/// What a desktop shows of a message's body where the phone's projection says less:
/// reports of the sessions it started in Claude Desktop stay a list (phones read a task).
fn desktop_body(message: &crate::agent_history::Message, pb_message: &mut pb::Message) {
    use crate::agent_history::{Body, Notice};
    if let Body::Notice(Notice::Sessions(reports)) = &message.body {
        pb_message.body = Some(pb::message::Body::Notice(pb::Notice {
            kind: Some(pb::notice::Kind::Sessions(pb::notice::Sessions {
                reports: reports
                    .iter()
                    .map(|r| pb::notice::sessions::Report {
                        title: r.title.clone(),
                        branch: r.branch.clone(),
                        report: r.report.clone(),
                    })
                    .collect(),
            })),
        }));
    }
}

/// Up to `limit` messages of `t` before message `before` (the newest when none), with the
/// activity and turn usage among them, and its plan. `running`: a turn runs or waits, so
/// no Fork goes through its end; `alive`: a process runs the session, so its agents
/// recorded as running may still be.
fn transcript_page(
    t: &Transcript,
    before: Option<u64>,
    limit: u32,
    running: bool,
    alive: bool,
    mut allowance: ReplyAllowance,
) -> Result<(TranscriptPage, Option<TaskPlan>), ClientReplyPayload> {
    let total = t.messages.len();
    let end = before.map_or(total, |b| (b as usize).min(total));
    let fork_ids: std::collections::HashMap<_, _> = t.fork_points(!running).collect();
    let limit = limit.min(MAX_DESKTOP_PAGE_ITEMS) as usize;
    let mut messages = Vec::new();
    let mut bytes = 0;
    for position in (end.saturating_sub(limit)..end).rev() {
        let source = &t.messages[position];
        if let Err(refused) = allowance.source(
            message_sources(source)
                .saturating_add(fork_ids.get(&position).map_or(0, |id| id.len())),
        ) {
            if messages.is_empty() {
                return Err(refused);
            }
            break;
        }
        let mut message = crate::remote::catalog::message_pb(
            &t.messages[position],
            t,
            position,
            fork_ids.get(&position).copied(),
            !running,
        );
        desktop_body(&t.messages[position], &mut message);
        let size = message.encoded_len();
        if bytes + size > PAGE_BYTES && !messages.is_empty() {
            break;
        }
        bytes += size;
        messages.push(message);
    }
    messages.reverse();
    let start = end - messages.len();
    let messages = messages
        .into_iter()
        .map(MessageView::try_from)
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    // What sits at `start` belongs to the page before, unless there is none.
    let within = |after: usize| (after > start || start == 0) && after <= end;
    if allowance.bounded() {
        allowance.optional(t.warning.as_deref())?;
        for activity in t.activity.iter().filter(|a| within(a.after)) {
            allowance.json(&activity.steps)?;
        }
        for step in &t.plan.steps {
            allowance.text(&step.text)?;
        }
        for (id, doing) in t.inflight.calls() {
            use crate::agent_history::activity::Doing;
            let target = match doing {
                Doing::Running(s)
                | Doing::Editing(s)
                | Doing::Creating(s)
                | Doing::Reading(s)
                | Doing::Searching(s)
                | Doing::SearchingWeb(s)
                | Doing::OpeningWeb(s)
                | Doing::Calling(s) => s.len().min(32768),
                Doing::LaunchingAgent => 0,
            };
            allowance.source(id.len().min(256).saturating_add(target))?;
        }
    }
    let activities = t
        .activity
        .iter()
        .filter(|a| within(a.after))
        .map(|a| {
            let steps = crate::agent_history::subagents::steps(&a.steps, alive)
                .into_iter()
                .zip(&a.steps)
                .map(|(step, source)| ActivityStep::try_from(activity_step(step, source)))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(ActivityView {
                after: a.after as u64,
                steps,
            })
        })
        .collect::<Result<Vec<_>, wire::ProtocolError>>()
        .map_err(internal)?;
    let usage = t
        .turns
        .iter()
        .filter(|turn| within(turn.after))
        .map(|turn| TurnUsage {
            after: turn.after as u64,
            native_turn_id: None,
            duration_ms: turn.duration_ms,
            tokens: turn.tokens.as_ref().map(|t| TokenUsage {
                input: t.input,
                cache_read: t.cache_read,
                cache_write: t.cache_write,
                output: t.output,
                reasoning: t.reasoning,
            }),
        })
        .collect();
    let plan = crate::agent_history::plan::wire(t, running, alive)
        .map(wire::TaskPlan::try_from)
        .transpose()
        .map_err(internal)?;
    let page = TranscriptPage {
        context_window: t.context_window,
        start: start as u64,
        previous_before: (start > 0 && !messages.is_empty()).then_some(start as u64),
        messages,
        activities,
        usage,
        warning: t.warning.clone(),
    };
    Ok((page, plan))
}

fn pb_failure(failure: pb::Failure) -> OperationFailure {
    OperationFailure {
        code: failure.code,
        message: failure.message,
    }
}

fn activity_step(
    step: pb::Step,
    source: &crate::agent_history::activity::Step,
) -> pb::DesktopActivityStep {
    use pb::desktop_activity_step::Kind as D;
    use pb::step::Kind as S;
    pb::DesktopActivityStep {
        summary: step.summary,
        kind: step.kind.and_then(|kind| match kind {
            S::File(file) => Some(D::File(file)),
            S::Command(command) => Some(D::Command(command)),
            S::Subagent(agent) => Some(D::Subagent(agent)),
            S::Tool(tool) => {
                let crate::agent_history::activity::Step::Tool {
                    index,
                    completed,
                    failed,
                    ..
                } = source
                else {
                    return None;
                };
                let state = if *failed {
                    pb::DesktopToolState::Failed
                } else if *completed {
                    pb::DesktopToolState::Completed
                } else {
                    pb::DesktopToolState::Unspecified
                };
                Some(D::Tool(pb::DesktopToolCall {
                    id: format!("history-step-{index}"),
                    name: tool.name,
                    input: tool.input,
                    state: state as i32,
                    ..Default::default()
                }))
            }
        }),
    }
}

impl HostCore {
    fn context(&self, session: SessionAddress) -> ResourceContext {
        ResourceContext {
            identity: self.identity(),
            session,
        }
    }

    /// What every reader of conversation `index` sees change: its messages, activity,
    /// turns, tool calls in flight, pending requests and their choices, plan, error, and
    /// whether it runs, waits or has a process.
    pub(crate) fn conversation_revision(&self, index: usize) -> u64 {
        let chat = &self.agent_chat.sessions[index];
        use super::sessions::debug_hash;
        fingerprint((
            transcript_fingerprint(&chat.transcript),
            chat.approvals
                .iter()
                .map(|(id, content)| {
                    (
                        self.pending_key(index, id),
                        content,
                        debug_hash(chat.pending_details.get(id)),
                    )
                })
                .collect::<Vec<_>>(),
            debug_hash(chat.plan_starts()),
            chat.busy,
            self.turn_running(index),
            self.facts().conversation_alive(index),
            self.owned_control_states(index).encode_to_vec(),
            chat.error.as_ref().map(debug_hash),
        ))
    }

    /// The session list's row of `session` when it is not a conversation of the Host's: a
    /// listed history session, or one running elsewhere.
    pub(super) fn history_row(&self, session: &SessionAddress) -> Option<Row> {
        let provider = match session.provider {
            wire::Provider::Claude => crate::runtime::Provider::Claude,
            wire::Provider::Antigravity => crate::runtime::Provider::Antigravity,
            wire::Provider::Codex => crate::runtime::Provider::Codex,
        };
        self.session_rows(std::time::SystemTime::now())
            .into_iter()
            .find(|row| {
                !matches!(row.kind, RowKind::Owned(_))
                    && row.key.0 == provider
                    && row.key.1 == session.session_id
            })
    }

    /// The choices a desktop offers on pending request `id` of conversation `index`, as its
    /// approval and plan cards do: each of the Agent's own decisions (allow once, for the
    /// session, by a rule kept where it says; deny, cancel), or a plan's start modes then
    /// keeping on planning. Allowing once (a plan's first start) is the main one. Answered
    /// by ID: `approve` / `reject` as the phone names allowing and denying once, a plan's
    /// starts by name, `option:<n>` the Agent's other decisions by their place among them.
    fn desktop_choices(
        &self,
        index: usize,
        id: &crate::domain::ApprovalId,
        truncated: bool,
    ) -> Vec<ApprovalChoice> {
        use crate::agent_chat::approval::ApprovalChoice as Choice;
        use wire::{ApprovalChoiceKind as Kind, ApprovalScope as Scope};
        let chat = &self.agent_chat.sessions[index];
        let choice = |id: String, label: &str, detail: String, kind: Kind, approves: bool| {
            ApprovalChoice {
                id,
                label: label.into(),
                detail,
                // Approving what the list cut short needs its whole text read first.
                requires_review: truncated && approves,
                kind,
                primary: false,
            }
        };
        let mut choices: Vec<ApprovalChoice> = if chat.plan(id).is_some() {
            let starts = chat.plan_starts().into_iter().filter_map(|preset| {
                let (name, _) = crate::host_core::control::PLAN_STARTS
                    .iter()
                    .find(|(_, p)| *p == preset)?;
                let mode = crate::remote::control::permission_pb(preset) as i32;
                Some(choice(
                    (*name).into(),
                    match preset {
                        crate::agent_chat::permission::Preset::Auto => "Start in auto mode",
                        crate::agent_chat::permission::Preset::AcceptEdits => {
                            "Start, accepting edits"
                        }
                        _ => "Start, approving each change",
                    },
                    String::new(),
                    Kind::StartPlan(mode.into()),
                    true,
                ))
            });
            starts
                .chain([choice(
                    "reject".into(),
                    "Keep planning",
                    String::new(),
                    Kind::KeepPlanning,
                    false,
                )])
                .collect()
        } else {
            chat.approval_options(id, crate::language::Locale::English)
                .into_iter()
                .enumerate()
                .map(|(at, option)| {
                    use codex_app_server::ApprovalDecision as Codex;
                    let kind = match &option.choice {
                        Choice::Once(true) | Choice::Codex(Codex::Accept) => Kind::AllowOnce,
                        Choice::Once(false) | Choice::Codex(Codex::Decline) => Kind::Deny,
                        Choice::Codex(Codex::Cancel) => Kind::Cancel,
                        // Answers are never an option: a question lists none (see
                        // `approval::options`), and is answered with `RespondAnswers`.
                        Choice::Codex(Codex::Answers(_)) => Kind::AllowOnce,
                        Choice::Codex(Codex::AcceptForSession) => Kind::AllowForSession,
                        Choice::Codex(Codex::AcceptWithExecpolicyAmendment { .. }) => {
                            Kind::AllowAlways(Scope::Rule)
                        }
                        Choice::Codex(Codex::ApplyNetworkPolicyAmendment { .. })
                            if !option.choice.approves() =>
                        {
                            Kind::RememberDenial
                        }
                        Choice::Codex(Codex::ApplyNetworkPolicyAmendment { .. }) => {
                            Kind::AllowAlways(Scope::NetworkHost)
                        }
                        Choice::Claude(
                            claude_code_sdk::ApprovalDecision::AllowWithPermissions { updates },
                        ) => match updates
                            .first()
                            .and_then(|update| update["destination"].as_str())
                        {
                            Some("localSettings") => Kind::AllowAlways(Scope::LocalProject),
                            Some("projectSettings") => Kind::AllowAlways(Scope::SharedProject),
                            Some("userSettings") => Kind::AllowAlways(Scope::User),
                            _ => Kind::AllowForSession,
                        },
                        Choice::Claude(claude_code_sdk::ApprovalDecision::Deny { .. }) => {
                            Kind::Deny
                        }
                        // Never an option either (see `Answers` above).
                        Choice::Claude(
                            claude_code_sdk::ApprovalDecision::AllowOriginal
                            | claude_code_sdk::ApprovalDecision::Answer(_),
                        ) => Kind::AllowOnce,
                    };
                    let id = match option.choice {
                        Choice::Once(true) => "approve".to_owned(),
                        Choice::Once(false) => "reject".to_owned(),
                        _ => format!("option:{at}"),
                    };
                    let approves = option.choice.approves();
                    choice(id, option.label, option.detail, kind, approves)
                })
                .collect()
        };
        let main = choices
            .iter()
            .position(|c| matches!(c.kind, Kind::AllowOnce | Kind::StartPlan(_)));
        if let Some(main) = main {
            choices[main].primary = true;
        }
        choices
    }

    /// Conversation `index`'s pending requests; `desktop`: with every choice a desktop
    /// offers, else the phone's (`approve`, `reject`, a plan's starts). A question offers
    /// no choice: it lists its questions, answered with `RespondAnswers`.
    fn pending_requests(&self, index: usize, desktop: bool) -> Vec<PendingRequest> {
        let chat = &self.agent_chat.sessions[index];
        chat.approvals
            .iter()
            .map(|(id, content)| {
                let question = self.pending_question(index, id);
                let summary = crate::host_core::control::wire_clip(content, 1024);
                let truncated = summary != *content;
                let choices = if question {
                    Vec::new()
                } else if desktop {
                    self.desktop_choices(index, id, truncated)
                } else {
                    self.pending_operations(index, id, content, true)
                        .into_iter()
                        .map(|operation| ApprovalChoice {
                            id: operation.into(),
                            label: operation.into(),
                            detail: String::new(),
                            // Approving what the list cut short needs its whole text read
                            // first.
                            requires_review: truncated && operation != "reject",
                            // Named by the phone's operation, as the phone's catalog names it.
                            kind: wire::ApprovalChoiceKind::Unknown(0),
                            primary: false,
                        })
                        .collect()
                };
                PendingRequest {
                    id: self.pending_key(index, id),
                    kind: if question {
                        PendingKind::Question
                    } else if chat.plan(id).is_some() {
                        PendingKind::Plan
                    } else {
                        PendingKind::Approval
                    },
                    summary,
                    detail_json: chat
                        .pending_details
                        .get(id)
                        .map(|d| crate::host_core::control::listed_detail(d).to_string()),
                    detail_truncated: truncated,
                    detail_cursor: None,
                    review_token: None,
                    choices,
                    questions: self.pending_questions(index, id),
                    unavailable_reason: None,
                }
            })
            .collect()
    }

    /// One page of a conversation the Host holds: up to `limit` messages before message
    /// `before` (the newest when none), with the activity and turn usage among them. A
    /// listed session it has not opened is read off its thread before it is paged (see
    /// [`history_conversation`](Self::history_conversation)); anything else is not found.
    /// `desktop`: its pending requests offer every choice a desktop does.
    pub(super) fn read_conversation_budgeted(
        &self,
        session: SessionAddress,
        before: Option<u64>,
        limit: u32,
        desktop: bool,
        mut allowance: ReplyAllowance,
    ) -> ClientReplyPayload {
        let Some(index) = self.conversation_index(&session) else {
            return not_found();
        };
        if let Err(refused) = self.preflight_chat(index, &mut allowance) {
            return refused;
        }
        let chat = &self.agent_chat.sessions[index];
        let running = self.turn_running(index);
        let alive = self.facts().conversation_alive(index);
        let (transcript, plan) =
            match transcript_page(&chat.transcript, before, limit, running, alive, allowance) {
                Ok(page) => page,
                Err(reply) => return reply,
            };
        let states = self.owned_control_states(index);
        ClientReplyPayload::Conversation(Box::new(ConversationDetail {
            in_flight: in_flight(&chat.transcript),
            reading: false,
            stale: false,
            pending_unavailable_reason: (chat.approvals.is_empty()
                && (states.needs_input || states.needs_approval))
                .then(|| "provider_pending_unavailable".to_owned()),
            plan,
            identity: self.identity(),
            session,
            revision: self.conversation_revision(index),
            transcript,
            pending: self.pending_requests(index, desktop),
            error: chat
                .error
                .as_ref()
                .map(|e| pb_failure(crate::host_core::control::chat_failure(e))),
        }))
    }

    /// One page of `t`, the transcript of `session` the Host has not opened, as
    /// [`read_conversation`](Self::read_conversation) pages a conversation it holds: as its
    /// row in the session list says it runs, with no pending request the Host holds.
    /// `stale`: `t` is an earlier read, the latest having lost the file's end.
    pub(super) fn history_conversation_budgeted(
        &self,
        session: SessionAddress,
        t: &Transcript,
        before: Option<u64>,
        limit: u32,
        stale: bool,
        allowance: ReplyAllowance,
    ) -> ClientReplyPayload {
        let row = self.history_row(&session);
        // As the phone's catalog reads it: a turn runs or waits, a process runs it.
        let running = row
            .as_ref()
            .is_some_and(|row| matches!(row.status, RowStatus::Running | RowStatus::NeedsInput));
        let alive = row
            .as_ref()
            .is_some_and(|row| matches!(row.kind, RowKind::Shared | RowKind::External(_)));
        let (transcript, plan) = match transcript_page(t, before, limit, running, alive, allowance)
        {
            Ok(page) => page,
            Err(reply) => return reply,
        };
        let states = row
            .as_ref()
            .map(|row| self.external_control_states(row.key.0, &row.key.1, row.status));
        ClientReplyPayload::Conversation(Box::new(ConversationDetail {
            in_flight: in_flight(t),
            reading: false,
            stale,
            pending_unavailable_reason: states
                .filter(|states| states.needs_input || states.needs_approval)
                .map(|_| "provider_pending_unavailable".to_owned()),
            plan,
            identity: self.identity(),
            session,
            revision: fingerprint((transcript_fingerprint(t), running, alive)),
            transcript,
            pending: Vec::new(),
            error: None,
        }))
    }

    /// Why a session the Host has not opened has no pending request of the Host's to read
    /// or answer: it runs elsewhere, or the Host holds none for it.
    pub(super) fn no_pending(&self, session: &SessionAddress) -> ClientReplyPayload {
        match self.history_row(session) {
            Some(row) if matches!(row.kind, RowKind::Shared | RowKind::External(_)) => failure(
                "external_control_unsupported",
                "This session runs elsewhere",
            ),
            Some(_) => failure("stale_pending", "That request is no longer pending"),
            None => not_found(),
        }
    }

    /// The Host records which tools ran, never what they printed: no tool output is kept
    /// to page through, for any session.
    pub(crate) fn read_tool_output(&self, _session: SessionAddress) -> ClientReplyPayload {
        failure("not_found", "This Host keeps no output for that tool")
    }

    /// One chunk of a pending request's full text, under the phone's review rules: the
    /// last chunk of a version carries the review token an approval of it names.
    pub(crate) fn read_pending_detail(
        &mut self,
        scope: &str,
        session: SessionAddress,
        pending_id: String,
        cursor: Option<String>,
        max_bytes: u32,
    ) -> ClientReplyPayload {
        let Some(index) = self.conversation_index(&session) else {
            return self.no_pending(&session);
        };
        let (token, offset) = match cursor.as_deref() {
            None => (None, 0),
            Some(cursor) => match cursor
                .rsplit_once(':')
                .and_then(|(token, at)| Some((token.to_owned(), at.parse::<usize>().ok()?)))
            {
                Some((token, at)) => (Some(token), at),
                None => return failure("invalid_cursor", "This cursor is not one of this Host's"),
            },
        };
        let provider = match self.agent_chat.sessions[index].provider {
            crate::runtime::Provider::Claude => "claude",
            crate::runtime::Provider::Antigravity => "antigravity",
            crate::runtime::Provider::Codex => "codex",
        };
        let budget = max_bytes.clamp(1, MAX_DETAIL_CHUNK_BYTES) as usize;
        let continued = token.is_some();
        let page = match self.control_pending_detail(
            scope,
            provider,
            &session.session_id,
            &pending_id,
            crate::host_core::control::DetailRead {
                offset,
                review_token: token.as_deref(),
                budget,
            },
        ) {
            Ok(page) => page,
            Err("stale_review") if continued => {
                return failure(
                    "stale_cursor",
                    "The request changed; read it from the start",
                );
            }
            Err(code) => return failure(code, code),
        };
        ClientReplyPayload::PendingDetail(Box::new(PendingDetailPage {
            context: self.context(session),
            pending_id,
            version: page.review_token.clone(),
            json_chunk: page.chunk,
            next_cursor: (!page.complete)
                .then(|| format!("{}:{}", page.review_token, page.next_offset)),
            review_token: page.complete.then_some(page.review_token),
        }))
    }

    /// An image of a conversation the Host holds, whole, by the ID its reference gives. A
    /// listed session's is read off the Host's thread first (see
    /// [`history_image_limited`](Self::history_image_limited)).
    pub(crate) fn read_image_limited(
        &self,
        session: SessionAddress,
        image_id: &str,
        limit: Option<usize>,
    ) -> ClientReplyPayload {
        let Some(index) = self.conversation_index(&session) else {
            return not_found();
        };
        let chat = &self.agent_chat.sessions[index];
        let image = chat
            .transcript
            .messages
            .iter()
            .flat_map(|m| m.images.iter())
            .chain(chat.queue.iter().flat_map(|item| item.prompt.images.iter()))
            .find(|image| image.id == image_id);
        if image.is_some_and(|i| i.data.is_none())
            && removed_reply_image(&chat.transcript, image_id)
        {
            return failure("image_removed", "The image file has been removed");
        }
        self.image_reply_limited(session, image, limit)
    }

    /// An image of `t`, the transcript of `session` the Host has not opened.
    pub(super) fn history_image_limited(
        &self,
        session: SessionAddress,
        t: &Transcript,
        image_id: &str,
        limit: Option<usize>,
    ) -> ClientReplyPayload {
        let image = t
            .messages
            .iter()
            .flat_map(|m| m.images.iter())
            .find(|image| image.id == image_id);
        if image.is_some_and(|i| i.data.is_none()) && removed_reply_image(t, image_id) {
            return failure("image_removed", "The image file has been removed");
        }
        self.image_reply_limited(session, image, limit)
    }

    pub(super) fn image_reply_limited(
        &self,
        session: SessionAddress,
        image: Option<&Image>,
        limit: Option<usize>,
    ) -> ClientReplyPayload {
        let Some(image) = image else {
            return failure("not_found", "No such image in this conversation");
        };
        let Some(data) = &image.data else {
            return failure("image_unavailable", "This image cannot be shown");
        };
        if limit.is_some_and(|limit| data.bytes.len() > limit) {
            return failure(
                "resource_limit",
                "Image exceeds the reserved snapshot limit",
            );
        }
        let reference = crate::remote::catalog::images_pb(std::slice::from_ref(image)).remove(0);
        match ImageReference::try_from(reference) {
            Ok(image) => ClientReplyPayload::Image(Box::new(ImagePayload {
                context: self.context(session),
                image,
                data: data.bytes.to_vec(),
            })),
            Err(error) => internal(error),
        }
    }

    /// The folder a link in `session`'s messages is found from: its conversation's, else
    /// its row's in the session list; `None` for a session the Host does not know.
    pub(super) fn preview_base(&self, session: &SessionAddress) -> Option<String> {
        match self.conversation_index(session) {
            Some(index) => Some(self.agent_chat.sessions[index].session.cwd.clone()),
            None => self.history_row(session).map(|row| row.cwd),
        }
    }

    /// What a link in `session`'s messages points to, as read off the Host's thread within
    /// the desktop preview's limits; the client parses and colors it, and never opens the
    /// path itself.
    pub(super) fn preview_reply(
        &self,
        session: SessionAddress,
        read: crate::preview::RawPreview,
    ) -> ClientReplyPayload {
        use crate::preview::Raw;
        let content = match read.content {
            Raw::Text {
                text,
                language,
                truncated,
                markdown,
            } => {
                let rendered =
                    markdown && !truncated && text.len() <= crate::preview::MARKDOWN_RENDER_LIMIT;
                FilePreviewContent::Text(PreviewText {
                    text,
                    language,
                    format: if rendered {
                        PreviewTextFormat::Markdown
                    } else {
                        PreviewTextFormat::Source
                    },
                    truncated,
                    large_markdown: markdown && !rendered,
                })
            }
            // Its bytes are not served: transcript images are, by their reference.
            Raw::Image => FilePreviewContent::Image(ImageReference {
                id: "file".into(),
                metadata: None,
            }),
            Raw::Directory => FilePreviewContent::Unavailable(PreviewUnavailable::Directory),
            Raw::Binary => FilePreviewContent::Unavailable(PreviewUnavailable::Binary),
            Raw::Missing => FilePreviewContent::Unavailable(PreviewUnavailable::Missing),
            Raw::Failed(message) => FilePreviewContent::Failed(OperationFailure {
                code: "preview_failed".into(),
                message,
            }),
        };
        ClientReplyPayload::FilePreview(Box::new(FilePreview {
            context: self.context(session),
            path: super::observation::clip(&read.path, 32768),
            lines: read.lines.map(|lines| PreviewLines {
                start: lines.start as u64,
                end: lines.end as u64,
            }),
            content,
        }))
    }
}

// Missing Markdown image files keep a path-derived ID when history is read.
fn removed_reply_image(transcript: &Transcript, id: &str) -> bool {
    transcript
        .messages
        .iter()
        .filter(|message| message.images.iter().any(|image| image.id == id))
        .flat_map(|message| meerkat_presentation::markdown::image_sources(&message.text))
        .any(|source| {
            let meerkat_presentation::links::Target::File(file) =
                meerkat_presentation::links::classify(&source)
            else {
                return false;
            };
            std::path::Path::new(&file.path).is_absolute()
                && Image::unavailable(file.path.as_bytes()).id == id
                && std::fs::metadata(&file.path)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
}

#[cfg(test)]
mod removed_image_tests {
    use super::*;

    #[test]
    fn missing_reply_file_is_distinguished_from_an_unreadable_image() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preview.png");
        let destination = path.display().to_string().replace('\\', "/");
        let message = crate::agent_history::Message::new(
            crate::agent_history::Role::Assistant,
            format!("![preview](<{destination}>)"),
        );
        let id = message.images[0].id.clone();
        let transcript = Transcript {
            messages: vec![std::sync::Arc::new(message)],
            ..Default::default()
        };
        assert!(removed_reply_image(&transcript, &id));
        std::fs::write(&path, b"unsupported image").unwrap();
        assert!(!removed_reply_image(&transcript, &id));
        assert!(!removed_reply_image(&transcript, "another-image"));
    }
}
