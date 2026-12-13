//! Device identity. Private material is never formatted by Debug or written to config.
use crate::ClientError;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::KeyPair;
use std::sync::Arc;

#[derive(Clone)]
pub struct DeviceKey {
    der: Arc<[u8]>,
    key: Arc<ring::signature::EcdsaKeyPair>,
}
impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceKey(<redacted>)")
    }
}
impl DeviceKey {
    pub fn generate() -> Result<Self, ClientError> {
        let der = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &ring::rand::SystemRandom::new(),
        )
        .map_err(|_| ClientError::Connect("cannot create device identity".into()))?;
        Self::from_pkcs8(der.as_ref())
    }
    pub fn from_pkcs8(der: &[u8]) -> Result<Self, ClientError> {
        let key = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            der,
            &ring::rand::SystemRandom::new(),
        )
        .map_err(|_| ClientError::Connect("invalid device identity".into()))?;
        Ok(Self {
            der: Arc::from(der),
            key: Arc::new(key),
        })
    }
    pub fn public_key_der(&self) -> Vec<u8> {
        // RFC 5480 P-256 SubjectPublicKeyInfo around the uncompressed point.
        let mut spki = vec![
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
        ];
        spki.extend_from_slice(self.key.public_key().as_ref());
        spki
    }
    pub fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.public_key_der())
    }

    /// Fixed-width P-256 proof for the domain-separated peer protocol.
    pub fn sign_peer(&self, bytes: &[u8]) -> Result<Vec<u8>, ClientError> {
        let rng = ring::rand::SystemRandom::new();
        let key = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &self.der,
            &rng,
        )
        .map_err(|_| ClientError::Connect("invalid peer signer".into()))?;
        key.sign(&rng, bytes)
            .map(|s| s.as_ref().to_vec())
            .map_err(|_| ClientError::Connect("cannot sign peer proof".into()))
    }
    /// For a credential-store implementation only; never persist this in app config.
    pub fn secret_pkcs8(&self) -> &[u8] {
        &self.der
    }
}
/// What a remote Host knows this device by.
#[derive(Clone, Debug)]
pub struct RemoteCredentials {
    /// The ID the Host gave this device when it paired.
    pub device_id: String,
    pub key: DeviceKey,
    /// Shown in the Host's device list; sent again on each authentication, as phones do.
    pub name: String,
}

/// Where a device's private key is kept (macOS: the Keychain). `add` must be atomic and
/// never overwrite: two clients creating the key at once both end up with the winner's.
pub trait CredentialStore: Send + Sync {
    fn load(&self, account: &str) -> Result<Option<Vec<u8>>, ClientError>;
    /// Stores `secret` unless `account` already holds one; false when it did.
    fn add(&self, account: &str, secret: &[u8]) -> Result<bool, ClientError>;
}

impl DeviceKey {
    /// This client's persistent identity under `account`, created on first use. A stored
    /// key that does not parse is an error: replacing it would silently unpair every Host.
    pub fn load_or_create(store: &dyn CredentialStore, account: &str) -> Result<Self, ClientError> {
        if let Some(secret) = store.load(account)? {
            return Self::from_pkcs8(&secret);
        }
        let key = Self::generate()?;
        if store.add(account, key.secret_pkcs8())? {
            return Ok(key);
        }
        // Another client created it first: use that one.
        let secret = store
            .load(account)?
            .ok_or_else(|| ClientError::Connect("device identity disappeared".into()))?;
        Self::from_pkcs8(&secret)
    }
}

/// The login Keychain's generic passwords under one service name; macOS only (Windows uses
/// `CredentialManagerStore`).
#[cfg(target_os = "macos")]
pub struct KeychainStore {
    service: String,
}

#[cfg(target_os = "macos")]
impl KeychainStore {
    pub fn new(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }

    /// Forgets `account`'s secret; nothing stored is not an error.
    pub fn remove(&self, account: &str) -> Result<(), ClientError> {
        match security_framework::passwords::delete_generic_password(&self.service, account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
#[cfg(target_os = "macos")]
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;

#[cfg(target_os = "macos")]
fn keychain_error(error: security_framework::base::Error) -> ClientError {
    ClientError::Connect(format!("Keychain error {}", error.code()))
}

#[cfg(target_os = "macos")]
impl CredentialStore for KeychainStore {
    fn load(&self, account: &str) -> Result<Option<Vec<u8>>, ClientError> {
        match security_framework::passwords::get_generic_password(&self.service, account) {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn add(&self, account: &str, secret: &[u8]) -> Result<bool, ClientError> {
        use security_framework::item::{ItemAddOptions, ItemAddValue, ItemClass};
        // SecItemAdd refuses a duplicate instead of replacing it: that is the atomicity.
        let mut options = ItemAddOptions::new(ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: core_foundation::data::CFData::from_buffer(secret),
        });
        options
            .set_service(&self.service)
            .set_account_name(account)
            .set_label("Meerkat device identity");
        match options.add() {
            Ok(()) => Ok(true),
            Err(error) if error.code() == ERR_SEC_DUPLICATE_ITEM => Ok(false),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

/// Windows Credential Manager generic credentials (`<service>/<account>`), kept encrypted
/// for this user by the system; the Keychain's counterpart. Not verified on Windows yet.
#[cfg(windows)]
pub struct CredentialManagerStore {
    service: String,
}

#[cfg(windows)]
impl CredentialManagerStore {
    pub fn new(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }

    /// Forgets `account`'s secret; nothing stored is not an error.
    pub fn remove(&self, account: &str) -> Result<(), ClientError> {
        windows_store::remove(&self.target(account))
    }

    fn target(&self, account: &str) -> String {
        format!("{}/{account}", self.service)
    }
}

#[cfg(windows)]
impl CredentialStore for CredentialManagerStore {
    fn load(&self, account: &str) -> Result<Option<Vec<u8>>, ClientError> {
        windows_store::read(&self.target(account))
    }

    fn add(&self, account: &str, secret: &[u8]) -> Result<bool, ClientError> {
        let target = self.target(account);
        // CredWrite always replaces: a named mutex makes check-then-write one step for
        // every process of this user.
        let _held = windows_store::Lock::acquire(&target)?;
        if windows_store::read(&target)?.is_some() {
            return Ok(false);
        }
        windows_store::write(&target, account, secret)?;
        Ok(true)
    }
}

#[cfg(windows)]
mod windows_store {
    use crate::ClientError;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

    /// `CRED_MAX_CREDENTIAL_BLOB_SIZE`.
    const MAX_BLOB: usize = 5 * 512;
    const LOCK_WAIT_MS: u32 = 10_000;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn failure(what: &str) -> ClientError {
        let error = std::io::Error::last_os_error();
        ClientError::Connect(format!(
            "Credential Manager error {}: cannot {what}",
            error.raw_os_error().unwrap_or_default()
        ))
    }

    pub(super) fn read(target: &str) -> Result<Option<Vec<u8>>, ClientError> {
        let target = wide(target);
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: a NUL-terminated name and a valid out pointer.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(code) if code as u32 == ERROR_NOT_FOUND => Ok(None),
                _ => Err(failure("read the device key")),
            };
        }
        // SAFETY: the system allocated the credential and its blob; both are freed below.
        let secret = unsafe {
            let size = (*credential).CredentialBlobSize as usize;
            let blob = if size == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts((*credential).CredentialBlob, size).to_vec()
            };
            CredFree(credential.cast());
            blob
        };
        Ok(Some(secret))
    }

    pub(super) fn write(target: &str, account: &str, secret: &[u8]) -> Result<(), ClientError> {
        if secret.len() > MAX_BLOB {
            return Err(ClientError::Connect(
                "the device key is too large for Credential Manager".into(),
            ));
        }
        let mut target = wide(target);
        let mut user = wide(account);
        let mut comment = wide("Meerkat device identity");
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: comment.as_mut_ptr(),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..CREDENTIALW::default()
        };
        // SAFETY: every pointer is valid for the call, which copies what it keeps.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(failure("save the device key"));
        }
        Ok(())
    }

    pub(super) fn remove(target: &str) -> Result<(), ClientError> {
        let target = wide(target);
        // SAFETY: a NUL-terminated name.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(code) if code as u32 == ERROR_NOT_FOUND => Ok(()),
                _ => Err(failure("remove the device key")),
            };
        }
        Ok(())
    }

    /// A named mutex of this session, held until dropped.
    pub(super) struct Lock(OwnedHandle);

    impl Lock {
        pub(super) fn acquire(target: &str) -> Result<Self, ClientError> {
            // Kernel object names cannot carry every character a target can: name it by
            // the target's FNV-1a hash.
            let hash = target
                .encode_utf16()
                .fold(0xcbf2_9ce4_8422_2325_u64, |hash, unit| {
                    (hash ^ u64::from(unit)).wrapping_mul(0x0100_0000_01b3)
                });
            let name = wide(&format!(r"Local\meerkat-credential-{hash:016x}"));
            // SAFETY: default security, not owned yet, a NUL-terminated name.
            let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if raw.is_null() {
                return Err(failure("lock the device key"));
            }
            // SAFETY: a new handle that nothing else owns.
            let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
            // SAFETY: a live mutex handle. An abandoned mutex is ours now: its holder died.
            match unsafe { WaitForSingleObject(mutex.as_raw_handle(), LOCK_WAIT_MS) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(mutex)),
                _ => Err(ClientError::Connect(
                    "another Meerkat process holds the device key".into(),
                )),
            }
        }
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            // SAFETY: a mutex this thread owns.
            unsafe { ReleaseMutex(self.0.as_raw_handle()) };
        }
    }
}

#[cfg(test)]
mod peer_signature_tests {
    use super::*;
    #[test]
    fn peer_signatures_use_the_existing_key_and_fixed_width_encoding() {
        let key = DeviceKey::generate().unwrap();
        let signature = key.sign_peer(b"bound challenge").unwrap();
        assert_eq!(signature.len(), 64);
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_FIXED,
            key.key.public_key().as_ref(),
        )
        .verify(b"bound challenge", &signature)
        .unwrap();
    }
}
