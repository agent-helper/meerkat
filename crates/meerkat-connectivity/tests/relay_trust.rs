use base64::{Engine, engine::general_purpose::STANDARD};
use meerkat_connectivity::trust::RelayTrust;
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};

fn bundle(origin: &str) -> Vec<u8> {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = params.self_signed(&KeyPair::generate().unwrap()).unwrap();
    serde_json::to_vec(
        &serde_json::json!({"version": 1, "origin": origin, "ca_der": STANDARD.encode(ca.der())}),
    )
    .unwrap()
}

#[test]
fn import_requires_canonical_origin_and_deliberate_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("operator.json");
    let origin = "https://127.0.0.1:8443";
    let first = bundle(origin);
    for invalid in [
        "https://127.0.0.1:8443/",
        "https://LOCALHOST",
        "http://localhost",
        "https://localhost:443",
    ] {
        assert!(RelayTrust::from_bundle(&bundle(invalid)).is_err());
    }
    std::fs::write(&file, &first).unwrap();
    RelayTrust::import(dir.path(), &file, false).unwrap();
    RelayTrust::import(dir.path(), &file, false).unwrap();
    let next = bundle(origin);
    std::fs::write(&file, &next).unwrap();
    assert!(RelayTrust::import(dir.path(), &file, false).is_err());
    assert_eq!(
        RelayTrust::load(dir.path()).unwrap(),
        RelayTrust::from_bundle(&first).unwrap()
    );
    RelayTrust::import(dir.path(), &file, true).unwrap();
    assert_eq!(
        RelayTrust::load(dir.path()).unwrap(),
        RelayTrust::from_bundle(&next).unwrap()
    );
}

#[test]
fn imported_bytes_and_ca_constraints_are_validated_before_persistence() {
    let origin = "https://[::1]:8443";
    let file = bundle(origin);
    let (preview_origin, fingerprint) = RelayTrust::inspect_bundle(&file).unwrap();
    assert_eq!(preview_origin, origin);
    assert_eq!(fingerprint.split(':').count(), 32);
    let cert = rcgen::generate_simple_self_signed(vec!["::1".into()])
        .unwrap()
        .cert;
    let invalid_leaf = serde_json::to_vec(&serde_json::json!({
        "version": 1, "origin": origin, "ca_der": STANDARD.encode(cert.der())
    }))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    for bytes in [&invalid_leaf, &vec![b' '; 32 * 1024 + 1]] {
        assert!(RelayTrust::import_bundle(dir.path(), bytes, false).is_err());
    }
    assert_eq!(RelayTrust::load(dir.path()).unwrap(), RelayTrust::default());
}

#[test]
fn competing_first_imports_never_replace_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let first = bundle("https://localhost:8443");
    let second = bundle("https://localhost:8443");
    let gate = std::sync::Barrier::new(2);
    let import = |bytes: &[u8]| {
        gate.wait();
        RelayTrust::import_bundle(dir.path(), bytes, false).is_ok()
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| import(&first));
        let b = scope.spawn(|| import(&second));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a, b);
    let expected = if a { &first } else { &second };
    assert_eq!(
        RelayTrust::load(dir.path()).unwrap(),
        RelayTrust::from_bundle(expected).unwrap()
    );
}
