use claude_code_sdk::{ApprovalToken, Event, SdkError};
use meerkat_host::{
    adapters::claude::ClaudeEventMapper,
    domain::{AttemptContext, ProviderEvent},
};
use serde_json::json;
fn context() -> AttemptContext {
    AttemptContext {
        session_id: "host-session".into(),
        attempt: 3,
    }
}
#[test]
fn result_is_a_turn_event_and_exit_is_separate() {
    let mut mapper = ClaudeEventMapper::new(context());
    assert!(matches!(
        mapper.map(Event::Message(json!({"type":"result","is_error":false}))),
        ProviderEvent::TurnResult { .. }
    ));
    assert!(matches!(
        mapper.map(Event::Fault(SdkError::Protocol)),
        ProviderEvent::Failure { .. }
    ));
    assert!(matches!(
        mapper.map(Event::Closed(claude_code_sdk::ExitSummary {
            code: Some(0),
            forced: false
        })),
        ProviderEvent::ProcessExited { .. }
    ));
}
#[test]
fn approval_ids_bind_to_session_and_attempt_and_are_revoked() {
    let mut mapper = ClaudeEventMapper::new(context());
    let token = ApprovalToken {
        request_id: "native-private".into(),
        generation: 7,
    };
    let event = mapper.map(Event::Approval {
        token: token.clone(),
        request: json!({"tool_name":"Write","input":{"x":1}}),
    });
    let ProviderEvent::ApprovalRequested { id, .. } = event else {
        panic!("expected approval")
    };
    let mut wrong = context();
    wrong.attempt = 4;
    assert!(mapper.take_approval(&wrong, &id).is_err());
    assert!(
        matches!(mapper.map(Event::ApprovalCancelled{token}),ProviderEvent::ApprovalCancelled{id:cancelled,..} if cancelled==id)
    );
    assert!(mapper.take_approval(&context(), &id).is_err());
}
#[test]
fn cli_started_turn_maps_to_a_followed_turn() {
    let mut mapper = ClaudeEventMapper::new(context());
    assert!(matches!(
        mapper.map(Event::TurnStarted),
        ProviderEvent::TurnFollowed { started_at: Some(_), context: c } if c == context()
    ));
}
#[test]
fn continued_result_is_not_a_turn_result() {
    let mut mapper = ClaudeEventMapper::new(context());
    assert!(matches!(
        mapper.map(Event::ResultContinued(json!({"type":"result"}))),
        ProviderEvent::Message { provider: "claude", payload, .. } if payload["type"] == "result"
    ));
}
#[test]
fn withdrawn_input_keeps_its_uuid() {
    let mut mapper = ClaudeEventMapper::new(context());
    assert!(matches!(
        mapper.map(Event::Withdrawn { uuid: "u".into() }),
        ProviderEvent::InputWithdrawn { id, context: c } if id == "u" && c == context()
    ));
}

// This public caller must compile: waiting for an ACK must not borrow the event stream.
#[allow(dead_code)]
async fn concurrent_adapter_usage(mut adapter: meerkat_host::adapters::claude::ClaudeAdapter) {
    let commands = adapter.commands();
    let (_ack, _event) = tokio::join!(commands.interrupt(), adapter.next_event());
    // A steered message's uuid comes back, to tell it when it is withdrawn.
    let (_uuid, _event): (Result<String, SdkError>, _) =
        tokio::join!(commands.steer_text("x".into()), adapter.next_event());
    let _: Result<String, SdkError> = commands.steer_content(Vec::new()).await;
    let _: Result<String, SdkError> = adapter.steer_text("x".into()).await;
    let _: Result<String, SdkError> = adapter.steer_content(Vec::new()).await;
}

/// A Claude Code stand-in that asks `AskUserQuestion` on each message and keeps the answer
/// it is sent, in `answer`, before the turn ends.
#[cfg(all(unix, feature = "test-support"))]
const ASKING_CLI: &str = r#"#!/usr/bin/python3
import sys, json
if '--version' in sys.argv:
    print('1.0 (Claude Code)'); sys.exit(0)
def out(v):
    print(json.dumps(v), flush=True)
uuid = None
questions = [
    {'question':'Which color do you prefer?','header':'Color','multiSelect':False,
     'options':[{'label':'Red','description':'Choose red'},{'label':'Blue','description':'Choose blue'}]},
    {'question':'Which sizes?','header':'Size','multiSelect':True,
     'options':[{'label':'S','description':''},{'label':'M, L','description':'Both'}]}]
for line in sys.stdin:
    v = json.loads(line)
    if v.get('type') == 'control_request':
        out({'type':'control_response','response':{'subtype':'success','request_id':v['request_id'],'response':{}}})
    elif v.get('type') == 'control_response':
        open('answer', 'w').write(line)
        out({'type':'result','subtype':'success','is_error':False,'result':'thanks','user_message_uuids':[uuid]})
    elif v.get('type') == 'user':
        uuid = v['uuid']
        out({'type':'system','subtype':'init','session_id':'asked-session'})
        out({'type':'control_request','request_id':'ask-1','request':{'subtype':'can_use_tool',
             'tool_name':'AskUserQuestion','display_name':'AskUserQuestion','input':{'questions':questions},
             'tool_use_id':'toolu_1','requires_user_interaction':True}})
"#;

/// A `Command::Answer` reaches Claude Code as the `control_response` its `AskUserQuestion`
/// takes: the input it asked with, plus each question's answer by its text, a
/// multi-select's joined with ", " as Claude Code reads them (a label holding a comma is
/// sent as it is).
#[cfg(all(unix, feature = "test-support"))]
#[test]
fn an_answer_reaches_claude_code_by_question_text() {
    use meerkat_host::agent_chat::{Chat, Prompt};
    use meerkat_host::runtime::{Provider, RuntimePaths};
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("claude");
    std::fs::write(&cli, ASKING_CLI).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = RuntimePaths::default();
    paths.set(Provider::Claude, Some(cli));
    let mut chat = Chat::default();
    let conv = chat.new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    chat.hold(Some(conv));
    let prompt = Prompt {
        text: "ask me".into(),
        images: Vec::new(),
    };
    chat.send(
        conv,
        prompt,
        paths,
        RuntimePaths::default(),
        dir.path().into(),
    );
    let job = chat.take_jobs().remove(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let _worker = job.spawn(move |update| {
        let _ = tx.send(update);
    });
    while chat.sessions[0].approvals.is_empty() {
        chat.update(rx.recv_timeout(Duration::from_secs(10)).expect("question"));
    }
    let id = chat.sessions[0].approvals[0].0.clone();
    let answers = vec![
        (
            "Which color do you prefer?".to_owned(),
            vec!["Blue".to_owned()],
        ),
        (
            "Which sizes?".to_owned(),
            vec!["S".to_owned(), "M, L".to_owned()],
        ),
    ];
    assert!(chat.get_mut(conv).unwrap().answer_question(id, answers));
    while chat.sessions[0].busy {
        chat.update(rx.recv_timeout(Duration::from_secs(10)).expect("turn end"));
    }
    assert!(
        chat.sessions[0].error.is_none(),
        "{:?}",
        chat.sessions[0].error
    );
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("answer")).unwrap()).unwrap();
    assert_eq!(written["type"], "control_response");
    assert_eq!(written["response"]["request_id"], "ask-1");
    let questions = json!([
        {"question":"Which color do you prefer?","header":"Color","multiSelect":false,
         "options":[{"label":"Red","description":"Choose red"},{"label":"Blue","description":"Choose blue"}]},
        {"question":"Which sizes?","header":"Size","multiSelect":true,
         "options":[{"label":"S","description":""},{"label":"M, L","description":"Both"}]}]);
    assert_eq!(
        written["response"]["response"],
        json!({"behavior":"allow","updatedInput":{"questions":questions,
            "answers":{"Which color do you prefer?":"Blue","Which sizes?":"S, M, L"}}})
    );
}
