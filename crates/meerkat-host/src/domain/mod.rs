use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_APPROVAL: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptContext {
    pub session_id: String,
    pub attempt: u64,
}
/// Host identifier; contains no native control request ID or generation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ApprovalId(u64);
impl ApprovalId {
    pub(crate) fn allocate() -> Self {
        Self(NEXT_APPROVAL.fetch_add(1, Ordering::Relaxed))
    }
}
/// The user's answers to the questions an Agent asks, whatever the Agent: each question
/// by its key (Claude's question text, Codex's question id) with the labels of the options
/// picked or the user's own words, in the order the Agent asked them.
pub type Answers = Vec<(String, Vec<String>)>;
/// How a session's permission asks are decided, as its provider last reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permission {
    /// Antigravity ACP session mode ID.
    Antigravity(String),
    /// Claude Code's permission mode: `default`, `acceptEdits`, `plan`, `auto`, ...
    Claude(String),
    Codex(CodexPermission),
}
/// Codex's three settings, in the app-server protocol's own values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexPermission {
    /// `AskForApproval`: `"untrusted"`, `"on-request"`, `"never"` or `{"granular":{..}}`.
    pub approval_policy: Value,
    /// `ApprovalsReviewer`: `user`, `auto_review` or `guardian_subagent`.
    pub reviewer: String,
    /// `SandboxPolicy`, as `turn/start` takes it.
    pub sandbox: Value,
    /// `activePermissionProfile.id`, when the server names one.
    pub profile: Option<String>,
}
/// A model an Agent offers, as its own list names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelOption {
    /// What the Agent takes to run it: Claude's `value` (`default`, `opus`, a full id),
    /// Codex's `model`.
    pub id: String,
    pub name: String,
    pub description: String,
    /// The model id the Agent reports while it runs this one (Claude's `resolvedModel`),
    /// when that is not `id` itself.
    pub resolved: Option<String>,
    /// The reasoning effort levels it takes, in the Agent's order; none when it takes none.
    pub efforts: Vec<String>,
    /// What the Agent runs when none is chosen: Claude's `default`, Codex's `isDefault`.
    pub default: bool,
}
impl ModelOption {
    /// Whether the Agent reporting `model` runs this option.
    pub fn runs(&self, model: &str) -> bool {
        self.id == model || self.resolved.as_deref() == Some(model)
    }
}
#[derive(Debug, Clone)]
pub enum ProviderEvent {
    Message {
        context: AttemptContext,
        provider: &'static str,
        payload: Value,
    },
    ApprovalRequested {
        context: AttemptContext,
        id: ApprovalId,
        tool_name: String,
        input: Value,
        /// Complete native request, including permission suggestions and scope hints.
        request: Value,
    },
    ApprovalCancelled {
        context: AttemptContext,
        id: ApprovalId,
        expired: bool,
    },
    TurnResult {
        context: AttemptContext,
        provider: &'static str,
        payload: Value,
    },
    /// A turn the attempt did not start runs, which it follows until that turn's
    /// `TurnResult`: on a session other clients share (Codex's daemon), one of them started
    /// it; Claude Code starts one of its own when a background task wakes it.
    TurnFollowed {
        context: AttemptContext,
        /// When that turn started, if the agent said.
        started_at: Option<std::time::SystemTime>,
    },
    SteerResult {
        context: AttemptContext,
        id: String,
        error: Option<String>,
    },
    /// A message written into the running turn (Claude's steered input) that a stop
    /// dropped before the Agent read it.
    InputWithdrawn {
        context: AttemptContext,
        /// The uuid the Agent's SDK gave it when it was written.
        id: String,
    },
    /// The session's permission settings, when it reports them first and on every change.
    PermissionChanged {
        context: AttemptContext,
        permission: Permission,
    },
    /// The model the session runs, by the Agent's own id, when it reports it first and on
    /// every change.
    ModelChanged {
        context: AttemptContext,
        model: String,
    },
    /// The reasoning effort the session runs at, when it reports it; `None` under a model
    /// that takes none, or with none set.
    EffortChanged {
        context: AttemptContext,
        effort: Option<String>,
    },
    ProcessExited {
        context: AttemptContext,
        code: Option<i32>,
        forced: bool,
    },
    Failure {
        context: AttemptContext,
        message: String,
    },
}
