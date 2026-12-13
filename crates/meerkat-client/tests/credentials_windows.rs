//! The desktop's device key in Windows Credential Manager. These write real (throwaway,
//! removed after) generic credentials of the user running them, so they are ignored by
//! default, as the Keychain test is: run on Windows with
//! `cargo test -p meerkat-client --test credentials_windows -- --ignored`.

#![cfg(windows)]

use meerkat_client::{CredentialManagerStore, CredentialStore, DeviceKey};

fn store(tag: &str) -> CredentialManagerStore {
    CredentialManagerStore::new(&format!("app.meerkat.test.{}.{tag}", std::process::id()))
}

#[test]
#[ignore = "writes to the user's Credential Manager"]
fn credential_manager_adds_once_and_loads_back() {
    let store = store("once");
    assert_eq!(store.load("device").unwrap(), None);
    assert!(store.add("device", b"first").unwrap());
    assert!(!store.add("device", b"second").unwrap());
    assert_eq!(store.load("device").unwrap(), Some(b"first".to_vec()));
    store.remove("device").unwrap();
    assert_eq!(store.load("device").unwrap(), None);
    store.remove("device").unwrap();
}

#[test]
#[ignore = "writes to the user's Credential Manager"]
fn clients_creating_the_key_at_once_end_up_with_one() {
    let store = std::sync::Arc::new(store("race"));
    let keys: Vec<_> = (0..8)
        .map(|_| {
            let store = store.clone();
            std::thread::spawn(move || {
                DeviceKey::load_or_create(store.as_ref(), "device")
                    .unwrap()
                    .public_key()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert!(keys.windows(2).all(|pair| pair[0] == pair[1]), "{keys:?}");
    store.remove("device").unwrap();
}
