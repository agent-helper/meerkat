use thiserror::Error;

/// Deliberately excludes wire payloads, stderr, environment and credential details.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SdkError {
    #[error("invalid CLI options")]
    InvalidOptions,
    #[error("could not spawn CLI")]
    Spawn,
    #[error("invalid CLI protocol")]
    Protocol,
    #[error("frame exceeds configured limit")]
    FrameTooLarge,
    #[error("unsupported control request")]
    UnsupportedControl,
    #[error("control request timed out")]
    ControlTimeout,
    #[error("approval expired")]
    ApprovalExpired,
    #[error("approval is no longer valid")]
    StaleApproval,
    #[error("a turn is already active")]
    Busy,
    #[error("bounded queue capacity exceeded")]
    Backpressure,
    #[error("client is closed")]
    Closed,
    #[error("CLI process exited")]
    ChildExited,
    #[error("CLI rejected a control request")]
    ControlRejected,
    /// A steer while no turn runs: nothing was written.
    #[error("no turn is running")]
    NotRunning,
    #[error("CLI I/O failed")]
    Io,
}
