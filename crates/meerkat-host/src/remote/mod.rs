//! Remote pairing: lets a phone on the local network control this computer.

pub(crate) mod addresses;
pub mod attachments;
pub mod catalog;
pub mod cloud_claim;
pub mod control;
pub mod delta;
pub mod devices;
pub mod identity;
pub mod images;
mod managed;
pub mod mobile;
pub mod peer;
pub mod protocol;
mod server;
pub mod updates;

use std::path::{Path, PathBuf};

pub use identity::{HostIdentity, computer_name};
pub use server::{
    PairingView, PeerListenerInfo, RemoteCommand, RemoteError, RemoteErrorKind, RemoteEvent,
    RemoteHandle, RemoteOptions, spawn,
};

pub fn key_path(config_dir: &Path) -> PathBuf {
    config_dir.join("remote").join("host-key.pem")
}

pub fn devices_path(config_dir: &Path) -> PathBuf {
    config_dir.join("remote").join("devices.json")
}

pub(crate) use server::{InvitationReply, peer_worker_failed};
