use meerkat_client::{ClientError, CredentialStore, DeviceKey};

#[test]
fn device_key_load_or_create_does_not_replace_an_existing_identity() {
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, Vec<u8>>>);
    impl CredentialStore for Memory {
        fn load(&self, account: &str) -> Result<Option<Vec<u8>>, ClientError> {
            Ok(self.0.lock().unwrap().get(account).cloned())
        }
        fn add(&self, account: &str, secret: &[u8]) -> Result<bool, ClientError> {
            let mut all = self.0.lock().unwrap();
            if all.contains_key(account) {
                return Ok(false);
            }
            all.insert(account.into(), secret.into());
            Ok(true)
        }
    }

    let store = Memory::default();
    let first = DeviceKey::load_or_create(&store, "desktop").unwrap();
    let second = DeviceKey::load_or_create(&store, "desktop").unwrap();
    assert_eq!(first.public_key(), second.public_key());
    // A damaged entry is reported, never silently replaced by a new identity.
    store
        .0
        .lock()
        .unwrap()
        .insert("broken".into(), vec![1, 2, 3]);
    assert!(DeviceKey::load_or_create(&store, "broken").is_err());
    assert_eq!(store.load("broken").unwrap(), Some(vec![1, 2, 3]));
}

/// Touches the user's login Keychain (a throwaway service, removed after): run on demand
/// with `cargo test -p meerkat-client --test credentials keychain -- --ignored`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "writes to the login Keychain"]
fn keychain_store_adds_once_and_loads_back() {
    use meerkat_client::KeychainStore;
    let service = format!("app.meerkat.test.{}", std::process::id());
    let store = KeychainStore::new(&service);
    assert_eq!(store.load("device").unwrap(), None);
    assert!(store.add("device", b"first").unwrap());
    assert!(!store.add("device", b"second").unwrap());
    assert_eq!(store.load("device").unwrap(), Some(b"first".to_vec()));
    store.remove("device").unwrap();
    assert_eq!(store.load("device").unwrap(), None);
}
