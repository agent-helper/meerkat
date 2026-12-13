//! Minimal Claude stdio control client. See UPSTREAM.md for scope and provenance.
pub mod codec;
mod error;
mod events;
mod options;
mod wire;
pub use error::SdkError;
pub use events::{ApprovalDecision, ApprovalToken, Event, ExitSummary};
pub use options::{CliOptions, ConfigScope, Limits};
mod approval;
mod client;
pub mod command;
mod control;
mod process;
mod session;
pub use client::Client;

pub use approval::permission_options;
