use meerkat_protocol::{
    v1 as pb,
    view::{HostSettingsPatch, PeerStatus},
};

#[test]
fn peer_patch_presence_is_complete_and_zero_or_overflow_advertised_ports_are_refused() {
    let patch = pb::HostSettingsPatch {
        peer_connectivity: Some(pb::PeerConnectivitySettings {
            bind_address: "127.0.0.1:0".into(),
            advertised_addresses: vec![pb::PeerDirectAddress {
                host: "example.com".into(),
                port: 443,
            }],
            relay_urls: vec![],
            automatic_port_mapping: false,
            relay_qad: None,
        }),
        ..Default::default()
    };
    let value = HostSettingsPatch::try_from(patch.clone()).unwrap();
    assert_eq!(pb::HostSettingsPatch::from(value), patch);
    for port in [0, 65536] {
        let mut bad = patch.clone();
        bad.peer_connectivity.as_mut().unwrap().advertised_addresses[0].port = port;
        assert!(HostSettingsPatch::try_from(bad).is_err());
    }
    let mut bad = patch;
    bad.peer_connectivity.as_mut().unwrap().relay_urls = vec!["https://relay.example/".into(); 5];
    assert!(HostSettingsPatch::try_from(bad).is_err());
}
#[test]
fn peer_status_cannot_claim_listening_without_bound_endpoint_or_off_with_failure() {
    let valid = pb::DesktopPeerStatus {
        state: pb::DesktopListenerState::Listening as i32,
        bound_address: Some("127.0.0.1:47616".into()),
        endpoint_id: vec![7; 32],
        direct_addresses: vec![],
        relay_urls: vec![],
        error: None,
    };
    assert_eq!(
        pb::DesktopPeerStatus::from(PeerStatus::try_from(valid.clone()).unwrap()),
        valid
    );
    let mut bad = valid.clone();
    bad.bound_address = Some("127.0.0.1:0".into());
    assert!(PeerStatus::try_from(bad).is_err());
    let mut bad = valid;
    bad.endpoint_id.pop();
    assert!(PeerStatus::try_from(bad).is_err());
    let bad = pb::DesktopPeerStatus {
        state: pb::DesktopListenerState::Off as i32,
        error: Some(pb::Failure {
            code: "x".into(),
            message: "failed".into(),
        }),
        ..Default::default()
    };
    assert!(PeerStatus::try_from(bad).is_err());
}

#[test]
fn peer_patch_round_trips_omitted_empty_and_configured_qad() {
    let relay = "https://relay.example/";
    for relay_qad in [
        None,
        Some(pb::RelayQadConfig { ports: vec![] }),
        Some(pb::RelayQadConfig {
            ports: vec![pb::RelayQadPort {
                relay_url: relay.into(),
                udp_port: 50555,
            }],
        }),
    ] {
        let patch = pb::HostSettingsPatch {
            peer_connectivity: Some(pb::PeerConnectivitySettings {
                bind_address: "127.0.0.1:0".into(),
                relay_urls: vec![relay.into()],
                relay_qad,
                ..Default::default()
            }),
            ..Default::default()
        };
        let decoded = HostSettingsPatch::try_from(patch.clone()).unwrap();
        assert_eq!(pb::HostSettingsPatch::from(decoded), patch);
    }
}

#[test]
fn peer_patch_rejects_zero_overflow_and_duplicate_qad_ports() {
    let port = |udp_port| pb::RelayQadPort {
        relay_url: "https://relay.example/".into(),
        udp_port,
    };
    for ports in [vec![port(0)], vec![port(65536)], vec![port(1), port(2)]] {
        let patch = pb::HostSettingsPatch {
            peer_connectivity: Some(pb::PeerConnectivitySettings {
                bind_address: "127.0.0.1:0".into(),
                relay_urls: vec![port(1).relay_url],
                relay_qad: Some(pb::RelayQadConfig { ports }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(HostSettingsPatch::try_from(patch).is_err());
    }
}
