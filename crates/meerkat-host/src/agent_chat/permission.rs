//! How a conversation's permission asks are decided: the presets the composer and the
//! phone offer, and how each maps onto the provider's own settings (see
//! `docs/archive/superpowers/specs/2026-10-25-permission-mode-design.md`).
use crate::{
    domain::{CodexPermission, Permission},
    language::Locale,
    runtime::Provider,
};
use serde_json::{Value, json};

/// A choice of the mode picker; `id` is what the phone protocol names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    /// Claude asks before changes.
    Manual,
    AcceptEdits,
    Plan,
    /// Claude's classifier decides.
    Auto,
    /// Codex asks before edits outside the workspace and internet access.
    Ask,
    /// Codex's reviewer agent decides, asking only for what looks unsafe.
    AutoReview,
    /// Codex runs unsandboxed and never asks.
    FullAccess,
    /// Whatever config.toml says: Codex is given no settings of meerkat's.
    Config,
}
impl Preset {
    /// The presets of `provider`, in the order they are shown.
    pub fn of(provider: Provider) -> &'static [Preset] {
        match provider {
            Provider::Antigravity => &[Self::Manual, Self::AcceptEdits, Self::Auto, Self::Plan],
            Provider::Claude => &[Self::Manual, Self::AcceptEdits, Self::Plan, Self::Auto],
            Provider::Codex => &[Self::Ask, Self::AutoReview, Self::FullAccess, Self::Config],
        }
    }
    /// The preset of `provider` the phone names `id`.
    pub fn from_id(provider: Provider, id: &str) -> Option<Self> {
        Self::of(provider).iter().copied().find(|p| p.id() == id)
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Manual => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::Plan => "plan",
            Self::Auto => "auto",
            Self::Ask => "ask",
            Self::AutoReview => "auto_review",
            Self::FullAccess => "full_access",
            Self::Config => "config",
        }
    }
    /// Asked to confirm before it is chosen.
    pub fn risky(self) -> bool {
        self == Self::FullAccess
    }
    pub fn title(self, locale: Locale) -> &'static str {
        match self {
            Self::Manual => locale.text("Manual", "手动"),
            Self::AcceptEdits => locale.text("Accept edits", "接受编辑"),
            Self::Plan => locale.text("Plan", "规划"),
            Self::Auto => locale.text("Auto", "自动"),
            Self::Ask => locale.text("Ask for approval", "请求批准"),
            Self::AutoReview => locale.text("Approve for me", "替我批准"),
            Self::FullAccess => locale.text("Full access", "完全访问"),
            Self::Config => locale.text("Custom (config.toml)", "自定义 (config.toml)"),
        }
    }
    pub fn detail(self, locale: Locale) -> &'static str {
        match self {
            Self::Manual => locale.text("Always asks before making changes", "进行更改前始终询问"),
            Self::AcceptEdits => locale.text("Accepts all file edits", "自动接受所有文件编辑"),
            Self::Plan => locale.text(
                "Makes a plan before changing anything",
                "在进行更改前先制定计划",
            ),
            Self::Auto => locale.text(
                "Claude makes the permission decisions",
                "由 Claude 处理权限决策",
            ),
            Self::Ask => locale.text(
                "Always asks before editing outside files or using the internet",
                "编辑外部文件和使用互联网前始终先询问",
            ),
            Self::AutoReview => locale.text(
                "Asks only when an action looks unsafe",
                "仅在检测到可能不安全的操作时进行询问",
            ),
            Self::FullAccess => locale.text(
                "Full access to the computer (higher risk)",
                "完全访问计算机（风险较高）",
            ),
            Self::Config => locale.text(
                "Uses the permissions config.toml sets",
                "使用 config.toml 中定义的权限",
            ),
        }
    }
    /// Claude's permission mode.
    pub fn claude_mode(self) -> Option<&'static str> {
        Self::of(Provider::Claude)
            .contains(&self)
            .then(|| self.id())
    }
    fn antigravity_mode(self) -> Option<&'static str> {
        match self {
            Self::Manual => Some("default"),
            Self::AcceptEdits => Some("accept-edits"),
            Self::Auto => Some("auto"),
            Self::Plan => Some("plan"),
            _ => None,
        }
    }
    /// Codex's three settings: `(approvalPolicy, approvalsReviewer, sandbox type)`.
    fn codex_values(self) -> Option<(&'static str, &'static str, codex_app_server::Sandbox)> {
        use codex_app_server::Sandbox;
        match self {
            Self::Ask => Some(("on-request", "user", Sandbox::WorkspaceWrite)),
            Self::AutoReview => Some(("on-request", "auto_review", Sandbox::WorkspaceWrite)),
            Self::FullAccess => Some(("never", "user", Sandbox::DangerFullAccess)),
            _ => None,
        }
    }
    /// The settings to run under: `config` is what the thread reported with none of
    /// meerkat's, which `Config` stands for. `None` for `Config` without it.
    pub fn permission(
        self,
        provider: Provider,
        config: Option<&CodexPermission>,
    ) -> Option<Permission> {
        match provider {
            Provider::Antigravity => {
                return self
                    .antigravity_mode()
                    .map(|m| Permission::Antigravity(m.into()));
            }
            Provider::Claude => return self.claude_mode().map(|m| Permission::Claude(m.into())),
            Provider::Codex => {}
        }
        if self == Self::Config {
            return config.cloned().map(Permission::Codex);
        }
        let (policy, reviewer, sandbox) = self.codex_values()?;
        Some(Permission::Codex(CodexPermission {
            approval_policy: json!(policy),
            reviewer: reviewer.into(),
            sandbox: sandbox.policy(),
            profile: None,
        }))
    }
    /// Whether `reported` is what this preset runs under.
    pub fn matches(self, reported: &Permission, config: Option<&CodexPermission>) -> bool {
        match reported {
            Permission::Antigravity(mode) => self.antigravity_mode() == Some(mode),
            Permission::Claude(mode) => {
                // Claude Code 2.1.310 names the default mode `manual` too.
                let mode = if mode == "manual" { "default" } else { mode };
                self.claude_mode() == Some(mode)
            }
            Permission::Codex(reported) if self == Self::Config => {
                config.is_some_and(|config| same(config, reported))
            }
            Permission::Codex(reported) => {
                self.codex_values()
                    .is_some_and(|(policy, reviewer, sandbox)| {
                        reported.approval_policy == policy
                            && reported.reviewer == reviewer
                            && reported.sandbox["type"] == sandbox.policy()["type"]
                    })
            }
        }
    }
    /// The preset `reported` stands for, a named one before `Config`. Codex settings that
    /// are none of them are config.toml's own; a Claude mode with no preset, none.
    pub fn reported(reported: &Permission, config: Option<&CodexPermission>) -> Option<Self> {
        let provider = match reported {
            Permission::Antigravity(_) => Provider::Antigravity,
            Permission::Claude(_) => Provider::Claude,
            Permission::Codex(_) => Provider::Codex,
        };
        Self::of(provider)
            .iter()
            .copied()
            .find(|p| *p != Self::Config && p.matches(reported, config))
            .or((provider == Provider::Codex).then_some(Self::Config))
    }
    /// Whether managed policy (`configRequirements/read`'s `requirements`) rules this
    /// preset out. Claude has no such list.
    pub fn disallowed(self, requirements: Option<&Value>) -> bool {
        let (Some((policy, reviewer, sandbox)), Some(r)) = (self.codex_values(), requirements)
        else {
            return false;
        };
        use codex_app_server::Sandbox;
        let mode = match sandbox {
            Sandbox::ReadOnly => "read-only",
            Sandbox::WorkspaceWrite => "workspace-write",
            Sandbox::DangerFullAccess => "danger-full-access",
        };
        let excludes = |key: &str, value: &str| {
            r[key]
                .as_array()
                .is_some_and(|allowed| !allowed.iter().any(|a| a == value))
        };
        excludes("allowedApprovalPolicies", policy)
            || excludes("allowedApprovalsReviewers", reviewer)
            || excludes("allowedSandboxModes", mode)
    }
}

/// Why a mode was not put in effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionError {
    /// Managed policy rules the preset out.
    Disallowed,
    /// `Config` while a process runs that has not reported config.toml's own settings.
    ConfigUnknown,
    /// The Agent refused it, as its SDK says.
    Refused(String),
}
impl PermissionError {
    /// The stable reason code the phone protocol gives.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Disallowed => "policy_disallowed",
            Self::ConfigUnknown => "config_unknown",
            Self::Refused(_) => "permission_refused",
        }
    }
    pub fn text(&self, locale: Locale) -> String {
        match self {
            Self::Disallowed => locale
                .text(
                    "Your organization's policy does not allow this mode.",
                    "组织策略不允许这种审批方式。",
                )
                .into(),
            Self::ConfigUnknown => locale
                .text(
                    "config.toml's own settings are known once a conversation starts without settings of meerkat's; choose it before sending, or in a new conversation.",
                    "只有不带 meerkat 设置启动的会话才知道 config.toml 的设置；请在发送前或在新会话里选择它。",
                )
                .into(),
            Self::Refused(message) => format!(
                "{} {message}",
                locale.text("Could not switch the mode:", "未能切换审批方式：")
            ),
        }
    }
}

/// The same settings, whichever profile the server named.
fn same(a: &CodexPermission, b: &CodexPermission) -> bool {
    a.approval_policy == b.approval_policy && a.reviewer == b.reviewer && a.sandbox == b.sandbox
}

/// The SDK's form of Codex settings.
pub fn codex(permission: &CodexPermission) -> codex_app_server::Permission {
    codex_app_server::Permission {
        approval_policy: permission.approval_policy.clone(),
        reviewer: permission.reviewer.clone(),
        sandbox: permission.sandbox.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codex_reported(policy: &str, reviewer: &str, sandbox: Value) -> Permission {
        Permission::Codex(CodexPermission {
            approval_policy: json!(policy),
            reviewer: reviewer.into(),
            sandbox,
            profile: Some(":workspace".into()),
        })
    }

    #[test]
    fn reported_settings_map_to_their_preset_and_others_to_config() {
        // The server fills in the workspace's roots; the type is what tells presets apart.
        let workspace =
            json!({"type":"workspaceWrite","writableRoots":["/p"],"networkAccess":false});
        let ask = codex_reported("on-request", "user", workspace.clone());
        assert_eq!(Preset::reported(&ask, None), Some(Preset::Ask));
        let review = codex_reported("on-request", "auto_review", workspace.clone());
        assert_eq!(Preset::reported(&review, None), Some(Preset::AutoReview));
        let full = codex_reported("never", "user", json!({"type":"dangerFullAccess"}));
        assert_eq!(Preset::reported(&full, None), Some(Preset::FullAccess));
        let untrusted = codex_reported("untrusted", "user", workspace);
        assert_eq!(Preset::reported(&untrusted, None), Some(Preset::Config));
        let Permission::Codex(config) = &untrusted else {
            panic!()
        };
        assert!(Preset::Config.matches(&untrusted, Some(config)));
        assert!(!Preset::Config.matches(&untrusted, None));

        let claude = |mode: &str| Permission::Claude(mode.into());
        assert_eq!(
            Preset::reported(&claude("manual"), None),
            Some(Preset::Manual)
        );
        assert_eq!(Preset::reported(&claude("plan"), None), Some(Preset::Plan));
        assert_eq!(Preset::reported(&claude("dontAsk"), None), None);
    }

    #[test]
    fn presets_give_native_settings_and_config_needs_a_report() {
        assert_eq!(
            Preset::Auto.permission(Provider::Claude, None),
            Some(Permission::Claude("auto".into()))
        );
        let Some(Permission::Codex(full)) = Preset::FullAccess.permission(Provider::Codex, None)
        else {
            panic!()
        };
        assert_eq!(full.approval_policy, "never");
        assert_eq!(full.sandbox, json!({"type":"dangerFullAccess"}));
        assert!(Preset::FullAccess.matches(&Permission::Codex(full.clone()), None));
        assert_eq!(Preset::Config.permission(Provider::Codex, None), None);
        assert_eq!(
            Preset::Config.permission(Provider::Codex, Some(&full)),
            Some(Permission::Codex(full))
        );
        for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
            let presets = Preset::of(provider);
            for preset in presets {
                assert_eq!(presets.iter().filter(|p| p.id() == preset.id()).count(), 1);
            }
        }
    }

    #[test]
    fn managed_requirements_rule_out_presets_they_do_not_list() {
        let requirements = json!({"allowedApprovalsReviewers":["user"],"allowedSandboxModes":null});
        assert!(Preset::AutoReview.disallowed(Some(&requirements)));
        assert!(!Preset::Ask.disallowed(Some(&requirements)));
        let sandboxed = json!({"allowedSandboxModes":["read-only","workspace-write"]});
        assert!(Preset::FullAccess.disallowed(Some(&sandboxed)));
        assert!(!Preset::Config.disallowed(Some(&sandboxed)));
        assert!(!Preset::Auto.disallowed(Some(&sandboxed)));
        assert!(!Preset::FullAccess.disallowed(None));
    }
}
