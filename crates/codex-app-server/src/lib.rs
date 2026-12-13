//! Minimal Codex app-server client over a private stdio child or the shared daemon socket.
//! No GUI, account discovery or runtime download.
mod client;
pub mod codec;
pub mod command;
mod daemon;
mod error;
mod monitor;
mod options;
mod process;
mod query;
mod session;
mod wire;

pub use client::{Client, Events};
pub use error::SdkError;
pub use monitor::{DaemonThread, MonitorEvent, MonitorEvents, ThreadStatus, monitor};
pub use options::{CliOptions, Limits, Permission, Sandbox, Transport};
pub use query::Query;
pub use wire::{
    ApprovalDecision, ApprovalToken, Event, ExitSummary, RequestId, approval_decisions,
};
