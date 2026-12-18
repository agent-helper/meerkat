use meerkat_host::attention::{
    Attention, CODEX_APPROVAL_DELAY, HookEvent, Kind, LIMIT, Location, SessionKey, may_raise,
    own_approval_summary,
};
use meerkat_host::runtime::Provider;
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

fn t(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

fn key(provider: Provider, id: &str) -> SessionKey {
    (provider, id.to_string())
}

fn event(provider: Provider, id: &str, mut hook: Value) -> HookEvent {
    hook["session_id"] = json!(id);
    hook["cwd"] = json!("/work/app");
    HookEvent {
        key: key(provider, id),
        hook,
        location: Location::Terminal,
    }
}

fn claude(hook: Value) -> HookEvent {
    event(Provider::Claude, "c1", hook)
}

fn codex(hook: Value) -> HookEvent {
    event(Provider::Codex, "x1", hook)
}

fn permission_request(tool: &str, input: Value) -> Value {
    json!({"hook_event_name": "PermissionRequest", "tool_name": tool, "tool_input": input})
}

fn named(name: &str) -> Value {
    json!({"hook_event_name": name})
}

fn permission_prompt() -> Value {
    json!({"hook_event_name": "Notification", "notification_type": "permission_prompt",
        "message": "Claude needs your permission"})
}

#[test]
fn claude_permission_prompt_lists_approval_with_the_remembered_tool() {
    let mut attention = Attention::default();
    let arm = attention.hook(
        claude(permission_request("Bash", json!({"command": "cargo test"}))),
        t(1),
    );
    assert!(arm.is_none());
    assert!(attention.notifications().is_empty());

    attention.hook(claude(permission_prompt()), t(7));
    assert_eq!(attention.pending(), 1);
    let item = &attention.notifications()[0];
    assert_eq!(item.kind, Kind::Approval);
    assert_eq!(item.summary, "Bash: cargo test");
    assert_eq!(item.cwd, "/work/app");
    assert_eq!(item.key, key(Provider::Claude, "c1"));
    assert_eq!(item.at, t(7));
    assert!(!item.done);
    assert_eq!(item.location, Location::Terminal);
}

#[test]
fn claude_permission_prompt_without_a_remembered_tool_uses_the_message() {
    let mut attention = Attention::default();
    attention.hook(claude(permission_prompt()), t(1));
    let item = &attention.notifications()[0];
    assert_eq!(item.kind, Kind::Approval);
    assert_eq!(item.summary, "Claude needs your permission");
}

#[test]
fn claude_ask_user_question_is_a_question() {
    let mut attention = Attention::default();
    attention.hook(
        claude(permission_request(
            "AskUserQuestion",
            json!({"questions": [{"question": "Which one?"}]}),
        )),
        t(1),
    );
    attention.hook(claude(permission_prompt()), t(7));
    assert_eq!(attention.notifications()[0].kind, Kind::Question);
}

#[test]
fn claude_elicitation_dialog_is_a_question_and_other_notifications_are_ignored() {
    let mut attention = Attention::default();
    attention.hook(
        claude(json!({"hook_event_name": "Notification",
            "notification_type": "idle_prompt", "message": "Claude is waiting for your input"})),
        t(1),
    );
    assert!(attention.notifications().is_empty());
    attention.hook(
        claude(json!({"hook_event_name": "Notification",
            "notification_type": "elicitation_dialog", "message": "Need a value"})),
        t(2),
    );
    assert_eq!(attention.notifications()[0].kind, Kind::Question);
    assert_eq!(attention.notifications()[0].summary, "Need a value");
}

#[test]
fn claude_permission_request_for_a_file_tool_uses_the_path() {
    let mut attention = Attention::default();
    attention.hook(
        claude(permission_request(
            "Write",
            json!({"file_path": "/work/app/a.rs", "content": "x"}),
        )),
        t(1),
    );
    attention.hook(claude(permission_prompt()), t(7));
    assert_eq!(
        attention.notifications()[0].summary,
        "Write: /work/app/a.rs"
    );
}

#[test]
fn codex_approval_waits_for_the_delay() {
    assert_eq!(CODEX_APPROVAL_DELAY, Duration::from_secs(6));
    let mut attention = Attention::default();
    let arm = attention
        .hook(
            codex(permission_request("Bash", json!({"command": "mkdir x"}))),
            t(1),
        )
        .expect("armed");
    assert_eq!(arm.key, key(Provider::Codex, "x1"));
    assert!(attention.notifications().is_empty());

    attention.due(&arm.key, arm.seq, t(7));
    assert_eq!(attention.pending(), 1);
    let item = &attention.notifications()[0];
    assert_eq!(item.kind, Kind::Approval);
    assert_eq!(item.summary, "Bash: mkdir x");
    assert_eq!(item.at, t(7));
    assert_eq!(item.location, Location::Terminal);
}

#[test]
fn stale_or_settled_codex_timer_is_ignored() {
    let mut attention = Attention::default();
    let a = attention
        .hook(
            codex(permission_request("Bash", json!({"command": "a"}))),
            t(1),
        )
        .unwrap();
    attention.hook(codex(named("PostToolUse")), t(2));
    attention.due(&a.key, a.seq, t(7));
    assert!(attention.notifications().is_empty());

    let a = attention
        .hook(
            codex(permission_request("Bash", json!({"command": "a"}))),
            t(10),
        )
        .unwrap();
    let b = attention
        .hook(
            codex(permission_request("Bash", json!({"command": "b"}))),
            t(12),
        )
        .unwrap();
    assert_ne!(a.seq, b.seq);
    attention.due(&a.key, a.seq, t(16));
    assert!(attention.notifications().is_empty());
    attention.due(&b.key, b.seq, t(18));
    assert_eq!(attention.notifications().len(), 1);
    assert_eq!(attention.notifications()[0].summary, "Bash: b");

    // Fired once: a repeated due does not list it again.
    attention.due(&b.key, b.seq, t(19));
    assert_eq!(attention.notifications().len(), 1);
}

#[test]
fn codex_request_user_input_is_listed_at_once() {
    let mut attention = Attention::default();
    let arm = attention.hook(
        codex(
            json!({"hook_event_name": "PreToolUse", "tool_name": "request_user_input",
            "tool_input": {"questions": [{"question": "Pick a name?", "options": []}]}}),
        ),
        t(1),
    );
    assert!(arm.is_none());
    let item = &attention.notifications()[0];
    assert_eq!(item.kind, Kind::Question);
    assert_eq!(item.summary, "Pick a name?");

    // PreToolUse of an ordinary tool lists nothing.
    let mut other = Attention::default();
    other.hook(
        codex(json!({"hook_event_name": "PreToolUse", "tool_name": "Bash",
            "tool_input": {"command": "ls"}})),
        t(1),
    );
    assert!(other.notifications().is_empty());
}

#[test]
fn stop_lists_turn_done_and_settles_older_items() {
    let mut attention = Attention::default();
    attention.hook(
        claude(permission_request("Bash", json!({"command": "ls"}))),
        t(1),
    );
    attention.hook(claude(permission_prompt()), t(7));
    attention.hook(
        claude(json!({"hook_event_name": "Stop", "last_assistant_message": "All done."})),
        t(9),
    );
    let list = attention.notifications();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].kind, Kind::TurnDone);
    assert_eq!(list[0].summary, "All done.");
    assert!(!list[0].done);
    assert_eq!(list[1].kind, Kind::Approval);
    assert!(list[1].done);
    assert_eq!(attention.pending(), 1);

    // Subagent Stop is ignored entirely.
    let mut sub = Attention::default();
    sub.hook(claude(permission_prompt()), t(1));
    sub.hook(
        claude(json!({"hook_event_name": "Stop", "agent_id": "a1"})),
        t(2),
    );
    assert_eq!(sub.notifications().len(), 1);
    assert!(!sub.notifications()[0].done);

    // Codex Stop behaves the same and cancels a pending timer.
    let mut cx = Attention::default();
    let arm = cx
        .hook(
            codex(permission_request("Bash", json!({"command": "ls"}))),
            t(1),
        )
        .unwrap();
    cx.hook(codex(named("Stop")), t(2));
    cx.due(&arm.key, arm.seq, t(7));
    assert_eq!(cx.notifications().len(), 1);
    assert_eq!(cx.notifications()[0].kind, Kind::TurnDone);
}

#[test]
fn stop_failure_lists_failed_with_the_error() {
    let mut attention = Attention::default();
    attention.hook(
        claude(
            json!({"hook_event_name": "StopFailure", "error": "rate_limit",
            "error_details": "429 Too Many Requests"}),
        ),
        t(1),
    );
    let item = &attention.notifications()[0];
    assert_eq!(item.kind, Kind::Failed);
    assert_eq!(item.summary, "429 Too Many Requests");

    attention.hook(
        claude(json!({"hook_event_name": "StopFailure", "error": "server_error"})),
        t(2),
    );
    assert_eq!(attention.notifications()[0].summary, "server_error");
}

#[test]
fn interrupt_and_session_end_settle_without_new_items() {
    for name in [
        "Interrupt",
        "SessionEnd",
        "UserPromptSubmit",
        "PostToolUse",
        "PermissionDenied",
    ] {
        let mut attention = Attention::default();
        attention.hook(claude(permission_prompt()), t(1));
        attention.hook(claude(named(name)), t(2));
        assert_eq!(attention.notifications().len(), 1, "{name}");
        assert!(attention.notifications()[0].done, "{name}");
        assert_eq!(attention.pending(), 0, "{name}");
    }
}

#[test]
fn a_session_ending_or_vanishing_leaves_its_finished_turn_listed() {
    // Codex ends a session after 30 minutes idle, and a process may simply be closed:
    // neither means the user saw how its turn ended.
    let ends = [
        json!({"hook_event_name": "Stop", "last_assistant_message": "All done."}),
        json!({"hook_event_name": "StopFailure", "error": "server_error"}),
    ];
    for end in &ends {
        let mut attention = Attention::default();
        attention.hook(claude(end.clone()), t(1));
        attention.hook(claude(named("SessionEnd")), t(2));
        attention.vanished(&key(Provider::Claude, "c1"));
        assert_eq!(attention.pending(), 1, "{end}");
    }
    // A Codex approval still waiting is past once its session ends.
    let mut attention = Attention::default();
    let arm = attention
        .hook(
            codex(permission_request("Bash", json!({"command": "ls"}))),
            t(1),
        )
        .unwrap();
    attention.hook(codex(named("SessionEnd")), t(2));
    attention.due(&arm.key, arm.seq, t(7));
    assert!(attention.notifications().is_empty());
    // A new turn in the session does settle what the last one ended with.
    for name in [
        "Interrupt",
        "UserPromptSubmit",
        "PostToolUse",
        "PermissionDenied",
    ] {
        for end in &ends {
            let mut attention = Attention::default();
            attention.hook(claude(end.clone()), t(1));
            attention.hook(claude(named(name)), t(2));
            assert_eq!(attention.pending(), 0, "{name} after {end}");
        }
    }
}

#[test]
fn a_codex_reply_summary_drops_its_annotation_labels() {
    let mut attention = Attention::default();
    let reply = ":codex-annotation{index=\"1\"} `--bin` names the target.";
    attention.hook(
        codex(json!({"hook_event_name": "Stop", "last_assistant_message": reply})),
        t(1),
    );
    assert_eq!(
        attention.notifications()[0].summary,
        "`--bin` names the target."
    );
}

#[test]
fn summaries_are_one_line() {
    let mut attention = Attention::default();
    let reply = "  Done.\n\n- built\r\n- tested\t ok  ";
    attention.hook(
        claude(json!({"hook_event_name": "Stop", "last_assistant_message": reply})),
        t(1),
    );
    assert_eq!(
        attention.notifications()[0].summary,
        "Done. - built - tested ok"
    );
    // Collapsed before the cut: line breaks do not use up the 120 characters.
    let long = format!("{}\n\n\n\n{}", "好".repeat(100), "坏".repeat(100));
    attention.hook(
        claude(json!({"hook_event_name": "Stop", "last_assistant_message": long})),
        t(2),
    );
    let expected = format!("{} {}", "好".repeat(100), "坏".repeat(19));
    assert_eq!(attention.notifications()[0].summary, expected);
}

#[test]
fn own_codex_approvals_name_what_they_ask_for() {
    let command = json!({"threadId": "t", "turnId": "u", "itemId": "i",
        "command": "cargo test", "cwd": "/work/app"});
    assert_eq!(
        own_approval_summary("item/commandExecution/requestApproval", &command),
        "Bash: cargo test"
    );
    let reason = json!({"itemId": "i", "reason": "needs network access"});
    assert_eq!(
        own_approval_summary("item/commandExecution/requestApproval", &reason),
        "Bash: needs network access"
    );
    let grant = json!({"itemId": "i", "grantRoot": "/work/app/src", "reason": "write"});
    assert_eq!(
        own_approval_summary("item/fileChange/requestApproval", &grant),
        "Edit: /work/app/src"
    );
    assert_eq!(
        own_approval_summary("item/fileChange/requestApproval", &json!({"itemId": "i"})),
        "Edit"
    );
    // Claude names the tool itself; an unknown method stays as it is.
    let bash = json!({"command": "ls"});
    assert_eq!(own_approval_summary("Bash", &bash), "Bash: ls");
    assert_eq!(
        own_approval_summary("item/permissions/requestApproval", &json!({})),
        "item/permissions/requestApproval"
    );
}

#[test]
fn settle_affects_only_its_own_session() {
    let mut attention = Attention::default();
    attention.hook(claude(permission_prompt()), t(1));
    attention.hook(event(Provider::Claude, "c2", permission_prompt()), t(2));
    attention.settle(&key(Provider::Claude, "c1"));
    assert_eq!(attention.pending(), 1);
    assert!(!attention.notifications()[0].done);
    assert!(attention.notifications()[1].done);
}

#[test]
fn opened_settles_turn_done_and_failed_only() {
    let mut attention = Attention::default();
    let k = key(Provider::Claude, "c1");
    attention.raise(
        k.clone(),
        Kind::TurnDone,
        "a".into(),
        "/w".into(),
        Location::Terminal,
        t(1),
    );
    // raise settles the same session first, so use another session for the approval.
    let other = key(Provider::Claude, "c2");
    attention.raise(
        other.clone(),
        Kind::Approval,
        "b".into(),
        "/w".into(),
        Location::Terminal,
        t(2),
    );
    attention.opened(&k);
    attention.opened(&other);
    let list = attention.notifications();
    assert!(list[1].done, "TurnDone is settled by opening");
    assert!(!list[0].done, "Approval is not");

    attention.raise(
        k.clone(),
        Kind::Failed,
        "e".into(),
        "/w".into(),
        Location::Terminal,
        t(3),
    );
    attention.opened(&k);
    assert!(attention.notifications()[0].done);
}

#[test]
fn raise_settles_the_same_session_first_and_ids_are_unique() {
    let mut attention = Attention::default();
    let k = key(Provider::Codex, "x1");
    for n in 0..3 {
        attention.raise(
            k.clone(),
            Kind::Question,
            format!("q{n}"),
            "/w".into(),
            Location::Unknown,
            t(n),
        );
    }
    let list = attention.notifications();
    assert_eq!(list.iter().filter(|n| !n.done).count(), 1);
    assert_eq!(list[0].summary, "q2");
    assert!(list[0].id != list[1].id && list[1].id != list[2].id);
    assert_eq!(attention.get(list[1].id).unwrap().summary, "q1");
    assert!(attention.get(9999).is_none());
}

#[test]
fn list_keeps_at_most_limit_items_dropping_oldest_handled() {
    let mut attention = Attention::default();
    for n in 0..(LIMIT as u64 + 20) {
        attention.raise(
            key(Provider::Claude, &format!("s{n}")),
            Kind::TurnDone,
            format!("n{n}"),
            "/w".into(),
            Location::Terminal,
            t(n),
        );
        attention.settle(&key(Provider::Claude, &format!("s{n}")));
    }
    let list = attention.notifications();
    assert_eq!(list.len(), LIMIT);
    assert_eq!(list[0].summary, format!("n{}", LIMIT + 19));
    assert_eq!(list[LIMIT - 1].summary, "n20");

    // Pending items outlive handled ones even when older.
    let mut mixed = Attention::default();
    mixed.raise(
        key(Provider::Claude, "keep"),
        Kind::Approval,
        "keep".into(),
        "/w".into(),
        Location::Terminal,
        t(0),
    );
    for n in 0..LIMIT as u64 {
        let k = key(Provider::Codex, &format!("s{n}"));
        mixed.raise(
            k.clone(),
            Kind::TurnDone,
            "h".into(),
            "/w".into(),
            Location::Terminal,
            t(n + 1),
        );
        mixed.settle(&k);
    }
    assert_eq!(mixed.notifications().len(), LIMIT);
    assert!(
        mixed
            .notifications()
            .iter()
            .any(|n| n.summary == "keep" && !n.done)
    );
}

#[test]
fn summaries_are_truncated_to_120_characters() {
    let mut attention = Attention::default();
    let long = "好".repeat(300);
    attention.hook(
        claude(json!({"hook_event_name": "Stop", "last_assistant_message": long})),
        t(1),
    );
    assert_eq!(attention.notifications()[0].summary.chars().count(), 120);
}

#[test]
fn vanished_keeps_meerkats_own_items_and_cancels_the_timer() {
    let mut attention = Attention::default();
    let own = key(Provider::Claude, "c1");
    let (summary, cwd) = ("All done.".to_string(), "/work/app".to_string());
    attention.raise(
        own.clone(),
        Kind::TurnDone,
        summary,
        cwd,
        Location::Meerkat,
        t(1),
    );
    let terminal = event(Provider::Claude, "c2", permission_prompt());
    attention.hook(terminal, t(2));
    let request = codex(permission_request("Bash", json!({"command": "ls"})));
    let arm = attention.hook(request, t(3)).unwrap();
    for gone in [
        &own,
        &key(Provider::Claude, "c2"),
        &key(Provider::Codex, "x1"),
    ] {
        attention.vanished(gone);
    }
    attention.due(&arm.key, arm.seq, t(9));
    // Only meerkat's own item waits: meerkat's own events settle it.
    assert_eq!(attention.notifications().len(), 2);
    assert_eq!(attention.pending(), 1);
    let pending = attention.notifications().iter().find(|n| !n.done).unwrap();
    assert_eq!(pending.key, own);
}

#[test]
fn stopped_waiting_settles_waits_but_not_meerkats_or_how_a_turn_ended() {
    let mut attention = Attention::default();
    let (shown, asked, done) = (
        key(Provider::Codex, "x1"),
        key(Provider::Codex, "x2"),
        key(Provider::Codex, "x3"),
    );
    let cwd = || "/work/app".to_string();
    let raise = |attention: &mut Attention, key: &SessionKey, kind, location, at| {
        attention.raise(key.clone(), kind, String::new(), cwd(), location, t(at));
    };
    raise(&mut attention, &shown, Kind::Approval, Location::Meerkat, 1);
    raise(
        &mut attention,
        &asked,
        Kind::Question,
        Location::Terminal,
        2,
    );
    raise(&mut attention, &done, Kind::TurnDone, Location::Terminal, 3);
    let request = event(
        Provider::Codex,
        "x3",
        permission_request("Bash", json!({"command": "ls"})),
    );
    let arm = attention.hook(request, t(4)).unwrap();
    for key in [&shown, &asked, &done] {
        attention.stopped_waiting(key);
    }
    attention.due(&arm.key, arm.seq, t(9));
    // meerkat's own item waits for meerkat's own events; the finished turn is unseen.
    assert_eq!(attention.notifications().len(), 3);
    let pending: Vec<_> = attention
        .notifications()
        .iter()
        .filter(|n| !n.done)
        .map(|n| (&n.key, n.kind))
        .collect();
    assert_eq!(pending, [(&done, Kind::TurnDone), (&shown, Kind::Approval)]);
}

#[test]
fn relocate_moves_the_pending_wait_in_place() {
    let mut attention = Attention::default();
    let joined = key(Provider::Codex, "x1");
    let cwd = || "/work/app".to_string();
    attention.raise(
        joined.clone(),
        Kind::Approval,
        String::new(),
        cwd(),
        Location::Terminal,
        t(1),
    );
    let id = attention.notifications()[0].id;
    // Shown in meerkat now: the same entry, with what meerkat shows, from when it was asked.
    assert!(attention.relocate(
        &joined,
        Kind::Approval,
        "Bash:\n ls".into(),
        Location::Meerkat
    ));
    assert_eq!(attention.notifications().len(), 1);
    let item = &attention.notifications()[0];
    assert_eq!(
        (
            item.id,
            item.kind,
            &item.location,
            item.summary.as_str(),
            item.at
        ),
        (id, Kind::Approval, &Location::Meerkat, "Bash: ls", t(1))
    );
    assert!(!item.done);
    // Nothing to move: already there, another kind, another session, or handled.
    let ls = || "Bash: ls".to_string();
    assert!(!attention.relocate(&joined, Kind::Approval, ls(), Location::Meerkat));
    assert!(!attention.relocate(&joined, Kind::Question, ls(), Location::Terminal));
    let other = key(Provider::Codex, "x2");
    assert!(!attention.relocate(&other, Kind::Approval, ls(), Location::Terminal));
    attention.settle(&joined);
    assert!(!attention.relocate(&joined, Kind::Approval, ls(), Location::Terminal));
    assert_eq!(attention.notifications().len(), 1);
}

#[test]
fn may_raise_names_exactly_the_events_that_list_or_arm() {
    let events = [
        permission_request("Bash", json!({"command": "ls"})),
        permission_prompt(),
        json!({"hook_event_name": "Notification", "notification_type": "elicitation_dialog",
            "message": "Pick one"}),
        json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"}),
        json!({"hook_event_name": "PreToolUse", "tool_name": "request_user_input",
            "tool_input": {"questions": [{"question": "Which one?"}]}}),
        json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"}),
        json!({"hook_event_name": "Stop", "last_assistant_message": "All done."}),
        json!({"hook_event_name": "Stop", "agent_id": "a1"}),
        json!({"hook_event_name": "StopFailure", "error": "server_error"}),
        named("PostToolUse"),
        named("UserPromptSubmit"),
        named("PermissionDenied"),
        named("Interrupt"),
        json!({"hook_event_name": "TurnComplete", "reason": "answer"}),
        json!({"hook_event_name": "SubagentStop", "agent_id": "a1"}),
        named("SessionStart"),
        named("SessionEnd"),
    ];
    for provider in [Provider::Claude, Provider::Codex] {
        for hook in &events {
            let mut attention = Attention::default();
            let armed = attention
                .hook(event(provider, "s1", hook.clone()), t(1))
                .is_some();
            let listed = !attention.notifications().is_empty();
            assert_eq!(
                may_raise(provider, hook),
                armed || listed,
                "{provider:?} {hook}"
            );
        }
    }
}

fn by(agent: &str, mut hook: Value) -> Value {
    hook["agent_id"] = json!(agent);
    hook["agent_type"] = json!("general-purpose");
    hook
}

fn post_tool_use(tool: &str, input: Value) -> Value {
    json!({"hook_event_name": "PostToolUse", "tool_name": tool, "tool_input": input})
}

fn stop(message: &str) -> Value {
    json!({"hook_event_name": "Stop", "last_assistant_message": message})
}

/// (kind, agent, summary, done), newest first.
fn listed(attention: &Attention) -> Vec<(Kind, Option<&str>, &str, bool)> {
    attention
        .notifications()
        .iter()
        .map(|n| (n.kind, n.agent.as_deref(), n.summary.as_str(), n.done))
        .collect()
}

#[test]
fn claude_background_subagents_wait_past_the_main_turn() {
    // Claude Code 2.1.302, observed: the main turn stops right after launching two
    // background subagents; B asks to run Bash while its sibling A reads files; the
    // prompt's Notification names no agent; A finishes and the main agent runs a turn
    // on its report while B still waits in the terminal; B is refused there (Esc).
    let mut attention = Attention::default();
    let a = &mut attention;
    feed(a, named("UserPromptSubmit"), 0);
    feed(
        a,
        post_tool_use("Agent", json!({"description": "Read three files"})),
        4,
    );
    feed(
        a,
        post_tool_use("Agent", json!({"description": "Create probe-sub"})),
        5,
    );
    feed(a, stop("two subagents started."), 6);
    let mkdir = json!({"command": "mkdir probe-sub"});
    feed(a, by("b", permission_request("Bash", mkdir)), 7);
    for file in ["a.txt", "b.txt", "c.txt"] {
        feed(
            a,
            by("a", post_tool_use("Read", json!({"file_path": file}))),
            8,
        );
    }
    feed(a, permission_prompt(), 13);
    feed(a, by("a", named("SubagentStop")), 13);
    // The main agent's turn on A's report: a prompt of its own, then Stop.
    feed(a, named("UserPromptSubmit"), 13);
    feed(a, stop("The first subagent finished."), 15);
    assert_eq!(
        listed(&attention),
        [
            (Kind::TurnDone, None, "The first subagent finished.", false),
            (Kind::Approval, Some("b"), "Bash: mkdir probe-sub", false),
            (Kind::TurnDone, None, "two subagents started.", true),
        ]
    );
    // B's turn ends once the terminal refused it: only then is its approval past.
    feed(&mut attention, by("b", named("SubagentStop")), 40);
    assert_eq!(attention.pending(), 1);
    assert_eq!(
        listed(&attention)[1],
        (Kind::Approval, Some("b"), "Bash: mkdir probe-sub", true)
    );
}

fn feed(attention: &mut Attention, hook: Value, at: u64) {
    attention.hook(claude(hook), t(at));
}

#[test]
fn claude_subagent_failure_ends_only_what_that_subagent_waited_for() {
    let mut attention = Attention::default();
    let a = &mut attention;
    feed(a, permission_request("Bash", json!({"command": "ls"})), 1);
    feed(a, permission_prompt(), 2);
    let mkdir = json!({"command": "mkdir x"});
    feed(a, by("b", permission_request("Bash", mkdir)), 3);
    feed(a, permission_prompt(), 4);
    // B fails; the main agent's turn goes on, its approval still waiting.
    let failure = by(
        "b",
        json!({"hook_event_name": "StopFailure", "error": "server_error"}),
    );
    assert!(!may_raise(Provider::Claude, &failure));
    feed(a, failure, 5);
    assert_eq!(
        listed(&attention),
        [
            (Kind::Approval, Some("b"), "Bash: mkdir x", true),
            (Kind::Approval, None, "Bash: ls", false),
        ]
    );
}

#[test]
fn claude_tool_results_and_denials_settle_only_their_own_agent() {
    let mut attention = Attention::default();
    let b_asks = || {
        claude(by(
            "b",
            permission_request("Bash", json!({"command": "mkdir x"})),
        ))
    };
    attention.hook(b_asks(), t(1));
    attention.hook(claude(permission_prompt()), t(7));
    let waiting = (Kind::Approval, Some("b"), "Bash: mkdir x", false);
    assert_eq!(listed(&attention), [waiting]);
    // A sibling's or the main agent's tool finishing is not B's answer.
    let read = || post_tool_use("Read", json!({}));
    attention.hook(claude(by("a", read())), t(8));
    attention.hook(claude(by("a", named("PermissionDenied"))), t(8));
    attention.hook(claude(read()), t(8));
    assert_eq!(attention.pending(), 1);
    attention.hook(claude(by("b", post_tool_use("Bash", json!({})))), t(9));
    assert_eq!(attention.pending(), 0);

    attention.hook(b_asks(), t(10));
    attention.hook(claude(permission_prompt()), t(16));
    attention.hook(claude(by("b", named("PermissionDenied"))), t(17));
    assert_eq!(attention.pending(), 0);
}

#[test]
fn claude_sibling_tool_results_keep_the_remembered_request() {
    // B's request must still name the prompt after A's and the main agent's tools ran.
    let mut attention = Attention::default();
    let mkdir = json!({"command": "mkdir x"});
    attention.hook(claude(by("b", permission_request("Bash", mkdir))), t(1));
    let read = || post_tool_use("Read", json!({}));
    attention.hook(claude(by("a", read())), t(2));
    attention.hook(claude(read()), t(2));
    attention.hook(claude(permission_prompt()), t(7));
    let waiting = (Kind::Approval, Some("b"), "Bash: mkdir x", false);
    assert_eq!(listed(&attention), [waiting]);
}

#[test]
fn claude_prompt_without_an_agent_takes_the_latest_request_of_any_agent() {
    let mut attention = Attention::default();
    let ls = permission_request("Bash", json!({"command": "ls"}));
    attention.hook(claude(ls), t(1));
    let question = json!({"questions": [{"question": "Red?"}]});
    let ask = permission_request("AskUserQuestion", question);
    attention.hook(claude(by("b", ask)), t(2));
    attention.hook(claude(permission_prompt()), t(8));
    assert_eq!(
        listed(&attention),
        [(Kind::Question, Some("b"), "Red?", false)]
    );
    // The next prompt is the main agent's, still remembered; both wait.
    attention.hook(claude(permission_prompt()), t(9));
    assert_eq!(
        listed(&attention),
        [
            (Kind::Approval, None, "Bash: ls", false),
            (Kind::Question, Some("b"), "Red?", false),
        ]
    );
    // A prompt that names its agent takes that agent's request.
    let mut named_agent = Attention::default();
    for (agent, command) in [("a", "ls a"), ("b", "ls b")] {
        let request = permission_request("Bash", json!({"command": command}));
        named_agent.hook(claude(by(agent, request)), t(1));
    }
    named_agent.hook(claude(by("a", permission_prompt())), t(7));
    let waiting = (Kind::Approval, Some("a"), "Bash: ls a", false);
    assert_eq!(listed(&named_agent), [waiting]);
}

#[test]
fn claude_main_turn_ends_keep_what_subagents_wait_for() {
    let subagent_waits = |attention: &mut Attention| {
        let mkdir = permission_request("Bash", json!({"command": "mkdir x"}));
        attention.hook(claude(by("b", mkdir)), t(1));
        attention.hook(claude(permission_prompt()), t(7));
    };
    let b_waits = |attention: &Attention| {
        let list = attention.notifications();
        let waiting = list.iter().find(|n| n.agent.as_deref() == Some("b"));
        waiting.is_some_and(|n| !n.done)
    };
    let main_ends = [
        stop("Done."),
        json!({"hook_event_name": "StopFailure", "error": "server_error"}),
        named("UserPromptSubmit"),
    ];
    for end in &main_ends {
        let mut attention = Attention::default();
        subagent_waits(&mut attention);
        attention.hook(claude(end.clone()), t(8));
        assert!(b_waits(&attention), "{end}");
    }
    // A main-agent raise from outside the hooks keeps it too.
    let mut raised = Attention::default();
    subagent_waits(&mut raised);
    let (summary, cwd) = ("Done.".to_string(), "/work/app".to_string());
    let c1 = key(Provider::Claude, "c1");
    raised.raise(c1, Kind::TurnDone, summary, cwd, Location::Terminal, t(8));
    assert!(b_waits(&raised));
    assert_eq!(raised.pending(), 2);
    // An interrupt, the session ending or vanishing: nothing waits any more.
    for end in ["Interrupt", "SessionEnd"] {
        let mut attention = Attention::default();
        subagent_waits(&mut attention);
        attention.hook(claude(named(end)), t(8));
        assert_eq!(attention.pending(), 0, "{end}");
    }
    let mut vanished = Attention::default();
    subagent_waits(&mut vanished);
    vanished.vanished(&key(Provider::Claude, "c1"));
    assert_eq!(vanished.pending(), 0);
}

fn turn_complete(reason: &str) -> Value {
    json!({"hook_event_name": "TurnComplete", "reason": reason})
}

#[test]
fn claude_prompt_refused_in_the_terminal_settles_at_the_turn_end() {
    // Esc or "No" at a permission prompt (2.1.302, observed): no Stop, no PostToolUse,
    // no PermissionDenied; only the main loop's turn.complete with reason `answer`, which
    // the plugin reports as TurnComplete.
    let mut attention = Attention::default();
    let mkdir = permission_request("Bash", json!({"command": "mkdir probe-a"}));
    attention.hook(claude(mkdir), t(5));
    attention.hook(claude(permission_prompt()), t(11));
    attention.hook(claude(turn_complete("answer")), t(28));
    let refused = (Kind::Approval, None, "Bash: mkdir probe-a", true);
    assert_eq!(listed(&attention), [refused]);

    // Refused before the prompt showed: the request is forgotten with it.
    let mut early = Attention::default();
    let ask = permission_request(
        "AskUserQuestion",
        json!({"questions": [{"question": "Red?"}]}),
    );
    early.hook(claude(ask), t(1));
    early.hook(claude(turn_complete("answer")), t(3));
    early.hook(claude(permission_prompt()), t(7));
    let unknown = (Kind::Approval, None, "Claude needs your permission", false);
    assert_eq!(listed(&early), [unknown]);
}

#[test]
fn claude_turn_end_keeps_the_finished_turn_and_subagents_waiting() {
    // Stop and turn.complete come together, in either order.
    for (first, second) in [
        (stop("Done."), turn_complete("answer")),
        (turn_complete("answer"), stop("Done.")),
    ] {
        let mut attention = Attention::default();
        attention.hook(claude(first), t(1));
        attention.hook(claude(second), t(1));
        assert_eq!(listed(&attention), [(Kind::TurnDone, None, "Done.", false)]);
    }
    let mut attention = Attention::default();
    let mkdir = permission_request("Bash", json!({"command": "mkdir x"}));
    attention.hook(claude(by("b", mkdir)), t(1));
    attention.hook(claude(permission_prompt()), t(7));
    attention.hook(claude(turn_complete("answer")), t(8));
    assert_eq!(attention.pending(), 1);
    // Failed turns: StopFailure lists them; the turn end leaves that standing.
    let failure = json!({"hook_event_name": "StopFailure", "error": "server_error"});
    attention.hook(claude(failure), t(9));
    attention.hook(claude(turn_complete("error")), t(9));
    assert_eq!(attention.pending(), 2);
}

#[test]
fn claude_interrupt_of_a_subagent_settles_only_that_agent() {
    let mut attention = Attention::default();
    attention.hook(claude(stop("Started.")), t(1));
    let mkdir = permission_request("Bash", json!({"command": "mkdir x"}));
    attention.hook(claude(by("b", mkdir)), t(2));
    attention.hook(claude(permission_prompt()), t(8));
    let ls = permission_request("Bash", json!({"command": "ls"}));
    attention.hook(claude(by("c", ls)), t(9));
    attention.hook(claude(permission_prompt()), t(15));
    attention.hook(claude(by("b", named("Interrupt"))), t(16));
    assert_eq!(
        listed(&attention),
        [
            (Kind::Approval, Some("c"), "Bash: ls", false),
            (Kind::Approval, Some("b"), "Bash: mkdir x", true),
            (Kind::TurnDone, None, "Started.", true),
        ]
    );
    // The main agent's interrupt still settles every agent's.
    attention.hook(claude(named("Interrupt")), t(17));
    assert_eq!(attention.pending(), 0);
}

#[test]
fn codex_parallel_approvals_settle_independently() {
    let mut a = Attention::default();
    let arm = |id: &str| {
        codex(json!({"hook_event_name":"PermissionRequest","agent_id":id,"tool_name":"Bash"}))
    };
    let first = a.hook(arm("a"), t(1)).unwrap();
    let second = a.hook(arm("b"), t(2)).unwrap();
    a.hook(codex(named("PostToolUse")), t(3));
    for timer in [first, second] {
        a.due(&timer.key, timer.seq, t(10));
    }
    assert_eq!(a.pending(), 2);
    a.hook(
        codex(json!({"hook_event_name":"SubagentStop","agent_id":"a"})),
        t(11),
    );
    assert_eq!(a.pending(), 1);
    assert_eq!(
        a.notifications()
            .iter()
            .find(|n| !n.done)
            .unwrap()
            .agent
            .as_deref(),
        Some("b")
    );
    a.hook(codex(named("SessionEnd")), t(12));
    assert_eq!(a.pending(), 0);
}

#[test]
fn claude_failed_tool_and_mcp_result_clear_waits() {
    let mut a = Attention::default();
    a.hook(claude(permission_prompt()), t(1));
    assert_eq!(a.pending(), 1);
    a.hook(claude(named("PostToolUseFailure")), t(2));
    assert_eq!(a.pending(), 0);
    a.hook(
        claude(json!({"hook_event_name":"Elicitation","message":"Choose"})),
        t(3),
    );
    assert_eq!(a.notifications()[0].summary, "Choose");
    a.hook(claude(named("ElicitationResult")), t(4));
    assert_eq!(a.pending(), 0);
}

#[test]
fn windows_concurrent_agent_approval_burst_keeps_other_waits() {
    let mut a = Attention::default();
    let mut timers = Vec::new();
    for i in 0..32 {
        let id = format!("agent-{i}");
        let request =
            json!({"hook_event_name":"PermissionRequest","agent_id":id,"tool_name":"Bash"});
        timers.push(a.hook(codex(request.clone()), t(1)).unwrap());
        a.hook(claude(request), t(1));
        a.hook(claude(json!({"hook_event_name":"Notification","notification_type":"permission_prompt","agent_id":id})),t(2));
    }
    for timer in timers.into_iter().rev() {
        a.due(&timer.key, timer.seq, t(9));
    }
    assert_eq!(a.pending(), 64);
    for i in (0..32).step_by(2) {
        let stop = json!({"hook_event_name":"SubagentStop","agent_id":format!("agent-{i}")});
        a.hook(claude(stop.clone()), t(10));
        a.hook(codex(stop), t(10));
    }
    assert_eq!(a.pending(), 32);
    a.hook(codex(named("SessionEnd")), t(11));
    assert_eq!(a.pending(), 16);
    a.hook(claude(named("SessionEnd")), t(12));
    assert_eq!(a.pending(), 0);
}
