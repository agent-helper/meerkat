#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
mod assets;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod buddy;
mod cloud_account;
#[cfg(feature = "diagnostics")]
mod diagnostics;
mod drafts;
mod gpui_dev;
#[cfg(test)]
mod gpui_test;
mod host_package;
mod host_settings_model;
mod host_setup;
mod hosts;
mod locale;
#[cfg(target_os = "macos")]
mod macos;
mod monitors;
mod operation_text;
mod pet;
mod project_files;
mod remote_hosts;
mod runtime_pick;
mod session_list;
mod state;
mod system;
mod theme;
mod tray;
mod ui_support;
mod update;
#[cfg(target_os = "windows")]
mod windows_file_dialog;
#[cfg(target_os = "windows")]
mod windows_tray;

use meerkat::config::Config;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut directory: Option<PathBuf> = None;
    let mut settings = false;
    #[cfg(feature = "diagnostics")]
    let mut self_test = false;
    #[cfg(not(feature = "diagnostics"))]
    let self_test = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config-dir" => {
                directory = Some(args.next().ok_or("--config-dir needs a directory")?.into())
            }
            "--settings" => settings = true,
            #[cfg(feature = "diagnostics")]
            "--self-test" => self_test = true,
            #[cfg(feature = "diagnostics")]
            "--self-test-restart" => {}
            #[cfg(feature = "diagnostics")]
            "--capture-dir" => {
                args.next().ok_or("--capture-dir needs a directory")?;
            }
            _ => return Err(format!("Unknown argument: {arg}").into()),
        }
    }
    use meerkat_service_manager::InstanceSpec;
    // Without --config-dir, this build's own folder: a debug build's is `Meerkat Dev`.
    let build = InstanceSpec::for_build()
        .map_err(|error| format!("Cannot find this build's Meerkat folder: {error}"))?;
    let chosen = match &directory {
        None => build.clone(),
        Some(directory) => InstanceSpec::select(
            Some(directory.clone()),
            InstanceSpec::default_instance()
                .map_err(|error| format!("Cannot find the default Meerkat folder: {error}"))?,
        ),
    };
    let lock_directory = meerkat::instance::lock_directory(&chosen, &build);
    // A self-test must not activate or interfere with the user's running companion.
    let instance_directory = if self_test {
        directory
            .as_ref()
            .ok_or("--self-test requires --config-dir")?
    } else {
        &lock_directory
    };
    let Some(instance) = meerkat::instance::SingleInstance::acquire(instance_directory)
        .map_err(|error| format!("Cannot acquire Meerkat single-instance lock: {error}"))?
    else {
        match meerkat::instance::activate_running(instance_directory) {
            Ok(()) => eprintln!("Meerkat is already running; showing its main window."),
            Err(error) => eprintln!("Meerkat is already running but did not respond: {error}"),
        }
        return Ok(());
    };
    let directory = chosen.config_dir;
    let _logging = meerkat::logging::init(&directory)
        .map_err(|error| format!("Cannot initialize Meerkat logging: {error}"))?;
    log::info!("Meerkat {} starting", env!("CARGO_PKG_VERSION"));
    log::debug!("Config directory: {}", directory.display());
    if update::enabled(&directory) {
        match update::apply(&directory) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(e) => log::error!("Cannot install desktop update: {e}"),
        }
    }
    let activation = instance
        .listen()
        .inspect_err(|error| log::warn!("Repeated launches cannot open Settings: {error}"))
        .ok();
    let result = run(directory, settings, activation, self_test);
    match &result {
        Ok(()) => log::info!("Meerkat exiting"),
        Err(error) => log::error!("Meerkat failed: {error}"),
    }
    result
}

fn run(
    directory: PathBuf,
    settings: bool,
    activation: Option<meerkat::instance::ActivationListener>,
    self_test: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = directory.join("settings.json");
    let (config, error) = match Config::load(&path) {
        Ok(config) => {
            log::debug!("Configuration loaded from {}", path.display());
            (config, None)
        }
        Err(e) => {
            log::error!("Cannot load configuration at {}: {e}", path.display());
            (Config::default(), Some(e))
        }
    };
    let open = settings || error.is_some();
    let mut state = state::State::new(config.clone(), path, open, error);
    // The Host service of this config folder (the default one is this user's default
    // instance, a `--config-dir` an isolated one), brought up by the Host worker. The
    // self-test runs its Host as its own child instead, never as an OS service.
    #[cfg(feature = "diagnostics")]
    let setup = if self_test {
        diagnostics::host_setup(&directory)
    } else {
        host_setup::SetupEnv::for_current_user(
            &directory,
            Default::default(),
            config.launch_local_host,
        )
    };
    #[cfg(not(feature = "diagnostics"))]
    let setup = host_setup::SetupEnv::for_current_user(
        &directory,
        Default::default(),
        config.launch_local_host,
    );
    if self_test {
        // Workspace restoration may open chat. The native self-test begins with
        // only the companion visible and opens its own windows in sequence.
        state.apply(tray::Action::CloseChat);
    } else if !state.settings_open {
        state.apply(tray::Action::OpenChat);
    }
    gpui_dev::run(state, setup, activation)
}
