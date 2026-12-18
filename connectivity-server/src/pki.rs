//! Administrative commands for a relay with a locally managed TLS identity.
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use qrcode::{QrCode, render::unicode::Dense1x2};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, ServerName};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};
use time::{Duration, OffsetDateTime};
use url::{Host, Url};
use x509_parser::parse_x509_certificate;

fn origin_url(input: &str) -> Result<Url> {
    let fail = "expected an HTTPS origin containing only a hostname or IP and optional port";
    let (scheme, rest) = input.split_once("://").context(fail)?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    ensure!(
        scheme.eq_ignore_ascii_case("https")
            && !authority.is_empty()
            && !authority.contains(['/', '\\', '?', '#', '@', '%'])
            && !input.chars().any(|c| c.is_whitespace() || c.is_control()),
        fail
    );
    let url = Url::parse(input).context(fail)?;
    ensure!(url.host().is_some() && url.port() != Some(0), fail);
    ServerName::try_from(san(&url)).map_err(|_| anyhow!(fail))?;
    Ok(url)
}

fn san(url: &Url) -> String {
    match url.host().expect("validated host") {
        Host::Ipv6(ip) => ip.to_string(),
        host => host.to_string(),
    }
}

fn mode(path: &Path, bits: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(bits))?;
    }
    #[cfg(not(unix))]
    let _ = (path, bits); // Inherit ACLs from the administrator's deployment directory.
    Ok(())
}

fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8], bits: u32) -> Result<()> {
    let mut file = File::create_new(path)?;
    mode(path, bits)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn new_ca(now: OffsetDateTime) -> Result<(KeyPair, rcgen::Certificate)> {
    let key = KeyPair::generate()?;
    let mut ca = CertificateParams::default();
    ca.distinguished_name = DistinguishedName::new();
    ca.distinguished_name
        .push(DnType::CommonName, "Meerkat Private Relay CA");
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    ca.not_before = now - Duration::minutes(5);
    ca.not_after = now + Duration::days(3650);
    let cert = ca.self_signed(&key)?;
    Ok((key, cert))
}

fn leaf_pem(url: &Url, key: &KeyPair, ca_der: &[u8], ca_key: KeyPair) -> Result<String> {
    let now = OffsetDateTime::now_utc();
    let (_, ca) = parse_x509_certificate(ca_der)?;
    ensure!(
        ca.is_ca()
            && ca.validity().is_valid()
            && ca.public_key().subject_public_key.data.as_ref() == ca_key.public_key_raw(),
        "private CA certificate and signing key must be valid and match"
    );
    let mut params = CertificateParams::new(vec![san(url)])?;
    // The server key remains stable across renewals, but every issued
    // certificate needs a distinct positive serial (RFC 5280 §4.1.2.2).
    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|_| anyhow!("cannot generate certificate serial"))?;
    serial[0] = (serial[0] & 0x7f) | 0x40;
    params.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));
    params.use_authority_key_identifier_extension = true;
    params.distinguished_name = DistinguishedName::new();
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.not_before = now - Duration::minutes(5);
    params.not_after = now + Duration::days(90);
    ensure!(
        params.not_after <= ca.validity().not_after.to_datetime(),
        "private CA expires within 90 days; provision and distribute a new CA explicitly"
    );
    let issuer = Issuer::from_ca_cert_der(&CertificateDer::from(ca_der), ca_key)?;
    Ok(params.signed_by(key, &issuer)?.pem())
}

fn read_key(path: &Path) -> Result<KeyPair> {
    Ok(KeyPair::from_pem(&fs::read_to_string(path)?)?)
}

pub fn init(dir: &Path, input: &str) -> Result<()> {
    let url = origin_url(input)?;
    let origin = url.origin().ascii_serialization();
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !dir.try_exists()? {
        // A sibling staging directory keeps incomplete state private. A concurrent
        // initializer can never replace the populated directory at publication.
        let stage = tempfile::tempdir_in(parent)?;
        mode(stage.path(), 0o700)?;
        let admin = stage.path().join("admin");
        fs::create_dir(&admin)?;
        mode(&admin, 0o700)?;
        write_file(&admin.join("issuance.lock"), b"", 0o600)?;
        let (ca_key, cert) = new_ca(OffsetDateTime::now_utc())?;
        let server_key = KeyPair::generate()?;
        write_file(
            &admin.join("ca-key.pem"),
            ca_key.serialize_pem().as_bytes(),
            0o600,
        )?;
        write_file(&admin.join("ca.der"), cert.der(), 0o600)?;
        write_file(&admin.join("origin"), origin.as_bytes(), 0o600)?;
        let leaf = leaf_pem(&url, &server_key, cert.der(), ca_key)?;
        write_file(
            &stage.path().join("server-cert.pem"),
            leaf.as_bytes(),
            0o644,
        )?;
        write_file(
            &stage.path().join("server-key.pem"),
            server_key.serialize_pem().as_bytes(),
            0o600,
        )?;
        let bind_ip = if matches!(url.host(), Some(Host::Ipv6(_))) {
            "[::]"
        } else {
            "0.0.0.0"
        };
        let port = url.port_or_known_default().context("missing HTTPS port")?;
        let config = format!(
            "https_bind_addr = \"{bind_ip}:{port}\"\ncertificate = \"server-cert.pem\"\nprivate_key = \"server-key.pem\"\nadmission_file = \"admission.toml\"\nmax_connections = 128\nreload_interval_ms = 250\nclient_rx_bytes_per_second = 8388608\n"
        );
        write_file(&stage.path().join("config.toml"), config.as_bytes(), 0o644)?;
        write_file(
            &stage.path().join("admission.toml"),
            b"endpoint_ids = []\n",
            0o644,
        )?;
        sync_dir(&admin)?;
        mode(stage.path(), 0o755)?;
        sync_dir(stage.path())?;
        if let Err(err) = fs::rename(stage.path(), dir)
            && !dir.try_exists()?
        {
            return Err(err.into());
        }
        sync_dir(parent)?;
    }
    ensure!(
        fs::read_to_string(dir.join("admin/origin"))? == origin,
        "existing private CA belongs to another origin"
    );
    inspect(dir, false, false)?;
    ensure!(
        dir.join("config.toml").is_file() && dir.join("admission.toml").is_file(),
        "existing deployment is incomplete"
    );
    export(dir, false, false)
}

fn managed_origin(dir: &Path, ca: &[u8]) -> Result<Url> {
    use rustls::{
        RootCertStore,
        client::{WebPkiServerVerifier, danger::ServerCertVerifier},
        pki_types::UnixTime,
    };
    let config = meerkat_connectivity_server::Config::load(&dir.join("config.toml"))?;
    let managed = config
        .managed
        .context("config.toml has no managed control listener")?;
    let origin = origin_url(&managed.public_origin)?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(ca))?;
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider().into();
    let verifier = WebPkiServerVerifier::builder_with_provider(roots.into(), provider).build()?;
    let file = File::open(&config.certificate)?;
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() <= 1024 * 1024,
        "invalid configured server certificate file"
    );
    let chain =
        rustls_pemfile::certs(&mut std::io::BufReader::new(file)).collect::<Result<Vec<_>, _>>()?;
    let (leaf, intermediates) = chain.split_first().context("missing server certificate")?;
    verifier
        .verify_server_cert(
            leaf,
            intermediates,
            &ServerName::try_from(san(&origin))?,
            &[],
            UnixTime::now(),
        )
        .context(
            "configured certificate must cover the managed origin and chain to the private CA",
        )?;
    Ok(origin)
}

pub fn export(dir: &Path, qr: bool, managed: bool) -> Result<()> {
    let ca = fs::read(dir.join("admin/ca.der"))?;
    let (rest, cert) = parse_x509_certificate(&ca)?;
    ensure!(
        rest.is_empty() && cert.is_ca(),
        "invalid private CA certificate"
    );
    cert.verify_signature(None)?;
    let origin = if managed {
        managed_origin(dir, &ca)?
    } else {
        origin_url(&fs::read_to_string(dir.join("admin/origin"))?)?
    };
    let bundle = serde_json::to_string(&serde_json::json!({
        "version": 1, "origin": origin.origin().ascii_serialization(), "ca_der": STANDARD.encode(ca),
    }))?;
    if qr {
        let qr = QrCode::new(bundle.as_bytes())?;
        println!("{}", qr.render::<Dense1x2>().build());
    } else {
        println!("{bundle}");
    }
    Ok(())
}

fn inspect(dir: &Path, renew: bool, force: bool) -> Result<bool> {
    let admin = dir.join("admin");
    // Lock an immutable inode for the whole read/issue/replace operation.
    let lock = File::options()
        .read(true)
        .write(true)
        .open(admin.join("issuance.lock"))?;
    lock.lock()?;
    let url = origin_url(&fs::read_to_string(admin.join("origin"))?)?;
    let ca_der = fs::read(admin.join("ca.der"))?;
    let (_, ca) = parse_x509_certificate(&ca_der)?;
    let ca_key = read_key(&admin.join("ca-key.pem"))?;
    ensure!(
        ca.is_ca()
            && ca.validity().is_valid()
            && ca.public_key().subject_public_key.data.as_ref() == ca_key.public_key_raw(),
        "invalid or mismatched private CA identity"
    );
    ca.verify_signature(None)?;
    let key = read_key(&dir.join("server-key.pem"))?;
    let path = dir.join("server-cert.pem");
    let file = fs::read(&path)?;
    let leaf_der = rustls_pemfile::certs(&mut file.as_slice())
        .next()
        .context("missing leaf certificate")??;
    let (_, leaf) = parse_x509_certificate(&leaf_der)?;
    leaf.verify_signature(Some(ca.public_key()))?;
    ensure!(
        leaf.public_key().subject_public_key.data.as_ref() == key.public_key_raw(),
        "server certificate and private key differ"
    );
    let deadline = OffsetDateTime::now_utc() + Duration::days(30);
    if renew && (force || leaf.validity().not_after.to_datetime() <= deadline) {
        let pem = leaf_pem(&url, &key, &ca_der, ca_key)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(pem.as_bytes())?;
        mode(tmp.path(), 0o644)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        sync_dir(dir)?;
        return Ok(true);
    }
    Ok(false)
}

pub fn renew(dir: &Path, force: bool) -> Result<()> {
    let renewed = inspect(dir, true, force)?;
    println!("{}", if renewed { "renewed" } else { "current" });
    Ok(())
}
