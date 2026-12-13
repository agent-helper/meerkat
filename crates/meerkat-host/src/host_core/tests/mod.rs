//! The Host's behaviour, driven as its clients drive it, by protocol requests through
//! [`HostCore::apply`] (see `fixtures`), and by [`Input`]s for what the Host's own work
//! reports back.

use super::*;
use std::path::Path;

mod agent_chat;
mod agent_history;
mod attention;
mod client_context;
mod client_deferred;
mod client_details;
mod client_management;
mod client_operations;
mod client_read_model;
mod control;
mod external_view;
pub(crate) mod fixtures;
mod followed_transcripts;
mod integration;
mod list_watch;
mod maintenance;
mod management;
mod phone_wire;
mod projection;
mod projects;
mod publication;
mod queue;
mod remote;
mod remote_catalog;
mod runtime;
mod session_link;
mod view;
mod worktrees;
