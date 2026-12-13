#![cfg(feature = "test-support")]
mod support;
use claude_code_sdk::{ApprovalDecision, Client, Event, SdkError};
#[tokio::test]
async fn timeout_denies_and_late_answer_is_rejected() {
    let (_d, mut o) = support::options("approval");
    o.limits.approval_timeout = std::time::Duration::from_millis(50);
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("write".into()).await.unwrap();
    let mut token = None;
    let mut expired = false;
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Approval { token: t, .. } => token = Some(t),
            Event::ApprovalExpired { .. } => expired = true,
            Event::Message(v) if v["type"] == "result" => {
                assert_eq!(v["decision"], "deny");
                break;
            }
            _ => {}
        }
    }
    assert!(expired);
    assert!(matches!(
        c.resolve_approval(token.unwrap(), ApprovalDecision::AllowOriginal)
            .await,
        Err(SdkError::StaleApproval)
    ));
    c.close().await.unwrap();
}

#[tokio::test]
async fn remembered_rule_reaches_native_control_response_with_original_input() {
    let (_d, o) = support::options("approval-rules");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("write".into()).await.unwrap();
    let (token, request) = loop {
        if let Event::Approval { token, request } = rx.recv().await.unwrap() {
            break (token, request);
        }
    };
    let updates = claude_code_sdk::permission_options(&request).remove(0);
    c.resolve_approval(
        token,
        ApprovalDecision::AllowWithPermissions {
            updates: updates.clone(),
        },
    )
    .await
    .unwrap();
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Message(v) if v["type"] == "result" => {
                assert_eq!(v["decision"], "allow");
                assert_eq!(
                    v["updatedPermissions"],
                    serde_json::json!([{"type":"addRules","rules":[{"toolName":"Write","ruleContent":"/project/**"}],"behavior":"allow","destination":"localSettings"}])
                );
                break;
            }
            Event::Fault(e) => panic!("{e}"),
            _ => {}
        }
    }
    c.close().await.unwrap();
}

fn color_questions() -> serde_json::Value {
    serde_json::json!([{"question":"Which color do you prefer?","header":"Color","options":[{"label":"Red","description":"Choose red"},{"label":"Blue","description":"Choose blue"}],"multiSelect":false}])
}

#[tokio::test]
async fn ask_user_question_is_an_approval_answered_with_answers() {
    let (_d, o) = support::options("ask-user");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("ask".into()).await.unwrap();
    let (token, request) = loop {
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Approval { token, request } => break (token, request),
            Event::Fault(e) => panic!("{e}"),
            _ => {}
        }
    };
    assert_eq!(request["tool_name"], "AskUserQuestion");
    assert_eq!(request["requires_user_interaction"], true);
    assert_eq!(request["input"]["questions"], color_questions());
    let mut answers = serde_json::Map::new();
    answers.insert("Which color do you prefer?".into(), "Blue".into());
    c.resolve_approval(token, ApprovalDecision::Answer(answers))
        .await
        .unwrap();
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Message(v) if v["type"] == "result" => {
                assert_eq!(v["decision"], "allow");
                assert_eq!(
                    v["updatedInput"],
                    serde_json::json!({"questions":color_questions(),"answers":{"Which color do you prefer?":"Blue"}})
                );
                break;
            }
            Event::Fault(e) => panic!("{e}"),
            _ => {}
        }
    }
    c.close().await.unwrap();
}

#[tokio::test]
async fn answer_is_refused_for_another_tool() {
    let (_d, o) = support::options("approval");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("write".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = rx.recv().await.unwrap() {
            break token;
        }
    };
    assert!(matches!(
        c.resolve_approval(token.clone(), ApprovalDecision::Answer(Default::default()))
            .await,
        Err(SdkError::ControlRejected)
    ));
    // The refusal leaves the request pending.
    c.resolve_approval(token, ApprovalDecision::AllowOriginal)
        .await
        .unwrap();
    c.close().await.unwrap();
}
