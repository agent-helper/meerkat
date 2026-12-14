//! Publish a complete, signed download by renaming its directory. Only consume it
//! under the desktop instance lock, before opening any windows or starting Host work.
use meerkat_release::{
    GithubSource, HostVersion, ReleaseSource, TRUSTED_KEYS, github::GithubRelease,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const READY: &str = "desktop-update";

fn package(version: HostVersion) -> String {
    if cfg!(windows) {
        format!("Meerkat-{version}-windows-x64-setup.exe")
    } else {
        format!("Meerkat-{version}-macos-arm64.zip")
    }
}

fn newer(text: &str) -> Option<HostVersion> {
    let v = HostVersion::parse(text)?;
    (v.to_string() == text && v > HostVersion::parse(env!("CARGO_PKG_VERSION"))?).then_some(v)
}

fn select(releases: &[GithubRelease]) -> Option<(HostVersion, &str, u64, &str)> {
    releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let v = newer(r.tag_name.strip_prefix("desktop-v")?)?;
            let name = package(v);
            let asset = r
                .assets
                .iter()
                .find(|a| a.name == name && (1..=512 * 1024 * 1024).contains(&a.size))?;
            let sig = r
                .assets
                .iter()
                .find(|a| a.name == format!("{name}.sig") && a.size == 64)?;
            Some((
                v,
                asset.browser_download_url.as_str(),
                asset.size,
                sig.browser_download_url.as_str(),
            ))
        })
        .max_by_key(|a| a.0)
}

fn verify(dir: &Path, version: HostVersion, keys: &[[u8; 32]]) -> Result<PathBuf> {
    let file = dir.join(package(version));
    if fs::metadata(&file)?.len() > 512 * 1024 * 1024 {
        return Err("oversized update".into());
    }
    meerkat_release::tool::verify_asset(file.to_str().ok_or("invalid package path")?, keys)?;
    Ok(file)
}

async fn fetch(
    root: &Path,
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
) -> Result<Option<String>> {
    let releases = source.list().await?;
    let Some((version, url, size, sig)) = select(&releases) else {
        return Ok(None);
    };
    let dir = tempfile::tempdir_in(root)?;
    let name = package(version);
    fs::write(
        dir.path().join(format!("{name}.sig")),
        source.get(sig).await?,
    )?;
    source.download(url, &dir.path().join(name), size).await?;
    verify(dir.path(), version, keys)?;
    fs::write(dir.path().join("version"), version.to_string())?;
    fs::rename(dir.path(), root.join(READY))?;
    Ok(Some(version.to_string()))
}

pub fn enabled(dir: &Path) -> bool {
    !cfg!(any(debug_assertions, feature = "diagnostics", test))
        && meerkat_service_manager::InstanceSpec::default_instance()
            .is_ok_and(|s| s.config_dir == dir)
        && std::env::current_exe().is_ok_and(|p| {
            cfg!(all(target_os = "macos", target_arch = "aarch64"))
                && p.ends_with("Meerkat.app/Contents/MacOS/meerkat")
                || cfg!(all(windows, target_arch = "x86_64")) && p.ends_with("meerkat.exe")
        })
}

pub fn check(root: PathBuf, tx: tokio::sync::mpsc::UnboundedSender<crate::tray::Action>) {
    let _ = std::thread::Builder::new()
        .name("desktop-update".into())
        .spawn(move || {
            let run = || -> Result<Option<String>> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(fetch(&root, &GithubSource, TRUSTED_KEYS))
            };
            match run() {
                Ok(Some(version)) => {
                    let _ = tx.send(crate::tray::Action::DesktopUpdateReady(version));
                }
                Ok(None) => {}
                Err(e) => log::warn!("Desktop update check failed: {e}"),
            }
        });
}

pub fn apply(root: &Path) -> Result<bool> {
    let dir = root.join(READY);
    if !dir.try_exists()? {
        return Ok(false);
    }
    let result = (|| {
        if !dir.join("version").try_exists()? {
            return Ok(false);
        }
        let Some(v) = newer(&fs::read_to_string(dir.join("version"))?) else {
            return Ok(false);
        };
        let file = verify(&dir, v, TRUSTED_KEYS)?;
        install(&file)
    })();
    if !matches!(result, Ok(true))
        && let Err(e) = fs::remove_dir_all(dir)
    {
        log::warn!("Cannot clear desktop update: {e}")
    }
    result
}

#[cfg(target_os = "macos")]
fn install(file: &Path) -> Result<bool> {
    use std::ffi::CString;
    let exe = std::env::current_exe()?;
    let app = exe.ancestors().nth(3).ok_or("missing app bundle")?;
    let staging = tempfile::tempdir_in(app.parent().ok_or("missing parent")?)?;
    let next = staging.path().join("Meerkat.app");
    if !Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(file)
        .arg(staging.path())
        .status()?
        .success()
        || !Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&next)
            .status()?
            .success()
    {
        return Err("cannot unpack or validate Meerkat.app".into());
    }
    let a = CString::new(app.as_os_str().as_encoded_bytes())?;
    let b = CString::new(next.as_os_str().as_encoded_bytes())?;
    let swap = || -> io::Result<()> {
        // SAFETY: both NUL-terminated paths remain alive through the synchronous swap.
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    swap()?;
    if let Err(e) = launch_after_exit(&exe) {
        if let Err(rollback) = swap() {
            let old = staging.keep();
            return Err(format!(
                "Restart failed ({e}), rollback failed ({rollback}), backup at {}",
                old.display()
            )
            .into());
        }
        return Err(e.into());
    }
    Ok(true)
}

#[cfg(target_os = "macos")]
fn launch_after_exit(exe: &Path) -> io::Result<()> {
    Command::new("/bin/sh")
        .args([
            "-c",
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; shift; exec "$@""#,
            "restart",
        ])
        .arg(std::process::id().to_string())
        .arg(exe)
        .args(std::env::args_os().skip(1))
        .spawn()?;
    Ok(())
}

#[cfg(windows)]
fn install(file: &Path) -> Result<bool> {
    // Consume the marker before handoff so a failed installer cannot cause a restart loop.
    fs::remove_file(file.with_file_name("version"))?;
    let mut cmd = helper()?;
    cmd.env("MEERKAT_INSTALLER", file)
        .arg(
            r#"
Wait-Process -Id $env:MEERKAT_PID -ErrorAction SilentlyContinue
$dir = Split-Path -LiteralPath $env:MEERKAT_EXE
Start-Process -FilePath $env:MEERKAT_INSTALLER -ArgumentList "/S /D=$dir" -Wait
Start-Process -FilePath $env:MEERKAT_EXE"#,
        )
        .spawn()?;
    Ok(true)
}

#[cfg(windows)]
fn helper() -> io::Result<Command> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("powershell.exe");
    cmd.creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .env("MEERKAT_PID", std::process::id().to_string())
        .env("MEERKAT_EXE", std::env::current_exe()?);
    Ok(cmd)
}

pub fn relaunch() -> io::Result<()> {
    #[cfg(windows)]
    helper()?.arg("Wait-Process -Id $env:MEERKAT_PID -ErrorAction SilentlyContinue; Start-Process -FilePath $env:MEERKAT_EXE").spawn()?;
    #[cfg(target_os = "macos")]
    launch_after_exit(&std::env::current_exe()?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_release::{
        FetchError,
        github::{BoxFuture, GithubAsset},
        manifest::sha256_hex,
        signature::{generate_keypair, sign},
    };

    struct Source(Vec<u8>);
    const VERSION: &str = "90.10.0";
    fn release(version: &str) -> GithubRelease {
        let name = package(HostVersion::parse(version).unwrap());
        let asset = |name, size| GithubAsset {
            name,
            size,
            browser_download_url: "https://example.org".into(),
        };
        GithubRelease {
            tag_name: format!("desktop-v{version}"),
            draft: false,
            prerelease: false,
            assets: vec![asset(format!("{name}.sig"), 64), asset(name, 3)],
        }
    }
    impl ReleaseSource for Source {
        fn list(&self) -> BoxFuture<'_, std::result::Result<Vec<GithubRelease>, FetchError>> {
            Box::pin(async {
                let mut preview = release("91.0.0");
                preview.prerelease = true;
                let mut host = release("92.0.0");
                host.tag_name = "host-v92.0.0".into();
                Ok(vec![preview, release("90.9.0"), release(VERSION), host])
            })
        }
        fn get<'a>(
            &'a self,
            _: &'a str,
        ) -> BoxFuture<'a, std::result::Result<Vec<u8>, FetchError>> {
            Box::pin(async { Ok(self.0.clone()) })
        }
        fn download<'a>(
            &'a self,
            _: &'a str,
            path: &'a Path,
            _: u64,
        ) -> BoxFuture<'a, std::result::Result<String, FetchError>> {
            Box::pin(async move {
                fs::write(path, b"app").unwrap();
                Ok(sha256_hex(b"app"))
            })
        }
    }
    #[tokio::test]
    async fn only_publish_verified_updates_and_detect_tampering_on_restart() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(READY);
        let (secret, key) = generate_keypair().unwrap();
        let v = HostVersion::parse(VERSION).unwrap();
        let msg = format!("{}  {}\n", sha256_hex(b"app"), package(v));
        assert!(
            fetch(root.path(), &Source(vec![0; 64]), &[key])
                .await
                .is_err()
        );
        assert!(!dir.exists());
        let source = Source(sign(&secret, msg.as_bytes()).unwrap());
        assert_eq!(
            fetch(root.path(), &source, &[key])
                .await
                .unwrap()
                .as_deref(),
            Some(VERSION)
        );
        let file = verify(&dir, v, &[key]).unwrap();
        fs::write(file, b"changed").unwrap();
        assert!(verify(&dir, v, &[key]).is_err());
        assert!(apply(root.path()).is_err());
        assert!(!dir.exists());
        assert!(newer(env!("CARGO_PKG_VERSION")).is_none());
        assert!(newer("99.0.0+../../path").is_none());
    }
}
