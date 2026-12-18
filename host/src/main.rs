//! `meerkat-host`: the Host server (`serve`) and its management commands. See the library
//! for what each does; this file parses, prints and picks the exit status.

use clap::{Args, Parser, Subcommand, ValueEnum};
use meerkat_host::host::StopCause;
use meerkat_host_cli::commands::{self, CommandError, Status, StopOptions, Stopped};
use meerkat_host_cli::serve::{ServeError, ServeOptions};
use meerkat_service_manager::{
    ExecutableState, InstallOutcome, InstanceSpec, ProcessState, ServiceManager, StartOutcome,
    UninstallOutcome, UpgradeOutcome,
};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

/// How long start, restart and readiness checks wait for the Host to answer.
const READY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Parser)]
#[command(name = "meerkat-host", version = meerkat_host_cli::version(), about = "Meerkat Host: serve Agent sessions and manage the Host service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct Instance {
    /// The Host's config directory. Omitted: this build's instance, the default one (a
    /// debug build's is the isolated `Meerkat Dev` instance). Another directory is an
    /// isolated instance with its own lock, endpoint and service.
    #[arg(long, value_name = "DIR")]
    config_dir: Option<PathBuf>,
}

#[derive(Args, Clone)]
struct Stopping {
    /// Stop even while work runs, is queued or waits for an answer; the Host cancels it.
    #[arg(long)]
    cancel_running: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Toggle {
    On,
    Off,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum PairRole {
    Owner,
    Controller,
}
impl From<PairRole> for meerkat_protocol::view::DeviceRole {
    fn from(role: PairRole) -> Self {
        match role {
            PairRole::Owner => Self::Owner,
            PairRole::Controller => Self::Controller,
        }
    }
}

#[derive(Subcommand)]
enum HookAction {
    /// Show plugin, forwarder and last receipt information.
    Status {
        #[arg(long)]
        hooks_file: Option<PathBuf>,
    },
    /// Add Meerkat to an Antigravity hooks.json without replacing other hooks.
    InstallAntigravity {
        #[arg(long)]
        hooks_file: PathBuf,
    },
    /// Remove only Meerkat's unmodified Antigravity entry.
    RemoveAntigravity {
        #[arg(long)]
        hooks_file: PathBuf,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Inspect reporting plugins or manage the Antigravity entry in a hooks.json file.
    Hooks {
        #[command(flatten)]
        instance: Instance,
        #[command(subcommand)]
        action: HookAction,
    },
    /// Run the Host in the foreground until SIGINT/SIGTERM (what the service runs).
    Serve {
        #[command(flatten)]
        instance: Instance,
        /// Keep this process's environment instead of reading the login shell's.
        #[arg(long)]
        no_login_env: bool,
        /// Run under the OS service manager (set by the service definition): the Host may
        /// then be restarted over the protocol, by exiting with status 75.
        #[arg(long)]
        supervised: bool,
    },
    /// Show the service and the running Host.
    Status {
        #[command(flatten)]
        instance: Instance,
    },
    /// Pair a device (first owner, then controllers unless --role is given).
    Pair {
        #[command(flatten)]
        instance: Instance,
        /// Turn remote control on in the Host's settings first.
        #[arg(long)]
        enable_remote: bool,
        #[arg(long, value_enum)]
        role: Option<PairRole>,
    },
    /// Show the existing public Host endpoint used for Meerkat Cloud ownership claims.
    ClaimEndpoint {
        #[command(flatten)]
        instance: Instance,
    },
    /// Authorize and sign a Meerkat Cloud Host ownership challenge locally.
    SignClaim {
        #[command(flatten)]
        instance: Instance,
        /// Trusted canonical HTTPS origin of the Cloud deployment.
        #[arg(long)]
        origin: String,
        /// Account UUID the local operator authorizes to claim the Host.
        #[arg(long)]
        account_id: String,
        /// UUID returned by the approved challenge request.
        #[arg(long)]
        challenge_id: String,
        /// Base64url signing_bytes returned by the approved challenge request.
        #[arg(long)]
        signing_bytes: String,
    },
    /// List paired devices, or revoke one.
    Devices {
        #[command(flatten)]
        instance: Instance,
        #[command(subcommand)]
        action: Option<DeviceAction>,
    },
    /// Manage private relay certificate authorities for this Host and desktop instance.
    RelayTrust {
        #[command(subcommand)]
        action: RelayTrustAction,
    },
    /// Manage local directories trusted for remote Git access.
    Trust {
        /// The Host instance configuration directory.
        #[arg(long, global = true, value_name = "DIR")]
        config_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: TrustAction,
    },
    /// Install or update this user's Host service and ensure it is running.
    Setup {
        #[command(flatten)]
        instance: Instance,
    },
    /// Install this program as the user's Host service (not started).
    InstallService {
        #[command(flatten)]
        instance: Instance,
        /// Start the service at login.
        #[arg(long, value_enum, value_name = "on|off")]
        auto_start: Option<Toggle>,
    },
    /// Turn start-at-login of the installed service on or off.
    AutoStart {
        #[arg(value_enum, value_name = "on|off")]
        state: Toggle,
        #[command(flatten)]
        instance: Instance,
    },
    /// Stop the Host and remove the service registration; Host data stays.
    UninstallService {
        #[command(flatten)]
        instance: Instance,
        #[command(flatten)]
        stopping: Stopping,
        /// If the Host does not answer, stop it through the OS.
        #[arg(long)]
        force: bool,
    },
    /// Start the installed service and wait until the Host answers.
    Start {
        #[command(flatten)]
        instance: Instance,
    },
    /// Let the Host shut itself down; with --force, stop an unresponsive one via the OS.
    Stop {
        #[command(flatten)]
        instance: Instance,
        #[command(flatten)]
        stopping: Stopping,
        /// If the Host does not answer, stop it through the OS (its running work ends).
        #[arg(long)]
        force: bool,
    },
    /// Stop the service's Host, then start it again.
    Restart {
        #[command(flatten)]
        instance: Instance,
        #[command(flatten)]
        stopping: Stopping,
    },
    /// Download and verify the newest compatible GitHub release for the service or standalone CLI.
    Upgrade {
        #[command(flatten)]
        instance: Instance,
    },
    /// Print this program's version and the protocol revision it speaks.
    Version {
        /// One line of JSON (`version`, `build_id`, `protocol_revision`) for programs.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum RelayTrustAction {
    /// Import an operator-supplied CA for the exact origin in the bundle.
    Import {
        file: PathBuf,
        /// Replace a different CA previously trusted for this origin.
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        instance: Instance,
    },
}

#[derive(Subcommand)]
enum TrustAction {
    /// Show canonical trusted directory paths.
    List,
    /// Trust a directory and its descendants.
    Add { path: PathBuf },
    /// Revoke a trusted directory.
    Remove { path: PathBuf },
}

#[derive(Subcommand)]
enum DeviceAction {
    /// Revoke a paired device: it can no longer connect.
    Revoke { device_id: String },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        // First: signals are blocked before any other thread starts.
        Command::Serve {
            instance,
            no_login_env,
            supervised,
        } => serve(instance, no_login_env, supervised),
        command => match manage(command) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("meerkat-host: {error}");
                ExitCode::FAILURE
            }
        },
    }
}

// Only cargo run from this checkout may prepare a missing debug sibling.
// Packaged Hosts, isolated verification and service launches never invoke Cargo.
#[cfg(all(windows, debug_assertions))]
fn prepare_dev_hook() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    if exe.with_file_name("meerkat-hook.exe").exists()
        || std::env::var_os("CARGO_MANIFEST_DIR").as_deref() != Some(manifest.as_os_str())
        || !manifest.join("src/bin/meerkat-hook.rs").is_file()
        || exe.parent().and_then(|d| d.file_name()) != Some(std::ffi::OsStr::new("debug"))
    {
        return;
    }
    let result = std::process::Command::new(env!("CARGO"))
        .current_dir(manifest)
        .args(["build", "-p", "meerkat-host-cli", "--bin", "meerkat-hook"])
        .status();
    if !result.is_ok_and(|s| s.success()) {
        eprintln!("Cannot prepare meerkat-hook.exe. Run cargo build-host in the workspace.");
    }
}

fn serve(instance: Instance, no_login_env: bool, supervised: bool) -> ExitCode {
    #[cfg(all(windows, debug_assertions))]
    if !supervised && !no_login_env && instance.config_dir.is_none() {
        prepare_dev_hook();
    }
    let options = ServeOptions {
        config_dir: instance.config_dir,
        login_env: !no_login_env,
        supervised,
        ..ServeOptions::default()
    };
    match meerkat_host_cli::serve::serve(options) {
        Ok(report) if report.cause == StopCause::Restart => {
            ExitCode::from(meerkat_host_cli::serve::RESTART_EXIT_CODE)
        }
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("meerkat-host: {error}");
            ExitCode::from(ServeError::exit_code(&error))
        }
    }
}

fn spec(instance: &Instance) -> Result<InstanceSpec, CommandError> {
    Ok(InstanceSpec::from_config_dir(instance.config_dir.clone())?)
}

fn manager() -> Result<ServiceManager, CommandError> {
    Ok(ServiceManager::for_current_user()?)
}

fn stop_options(stopping: &Stopping, force: bool) -> StopOptions {
    StopOptions {
        cancel_running: stopping.cancel_running,
        force,
        ..StopOptions::default()
    }
}

fn manage(command: Command) -> Result<ExitCode, CommandError> {
    match command {
        Command::Serve { .. } => unreachable!("handled in main"),
        Command::Version { json } => print_version(json),
        Command::ClaimEndpoint { instance } => {
            let endpoint = meerkat_host::remote::cloud_claim::endpoint_for_instance(
                &spec(&instance)?.config_dir,
            )
            .map_err(CommandError::Claim)?;
            println!("{endpoint}");
        }
        Command::SignClaim {
            instance,
            origin,
            account_id,
            challenge_id,
            signing_bytes,
        } => {
            use meerkat_host::remote::cloud_claim::{Approval, sign_for_instance};
            let approval = Approval {
                origin: &origin,
                account_id: &account_id,
                challenge_id: &challenge_id,
            };
            let signature =
                sign_for_instance(&spec(&instance)?.config_dir, &signing_bytes, approval)
                    .map_err(CommandError::Claim)?;
            println!("{signature}");
        }
        Command::RelayTrust {
            action:
                RelayTrustAction::Import {
                    file,
                    replace,
                    instance,
                },
        } => {
            let dir = spec(&instance)?.config_dir;
            let origin = meerkat_connectivity::trust::RelayTrust::import(&dir, &file, replace)
                .map_err(CommandError::RelayTrust)?;
            println!(
                "Trusted {origin} in {}. Restart active Host and desktop connections to apply.",
                dir.display()
            );
        }
        Command::Trust { config_dir, action } => {
            use meerkat_service_manager::trusted_directories;
            let config = InstanceSpec::from_config_dir(config_dir)?.config_dir;
            match action {
                TrustAction::List => {
                    for path in trusted_directories::list(&config)? {
                        println!("{}", path.display());
                    }
                }
                TrustAction::Add { path } => {
                    println!("{}", trusted_directories::add(&config, &path)?.display());
                }
                TrustAction::Remove { path } => {
                    if !trusted_directories::remove(&config, &path)? {
                        return Err(CommandError::Untrusted(path));
                    }
                }
            }
        }
        Command::Hooks { instance, action } => {
            use meerkat_host::integrations::{configure_antigravity, hook_health};
            let dir = spec(&instance)?.config_dir;
            match action {
                HookAction::Status { hooks_file } => {
                    let home = dirs::home_dir()
                        .ok_or_else(|| CommandError::Hooks("Home directory unavailable".into()))?;
                    let codex = std::env::var_os("CODEX_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| home.join(".codex"));
                    let file = hooks_file.unwrap_or_else(|| home.join(".gemini/config/hooks.json"));
                    println!("{}", hook_health(&dir, &file, &codex));
                }
                HookAction::InstallAntigravity { hooks_file } => {
                    configure_antigravity(&dir, &hooks_file, true).map_err(CommandError::Hooks)?
                }
                HookAction::RemoveAntigravity { hooks_file } => {
                    configure_antigravity(&dir, &hooks_file, false).map_err(CommandError::Hooks)?
                }
            }
        }
        Command::Status { instance } => {
            print_status(&commands::status(&manager()?, &spec(&instance)?)?);
        }
        Command::Pair {
            instance,
            enable_remote,
            role,
        } => return pair(&instance, enable_remote, role.map(Into::into)),
        Command::Devices { instance, action } => devices(&instance, action)?,
        Command::Setup { instance } => {
            let started = commands::setup(
                &manager()?,
                &spec(&instance)?,
                &this_program()?,
                meerkat_host_cli::version(),
                READY_TIMEOUT,
            )?;
            println!("Host is ready (run {}).", started.ready.epoch);
        }
        Command::InstallService {
            instance,
            auto_start,
        } => {
            let source = this_program()?;
            let version = meerkat_host_cli::version();
            let auto_start = auto_start.map(|toggle| matches!(toggle, Toggle::On));
            let installed = commands::install_service(
                &manager()?,
                &spec(&instance)?,
                &source,
                version,
                auto_start,
            )?;
            match &installed.outcome {
                InstallOutcome::Installed {
                    manifest, program, ..
                } => println!(
                    "Installed Host {} at {} (auto start {}); start it with `meerkat-host start`.",
                    program.version,
                    program.executable.display(),
                    on_off(manifest.auto_start)
                ),
                InstallOutcome::AlreadyInstalled { program, .. } => {
                    println!("Host {} is already installed.", program.version)
                }
            }
            if let Some(change) = installed.auto_start {
                println!("Auto start is now {}.", on_off(change.current));
            }
            #[cfg(target_os = "linux")]
            print_linger();
        }
        Command::AutoStart { state, instance } => {
            let change = commands::set_auto_start(
                &manager()?,
                &spec(&instance)?,
                matches!(state, Toggle::On),
            )?;
            println!(
                "Start at login: {} (was {})",
                on_off(change.current),
                on_off(change.previous)
            );
        }
        Command::UninstallService {
            instance,
            stopping,
            force,
        } => {
            let (stopped, outcome) = commands::uninstall_service(
                &manager()?,
                &spec(&instance)?,
                &stop_options(&stopping, force),
            )?;
            print_stopped(&stopped);
            match outcome {
                UninstallOutcome::Removed { .. } => {
                    println!("Removed the Host service; its data stays in place.")
                }
                UninstallOutcome::NotInstalled => println!("No Host service was installed."),
            }
        }
        Command::Start { instance } => {
            let started = commands::start(&manager()?, &spec(&instance)?, READY_TIMEOUT)?;
            let verb = match started.outcome {
                StartOutcome::Started { .. } => "Started",
                StartOutcome::AlreadyRunning { .. } => "Already running:",
            };
            println!("{verb} the Host (run {}).", started.ready.epoch);
            if !cfg!(debug_assertions)
                && instance.config_dir.is_none()
                && let Ok(manager) = manager()
                && let Ok(status) = manager.inspect(&spec(&instance)?)
                && let Some(program) = status.program
            {
                meerkat_host_cli::update::notice(&program.version);
            }
        }
        Command::Stop {
            instance,
            stopping,
            force,
        } => {
            let stopped = commands::stop(
                &manager()?,
                &spec(&instance)?,
                &stop_options(&stopping, force),
            )?;
            print_stopped(&stopped);
        }
        Command::Restart { instance, stopping } => {
            let started = commands::restart(
                &manager()?,
                &spec(&instance)?,
                &stop_options(&stopping, false),
                READY_TIMEOUT,
            )?;
            println!("Restarted the Host (run {}).", started.ready.epoch);
        }
        Command::Upgrade { instance } => {
            let Some(outcome) = meerkat_host_cli::update::upgrade(&manager()?, &spec(&instance)?)?
            else {
                return Ok(ExitCode::SUCCESS);
            };
            match outcome {
                UpgradeOutcome::Upgraded { from, to, ready } => {
                    println!(
                        "Upgraded the Host from {from} to {to} (run {}).",
                        ready.epoch
                    )
                }
                UpgradeOutcome::AlreadyCurrent { version } => {
                    println!("Host {version} is already installed.")
                }
                UpgradeOutcome::SwitchedOffline { from, to } => println!(
                    "Switched the stopped Host from {from} to {to}; start it with `meerkat-host start`."
                ),
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// This program, as the source an install or upgrade copies.
fn this_program() -> Result<PathBuf, CommandError> {
    std::env::current_exe().map_err(|source| {
        CommandError::Service(meerkat_service_manager::ServiceError::Io {
            context: "Cannot locate this program".into(),
            source,
        })
    })
}

fn devices(instance: &Instance, action: Option<DeviceAction>) -> Result<(), CommandError> {
    let paths = meerkat_service_manager::InstancePaths::resolve(&spec(instance)?)?;
    commands::block_on(async {
        let client = commands::connect(&paths).await?;
        match action {
            None => {
                let devices = commands::devices(&client).await?;
                if devices.is_empty() {
                    println!("No paired devices.");
                }
                for device in devices {
                    let name = device.display_name.as_deref().unwrap_or(&device.name);
                    println!("{}\t{name}\t{}\t{:?}", device.id, device.model, device.role);
                }
            }
            Some(DeviceAction::Revoke { device_id }) => {
                commands::revoke_device(&client, &device_id).await?;
                println!("Revoked {device_id}.");
            }
        }
        Ok(())
    })
}

fn pair(
    instance: &Instance,
    enable_remote: bool,
    role: Option<meerkat_protocol::view::DeviceRole>,
) -> Result<ExitCode, CommandError> {
    let paths = meerkat_service_manager::InstancePaths::resolve(&spec(instance)?)?;
    let snapshot = commands::block_on(async {
        let client = commands::connect(&paths).await?;
        commands::pair_as(
            &client,
            enable_remote,
            role,
            |payload| match qrcode::QrCode::new(payload.as_bytes()) {
                Ok(code) => {
                    let image = code
                        .render::<qrcode::render::unicode::Dense1x2>()
                        .quiet_zone(true)
                        .build();
                    println!("{image}");
                    println!("Scan this code with Meerkat on the phone (Ctrl-C cancels).");
                    // A headless Host (Linux) has no other way to hand desktop the link.
                    println!("Or paste this link in Meerkat desktop, Settings → Hosts: {payload}");
                }
                Err(error) => eprintln!("meerkat-host: cannot draw the pairing code: {error}"),
            },
        )
        .await
    })?;
    use meerkat_protocol::view::PairingState;
    match snapshot.state {
        PairingState::Paired => {
            println!(
                "Paired {} ({}).",
                snapshot.device_name.as_deref().unwrap_or("a device"),
                snapshot.device_id.as_deref().unwrap_or("unknown id")
            );
            Ok(ExitCode::SUCCESS)
        }
        state => {
            let reason = snapshot.error.map(|e| e.message).unwrap_or_default();
            eprintln!("meerkat-host: pairing ended: {state:?} {reason}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn print_stopped(stopped: &Stopped) {
    match stopped {
        Stopped::ByLease { epoch, last_exit } => match last_exit {
            Some(code) if *code != 0 => {
                println!("Stopped the Host (run {epoch}); it exited with status {code}.")
            }
            _ => println!("Stopped the Host (run {epoch})."),
        },
        Stopped::ByService => println!("Stopped the Host service through the OS."),
        Stopped::NotRunning => println!("The Host is not running."),
    }
}

/// Linux: without lingering the user's systemd manager, and the Host with it, stops when
/// the user's last session ends. Only read here; enabling it is the deployer's choice.
#[cfg(target_os = "linux")]
fn print_linger() {
    let lingering = meerkat_service_manager::SystemdUserBackend::for_current_user()
        .and_then(|backend| backend.lingering());
    if let Ok(false) = lingering {
        println!(
            "Linger:    off: the service runs only while you are logged in \
             (`loginctl enable-linger` keeps it running; see the Host README)"
        );
    }
}

fn print_status(status: &Status) {
    let instance = &status.instance;
    let paths = &instance.paths;
    let kind = if paths.is_default {
        "default"
    } else {
        "isolated"
    };
    println!(
        "Instance:  {} ({kind}, {})",
        paths.config_dir.display(),
        paths.key
    );
    println!("Endpoint:  {}", paths.endpoint.display());
    match (&instance.manifest, &instance.program) {
        (None, _) => println!("Service:   not installed"),
        (Some(_), None) => println!("Service:   installed, but the Host program is missing"),
        (Some(_), Some(program)) => {
            println!(
                "Service:   Host {} at {} (installed from {:?}, auto start {})",
                program.version,
                program.executable.display(),
                program.source,
                on_off(instance.service.auto_start)
            );
            if let Some(ExecutableState::Unavailable(reason)) = &instance.executable {
                println!("           the installed program cannot run: {reason}");
            }
        }
    }
    let process = match instance.service.process {
        ProcessState::NotLoaded => "not loaded".to_owned(),
        ProcessState::Stopped { last_exit: None } => "stopped".to_owned(),
        ProcessState::Stopped {
            last_exit: Some(code),
        } => format!("stopped (last exit {code})"),
        ProcessState::Running { pid: Some(pid) } => format!("running (pid {pid})"),
        ProcessState::Running { pid: None } => "running".to_owned(),
    };
    println!(
        "           {} with the OS, {process}",
        if instance.service.registered {
            "registered"
        } else {
            "not registered"
        }
    );
    #[cfg(target_os = "linux")]
    print_linger();
    match &status.host {
        Ok(host) => {
            println!(
                "Host:      running {} (Host {}, run {})",
                host.identity.service_version,
                host.identity.host_id.as_str(),
                host.identity.epoch.as_str()
            );
            let remote = &host.remote;
            let state = match (remote.enabled, &remote.peer) {
                (false, _) => "off (local only)".to_owned(),
                (true, Some(peer)) => match (&peer.bound_address, &peer.error) {
                    (Some(address), _) => format!("{:?} on UDP {address}", peer.state),
                    (_, Some(error)) => format!("{:?}: {}", peer.state, error.message),
                    _ => format!("{:?}", peer.state),
                },
                (true, None) => "peer status pending".to_owned(),
            };
            println!("Remote:    {state}");
            if let Some(error) = &host.settings_error {
                println!("Settings:  {}", error.message);
            }
        }
        Err(reason) => println!("Host:      not running ({reason})"),
    }
}

fn print_version(json: bool) {
    let revision = meerkat_protocol::view::ProtocolRevision::CURRENT.0;
    let build_id = option_env!("MEERKAT_HOST_BUILD_ID").filter(|build| !build.is_empty());
    if json {
        // Build IDs are hex or similar tokens; quoting is enough.
        let build = build_id.map_or("null".to_owned(), |build| format!("\"{build}\""));
        println!(
            "{{\"version\":\"{}\",\"build_id\":{build},\"protocol_revision\":{revision}}}",
            env!("CARGO_PKG_VERSION")
        );
    } else {
        println!(
            "meerkat-host {} (protocol revision {revision})",
            meerkat_host_cli::version()
        );
    }
}
