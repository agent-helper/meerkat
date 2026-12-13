//! Persistent, strictly temporary process-restart fixture; test-support only.
use meerkat_client::pairing_link::PairingCode;
use meerkat_connectivity::{ConnectivityConfig, candidates::DirectAddress};
use meerkat_host::{
    host::{HostOptions, prepare},
    language::Locale,
};
use meerkat_protocol::view::DeviceRole;
#[path = "../tests/support/client.rs"]
mod client;
#[path = "support/fixture_network.rs"]
mod fixture_network;
#[path = "support/fixture_pairing.rs"]
mod fixture_pairing;
#[path = "../tests/support/peer_mobile_runtime.rs"]
mod runtime;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Host mobile fixture failed: {error}");
        std::process::exit(1);
    }
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut output = None;
    let mut persistent = None;
    let mut relay = None;
    let mut ca = None;
    let mut lifetime = 300u64;
    let mut bind = "127.0.0.1:0".parse()?;
    let mut desktop = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().ok_or("every option requires a value")?;
        match arg.as_str() {
            "--persistent-root" => persistent = Some(PathBuf::from(value)),
            "--bind" => bind = fixture_network::private_bind(&value)?,
            "--profile" => {
                desktop = match value.as_str() {
                    "desktop" => true,
                    "mobile" => false,
                    _ => return Err("invalid profile".into()),
                }
            }
            "--private-output" => output = Some(PathBuf::from(value)),
            "--relay" => relay = Some(url::Url::parse(&value).map_err(|_| "invalid relay URL")?),
            "--relay-ca-der" => ca = Some(PathBuf::from(value)),
            "--lifetime-seconds" => lifetime = value.parse()?,
            _ => return Err("unknown option; persistent/default config is not supported".into()),
        }
    }
    if !(1..=300).contains(&lifetime) {
        return Err("lifetime must be 1..300 seconds".into());
    }
    if relay.is_some() != ca.is_some() {
        return Err("relay and private CA DER must be supplied together".into());
    }
    let output = output.ok_or("--private-output is required")?;
    ensure_temporary_parent(&output)?;
    let mut file_options = std::fs::OpenOptions::new();
    file_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file_options.mode(0o600);
    }
    // Open before starting anything. create_new rejects existing paths and symlinks.
    let mut private = file_options.open(&output)?;
    let _remove_output = RemoveOutput(output);
    let root_path = owned_root(&persistent.ok_or("--persistent-root is required")?)?;
    let root = root_path.as_path();
    let config_dir = root.join("config");
    let project = root.join("project");
    let first = !config_dir.exists();
    std::fs::create_dir_all(&config_dir)?;
    std::fs::create_dir_all(&project)?;
    std::fs::write(project.join("mode"), "approval")?;
    let executable = runtime::fake_codex(root);
    if first {
        client::fixture_settings(executable).save(&config_dir)?;
    }
    std::fs::create_dir_all(root.join("agents"))?;
    std::fs::write(root.join("agents/mode"), "approval")?;
    let (image_session, image_id, image_bytes) = runtime::seed_history_image(root, &project);
    let image_hash = ring::digest::digest(&ring::digest::SHA256, &image_bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let host = prepare(HostOptions {
        config_dir: config_dir.clone(),
        user_dir: root.join("run"),
        capture_login_env: false,
        documents: None,
        temp_dirs: Vec::new(),
        locale: Locale::English,
        provider_root: Some(root.join("agents")),
        service_version: "0.0.0-mobile-fixture".into(),
        supervised: false,
        updates_integrations: false,
        service: None,
        worktree_root: root.join("worktrees"),
    })
    .serve()?;
    let handle = host.handle();
    let project_path = project.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || {
        let owner = handle
            .connect(
                meerkat_host::application::Principal::LocalUser,
                meerkat_protocol::view::ClientProfile::Desktop,
            )
            .unwrap();
        client::add_project(&owner, &project_path);
    })
    .await?;
    let mut config = ConnectivityConfig {
        bind_addr: bind,
        ..Default::default()
    };
    if let Some(relay) = relay {
        if !fixture_network::private_relay(&relay) {
            return Err("fixture requires explicit private HTTPS root relay".into());
        }
        let der = std::fs::read(ca.unwrap())?;
        if der.is_empty() || der.len() > 65536 {
            return Err("invalid private CA DER size".into());
        }
        config.relay_urls.push(relay);
        config.test_relay_ca_der = Some(der);
    }
    let advertised_relays = config.relay_urls.clone();
    let info = host
        .handle()
        .enable_peer(config)
        .await
        .map_err(|_| "peer endpoint failed")?;
    let role = if desktop {
        DeviceRole::Owner
    } else {
        DeviceRole::Controller
    };
    let invitation = host
        .handle()
        .peer_invitation(Some(role))
        .await
        .map_err(|_| "invitation failed")?
        .ok_or("no invitation")?;
    let addresses = info
        .address
        .direct_addrs
        .iter()
        .map(|a| DirectAddress::new(a.ip().to_string(), a.port()))
        .collect::<Result<Vec<_>, _>>()?;
    let expiry = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64 + lifetime * 1000;
    let (link, pairing) = fixture_pairing::export(
        &info.binding,
        addresses.clone(),
        advertised_relays.clone(),
        &invitation,
        role,
        expiry,
    )?;
    serde_json::to_writer(
        &mut private,
        &serde_json::json!({"pairingLink":link.to_link()?, "pairing":pairing, "configDir":config_dir, "serviceProfile":if desktop { "desktop" } else { "mobile" }, "pid":std::process::id(), "project":project, "imageSession":image_session, "imageID":image_id, "imageBytes":image_bytes.len(), "imageSHA256":image_hash}),
    )?;
    private.write_all(b"\n")?;
    private.sync_all()?;
    println!("Host mobile fixture ready; invitation is in the private output file.");
    io::stdout().flush()?;
    let (commands, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in io::stdin().lock().lines() {
            match line {
                Ok(line) => {
                    if commands.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let lifetime = tokio::time::sleep(Duration::from_secs(lifetime));
    tokio::pin!(lifetime);
    loop {
        tokio::select! {
            _ = &mut lifetime => break,
            command = receiver.recv() => match command.as_deref() {
                None | Some("stop") => break,
                Some("invite") => {
                    let invitation = host.handle().peer_invitation(Some(DeviceRole::Owner)).await
                        .map_err(|_| "victim invitation failed")?.ok_or("victim invitation missing")?;
                    let link = PairingCode::new(
                        &info.binding,
                        if advertised_relays.is_empty() { addresses.clone() } else { vec![] },
                        advertised_relays.clone(),
                        *invitation.as_bytes(),
                    )?;
                    let path = root.join("victim.json");
                    let mut options = std::fs::OpenOptions::new(); options.write(true).create_new(true);
                    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
                    let mut file=options.open(path)?;
                    serde_json::to_writer(&mut file,&serde_json::json!({"pairingLink":link.to_link()?}))?;
                    file.sync_all()?;
                    println!("victim invitation ready"); io::stdout().flush()?;
                },
                Some(_) => return Err("unknown fixture command".into()),
            }
        }
    }
    // Real Host teardown closes the endpoint and sockets before temporary storage disappears.
    tokio::task::spawn_blocking(move || host.shutdown(Duration::from_secs(15))).await??;
    Ok(())
}
fn ensure_temporary_parent(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if !path.is_absolute() {
        return Err("private output must be an absolute temporary path".into());
    }
    let parent = path
        .parent()
        .ok_or("private output needs a parent")?
        .canonicalize()?;
    let temp = std::env::temp_dir().canonicalize()?;
    if !parent.starts_with(&temp) && !parent.starts_with(Path::new("/private/tmp")) {
        return Err("private output must be inside a temporary directory".into());
    }
    Ok(())
}
struct RemoveOutput(PathBuf);
impl Drop for RemoveOutput {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod owned_root_tests {
    use super::*;
    #[test]
    fn persistent_root_rejects_unmarked_nonempty_directories_and_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("meerkat-fault-root-case");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("unrelated"), b"preserve").unwrap();
        assert!(owned_root(&root).is_err());
        assert_eq!(std::fs::read(root.join("unrelated")).unwrap(), b"preserve");
        #[cfg(unix)]
        {
            let link = tmp.path().join("meerkat-fault-root-link");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            assert!(owned_root(&link).is_err());
        }
    }
    #[test]
    fn persistent_root_initializes_empty_owned_case_and_reopens_only_marked_case() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("meerkat-fault-root-case");
        std::fs::create_dir(&root).unwrap();
        assert!(owned_root(&root).is_ok());
        assert_eq!(
            std::fs::read(root.join(".fault-fixture-owner")).unwrap(),
            b"meerkat-fault-v1\n"
        );
        std::fs::write(root.join("persist"), b"identity").unwrap();
        assert!(owned_root(&root).is_ok());
    }
}
fn owned_root(path: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !path.is_absolute()
        || std::fs::symlink_metadata(path)?.file_type().is_symlink()
        || !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("meerkat-fault-root-"))
    {
        return Err("persistent root must be an owned temporary fixture directory".into());
    }
    let root = path.canonicalize()?;
    let temporary = std::env::temp_dir().canonicalize()?;
    if !root.starts_with(&temporary)
        && !root.starts_with(Path::new("/private/tmp"))
        && !root.starts_with(Path::new("/tmp"))
    {
        return Err("persistent root must be temporary".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(&root)?;
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err("fixture owner mismatch".into());
        }
    }
    let marker = root.join(".fault-fixture-owner");
    if !marker.exists() {
        if std::fs::read_dir(&root)?.next().is_some() {
            return Err("unmarked nonempty fixture root".into());
        }
        std::fs::write(&marker, b"meerkat-fault-v1\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600))?;
        }
    } else if std::fs::symlink_metadata(&marker)?.file_type().is_symlink()
        || std::fs::read(&marker)? != b"meerkat-fault-v1\n"
    {
        return Err("fixture marker mismatch".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(root)
}
