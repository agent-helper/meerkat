use serde::{Deserialize, Serialize};

use crate::{HostVersion, ReleaseError, TARGETS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetRole {
    Host,
    Hook,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAsset {
    pub target: String,
    pub role: AssetRole,
    pub name: String,
    pub size: u64,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostManifest {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    pub protocol_revision: u32,
    pub assets: Vec<ManifestAsset>,
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Parses `meerkat-host-<version>-<target>[.exe]` / `meerkat-hook-<version>-<target>.exe`
/// into (version, target, role).
pub fn parse_asset_name(name: &str) -> Option<(String, String, AssetRole)> {
    let (rest, role) = if let Some(rest) = name.strip_prefix("meerkat-host-") {
        (rest, AssetRole::Host)
    } else {
        (name.strip_prefix("meerkat-hook-")?, AssetRole::Hook)
    };
    for target in TARGETS {
        let windows = target.contains("windows");
        let exe = if windows { ".exe" } else { "" };
        // Hook exists only on Windows; a Host file's extension must match its target.
        if role == AssetRole::Hook && !windows {
            continue;
        }
        let Some(front) = rest
            .strip_suffix(exe)
            .and_then(|s| s.strip_suffix(target))
            .and_then(|s| s.strip_suffix('-'))
        else {
            continue;
        };
        if !front.is_empty() {
            return Some((front.to_string(), target.to_string(), role));
        }
    }
    None
}

/// An asset entry from a file name and its contents.
pub fn asset_for_file(name: &str, bytes: &[u8]) -> Result<(String, ManifestAsset), ReleaseError> {
    let (version, target, role) = parse_asset_name(name)
        .ok_or_else(|| ReleaseError::Malformed(format!("unrecognized asset file name: {name}")))?;
    Ok((
        version,
        ManifestAsset {
            target,
            role,
            name: name.to_string(),
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
        },
    ))
}

/// Checks a verified manifest before anything joins its asset names into paths or URLs:
/// the version parses, every asset name is a plain file name that agrees with the asset's
/// (version, target, role) and the manifest version, hashes are 64 lowercase hex characters,
/// and no (target, role) pair repeats.
pub fn validate(manifest: &HostManifest) -> Result<(), ReleaseError> {
    let bad = |what: String| Err(ReleaseError::Malformed(what));
    if HostVersion::parse(&manifest.version).is_none() {
        return bad(format!("invalid manifest version: {}", manifest.version));
    }
    let mut seen: Vec<(&str, AssetRole)> = Vec::new();
    for asset in &manifest.assets {
        let plain = !asset.name.starts_with('.')
            && asset
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'));
        if !plain {
            return bad(format!("unsafe asset name: {}", asset.name));
        }
        match parse_asset_name(&asset.name) {
            Some((version, target, role))
                if version == manifest.version && target == asset.target && role == asset.role => {}
            _ => {
                return bad(format!(
                    "asset name disagrees with its entry: {}",
                    asset.name
                ));
            }
        }
        let hex = asset.sha256.len() == 64
            && asset
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex {
            return bad(format!("invalid sha256 for {}", asset.name));
        }
        if seen.contains(&(asset.target.as_str(), asset.role)) {
            return bad(format!(
                "duplicate asset for {} {:?}",
                asset.target, asset.role
            ));
        }
        seen.push((asset.target.as_str(), asset.role));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_command_names_targets_from_file_names() {
        let (v, t, r) = parse_asset_name("meerkat-host-0.2.0-x86_64-unknown-linux-gnu").unwrap();
        assert_eq!(
            (v.as_str(), t.as_str(), r),
            ("0.2.0", "x86_64-unknown-linux-gnu", AssetRole::Host)
        );
        let (_, t, r) = parse_asset_name("meerkat-host-0.2.0-x86_64-pc-windows-msvc.exe").unwrap();
        assert_eq!((t.as_str(), r), ("x86_64-pc-windows-msvc", AssetRole::Host));
        let (_, t, r) = parse_asset_name("meerkat-hook-0.2.0-x86_64-pc-windows-msvc.exe").unwrap();
        assert_eq!((t.as_str(), r), ("x86_64-pc-windows-msvc", AssetRole::Hook));
        let (v, t, _) = parse_asset_name("meerkat-host-1.0.0-aarch64-apple-darwin").unwrap();
        assert_eq!((v.as_str(), t.as_str()), ("1.0.0", "aarch64-apple-darwin"));
    }

    #[test]
    fn unrelated_names_are_rejected() {
        for name in [
            "meerkat-host-0.2.0-x86_64-pc-windows-msvc",
            "meerkat-host-0.2.0-aarch64-apple-darwin.exe",
            "meerkat-hook-0.2.0-aarch64-apple-darwin",
            "meerkat-host-0.2.0-riscv",
            "meerkat-host--aarch64-apple-darwin",
            "other-0.2.0-aarch64-apple-darwin",
        ] {
            assert!(parse_asset_name(name).is_none(), "{name}");
        }
    }

    #[test]
    fn asset_records_size_and_lowercase_sha256() {
        let (_, a) = asset_for_file("meerkat-host-0.2.0-aarch64-apple-darwin", b"abc").unwrap();
        assert_eq!(a.size, 3);
        assert_eq!(
            a.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn manifest_json_uses_plain_field_names() {
        let m = HostManifest {
            version: "0.2.0".into(),
            build_id: None,
            protocol_revision: 3,
            assets: vec![],
        };
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("\"protocol_revision\":3"));
        assert!(!json.contains("build_id"));
    }

    fn valid_asset(target: &str, role: AssetRole, name: &str) -> ManifestAsset {
        ManifestAsset {
            target: target.into(),
            role,
            name: name.into(),
            size: 1,
            sha256: "a".repeat(64),
        }
    }

    fn valid_manifest() -> HostManifest {
        HostManifest {
            version: "0.2.0".into(),
            build_id: None,
            protocol_revision: 3,
            assets: vec![valid_asset(
                "aarch64-apple-darwin",
                AssetRole::Host,
                "meerkat-host-0.2.0-aarch64-apple-darwin",
            )],
        }
    }

    #[test]
    fn validate_accepts_a_consistent_manifest() {
        assert!(validate(&valid_manifest()).is_ok());
    }

    #[test]
    fn validate_rejects_inconsistent_manifests() {
        type Mutation = fn(&mut HostManifest);
        let cases: Vec<Mutation> = vec![
            |m| m.version = "0.2".into(),
            |m| m.version = "0.3.0".into(),
            |m| m.assets[0].name = "meerkat-host-0.2.0-x86_64-unknown-linux-gnu".into(),
            |m| m.assets[0].role = AssetRole::Hook,
            |m| m.assets[0].name = "other".into(),
            |m| m.assets[0].sha256 = "A".repeat(64),
            |m| m.assets[0].sha256 = "ab".into(),
            |m| {
                let a = m.assets[0].clone();
                m.assets.push(a);
            },
        ];
        for (i, mutate) in cases.iter().enumerate() {
            let mut m = valid_manifest();
            mutate(&mut m);
            assert!(validate(&m).is_err(), "case {i}");
        }
    }

    #[test]
    fn validate_rejects_path_like_names() {
        let mut m = valid_manifest();
        m.version = "0.2.0+a/../b".into();
        m.assets[0].name = "meerkat-host-0.2.0+a/../b-aarch64-apple-darwin".into();
        assert!(validate(&m).is_err());
    }
}
