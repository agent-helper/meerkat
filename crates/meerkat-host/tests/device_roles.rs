//! Persisted authority, never a client's claimed role or profile.
use meerkat_host::remote::devices::DeviceStore;
use meerkat_protocol::view::{DeviceRole as Role, ManagedDeviceKind as Kind};

#[test]
fn incomplete_authority_records_are_rejected_without_rewriting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devices.json");
    for field in ["role", "kind"] {
        let mut device = serde_json::json!({"id":"id","name":"phone","model":"m","public_key":"key","paired_at":1,"role":"owner","kind":"desktop"});
        device.as_object_mut().unwrap().remove(field);
        let bytes =
            serde_json::to_vec(&serde_json::json!({"version":1,"devices":[device]})).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(DeviceStore::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn persisted_roles_survive_reconnect_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devices.json");
    let mut store = DeviceStore::load(&path).unwrap();
    let owner = store
        .upsert_as("key", "desktop", "m", 2, Role::Owner, Kind::Desktop)
        .unwrap();
    store
        .connected(&owner.id, "renamed", "new-model", 3)
        .unwrap();
    let reopened = DeviceStore::load(&path).unwrap();
    assert_eq!(reopened.find(&owner.id).unwrap().role, Role::Owner);
    assert_eq!(reopened.find(&owner.id).unwrap().kind, Kind::Desktop);
}

#[test]
fn network_cannot_remove_or_demote_last_owner_but_local_owner_can_repair() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeviceStore::load(&dir.path().join("devices.json")).unwrap();
    let owner = store
        .upsert_as("key", "owner", "m", 1, Role::Owner, Kind::Mobile)
        .unwrap();
    assert!(store.set_role(&owner.id, Role::Controller, true).is_err());
    assert!(store.remove_checked(&owner.id, true).is_err());
    assert_eq!(store.find(&owner.id).unwrap().role, Role::Owner);
    let other = store
        .upsert_as("other", "owner", "m", 1, Role::Owner, Kind::Mobile)
        .unwrap();
    assert!(store.set_role(&owner.id, Role::Controller, true).unwrap());
    assert!(store.set_role(&other.id, Role::Controller, false).unwrap());
    assert!(store.set_role(&owner.id, Role::Owner, false).unwrap());
    assert_eq!(
        DeviceStore::load(&dir.path().join("devices.json"))
            .unwrap()
            .find(&owner.id)
            .unwrap()
            .role,
        Role::Owner
    );
}

#[path = "support/client.rs"]
mod client;

#[test]
fn claimed_owner_and_desktop_profile_cannot_grant_management() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let path = meerkat_host::remote::devices_path(&options.config_dir);
    let mut store = DeviceStore::load(&path).unwrap();
    let device = store
        .upsert_as("key", "phone", "m", 1, Role::Controller, Kind::Desktop)
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let connection = host
        .handle()
        .connect(
            meerkat_host::application::Principal::Device {
                id: device.id,
                role: Role::Owner,
            },
            meerkat_protocol::view::ClientProfile::Desktop,
        )
        .unwrap();
    let reply = client::wait(connection.request(meerkat_protocol::view::ClientRequest {
        id: "forged".into(),
        epoch: None,
        operation: meerkat_protocol::view::ClientOperation::ReadSettings,
    }));
    assert!(
        matches!(reply.payload, meerkat_protocol::view::ClientReplyPayload::Failure(ref f) if f.code == "forbidden"),
        "{:?}",
        reply.payload
    );
}

fn devices(local: &meerkat_host::host::ClientConnection) -> meerkat_protocol::view::DevicePage {
    use meerkat_protocol::view::{
        ClientOperation as O, ClientReplyPayload as R, RemoteOperation as Remote,
    };
    match client::ask(
        local,
        "devices",
        O::Remote(Remote::ReadDevices {
            cursor: None,
            limit: 64,
        }),
    )
    .payload
    {
        R::Devices(page) => *page,
        other => panic!("{other:?}"),
    }
}
fn until(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !condition() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn role_changes_and_revocation_apply_to_an_already_open_connection() {
    use meerkat_host::application::Principal;
    use meerkat_protocol::view::{
        ClientOperation as O, ClientProfile, ClientReplyPayload as R, RemoteOperation as Remote,
    };
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let mut store =
        DeviceStore::load(&meerkat_host::remote::devices_path(&options.config_dir)).unwrap();
    let device = store
        .upsert_as("key", "owner", "m", 1, Role::Owner, Kind::Desktop)
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let local = client::owner(&host);
    until(|| devices(&local).devices.len() == 1);
    let network = host
        .handle()
        .connect(
            Principal::Device {
                id: device.id.clone(),
                role: Role::Controller,
            },
            ClientProfile::Desktop,
        )
        .unwrap();
    assert!(matches!(
        client::ask(&network, "read", O::ReadSettings).payload,
        R::Settings(_)
    ));
    let revision = devices(&local).revision;
    client::ask(
        &local,
        "demote",
        O::Remote(Remote::SetDeviceRole {
            device_id: device.id.clone(),
            expected_revision: revision,
            role: Role::Controller,
        }),
    );
    until(|| devices(&local).devices[0].role == Role::Controller);
    assert_eq!(
        client::failure(&client::ask(&network, "after-demote", O::ReadSettings).payload),
        "forbidden"
    );
    // Controller still has normal session/list access.
    assert!(matches!(
        client::ask(&network, "view", O::SetClientView(None)).payload,
        R::Acknowledged(_)
    ));
    let revision = devices(&local).revision;
    client::ask(
        &local,
        "revoke",
        O::Remote(Remote::RevokeDevice {
            device_id: device.id,
            expected_revision: revision,
        }),
    );
    until(|| devices(&local).devices.is_empty());
    assert_eq!(
        client::failure(&client::ask(&network, "after-revoke", O::SetClientView(None)).payload),
        "connection_closed"
    );
}

#[test]
fn last_owner_is_protected_in_dispatcher_and_local_owner_can_restore_it() {
    use meerkat_host::application::Principal;
    use meerkat_protocol::view::{ClientOperation as O, ClientProfile, RemoteOperation as Remote};
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let mut store =
        DeviceStore::load(&meerkat_host::remote::devices_path(&options.config_dir)).unwrap();
    let device = store
        .upsert_as("key", "owner", "m", 1, Role::Owner, Kind::Mobile)
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let local = client::owner(&host);
    until(|| devices(&local).devices.len() == 1);
    let network = host
        .handle()
        .connect(
            Principal::Device {
                id: device.id.clone(),
                role: Role::Owner,
            },
            ClientProfile::Mobile,
        )
        .unwrap();
    let revision = devices(&local).revision;
    for operation in [
        Remote::SetDeviceRole {
            device_id: device.id.clone(),
            expected_revision: revision,
            role: Role::Controller,
        },
        Remote::RevokeDevice {
            device_id: device.id.clone(),
            expected_revision: revision,
        },
    ] {
        assert_eq!(
            client::failure(&client::ask(&network, "last", O::Remote(operation)).payload),
            "last_owner"
        );
    }
    client::ask(
        &local,
        "demote",
        O::Remote(Remote::SetDeviceRole {
            device_id: device.id.clone(),
            expected_revision: revision,
            role: Role::Controller,
        }),
    );
    until(|| devices(&local).devices[0].role == Role::Controller);
    let revision = devices(&local).revision;
    client::ask(
        &local,
        "restore",
        O::Remote(Remote::SetDeviceRole {
            device_id: device.id,
            expected_revision: revision,
            role: Role::Owner,
        }),
    );
    until(|| devices(&local).devices[0].role == Role::Owner);
}

#[test]
fn re_pairing_a_known_key_cannot_remove_the_last_owner() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeviceStore::load(&dir.path().join("devices.json")).unwrap();
    let owner = store
        .upsert_as("key", "owner", "m", 1, Role::Owner, Kind::Mobile)
        .unwrap();
    assert!(
        store
            .upsert_as("key", "repaired", "m", 2, Role::Controller, Kind::Mobile)
            .is_err()
    );
    assert_eq!(store.find(&owner.id).unwrap().role, Role::Owner);
}

#[cfg(unix)]
#[test]
fn a_failed_role_save_keeps_the_previous_authority() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devices.json");
    let mut store = DeviceStore::load(&path).unwrap();
    let device = store
        .upsert_as("key", "phone", "m", 1, Role::Controller, Kind::Mobile)
        .unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = store.set_role(&device.id, Role::Owner, false);
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err());
    assert_eq!(store.find(&device.id).unwrap().role, Role::Controller);
    assert_eq!(
        DeviceStore::load(&path)
            .unwrap()
            .find(&device.id)
            .unwrap()
            .role,
        Role::Controller
    );
}

#[test]
fn controller_cannot_change_auto_start() {
    use meerkat_protocol::view::{ClientOperation as O, ServiceOperation};
    let dir = tempfile::tempdir().unwrap();
    let service = std::sync::Arc::new(client::FakeService::default());
    let mut options = client::options(dir.path());
    options.supervised = true;
    options.service = Some(service.clone());
    let path = meerkat_host::remote::devices_path(&options.config_dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, r#"{"version":1,"devices":[{"id":"phone-1","name":"Fixture","model":"Phone","public_key":"fixture-key","paired_at":1,"role":"controller","kind":"mobile"}]}"#).unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let phone = client::controller(&host, "phone-1");
    for (id, operation) in [
        ("read", ServiceOperation::ReadAutoStart),
        ("set", ServiceOperation::SetAutoStart(true)),
    ] {
        let reply = client::ask(&phone, id, O::Service(operation));
        assert_eq!(client::failure(&reply.payload), "forbidden");
    }
    assert!(service.calls.lock().unwrap().is_empty());
}
