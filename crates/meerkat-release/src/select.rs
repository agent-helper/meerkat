use crate::manifest::{AssetRole, HostManifest, ManifestAsset, validate};

const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";

/// Assets this target needs from `manifest`, or `None` when the manifest does not match the
/// protocol `revision`, has no Host file for the target, or (Windows) lacks the Hook companion.
pub fn assets_for<'a>(
    manifest: &'a HostManifest,
    revision: u32,
    target: &str,
) -> Option<Vec<&'a ManifestAsset>> {
    if validate(manifest).is_err() || manifest.protocol_revision != revision {
        return None;
    }
    let for_target = |role| {
        manifest
            .assets
            .iter()
            .find(|a| a.target == target && a.role == role)
    };
    let mut assets = vec![for_target(AssetRole::Host)?];
    if target == WINDOWS_TARGET {
        assets.push(for_target(AssetRole::Hook)?);
    }
    Some(assets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(target: &str, role: AssetRole) -> ManifestAsset {
        ManifestAsset {
            target: target.into(),
            role,
            name: match role {
                AssetRole::Host if target.contains("windows") => {
                    format!("meerkat-host-0.2.0-{target}.exe")
                }
                AssetRole::Host => format!("meerkat-host-0.2.0-{target}"),
                AssetRole::Hook => format!("meerkat-hook-0.2.0-{target}.exe"),
            },
            size: 1,
            sha256: "0".repeat(64),
        }
    }

    fn manifest(revision: u32, assets: Vec<ManifestAsset>) -> HostManifest {
        HostManifest {
            version: "0.2.0".into(),
            build_id: None,
            protocol_revision: revision,
            assets,
        }
    }

    #[test]
    fn choose_skips_releases_without_this_target() {
        let m = manifest(3, vec![asset("x86_64-unknown-linux-gnu", AssetRole::Host)]);
        assert!(assets_for(&m, 3, "aarch64-apple-darwin").is_none());
        assert_eq!(
            assets_for(&m, 3, "x86_64-unknown-linux-gnu").unwrap().len(),
            1
        );
    }

    #[test]
    fn invalid_manifest_selects_nothing() {
        let mut bad = asset("aarch64-apple-darwin", AssetRole::Host);
        bad.sha256 = "00".into();
        assert!(assets_for(&manifest(3, vec![bad]), 3, "aarch64-apple-darwin").is_none());
    }

    #[test]
    fn revision_mismatch_is_skipped() {
        let m = manifest(3, vec![asset("aarch64-apple-darwin", AssetRole::Host)]);
        assert!(assets_for(&m, 4, "aarch64-apple-darwin").is_none());
    }

    #[test]
    fn hook_alone_is_not_a_host() {
        let m = manifest(3, vec![asset(WINDOWS_TARGET, AssetRole::Hook)]);
        assert!(assets_for(&m, 3, WINDOWS_TARGET).is_none());
    }

    #[test]
    fn windows_needs_the_hook_companion() {
        let host_only = manifest(3, vec![asset(WINDOWS_TARGET, AssetRole::Host)]);
        assert!(assets_for(&host_only, 3, WINDOWS_TARGET).is_none());
        let both = manifest(
            3,
            vec![
                asset(WINDOWS_TARGET, AssetRole::Host),
                asset(WINDOWS_TARGET, AssetRole::Hook),
            ],
        );
        assert_eq!(assets_for(&both, 3, WINDOWS_TARGET).unwrap().len(), 2);
    }
}
