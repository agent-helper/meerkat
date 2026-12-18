#[test]
fn invalid_startup_exits_failure_without_echoing_input_or_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("relay.toml");
    std::fs::write(&path, "private_key = 'SECRET-INPUT-MUST-NOT-BE-LOGGED'\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_meerkat-connectivity-server"))
        .arg("--config")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "invalid config must never start a permissive relay"
    );
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("SECRET-INPUT"));
    assert!(!stderr.contains(&*path.to_string_lossy()));
    assert!(stderr.contains("configuration"));
}

fn admin(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_meerkat-connectivity-server"))
        .args(args)
        .arg("--dir")
        .arg(dir)
        .output()
        .unwrap()
}

#[test]
fn private_ca_lifecycle() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tls");
    let args = ["init", "--origin", "https://127.0.0.1:8443/"];
    let init = admin(&dir, &args);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert_eq!(admin(&dir, &args).stdout, init.stdout);
    meerkat_connectivity_server::Config::load(&dir.join("config.toml")).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("admission.toml")).unwrap(),
        "endpoint_ids = []\n"
    );
    assert!(
        !admin(&dir, &["init", "--origin", "https://other.example"])
            .status
            .success()
    );
    let export = || admin(&dir, &["export-trust"]);
    let trust = export().stdout;
    let json: serde_json::Value = serde_json::from_slice(&trust).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["origin"], "https://127.0.0.1:8443");
    use base64::Engine;
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(json["ca_der"].as_str().unwrap())
            .unwrap(),
        fs::read(dir.join("admin/ca.der")).unwrap()
    );
    assert!(admin(&dir, &["export-trust", "--qr"]).status.success());
    let leaf = dir.join("server-cert.pem");
    let serial = || {
        let pem = fs::read(&leaf).unwrap();
        let der = rustls_pemfile::certs(&mut pem.as_slice())
            .next()
            .unwrap()
            .unwrap();
        let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
        cert.raw_serial().to_vec()
    };
    let original_serial = serial();
    let original = fs::read(&leaf).unwrap();
    let key = fs::read(dir.join("server-key.pem")).unwrap();
    assert_eq!(admin(&dir, &["renew"]).stdout, b"current\n");
    assert_eq!(fs::read(&leaf).unwrap(), original);
    assert_eq!(admin(&dir, &["renew", "--force"]).stdout, b"renewed\n");
    assert_ne!(fs::read(&leaf).unwrap(), original);
    assert_ne!(serial(), original_serial);
    assert_eq!(fs::read(dir.join("server-key.pem")).unwrap(), key);
    assert_eq!(trust, export().stdout);
    fs::write(dir.join("admin/ca-key.pem"), b"broken").unwrap();
    assert!(!admin(&dir, &["renew", "--force"]).status.success());
    assert!(!admin(&dir, &args).status.success());
}

#[test]
fn private_ca_requires_https_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tls");
    for origin in [
        "http://example.org",
        "https://foo@example.org",
        "https://example.org/path",
        "https://example.org?x",
        "https://example.org/#",
        "https://example.org/a/..",
    ] {
        assert!(
            !admin(&dir, &["init", "--origin", origin]).status.success(),
            "{origin}"
        );
        assert!(!dir.exists());
    }
}

#[test]
fn concurrent_init_returns_one_identity_and_scopes_tls_to_host() {
    use rustls::{
        RootCertStore,
        client::{WebPkiServerVerifier, danger::ServerCertVerifier},
        pki_types::{CertificateDer, ServerName, UnixTime},
    };
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("relay");
    let args = ["init", "--origin", "https://LAN.example:443/"];
    std::thread::scope(|scope| {
        let starts: Vec<_> = (0..4).map(|_| scope.spawn(|| admin(&dir, &args))).collect();
        let outputs: Vec<_> = starts
            .into_iter()
            .map(|start| start.join().unwrap())
            .collect();
        assert!(
            outputs
                .iter()
                .all(|out| out.status.success() && out.stdout == outputs[0].stdout)
        );
    });
    let bundle: serde_json::Value =
        serde_json::from_slice(&admin(&dir, &["export-trust"]).stdout).unwrap();
    assert_eq!(bundle["origin"], "https://lan.example");
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(
            std::fs::read(dir.join("admin/ca.der")).unwrap(),
        ))
        .unwrap();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider().into();
    let verifier = WebPkiServerVerifier::builder_with_provider(roots.into(), provider)
        .build()
        .unwrap();
    let pem = std::fs::read(dir.join("server-cert.pem")).unwrap();
    let leaf = rustls_pemfile::certs(&mut pem.as_slice())
        .next()
        .unwrap()
        .unwrap();
    let verify = |name| {
        verifier.verify_server_cert(
            &leaf,
            &[],
            &ServerName::try_from(name).unwrap(),
            &[],
            UnixTime::now(),
        )
    };
    assert!(verify("lan.example").is_ok());
    assert!(verify("other.example").is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for (path, expected) in [
            ("admin", 0o700),
            ("admin/ca-key.pem", 0o600),
            ("server-key.pem", 0o600),
            ("server-cert.pem", 0o644),
        ] {
            assert_eq!(
                std::fs::metadata(dir.join(path))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                expected
            );
        }
    }
}

#[test]
fn renew_replaces_expiring_certificate_without_force() {
    use rcgen::{CertificateParams, Issuer, KeyPair};
    use rustls::pki_types::CertificateDer;
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("relay");
    assert!(
        admin(&dir, &["init", "--origin", "https://[::1]:7345"])
            .status
            .success()
    );
    let key = |path| KeyPair::from_pem(&std::fs::read_to_string(dir.join(path)).unwrap()).unwrap();
    let ca = CertificateDer::from(std::fs::read(dir.join("admin/ca.der")).unwrap());
    let issuer = Issuer::from_ca_cert_der(&ca, key("admin/ca-key.pem")).unwrap();
    let mut params = CertificateParams::new(vec!["::1".into()]).unwrap();
    params.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(10);
    let expiring = params
        .signed_by(&key("server-key.pem"), &issuer)
        .unwrap()
        .pem();
    std::fs::write(dir.join("server-cert.pem"), expiring).unwrap();
    assert_eq!(admin(&dir, &["renew"]).stdout, b"renewed\n");
    assert_eq!(admin(&dir, &["renew"]).stdout, b"current\n");
}

#[test]
fn export_managed_trust_uses_configured_origin_and_checks_certificate() {
    use std::fs;
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("relay");
    assert!(
        admin(&dir, &["init", "--origin", "https://127.0.0.1:8443"])
            .status
            .success()
    );
    let export = || admin(&dir, &["export-trust", "--managed"]);
    assert!(!export().status.success());
    let path = dir.join("config.toml");
    let original = fs::read_to_string(&path).unwrap();
    let configure = |origin| {
        fs::write(&path, format!("{original}\n[managed]\nbind_addr = \"127.0.0.1:9443\"\npublic_origin = \"{origin}\"\ndeployment_id = \"example\"\nsecret_file = \"secret\"\nstate_file = \"state\"\n")).unwrap()
    };
    configure("https://127.0.0.1:9443");
    let exported = export();
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    let control: serde_json::Value = serde_json::from_slice(&exported.stdout).unwrap();
    let relay: serde_json::Value =
        serde_json::from_slice(&admin(&dir, &["export-trust"]).stdout).unwrap();
    assert_eq!(control["origin"], "https://127.0.0.1:9443");
    assert_eq!(control["ca_der"], relay["ca_der"]);
    assert!(
        admin(&dir, &["export-trust", "--managed", "--qr"])
            .status
            .success()
    );
    configure("https://other.example:9443");
    assert!(!export().status.success());
    assert!(export().stdout.is_empty());
}

#[test]
fn private_ca_leaves_identify_their_signer_for_strict_tls() {
    use x509_parser::extensions::ParsedExtension;
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("relay");
    assert!(
        admin(&dir, &["init", "--origin", "https://127.0.0.1:8443"])
            .status
            .success()
    );
    let ca_der = std::fs::read(dir.join("admin/ca.der")).unwrap();
    let (_, ca) = x509_parser::parse_x509_certificate(&ca_der).unwrap();
    let ski = ca
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            ParsedExtension::SubjectKeyIdentifier(id) => Some(id.0),
            _ => None,
        })
        .expect("a CA must have a subject key identifier");
    let pem = std::fs::read(dir.join("server-cert.pem")).unwrap();
    let leaf_der = rustls_pemfile::certs(&mut pem.as_slice())
        .next()
        .unwrap()
        .unwrap();
    let (_, leaf) = x509_parser::parse_x509_certificate(&leaf_der).unwrap();
    let aki = leaf
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            ParsedExtension::AuthorityKeyIdentifier(aki) => {
                aki.key_identifier.as_ref().map(|id| id.0)
            }
            _ => None,
        });
    assert_eq!(aki, Some(ski), "leaf must identify issuing CA");
    assert!(
        leaf.subject().iter().next().is_some()
            || leaf.subject_alternative_name().unwrap().unwrap().critical
    );
}
