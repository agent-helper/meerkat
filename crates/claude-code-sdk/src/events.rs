use crate::SdkError;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ApprovalToken {
    pub request_id: String,
    pub generation: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
    AllowOriginal,
    /// Apply an exact group returned by `permission_options` for this request.
    AllowWithPermissions {
        updates: Vec<Value>,
    },
    Deny {
        message: String,
    },
    /// Answers for an `AskUserQuestion` request, keyed by the question text. Sent as
    /// the original input plus `answers`. `ControlRejected` for any other tool.
    Answer(serde_json::Map<String, Value>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSummary {
    pub code: Option<i32>,
    pub forced: bool,
}
#[derive(Debug, Clone)]
pub enum Event {
    Message(Value),
    /// The CLI started a turn of its own (a background task woke it); its `result` ends it.
    TurnStarted,
    /// A `result` after which the CLI at once runs another turn, for a message written
    /// while this one ran. The session stays busy.
    ResultContinued(Value),
    /// A written message an interrupt dropped before the CLI started it. It may be one sent
    /// with `send_*`, whose uuid the caller never received: callers ignore uuids they do
    /// not know.
    Withdrawn {
        uuid: String,
    },
    /// Everything written meanwhile was cancelled with no turn running: the session is idle
    /// again and no result follows.
    Idle,
    Approval {
        token: ApprovalToken,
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
