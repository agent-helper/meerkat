//! What the Host keeps of its sessions shares what did not change: a reply growing in a
//! long conversation copies nothing before it.

use super::fixtures;
use super::*;
use crate::{
    agent_history::{Message, Role},
    domain::{AttemptContext, ProviderEvent},
    runtime::Provider,
};
use meerkat_protocol::view::SubmitMode;
use serde_json::json;
use std::sync::Arc;

/// Codex reports reply `item` growing by `delta` in conversation `index`'s first attempt.
fn delta(core: &mut HostCore, index: usize, item: &str, delta: &str) {
    core.input(Input::AgentEvent(ProviderEvent::Message {
        context: AttemptContext {
            session_id: index.to_string(),
            attempt: 1,
        },
        provider: "codex",
        payload: json!({"method":"item/agentMessage/delta","params":{"itemId":item,"delta":delta}}),
    }));
}

/// `count` messages, alternately the user's and the Agent's.
fn messages(count: usize) -> Vec<Arc<Message>> {
    let role = |i: usize| [Role::User, Role::Assistant][i % 2];
    (0..count)
        .map(|i| Arc::new(Message::new(role(i), format!("message {i}"))))
        .collect()
}

#[test]
fn a_growing_reply_leaves_the_messages_before_it_shared() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().join("agent-home"));
    let cwd = dir.path().to_string_lossy().into_owned();
    let index = core.agent_chat.new_session(Provider::Codex, cwd).0;
    core.agent_chat.sessions[index].transcript.messages = messages(998);
    // The prompt is the 999th message; the reply it gets, the 1000th.
    let c = fixtures::desktop(&mut core);
    let session = fixtures::owned(&core, index);
    let sent = fixtures::submit_input(&mut core, c, "hello", &session, "hello", SubmitMode::Send);
    assert!(fixtures::acknowledged(&sent), "{sent:?}");
    delta(&mut core, index, "a", "Hi");
    let before = core.agent_chat.sessions[index].transcript.messages.clone();
    delta(&mut core, index, "a", " there");
    let after = &core.agent_chat.sessions[index].transcript.messages;
    assert_eq!((before.len(), after.len()), (1000, 1000));
    for i in 0..999 {
        assert!(Arc::ptr_eq(&before[i], &after[i]), "message {i} copied");
    }
    assert!(!Arc::ptr_eq(&before[999], &after[999]));
    assert_eq!(before[999].text, "Hi");
    assert_eq!(after[999].text, "Hi there");
}
