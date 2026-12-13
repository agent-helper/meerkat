use crate::SdkError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ApprovalToken {
    pub request_id: RequestId,
    pub generation: u64,
    /// A native ID may be reused after resolution in the same process.
    pub sequence: u64,
}
/// The server request that asks the user questions; answered by question id.
pub(crate) const USER_INPUT: &str = "item/tool/requestUserInput";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    AcceptWithExecpolicyAmendment {
        execpolicy_amendment: Vec<String>,
    },
    ApplyNetworkPolicyAmendment {
        network_policy_amendment: Value,
    },
    Decline,
    Cancel,
    /// Answers to an `item/tool/requestUserInput` question: question id to
    /// `{"answers": [..]}`. Only that method takes it, and it takes nothing else.
    Answers(serde_json::Map<String, Value>),
}
impl ApprovalDecision {
    pub(crate) fn wire(&self) -> Value {
        serde_json::to_value(self).expect("approval decision is JSON")
    }
}

/// Choices advertised by the harness. Explicit lists are authoritative; older
/// servers omit them and use the documented session/proposed-rule fallback.
pub fn approval_decisions(method: &str, request: &Value) -> Vec<ApprovalDecision> {
    use ApprovalDecision::*;
    if method == USER_INPUT {
        return Vec::new();
    }
    if let Some(choices) = request.get("availableDecisions").filter(|v| !v.is_null()) {
        return choices
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| serde_json::from_value::<ApprovalDecision>(v.clone()).ok())
                    .filter(|d| match d {
                        AcceptWithExecpolicyAmendment {
                            execpolicy_amendment,
                        } => {
                            method == "item/commandExecution/requestApproval"
                                && !execpolicy_amendment.is_empty()
                        }
                        ApplyNetworkPolicyAmendment {
                            network_policy_amendment,
                        } => {
                            method == "item/commandExecution/requestApproval"
                                && network_policy_amendment["host"].is_string()
                                && matches!(
                                    network_policy_amendment["action"].as_str(),
                                    Some("allow" | "deny")
                                )
                        }
                        Answers(_) => false,
                        _ => true,
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    let mut choices = vec![Accept, AcceptForSession, Decline, Cancel];
    if method == "item/commandExecution/requestApproval"
        && let Some(rule) = request.get("proposedExecpolicyAmendment")
        && let Ok(rule) = serde_json::from_value::<Vec<String>>(rule.clone())
        && !rule.is_empty()
    {
        choices.insert(
            2,
            AcceptWithExecpolicyAmendment {
                execpolicy_amendment: rule,
            },
        );
    }
    if method == "item/commandExecution/requestApproval"
        && let Some(amendments) = request["proposedNetworkPolicyAmendments"].as_array()
    {
        for amendment in amendments {
            if amendment["host"].as_str().is_some_and(|s| !s.is_empty())
                && matches!(amendment["action"].as_str(), Some("allow" | "deny"))
            {
                choices.push(ApplyNetworkPolicyAmendment {
                    network_policy_amendment: amendment.clone(),
                });
            }
        }
    }
    choices
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSummary {
    pub code: Option<i32>,
    pub forced: bool,
}
#[derive(Debug, Clone)]
pub enum Event {
    Message(Value),
    /// On the daemon only: a turn another client started (its `turn/started`, or the turn
    /// running when this client joined the thread) is followed from now on as the current
    /// one, until its `turn/completed`. Sent before that turn's own events; never for a turn
    /// this client started.
    Followed {
        turn_id: String,
        /// When the turn started, in unix seconds: its `startedAt` from `turn/started` or from
        /// the thread joined mid-turn. None when it was first seen another way (an approval
        /// request or its `turn/completed`) or the daemon left it out.
        started_at: Option<u64>,
    },
    Approval {
        token: ApprovalToken,
        method: String,
        request: Value,
    },
    ApprovalCancelled {
        token: ApprovalToken,
    },
    ApprovalExpired {
        token: ApprovalToken,
    },
    Fault(SdkError),
    Closed(ExitSummary),
}

#[cfg(test)]
mod approval_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn advertised_decisions_preserve_scoped_grants_and_exact_rules() {
        let rule =
            json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["cargo","test"]}});
        let request = json!({"availableDecisions":["accept","acceptForSession",rule,"cancel"]});
        let choices = approval_decisions("item/commandExecution/requestApproval", &request);
        assert_eq!(
            choices
                .iter()
                .map(ApprovalDecision::wire)
                .collect::<Vec<_>>(),
            request["availableDecisions"].as_array().unwrap().clone()
        );
        assert_eq!(
            approval_decisions(
                "item/commandExecution/requestApproval",
                &json!({"availableDecisions":["accept","cancel"]})
            )
            .len(),
            2
        );
    }

    #[test]
    fn legacy_request_uses_only_its_proposed_rule() {
        let choices = approval_decisions(
            "item/commandExecution/requestApproval",
            &json!({"proposedExecpolicyAmendment":["git","status"]}),
        );
        assert!(
            choices
                .iter()
                .any(|d| d.wire() == json!("acceptForSession"))
        );
        assert!(choices.iter().any(|d| d.wire()
            == json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["git","status"]}})));
        assert!(
            approval_decisions("item/fileChange/requestApproval", &json!({}))
                .iter()
                .all(|d| !d.wire().is_object())
        );
    }

    #[test]
    fn legacy_network_proposals_offer_exact_allow_and_deny_hosts() {
        let request = json!({"proposedNetworkPolicyAmendments":[{"host":"example.com","action":"allow"},{"host":"example.com","action":"deny"}]});
        let choices = approval_decisions("item/commandExecution/requestApproval", &request);
        assert!(choices.iter().any(|d| d.wire() == json!({"applyNetworkPolicyAmendment":{"network_policy_amendment":{"host":"example.com","action":"allow"}}})));
        assert!(choices.iter().any(|d| d.wire() == json!({"applyNetworkPolicyAmendment":{"network_policy_amendment":{"host":"example.com","action":"deny"}}})));
        assert!(
            approval_decisions("item/fileChange/requestApproval", &request)
                .iter()
                .all(|d| !d.wire().is_object())
        );
        let mut explicit = request;
        explicit["availableDecisions"] = json!(["accept", "cancel"]);
        assert_eq!(
            approval_decisions("item/commandExecution/requestApproval", &explicit).len(),
            2
        );
    }
}
