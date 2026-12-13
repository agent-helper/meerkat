use crate::{InstancePaths, ServiceError, io};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::PathBuf;

/// Proof that this process is the only running Host of an instance.
pub struct InstanceGuard {
    _file: File,
    endpoint: PathBuf,
}

impl InstanceGuard {
    /// `None` when another live process already holds `host.lock`.
    pub fn acquire(paths: &InstancePaths) -> Result<Option<Self>, ServiceError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&paths.host_lock)
            .map_err(io(format!("Cannot open {}", paths.host_lock.display())))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                _file: file,
                endpoint: paths.endpoint.clone(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(io(format!(
                "Cannot lock {}",
                paths.host_lock.display()
            ))(error)),
        }
        // Never unlink the lock file: another process could lock a replacement inode
        // while the original is still held. Closing the handle releases it.
    }

    /// Removes a socket left by a crashed Host. Only the lock holder may do this, and
    /// only for a socket owned by this user; anything else at the path is reported.
    #[cfg(unix)]
    pub fn clear_stale_endpoint(&self) -> Result<(), ServiceError> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = match std::fs::symlink_metadata(&self.endpoint) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(io(format!("Cannot inspect {}", self.endpoint.display()))(
                    error,
                ));
            }
        };
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        if !meta.file_type().is_socket() || meta.uid() != uid {
            return Err(ServiceError::ForeignEndpoint(self.endpoint.clone()));
        }
        match std::fs::remove_file(&self.endpoint) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io(format!(
                "Cannot remove {}",
                self.endpoint.display()
            ))(error)),
            _ => Ok(()),
        }
    }

    /// Named pipes vanish with their last handle; nothing is left to clean.
    #[cfg(windows)]
    pub fn clear_stale_endpoint(&self) -> Result<(), ServiceError> {
        Ok(())
    }

    pub fn endpoint(&self) -> &std::path::Path {
        &self.endpoint
    }
}
