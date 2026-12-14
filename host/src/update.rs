//! Online upgrades use the same maintenance lease as local upgrades.
use crate::commands::{self, CommandError};
use meerkat_release::{AssetRole, AvailableHost, GithubSource, HostVersion, ReleaseSource};
use meerkat_service_manager::{InstanceSpec, ServiceManager, UpgradeOutcome};
use std::{path::Path, time::Duration};

async fn latest(current: &str) -> Result<Option<AvailableHost>, String> {
    let target = meerkat_release::CURRENT_TARGET.ok_or("unsupported platform")?;
    let current = HostVersion::parse(current).ok_or("invalid current version")?;
    meerkat_release::github::discover_after(
        &GithubSource,
        meerkat_release::TRUSTED_KEYS,
        meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        target,
        Some(current),
    )
    .await
    .map_err(|e| e.to_string())
}

pub fn notice(current: &str) {
    if let Ok(Ok(Some(release))) = commands::block_on(async {
        tokio::time::timeout(Duration::from_secs(2), latest(current)).await
    }) {
        let cli = std::env::current_exe()
            .map(|exe| {
                let path = exe.to_string_lossy();
                #[cfg(windows)]
                {
                    format!("& '{}'", path.replace("'", "''"))
                }
                #[cfg(unix)]
                format!("'{}'", path.replace("'", "'\\''"))
            })
            .unwrap_or_else(|_| "meerkat-host".into());
        eprintln!(
            "Meerkat Host {} available (current {current}). Run: {cli} upgrade",
            release.manifest.version
        );
    }
}

async fn stage(
    source: &dyn ReleaseSource,
    release: &AvailableHost,
    dir: &Path,
) -> Result<(), String> {
    for (asset, url) in &release.assets {
        let dest = dir.join(match asset.role {
            AssetRole::Host => {
                if cfg!(windows) {
                    "meerkat-host.exe"
                } else {
                    "meerkat-host"
                }
            }
            AssetRole::Hook => "meerkat-hook.exe",
        });
        if asset.size == 0 || asset.size > 512 * 1024 * 1024 {
            return Err("invalid asset size".into());
        }
        let hash = source
            .download(url, &dest, asset.size)
            .await
            .map_err(|e| e.to_string())?;
        if hash != asset.sha256 {
            return Err(format!("checksum mismatch for {}", asset.name));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn upgrade(
    manager: &ServiceManager,
    spec: &InstanceSpec,
) -> Result<Option<UpgradeOutcome>, CommandError> {
    let status = manager.inspect(spec)?;
    let standalone = status.manifest.is_none();
    if standalone && (!spec.is_default || status.program.is_some()) {
        return Err(CommandError::NotInstalled(spec.config_dir.clone()));
    }
    let current = if standalone {
        crate::version()
    } else {
        status
            .program
            .as_ref()
            .map_or(crate::version(), |p| p.version.as_str())
    };
    let Some(release) = commands::block_on(latest(current)).map_err(CommandError::Update)? else {
        println!("No newer compatible release found (current {current}).");
        return Ok(None);
    };
    let mut version = release.manifest.version.clone();
    if let Some(id) = &release.manifest.build_id {
        version.push('+');
        version.push_str(id);
    }
    let exe = std::env::current_exe().map_err(io)?;
    let dir = if standalone {
        tempfile::tempdir_in(
            exe.parent()
                .ok_or_else(|| CommandError::Update("missing executable directory".into()))?,
        )
    } else {
        tempfile::tempdir()
    }
    .map_err(io)?;
    commands::block_on(stage(&GithubSource, &release, dir.path())).map_err(CommandError::Update)?;
    let source = dir.path().join(if cfg!(windows) {
        "meerkat-host.exe"
    } else {
        "meerkat-host"
    });
    if !standalone {
        return commands::upgrade(manager, spec, &source, &version).map(Some);
    }
    #[cfg(unix)]
    std::fs::rename(source, &exe).map_err(io)?;
    #[cfg(windows)]
    {
        let old = dir.path().join("previous.exe");
        std::fs::rename(&exe, &old).map_err(io)?;
        let hook = exe.with_file_name("meerkat-hook.exe");
        let replaced = std::fs::rename(&source, &exe)
            .and_then(|()| std::fs::rename(dir.path().join("meerkat-hook.exe"), hook));
        if let Err(error) = replaced {
            if let Err(rollback) = std::fs::rename(&old, &exe) {
                let backup = dir.keep();
                return Err(CommandError::Update(format!(
                    "{error}; rollback failed ({rollback}). Backup: {}",
                    backup.display()
                )));
            }
            return Err(io(error));
        }
    }
    println!(
        "Updated {} to {version}. Restart any foreground Host to use it.",
        exe.display()
    );
    Ok(None)
}
fn io(error: std::io::Error) -> CommandError {
    CommandError::Update(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_release::{
        FetchError, HostManifest, ManifestAsset,
        github::{BoxFuture, GithubRelease},
        manifest::sha256_hex,
    };

    struct Fixture;
    impl ReleaseSource for Fixture {
        fn list(&self) -> BoxFuture<'_, Result<Vec<GithubRelease>, FetchError>> {
            unreachable!()
        }
        fn get<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
            unreachable!()
        }
        fn download<'a>(
            &'a self,
            url: &'a str,
            dest: &'a Path,
            size: u64,
        ) -> BoxFuture<'a, Result<String, FetchError>> {
            Box::pin(async move {
                assert_eq!(url.len() as u64, size);
                std::fs::write(dest, url).unwrap();
                Ok(sha256_hex(url.as_bytes()))
            })
        }
    }
    #[test]
    fn staging_requires_both_signed_digests_before_install() {
        let asset = |role, url: &str| {
            (
                ManifestAsset {
                    role,
                    target: "x86_64-pc-windows-msvc".into(),
                    name: url.into(),
                    size: url.len() as u64,
                    sha256: sha256_hex(url.as_bytes()),
                },
                url.to_owned(),
            )
        };
        let mut release = AvailableHost {
            tag: "host-v1.0.0".into(),
            manifest: HostManifest {
                version: "1.0.0".into(),
                build_id: None,
                protocol_revision: 1,
                assets: vec![],
            },
            assets: vec![
                asset(AssetRole::Host, "host"),
                asset(AssetRole::Hook, "hook"),
            ],
        };
        let dir = tempfile::tempdir().unwrap();
        commands::block_on(stage(&Fixture, &release, dir.path())).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("meerkat-hook.exe")).unwrap(),
            b"hook"
        );
        release.assets[1].1 = "fake".into();
        let dir = tempfile::tempdir().unwrap();
        assert!(
            commands::block_on(stage(&Fixture, &release, dir.path()))
                .unwrap_err()
                .contains("checksum mismatch")
        );
    }
}
