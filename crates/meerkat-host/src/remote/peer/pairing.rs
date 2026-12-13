//! One active invitation per Host, consumed atomically by its authority.
use meerkat_protocol::{
    connectivity::{INVITATION_BYTES, INVITATION_TTL_SECS},
    view::DeviceRole,
};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub struct Invitation([u8; INVITATION_BYTES]);
impl Invitation {
    pub fn as_bytes(&self) -> &[u8; INVITATION_BYTES] {
        &self.0
    }
}
impl std::fmt::Debug for Invitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invitation(<redacted>)")
    }
}
struct Pending {
    digest: [u8; 32],
    expires: Instant,
    role: DeviceRole,
    generation: u64,
}
#[derive(Default)]
pub struct InvitationBook {
    pending: Mutex<Option<Pending>>,
}
impl InvitationBook {
    /// Replaces any previous invite; only the Host selects the granted role.
    pub fn issue(&self, role: DeviceRole, now: Instant) -> Result<Invitation, &'static str> {
        self.issue_tracked(role, 0, now)
    }
    pub(crate) fn issue_tracked(
        &self,
        role: DeviceRole,
        generation: u64,
        now: Instant,
    ) -> Result<Invitation, &'static str> {
        let mut secret = [0; INVITATION_BYTES];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| "invitation RNG failed")?;
        let hash = digest(&SHA256, &secret)
            .as_ref()
            .try_into()
            .expect("SHA256 length");
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "invitation authority unavailable")?;
        *pending = Some(Pending {
            digest: hash,
            expires: now + Duration::from_secs(INVITATION_TTL_SECS),
            role,
            generation,
        });
        Ok(Invitation(secret))
    }
    /// A wrong guess does not destroy a valid invitation; expiry always removes it.
    /// Caller verifies the new device's bound possession proof before consuming.
    pub fn consume(&self, secret: &[u8], now: Instant) -> Option<DeviceRole> {
        self.consume_tracked(secret, now).map(|(role, _)| role)
    }
    pub(crate) fn consume_tracked(&self, secret: &[u8], now: Instant) -> Option<(DeviceRole, u64)> {
        if secret.len() != INVITATION_BYTES {
            return None;
        }
        let mut slot = self.pending.lock().ok()?;
        let pending = slot.as_ref()?;
        if now >= pending.expires {
            *slot = None;
            return None;
        }
        let hash = digest(&SHA256, secret);
        if !bool::from(pending.digest.ct_eq(hash.as_ref())) {
            return None;
        }
        slot.take().map(|entry| (entry.role, entry.generation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invitation_consumption_returns_its_original_generation_and_role() {
        let book = InvitationBook::default();
        let now = Instant::now();
        let a = book.issue_tracked(DeviceRole::Owner, 7, now).unwrap();
        assert_eq!(a.as_bytes().len(), 16);
        assert_eq!(
            book.consume_tracked(a.as_bytes(), now),
            Some((DeviceRole::Owner, 7))
        );
        let old = book.issue_tracked(DeviceRole::Owner, 8, now).unwrap();
        let b = book.issue_tracked(DeviceRole::Controller, 9, now).unwrap();
        assert_eq!(book.consume_tracked(old.as_bytes(), now), None);
        assert_eq!(
            book.consume_tracked(b.as_bytes(), now),
            Some((DeviceRole::Controller, 9))
        );
        assert_eq!(book.consume_tracked(b.as_bytes(), now), None);
    }
}
