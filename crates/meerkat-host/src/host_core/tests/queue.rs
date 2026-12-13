//! A conversation's queue and steers, as clients drive them over the protocol: what is
//! submitted while a turn runs waits for its end, a steer goes into the turn, and what a
//! conversation cannot take is refused to the request that asked.

use super::fixtures::{self, acknowledged, cancel_queued, failure, owned, steer_queued};
use super::*;
use crate::agent_chat::{ChatError, Command, Job, Pause, Update};
use crate::application::ConnectionId;
use crate::{domain::ProviderEvent, runtime::Provider};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, InputRecord, InputState, SessionAddress, SessionOperation,
    SubmitMode,
};
use serde_json::json;

/// A turn of `provider` running, a desktop client in it (see [`fixtures::running`]), whose
/// worker was told to send it.
fn running(dir: &Path, provider: Provider) -> (HostCore, usize, Job) {
    let (core, index, mut job) = fixtures::running(dir, provider);
    assert_eq!(commands(&mut job), ["send go as local:start-0"]);
    (core, index, job)
}

/// What the worker of `job` was told since the last call, holds left out.
fn commands(job: &mut Job) -> Vec<String> {
    std::iter::from_fn(|| job.commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::Send(prompt) => Some(format!("send {}", prompt.text)),
            Command::RemoteSend { id, prompt } => Some(format!("send {} as {id}", prompt.text)),
            Command::Steer { prompt, .. } => Some(format!("steer {}", prompt.text)),
            Command::Interrupt => Some("interrupt".into()),
            _ => None,
        })
        .collect()
}

fn queued(core: &HostCore, index: usize) -> Vec<String> {
    let queue = &core.agent_chat.sessions[index].queue;
    queue.iter().map(|q| q.prompt.text.clone()).collect()
}

/// `text` submitted as request `id` of `c` to `session`, in `mode`: the input's record.
fn submitted(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    session: &SessionAddress,
    text: &str,
    mode: SubmitMode,
) -> InputRecord {
    match fixtures::submit_input(core, c, id, session, text, mode) {
        ClientReplyPayload::Input(record) => *record,
        other => panic!("not an input: {other:?}"),
    }
}

/// `text` queued as request `id` of `c` in `session`: it waits.
fn enqueue(core: &mut HostCore, c: ConnectionId, session: &SessionAddress, id: &str, text: &str) {
    let record = submitted(core, c, id, session, text, SubmitMode::Enqueue);
    assert_eq!(record.status, InputState::Queued, "{record:?}");
}

/// The running turn of `job`'s conversation ends as `status` says.
pub(super) fn ended(job: &Job, provider: Provider, status: &str) -> Input {
    let context = job.context.clone();
    Input::AgentEvent(match provider {
        Provider::Antigravity => unreachable!("fixture covers the native history providers"),
        Provider::Claude => ProviderEvent::TurnResult {
            context,
            provider: "claude",
            payload: match status {
                "interrupted" => json!({"type": "result", "is_error": true,
                    "terminal_reason": "aborted_tools", "errors": []}),
                _ => json!({"type": "result", "is_error": false, "result": "done"}),
            },
        },
        Provider::Codex => ProviderEvent::TurnResult {
            context,
            provider: "codex",
            payload: json!({"method": "turn/completed", "params": {"turn":
                {"status": status, "error": {"message": "Overloaded"}}}}),
        },
    })
}

#[test]
fn enter_while_running_queues_for_each_agent() {
    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, index, mut job) = running(dir.path(), provider);
        let c = fixtures::connect(&mut core);
        let session = owned(&core, index);
        let record = submitted(&mut core, c, "next", &session, "next", SubmitMode::Enqueue);
        assert_eq!(record.status, InputState::Queued, "{provider:?}");
        assert_eq!(record.queue_id.as_deref(), Some("local:next"), "it waits");
        assert_eq!(queued(&core, index), ["next"], "{provider:?}");
        assert!(core.agent_chat.sessions[index].busy);
        assert!(commands(&mut job).is_empty(), "{provider:?}");
    }
}

#[test]
fn external_agy_queue_waits_for_idle_then_resumes_the_same_session() {
    use crate::agent_history::{Job as HistoryJob, Listing, Loaded, Origin, Session};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_history.load_antigravity();
    let id = "f5f5cd68-315a-4056-a1b8-8db6ea1a2670";
    let provider = Provider::Antigravity;
    let session = Session {
        provider,
        id: id.into(),
        title: "Terminal".into(),
        cwd: dir.path().to_string_lossy().into(),
        origin: Origin::File(dir.path().join("trajectory.db")),
        source: Some(crate::agent_history::SessionSource::AntigravityOfficial),
        source_raw: Some("antigravity-cli".into()),
        updated: std::time::SystemTime::now(),
    };
    let relist = |core: &mut HostCore, running| {
        core.agent_history.refresh();
        for job in core.agent_history.take_jobs() {
            if let HistoryJob::List(p, generation) = job {
                let listing = if p == provider {
                    Listing {
                        sessions: vec![session.clone()],
                        agy_running: Some(if running {
                            [id.to_owned()].into()
                        } else {
                            Default::default()
                        }),
                        ..Default::default()
                    }
                } else {
                    Listing::default()
                };
                core.input(Input::AgentHistoryLoaded(Loaded::List(
                    p,
                    generation,
                    Ok(listing),
                )));
            }
        }
    };
    relist(&mut core, true);
    let client = fixtures::connect(&mut core);
    let snapshot = fixtures::snapshot(&mut core, client);
    let summary = fixtures::row(&snapshot, id);
    assert!(summary.state.running && summary.capabilities.enqueue);
    assert!(!summary.capabilities.steer && !summary.capabilities.send);
    enqueue(&mut core, client, &summary.address, "later", "continue");
    fixtures::answer_reads(&mut core, &fixtures::saved(&["original"]));
    assert!(core.take_agent_chat_jobs().is_empty());
    assert_eq!(queued(&core, 0), ["continue"]);
    relist(&mut core, false);
    fixtures::answer_reads(&mut core, &fixtures::saved(&["original", "finished"]));
    let mut jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, crate::agent_chat::Start::Resume(id.into()));
    assert_eq!(commands(&mut jobs[0]), ["send continue as local:later"]);
    let address = owned(&core, 0);
    let record = submitted(
        &mut core,
        client,
        "direction",
        &address,
        "adjust",
        SubmitMode::Steer,
    );
    assert_eq!(record.status, InputState::Accepted);
    assert_eq!(commands(&mut jobs[0]), ["steer adjust"]);
    assert!(queued(&core, 0).is_empty());
}

#[test]
fn queue_goes_one_message_per_turn_when_the_turn_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "a", "a");
    enqueue(&mut core, c, &session, "b", "b");
    core.input(ended(&job, Provider::Codex, "completed"));
    assert_eq!(commands(&mut job), ["send a as local:a"]);
    assert_eq!(queued(&core, index), ["b"]);
    assert!(core.agent_chat.sessions[index].busy);
    core.input(ended(&job, Provider::Codex, "completed"));
    assert_eq!(commands(&mut job), ["send b as local:b"]);
    assert!(queued(&core, index).is_empty());
    core.input(ended(&job, Provider::Codex, "completed"));
    assert!(commands(&mut job).is_empty());
    assert!(!core.agent_chat.sessions[index].busy);
}

/// The id and text of the one steer `job`'s worker was told since the last call.
fn steered(job: &mut Job) -> (String, String) {
    let mut steers: Vec<_> = std::iter::from_fn(|| job.commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::Steer { id, prompt } => Some((id, prompt.text)),
            _ => None,
        })
        .collect();
    assert_eq!(steers.len(), 1, "{steers:?}");
    steers.remove(0)
}

#[test]
fn steer_shortcut_steers_while_running_and_sends_when_idle() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Claude);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "x", "x");
    enqueue(&mut core, c, &session, "y", "y");
    // Steered as typed, it goes into the turn under its own ID.
    let record = submitted(&mut core, c, "s1", &session, "x faster", SubmitMode::Steer);
    assert_eq!(record.status, InputState::Accepted);
    assert_eq!(record.queue_id, None);
    let (id, text) = steered(&mut job);
    assert_eq!((id.as_str(), text.as_str()), ("local:s1", "x faster"));
    let chat = &core.agent_chat.sessions[index];
    let last = chat.transcript.messages.last().unwrap();
    assert_eq!(last.text, "x faster", "shown in the turn at once");
    enqueue(&mut core, c, &session, "z", "z");
    assert_eq!(queued(&core, index), ["x", "y", "z"]);
    // Refused, it waits in the queue where it was put, saying why.
    let refused = Update::SteerRefused {
        context: job.context.clone(),
        id,
        message: "not now".into(),
        ended: false,
    };
    core.input(Input::AgentUpdate(refused));
    assert_eq!(queued(&core, index), ["x", "y", "x faster", "z"]);
    let page = fixtures::queue(&mut core, c, &session);
    let back = &page.items[2];
    assert_eq!(back.id, "local:s1");
    let why = back
        .error
        .as_ref()
        .map(|e| (e.code.as_str(), e.message.as_str()));
    assert_eq!(why, Some(("steer_refused", "not now")));
    // Once no turn runs, it sends; the queue goes after it.
    for queue_id in ["local:x", "local:y", "local:s1", "local:z"] {
        let cancelled = cancel_queued(&mut core, c, queue_id, &session, queue_id);
        assert!(acknowledged(&cancelled), "{cancelled:?}");
    }
    core.input(ended(&job, Provider::Claude, "completed"));
    let record = submitted(&mut core, c, "s2", &session, "x faster", SubmitMode::Steer);
    assert_eq!(record.status, InputState::Accepted);
    assert_eq!(commands(&mut job), ["send x faster as local:s2"]);
    assert!(core.agent_chat.sessions[index].busy);
}

/// A steer the client offered while the turn ran, taken after the turn ended (its view was
/// not new yet), goes as a message, as a send goes once no turn runs. What a send would not
/// take is refused: an empty prompt, one to a conversation that takes none.
#[test]
fn a_steer_taken_after_the_turn_ended_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Claude);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    core.input(ended(&job, Provider::Claude, "completed"));
    assert!(!core.agent_chat.sessions[index].busy);
    let steer = |core: &mut HostCore, id: &str, text: &str| {
        fixtures::submit_input(core, c, id, &session, text, SubmitMode::Steer)
    };
    assert_eq!(failure(&steer(&mut core, "blank", "  ")), "invalid_input");
    assert!(commands(&mut job).is_empty(), "nothing to send");
    core.agent_chat.sessions[index].fork_offer = true;
    assert_eq!(
        failure(&steer(&mut core, "offered", "after")),
        "external_control_unsupported"
    );
    assert!(commands(&mut job).is_empty(), "it offers a Fork instead");
    core.agent_chat.sessions[index].fork_offer = false;
    let sent = steer(&mut core, "after", "after");
    assert!(
        matches!(&sent, ClientReplyPayload::Input(record) if record.status == InputState::Accepted),
        "{sent:?}"
    );
    assert_eq!(commands(&mut job), ["send after as local:after"]);
    assert!(core.agent_chat.sessions[index].busy);
}

/// A steer the worker cannot take (it takes no more commands) does not go: the turn shows
/// nothing of it, and it waits in the queue, a queued message steered so keeping its place.
/// The replies say so: the fresh steer is queued, under its queue ID, and the queued one is
/// refused as the Agent takes no instruction now.
#[test]
fn a_draft_steer_the_worker_cannot_take_keeps_its_place_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "x", "x");
    enqueue(&mut core, c, &session, "y", "y");
    drop(job);
    let record = submitted(&mut core, c, "z", &session, "z", SubmitMode::Steer);
    assert_eq!(record.status, InputState::Queued);
    assert_eq!(record.queue_id.as_deref(), Some("local:z"));
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(chat.transcript.messages.last().unwrap().text, "go");
    let waiting = |core: &mut HostCore| -> Vec<String> {
        let page = fixtures::queue(core, c, &session);
        page.items.into_iter().map(|item| item.id).collect()
    };
    assert_eq!(waiting(&mut core), ["local:x", "local:y", "local:z"]);
    let lookup = ClientOperation::Sessions(SessionOperation::ReadInput {
        session: Some(session.clone()),
        input_id: "z".into(),
    });
    match fixtures::request(&mut core, c, "lookup", lookup) {
        ClientReplyPayload::Input(record) => assert_eq!(record.status, InputState::Queued),
        other => panic!("not an input: {other:?}"),
    }
    // A queued message steered so stays where it was.
    let steer = steer_queued(&mut core, c, "steer", &session, "local:x");
    assert_eq!(failure(&steer), "agent_unavailable");
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(chat.transcript.messages.last().unwrap().text, "go");
    assert_eq!(waiting(&mut core), ["local:x", "local:y", "local:z"]);
}

/// A steer while the turn stops goes first once it has stopped, and its reply says it waits
/// there, under its queue ID.
#[test]
fn a_steer_while_the_turn_stops_waits_first_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "x", "x");
    interrupt(&mut core, c, "stop", &session, &mut job);
    let record = submitted(&mut core, c, "z", &session, "z", SubmitMode::Steer);
    assert_eq!(record.status, InputState::Queued);
    assert_eq!(record.queue_id.as_deref(), Some("local:z"));
    assert!(commands(&mut job).is_empty());
    let page = fixtures::queue(&mut core, c, &session);
    let waiting: Vec<_> = page.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(waiting, ["local:z", "local:x"]);
    assert_eq!(
        core.agent_chat.sessions[index]
            .transcript
            .messages
            .last()
            .unwrap()
            .text,
        "go"
    );
}

/// `connection` resumes `session`'s paused queue as request `id`, against the queue it reads
/// first: the reply.
fn resume_queue(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    session: &SessionAddress,
) -> ClientReplyPayload {
    let expected_revision = fixtures::queue(core, connection, session).revision;
    let resume = ClientOperation::ResumeQueue {
        session: session.clone(),
        expected_revision,
    };
    fixtures::request(core, connection, id, resume)
}

/// `connection` stops `session`'s turn as request `id`: its worker is told to.
fn interrupt(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    session: &SessionAddress,
    job: &mut Job,
) {
    let stop = ClientOperation::Interrupt(session.clone());
    let stopped = fixtures::request(core, connection, id, stop);
    assert!(acknowledged(&stopped), "{stopped:?}");
    assert_eq!(commands(job), ["interrupt"]);
}

/// While no turn runs, a client's queue change goes on at once: a queued message steered
/// goes as the next turn despite the pause, a queue resumed goes on, and a message queued
/// goes, without waiting for the Host's next report of its own work.
#[test]
fn queue_changes_while_idle_go_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    for text in ["a", "b"] {
        enqueue(&mut core, c, &session, text, text);
    }
    interrupt(&mut core, c, "stop", &session, &mut job);
    core.input(ended(&job, Provider::Codex, "interrupted"));
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(chat.paused, Some(Pause::Stopped));
    assert!(
        !chat.busy && commands(&mut job).is_empty(),
        "the queue waits"
    );
    // Steered from the paused queue, b goes first, despite the pause.
    let steer = steer_queued(&mut core, c, "steer", &session, "local:b");
    assert!(acknowledged(&steer), "{steer:?}");
    assert_eq!(commands(&mut job), ["send b as local:b"]);
    let chat = &core.agent_chat.sessions[index];
    assert!(chat.busy);
    assert_eq!(queued(&core, index), ["a"]);
    assert_eq!(
        chat.paused,
        Some(Pause::Stopped),
        "still waits for the user"
    );
    // Resumed, the rest goes once that turn ends.
    let resume = resume_queue(&mut core, c, "resume", &session);
    assert!(acknowledged(&resume), "{resume:?}");
    assert!(commands(&mut job).is_empty());
    core.input(ended(&job, Provider::Codex, "completed"));
    assert_eq!(commands(&mut job), ["send a as local:a"]);
    // Resumed while no turn runs, the queue goes on.
    enqueue(&mut core, c, &session, "c", "c");
    interrupt(&mut core, c, "stop-2", &session, &mut job);
    core.input(ended(&job, Provider::Codex, "interrupted"));
    assert_eq!(core.agent_chat.sessions[index].paused, Some(Pause::Stopped));
    let resume = resume_queue(&mut core, c, "resume-2", &session);
    assert!(acknowledged(&resume), "{resume:?}");
    assert_eq!(core.agent_chat.sessions[index].paused, None);
    assert_eq!(commands(&mut job), ["send c as local:c"]);
    assert!(queued(&core, index).is_empty());
    // Queued while no turn runs, a message goes.
    core.input(ended(&job, Provider::Codex, "completed"));
    assert!(!core.agent_chat.sessions[index].busy);
    enqueue(&mut core, c, &session, "d", "d");
    assert_eq!(commands(&mut job), ["send d as local:d"]);
    assert!(queued(&core, index).is_empty());
    assert!(core.agent_chat.sessions[index].busy);
}

#[test]
fn steering_a_queued_message_while_running_steers_it_and_deleting_drops_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    for text in ["a", "b", "c"] {
        enqueue(&mut core, c, &session, text, text);
    }
    let steer = steer_queued(&mut core, c, "steer", &session, "local:b");
    assert!(acknowledged(&steer), "{steer:?}");
    assert_eq!(commands(&mut job), ["steer b"]);
    let cancel = cancel_queued(&mut core, c, "cancel", &session, "local:c");
    assert!(acknowledged(&cancel), "{cancel:?}");
    assert_eq!(queued(&core, index), ["a"]);
}

#[test]
fn nothing_is_steered_into_a_session_another_process_opened() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Claude);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "a", "a");
    core.agent_chat.sessions[index].elsewhere = true;
    let steer = steer_queued(&mut core, c, "steer", &session, "local:a");
    assert_eq!(failure(&steer), "external_control_unsupported");
    assert!(commands(&mut job).is_empty());
    assert_eq!(queued(&core, index), ["a"]);
    // Nor a prompt steered into it: refused to the request.
    let steer = fixtures::submit_input(&mut core, c, "x", &session, "x", SubmitMode::Steer);
    assert_eq!(failure(&steer), "external_control_unsupported");
    assert!(commands(&mut job).is_empty());
    assert_eq!(queued(&core, index), ["a"]);
}

/// An empty prompt goes nowhere, while a turn runs or after: neither sent, queued nor
/// steered. It is refused.
#[test]
fn an_empty_prompt_is_refused_and_nothing_goes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    let blank = |core: &mut HostCore, id: &str, mode| {
        fixtures::submit_input(core, c, id, &session, " \n ", mode)
    };
    let queued_blank = blank(&mut core, "queued", SubmitMode::Enqueue);
    let steered_blank = blank(&mut core, "steered", SubmitMode::Steer);
    assert_eq!(
        [failure(&queued_blank), failure(&steered_blank)],
        ["invalid_input"; 2],
        "both refused"
    );
    assert!(queued(&core, index).is_empty());
    assert!(commands(&mut job).is_empty());
    core.input(ended(&job, Provider::Codex, "completed"));
    assert!(!core.agent_chat.sessions[index].busy);
    let sent_blank = blank(&mut core, "sent", SubmitMode::Send);
    assert_eq!(failure(&sent_blank), "invalid_input");
    assert!(commands(&mut job).is_empty() && core.agent_chat.take_jobs().is_empty());
    assert!(!core.agent_chat.sessions[index].busy);
}

/// While a conversation offers a Fork instead, it takes nothing: the Fork is the way on.
#[test]
fn a_conversation_offering_a_fork_takes_no_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Claude);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    core.agent_chat.sessions[index].fork_offer = true;
    let queue = fixtures::submit_input(&mut core, c, "x", &session, "x", SubmitMode::Enqueue);
    let steer = fixtures::submit_input(&mut core, c, "y", &session, "y", SubmitMode::Steer);
    assert_eq!(
        [failure(&queue), failure(&steer)],
        ["external_control_unsupported"; 2]
    );
    assert!(queued(&core, index).is_empty());
    assert!(commands(&mut job).is_empty());
}

#[test]
fn a_continued_claude_result_does_not_advance_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Claude);
    core.input(ended(&job, Provider::Claude, "completed"));
    // The phone sends the next turn; the desktop queues one after it.
    let request = crate::remote::control::Change::Send {
        id: "s".into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "claude".into(),
        session_id: core.control_id(index),
        text: "phone".into(),
        attachments: Vec::new(),
    };
    let reply = core.phone_change("phone", request);
    assert_eq!(reply.result(), "accepted", "{reply}");
    assert_eq!(commands(&mut job), ["send phone as phone:s"]);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "a", "a");
    // A steer left for the next turn: the CLI runs it on, its `result` no turn end.
    core.input(Input::AgentEvent(ProviderEvent::Message {
        context: job.context.clone(),
        provider: "claude",
        payload: json!({"type": "result", "subtype": "success", "is_error": false,
            "result": "first part", "user_message_uuids": []}),
    }));
    assert!(core.agent_chat.sessions[index].busy);
    assert!(commands(&mut job).is_empty());
    assert_eq!(queued(&core, index), ["a"]);
    let phone = |core: &HostCore| {
        let input = core
            .remote_inputs
            .iter()
            .find(|input| input.id == "phone:s");
        input.expect("the phone's message").status
    };
    assert_eq!(phone(&core), "accepted", "not done yet");
    // The turn's own result ends it.
    core.input(ended(&job, Provider::Claude, "completed"));
    assert_eq!(phone(&core), "completed");
    assert_eq!(commands(&mut job), ["send a as local:a"]);
}

#[test]
fn refused_before_delivery_stays_first_and_pauses() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "a", "a");
    enqueue(&mut core, c, &session, "b", "b");
    std::fs::remove_dir_all(dir.path().join("project")).unwrap();
    core.input(ended(&job, Provider::Codex, "completed"));
    assert!(commands(&mut job).is_empty());
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(queued(&core, index), ["a", "b"]);
    assert!(!chat.busy);
    assert!(
        matches!(
            &chat.paused,
            Some(Pause::Failed(ChatError::Directory { .. }))
        ),
        "{:?}",
        chat.paused
    );
    // It waits for the user, not to be tried again whenever the queues go on.
    core.advance_queues();
    assert_eq!(queued(&core, index), ["a", "b"]);
    assert!(commands(&mut job).is_empty());
}

#[test]
fn a_queued_message_refused_after_it_went_comes_back_first_and_pauses() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "a", "a");
    enqueue(&mut core, c, &session, "b", "b");
    core.input(ended(&job, Provider::Codex, "completed"));
    assert_eq!(commands(&mut job), ["send a as local:a"]);
    // The worker could not deliver it: a goes back first, ahead of b.
    core.input(Input::AgentUpdate(Update::Rejected {
        context: job.context.clone(),
        message: "refused".into(),
        input: Some(crate::agent_chat::Prompt {
            text: "a".into(),
            images: Vec::new(),
        }),
    }));
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(queued(&core, index), ["a", "b"]);
    assert!(!chat.busy);
    let refusal = ChatError::Agent("refused".into());
    assert_eq!(chat.paused, Some(Pause::Failed(refusal)));
    assert!(commands(&mut job).is_empty(), "not tried again by itself");
    let texts: Vec<_> = chat.transcript.messages.iter().map(|m| &m.text).collect();
    assert_eq!(texts, ["go"], "it left the transcript");
    // Its client reads it queued again.
    let lookup = ClientOperation::Sessions(SessionOperation::ReadInput {
        session: Some(session.clone()),
        input_id: "a".into(),
    });
    match fixtures::request(&mut core, c, "lookup", lookup) {
        ClientReplyPayload::Input(record) => assert_eq!(record.status, InputState::Queued),
        other => panic!("not an input: {other:?}"),
    }
}

#[test]
fn a_direct_send_clears_the_failure_a_queued_message_kept_shown() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = running(dir.path(), Provider::Codex);
    let c = fixtures::connect(&mut core);
    let session = owned(&core, index);
    enqueue(&mut core, c, &session, "a", "a");
    core.input(ended(&job, Provider::Codex, "failed"));
    // The queued message's turn shows why the turn before failed.
    assert_eq!(commands(&mut job), ["send a as local:a"]);
    let failed = ChatError::Agent("Overloaded".into());
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(
        (chat.error.as_ref(), chat.shown_error()),
        (None, Some(&failed))
    );
    core.input(ended(&job, Provider::Codex, "failed"));
    assert_eq!(core.agent_chat.sessions[index].error, Some(failed));
    // The user's own message starts afresh.
    let record = submitted(&mut core, c, "b", &session, "b", SubmitMode::Send);
    assert_eq!(record.status, InputState::Accepted);
    assert_eq!(commands(&mut job), ["send b as local:b"]);
    let chat = &core.agent_chat.sessions[index];
    assert_eq!((chat.error.as_ref(), chat.shown_error()), (None, None));
}

mod protocol_clients {
    use super::super::fixtures::{connect, request};
    use super::*;

    /// One client queues a message, another steers it; the turn ends before the Agent
    /// takes the steer, so it goes as the next message, still under its input ID.
    #[test]
    fn steer_followup_preserves_input_id() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, index, mut job) = running(dir.path(), Provider::Claude);
        let (a, b) = (connect(&mut core), connect(&mut core));
        let session = owned(&core, index);
        let enqueue = ClientOperation::SubmitInput {
            session: session.clone(),
            text: "later".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Enqueue,
        };
        assert!(acknowledged(&request(&mut core, a, "q1", enqueue)));
        let queue_id = core.agent_chat.sessions[index].queue[0].id.clone();
        assert_eq!(queue_id, "local:q1");
        let steer = ClientOperation::SteerQueued {
            session,
            queue_id: queue_id.clone(),
            expected_revision: core.queue_revision(index),
        };
        let reply = request(&mut core, b, "steer", steer);
        assert!(acknowledged(&reply), "{reply:?}");
        let (steer_id, text) = steered(&mut job);
        assert_eq!((steer_id.as_str(), text.as_str()), ("local:q1", "later"));
        core.input(Input::AgentUpdate(Update::SteerRefused {
            context: job.context.clone(),
            id: steer_id,
            message: "the turn ended".into(),
            ended: true,
        }));
        core.input(ended(&job, Provider::Claude, "completed"));
        core.advance_queues();
        assert_eq!(commands(&mut job), ["send later as local:q1"]);
    }
}
