use super::{ProtocolError, Provider, validate_text};
use crate::v1 as pb;
use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroU16;

/// User-configured runtime overrides. Missing map entries are untouched in a patch;
/// an entry with `None` explicitly restores automatic discovery.
pub type RuntimePaths = BTreeMap<Provider, Option<String>>;

fn decode_paths(paths: Vec<pb::RuntimePath>) -> Result<RuntimePaths, ProtocolError> {
    let mut result = BTreeMap::new();
    for path in paths {
        let provider = Provider::try_from(path.provider)?;
        if let Some(value) = &path.path {
            validate_text(value, "runtime_path", 4096)?;
        }
        if result.insert(provider, path.path).is_some() {
            return Err(ProtocolError::InvalidField("duplicate_runtime_provider"));
        }
    }
    Ok(result)
}

fn encode_paths(paths: RuntimePaths) -> Vec<pb::RuntimePath> {
    paths
        .into_iter()
        .map(|(provider, path)| pb::RuntimePath {
            provider: pb::Provider::from(provider) as i32,
            path,
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerDirectAddress {
    pub host: String,
    pub port: u16,
}
impl TryFrom<pb::PeerDirectAddress> for PeerDirectAddress {
    type Error = ProtocolError;
    fn try_from(v: pb::PeerDirectAddress) -> Result<Self, Self::Error> {
        validate_text(&v.host, "peer_host", 253)?;
        let port = u16::try_from(v.port).map_err(|_| ProtocolError::InvalidField("peer_port"))?;
        if port == 0 {
            return Err(ProtocolError::InvalidField("peer_port"));
        }
        Ok(Self { host: v.host, port })
    }
}
impl From<PeerDirectAddress> for pb::PeerDirectAddress {
    fn from(v: PeerDirectAddress) -> Self {
        Self {
            host: v.host,
            port: v.port.into(),
        }
    }
}
fn decode_relay_qad(
    config: pb::RelayQadConfig,
) -> Result<BTreeMap<String, NonZeroU16>, ProtocolError> {
    if config.ports.len() > 4 {
        return Err(ProtocolError::InvalidField("relay_qad_ports"));
    }
    let mut ports = BTreeMap::new();
    for entry in config.ports {
        validate_text(&entry.relay_url, "relay_qad_url", 512)?;
        let port = u16::try_from(entry.udp_port)
            .ok()
            .and_then(NonZeroU16::new)
            .ok_or(ProtocolError::InvalidField("relay_qad_port"))?;
        if ports.insert(entry.relay_url, port).is_some() {
            return Err(ProtocolError::InvalidField("duplicate_relay_qad_url"));
        }
    }
    Ok(ports)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerConnectivitySettings {
    pub bind_address: String,
    pub advertised_addresses: Vec<PeerDirectAddress>,
    pub relay_urls: Vec<String>,
    pub automatic_port_mapping: bool,
    /// Absent preserves existing ports for retained routes; present and empty clears them.
    pub relay_qad: Option<BTreeMap<String, NonZeroU16>>,
}
impl TryFrom<pb::PeerConnectivitySettings> for PeerConnectivitySettings {
    type Error = ProtocolError;
    fn try_from(v: pb::PeerConnectivitySettings) -> Result<Self, Self::Error> {
        validate_text(&v.bind_address, "peer_bind_address", 128)?;
        if v.advertised_addresses.len() > 8
            || v.relay_urls.len() > 4
            || v.relay_urls.iter().any(|u| u.len() > 512)
        {
            return Err(ProtocolError::InvalidField("peer_candidates"));
        }
        Ok(Self {
            bind_address: v.bind_address,
            advertised_addresses: v
                .advertised_addresses
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            relay_urls: v.relay_urls,
            automatic_port_mapping: v.automatic_port_mapping,
            relay_qad: v.relay_qad.map(decode_relay_qad).transpose()?,
        })
    }
}
impl From<PeerConnectivitySettings> for pb::PeerConnectivitySettings {
    fn from(v: PeerConnectivitySettings) -> Self {
        Self {
            bind_address: v.bind_address,
            advertised_addresses: v.advertised_addresses.into_iter().map(Into::into).collect(),
            relay_urls: v.relay_urls,
            automatic_port_mapping: v.automatic_port_mapping,
            relay_qad: v.relay_qad.map(|ports| pb::RelayQadConfig {
                ports: ports
                    .into_iter()
                    .map(|(relay_url, udp_port)| pb::RelayQadPort {
                        relay_url,
                        udp_port: udp_port.get().into(),
                    })
                    .collect(),
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSettings {
    pub default_provider: Provider,
    pub runtime_paths: RuntimePaths,
    pub remote_enabled: bool,
    pub hide_claude_imports: bool,
    pub peer_connectivity: Option<PeerConnectivitySettings>,
}

impl TryFrom<pb::HostSettings> for HostSettings {
    type Error = ProtocolError;

    fn try_from(value: pb::HostSettings) -> Result<Self, Self::Error> {
        Ok(Self {
            default_provider: Provider::try_from(value.default_provider)?,
            runtime_paths: decode_paths(value.runtime_paths)?,
            remote_enabled: value.remote_enabled,
            hide_claude_imports: value.hide_claude_imports,
            peer_connectivity: value.peer_connectivity.map(TryInto::try_into).transpose()?,
        })
    }
}

impl From<HostSettings> for pb::HostSettings {
    fn from(value: HostSettings) -> Self {
        Self {
            default_provider: pb::Provider::from(value.default_provider) as i32,
            runtime_paths: encode_paths(value.runtime_paths),
            remote_enabled: value.remote_enabled,
            hide_claude_imports: value.hide_claude_imports,
            peer_connectivity: value.peer_connectivity.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostSettingsPatch {
    pub default_provider: Option<Provider>,
    pub runtime_paths: RuntimePaths,
    pub remote_enabled: Option<bool>,
    pub hide_claude_imports: Option<bool>,
    pub peer_connectivity: Option<PeerConnectivitySettings>,
}

impl TryFrom<pb::HostSettingsPatch> for HostSettingsPatch {
    type Error = ProtocolError;

    fn try_from(value: pb::HostSettingsPatch) -> Result<Self, Self::Error> {
        let patch = Self {
            default_provider: value.default_provider.map(Provider::try_from).transpose()?,
            runtime_paths: decode_paths(value.runtime_paths)?,
            remote_enabled: value.remote_enabled,
            hide_claude_imports: value.hide_claude_imports,
            peer_connectivity: value.peer_connectivity.map(TryInto::try_into).transpose()?,
        };
        if patch.default_provider.is_none()
            && patch.runtime_paths.is_empty()
            && patch.remote_enabled.is_none()
            && patch.hide_claude_imports.is_none()
            && patch.peer_connectivity.is_none()
        {
            return Err(ProtocolError::InvalidField("empty_settings_patch"));
        }
        Ok(patch)
    }
}

impl From<HostSettingsPatch> for pb::HostSettingsPatch {
    fn from(value: HostSettingsPatch) -> Self {
        Self {
            default_provider: value.default_provider.map(|p| pb::Provider::from(p) as i32),
            runtime_paths: encode_paths(value.runtime_paths),
            remote_enabled: value.remote_enabled,
            hide_claude_imports: value.hide_claude_imports,
            peer_connectivity: value.peer_connectivity.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationFailure {
    pub code: String,
    pub message: String,
}

impl TryFrom<pb::Failure> for OperationFailure {
    type Error = ProtocolError;

    fn try_from(value: pb::Failure) -> Result<Self, Self::Error> {
        validate_text(&value.code, "failure_code", 256)?;
        Ok(Self {
            code: value.code,
            message: value.message,
        })
    }
}

impl From<OperationFailure> for pb::Failure {
    fn from(value: OperationFailure) -> Self {
        Self {
            code: value.code,
            message: value.message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSettingsSnapshot {
    pub revision: u64,
    pub effective: HostSettings,
    pub pending: Option<HostSettings>,
    pub error: Option<OperationFailure>,
}

impl TryFrom<pb::HostSettingsSnapshot> for HostSettingsSnapshot {
    type Error = ProtocolError;

    fn try_from(value: pb::HostSettingsSnapshot) -> Result<Self, Self::Error> {
        Ok(Self {
            revision: value.revision,
            effective: value
                .effective
                .ok_or(ProtocolError::InvalidField("effective_settings"))?
                .try_into()?,
            pending: value.pending.map(HostSettings::try_from).transpose()?,
            error: value.error.map(OperationFailure::try_from).transpose()?,
        })
    }
}

impl From<HostSettingsSnapshot> for pb::HostSettingsSnapshot {
    fn from(value: HostSettingsSnapshot) -> Self {
        Self {
            revision: value.revision,
            effective: Some(value.effective.into()),
            pending: value.pending.map(Into::into),
            error: value.error.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsUpdateOutcome {
    Applied { revision: u64 },
    RestartRequired { revision: u64, fields: Vec<String> },
}

impl TryFrom<pb::SettingsUpdateResult> for SettingsUpdateOutcome {
    type Error = ProtocolError;

    fn try_from(value: pb::SettingsUpdateResult) -> Result<Self, Self::Error> {
        match pb::SettingsDisposition::try_from(value.disposition) {
            Ok(pb::SettingsDisposition::Applied) if value.pending_fields.is_empty() => {
                Ok(Self::Applied {
                    revision: value.revision,
                })
            }
            Ok(pb::SettingsDisposition::RestartRequired) if !value.pending_fields.is_empty() => {
                let mut seen = HashSet::new();
                for field in &value.pending_fields {
                    validate_text(field, "pending_field", 256)?;
                    if !seen.insert(field.as_str()) {
                        return Err(ProtocolError::InvalidField("duplicate_pending_field"));
                    }
                }
                Ok(Self::RestartRequired {
                    revision: value.revision,
                    fields: value.pending_fields,
                })
            }
            _ => Err(ProtocolError::InvalidField("settings_disposition")),
        }
    }
}

impl From<SettingsUpdateOutcome> for pb::SettingsUpdateResult {
    fn from(value: SettingsUpdateOutcome) -> Self {
        match value {
            SettingsUpdateOutcome::Applied { revision } => Self {
                revision,
                disposition: pb::SettingsDisposition::Applied as i32,
                pending_fields: vec![],
            },
            SettingsUpdateOutcome::RestartRequired { revision, fields } => Self {
                revision,
                disposition: pb::SettingsDisposition::RestartRequired as i32,
                pending_fields: fields,
            },
        }
    }
}
