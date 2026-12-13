use meerkat_connectivity::identity::{decode_p256_spki, encode_p256_spki};

#[test]
fn stored_p256_device_key_keeps_its_spki_encoding() {
    let stored = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEjSR3-FiTDpUJ93TZZjFN8OLh91hn0w9txRlLR8aOilDtg-1pbZXMhZMy0ruwtgWqwwtFSGAy6Rhg292m7m3fAg";
    let point = [
        4, 141, 36, 119, 248, 88, 147, 14, 149, 9, 247, 116, 217, 102, 49, 77, 240, 226, 225, 247,
        88, 103, 211, 15, 109, 197, 25, 75, 71, 198, 142, 138, 80, 237, 131, 237, 105, 109, 149,
        204, 133, 147, 50, 210, 187, 176, 182, 5, 170, 195, 11, 69, 72, 96, 50, 233, 24, 96, 219,
        221, 166, 238, 109, 223, 2,
    ];
    assert_eq!(decode_p256_spki(stored), Some(point));
    assert_eq!(encode_p256_spki(&point), stored);
    assert_eq!(decode_p256_spki(&stored[..stored.len() - 4]), None);
    assert_eq!(decode_p256_spki("MA"), None);
}
