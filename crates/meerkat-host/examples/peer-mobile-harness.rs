//! Isolated production Host/auth fixture. Secrets leave only through an explicit 0600 file.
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
    let mut relay = None;
    let mut ca = None;
    let mut lifetime = 300u64;
    let mut bind = "127.0.0.1:0".parse()?;
    let mut desktop = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().ok_or("every option requires a value")?;
        match arg.as_str() {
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
    let root = tempfile::Builder::new()
        .prefix("meerkat-mobile-fixture-")
        .tempdir()?;
    let config_dir = root.path().join("config");
    std::fs::create_dir(&config_dir)?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    std::fs::write(project.join("mode"), "approval")?;
    let executable = runtime::fake_codex(root.path());
    client::fixture_settings(executable).save(&config_dir)?;
    if desktop {
        std::fs::create_dir_all(root.path().join("agents"))?;
        std::fs::write(root.path().join("agents/mode"), "approval")?;
    }
    let (image_session, image_id, image_bytes) = runtime::seed_history_image(root.path(), &project);
    let image_hash = ring::digest::digest(&ring::digest::SHA256, &image_bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let host = prepare(HostOptions {
        config_dir: config_dir.clone(),
        user_dir: root.path().join("run"),
        capture_login_env: false,
        documents: None,
        temp_dirs: Vec::new(),
        locale: Locale::English,
        provider_root: Some(root.path().join("agents")),
        service_version: "0.0.0-mobile-fixture".into(),
        supervised: false,
        updates_integrations: false,
        service: None,
        worktree_root: root.path().join("worktrees"),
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
        addresses,
        advertised_relays,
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
    let (stop, stopped) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let _ = stop.send(());
    });
    tokio::select! { _ = stopped => {}, _ = tokio::time::sleep(Duration::from_secs(lifetime)) => {} }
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
