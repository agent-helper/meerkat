use crate::{ApprovalDecision, ApprovalToken, SdkError};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tokio::time::Instant;
struct Pending {
    tool: String,
    input: Value,
    options: Vec<Vec<Value>>,
    deadline: Instant,
}
pub(crate) struct ApprovalBook {
    generation: u64,
    pending: HashMap<String, Pending>,
    used: HashSet<String>,
    used_bytes: usize,
}
impl ApprovalBook {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            pending: HashMap::new(),
            used: HashSet::new(),
            used_bytes: 0,
        }
    }
    pub fn register(
        &mut self,
        id: String,
        input: Value,
        deadline: Instant,
    ) -> Result<ApprovalToken, SdkError> {
        if id.is_empty() || !input.is_object() {
            return Err(SdkError::Protocol);
        }
        if self.used.contains(&id) {
            return Err(SdkError::StaleApproval);
        }
        if self.used.len() >= 65536 || id.len() > 1024 * 1024 - self.used_bytes {
            return Err(SdkError::Backpressure);
        }
        self.used_bytes += id.len();
        self.used.insert(id.clone());
        self.pending.insert(
            id.clone(),
            Pending {
                tool: String::new(),
                input,
                options: Vec::new(),
                deadline,
            },
        );
        Ok(ApprovalToken {
            request_id: id,
            generation: self.generation,
        })
    }
    pub fn register_request(
        &mut self,
        id: String,
        request: &Value,
        deadline: Instant,
    ) -> Result<ApprovalToken, SdkError> {
        let token = self.register(id, request["input"].clone(), deadline)?;
        let p = self.pending.get_mut(&token.request_id).unwrap();
        p.options = permission_options(request);
        p.tool = request["tool_name"].as_str().unwrap_or_default().into();
        Ok(token)
    }
    pub fn cancel(&mut self, t: &ApprovalToken) -> Result<(), SdkError> {
        if t.generation != self.generation {
            return Err(SdkError::StaleApproval);
        }
        self.pending
            .remove(&t.request_id)
            .map(|_| ())
            .ok_or(SdkError::StaleApproval)
    }
    pub fn resolve(&mut self, t: &ApprovalToken, d: ApprovalDecision) -> Result<Value, SdkError> {
        if t.generation != self.generation {
            return Err(SdkError::StaleApproval);
        }
        let p = self
            .pending
            .get(&t.request_id)
            .ok_or(SdkError::StaleApproval)?;
        if p.deadline <= Instant::now() {
            self.pending.remove(&t.request_id);
            return Err(SdkError::ApprovalExpired);
        }
        if let ApprovalDecision::AllowWithPermissions { updates } = &d
            && !p.options.contains(updates)
        {
            return Err(SdkError::ControlRejected);
        }
        if matches!(&d, ApprovalDecision::Answer(_)) && p.tool != "AskUserQuestion" {
            return Err(SdkError::ControlRejected);
        }
        let p = self.pending.remove(&t.request_id).unwrap();
        Ok(match d {
            ApprovalDecision::AllowOriginal => json!({"behavior":"allow","updatedInput":p.input}),
            ApprovalDecision::AllowWithPermissions { updates } => {
                json!({"behavior":"allow","updatedInput":p.input,"updatedPermissions":updates})
            }
            ApprovalDecision::Deny { message } => json!({"behavior":"deny","message":message}),
            ApprovalDecision::Answer(answers) => {
                let mut input = p.input;
                input["answers"] = Value::Object(answers);
                json!({"behavior":"allow","updatedInput":input})
            }
        })
    }
    pub fn len(&self) -> usize {
        self.pending.len()
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.values().map(|p| p.deadline).min()
    }
    pub fn expired(&self) -> Vec<ApprovalToken> {
        self.pending
            .iter()
            .filter(|(_, p)| p.deadline <= Instant::now())
            .map(|(id, _)| ApprovalToken {
                request_id: id.clone(),
                generation: self.generation,
            })
            .collect()
    }
}
/// Keep native destinations intact; never invent a broader permission rule.
/// Each group can be echoed as updatedPermissions to remember the grant.
pub fn permission_options(request: &Value) -> Vec<Vec<Value>> {
    let Some(suggestions) = request["permission_suggestions"].as_array() else {
        return Vec::new();
    };
    if request["suppress_always_allow_rule"] == true || request["suppressAlwaysAllowRule"] == true {
        return Vec::new();
    }
    let mut groups: Vec<Vec<Value>> = Vec::new();
    for update in suggestions {
        if !matches!(
            update["destination"].as_str(),
            Some("session" | "cliArg" | "localSettings" | "projectSettings" | "userSettings")
        ) {
            continue;
        }
        let valid = match update["type"].as_str() {
            Some("addRules") => {
                update["behavior"] == "allow"
                    && update["rules"].as_array().is_some_and(|rules| {
                        !rules.is_empty() && rules.iter().all(|r| r["toolName"].is_string())
                    })
            }
            Some("addDirectories") => update["directories"]
                .as_array()
                .is_some_and(|dirs| !dirs.is_empty() && dirs.iter().all(Value::is_string)),
            Some("setMode") => matches!(
                update["mode"].as_str(),
                Some("acceptEdits" | "default" | "plan")
            ),
            _ => false,
        };
        if !valid {
            continue;
        }
        if let Some(group) = groups
            .iter_mut()
            .find(|g| g[0]["destination"] == update["destination"])
        {
            group.push(update.clone());
        } else {
            groups.push(vec![update.clone()]);
        }
    }
    groups
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn remembered_grants_echo_only_offered_suggestions_and_rejection_is_retryable() {
        let mut b = ApprovalBook::new(1);
        let update = json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test:*"}],"behavior":"allow","destination":"localSettings"});
        let t = b
            .register_request(
                "r".into(),
                &json!({"input":{"command":"cargo test"},"permission_suggestions":[update]}),
                Instant::now() + std::time::Duration::from_secs(60),
            )
            .unwrap();
        assert_eq!(
            b.resolve(
                &t,
                ApprovalDecision::AllowWithPermissions {
                    updates: vec![
                        json!({"type":"setMode","mode":"bypassPermissions","destination":"session"})
                    ]
                }
            ),
            Err(SdkError::ControlRejected)
        );
        assert_eq!(
            b.resolve(
                &t,
                ApprovalDecision::AllowWithPermissions {
                    updates: vec![update.clone()]
                }
            )
            .unwrap(),
            json!({"behavior":"allow","updatedInput":{"command":"cargo test"},"updatedPermissions":[update]})
        );
    }

    #[test]
    fn suggestions_are_grouped_by_destination_and_suppression_is_respected() {
        let session = json!({"type":"addRules","rules":[{"toolName":"Write"}],"behavior":"allow","destination":"session"});
        let mut local = session.clone();
        local["destination"] = json!("localSettings");
        let choices =
            permission_options(&json!({"permission_suggestions":[session.clone(),local.clone()]}));
        assert_eq!(choices, vec![vec![session.clone()], vec![local.clone()]]);
        assert!(
            permission_options(
                &json!({"permission_suggestions":[local],"suppress_always_allow_rule":true})
            )
            .is_empty()
        );
        assert!(permission_options(&json!({"permission_suggestions":null})).is_empty());
    }
    #[tokio::test(start_paused = true)]
    async fn cancelled_and_old_generation_tokens_are_rejected() {
        let mut b = ApprovalBook::new(7);
        let input = json!({"command":"pwd"});
        let t = b
            .register(
                "r1".into(),
                input.clone(),
                Instant::now() + std::time::Duration::from_secs(60),
            )
            .unwrap();
        b.cancel(&t).unwrap();
        assert_eq!(
            b.resolve(&t, ApprovalDecision::AllowOriginal),
            Err(SdkError::StaleApproval)
        );
        let mut next = ApprovalBook::new(8);
        let valid = next
            .register(
                "r1".into(),
                input.clone(),
                Instant::now() + std::time::Duration::from_secs(60),
            )
            .unwrap();
        assert_eq!(
            next.resolve(&t, ApprovalDecision::AllowOriginal),
            Err(SdkError::StaleApproval)
        );
        assert_eq!(
            next.resolve(&valid, ApprovalDecision::AllowOriginal)
                .unwrap(),
            json!({"behavior":"allow","updatedInput":{"command":"pwd"}})
        );
        assert!(
            next.resolve(&valid, ApprovalDecision::AllowOriginal)
                .is_err()
        );
        assert!(next.register("r1".into(), input, Instant::now()).is_err());
    }
    #[tokio::test(start_paused = true)]
    async fn expired_approval_cannot_be_allowed() {
        let mut b = ApprovalBook::new(1);
        let t = b
            .register(
                "a".into(),
                json!({}),
                Instant::now() + std::time::Duration::from_secs(1),
            )
            .unwrap();
        tokio::time::advance(std::time::Duration::from_secs(2)).await;
        assert_eq!(
            b.resolve(&t, ApprovalDecision::AllowOriginal),
            Err(SdkError::ApprovalExpired)
        );
        assert!(b.resolve(&t, ApprovalDecision::AllowOriginal).is_err());
    }
}
