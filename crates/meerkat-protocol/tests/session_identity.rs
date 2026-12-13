use meerkat_protocol::view::{HostId, Provider, SessionKey};
use std::collections::HashMap;

#[test]
fn same_service_session_id_on_different_hosts_or_providers_keeps_separate_state() {
    let host_a = HostId::new("host-a").unwrap();
    let host_b = HostId::new("host-b").unwrap();
    let mut drafts = HashMap::new();
    drafts.insert(
        SessionKey::new(host_a.clone(), Provider::Codex, "same-id").unwrap(),
        "draft-a",
    );
    drafts.insert(
        SessionKey::new(host_b, Provider::Codex, "same-id").unwrap(),
        "draft-b",
    );
    drafts.insert(
        SessionKey::new(host_a.clone(), Provider::Claude, "same-id").unwrap(),
        "draft-c",
    );
    assert_eq!(drafts.len(), 3);
    assert_eq!(
        drafts[&SessionKey::new(host_a, Provider::Codex, "same-id").unwrap()],
        "draft-a"
    );
}

#[test]
fn session_identity_rejects_unknown_provider_and_missing_session_id() {
    assert!(Provider::try_from(0).is_err());
    assert!(Provider::try_from(999).is_err());
    assert!(SessionKey::new(HostId::new("host-a").unwrap(), Provider::Codex, "").is_err());
}

#[test]
fn antigravity_session_address_round_trips() {
    use meerkat_protocol::{v1, view::SessionAddress};
    let wire = v1::SessionAddress {
        provider: 3,
        session_id: "acp-session".into(),
    };
    let address = SessionAddress::try_from(wire.clone()).unwrap();
    assert_eq!(v1::SessionAddress::from(address), wire);
}
