use meerkat_protocol::connectivity::{self as peer, FrameError, PeerCapabilities, StreamKind};

#[test]
fn shared_length_fixtures_reject_before_payload_allocation() {
    for line in include_str!("../../../proto/fixtures/connectivity/lengths.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        let bytes: Vec<u8> = fields[0]
            .as_bytes()
            .chunks(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect();
        let limit = fields[1].parse().unwrap();
        let expected: u32 = fields[2].parse().unwrap();
        let result = peer::decode_length_prefix(&bytes, limit);
        if expected == 0 {
            assert!(result.is_err(), "{line}");
        } else {
            assert_eq!(result.unwrap(), expected, "{line}");
        }
    }
}

#[test]
fn incompatible_versions_and_unknown_streams_are_rejected() {
    assert!(matches!(
        peer::validate_version(2),
        Err(FrameError::IncompatibleVersion(2))
    ));
    assert!(peer::validate_version(1).is_ok());
    assert!(StreamKind::try_from(0).is_err());
    assert!(StreamKind::try_from(99).is_err());
    assert_eq!(StreamKind::try_from(1).unwrap(), StreamKind::Control);
    assert_eq!(StreamKind::try_from(2).unwrap(), StreamKind::Attachment);
}

#[test]
fn capabilities_intersect_and_refuse_invalid_limits() {
    let native = PeerCapabilities {
        max_frame_bytes: 134217728,
        max_bulk_streams: 4,
    };
    let web = PeerCapabilities {
        max_frame_bytes: 1048576,
        max_bulk_streams: 2,
    };
    assert_eq!(peer::negotiate(native, web).unwrap(), web);
    assert_eq!(peer::negotiate(web, native).unwrap(), web);
    assert!(
        peer::negotiate(
            native,
            PeerCapabilities {
                max_frame_bytes: 0,
                ..web
            }
        )
        .is_err()
    );
    assert!(
        peer::negotiate(
            native,
            PeerCapabilities {
                max_frame_bytes: 134217729,
                ..web
            }
        )
        .is_err()
    );
    assert!(
        peer::negotiate(
            native,
            PeerCapabilities {
                max_bulk_streams: 5,
                ..web
            }
        )
        .is_err()
    );
    assert_eq!(
        peer::negotiate(
            native,
            PeerCapabilities {
                max_bulk_streams: 0,
                ..web
            }
        )
        .unwrap()
        .max_bulk_streams,
        0
    );
}

#[test]
fn identity_binding_encoding_matches_language_independent_fixture() {
    let expected = include_bytes!("../../../proto/fixtures/connectivity/binding.bin");
    assert_eq!(
        peer::binding_transcript("host-test", &[4; 65], &[1; 32], 42),
        expected
    );
    assert_ne!(
        peer::binding_transcript("host-tes", &[4; 65], &[1; 32], 42),
        expected
    );
}

#[test]
fn auth_transcript_binds_both_peers_channel_and_negotiated_capabilities() {
    let caps = PeerCapabilities {
        max_frame_bytes: 1048576,
        max_bulk_streams: 2,
    };
    let expected = include_bytes!("../../../proto/fixtures/connectivity/auth.bin");
    assert_eq!(
        peer::auth_transcript(
            &[1; 32],
            &[2; 32],
            &[3; 32],
            &[4; 32],
            &[5; 32],
            "device-test",
            caps
        ),
        expected
    );
    assert_ne!(
        peer::auth_transcript(
            &[2; 32],
            &[1; 32],
            &[3; 32],
            &[4; 32],
            &[5; 32],
            "device-test",
            caps
        ),
        expected
    );
    assert_ne!(
        peer::auth_transcript(
            &[1; 32],
            &[2; 32],
            &[3; 32],
            &[9; 32],
            &[5; 32],
            "device-test",
            caps
        ),
        expected
    );
}

#[test]
fn control_envelope_disambiguates_auth_pair_error_and_business_frame() {
    use meerkat_protocol::v1::{PeerControl, peer_control::Body};
    use prost::Message;
    for line in include_str!("../../../proto/fixtures/connectivity/control.tsv").lines() {
        let (kind, hex) = line.split_once(' ').unwrap();
        let bytes: Vec<u8> = hex
            .as_bytes()
            .chunks(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect();
        let body = PeerControl::decode(bytes.as_slice()).unwrap().body.unwrap();
        assert!(matches!(
            (kind, body),
            ("authenticate", Body::Authenticate(_))
                | ("pair", Body::Pair(_))
                | ("error", Body::Error(_))
                | ("frame", Body::Frame(_))
        ));
    }
}

#[test]
fn pairing_proof_is_separate_from_auth_and_binds_invitation_and_new_key() {
    let caps = PeerCapabilities {
        max_frame_bytes: 1048576,
        max_bulk_streams: 2,
    };
    let context = peer::auth_transcript(&[1; 32], &[2; 32], &[3; 32], &[4; 32], &[5; 32], "", caps);
    let proof = peer::pair_transcript(&context, &[6; 16], &[4; 65], "phone");
    assert_ne!(proof, context);
    assert_ne!(
        proof,
        peer::pair_transcript(&context, &[7; 16], &[4; 65], "phone")
    );
    assert_ne!(
        proof,
        peer::pair_transcript(&context, &[6; 16], &[5; 65], "phone")
    );
    assert_ne!(
        proof,
        peer::pair_transcript(&context, &[6; 16], &[4; 65], "other")
    );
}

#[test]
fn pair_transcript_matches_shared_swift_fixture() {
    let caps = PeerCapabilities {
        max_frame_bytes: 1048576,
        max_bulk_streams: 2,
    };
    let context = peer::auth_transcript(&[1; 32], &[2; 32], &[3; 32], &[4; 32], &[5; 32], "", caps);
    assert_eq!(
        peer::pair_transcript(&context, &[6; 16], &[4; 65], "device-test"),
        include_bytes!("../../../proto/fixtures/connectivity/pair.bin")
    );
}
