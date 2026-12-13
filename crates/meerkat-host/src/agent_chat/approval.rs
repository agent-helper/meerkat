//! Approval choices derived from native requests, with explicit persistence scope.
use crate::{language::Locale, runtime::Provider};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalChoice {
    Once(bool),
    Codex(codex_app_server::ApprovalDecision),
    Claude(claude_code_sdk::ApprovalDecision),
}
impl From<bool> for ApprovalChoice {
    fn from(allow: bool) -> Self {
        Self::Once(allow)
    }
}

impl ApprovalChoice {
    /// Whether choosing it lets the request go ahead (once or by a rule), rather than deny
    /// or cancel it.
    pub fn approves(&self) -> bool {
        use codex_app_server::ApprovalDecision as Codex;
        match self {
            Self::Once(allow) => *allow,
            Self::Codex(Codex::Decline | Codex::Cancel) => false,
            Self::Codex(Codex::ApplyNetworkPolicyAmendment {
                network_policy_amendment,
            }) => network_policy_amendment["action"] != "deny",
            Self::Codex(_) => true,
            Self::Claude(claude_code_sdk::ApprovalDecision::Deny { .. }) => false,
            Self::Claude(_) => true,
        }
    }
}

/// Whether a pending request of `tool` asks the user questions: Claude's `AskUserQuestion`,
/// Codex's `item/tool/requestUserInput` (the adapter names its request by its method).
/// It is answered with answers (`Command::Answer`), never with a decision.
pub fn asks_questions(tool: &str) -> bool {
    matches!(tool, "AskUserQuestion" | "item/tool/requestUserInput")
}

pub struct ApprovalOption {
    pub choice: ApprovalChoice,
    pub label: &'static str,
    pub detail: String,
}

/// The decisions pending request `tool` offers; none for questions, which take answers.
pub fn options(
    provider: Provider,
    tool: &str,
    request: &Value,
    locale: Locale,
) -> Vec<ApprovalOption> {
    let mut result = Vec::new();
    if asks_questions(tool) {
        return result;
    }
    match provider {
        Provider::Antigravity => {
            if crate::adapters::antigravity::once_option(request, true).is_some() {
                result.push(ApprovalOption {
                    choice: ApprovalChoice::Once(true),
                    label: locale.text("Allow once", "允许本次"),
                    detail: String::new(),
                });
            }
            result.push(ApprovalOption {
                choice: ApprovalChoice::Once(false),
                label: locale.text("Deny", "拒绝"),
                detail: String::new(),
            });
        }
        Provider::Codex => {
            use codex_app_server::ApprovalDecision::*;
            for decision in codex_app_server::approval_decisions(tool, request) {
                let (label, detail) = match &decision {
                    Accept => (locale.text("Allow once", "允许本次"), String::new()),
                    AcceptForSession => (
                        locale.text("Allow for session", "本会话允许"),
                        request["grantRoot"].as_str().unwrap_or_default().to_owned(),
                    ),
                    AcceptWithExecpolicyAmendment {
                        execpolicy_amendment,
                    } => (
                        locale.text("Always allow this rule", "始终允许此规则"),
                        serde_json::to_string(execpolicy_amendment).unwrap_or_default(),
                    ),
                    ApplyNetworkPolicyAmendment {
                        network_policy_amendment,
                    } => (
                        if network_policy_amendment["action"] == "deny" {
                            locale.text("Remember network denial", "记住网络拒绝规则")
                        } else {
                            locale.text("Always allow this host", "始终允许此主机")
                        },
                        network_policy_amendment.to_string(),
                    ),
                    Decline => (locale.text("Deny", "拒绝"), String::new()),
                    Cancel => (locale.text("Cancel", "取消"), String::new()),
                    // Never listed: questions offer no decision (see above).
                    Answers(_) => continue,
                };
                result.push(ApprovalOption {
                    choice: ApprovalChoice::Codex(decision),
                    label,
                    detail,
                });
            }
        }
        Provider::Claude => {
            result.push(ApprovalOption {
                choice: ApprovalChoice::Once(true),
                label: locale.text("Allow once", "允许本次"),
                detail: String::new(),
            });
            for updates in claude_code_sdk::permission_options(request) {
                let label = match updates[0]["destination"].as_str() {
                    Some("session" | "cliArg") => locale.text("Allow for session", "本会话允许"),
                    Some("localSettings") => {
                        locale.text("Always allow · local project", "始终允许 · 本地项目")
                    }
                    Some("projectSettings") => {
                        locale.text("Always allow · shared project", "始终允许 · 共享项目")
                    }
                    Some("userSettings") => {
                        locale.text("Always allow · user", "始终允许 · 用户范围")
                    }
                    _ => continue,
                };
                let detail = serde_json::to_string_pretty(&updates).unwrap_or_default();
                result.push(ApprovalOption {
                    choice: ApprovalChoice::Claude(
                        claude_code_sdk::ApprovalDecision::AllowWithPermissions { updates },
                    ),
                    label,
                    detail,
                });
            }
            result.push(ApprovalOption {
                choice: ApprovalChoice::Once(false),
                label: locale.text("Deny", "拒绝"),
                detail: String::new(),
            });
        }
    }
    result
}
