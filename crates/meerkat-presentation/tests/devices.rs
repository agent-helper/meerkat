use meerkat_presentation::devices::short_fingerprint;

#[test]
fn a_device_is_named_by_six_hex_digits_of_its_public_key() {
    // base64url of "hello"; SHA-256 begins 2c f2 4d.
    assert_eq!(short_fingerprint("aGVsbG8").as_deref(), Some("2CF24D"));
    // Not base64url (standard padding and `+`/`/` are not used): no fingerprint.
    assert_eq!(short_fingerprint("aGVsbG8="), None);
    assert_eq!(short_fingerprint("a+b/"), None);
}
