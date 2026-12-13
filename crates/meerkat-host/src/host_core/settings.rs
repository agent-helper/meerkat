//! The settings the Host keeps: which Agent new conversations use, where the Agents'
//! runtimes are, remote control, and Codex's own.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, num::NonZeroU16, path::Path};
use url::Url;

use crate::storage::FILE;

/// Settings only Codex has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CodexConfig {
    /// Hide Codex threads that are untouched copies of listed Claude Code sessions.
    pub hide_claude_imports: bool,
}

/// Remote control settings for the Host peer endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteConfig {
    pub enabled: bool,
    /// No endpoint has been configured when this is absent.
    pub peer: Option<PeerConfig>,
}

/// Persisted public endpoint hints. Private endpoint keys live in remote storage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerDirectAddress {
    pub host: String,
    pub port: u16,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerConfig {
    pub bind_address: std::net::SocketAddr,
    #[serde(default)]
    pub advertised_addresses: Vec<PeerDirectAddress>,
    #[serde(default)]
    pub relay_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub relay_qad_ports: BTreeMap<Url, NonZeroU16>,
    #[serde(default)]
    pub automatic_port_mapping: bool,
}
impl Default for PeerConfig {
    fn default() -> Self {
        let port = meerkat_connectivity::default_host_udp_port();
        Self {
            bind_address: format!("0.0.0.0:{port}")
                .parse()
                .expect("literal UDP address"),
            advertised_addresses: Vec::new(),
            relay_urls: Vec::new(),
            relay_qad_ports: BTreeMap::new(),
            automatic_port_mapping: false,
        }
    }
}
impl PeerConfig {
    pub fn candidates(&self) -> Result<meerkat_connectivity::candidates::PeerCandidates, String> {
        use meerkat_connectivity::{
            EndpointId,
            candidates::{DirectAddress, PeerCandidates},
        };
        let candidates = PeerCandidates {
            endpoint_id: EndpointId::from_bytes(&[0; 32]).map_err(|e| e.to_string())?,
            addresses: self
                .advertised_addresses
                .iter()
                .map(|a| DirectAddress::new(a.host.clone(), a.port))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?,
            relay_urls: self
                .relay_urls
                .iter()
                .map(|u| u.parse())
                .collect::<Result<_, _>>()
                .map_err(|_| "Invalid relay URL".to_string())?,
        };
        candidates.validate().map_err(|e| e.to_string())?;
        if self
            .relay_qad_ports
            .keys()
            .any(|url| !candidates.relay_urls.contains(url))
        {
            return Err("QAD port requires a configured relay URL".into());
        }
        Ok(candidates)
    }
    pub fn connectivity(&self) -> Result<meerkat_connectivity::ConnectivityConfig, String> {
        let (candidates, relay_qad_ports) = self.effective_routes_with_default(
            option_env!("MEERKAT_DEFAULT_RELAY_URL"),
            option_env!("MEERKAT_DEFAULT_RELAY_QAD_PORT"),
        )?;
        // Feature unification may add the test-only CA field to ConnectivityConfig.
        #[allow(clippy::needless_update)]
        Ok(meerkat_connectivity::ConnectivityConfig {
            bind_addr: self.bind_address,
            advertised_addrs: candidates
                .addresses
                .iter()
                .map(|a| {
                    if a.host().contains(':') {
                        format!("[{}]:{}", a.host(), a.port())
                    } else {
                        format!("{}:{}", a.host(), a.port())
                    }
                })
                .collect(),
            relay_urls: candidates.relay_urls,
            relay_qad_ports,
            automatic_port_mapping: self.automatic_port_mapping,
            ..Default::default()
        })
    }
    pub(crate) fn effective_candidates(
        &self,
    ) -> Result<meerkat_connectivity::candidates::PeerCandidates, String> {
        Ok(self
            .effective_routes_with_default(
                option_env!("MEERKAT_DEFAULT_RELAY_URL"),
                option_env!("MEERKAT_DEFAULT_RELAY_QAD_PORT"),
            )?
            .0)
    }
    fn effective_routes_with_default(
        &self,
        default_relay_url: Option<&str>,
        default_relay_qad_port: Option<&str>,
    ) -> Result<
        (
            meerkat_connectivity::candidates::PeerCandidates,
            BTreeMap<Url, NonZeroU16>,
        ),
        String,
    > {
        let mut candidates = self.candidates()?;
        let mut relay_qad_ports = self.relay_qad_ports.clone();
        // Explicit self-hosted routes and loopback listeners keep their saved policy.
        if !self.bind_address.ip().is_loopback()
            && candidates.addresses.is_empty()
            && candidates.relay_urls.is_empty()
            && let Some(url) = default_relay_url.filter(|url| !url.is_empty())
        {
            let invalid =
                || "Invalid MEERKAT_DEFAULT_RELAY_URL: expected an HTTPS root URL".to_string();
            let parsed: Url = url.parse().map_err(|_| invalid())?;
            candidates.relay_urls.push(parsed.clone());
            candidates.validate().map_err(|_| invalid())?;
            if let Some(port) = parse_default_relay_qad_port(default_relay_qad_port)? {
                relay_qad_ports.insert(parsed, port);
            }
        }
        Ok((candidates, relay_qad_ports))
    }
    pub fn project(&self) -> meerkat_protocol::view::PeerConnectivitySettings {
        meerkat_protocol::view::PeerConnectivitySettings {
            bind_address: self.bind_address.to_string(),
            advertised_addresses: self
                .advertised_addresses
                .iter()
                .map(|a| meerkat_protocol::view::PeerDirectAddress {
                    host: a.host.clone(),
                    port: a.port,
                })
                .collect(),
            relay_urls: self.relay_urls.clone(),
            relay_qad: Some(
                self.relay_qad_ports
                    .iter()
                    .map(|(url, &port)| (url.to_string(), port))
                    .collect(),
            ),
            automatic_port_mapping: self.automatic_port_mapping,
        }
    }
    pub fn from_wire(
        value: meerkat_protocol::view::PeerConnectivitySettings,
        previous: Option<&Self>,
    ) -> Result<Self, String> {
        let mut relay_qad_ports = BTreeMap::new();
        let keep_existing_qad_ports = value.relay_qad.is_none();
        if let Some(ports) = value.relay_qad {
            for (relay, port) in ports {
                let relay: Url = relay
                    .parse()
                    .map_err(|_| "Invalid QAD relay URL".to_string())?;
                if relay_qad_ports.insert(relay, port).is_some() {
                    return Err("Duplicate QAD relay URL".into());
                }
            }
        }
        let mut config = Self {
            bind_address: value
                .bind_address
                .parse()
                .map_err(|_| "Invalid UDP bind address".to_string())?,
            advertised_addresses: value
                .advertised_addresses
                .into_iter()
                .map(|a| PeerDirectAddress {
                    host: a.host,
                    port: a.port,
                })
                .collect(),
            relay_urls: value.relay_urls,
            relay_qad_ports,
            automatic_port_mapping: value.automatic_port_mapping,
        };
        let candidates = config.candidates()?;
        if keep_existing_qad_ports && let Some(previous) = previous {
            config.relay_qad_ports.extend(
                previous
                    .relay_qad_ports
                    .iter()
                    .filter(|(url, _)| candidates.relay_urls.contains(url))
                    .map(|(url, &port)| (url.clone(), port)),
            );
        }
        Ok(config)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostSettings {
    /// The Agent new conversations use.
    pub chat_agent: crate::runtime::Provider,
    /// Runtimes the user chose, by Agent.
    pub runtime_paths: crate::runtime::RuntimePaths,
    /// Runtimes last found, by Agent, tried first next time.
    pub runtime_cache: crate::runtime::RuntimePaths,
    pub remote: RemoteConfig,
    pub codex: CodexConfig,
}

impl HostSettings {
    /// Reads the persisted settings, initializing a new database with defaults.
    pub fn load(config_dir: &Path) -> Result<Self, String> {
        crate::storage::read(&config_dir.join(FILE), |tx| {
            let json: String = tx
                .query_row(
                    "SELECT settings FROM host_settings WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .map_err(crate::storage::sql)?;
            Self::decode(json.as_bytes())
        })
    }

    fn decode(bytes: &[u8]) -> Result<Self, String> {
        let settings: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("Invalid host settings: {e}"))?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(peer) = &self.remote.peer {
            peer.candidates()?;
        }
        Ok(())
    }
    /// Writes a complete settings record in a single transaction.
    pub fn save(&self, config_dir: &Path) -> Result<(), String> {
        self.validate()?;
        crate::storage::write(&config_dir.join(FILE), |tx| self.store(tx))
    }

    fn store(&self, tx: &rusqlite::Transaction<'_>) -> Result<(), String> {
        let json =
            serde_json::to_string(self).map_err(|e| format!("Cannot encode host settings: {e}"))?;
        tx.execute(
            "INSERT INTO host_settings (id, settings) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET settings = excluded.settings",
            [json],
        )
        .map_err(crate::storage::sql)?;
        Ok(())
    }
}

fn parse_default_relay_qad_port(raw: Option<&str>) -> Result<Option<NonZeroU16>, String> {
    let Some(value) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    value
        .parse::<u16>()
        .ok()
        .and_then(NonZeroU16::new)
        .map(Some)
        .ok_or_else(|| {
            "Invalid MEERKAT_DEFAULT_RELAY_QAD_PORT: expected a UDP port between 1 and 65535"
                .to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RuntimePaths;

    #[test]
    fn desktop_settings_do_not_affect_first_host_load() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("settings.json");
        let bytes = br#"{"fps":30,"remote":{"enabled":true}}"#;
        std::fs::write(&desktop, bytes).unwrap();
        assert_eq!(
            HostSettings::load(dir.path()).unwrap(),
            HostSettings::default()
        );
        assert_eq!(std::fs::read(&desktop).unwrap(), bytes);
        assert!(!dir.path().join("host.json").exists());
    }

    #[test]
    fn nothing_saved_loads_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let settings = HostSettings::load(dir.path()).unwrap();
        assert_eq!(settings, HostSettings::default());
    }

    #[test]
    fn corrupt_database_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(crate::storage::FILE);
        std::fs::write(&path, "broken").unwrap();
        assert!(HostSettings::load(dir.path()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"broken");
    }

    #[test]
    fn saved_paths_remain_authoritative_after_legacy_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("host.json"), "broken").unwrap();
        assert_eq!(
            HostSettings::load(dir.path()).unwrap(),
            HostSettings::default()
        );
        let settings = HostSettings {
            runtime_paths: RuntimePaths {
                codex: Some(dir.path().join("Custom Codex")),
                claude: Some(dir.path().join("Custom Claude")),
                antigravity: Some(dir.path().join("Custom agy")),
            },
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(
            HostSettings::load(dir.path()).unwrap().runtime_paths,
            settings.runtime_paths
        );
        std::fs::write(dir.path().join("host.json"), "{}").unwrap();
        assert_eq!(
            HostSettings::load(dir.path()).unwrap().runtime_paths,
            settings.runtime_paths
        );
    }

    #[test]
    fn unreadable_host_settings_are_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(crate::storage::FILE)).unwrap();
        assert!(HostSettings::load(dir.path()).is_err());
        assert!(dir.path().join(crate::storage::FILE).is_dir());
    }

    #[test]
    fn invalid_peer_config_is_not_loaded_or_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = r#"{"remote":{"enabled":true,"peer":{"bind_address":"not-an-ip:12","advertised_addresses":[],"relay_urls":[],"automatic_port_mapping":false}}}"#;
        HostSettings::default().save(dir.path()).unwrap();
        let db = rusqlite::Connection::open(dir.path().join(crate::storage::FILE)).unwrap();
        db.execute("UPDATE host_settings SET settings = ?1", [bytes])
            .unwrap();
        assert!(HostSettings::load(dir.path()).is_err());
        assert_eq!(
            db.query_row("SELECT settings FROM host_settings", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            bytes
        );
    }

    #[test]
    fn default_peer_uses_the_fixed_port_for_this_build() {
        let expected = if cfg!(debug_assertions) { 47616 } else { 47615 };
        assert_eq!(PeerConfig::default().bind_address.port(), expected);
    }

    #[test]
    fn remote_settings_default_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let settings = HostSettings::load(dir.path()).unwrap();
        assert_eq!(settings.remote, RemoteConfig::default());
        assert!(!settings.remote.enabled);
        let settings = HostSettings {
            remote: RemoteConfig {
                enabled: true,
                peer: None,
            },
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(HostSettings::load(dir.path()).unwrap(), settings);
    }

    #[test]
    fn default_relay_qad_port_applies_only_with_default_relay() {
        let peer = PeerConfig::default();
        let (candidates, qad) = peer
            .effective_routes_with_default(Some("https://relay.example/"), Some("7842"))
            .unwrap();
        let expected: Url = "https://relay.example/".parse().unwrap();
        assert_eq!(candidates.relay_urls, vec![expected.clone()]);
        assert_eq!(
            qad.get(&expected).copied(),
            Some(NonZeroU16::new(7842).unwrap())
        );

        let (_, empty_qad) = peer
            .effective_routes_with_default(Some("https://relay.example/"), Some("  "))
            .unwrap();
        assert!(empty_qad.is_empty());

        let mut custom = PeerConfig::default();
        custom.relay_urls.push("https://custom.example/".into());
        let (custom_candidates, custom_qad) = custom
            .effective_routes_with_default(Some("https://relay.example/"), Some("7842"))
            .unwrap();
        assert_eq!(
            custom_candidates.relay_urls,
            vec!["https://custom.example/".parse().unwrap()]
        );
        assert!(custom_qad.is_empty());

        for invalid in ["0", "65536", "not-a-port"] {
            assert!(
                peer.effective_routes_with_default(Some("https://relay.example/"), Some(invalid))
                    .is_err(),
                "{invalid}"
            );
        }
    }
}
