//! Paired phones, persisted as `devices.json`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::identity::write_atomic;
use super::protocol::random_token;

use meerkat_protocol::view::{DeviceRole, ManagedDeviceKind};
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(remote = "DeviceRole", rename_all = "snake_case")]
enum RoleSerde {
    Controller,
    Owner,
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "ManagedDeviceKind", rename_all = "snake_case")]
enum KindSerde {
    Mobile,
    Desktop,
    #[serde(skip)]
    Unknown(i32),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Desktop-only alias; never overwritten by phone metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub model: String,
    #[serde(with = "RoleSerde")]
    pub role: DeviceRole,
    #[serde(with = "KindSerde")]
    pub kind: ManagedDeviceKind,
    /// SPKI DER, base64url.
    pub public_key: String,
    /// Unix seconds.
    pub paired_at: u64,
    /// Last successful pairing or authentication, in host Unix seconds.
    #[serde(default)]
    pub last_connected_at: Option<u64>,
}

impl Device {
    /// Six uppercase hex digits of SHA-256 over the decoded SPKI DER.
    /// A display hint only; authentication always checks the full public key.
    pub fn short_fingerprint(&self) -> Option<String> {
        meerkat_presentation::devices::short_fingerprint(&self.public_key)
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    devices: Vec<Device>,
    #[serde(default, skip_serializing_if = "ManagedState::is_empty")]
    managed: ManagedState,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct ManagedState {
    revision: u64,
    endpoints: BTreeMap<String, String>,
    authorized: BTreeMap<String, Authorization>,
    revoked: BTreeMap<String, Authorization>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    cancellations: BTreeSet<String>,
}

impl ManagedState {
    fn is_empty(&self) -> bool {
        self.revision == 0
    }

    fn next_revision(&mut self) -> u64 {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("managed revision exhausted");
        self.revision
    }

    fn revoke_device(&mut self, id: &str) {
        if let Some(endpoint) = self.endpoints.remove(id)
            && !self.endpoints.values().any(|value| value == &endpoint)
        {
            if let Some(previous) = self.authorized.remove(&endpoint)
                && let Some(invitation) = previous.invitation_id
            {
                self.cancellations.insert(invitation);
            }
            let authorization = Authorization {
                device_endpoint_id: endpoint.clone(),
                revision: self.next_revision(),
                invitation_id: None,
            };
            self.revoked.insert(endpoint, authorization);
        }
    }

    fn authorize(&mut self, id: &str, endpoint: String, invitation_id: Option<String>) {
        let previous = self.endpoints.get(id);
        if invitation_id.is_none() && previous == Some(&endpoint) {
            return;
        }
        if previous.is_some_and(|value| value != &endpoint) {
            self.revoke_device(id);
        }
        self.endpoints.insert(id.to_owned(), endpoint.clone());
        if invitation_id.is_some() || !self.authorized.contains_key(&endpoint) {
            self.revoked.remove(&endpoint);
            let authorization = Authorization {
                device_endpoint_id: endpoint.clone(),
                invitation_id,
                revision: self.next_revision(),
            };
            if let Some(previous) = self.authorized.insert(endpoint, authorization)
                && let Some(invitation) = previous.invitation_id
            {
                self.cancellations.insert(invitation);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Authorization {
    pub device_endpoint_id: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invitation_id: Option<String>,
}

pub struct DeviceStore {
    path: PathBuf,
    devices: Vec<Device>,
    managed: ManagedState,
}

impl DeviceStore {
    /// A missing file is an empty store; an unreadable, malformed or
    /// newer-version file is an error and is never overwritten.
    pub fn load(path: &Path) -> Result<Self, String> {
        let (devices, managed) = match std::fs::read_to_string(path) {
            Ok(text) => {
                let file: File = serde_json::from_str(&text)
                    .map_err(|error| format!("invalid {}: {error}", path.display()))?;
                if file.version != VERSION {
                    return Err(format!(
                        "unsupported version {} in {}",
                        file.version,
                        path.display()
                    ));
                }
                (file.devices, file.managed)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (Vec::new(), ManagedState::default())
            }
            Err(error) => return Err(format!("couldn't read {}: {error}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            devices,
            managed,
        })
    }

    pub fn list(&self) -> &[Device] {
        &self.devices
    }

    pub fn find(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|device| device.id == id)
    }

    /// Adds a phone, or refreshes the one with the same public key (keeping
    /// its id). On a save failure the in-memory list is restored.
    pub fn upsert(
        &mut self,
        public_key: &str,
        name: &str,
        model: &str,
        paired_at: u64,
    ) -> Result<Device, String> {
        self.upsert_as(
            public_key,
            name,
            model,
            paired_at,
            DeviceRole::Controller,
            ManagedDeviceKind::Mobile,
        )
    }

    pub fn upsert_as(
        &mut self,
        public_key: &str,
        name: &str,
        model: &str,
        paired_at: u64,
        role: DeviceRole,
        kind: ManagedDeviceKind,
    ) -> Result<Device, String> {
        self.upsert_with_endpoint(public_key, name, model, paired_at, role, kind, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn upsert_with_endpoint(
        &mut self,
        public_key: &str,
        name: &str,
        model: &str,
        paired_at: u64,
        role: DeviceRole,
        kind: ManagedDeviceKind,
        managed: Option<(String, Option<String>)>,
    ) -> Result<Device, String> {
        if role != DeviceRole::Owner
            && let Some(existing) = self.devices.iter().find(|d| d.public_key == public_key)
        {
            self.protect_owner(&existing.id, true)?;
        }
        let before = self.devices.clone();
        let device = match self
            .devices
            .iter_mut()
            .find(|device| device.public_key == public_key)
        {
            Some(existing) => {
                existing.role = role;
                existing.kind = kind;
                existing.name = name.to_string();
                existing.model = model.to_string();
                existing.paired_at = paired_at;
                existing.last_connected_at = Some(paired_at);
                existing.clone()
            }
            None => {
                let device = Device {
                    id: random_token(16),
                    name: name.to_string(),
                    display_name: None,
                    role,
                    kind,
                    model: model.to_string(),
                    public_key: public_key.to_string(),
                    paired_at,
                    last_connected_at: Some(paired_at),
                };
                self.devices.push(device.clone());
                device
            }
        };
        let managed_before = managed.map(|(endpoint, invitation)| {
            let previous = self.managed.clone();
            self.managed.authorize(&device.id, endpoint, invitation);
            previous
        });
        if let Err(error) = self.save() {
            self.devices = before;
            if let Some(previous) = managed_before {
                self.managed = previous;
            }
            return Err(error);
        }
        Ok(device)
    }

    /// Updates only an existing device after its signature has been verified.
    /// Restore the previous record if the atomic save fails.
    pub fn connected(
        &mut self,
        id: &str,
        name: &str,
        model: &str,
        now: u64,
    ) -> Result<bool, String> {
        let Some(index) = self.devices.iter().position(|device| device.id == id) else {
            return Ok(false);
        };
        let before = self.devices[index].clone();
        let device = &mut self.devices[index];
        device.name = name.to_owned();
        device.model = model.to_owned();
        device.last_connected_at = Some(now);
        if let Err(error) = self.save() {
            self.devices[index] = before;
            return Err(error);
        }
        Ok(true)
    }

    /// Peer authentication carries no replacement name or model.
    pub fn peer_connected(&mut self, id: &str, now: u64) -> Result<bool, String> {
        self.peer_connected_with_endpoint(id, now, None)
    }

    pub(super) fn peer_connected_with_endpoint(
        &mut self,
        id: &str,
        now: u64,
        endpoint: Option<String>,
    ) -> Result<bool, String> {
        let Some(index) = self.devices.iter().position(|device| device.id == id) else {
            return Ok(false);
        };
        let last_connected_at = self.devices[index].last_connected_at.replace(now);
        let managed_before = endpoint.map(|endpoint| {
            let previous = self.managed.clone();
            self.managed.authorize(id, endpoint, None);
            previous
        });
        if let Err(error) = self.save() {
            self.devices[index].last_connected_at = last_connected_at;
            if let Some(previous) = managed_before {
                self.managed = previous;
            }
            return Err(error);
        }
        Ok(true)
    }

    pub(super) fn authorization(&self, id: &str, endpoint: &str) -> Option<&Authorization> {
        let stored = self.managed.endpoints.get(id)?;
        if stored != endpoint {
            return None;
        }
        self.managed.authorized.get(endpoint)
    }

    pub(super) fn managed_authorizations(&self) -> impl Iterator<Item = (bool, &Authorization)> {
        self.managed
            .revoked
            .values()
            .map(|a| (false, a))
            .chain(self.managed.authorized.values().map(|a| (true, a)))
    }

    pub(super) fn next_managed_revision(&mut self) -> Result<u64, String> {
        let previous = self.managed.revision;
        let revision = self.managed.next_revision();
        if let Err(error) = self.save() {
            self.managed.revision = previous;
            return Err(error);
        }
        Ok(revision)
    }

    pub(super) fn managed_cancellations(&self) -> impl Iterator<Item = &String> {
        self.managed.cancellations.iter()
    }

    pub(super) fn acknowledge_cancellations(
        &mut self,
        invitations: &[String],
    ) -> Result<(), String> {
        let removed: Vec<_> = invitations
            .iter()
            .filter_map(|id| self.managed.cancellations.take(id))
            .collect();
        if !removed.is_empty()
            && let Err(error) = self.save()
        {
            self.managed.cancellations.extend(removed);
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn acknowledge_confirmation(
        &mut self,
        endpoint: &str,
        revision: u64,
    ) -> Result<(), String> {
        if let Some(authorization) = self.managed.authorized.get_mut(endpoint)
            && authorization.revision == revision
            && let Some(invitation) = authorization.invitation_id.take()
            && let Err(error) = self.save()
        {
            self.managed
                .authorized
                .get_mut(endpoint)
                .expect("checked revision")
                .invitation_id = Some(invitation);
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn acknowledge_revocation(
        &mut self,
        endpoint: &str,
        revision: u64,
    ) -> Result<(), String> {
        if self
            .managed
            .revoked
            .get(endpoint)
            .is_some_and(|a| a.revision == revision)
        {
            let revoked = self
                .managed
                .revoked
                .remove(endpoint)
                .expect("checked revision");
            if let Err(error) = self.save() {
                self.managed.revoked.insert(endpoint.to_owned(), revoked);
                return Err(error);
            }
        }
        Ok(())
    }

    /// A peer's negotiated client profile is a display classification, not a
    /// hardware attestation or an authorization role.
    pub fn peer_kind(&mut self, id: &str, kind: ManagedDeviceKind) -> Result<bool, String> {
        let Some(index) = self.devices.iter().position(|device| device.id == id) else {
            return Ok(false);
        };
        let before = self.devices[index].kind;
        if before == kind {
            return Ok(true);
        }
        self.devices[index].kind = kind;
        if let Err(error) = self.save() {
            self.devices[index].kind = before;
            return Err(error);
        }
        Ok(true)
    }

    /// Sets a desktop alias; clearing it restores the derived display label.
    pub fn rename(&mut self, id: &str, name: &str) -> Result<bool, String> {
        let Some(index) = self.devices.iter().position(|device| device.id == id) else {
            return Ok(false);
        };
        let name = name.trim();
        let before = self.devices[index].display_name.clone();
        self.devices[index].display_name = (!name.is_empty()).then(|| name.to_owned());
        if let Err(error) = self.save() {
            self.devices[index].display_name = before;
            return Err(error);
        }
        Ok(true)
    }

    pub fn has_owner(&self) -> bool {
        self.devices.iter().any(|d| d.role == DeviceRole::Owner)
    }

    fn protect_owner(&self, id: &str, protect: bool) -> Result<(), String> {
        if protect
            && self.find(id).is_some_and(|d| d.role == DeviceRole::Owner)
            && self
                .devices
                .iter()
                .filter(|d| d.role == DeviceRole::Owner)
                .count()
                == 1
        {
            return Err("last_owner: the last owner can only be changed locally".into());
        }
        Ok(())
    }

    pub fn set_role(&mut self, id: &str, role: DeviceRole, protect: bool) -> Result<bool, String> {
        if role != DeviceRole::Owner {
            self.protect_owner(id, protect)?;
        }
        let Some(index) = self.devices.iter().position(|d| d.id == id) else {
            return Ok(false);
        };
        let before = self.devices[index].role;
        self.devices[index].role = role;
        if let Err(error) = self.save() {
            self.devices[index].role = before;
            return Err(error);
        }
        Ok(true)
    }

    pub fn remove_checked(&mut self, id: &str, protect: bool) -> Result<bool, String> {
        self.protect_owner(id, protect)?;
        self.remove(id)
    }

    /// Removes from memory first; if saving fails the phone stays removed
    /// for this run and the error is returned.
    pub fn remove(&mut self, id: &str) -> Result<bool, String> {
        let Some(index) = self.devices.iter().position(|device| device.id == id) else {
            return Ok(false);
        };
        self.devices.remove(index);
        self.managed.revoke_device(id);
        self.save()?;
        Ok(true)
    }

    fn save(&self) -> Result<(), String> {
        let file = File {
            version: VERSION,
            devices: self.devices.clone(),
            managed: self.managed.clone(),
        };
        let text = serde_json::to_string_pretty(&file)
            .map_err(|error| format!("couldn't encode devices: {error}"))?;
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let fresh = !dir.exists();
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("couldn't save {}: {error}", self.path.display()))?;
        #[cfg(unix)]
        if fresh {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(windows)]
        if fresh {
            let _ = meerkat_service_manager::win32::restrict_to_current_user(dir);
        }
        #[cfg(not(any(unix, windows)))]
        let _ = fresh;
        write_atomic(&self.path, text.as_bytes())
            .map_err(|error| format!("couldn't save {}: {error}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(dir: &tempfile::TempDir) -> std::path::PathBuf {
        crate::remote::devices_path(dir.path())
    }

    #[test]
    fn missing_devices_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::load(&path(&dir)).unwrap();
        assert!(store.list().is_empty());
    }

    #[test]
    fn upsert_same_key_keeps_id_and_updates_fields() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeviceStore::load(&path(&dir)).unwrap();
        let first = store.upsert("key-a", "Phone", "iPhone 15", 100).unwrap();
        assert_eq!(first.id.len(), 22);
        let other = store.upsert("key-b", "Other", "Pixel", 150).unwrap();
        assert_ne!(first.id, other.id);
        let second = store.upsert("key-a", "Renamed", "iPhone 16", 200).unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(store.list().len(), 2);
        let found = store.find(&first.id).unwrap();
        assert_eq!(found.name, "Renamed");
        assert_eq!(found.model, "iPhone 16");
        assert_eq!(found.paired_at, 200);
        let reloaded = DeviceStore::load(&path(&dir)).unwrap();
        assert_eq!(reloaded.list(), store.list());
    }

    #[test]
    fn reconnect_preserves_pairing_identity_and_rolls_back_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir);
        let mut store = DeviceStore::load(&path).unwrap();
        let original = store.upsert("key", "iPhone", "model", 10).unwrap();
        assert!(
            store
                .connected(&original.id, "New name", "New model", 20)
                .unwrap()
        );
        let saved = store.find(&original.id).unwrap().clone();
        assert_eq!(saved.paired_at, 10);
        assert_eq!(saved.public_key, "key");
        assert_eq!(saved.last_connected_at, Some(20));
        assert_eq!(
            DeviceStore::load(&path).unwrap().find(&original.id),
            Some(&saved)
        );
        assert!(!store.connected("revoked", "Bad", "Bad", 30).unwrap());
        // A file cannot be created within another file: save fails on every OS.
        store.path = path.join("blocked.json");
        assert!(
            store
                .connected(&original.id, "Unsaved", "Unsaved", 30)
                .is_err()
        );
        assert_eq!(store.find(&original.id), Some(&saved));
    }

    #[test]
    fn peer_metadata_preserves_other_fields_and_rolls_back_each_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir);
        let mut store = DeviceStore::load(&path).unwrap();
        let original = store
            .upsert_as(
                "key",
                "Workstation",
                "known model",
                10,
                DeviceRole::Owner,
                ManagedDeviceKind::Desktop,
            )
            .unwrap();
        store.rename(&original.id, "alias").unwrap();
        let mut expected = store.find(&original.id).unwrap().clone();
        assert!(store.peer_connected(&original.id, 20).unwrap());
        expected.last_connected_at = Some(20);
        assert_eq!(store.find(&original.id), Some(&expected));
        assert!(
            store
                .peer_kind(&original.id, ManagedDeviceKind::Mobile)
                .unwrap()
        );
        expected.kind = ManagedDeviceKind::Mobile;
        assert_eq!(store.find(&original.id), Some(&expected));
        assert_eq!(
            DeviceStore::load(&path).unwrap().find(&original.id),
            Some(&expected)
        );
        store.path = path.join("blocked");
        assert!(store.peer_connected(&original.id, 30).is_err());
        assert!(
            store
                .peer_kind(&original.id, ManagedDeviceKind::Desktop)
                .is_err()
        );
        assert_eq!(store.find(&original.id), Some(&expected));
        assert!(!store.peer_connected("revoked", 40).unwrap());
        assert!(
            !store
                .peer_kind("revoked", ManagedDeviceKind::Mobile)
                .unwrap()
        );
    }

    #[test]
    fn desktop_name_survives_phone_updates_and_clears_without_changing_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir);
        let mut store = DeviceStore::load(&path).unwrap();
        let original = store.upsert("aGVsbG8", "iPhone", "iPhone 13", 10).unwrap();
        assert_eq!(original.short_fingerprint().as_deref(), Some("2CF24D"));
        assert!(store.rename(&original.id, " 工作手机 ").unwrap());
        store
            .connected(&original.id, "System name changed", "iPhone 13", 20)
            .unwrap();
        store
            .upsert("aGVsbG8", "Re-paired", "iPhone 13", 30)
            .unwrap();
        let mut store = DeviceStore::load(&path).unwrap();
        let saved = store.find(&original.id).unwrap();
        assert_eq!(saved.display_name.as_deref(), Some("工作手机"));
        assert_eq!(saved.name, "Re-paired");
        assert_eq!(saved.short_fingerprint(), original.short_fingerprint());
        assert!(store.rename(&original.id, "  ").unwrap());
        assert_eq!(store.find(&original.id).unwrap().display_name, None);
        assert_eq!(
            DeviceStore::load(&path)
                .unwrap()
                .find(&original.id)
                .unwrap()
                .display_name,
            None
        );
        assert!(!store.rename("missing", "Name").unwrap());
        store.path = path.join("blocked.json");
        assert!(store.rename(&original.id, "Unsaved").is_err());
        assert_eq!(store.find(&original.id).unwrap().display_name, None);
    }

    #[test]
    fn managed_authorization_and_revocation_survive_restart_with_monotonic_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir);
        let mut store = DeviceStore::load(&path).unwrap();
        let device = store
            .upsert_with_endpoint(
                "key",
                "Phone",
                "",
                10,
                DeviceRole::Owner,
                ManagedDeviceKind::Mobile,
                Some(("endpoint-a".into(), Some("invitation".into()))),
            )
            .unwrap();

        let mut store = DeviceStore::load(&path).unwrap();
        let confirmation = store
            .authorization(&device.id, "endpoint-a")
            .unwrap()
            .clone();
        assert_eq!(confirmation.invitation_id.as_deref(), Some("invitation"));
        store
            .peer_connected_with_endpoint(&device.id, 11, Some("endpoint-b".into()))
            .unwrap();
        let replacement = store
            .authorization(&device.id, "endpoint-b")
            .unwrap()
            .clone();
        store
            .acknowledge_confirmation("endpoint-a", confirmation.revision)
            .unwrap();
        assert!(store.remove(&device.id).unwrap());

        let mut store = DeviceStore::load(&path).unwrap();
        assert!(store.find(&device.id).is_none());
        assert_eq!(
            store.managed_cancellations().collect::<Vec<_>>(),
            vec!["invitation"]
        );
        store
            .acknowledge_cancellations(&["invitation".into()])
            .unwrap();
        let revoked: Vec<_> = store
            .managed_authorizations()
            .map(|(active, item)| {
                assert!(!active);
                assert!(item.revision > confirmation.revision);
                item.clone()
            })
            .collect();
        assert_eq!(revoked.len(), 2);
        assert!(revoked[1].revision > replacement.revision);
        assert!(store.next_managed_revision().unwrap() > revoked[1].revision);
        store
            .acknowledge_revocation("endpoint-a", revoked[0].revision)
            .unwrap();
        let stored = DeviceStore::load(&path).unwrap();
        assert_eq!(
            stored.managed_authorizations().collect::<Vec<_>>(),
            vec![(false, &revoked[1])]
        );
    }

    #[test]
    fn saved_file_has_version_1() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeviceStore::load(&path(&dir)).unwrap();
        let device = store.upsert("k", "n", "m", 7).unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path(&dir)).unwrap()).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["devices"][0]["id"], device.id.as_str());
        assert_eq!(value["devices"][0]["paired_at"], 7);
        assert_eq!(value["devices"][0]["last_connected_at"], 7);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(&dir)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        #[cfg(windows)]
        assert!(meerkat_service_manager::win32::admits_current_user_alone(&path(&dir)).unwrap());
    }

    #[test]
    fn corrupt_or_unknown_version_is_an_error_and_left_untouched() {
        for contents in ["not json", r#"{"version":2,"devices":[]}"#] {
            let dir = tempfile::tempdir().unwrap();
            let path = path(&dir);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, contents).unwrap();
            assert!(DeviceStore::load(&path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[cfg(unix)]
    fn read_only(dir: &std::path::Path, locked: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if locked { 0o500 } else { 0o700 };
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn remove_reports_save_failure_but_stays_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir);
        let mut store = DeviceStore::load(&path).unwrap();
        let device = store.upsert("k", "n", "m", 1).unwrap();
        read_only(path.parent().unwrap(), true);
        let result = store.remove(&device.id);
        read_only(path.parent().unwrap(), false);
        assert!(result.is_err());
        assert!(store.find(&device.id).is_none());
        assert!(!store.remove(&device.id).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn upsert_rolls_back_on_save_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir);
        let mut store = DeviceStore::load(&path).unwrap();
        let kept = store.upsert("a", "n", "m", 1).unwrap();
        let before = store.list().to_vec();
        read_only(path.parent().unwrap(), true);
        let added = store.upsert("b", "n", "m", 2);
        let changed = store.upsert("a", "renamed", "m", 3);
        read_only(path.parent().unwrap(), false);
        assert!(added.is_err());
        assert!(changed.is_err());
        assert_eq!(store.list(), before.as_slice());
        assert_eq!(store.find(&kept.id).unwrap().name, "n");
    }
}
