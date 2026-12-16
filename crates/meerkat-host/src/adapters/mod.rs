pub mod antigravity;
pub mod claude;
pub mod codex;

use crate::{
    domain::ModelOption,
    runtime::{Provider, RuntimePaths, RuntimeResolver, login_env},
};
use std::time::Duration;

/// The models `provider` offers, read without a session: Claude's from the `initialize`
/// answer of a CLI started without settings or a saved session and sent no message,
/// Codex's from `model/list` on a read-only app-server. `custom`/`cached`: the runtime
/// paths runtime detection takes. `root_override`: the Host's test-only provider root, in
/// place of the Agent's config folder.
pub fn read_models(
    provider: Provider,
    custom: &RuntimePaths,
    cached: &RuntimePaths,
    root_override: Option<&std::path::Path>,
) -> Result<Vec<ModelOption>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let found = RuntimeResolver::default()
            .resolve_cached(provider, custom.get(provider), cached.get(provider))
            .await?;
        if provider == Provider::Antigravity {
            let output = tokio::time::timeout(
                Duration::from_secs(30),
                tokio::process::Command::new(found.executable)
                    .arg("models")
                    .env_clear()
                    .envs(login_env::current().iter())
                    .kill_on_drop(true)
                    .output(),
            )
            .await
            .map_err(|_| "Antigravity model list timed out")?
            .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err(format!(
                    "Antigravity models: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            return Ok(String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| {
                    let (id, name) = line.trim().split_once('\t')?;
                    Some(ModelOption {
                        id: id.into(),
                        name: name.into(),
                        ..Default::default()
                    })
                })
                .collect());
        }
        let root = match root_override {
            Some(root) => root.to_owned(),
            None => crate::agent_history::root(provider)?,
        };
        match provider {
            Provider::Antigravity => unreachable!("handled before history lookup"),
            Provider::Claude => {
                // As a worker launches it: only a config directory the user chose goes on.
                let config = login_env::var_os("CLAUDE_CONFIG_DIR")
                    .filter(|dir| !dir.is_empty())
                    .map(|_| root);
                let home = dirs::home_dir().ok_or("Cannot locate the home directory")?;
                let mut options = found.claude_options(home, config)?;
                options.config_scope = claude_code_sdk::ConfigScope::Isolated;
                options.no_session_persistence = true;
                options.limits.init_timeout = Duration::from_secs(15);
                claude::probe_models(options)
                    .await
                    .map_err(|e| format!("Claude Code: {e}"))
            }
            Provider::Codex => {
                let mut options = found.codex_options(root.clone(), root)?;
                options.limits.init_timeout = Duration::from_secs(15);
                options.limits.control_timeout = Duration::from_secs(15);
                let read = async {
                    let mut query = codex_app_server::Query::connect(options).await?;
                    let rows = query.models().await;
                    // The model a thread runs with none chosen; an older Codex that cannot
                    // say leaves `isDefault` the default.
                    let config = match rows {
                        Ok(_) => query.config().await.ok(),
                        Err(_) => None,
                    };
                    let _ = query.close().await;
                    rows.map(|rows| (rows, config))
                };
                read.await
                    .map(|(rows, config)| {
                        let configured =
                            config.as_ref().and_then(|c| c["config"]["model"].as_str());
                        codex::models(&rows, configured)
                    })
                    .map_err(|e| format!("Codex app-server: {e}"))
            }
        }
    })
}

/// The plan usage of the account `provider` is logged in with, read without a session in
/// the way [`read_models`] reads models: Claude Code answers `get_usage` in a CLI started
/// without settings (so no hooks run) or a saved session, Codex `account/rateLimits/read` on
/// a read-only app-server. Antigravity uses a private ACP /usage command or an idle CLI status line.
/// All three use their own login.
pub fn read_account_usage(
    provider: Provider,
    custom: &RuntimePaths,
    cached: &RuntimePaths,
    root_override: Option<&std::path::Path>,
) -> Result<meerkat_protocol::view::AccountUsage, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let found = RuntimeResolver::default()
            .resolve_cached(provider, custom.get(provider), cached.get(provider))
            .await?;
        let root = || match root_override {
            Some(root) => Ok(root.to_owned()),
            None => crate::agent_history::root(provider),
        };
        let now = std::time::SystemTime::now;
        match provider {
            Provider::Antigravity => antigravity::usage::read(&found.executable).await,
            Provider::Claude => {
                let root = root()?;
                let config = login_env::var_os("CLAUDE_CONFIG_DIR")
                    .filter(|dir| !dir.is_empty())
                    .map(|_| root);
                let home = dirs::home_dir().ok_or("Cannot locate the home directory")?;
                let mut options = found.claude_options(home, config)?;
                options.config_scope = claude_code_sdk::ConfigScope::Isolated;
                options.no_session_persistence = true;
                options.limits.init_timeout = Duration::from_secs(15);
                options.limits.control_timeout = Duration::from_secs(15);
                let read = async {
                    let (client, _events) = claude_code_sdk::Client::connect(options).await?;
                    let answer = client.usage().await;
                    let _ = client.close().await;
                    answer
                };
                let answer = read.await.map_err(|e| format!("Claude Code: {e}"))?;
                crate::account_usage::from_claude(&answer, now())
            }
            Provider::Codex => {
                let root = root()?;
                let mut options = found.codex_options(root.clone(), root)?;
                options.limits.init_timeout = Duration::from_secs(15);
                options.limits.control_timeout = Duration::from_secs(15);
                let read = async {
                    let mut query = codex_app_server::Query::connect(options).await?;
                    let answer = query.rate_limits().await;
                    let _ = query.close().await;
                    answer
                };
                let answer = read.await.map_err(|e| format!("Codex app-server: {e}"))?;
                crate::account_usage::from_codex(&answer, now())
            }
        }
    })
}
