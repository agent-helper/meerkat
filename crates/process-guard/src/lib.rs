//! Windows process-tree ownership shared by runtime probes and both Agent SDKs.
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Job;
