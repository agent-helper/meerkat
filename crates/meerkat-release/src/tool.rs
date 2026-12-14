//! Commands of the `meerkat-release` bin (keygen / manifest / sign / verify / sign-asset / verify-asset), kept in the lib so they
//! can be tested. Arguments are parsed by hand.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::manifest::{AssetRole, asset_for_file, hex, validate};
use crate::signature::{generate_keypair, sign};
use crate::{HostManifest, HostVersion, ReleaseError};

fn io(context: &str, err: impl std::fmt::Display) -> ReleaseError {
    ReleaseError::Io(format!("{context}: {err}"))
}

fn usage() -> ReleaseError {
    ReleaseError::Malformed(
        "usage: meerkat-release keygen --out <prefix> | \
         manifest --version V --revision R [--build-id B] [--out FILE] <file>... | \
         sign --key-env VAR <manifest> | verify [--public-key FILE] <manifest> <asset> | sign-asset --key-env VAR <asset> | verify-asset <asset>"
            .into(),
    )
}

/// Runs one command; returns text for stdout (empty when the command wrote files).
pub fn run(args: &[String], env: &dyn Fn(&str) -> Option<String>) -> Result<String, ReleaseError> {
    match args.first().map(String::as_str) {
        Some("keygen") => keygen(&args[1..]),
        Some("sign-asset") => sign_command(&args[1..], env, true),
        Some("verify-asset") if args.len() == 2 => verify_asset(&args[1], crate::TRUSTED_KEYS),
        Some("manifest") => manifest(&args[1..]),
        Some("verify") => verify_command(&args[1..]),
        Some("sign") => sign_command(&args[1..], env, false),
        _ => Err(usage()),
    }
}

fn keygen(args: &[String]) -> Result<String, ReleaseError> {
    let [flag, prefix] = args else {
        return Err(usage());
    };
    if flag != "--out" {
        return Err(usage());
    }
    let pk8_path = PathBuf::from(format!("{prefix}.pk8"));
    let pub_path = PathBuf::from(format!("{prefix}.pub"));
    // Refuse before generating anything, so a refusal leaves no half-written pair.
    if pub_path.exists() {
        return Err(io(&pub_path.display().to_string(), "already exists"));
    }
    let (pkcs8, public) = generate_keypair()?;
    write_private(&pk8_path, STANDARD.encode(&pkcs8).as_bytes())?;
    std::fs::write(&pub_path, public).map_err(|e| io(&pub_path.display().to_string(), e))?;
    // The hex goes into `TRUSTED_KEYS`.
    Ok(format!("{}\n", hex(&public)))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), ReleaseError> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| io(&path.display().to_string(), e))?;
    file.write_all(bytes)
        .map_err(|e| io(&path.display().to_string(), e))
}

fn manifest(args: &[String]) -> Result<String, ReleaseError> {
    let (mut version, mut revision, mut build_id, mut out) = (None, None, None, None);
    let mut files = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().cloned().ok_or_else(usage);
        match arg.as_str() {
            "--version" => version = Some(value()?),
            "--revision" => revision = Some(value()?),
            "--build-id" => build_id = Some(value()?),
            "--out" => out = Some(value()?),
            flag if flag.starts_with("--") => return Err(usage()),
            file => files.push(PathBuf::from(file)),
        }
    }
    let version = version.ok_or_else(usage)?;
    if HostVersion::parse(&version).is_none() {
        return Err(ReleaseError::Malformed(format!("bad version: {version}")));
    }
    let protocol_revision = revision
        .ok_or_else(usage)?
        .parse::<u32>()
        .map_err(|e| ReleaseError::Malformed(format!("bad revision: {e}")))?;
    if files.is_empty() {
        return Err(usage());
    }
    let mut assets = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| ReleaseError::Malformed(format!("bad path: {}", path.display())))?;
        let bytes = std::fs::read(path).map_err(|e| io(&path.display().to_string(), e))?;
        let (file_version, asset) = asset_for_file(name, &bytes)?;
        if file_version != version {
            return Err(ReleaseError::Malformed(format!(
                "{name} is version {file_version}, expected {version}"
            )));
        }
        if assets
            .iter()
            .any(|a: &crate::ManifestAsset| a.name == asset.name)
        {
            return Err(ReleaseError::Malformed(format!("duplicate file: {name}")));
        }
        assets.push(asset);
    }
    if !assets.iter().any(|a| a.role == AssetRole::Host) {
        return Err(ReleaseError::Malformed("no Host asset".into()));
    }
    for host in assets.iter().filter(|a| a.role == AssetRole::Host) {
        if host.target.contains("windows")
            && !assets
                .iter()
                .any(|a| a.role == AssetRole::Hook && a.target == host.target)
        {
            return Err(ReleaseError::Malformed(format!(
                "{} has no Hook companion",
                host.name
            )));
        }
    }
    assets.sort_by(|a, b| (&a.target, &a.name).cmp(&(&b.target, &b.name)));
    let manifest = HostManifest {
        version,
        build_id,
        protocol_revision,
        assets,
    };
    let mut json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| ReleaseError::Malformed(e.to_string()))?;
    json.push('\n');
    match out {
        Some(path) => {
            std::fs::write(&path, json).map_err(|e| io(&path, e))?;
            Ok(String::new())
        }
        None => Ok(json),
    }
}

// Sign the standard sha256sum line, binding both filename and contents.
// The text format is disjoint from the JSON Host manifest signature.
fn checksum_line(path: &str) -> Result<Vec<u8>, ReleaseError> {
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.contains(['\\', '\n', '\r']))
        .ok_or_else(|| ReleaseError::Malformed("invalid asset name".into()))?;
    let bytes = std::fs::read(path).map_err(|e| io(path, e))?;
    Ok(format!("{}  {name}\n", crate::manifest::sha256_hex(&bytes)).into_bytes())
}

pub fn verify_asset(path: &str, keys: &[[u8; 32]]) -> Result<String, ReleaseError> {
    let sig_path = format!("{path}.sig");
    let sig = std::fs::read(&sig_path).map_err(|e| io(&sig_path, e))?;
    crate::signature::verify_signature(&checksum_line(path)?, &sig, keys)?;
    Ok(format!("Verified {path}\n"))
}

fn sign_command(
    args: &[String],
    env: &dyn Fn(&str) -> Option<String>,
    asset: bool,
) -> Result<String, ReleaseError> {
    let [flag, var, path] = args else {
        return Err(usage());
    };
    if flag != "--key-env" {
        return Err(usage());
    }
    let encoded = env(var).ok_or_else(|| ReleaseError::Malformed(format!("{var} is not set")))?;
    let pkcs8 = STANDARD
        .decode(encoded.trim())
        .map_err(|_| ReleaseError::Malformed(format!("{var} is not base64")))?;
    let bytes = if asset {
        checksum_line(path)?
    } else {
        let bytes = std::fs::read(path).map_err(|e| io(path, e))?;
        // Never sign something the desktop would refuse.
        let manifest: HostManifest = serde_json::from_slice(&bytes)
            .map_err(|e| ReleaseError::Malformed(format!("{path}: {e}")))?;
        validate(&manifest)?;
        bytes
    };
    let signature = sign(&pkcs8, &bytes)?;
    let sig_path = format!("{path}.sig");
    std::fs::write(&sig_path, signature).map_err(|e| io(&sig_path, e))?;
    Ok(String::new())
}

/// Verify the detached signature before interpreting any manifest fields. The
/// caller selects the local asset explicitly, retaining its release filename.
fn verify_command(args: &[String]) -> Result<String, ReleaseError> {
    let explicit_key;
    let (manifest_path, asset_path, keys) = match args {
        [manifest, asset] => (manifest, asset, crate::TRUSTED_KEYS),
        [flag, path, manifest, asset] if flag == "--public-key" => {
            explicit_key = std::fs::read(path)
                .map_err(|e| io(path, e))?
                .try_into()
                .map_err(|_| {
                    ReleaseError::Malformed("expected a raw 32-byte Ed25519 public key".into())
                })?;
            (manifest, asset, std::slice::from_ref(&explicit_key))
        }
        _ => return Err(usage()),
    };
    let bytes = std::fs::read(manifest_path).map_err(|e| io(manifest_path, e))?;
    let sig_path = format!("{manifest_path}.sig");
    let signature = std::fs::read(&sig_path).map_err(|e| io(&sig_path, e))?;
    let manifest = crate::verify_manifest(&bytes, &signature, keys)?;
    validate(&manifest)?;
    let name = Path::new(asset_path)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| ReleaseError::Malformed("invalid asset name".into()))?;
    let expected = manifest
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .ok_or_else(|| {
            ReleaseError::Malformed(format!("{name} is absent from the signed manifest"))
        })?;
    let content = std::fs::read(asset_path).map_err(|e| io(asset_path, e))?;
    if content.len() as u64 != expected.size
        || crate::manifest::sha256_hex(&content) != expected.sha256
    {
        return Err(ReleaseError::Malformed(format!(
            "size or SHA-256 mismatch for {name}"
        )));
    }
    Ok(format!("Verified {name}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify_manifest;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn asset_signature_binds_filename_and_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay-v1.tar.gz");
        let file = path.to_str().unwrap();
        let (key, public) = generate_keypair().unwrap();
        std::fs::write(file, b"package").unwrap();
        run(&args(&["sign-asset", "--key-env", "KEY", file]), &|_| {
            Some(STANDARD.encode(&key))
        })
        .unwrap();
        verify_asset(file, &[public]).unwrap();
        let other = dir.path().join("relay-v2.tar.gz");
        std::fs::copy(file, &other).unwrap();
        std::fs::copy(
            format!("{file}.sig"),
            dir.path().join("relay-v2.tar.gz.sig"),
        )
        .unwrap();
        assert!(matches!(
            verify_asset(other.to_str().unwrap(), &[public]),
            Err(ReleaseError::BadSignature)
        ));
        std::fs::write(file, b"modified").unwrap();
        assert!(matches!(
            verify_asset(file, &[public]),
            Err(ReleaseError::BadSignature)
        ));
    }

    #[test]
    fn keygen_manifest_sign_verify_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let prefix = d.join("k").display().to_string();
        run(&args(&["keygen", "--out", &prefix]), &no_env).unwrap();
        let pk8 = std::fs::read_to_string(format!("{prefix}.pk8")).unwrap();
        let public = std::fs::read(format!("{prefix}.pub")).unwrap();
        assert_eq!(public.len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(format!("{prefix}.pk8"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // keygen refuses to overwrite an existing key.
        assert!(run(&args(&["keygen", "--out", &prefix]), &no_env).is_err());

        let host = d.join("meerkat-host-0.2.0-x86_64-unknown-linux-gnu");
        std::fs::write(&host, b"host-bytes").unwrap();
        let out = run(
            &args(&[
                "manifest",
                "--version",
                "0.2.0",
                "--revision",
                "3",
                "--build-id",
                "abc",
                host.to_str().unwrap(),
            ]),
            &no_env,
        )
        .unwrap();
        let manifest_path = d.join("meerkat-host-manifest.json");
        std::fs::write(&manifest_path, &out).unwrap();

        let env = move |name: &str| (name == "KEY").then(|| pk8.clone());
        let mp = manifest_path.to_str().unwrap();
        run(&args(&["sign", "--key-env", "KEY", mp]), &env).unwrap();
        let verify = args(&[
            "verify",
            "--public-key",
            &format!("{prefix}.pub"),
            mp,
            host.to_str().unwrap(),
        ]);
        assert!(run(&verify, &no_env).unwrap().contains("Verified"));
        let other = d.join("other").display().to_string();
        run(&args(&["keygen", "--out", &other]), &no_env).unwrap();
        let mut wrong_key = verify.clone();
        wrong_key[2] = format!("{other}.pub");
        assert!(matches!(
            run(&wrong_key, &no_env),
            Err(ReleaseError::BadSignature)
        ));
        std::fs::write(&host, b"HOST-bytes").unwrap();
        assert!(run(&verify, &no_env).is_err());
        std::fs::write(&host, b"host-bytes").unwrap();
        std::fs::write(mp, format!(" {out}")).unwrap();
        assert!(matches!(
            run(&verify, &no_env),
            Err(ReleaseError::BadSignature)
        ));
        std::fs::write(mp, &out).unwrap();
        let sig = std::fs::read(format!("{mp}.sig")).unwrap();
        assert_eq!(sig.len(), 64);
        let key: [u8; 32] = public.try_into().unwrap();
        let m = verify_manifest(out.as_bytes(), &sig, &[key]).unwrap();
        assert_eq!(m.build_id.as_deref(), Some("abc"));
        assert_eq!(m.assets[0].target, "x86_64-unknown-linux-gnu");
        assert_eq!(m.assets[0].size, 10);
    }

    #[test]
    fn manifest_rejects_version_mismatch_and_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("meerkat-host-0.1.0-aarch64-apple-darwin");
        std::fs::write(&f, b"x").unwrap();
        let f = f.to_str().unwrap();
        let bad = |list: &[&str]| run(&args(list), &no_env).is_err();
        assert!(bad(&[
            "manifest",
            "--version",
            "0.2.0",
            "--revision",
            "3",
            f
        ]));
        assert!(bad(&[
            "manifest",
            "--version",
            "0.1.0-rc1",
            "--revision",
            "3",
            f
        ]));
        assert!(bad(&[
            "manifest",
            "--version",
            "0.1.0",
            "--revision",
            "x",
            f
        ]));
        assert!(bad(&["manifest", "--version", "0.1.0", "--revision", "3"]));
        assert!(bad(&["bogus"]));
        assert!(bad(&[]));
    }

    #[test]
    fn sign_needs_the_env_key() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.json");
        std::fs::write(&p, b"{}").unwrap();
        let p = p.to_str().unwrap();
        assert!(run(&args(&["sign", "--key-env", "NOPE", p]), &no_env).is_err());
        let junk = |_: &str| Some("!!!".to_string());
        assert!(run(&args(&["sign", "--key-env", "K", p]), &junk).is_err());
    }

    #[test]
    fn keygen_prints_the_public_key_hex_and_refuses_an_existing_pub() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("k").display().to_string();
        let out = run(&args(&["keygen", "--out", &prefix]), &no_env).unwrap();
        let public = std::fs::read(format!("{prefix}.pub")).unwrap();
        assert_eq!(out.trim(), hex(&public));
        assert_eq!(out.trim().len(), 64);
        assert!(
            out.trim()
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );

        let other = dir.path().join("o").display().to_string();
        std::fs::write(format!("{other}.pub"), b"x").unwrap();
        assert!(run(&args(&["keygen", "--out", &other]), &no_env).is_err());
        assert!(!std::path::Path::new(&format!("{other}.pk8")).exists());
        assert_eq!(std::fs::read(format!("{other}.pub")).unwrap(), b"x");
    }

    #[test]
    fn sign_refuses_an_invalid_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("k").display().to_string();
        run(&args(&["keygen", "--out", &prefix]), &no_env).unwrap();
        let pk8 = std::fs::read_to_string(format!("{prefix}.pk8")).unwrap();
        let env = move |_: &str| Some(pk8.clone());
        let write = |name: &str, text: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, text).unwrap();
            p.display().to_string()
        };
        let not_json = write("a.json", "nope");
        let bad_name = write(
            "b.json",
            r#"{"version":"0.2.0","protocol_revision":1,"assets":[{"target":"aarch64-apple-darwin","role":"host","name":"../x","size":1,"sha256":"00"}]}"#,
        );
        for p in [&not_json, &bad_name] {
            assert!(run(&args(&["sign", "--key-env", "K", p]), &env).is_err());
            assert!(!std::path::Path::new(&format!("{p}.sig")).exists());
        }
    }

    #[test]
    fn manifest_needs_a_host_and_windows_needs_its_hook() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, b"x").unwrap();
            p.display().to_string()
        };
        let make = |files: &[&str]| {
            let mut list = vec!["manifest", "--version", "0.2.0", "--revision", "1"];
            list.extend_from_slice(files);
            run(&args(&list), &no_env)
        };
        let hook = file("meerkat-hook-0.2.0-x86_64-pc-windows-msvc.exe");
        let win = file("meerkat-host-0.2.0-x86_64-pc-windows-msvc.exe");
        let mac = file("meerkat-host-0.2.0-aarch64-apple-darwin");
        assert!(make(&[&hook]).is_err(), "hook alone has no Host");
        assert!(make(&[&win]).is_err(), "Windows Host needs its Hook");
        assert!(make(&[&mac, &win]).is_err());
        assert!(make(&[&mac]).is_ok());
        assert!(make(&[&mac, &win, &hook]).is_ok());
    }
}
