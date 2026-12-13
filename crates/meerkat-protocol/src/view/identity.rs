use super::{ProtocolError, validate_text};
use crate::v1 as pb;

/// Persistent identity of a Host, independent of its address, name and process.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostId(String);

impl HostId {
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        validate_text(&value, "host_id", 256)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identity of one Host run. It changes after a restart; it is not the persistent Host ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Epoch(String);

impl Epoch {
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        validate_text(&value, "epoch", 256)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolRevision(pub u32);

impl ProtocolRevision {
    pub const CURRENT: Self = Self(3);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostIdentity {
    pub host_id: HostId,
    pub epoch: Epoch,
    pub protocol_revision: ProtocolRevision,
    pub service_version: String,
    /// The process of this run, like the epoch changed by a restart; shown, never an identity.
    pub process_id: Option<u32>,
    /// The Host machine's operating system and its version ("macOS" / "26.1"), shown only;
    /// absent where the Host could not read them. Never a capability check.
    pub os_name: Option<String>,
    pub os_version: Option<String>,
    /// The Host's own config folder as a display string, for a client to show and copy;
    /// no promise about what is inside.
    pub config_dir: Option<String>,
}

impl HostIdentity {
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_revision != ProtocolRevision::CURRENT {
            return Err(ProtocolError::RevisionMismatch {
                requested: self.protocol_revision.0,
                supported: ProtocolRevision::CURRENT.0,
            });
        }
        validate_text(&self.service_version, "service_version", 128)?;
        if let Some(name) = &self.os_name {
            validate_text(name, "os_name", 128)?;
        }
        if let Some(version) = &self.os_version {
            validate_text(version, "os_version", 128)?;
        }
        if let Some(dir) = &self.config_dir {
            validate_text(dir, "config_dir", 4096)?;
        }
        Ok(())
    }
}

impl TryFrom<pb::HostIdentity> for HostIdentity {
    type Error = ProtocolError;

    fn try_from(value: pb::HostIdentity) -> Result<Self, Self::Error> {
        let identity = Self {
            host_id: HostId::new(value.host_id)?,
            epoch: Epoch::new(value.epoch)?,
            protocol_revision: ProtocolRevision(value.protocol_revision),
            service_version: value.service_version,
            process_id: value.process_id,
            os_name: value.os_name,
            os_version: value.os_version,
            config_dir: value.config_dir,
        };
        identity.validate()?;
        Ok(identity)
    }
}

impl From<HostIdentity> for pb::HostIdentity {
    fn from(value: HostIdentity) -> Self {
        Self {
            host_id: value.host_id.0,
            epoch: value.epoch.0,
            protocol_revision: value.protocol_revision.0,
            service_version: value.service_version,
            process_id: value.process_id,
            os_name: value.os_name,
            os_version: value.os_version,
            config_dir: value.config_dir,
        }
    }
}
