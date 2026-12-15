use meerkat_protocol::handshake::{AuthenticatedRole, HandshakeError, negotiate};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{Epoch, HostId, HostIdentity, ProtocolRevision, ServiceWelcome};
use prost::Message;

fn identity() -> HostIdentity {
    HostIdentity {
        host_id: HostId::new("host-a").unwrap(),
        epoch: Epoch::new("boot-1").unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0".into(),
        process_id: Some(4242),
        os_name: Some("macOS".into()),
        os_version: Some("26.1".into()),
        config_dir: None,
    }
}

fn hello() -> pb::ServiceHello {
    pb::ServiceHello {
        request_id: "hello-1".into(),
        protocol_revision: ProtocolRevision::CURRENT.0,
        profile: pb::ClientProfile::Desktop as i32,
    }
}

#[test]
fn desktop_profile_does_not_grant_controller_management() {
    let welcome = negotiate(
        &hello(),
        &identity(),
        AuthenticatedRole::Controller,
        pb::ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: true,
        },
    )
    .unwrap();
    assert_eq!(welcome.request_id, "hello-1");
    assert_eq!(welcome.profile, pb::ClientProfile::Desktop as i32);
    assert_eq!(welcome.role, pb::DeviceRole::Controller as i32);
    assert!(!welcome.capabilities.as_ref().unwrap().management);
}

#[test]
fn owner_cannot_advertise_management_the_host_does_not_support() {
    let welcome = negotiate(
        &hello(),
        &identity(),
        AuthenticatedRole::Owner,
        pb::ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: false,
        },
    )
    .unwrap();
    assert_eq!(welcome.role, pb::DeviceRole::Owner as i32);
    assert!(!welcome.capabilities.unwrap().management);
}

#[test]
fn missing_and_unknown_profiles_and_revisions_are_refused() {
    for profile in [0, 999] {
        let mut request = hello();
        request.profile = profile;
        assert!(matches!(
            negotiate(
                &request,
                &identity(),
                AuthenticatedRole::Owner,
                pb::ServiceCapabilities {
                    github: true,
                    github_icon_refresh: true,
                    host_metrics: true,
                    desktop: true,
                    management: true
                }
            ),
            Err(HandshakeError::UnsupportedProfile)
        ));
    }
    for revision in [0, 2, 4] {
        let mut request = hello();
        request.protocol_revision = revision;
        assert!(matches!(
            negotiate(
                &request,
                &identity(),
                AuthenticatedRole::Owner,
                pb::ServiceCapabilities {
                    github: true,
                    github_icon_refresh: true,
                    host_metrics: true,
                    desktop: true,
                    management: true
                }
            ),
            Err(HandshakeError::RevisionMismatch { .. })
        ));
    }
}

#[test]
fn unsupported_desktop_is_refused_instead_of_silently_returning_mobile() {
    assert!(matches!(
        negotiate(
            &hello(),
            &identity(),
            AuthenticatedRole::Owner,
            pb::ServiceCapabilities {
                github: true,
                github_icon_refresh: true,
                host_metrics: true,
                desktop: false,
                management: true
            }
        ),
        Err(HandshakeError::UnsupportedProfile)
    ));
}

#[test]
fn opaque_identity_and_request_ids_are_validated() {
    for value in ["", "  ", "a\nb"] {
        assert!(HostId::new(value).is_err());
        assert!(Epoch::new(value).is_err());
    }
    assert!(HostId::new("x".repeat(257)).is_err());
    for request_id in ["".to_owned(), "x".repeat(257), "a\nb".into()] {
        let mut request = hello();
        request.request_id = request_id;
        assert!(matches!(
            negotiate(
                &request,
                &identity(),
                AuthenticatedRole::Owner,
                pb::ServiceCapabilities {
                    github: true,
                    github_icon_refresh: true,
                    host_metrics: true,
                    desktop: true,
                    management: true
                }
            ),
            Err(HandshakeError::InvalidField("request_id"))
        ));
    }
}

#[test]
fn welcome_roundtrip_keeps_persistent_identity_separate_from_epoch() {
    let welcome = negotiate(
        &hello(),
        &identity(),
        AuthenticatedRole::Owner,
        pb::ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: true,
        },
    )
    .unwrap();
    let bytes = meerkat_protocol::encode_frame(&welcome);
    let body = meerkat_protocol::decode_frame(&bytes).unwrap();
    let decoded =
        ServiceWelcome::try_from(pb::ServiceWelcome::decode(body.as_slice()).unwrap()).unwrap();
    assert_eq!(decoded.identity.host_id.as_str(), "host-a");
    assert_eq!(decoded.identity.epoch.as_str(), "boot-1");
    assert_eq!(decoded.identity.service_version, "0.1.0");
    assert_eq!(
        decoded.identity.protocol_revision,
        ProtocolRevision::CURRENT
    );
    assert_eq!(decoded.identity.process_id, Some(4242));
    assert_eq!(decoded.identity.os_name.as_deref(), Some("macOS"));
    assert_eq!(decoded.identity.os_version.as_deref(), Some("26.1"));
    assert_eq!(pb::ServiceWelcome::from(decoded), welcome);
}

#[test]
fn reported_operating_system_is_optional_but_never_blank() {
    let mut identity = pb::HostIdentity::from(identity());
    identity.os_name = None;
    identity.os_version = None;
    let decoded = HostIdentity::try_from(identity.clone()).unwrap();
    assert_eq!((decoded.os_name, decoded.os_version), (None, None));
    for blank in ["", "  ", "a\nb"] {
        let mut named = identity.clone();
        named.os_name = Some(blank.into());
        assert!(HostIdentity::try_from(named).is_err());
        let mut versioned = identity.clone();
        versioned.os_version = Some(blank.into());
        assert!(HostIdentity::try_from(versioned).is_err());
    }
}

#[test]
fn client_refuses_incomplete_unknown_or_contradictory_welcome() {
    let welcome = negotiate(
        &hello(),
        &identity(),
        AuthenticatedRole::Owner,
        pb::ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: true,
        },
    )
    .unwrap();
    let mut cases = Vec::new();
    let mut bad = welcome.clone();
    bad.identity = None;
    cases.push(bad);
    let mut bad = welcome.clone();
    bad.capabilities = None;
    cases.push(bad);
    let mut bad = welcome.clone();
    bad.role = 999;
    cases.push(bad);
    let mut bad = welcome.clone();
    bad.profile = 999;
    cases.push(bad);
    let mut bad = welcome.clone();
    bad.identity.as_mut().unwrap().protocol_revision = 2;
    cases.push(bad);
    let mut bad = welcome.clone();
    bad.identity.as_mut().unwrap().service_version.clear();
    cases.push(bad);
    let mut bad = welcome.clone();
    bad.role = pb::DeviceRole::Controller as i32;
    cases.push(bad);
    let mut bad = welcome;
    bad.capabilities.as_mut().unwrap().desktop = false;
    cases.push(bad);
    for bad in cases {
        assert!(ServiceWelcome::try_from(bad).is_err());
    }
}
