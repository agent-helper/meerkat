//! Installing the plugin that reports an Agent's sessions to Meerkat, through the Agent's
//! own CLI. Nothing here runs off the UI thread by itself: the Host queues an
//! [`IntegrationJob`] and the app runs it on a background thread.
use crate::host_core::Input;
use std::path::{Path, PathBuf};

const MARKETPLACE: &str = "meerkat";
const PLUGIN_ID: &str = "meerkat-link@meerkat";
/// The version in the Claude plugin's shipped plugin.json. Claude Code keeps a plugin by
/// its version, so a changed plugin reaches those who have it only under a new one; while
/// in development it stays at 0.1.0 and a changed plugin is reinstalled by hand.
pub const CLAUDE_VERSION: &str = "0.1.0";
mod diagnostics;
pub(crate) use diagnostics::HookHealth;
pub use diagnostics::{configure_antigravity, health_name, hook_health};
/// How much of a failed command's output is shown.
const SUMMARY_LIMIT: usize = 400;

/// The plugin as shipped: path under `integrations/claude/` and contents.
const CLAUDE_FILES: [(&str, &str); 4] = [
    (
        ".claude-plugin/marketplace.json",
        include_str!("../../../integrations/claude/.claude-plugin/marketplace.json"),
    ),
    (
        "meerkat-link/.claude-plugin/plugin.json",
        include_str!("../../../integrations/claude/meerkat-link/.claude-plugin/plugin.json"),
    ),
    (
        "meerkat-link/hooks/hooks.json",
        include_str!("../../../integrations/claude/meerkat-link/hooks/hooks.json"),
    ),
    (
        "meerkat-link/hooks/register.ts",
        include_str!("../../../integrations/claude/meerkat-link/hooks/register.ts"),
    ),
];
/// The plugin as shipped: path under `integrations/codex/` and contents.
fn codex_files() -> [(&'static str, &'static str); 3] {
    [
        (
            ".agents/plugins/marketplace.json",
            include_str!("../../../integrations/codex/.agents/plugins/marketplace.json"),
        ),
        (
            "meerkat-link/.codex-plugin/plugin.json",
            include_str!("../../../integrations/codex/meerkat-link/.codex-plugin/plugin.json"),
        ),
        ("meerkat-link/hooks/hooks.json", codex_hooks()),
    ]
}

// Installation and trust must use exactly the same command bytes.
fn codex_hooks() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        static LINUX: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            CODEX_HOOKS.replace(
                "$HOME/Library/Application Support/Meerkat",
                "${XDG_CONFIG_HOME:-$HOME/.config}/Meerkat",
            )
        });
        &LINUX
    }
    #[cfg(not(target_os = "linux"))]
    CODEX_HOOKS
}

const CODEX_HOOKS: &str = include_str!("../../../integrations/codex/meerkat-link/hooks/hooks.json");
/// What each of the Codex plugin's hooks runs on Unix, from `user_dir/bin/meerkat-hook`.
/// The hooks name that fixed path because Codex trusts a hook by the hash of its
/// definition, so a new Meerkat replaces only this file. Without the file a hook reads its
/// input and exits 0; with it, the hook's shell `exec`s it, so its parent is the Codex
/// process. On Windows the forwarder is `meerkat-hook.exe` (see [`shipped_forwarder`]),
/// which the Claude plugin runs too.
#[cfg(not(windows))]
const FORWARDER: &str = include_str!("../../../integrations/meerkat-hook");
/// Codex's hook events as its trust keys spell them, in the order Codex lists them
/// (`codex-rs/hooks` `hook_event_key_label`, 0.163).
const CODEX_EVENTS: [&str; 12] = [
    "pre_tool_use",
    "permission_request",
    "post_tool_use",
    "pre_compact",
    "post_compact",
    "session_start",
    "session_end",
    "user_prompt_submit",
    "subagent_start",
    "subagent_stop",
    "stop",
    "interrupt",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Antigravity,
}
impl Agent {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Antigravity];
    pub fn provider(self) -> crate::runtime::Provider {
        use crate::runtime::Provider;
        match self {
            Self::Claude => Provider::Claude,
            Self::Codex => Provider::Codex,
            Self::Antigravity => Provider::Antigravity,
        }
    }
    pub fn of(provider: crate::runtime::Provider) -> Self {
        match provider {
            crate::runtime::Provider::Antigravity => Self::Antigravity,
            crate::runtime::Provider::Claude => Self::Claude,
            crate::runtime::Provider::Codex => Self::Codex,
        }
    }
    /// Position in the per-Agent arrays of `State`.
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Missing,
    Disabled,
    /// `trusted` is `None` where the Agent has no trust step (Claude), or where Codex
    /// records hashes this Meerkat does not compute, so it cannot tell (see
    /// `codex_trust_state`).
    Installed {
        trusted: Option<bool>,
    },
    /// The Claude plugin is enabled, but older than the one this Meerkat ships. The check
    /// that finds it so updates it without asking.
    Outdated,
    /// The state could not be read; holds why.
    Unavailable(String),
}

/// What a change the Host made to a plugin by itself came to: the update a check queues
/// for an outdated plugin, or the forwarder a check brings along.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum AutoUpdate {
    /// Brought up to this Meerkat's plugin ([`CLAUDE_VERSION`]).
    Updated,
    /// The update ran, but the Agent still lists the older plugin.
    StillOutdated,
    /// The update failed; holds why.
    Failed(String),
    /// The check could not bring the forwarder along; holds why.
    ForwarderFailed(String),
}

/// Runs the Agent's CLI. Injectable so tests never start a real one.
pub trait Run {
    /// The program's standard output; an `Err` holds a short summary of what it said.
    fn run(&self, program: &Path, args: &[&str]) -> Result<String, String>;
}

/// Runs the real program in the login environment, like an agent launch: there it finds
/// the `PATH` a script-installed CLI needs and the same config directory (`CODEX_HOME`,
/// `CLAUDE_CONFIG_DIR`) that the rest of Meerkat reads.
pub struct Process;
impl Run for Process {
    fn run(&self, program: &Path, args: &[&str]) -> Result<String, String> {
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .envs(crate::runtime::login_env::current().iter())
            .stdin(std::process::Stdio::null());
        // The Host runs without a console on Windows: the Agent CLI must not open a window.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        let output = command
            .output()
            .map_err(|e| format!("Cannot run {}: {e}", program.display()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            return Ok(stdout.into_owned());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        let said: String = said.trim().chars().take(SUMMARY_LIMIT).collect();
        Err(if said.is_empty() {
            format!(
                "{} {} failed: {}",
                program.display(),
                args.join(" "),
                output.status
            )
        } else {
            said
        })
    }
}

pub fn install(agent: Agent, runtime: &Path, user_dir: &Path, run: &dyn Run) -> Result<(), String> {
    let (dir, files): (_, &[(&str, &str)]) = match agent {
        Agent::Antigravity => return Err("Antigravity uses hooks.json".into()),
        Agent::Claude => ("claude", &CLAUDE_FILES),
        Agent::Codex => ("codex", &codex_files()),
    };
    let dir = user_dir.join("integrations").join(dir);
    if uses_forwarder(agent) {
        refresh_forwarder(user_dir)?;
    }
    for (path, text) in files {
        // Claude's mod API has no platform flag for Unix. Bind its fallback
        // to the installing Linux Host, including custom XDG directories.
        #[cfg(target_os = "linux")]
        let text = if *path == "meerkat-link/hooks/register.ts" {
            let fallback = serde_json::to_string(user_dir).map_err(|e| e.to_string())?;
            std::borrow::Cow::Owned(
                text.replace("`${home}/Library/Application Support/Meerkat`", &fallback),
            )
        } else {
            std::borrow::Cow::Borrowed(*text)
        };
        write_file(&dir.join(path), text.as_bytes(), 0o644)?;
    }
    // Each step is skipped when an earlier attempt already did it, so a retry after a
    // partial install carries on instead of failing on what is there.
    let markets = run.run(runtime, &["plugin", "marketplace", "list", "--json"])?;
    if !has_marketplace(agent, &markets)? {
        let dir = dir.to_string_lossy();
        run.run(runtime, &["plugin", "marketplace", "add", &dir])?;
    }
    let plugins = run.run(runtime, &["plugin", "list", "--json"])?;
    match (agent, plugin_enabled(agent, &plugins)?) {
        (Agent::Antigravity, _) => unreachable!(),
        (_, Some(true)) => String::new(),
        (Agent::Claude, None) => run.run(runtime, &["plugin", "install", PLUGIN_ID])?,
        (Agent::Claude, Some(false)) => run.run(runtime, &["plugin", "enable", PLUGIN_ID])?,
        // `codex plugin add` also turns a disabled plugin back on.
        (Agent::Codex, _) => run.run(runtime, &["plugin", "add", PLUGIN_ID])?,
    };
    if agent == Agent::Claude && outdated(&plugins)? {
        run.run(runtime, &["plugin", "marketplace", "update", MARKETPLACE])?;
        run.run(runtime, &["plugin", "update", PLUGIN_ID])?;
    }
    Ok(())
}

pub fn uninstall(
    agent: Agent,
    runtime: &Path,
    codex_home: &Path,
    run: &dyn Run,
) -> Result<(), String> {
    match agent {
        Agent::Antigravity => Err("Antigravity uses hooks.json".into()),
        Agent::Claude => {
            run.run(runtime, &["plugin", "uninstall", PLUGIN_ID])?;
            run.run(runtime, &["plugin", "marketplace", "remove", MARKETPLACE])?;
            Ok(())
        }
        Agent::Codex => {
            // Removing a plugin that is not there succeeds, but removing a marketplace that
            // is not there fails; a retry after a partial removal skips it.
            run.run(runtime, &["plugin", "remove", PLUGIN_ID])?;
            let markets = run.run(runtime, &["plugin", "marketplace", "list", "--json"])?;
            if has_marketplace(agent, &markets)? {
                run.run(runtime, &["plugin", "marketplace", "remove", MARKETPLACE])?;
            }
            // Codex keeps the trust of a removed plugin's hooks.
            untrust_codex(codex_home)
        }
    }
}

pub fn status(agent: Agent, runtime: &Path, codex_home: &Path, run: &dyn Run) -> Status {
    let listed = run.run(runtime, &["plugin", "list", "--json"]);
    let enabled = listed
        .as_deref()
        .map_err(String::clone)
        .and_then(|text| plugin_enabled(agent, text));
    match enabled {
        Ok(Some(true))
            if agent == Agent::Claude
                && listed
                    .as_deref()
                    .is_ok_and(|text| outdated(text) == Ok(true)) =>
        {
            Status::Outdated
        }
        Ok(Some(true)) => Status::Installed {
            trusted: match agent {
                Agent::Antigravity => None,
                Agent::Claude => None,
                // No config.toml yet: nothing is trusted.
                Agent::Codex => std::fs::read_to_string(codex_home.join("config.toml"))
                    .map_or(Some(false), |config| codex_trust_state(&config)),
            },
        },
        Ok(Some(false)) => Status::Disabled,
        Ok(None) => Status::Missing,
        Err(error) => Status::Unavailable(error),
    }
}

/// The entries of what a `plugin … list --json` printed: Claude prints the array itself,
/// Codex an object holding it under `field`.
fn entries(agent: Agent, text: &str, field: &str) -> Result<Vec<serde_json::Value>, String> {
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let (list, cli) = match agent {
        Agent::Antigravity => return Err("Antigravity uses hooks.json".into()),
        Agent::Claude => (value, "claude"),
        Agent::Codex => (value[field].clone(), "codex"),
    };
    match list {
        serde_json::Value::Array(list) => Ok(list),
        _ => Err(format!("Unexpected output from `{cli} plugin`")),
    }
}

/// Reads `plugin marketplace list --json`: whether Meerkat's marketplace is registered.
fn has_marketplace(agent: Agent, text: &str) -> Result<bool, String> {
    let markets = entries(agent, text, "marketplaces")?;
    Ok(markets.iter().any(|market| market["name"] == MARKETPLACE))
}

/// Reads `plugin list --json`: whether the plugin is enabled, or `None` when it is not
/// installed. Claude lists `{ "id", "enabled", .. }`; Codex lists
/// `{ "pluginId", "installed", "enabled", .. }` under `installed`.
fn plugin_enabled(agent: Agent, text: &str) -> Result<Option<bool>, String> {
    let id = match agent {
        Agent::Antigravity => return Err("Antigravity uses hooks.json".into()),
        Agent::Claude => "id",
        Agent::Codex => "pluginId",
    };
    let ours: Vec<_> = entries(agent, text, "installed")?
        .into_iter()
        .filter(|plugin| plugin[id] == PLUGIN_ID && plugin["installed"] != false)
        .collect();
    Ok((!ours.is_empty()).then(|| ours.iter().any(|plugin| plugin["enabled"] == true)))
}

/// Reads Claude's `plugin list --json`: whether the plugin is there in a version older
/// than [`CLAUDE_VERSION`]. A newer one is left alone, so two Meerkats do not take turns
/// putting their own back.
fn outdated(text: &str) -> Result<bool, String> {
    Ok(entries(Agent::Claude, text, "installed")?
        .iter()
        .filter(|plugin| plugin["id"] == PLUGIN_ID)
        .filter_map(|plugin| plugin["version"].as_str())
        .any(older))
}

/// Whether `version` comes before [`CLAUDE_VERSION`]. One that is not dotted numbers
/// counts as older unless it is the same.
fn older(version: &str) -> bool {
    let numbers = |v: &str| {
        v.split('.')
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
    };
    match (numbers(version), numbers(CLAUDE_VERSION)) {
        (Ok(version), Ok(shipped)) => version < shipped,
        _ => version != CLAUDE_VERSION,
    }
}

/// The start that the headers of the trust tables of all the Codex plugin's hooks share:
/// `[hooks.state."<plugin id>:<hooks file>:<event>:<group>:<handler>"]`, as Codex 0.163
/// writes them (docs/archive/verification/codex-attach-spike.md).
fn trust_tables() -> String {
    format!("[hooks.state.\"{PLUGIN_ID}:hooks/hooks.json:")
}

/// The trust Codex records for each hook of the plugin as shipped: its key in
/// `[hooks.state]` and the hash Codex 0.163 computes for it, in Codex's order. The hash
/// (`codex-rs/hooks` `hook_hash`, `codex-rs/config` `version_for_toml`) is `sha256:` and the
/// hex SHA-256 of the compact JSON, keys sorted, of the hook's normalized identity:
/// `event_name`, the group's `matcher` (none for `user_prompt_submit`, `stop`,
/// `interrupt`), and the one handler as Codex reads it back: `type`, `command`, `timeout`
/// (default 600 s, at least 1; `session_end` and `interrupt` default 1, at most 3),
/// `async`, `statusMessage`. A field Codex leaves out when unset is left out. `command` is
/// the one Codex runs on its platform: on Windows the handler's `commandWindows`, which is
/// not hashed itself. Only `command` handlers without `additionalContextLimit` are
/// modelled: all the shipped hooks.json has.
fn codex_trust() -> Vec<(String, String)> {
    // Tests hold the hashes to those Codex wrote on macOS; Windows' are tested on their own.
    codex_trust_for(cfg!(all(windows, not(test))))
}

fn codex_trust_for(windows: bool) -> Vec<(String, String)> {
    let hooks: serde_json::Value = serde_json::from_str(codex_hooks()).unwrap_or_default();
    let mut trust = Vec::new();
    for (event, groups) in hooks["hooks"].as_object().into_iter().flatten() {
        let event = snake_case(event);
        let groups = groups.as_array().map(Vec::as_slice).unwrap_or_default();
        for (group_index, group) in groups.iter().enumerate() {
            let handlers = group["hooks"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            for (handler_index, handler) in handlers.iter().enumerate() {
                let timeout = handler["timeout"].as_u64();
                let timeout = match event.as_str() {
                    "session_end" | "interrupt" => timeout.unwrap_or(1).clamp(1, 3),
                    _ => timeout.unwrap_or(600).max(1),
                };
                let command = match handler.get("commandWindows") {
                    Some(command) if windows => command,
                    _ => &handler["command"],
                };
                let mut normalized = serde_json::json!({
                    "type": "command",
                    "command": command,
                    "timeout": timeout,
                    "async": handler["async"].as_bool().unwrap_or(false),
                });
                if let Some(message) = handler["statusMessage"].as_str() {
                    normalized["statusMessage"] = message.into();
                }
                let mut identity = serde_json::json!({
                    "event_name": event,
                    "hooks": [normalized],
                });
                if let Some(matcher) = group["matcher"].as_str()
                    && !matches!(event.as_str(), "user_prompt_submit" | "stop" | "interrupt")
                {
                    identity["matcher"] = matcher.into();
                }
                identity.sort_all_objects();
                let json = serde_json::to_vec(&identity).unwrap_or_default();
                let hex: String = sha256(&json).iter().map(|b| format!("{b:02x}")).collect();
                let key =
                    format!("{PLUGIN_ID}:hooks/hooks.json:{event}:{group_index}:{handler_index}");
                trust.push((key, format!("sha256:{hex}")));
            }
        }
    }
    let order = |key: &str| {
        let event = key.split(':').nth(2).unwrap_or_default();
        CODEX_EVENTS.iter().position(|known| *known == event)
    };
    trust.sort_by_key(|(key, _)| (order(key), key.clone()));
    trust
}

/// `SessionStart` -> `session_start`.
fn snake_case(name: &str) -> String {
    let mut snake = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    snake
}

/// SHA-256 (FIPS 180-4), for Codex's trust hashes without another dependency.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (state, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *state = state.wrapping_add(add);
        }
    }
    let mut digest = [0u8; 32];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_be_bytes();
    }
    digest
}

/// The header of the trust table of the hook with `key`.
fn trust_header(key: &str) -> String {
    format!("[hooks.state.\"{key}\"]")
}

/// Whether `line` is the header of the table `header` names, maybe with a comment after.
fn is_header(line: &str, header: &str) -> bool {
    line.trim_start()
        .strip_prefix(header)
        .is_some_and(|rest| rest.trim().is_empty() || rest.trim_start().starts_with('#'))
}

/// The lines of the table that starts at `lines[start]`: up to the next header.
fn table_body(lines: &[&str], start: usize) -> std::ops::Range<usize> {
    let body = start + 1;
    body..body
        + lines[body..]
            .iter()
            .take_while(|line| !line.trim_start().starts_with('['))
            .count()
}

/// The value of a `trusted_hash = "…"` line (basic or literal string).
fn hash_value(line: &str) -> Option<&str> {
    let value = line
        .trim_start()
        .strip_prefix("trusted_hash")?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let value = &value[1..];
    value.find(quote).map(|end| &value[..end])
}

/// What `config` records of the trust of the Codex plugin's hooks:
/// - `Some(true)`: every hook's table carries the hash this Meerkat computes for it;
/// - `Some(false)`: a hook has no table, or one without a `trusted_hash`, which trusting
///   fills in;
/// - `None`: every hook has a hash, but not all of them this Meerkat's (or not a string).
///   Codex may hash otherwise than this Meerkat knows, or a hook changed: Meerkat cannot
///   tell whether the hooks run, so it neither claims trust nor offers to write over them.
///
/// `enabled` is not read: a hook turned off in Codex still counts by its trust.
fn codex_trust_state(config: &str) -> Option<bool> {
    let lines: Vec<&str> = config.split('\n').collect();
    let hashes: Vec<Vec<&str>> = codex_trust()
        .iter()
        .map(|(key, _)| {
            let header = trust_header(key);
            (0..lines.len())
                .filter(|&i| is_header(lines[i], &header))
                .flat_map(|i| lines[table_body(&lines, i)].iter().copied())
                .filter(|line| assigns(line, "trusted_hash"))
                .collect()
        })
        .collect();
    if hashes.iter().any(Vec::is_empty) {
        return Some(false);
    }
    let all_ours = codex_trust()
        .iter()
        .zip(&hashes)
        .all(|((_, hash), recorded)| {
            recorded
                .iter()
                .any(|&line| hash_value(line) == Some(hash.as_str()))
        });
    all_ours.then_some(true)
}

/// `config` with `trust` (keys and hashes) recorded where nothing is, the way Codex's
/// Trust all records it; `Ok(None)` when there is nothing to add. A recorded
/// `trusted_hash` is never written over, whoever recorded it: a table of ours without one
/// gets one right under the header, every other line staying, `enabled` too; a missing
/// table is appended at the end after one blank line, ending its lines as the file does.
/// `Err` names each table of ours holding anything but `trusted_hash`,
/// `enabled`, comments and blanks, and each other line naming one of our keys (a dotted
/// key, an inline table): writing beside those could define a key twice. Nothing is
/// written then.
fn trusted(config: &str, trust: &[(String, String)]) -> Result<Option<String>, Vec<String>> {
    let eol = if config.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = config.split('\n').map(str::to_string).collect();
    let mut foreign = Vec::new();
    let mut missing = Vec::new();
    for (key, hash) in trust {
        let header = trust_header(key);
        let quoted = format!("\"{key}\"");
        let entry = format!("trusted_hash = \"{hash}\"");
        let mut found = false;
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i].trim_start();
            if is_header(line, &header) {
                found = true;
                let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
                let body = table_body(&borrowed, i);
                let mut has_hash = false;
                for j in body.clone() {
                    let line = &lines[j];
                    let text = line.trim();
                    if text.is_empty() || text.starts_with('#') {
                        continue;
                    }
                    if !trust_key(line) {
                        foreign.push(header.clone());
                        break;
                    }
                    // Whoever recorded it, a hash is never written over.
                    has_hash |= assigns(line, "trusted_hash");
                }
                let mut end = body.end;
                if !has_hash {
                    let cr = if lines[i].ends_with('\r') { "\r" } else { "" };
                    lines.insert(i + 1, format!("{entry}{cr}"));
                    end += 1;
                }
                i = end;
            } else {
                if !line.starts_with('#') && line.contains(&quoted) {
                    foreign.push(line.trim_end().to_string());
                }
                i += 1;
            }
        }
        if !found {
            missing.push((header, entry));
        }
    }
    if !foreign.is_empty() {
        foreign.dedup();
        return Err(foreign);
    }
    let mut text = lines.join("\n");
    for (header, entry) in missing {
        if !text.is_empty() {
            if !text.ends_with('\n') {
                text.push_str(eol);
            }
            text.push_str(eol);
        }
        text.push_str(&format!("{header}{eol}{entry}{eol}"));
    }
    Ok((text != config).then_some(text))
}

/// Records the trust of the Codex plugin's hooks in Codex's `config` (its
/// `config.toml`), as the user's Trust all in Codex would: what the user's explicit
/// install-and-trust or trust click asks for. Only what is missing is added; a recorded
/// hash stays. Writes the file a symlink points to, whole and private (0600); creates it
/// when missing.
pub fn trust_codex(config: &Path) -> Result<(), String> {
    if !config.is_absolute() {
        return Err("Codex's config directory is not known.".into());
    }
    let path = match std::fs::canonicalize(config) {
        Ok(path) => path,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(config).is_ok() {
                return Err(format!(
                    "Cannot write {}: it links to a file that does not exist.",
                    config.display()
                ));
            }
            config.to_path_buf()
        }
        Err(e) => return Err(format!("Cannot read {}: {e}", config.display())),
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("Cannot read {}: {e}", path.display())),
    };
    match trusted(&text, &codex_trust()) {
        Ok(Some(text)) => write_file(&path, text.as_bytes(), 0o600),
        Ok(None) => Ok(()),
        Err(entries) => Err(format!(
            "Cannot trust the plugin's hooks in {}: their entries hold settings Meerkat did \
             not write: {}",
            path.display(),
            entries.join(", ")
        )),
    }
}

/// Whether `line` is one of the lines Codex writes in the trust table of a hook:
/// `trusted_hash = …` or `enabled = …`.
fn trust_key(line: &str) -> bool {
    ["trusted_hash", "enabled"]
        .iter()
        .any(|key| assigns(line, key))
}

/// Whether `line` sets `key`.
fn assigns(line: &str, key: &str) -> bool {
    line.trim_start()
        .strip_prefix(key)
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// `config` without the trust of the Codex plugin's hooks and without the `[hooks.state]`
/// parent table that trusting also writes, once it is left without keys; `Ok(None)` when
/// it holds no such trust. Only the header and key lines of those tables go, with the
/// blank lines right after them; comments, other tables and the rest of the text stay as
/// they are. `Err` names each of those tables that holds any other line before the next
/// header: removing its header would leave that line under the table above, maybe once per
/// hook, as a duplicate key Codex cannot load. Nothing is removed then.
fn untrusted(config: &str) -> Result<Option<String>, Vec<String>> {
    let start = trust_tables();
    let header = |line: &&str| line.trim_start().starts_with('[');
    // How many blank lines `lines` starts with.
    let blanks = |lines: &[&str]| lines.iter().take_while(|l| l.trim().is_empty()).count();
    let lines: Vec<&str> = config.split('\n').collect();
    let mut kept = Vec::with_capacity(lines.len());
    let mut foreign = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].trim_start().starts_with(&start) {
            kept.push(lines[i]);
            i += 1;
            continue;
        }
        let table = lines[i].trim();
        let body = i + 1..i + 1 + lines[i + 1..].iter().take_while(|l| !header(l)).count();
        // Blank lines right after a line that goes, go with it.
        let mut going = true;
        for line in &lines[body.clone()] {
            if trust_key(line) {
                going = true;
            } else if line.trim().is_empty() {
                if !going {
                    kept.push(line);
                }
            } else if line.trim_start().starts_with('#') {
                going = false;
                kept.push(line);
            } else {
                foreign.push(table.to_string());
                break;
            }
        }
        i = body.end;
    }
    if !foreign.is_empty() {
        return Err(foreign);
    }
    if kept.len() == lines.len() {
        return Ok(None);
    }
    // Without keys of its own: up to the next header there are only blanks and comments.
    let empty_parent = (0..kept.len()).find(|&i| {
        kept[i].trim() == "[hooks.state]"
            && kept[i + 1..]
                .iter()
                .map(|line| line.trim_start())
                .find(|line| !line.is_empty() && !line.starts_with('#'))
                .is_none_or(|line| line.starts_with('['))
    });
    if let Some(i) = empty_parent {
        let end = i + 1 + blanks(&kept[i + 1..]);
        kept.drain(i..end);
    }
    let mut text = kept.join("\n");
    // When the plugin's tables ended the file, its last line end went with them.
    if config.ends_with('\n') && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(Some(text))
}

fn untrust_codex(codex_home: &Path) -> Result<(), String> {
    // A dotfile manager may keep config.toml elsewhere behind a symlink: write the file
    // itself, not a new file in the link's place.
    let path = match std::fs::canonicalize(codex_home.join("config.toml")) {
        Ok(path) => path,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(format!(
                "Cannot read {}/config.toml: {e}",
                codex_home.display()
            ));
        }
    };
    let config = std::fs::read_to_string(&path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    match untrusted(&config) {
        // Codex keeps its config.toml private to the user.
        Ok(Some(config)) => write_file(&path, config.as_bytes(), 0o600),
        Ok(None) => Ok(()),
        Err(tables) => Err(format!(
            "The plugin is removed, but the trust of its hooks is left in {}: their tables \
             hold settings Meerkat did not write. Remove by hand: {}",
            path.display(),
            tables.join(", ")
        )),
    }
}

/// Replaces `file` whole, never leaving it half written: a running Agent may read or run
/// it meanwhile. `mode` applies on Unix.
fn write_file(file: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    #[cfg(not(unix))]
    let _ = mode;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let temporary = file.with_file_name(format!(".{name}.meerkat-new"));
    let written = (|| {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        // Private while being written, whatever it becomes.
        #[cfg(unix)]
        options.mode(0o600);
        let mut out = options.open(&temporary)?;
        out.write_all(data)?;
        // On disk before it takes the file's name, so a crash leaves the old or the new.
        out.sync_all()?;
        #[cfg(unix)]
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&temporary, file)
    })();
    written.map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("Cannot write {}: {e}", file.display())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// Installs the plugin; Codex's hooks are trusted then too (the user's click on
    /// Install and trust).
    Install,
    /// Trusts the installed Codex plugin's hooks; Claude has no such step.
    Trust,
    Remove,
    TestForwarder,
    RepairForwarder,
    Check,
    /// Brings an outdated Claude plugin up to this Meerkat's, as Install does. Queued by
    /// the check that found it, not by the user.
    Update,
}

/// One run of the CLI, for a background thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationJob {
    pub agent: Agent,
    pub task: Task,
    pub runtime: PathBuf,
    pub user_dir: PathBuf,
    pub codex_home: PathBuf,
    pub antigravity_hooks: Option<PathBuf>,
}
impl IntegrationJob {
    /// The result as the input that reports it: the status afterwards, and why the
    /// change failed if it did.
    pub(crate) fn run(&self, run: &dyn Run) -> Input {
        if matches!(self.task, Task::TestForwarder | Task::RepairForwarder) {
            let result = if self.task == Task::RepairForwarder {
                refresh_forwarder(&self.user_dir)
            } else {
                diagnostics::probe(&self.user_dir)
            };
            return Input::ForwarderDone(self.agent, result.err());
        }
        if self.agent == Agent::Antigravity {
            let Some(path) = self.antigravity_hooks.as_deref() else {
                let e = "Cannot locate Antigravity hooks.json".to_owned();
                return Input::IntegrationDone(
                    self.agent,
                    self.task,
                    Status::Unavailable(e.clone()),
                    Some(e),
                );
            };
            let result = match self.task {
                Task::Install | Task::Remove => {
                    configure_antigravity(&self.user_dir, path, self.task == Task::Install)
                }
                Task::Check => Ok(()),
                _ => Err("Unsupported Antigravity action".into()),
            };
            return Input::IntegrationDone(
                self.agent,
                self.task,
                diagnostics::antigravity_status(&self.user_dir, path),
                result.err(),
            );
        }
        let trust = || match self.agent {
            Agent::Codex => trust_codex(&self.codex_home.join("config.toml")),
            Agent::Claude | Agent::Antigravity => Ok(()),
        };
        let changed = match self.task {
            Task::Install | Task::Update => {
                install(self.agent, &self.runtime, &self.user_dir, run).and_then(|()| trust())
            }
            Task::Trust => trust(),
            Task::Remove => uninstall(self.agent, &self.runtime, &self.codex_home, run),
            Task::Check => Ok(()),
            Task::TestForwarder | Task::RepairForwarder => unreachable!(),
        };
        // A change that failed half way may have left the plugin in or out, so the
        // status is read either way.
        let status = status(self.agent, &self.runtime, &self.codex_home, run);
        // A newer Meerkat brings its forwarder along without asking: the hooks' command,
        // and so their trust, stays the same.
        let changed = match (self.task, &status) {
            (Task::Check, Status::Installed { .. }) if uses_forwarder(self.agent) => {
                changed.and(refresh_forwarder(&self.user_dir))
            }
            _ => changed,
        };
        Input::IntegrationDone(self.agent, self.task, status, changed.err())
    }
}

/// Puts this Meerkat's forwarder where the plugins run it, unless it is already there.
fn refresh_forwarder(user_dir: &Path) -> Result<(), String> {
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let path = forwarder(user_dir);
    let shipped = shipped_forwarder()?;
    if std::fs::read(&path).is_ok_and(|on_disk| on_disk == shipped) {
        return Ok(());
    }
    write_file(&path, &shipped, 0o755)
}

/// Whether `agent`'s plugin reports through the forwarder: Codex's hooks everywhere, and
/// on Windows Claude's too, whose `$.http.fetch` cannot reach a named pipe.
fn uses_forwarder(agent: Agent) -> bool {
    agent != Agent::Claude || cfg!(windows)
}

fn forwarder(user_dir: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "meerkat-hook.exe"
    } else {
        "meerkat-hook"
    };
    user_dir.join("bin").join(name)
}

#[cfg(not(windows))]
fn shipped_forwarder() -> Result<Vec<u8>, String> {
    Ok(FORWARDER.as_bytes().to_vec())
}

/// `meerkat-hook.exe`, which Cargo builds beside Meerkat and the installer puts there.
/// Not verified on Windows yet.
#[cfg(windows)]
fn shipped_forwarder() -> Result<Vec<u8>, String> {
    let source = forwarder_source()?;
    std::fs::read(&source).map_err(|e| {
        let hint = if cfg!(debug_assertions) && e.kind() == std::io::ErrorKind::NotFound {
            " Run cargo build-host in the workspace."
        } else {
            ""
        };
        format!("Cannot read {}: {e}{hint}", source.display())
    })
}

#[cfg(all(windows, not(test)))]
fn forwarder_source() -> Result<PathBuf, String> {
    let meerkat = std::env::current_exe().map_err(|e| format!("Cannot locate Meerkat: {e}"))?;
    Ok(meerkat.with_file_name("meerkat-hook.exe"))
}

/// No forwarder is built beside the tests: they install a stand-in.
#[cfg(all(windows, test))]
fn forwarder_source() -> Result<PathBuf, String> {
    static STAND_IN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    Ok(STAND_IN
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap().keep();
            let path = dir.join("meerkat-hook.exe");
            std::fs::write(&path, b"MZ stand-in forwarder").unwrap();
            path
        })
        .clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Records every command and answers from `replies`, in order; extra calls get `Ok("")`.
    struct Fake {
        calls: RefCell<Vec<Vec<String>>>,
        replies: RefCell<Vec<Result<String, String>>>,
    }
    impl Fake {
        fn new(replies: Vec<Result<String, String>>) -> Self {
            Self {
                calls: RefCell::default(),
                replies: RefCell::new(replies.into_iter().rev().collect()),
            }
        }
        fn calls(&self) -> Vec<String> {
            self.calls.borrow().iter().map(|c| c.join(" ")).collect()
        }
    }
    impl Run for Fake {
        fn run(&self, program: &Path, args: &[&str]) -> Result<String, String> {
            let mut call = vec![program.to_string_lossy().into_owned()];
            call.extend(args.iter().map(|a| a.to_string()));
            self.calls.borrow_mut().push(call);
            self.replies.borrow_mut().pop().unwrap_or(Ok(String::new()))
        }
    }

    const CLAUDE: &str = "/opt/claude";

    #[test]
    fn claude_install_writes_marketplace_and_runs_commands_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![Ok("[]".into()), Ok(String::new()), Ok("[]".into())]);
        install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap();
        let root = dir.path().join("integrations").join("claude");
        let market: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(".claude-plugin/marketplace.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(market["name"], "meerkat");
        assert_eq!(market["plugins"][0]["name"], "meerkat-link");
        let plugin: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("meerkat-link/.claude-plugin/plugin.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(plugin["version"], CLAUDE_VERSION);
        assert_eq!(
            std::fs::read_to_string(root.join("meerkat-link/hooks/hooks.json"))
                .unwrap()
                .trim(),
            r#"{ "modules": ["./register.ts"] }"#
        );
        let register =
            std::fs::read_to_string(root.join("meerkat-link/hooks/register.ts")).unwrap();
        assert!(register.contains("/v1/claude"));
        #[cfg(target_os = "linux")]
        assert!(register.contains(&serde_json::to_string(dir.path()).unwrap()));
        assert_eq!(
            fake.calls(),
            [
                format!("{CLAUDE} plugin marketplace list --json"),
                format!("{CLAUDE} plugin marketplace add {}", root.display()),
                format!("{CLAUDE} plugin list --json"),
                format!("{CLAUDE} plugin install meerkat-link@meerkat"),
            ]
        );
    }

    const REGISTERED: &str =
        r#"[{"name":"other","source":"github"},{"name":"meerkat","source":"directory"}]"#;
    fn plugin(enabled: bool) -> String {
        format!(r#"[{{"id":"meerkat-link@meerkat","enabled":{enabled}}}]"#)
    }

    #[test]
    fn claude_install_resumes_after_a_partial_install() {
        let dir = tempfile::tempdir().unwrap();
        // The marketplace is there from an attempt that failed at the plugin.
        let fake = Fake::new(vec![Ok(REGISTERED.into()), Ok("[]".into())]);
        install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap();
        assert_eq!(
            fake.calls(),
            [
                format!("{CLAUDE} plugin marketplace list --json"),
                format!("{CLAUDE} plugin list --json"),
                format!("{CLAUDE} plugin install meerkat-link@meerkat"),
            ]
        );
    }

    #[test]
    fn claude_install_enables_a_disabled_plugin_and_leaves_an_enabled_one() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![Ok(REGISTERED.into()), Ok(plugin(false))]);
        install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap();
        assert_eq!(
            fake.calls()[2..],
            [format!("{CLAUDE} plugin enable meerkat-link@meerkat")]
        );
        let fake = Fake::new(vec![Ok(REGISTERED.into()), Ok(plugin(true))]);
        install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap();
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn claude_install_updates_an_older_observer_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![
            Ok(REGISTERED.into()),
            Ok(r#"[{"id":"meerkat-link@meerkat","enabled":true,"version":"0.0.9"}]"#.into()),
        ]);
        install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap();
        assert_eq!(
            &fake.calls()[2..],
            &[
                format!("{CLAUDE} plugin marketplace update meerkat"),
                format!("{CLAUDE} plugin update meerkat-link@meerkat"),
            ]
        );
        for version in [CLAUDE_VERSION, "99.0.0"] {
            let fake = Fake::new(vec![
                Ok(REGISTERED.into()),
                Ok(format!(
                    r#"[{{"id":"meerkat-link@meerkat","enabled":true,"version":"{version}"}}]"#
                )),
            ]);
            install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap();
            assert_eq!(fake.calls().len(), 2, "{version} is left as it is");
        }
    }

    #[test]
    fn claude_version_is_the_shipped_one() {
        let plugin: serde_json::Value = serde_json::from_str(CLAUDE_FILES[1].1).unwrap();
        assert_eq!(plugin["version"], CLAUDE_VERSION);
        assert!(older("0.0.9") && older("0.0") && older("dev"));
        assert!(!older(CLAUDE_VERSION) && !older("0.1.1") && !older("0.7.0"));
    }

    #[test]
    fn claude_install_refuses_unreadable_lists() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![Ok("not json".into())]);
        assert!(install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).is_err());
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn claude_install_stops_at_the_first_failing_command() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![Ok("[]".into()), Err("marketplace is invalid".into())]);
        let error = install(Agent::Claude, Path::new(CLAUDE), dir.path(), &fake).unwrap_err();
        assert_eq!(error, "marketplace is invalid");
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn claude_uninstall_runs_both_commands() {
        let fake = Fake::new(vec![]);
        uninstall(Agent::Claude, Path::new(CLAUDE), Path::new("/codex"), &fake).unwrap();
        assert_eq!(
            fake.calls(),
            [
                format!("{CLAUDE} plugin uninstall meerkat-link@meerkat"),
                format!("{CLAUDE} plugin marketplace remove meerkat"),
            ]
        );
    }

    #[test]
    fn claude_status_reads_plugin_list() {
        let status_of = |reply: Result<String, String>| {
            let fake = Fake::new(vec![reply]);
            let status = status(Agent::Claude, Path::new(CLAUDE), Path::new("/codex"), &fake);
            assert_eq!(fake.calls(), [format!("{CLAUDE} plugin list --json")]);
            status
        };
        let list = |enabled: bool, version: &str| {
            format!(
                r#"[{{"id":"other@market","version":"0.1.0","enabled":true}},
                    {{"id":"meerkat-link@meerkat","version":"{version}","enabled":{enabled}}}]"#
            )
        };
        let installed = Status::Installed { trusted: None };
        assert_eq!(status_of(Ok(list(true, CLAUDE_VERSION))), installed);
        assert_eq!(status_of(Ok(list(true, "99.0.0"))), installed, "newer");
        assert_eq!(status_of(Ok(plugin(true))), installed, "no version");
        assert_eq!(status_of(Ok(list(true, "0.0.9"))), Status::Outdated);
        assert_eq!(status_of(Ok(list(false, "0.0.9"))), Status::Disabled);
        assert_eq!(
            status_of(Ok(r#"[{"id":"other@market","enabled":true}]"#.into())),
            Status::Missing
        );
        assert_eq!(status_of(Ok("[]".into())), Status::Missing);
        assert!(matches!(
            status_of(Ok("not json".into())),
            Status::Unavailable(_)
        ));
        assert_eq!(
            status_of(Err("claude: command not found".into())),
            Status::Unavailable("claude: command not found".into())
        );
    }

    const CODEX: &str = "/opt/codex";
    /// Shapes as `codex plugin marketplace list --json` / `plugin list --json` (0.163) print them.
    const CODEX_NO_MARKETS: &str = r#"{"marketplaces":[]}"#;
    const CODEX_MARKETS: &str = r#"{"marketplaces":[
        {"name":"openai-bundled","root":"/b","marketplaceSource":{"sourceType":"local","source":"/b"}},
        {"name":"meerkat","root":"/u/integrations/codex",
         "marketplaceSource":{"sourceType":"local","source":"/u/integrations/codex"}}]}"#;
    const CODEX_NO_PLUGINS: &str = r#"{"installed":[],"available":[]}"#;
    fn codex_plugin(enabled: bool) -> String {
        format!(
            r#"{{"installed":[
                {{"pluginId":"pdf@openai-primary-runtime","installed":true,"enabled":true}},
                {{"pluginId":"meerkat-link@meerkat","name":"meerkat-link","marketplaceName":"meerkat",
                  "version":"0.1.0","installed":true,"enabled":{enabled}}}],"available":[]}}"#
        )
    }

    /// The trust Codex records for the plugin's hook of `event`, as its review writes it.
    fn trust(event: &str) -> String {
        format!(
            "\n[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:{event}:0:0\"]\n\
             trusted_hash = \"sha256:{event}\"\n"
        )
    }
    const EVENTS: [&str; 10] = [
        "pre_tool_use",
        "permission_request",
        "post_tool_use",
        "session_start",
        "session_end",
        "user_prompt_submit",
        "subagent_start",
        "subagent_stop",
        "stop",
        "interrupt",
    ];
    /// `config.toml` laid out as Codex left it after trusting the plugin's hooks and then
    /// removing the plugin and the marketplace (which keep the trust): the empty
    /// `[hooks.state]` parent, a hook of the user's own, ours, and a later table.
    fn trusted_config() -> String {
        let ours: String = EVENTS.iter().map(|event| trust(event)).collect();
        format!(
            "model = \"gpt-5\"\n\n[hooks.state]\n\n\
             [hooks.state.\"/Users/me/project/.codex/hooks.json:post_tool_use:0:0\"]\n\
             trusted_hash = \"sha256:c43b\"\n{ours}\n[tui]\nalternate_screen = \"never\"\n"
        )
    }
    const UNTRUSTED_CONFIG: &str = "model = \"gpt-5\"\n\n\
        [hooks.state.\"/Users/me/project/.codex/hooks.json:post_tool_use:0:0\"]\n\
        trusted_hash = \"sha256:c43b\"\n\n[tui]\nalternate_screen = \"never\"\n";

    /// Codex 0.163.0 trust vectors plus independently computed subagent hashes for Trust
    /// all (the user's config.toml, 2026-10-18), in the order it wrote them.
    #[cfg(not(target_os = "linux"))]
    const CODEX_VECTORS: [(&str, &str); 10] = [
        (
            "pre_tool_use",
            "451bee016f319038e2a33f3490f15adf0917242860dd9e0064a9e3b55172f4c2",
        ),
        (
            "permission_request",
            "abf3cb07984fe7899e9a49e6d6bf61dd1a559977927f22120107ebd5073fbf02",
        ),
        (
            "post_tool_use",
            "57a6fe9376e309ccd6bbec1cffa379b1009692f569c7959b79beddf4e7dc8e49",
        ),
        (
            "session_start",
            "ab84acb08576562e402cd9d6caab75d8c28dd9cc450e97fbac343e3eca51e39e",
        ),
        (
            "session_end",
            "d757787398f66080fa50ca9344c37bb5c4a62bd16a5b2bcdd37cb0163c053013",
        ),
        (
            "user_prompt_submit",
            "f0f0874a800453186526e9482fafa693a022386e1954a596fafcdf26d08051bb",
        ),
        (
            "subagent_start",
            "f971bfabd92d59dabed1562173a0a7730de16da6f069869bfc211c02ef27dc7b",
        ),
        (
            "subagent_stop",
            "0fb468d1bdcb8d7c07ead0dc764651f8eed4a77c3d9ac4c7e951a743c655c075",
        ),
        (
            "stop",
            "f68a2df5f4a8dd2aa23e86297656e68bd37a6443be5a8044e93ff9a549ce6227",
        ),
        (
            "interrupt",
            "8b71c54ad88af07e2c673ae5a5136e1b33234d2051ae08d733a74d2a208ce45c",
        ),
    ];
    // Independently hashed Linux commands with XDG_CONFIG_HOME fallback.
    #[cfg(target_os = "linux")]
    const CODEX_VECTORS: [(&str, &str); 10] = [
        (
            "pre_tool_use",
            "ce840668f62cb22d8aaadb2629ce7c124a89ee0126df26b648586407271eb4a6",
        ),
        (
            "permission_request",
            "84db60885cc63277764ba3375bbff151595487404165c36eda26c6119c8f0a4b",
        ),
        (
            "post_tool_use",
            "6bfe5969feec300b923c6311f7bd462a3049af91629ab30c1d7e3175e89b7b4c",
        ),
        (
            "session_start",
            "4c284f89048f8645f78893f961a244a8c67cebd55dd488579ca5f7d240966191",
        ),
        (
            "session_end",
            "dbe9e65018d0c99a482c5eb50cd39f8b4dae2856ae47b680ca8bdd43c7625e3f",
        ),
        (
            "user_prompt_submit",
            "15ff602342acc2cd77eaf421e60a0998d6012cb2c91cc5a0bc65746619bac27a",
        ),
        (
            "subagent_start",
            "0036f8fb6a029130fa6fe02c8eb93af97a2f95a51565582067ca39ad1879c196",
        ),
        (
            "subagent_stop",
            "2ef9c707f6e2267dbd5c251d865b94f782dec000c3577ddd073677bb2bc8e980",
        ),
        (
            "stop",
            "1ff1531244b8e632fc0df789a1a6dd830dba1f42c161c3dcf82fc3e1466b332e",
        ),
        (
            "interrupt",
            "1409b97838869d5612b650dcc814947713b97a6d671b1f86eaa7432ef1e83f1f",
        ),
    ];

    fn reported(action: Input) -> (Agent, Task, Status, Option<String>) {
        let Input::IntegrationDone(agent, task, status, error) = action else {
            panic!("not a report: {action:?}");
        };
        (agent, task, status, error)
    }

    /// One trust table as Codex writes it.
    fn codex_wrote(event: &str, hash: &str) -> String {
        format!(
            "\n[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:{event}:0:0\"]\n\
             trusted_hash = \"sha256:{hash}\"\n"
        )
    }

    /// The user's own settings, then all the plugin's hooks trusted as Codex would.
    fn codex_trusted_config() -> String {
        let ours: String = CODEX_VECTORS
            .iter()
            .map(|(event, hash)| codex_wrote(event, hash))
            .collect();
        format!("{UNTRUSTED_CONFIG}{ours}")
    }

    /// What trusting appends to a file that ends a line (or is empty): each table after
    /// one blank line, none before the first of an empty file.
    fn appended(after: &str) -> String {
        let tables: String = CODEX_VECTORS
            .iter()
            .map(|(event, hash)| codex_wrote(event, hash))
            .collect();
        if after.is_empty() {
            tables[1..].to_string()
        } else {
            format!("{after}{tables}")
        }
    }

    #[test]
    fn sha256_matches_known_digests() {
        let hex =
            |bytes: &[u8]| -> String { sha256(bytes).iter().map(|b| format!("{b:02x}")).collect() };
        for (input, digest) in [
            (
                b"".to_vec(),
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc".to_vec(),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec(),
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                vec![b'a'; 55],
                "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
            ),
            (
                vec![b'a'; 64],
                "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
            ),
            (
                "好".repeat(100).into_bytes(),
                "9188100497c6d7a5340ea701a92772e271c9b81794a33c76a4213101fc5f2ed3",
            ),
        ] {
            assert_eq!(hex(&input), digest, "{} bytes", input.len());
        }
    }

    #[test]
    fn codex_trust_hashes_are_what_codex_wrote() {
        let expected: Vec<(String, String)> = CODEX_VECTORS
            .iter()
            .map(|(event, hash)| {
                (
                    format!("meerkat-link@meerkat:hooks/hooks.json:{event}:0:0"),
                    format!("sha256:{hash}"),
                )
            })
            .collect();
        assert_eq!(codex_trust(), expected);
        // The hash covers what Codex reads of a handler; only these fields are modelled.
        let hooks: serde_json::Value = serde_json::from_str(codex_hooks()).unwrap();
        for groups in hooks["hooks"].as_object().unwrap().values() {
            for group in groups.as_array().unwrap() {
                assert!(group.get("matcher").is_none());
                for handler in group["hooks"].as_array().unwrap() {
                    let mut keys: Vec<&str> = handler
                        .as_object()
                        .unwrap()
                        .keys()
                        .map(String::as_str)
                        .collect();
                    keys.sort_unstable();
                    assert_eq!(keys, ["command", "commandWindows", "timeout", "type"]);
                }
            }
        }
    }

    #[test]
    fn codex_on_windows_trusts_the_command_it_runs_there() {
        let (unix, windows) = (codex_trust_for(false), codex_trust_for(true));
        let keys = |trust: &[(String, String)]| -> Vec<String> {
            trust.iter().map(|(key, _)| key.clone()).collect()
        };
        assert_eq!(keys(&unix), keys(&windows));
        let hooks: serde_json::Value = serde_json::from_str(codex_hooks()).unwrap();
        let handler = &hooks["hooks"]["Stop"][0]["hooks"][0];
        // Codex's normalized identity, `commandWindows` read in place of `command`.
        let identity = serde_json::json!({"event_name": "stop", "hooks": [{
            "async": false, "command": handler["commandWindows"], "timeout": 3, "type": "command",
        }]});
        let hex: String = sha256(&serde_json::to_vec(&identity).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let stop = windows
            .iter()
            .find(|(key, _)| key.contains(":stop:"))
            .unwrap();
        assert_eq!(stop.1, format!("sha256:{hex}"));
        for ((_, unix), (_, windows)) in unix.iter().zip(&windows) {
            assert_ne!(unix, windows);
        }
    }

    #[cfg(unix)]
    #[test]
    fn codex_trust_creates_a_missing_config() {
        let dir = tempfile::tempdir().unwrap();
        for config in [
            dir.path().join("config.toml"),
            dir.path().join("new-home/config.toml"),
        ] {
            trust_codex(&config).unwrap();
            let text = std::fs::read_to_string(&config).unwrap();
            assert_eq!(text, appended(""));
            assert_eq!(mode(&config), 0o600);
            assert_eq!(codex_trust_state(&text), Some(true));
        }
        // An empty file gets the same.
        let empty = dir.path().join("empty.toml");
        std::fs::write(&empty, "").unwrap();
        trust_codex(&empty).unwrap();
        assert_eq!(std::fs::read_to_string(&empty).unwrap(), appended(""));
        // Never a path relative to wherever Meerkat runs.
        assert!(trust_codex(Path::new("config.toml")).is_err());
    }

    #[test]
    fn codex_trust_appends_after_everything_else() {
        let add = |config: &str| trusted(config, &codex_trust()).unwrap().unwrap();
        // The user's own trust and settings stay byte for byte.
        assert_eq!(add(UNTRUSTED_CONFIG), appended(UNTRUSTED_CONFIG));
        // A file that does not end a line gets its end first.
        assert_eq!(add("a = 1"), appended("a = 1\n"));
        // CRLF: what is added ends its lines the same way.
        let crlf = UNTRUSTED_CONFIG.replace('\n', "\r\n");
        assert_eq!(add(&crlf), appended(UNTRUSTED_CONFIG).replace('\n', "\r\n"));
        // Done once, nothing is left to change.
        assert_eq!(trusted(&add(UNTRUSTED_CONFIG), &codex_trust()), Ok(None));
        assert_eq!(trusted(&codex_trusted_config(), &codex_trust()), Ok(None));
    }

    #[test]
    fn codex_trust_never_overwrites_a_recorded_hash() {
        // Codex's own layout with hashes Meerkat does not compute (another Codex, or an
        // older hooks.json); one hook turned off in `/hooks`, one turned off before it was
        // ever trusted, which is all that gets a hash.
        let recorded = trusted_config()
            .replace(
                "stop:0:0\"]\ntrusted_hash",
                "stop:0:0\"]\nenabled = false\ntrusted_hash",
            )
            .replace(
                "interrupt:0:0\"]\ntrusted_hash = \"sha256:interrupt\"\n",
                "interrupt:0:0\"]\nenabled = false\n",
            );
        assert_eq!(codex_trust_state(&recorded), Some(false));
        let interrupt = CODEX_VECTORS[9].1;
        let expected = recorded.replace(
            "interrupt:0:0\"]\nenabled = false\n",
            &format!("interrupt:0:0\"]\ntrusted_hash = \"sha256:{interrupt}\"\nenabled = false\n"),
        );
        let done = trusted(&recorded, &codex_trust()).unwrap().unwrap();
        assert_eq!(done, expected);
        // Every hook has a hash now, not all of them this Meerkat's: it cannot tell.
        assert_eq!(codex_trust_state(&done), None);
        assert_eq!(trusted(&done, &codex_trust()), Ok(None));
        // CRLF lines keep their ends.
        let crlf = recorded.replace('\n', "\r\n");
        assert_eq!(
            trusted(&crlf, &codex_trust()).unwrap().unwrap(),
            expected.replace('\n', "\r\n")
        );
        // A table of ours missing among recorded ones is added; the others stay.
        let without_stop = recorded.replace(
            "\n[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\"]\n\
             enabled = false\ntrusted_hash = \"sha256:stop\"\n",
            "",
        );
        let done = trusted(&without_stop, &codex_trust()).unwrap().unwrap();
        let stop = CODEX_VECTORS[8].1;
        assert!(done.contains(&format!("sha256:{interrupt}")));
        assert!(done.ends_with(&format!(
            "\n\n[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\"]\n\
             trusted_hash = \"sha256:{stop}\"\n"
        )));
        assert!(done.contains("trusted_hash = \"sha256:pre_tool_use\""));
    }

    #[test]
    fn codex_trust_counts_a_hash_that_is_no_string_as_recorded() {
        // Trusting never writes over it, so it must not be offered as waiting for trust.
        let recorded =
            trusted_config().replace("trusted_hash = \"sha256:stop\"", "trusted_hash = 42");
        assert_eq!(trusted(&recorded, &codex_trust()), Ok(None));
        assert_eq!(codex_trust_state(&recorded), None);
    }

    #[test]
    fn codex_trust_refuses_entries_holding_more_than_trust() {
        let stop = "[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\"]";
        let odd = codex_trusted_config()
            .replace(&format!("{stop}\n"), &format!("{stop}\nnote = \"mine\"\n"));
        assert_eq!(trusted(&odd, &codex_trust()), Err(vec![stop.to_string()]));
        // The same entry in another form: a table added beside it would define it twice.
        let inline = "[hooks.state]\n\
            \"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\" = { trusted_hash = \"sha256:x\" }\n";
        assert!(trusted(inline, &codex_trust()).is_err());

        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, &odd).unwrap();
        let error = trust_codex(&config).unwrap_err();
        assert!(error.contains(stop), "{error}");
        assert_eq!(std::fs::read_to_string(&config).unwrap(), odd);
    }

    #[cfg(unix)]
    #[test]
    fn codex_trust_writes_through_a_symlinked_config() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        let codex_home = dir.path().join("codex");
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::create_dir_all(&codex_home).unwrap();
        let real = dotfiles.join("codex-config.toml");
        std::fs::write(&real, UNTRUSTED_CONFIG).unwrap();
        let link = codex_home.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        trust_codex(&link).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            appended(UNTRUSTED_CONFIG)
        );
        assert_eq!(mode(&real), 0o600);
        // A link to nothing is not replaced by a file.
        let dangling = codex_home.join("broken.toml");
        std::os::unix::fs::symlink(dotfiles.join("gone.toml"), &dangling).unwrap();
        assert!(trust_codex(&dangling).is_err());
        assert!(std::fs::symlink_metadata(&dangling).unwrap().is_symlink());
    }

    #[test]
    fn codex_install_trusts_and_trust_writes_the_entries() {
        let user_dir = tempfile::tempdir().unwrap();
        let codex_home = tempfile::tempdir().unwrap();
        let config = codex_home.path().join("config.toml");
        let job = |task| IntegrationJob {
            agent: Agent::Codex,
            task,
            runtime: CODEX.into(),
            user_dir: user_dir.path().into(),
            antigravity_hooks: None,
            codex_home: codex_home.path().into(),
        };
        let trusted = Status::Installed {
            trusted: Some(true),
        };
        let waiting = Status::Installed {
            trusted: Some(false),
        };
        // Install, then trust, then the status read afterwards.
        let fake = Fake::new(vec![
            Ok(CODEX_NO_MARKETS.into()),
            Ok(String::new()),
            Ok(CODEX_NO_PLUGINS.into()),
            Ok(String::new()),
            Ok(codex_plugin(true)),
        ]);
        assert_eq!(
            reported(job(Task::Install).run(&fake)),
            (Agent::Codex, Task::Install, trusted.clone(), None)
        );
        assert_eq!(fake.calls().len(), 5);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), appended(""));

        // Trust alone fills what is missing: no command but the status.
        let partial: String = CODEX_VECTORS[..9]
            .iter()
            .map(|(event, hash)| codex_wrote(event, hash))
            .collect();
        std::fs::write(&config, format!("{UNTRUSTED_CONFIG}{partial}")).unwrap();
        let fake = Fake::new(vec![Ok(codex_plugin(true))]);
        assert_eq!(
            reported(job(Task::Trust).run(&fake)),
            (Agent::Codex, Task::Trust, trusted.clone(), None)
        );
        assert_eq!(fake.calls(), [format!("{CODEX} plugin list --json")]);
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            codex_trusted_config()
        );
        // Hashes recorded by someone else are left alone, and the status cannot tell.
        std::fs::write(&config, trusted_config()).unwrap();
        let fake = Fake::new(vec![Ok(codex_plugin(true))]);
        assert_eq!(
            reported(job(Task::Trust).run(&fake)),
            (
                Agent::Codex,
                Task::Trust,
                Status::Installed { trusted: None },
                None
            )
        );
        assert_eq!(std::fs::read_to_string(&config).unwrap(), trusted_config());

        // Trusting refused: installed, waiting, and why.
        let stop = "[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\"]";
        let odd = UNTRUSTED_CONFIG.to_string() + stop + "\nnote = \"mine\"\n";
        std::fs::write(&config, &odd).unwrap();
        let fake = Fake::new(vec![
            Ok(CODEX_MARKETS.into()),
            Ok(codex_plugin(true)),
            Ok(codex_plugin(true)),
        ]);
        let (_, _, status, error) = reported(job(Task::Install).run(&fake));
        assert_eq!(status, waiting);
        let error = error.expect("trust failure reported");
        assert!(error.contains(stop), "{error}");
        assert_eq!(std::fs::read_to_string(&config).unwrap(), odd);

        // An install that fails trusts nothing.
        std::fs::remove_file(&config).unwrap();
        let fake = Fake::new(vec![
            Err("no marketplace".into()),
            Ok(CODEX_NO_PLUGINS.into()),
        ]);
        assert_eq!(
            reported(job(Task::Install).run(&fake)),
            (
                Agent::Codex,
                Task::Install,
                Status::Missing,
                Some("no marketplace".into())
            )
        );
        assert!(!config.exists());
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn codex_install_and_uninstall_run_commands_and_clean_trust() {
        let user_dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![
            Ok(CODEX_NO_MARKETS.into()),
            Ok(String::new()),
            Ok(CODEX_NO_PLUGINS.into()),
        ]);
        install(Agent::Codex, Path::new(CODEX), user_dir.path(), &fake).unwrap();

        let hook = forwarder(user_dir.path());
        #[cfg(not(windows))]
        assert_eq!(
            std::fs::read_to_string(&hook).unwrap(),
            std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../integrations/meerkat-hook"
            ))
            .unwrap()
        );
        assert_eq!(std::fs::read(&hook).unwrap(), shipped_forwarder().unwrap());
        #[cfg(unix)]
        assert_eq!(mode(&hook), 0o755);
        let root = user_dir.path().join("integrations").join("codex");
        let json = |path: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap()
        };
        let market = json(".agents/plugins/marketplace.json");
        assert_eq!(market["name"], "meerkat");
        assert_eq!(market["plugins"][0]["name"], "meerkat-link");
        assert_eq!(market["plugins"][0]["source"]["path"], "./meerkat-link");
        assert_eq!(
            json("meerkat-link/.codex-plugin/plugin.json")["name"],
            "meerkat-link"
        );
        let hooks = json("meerkat-link/hooks/hooks.json");
        let hooks = hooks["hooks"].as_object().unwrap();
        let mut events: Vec<&str> = hooks.keys().map(String::as_str).collect();
        events.sort_unstable();
        assert_eq!(
            events,
            [
                "Interrupt",
                "PermissionRequest",
                "PostToolUse",
                "PreToolUse",
                "SessionEnd",
                "SessionStart",
                "Stop",
                "SubagentStart",
                "SubagentStop",
                "UserPromptSubmit"
            ]
        );
        // Codex trusts each hook by the hash of its definition, of the command it runs on
        // its platform. Codex CLI 0.179 on Windows runs this through PowerShell.
        let handler = serde_json::json!({
            "type": "command",
            "command": "f=\"$HOME/Library/Application Support/Meerkat/bin/meerkat-hook\"; \
                        [ -x \"$f\" ] && exec \"$f\"; cat >/dev/null; exit 0",
            "commandWindows": "$f=\"$env:APPDATA\\Meerkat\\bin\\meerkat-hook.exe\"; if (Test-Path -LiteralPath $f) { & $f codex } else { [Console]::In.ReadToEnd() | Out-Null }; exit 0",
            "timeout": 3
        });
        #[cfg(target_os = "linux")]
        let handler = {
            let mut handler = handler;
            handler["command"] = r#"f="${XDG_CONFIG_HOME:-$HOME/.config}/Meerkat/bin/meerkat-hook"; [ -x "$f" ] && exec "$f"; cat >/dev/null; exit 0"#.into();
            handler
        };
        for groups in hooks.values() {
            assert_eq!(groups, &serde_json::json!([{ "hooks": [handler] }]));
        }
        assert_eq!(
            fake.calls(),
            [
                format!("{CODEX} plugin marketplace list --json"),
                format!("{CODEX} plugin marketplace add {}", root.display()),
                format!("{CODEX} plugin list --json"),
                format!("{CODEX} plugin add meerkat-link@meerkat"),
            ]
        );

        let codex_home = tempfile::tempdir().unwrap();
        let config = codex_home.path().join("config.toml");
        std::fs::write(&config, trusted_config()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let fake = Fake::new(vec![Ok(String::new()), Ok(CODEX_MARKETS.into())]);
        uninstall(Agent::Codex, Path::new(CODEX), codex_home.path(), &fake).unwrap();
        assert_eq!(
            fake.calls(),
            [
                format!("{CODEX} plugin remove meerkat-link@meerkat"),
                format!("{CODEX} plugin marketplace list --json"),
                format!("{CODEX} plugin marketplace remove meerkat"),
            ]
        );
        assert_eq!(std::fs::read_to_string(&config).unwrap(), UNTRUSTED_CONFIG);
        #[cfg(unix)]
        assert_eq!(mode(&config), 0o600);
    }

    #[test]
    fn codex_install_and_uninstall_resume_after_a_partial_attempt() {
        let user_dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![Ok(CODEX_MARKETS.into()), Ok(codex_plugin(true))]);
        install(Agent::Codex, Path::new(CODEX), user_dir.path(), &fake).unwrap();
        assert_eq!(fake.calls().len(), 2, "nothing left to do");
        // `plugin add` turns a disabled plugin back on.
        let fake = Fake::new(vec![Ok(CODEX_MARKETS.into()), Ok(codex_plugin(false))]);
        install(Agent::Codex, Path::new(CODEX), user_dir.path(), &fake).unwrap();
        assert_eq!(
            fake.calls()[2..],
            [format!("{CODEX} plugin add meerkat-link@meerkat")]
        );
        let fake = Fake::new(vec![Ok("[]".into())]);
        assert!(install(Agent::Codex, Path::new(CODEX), user_dir.path(), &fake).is_err());

        // The marketplace and the trust are already gone: removing again changes nothing.
        let codex_home = tempfile::tempdir().unwrap();
        let config = codex_home.path().join("config.toml");
        std::fs::write(&config, UNTRUSTED_CONFIG).unwrap();
        let fake = Fake::new(vec![Ok(String::new()), Ok(CODEX_NO_MARKETS.into())]);
        uninstall(Agent::Codex, Path::new(CODEX), codex_home.path(), &fake).unwrap();
        assert_eq!(fake.calls().len(), 2);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), UNTRUSTED_CONFIG);
        // Without a config.toml there is no trust to clean.
        let empty = tempfile::tempdir().unwrap();
        let fake = Fake::new(vec![Ok(String::new()), Ok(CODEX_NO_MARKETS.into())]);
        uninstall(Agent::Codex, Path::new(CODEX), empty.path(), &fake).unwrap();
        assert!(!empty.path().join("config.toml").exists());
    }

    #[test]
    fn codex_trust_cleanup_drops_an_emptied_parent_table() {
        let codex_home = tempfile::tempdir().unwrap();
        let config = codex_home.path().join("config.toml");
        // What a config.toml that only Meerkat's install touched looks like afterwards.
        let ours: String = EVENTS.iter().map(|event| trust(event)).collect();
        std::fs::write(&config, format!("\n[hooks.state]\n{ours}")).unwrap();
        let fake = Fake::new(vec![Ok(String::new()), Ok(CODEX_NO_MARKETS.into())]);
        uninstall(Agent::Codex, Path::new(CODEX), codex_home.path(), &fake).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "\n");
    }

    #[test]
    fn codex_trust_cleanup_keeps_everything_else() {
        let clean = |config: &str| untrusted(config).unwrap();
        let ours: String = EVENTS.iter().map(|event| trust(event)).collect();
        // A comment above a table belongs to that table; Codex adds trust in mid-file.
        let commented = format!(
            "model = \"gpt-5\"\n\n[hooks.state]\n{ours}\n# Projects\n\
             [projects.\"/p\"]\ntrust_level = \"trusted\"\n"
        );
        assert_eq!(
            clean(&commented).as_deref(),
            Some("model = \"gpt-5\"\n\n# Projects\n[projects.\"/p\"]\ntrust_level = \"trusted\"\n")
        );
        // TOML allows an indented header.
        let indented =
            format!("a = 1\n[hooks.state]\n{ours}  [mcp_servers.x]\n  command = \"y\"\n");
        assert_eq!(
            clean(&indented).as_deref(),
            Some("a = 1\n  [mcp_servers.x]\n  command = \"y\"\n")
        );
        // Blank lines inside a multi-line string are the user's text.
        let instructions = "developer_instructions = \"\"\"\nOne.\n\n\n\nTwo.\n\"\"\"\n";
        let multiline = format!("{instructions}\n[hooks.state]\n{ours}");
        assert_eq!(clean(&multiline).as_deref(), Some(instructions));
        let crlf = format!("a = 1\n\n[hooks.state]\n{ours}\n[tui]\nx = 1\n").replace('\n', "\r\n");
        assert_eq!(
            clean(&crlf).as_deref(),
            Some("a = 1\r\n\r\n[tui]\r\nx = 1\r\n")
        );
        // Ours last, with a hook turned off, and nothing after: the file still ends a line.
        let stop = "[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\"]";
        let last = format!("a = 1\n{stop}\nenabled = false\ntrusted_hash = \"sha256:x\"\n");
        assert_eq!(clean(&last).as_deref(), Some("a = 1\n"));
        // A comment in our table stays, and the keys after it still go: none is left
        // behind under the table above.
        let inner = format!("a = 1\n{stop}\n# trusted\ntrusted_hash = \"sha256:x\"\n\n[tui]\n");
        assert_eq!(clean(&inner).as_deref(), Some("a = 1\n# trusted\n[tui]\n"));
        assert_eq!(clean(UNTRUSTED_CONFIG), None);
    }

    #[test]
    fn codex_trust_cleanup_refuses_tables_holding_more_than_trust() {
        // Removing only the trust would leave such a key under the table above, maybe once
        // per hook: a duplicate key Codex cannot load.
        let stop = "[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:stop:0:0\"]";
        let odd = format!("{stop}\ntrusted_hash = \"sha256:x\"\n# note\nb = [\n  1,\n]\n");
        assert_eq!(untrusted(&odd), Err(vec![stop.to_string()]));
        let ours: String = EVENTS.iter().map(|event| trust(event)).collect();
        let extra = format!("{UNTRUSTED_CONFIG}{ours}")
            .replace("sha256:stop\"\n", "sha256:stop\"\nnote = \"x\"\n")
            .replace(
                "sha256:interrupt\"\n",
                "sha256:interrupt\"\n\nnote = \"x\"\n",
            );
        let interrupt = "[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:interrupt:0:0\"]";
        assert_eq!(
            untrusted(&extra),
            Err(vec![stop.to_string(), interrupt.to_string()])
        );

        // The uninstall says which table to remove by hand and leaves the file as it was.
        let codex_home = tempfile::tempdir().unwrap();
        let config = codex_home.path().join("config.toml");
        std::fs::write(&config, &extra).unwrap();
        let fake = Fake::new(vec![Ok(String::new()), Ok(CODEX_NO_MARKETS.into())]);
        let error = uninstall(Agent::Codex, Path::new(CODEX), codex_home.path(), &fake)
            .expect_err("cleanup refused");
        assert!(
            error.contains(stop) && error.contains(interrupt) && error.contains("by hand"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&config).unwrap(), extra);
    }

    #[cfg(unix)]
    #[test]
    fn codex_trust_cleanup_writes_through_a_symlinked_config() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        let codex_home = dir.path().join("codex");
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::create_dir_all(&codex_home).unwrap();
        let real = dotfiles.join("codex-config.toml");
        std::fs::write(&real, trusted_config()).unwrap();
        let link = codex_home.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let fake = Fake::new(vec![Ok(String::new()), Ok(CODEX_NO_MARKETS.into())]);
        uninstall(Agent::Codex, Path::new(CODEX), &codex_home, &fake).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), UNTRUSTED_CONFIG);
        let names = |dir: &Path| -> Vec<String> {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(names(&dotfiles), ["codex-config.toml"]);
        assert_eq!(names(&codex_home), ["config.toml"]);
    }

    #[test]
    fn codex_check_replaces_an_outdated_forwarder() {
        let user_dir = tempfile::tempdir().unwrap();
        let hook = forwarder(user_dir.path());
        let check = |agent, runtime: &str, reply: String| {
            let fake = Fake::new(vec![Ok(reply)]);
            let job = IntegrationJob {
                agent,
                task: Task::Check,
                runtime: runtime.into(),
                user_dir: user_dir.path().into(),
                antigravity_hooks: None,
                codex_home: user_dir.path().into(),
            };
            let done = job.run(&fake);
            assert_eq!(fake.calls().len(), 1, "no command beyond the status");
            done
        };
        assert!(matches!(
            check(Agent::Codex, CODEX, CODEX_NO_PLUGINS.into()),
            Input::IntegrationDone(_, _, Status::Missing, None)
        ));
        assert!(!hook.exists(), "not installed: nothing to keep current");
        assert!(matches!(
            check(Agent::Claude, CLAUDE, plugin(true)),
            Input::IntegrationDone(_, _, Status::Installed { .. }, None)
        ));
        assert_eq!(
            hook.exists(),
            cfg!(windows),
            "Claude's runs one on Windows alone"
        );

        for before in [None, Some("#!/bin/sh\n# an older Meerkat\nexit 0\n")] {
            if let Some(text) = before {
                std::fs::write(&hook, text).unwrap();
            }
            assert!(matches!(
                check(Agent::Codex, CODEX, codex_plugin(true)),
                Input::IntegrationDone(_, _, Status::Installed { .. }, None)
            ));
            assert_eq!(std::fs::read(&hook).unwrap(), shipped_forwarder().unwrap());
            #[cfg(unix)]
            assert_eq!(mode(&hook), 0o755);
        }
    }

    #[test]
    fn codex_status_reports_waiting_for_trust() {
        let codex_home = tempfile::tempdir().unwrap();
        let config = codex_home.path().join("config.toml");
        let status_of = |reply: Result<String, String>| {
            let fake = Fake::new(vec![reply]);
            let status = status(Agent::Codex, Path::new(CODEX), codex_home.path(), &fake);
            assert_eq!(fake.calls(), [format!("{CODEX} plugin list --json")]);
            status
        };
        let waiting = Status::Installed {
            trusted: Some(false),
        };
        // No config.toml yet.
        assert_eq!(status_of(Ok(codex_plugin(true))), waiting);
        std::fs::write(&config, UNTRUSTED_CONFIG).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), waiting);
        // Trusted in part: a hook added later, or one trusted on its own.
        let some: String = EVENTS[..9].iter().map(|event| trust(event)).collect();
        std::fs::write(&config, format!("{UNTRUSTED_CONFIG}{some}")).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), waiting);
        // A hook turned off in /hooks has a table but no trusted hash.
        let off = "\n[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:interrupt:0:0\"]\n\
                   enabled = false\n";
        std::fs::write(&config, format!("{UNTRUSTED_CONFIG}{some}{off}")).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), waiting);
        // Every hook has a hash, but not the one this Meerkat computes (a changed hooks.json,
        // or a Codex that hashes otherwise): Meerkat cannot tell whether they run.
        let unknown = Status::Installed { trusted: None };
        std::fs::write(&config, trusted_config()).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), unknown);
        let stale = codex_trusted_config().replace(CODEX_VECTORS[8].1, "0000");
        std::fs::write(&config, &stale).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), unknown);
        std::fs::write(&config, codex_trusted_config()).unwrap();
        let trusted = Status::Installed {
            trusted: Some(true),
        };
        assert_eq!(status_of(Ok(codex_plugin(true))), trusted);
        // One hook left out, with or without the others' hashes matching: waiting.
        let partial: String = CODEX_VECTORS[..9]
            .iter()
            .map(|(event, hash)| codex_wrote(event, hash))
            .collect();
        std::fs::write(&config, format!("{UNTRUSTED_CONFIG}{partial}")).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), waiting);
        let interrupt = "\n[hooks.state.\"meerkat-link@meerkat:hooks/hooks.json:interrupt:0:0\"]\n\
                         trusted_hash = \"sha256:0000\"\n";
        let other = format!("{UNTRUSTED_CONFIG}{partial}").replace(CODEX_VECTORS[0].1, "0000");
        std::fs::write(&config, &other).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), waiting);
        std::fs::write(&config, format!("{other}{interrupt}")).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), unknown);
        // A hook turned off keeps counting by its hash alone, as Codex's `/hooks` leaves
        // `enabled = false` beside the trust.
        let off = codex_trusted_config()
            .replace("interrupt:0:0\"]\n", "interrupt:0:0\"]\nenabled = false\n");
        std::fs::write(&config, off).unwrap();
        assert_eq!(status_of(Ok(codex_plugin(true))), trusted);

        assert_eq!(status_of(Ok(codex_plugin(false))), Status::Disabled);
        assert_eq!(status_of(Ok(CODEX_NO_PLUGINS.into())), Status::Missing);
        assert!(matches!(status_of(Ok("[]".into())), Status::Unavailable(_)));
        assert_eq!(
            status_of(Err("codex: not logged in".into())),
            Status::Unavailable("codex: not logged in".into())
        );
    }

    #[test]
    fn a_job_reports_the_status_after_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let job = |task| IntegrationJob {
            agent: Agent::Claude,
            task,
            runtime: CLAUDE.into(),
            user_dir: dir.path().into(),
            antigravity_hooks: None,
            codex_home: dir.path().into(),
        };
        let fake = Fake::new(vec![
            Ok("[]".into()),
            Ok(String::new()),
            Ok("[]".into()),
            Ok(String::new()),
            Ok(plugin(true)),
        ]);
        let Input::IntegrationDone(Agent::Claude, Task::Install, status, None) =
            job(Task::Install).run(&fake)
        else {
            panic!("install not reported");
        };
        assert_eq!(status, Status::Installed { trusted: None });
        assert_eq!(fake.calls().len(), 5);

        // The marketplace removal fails after the plugin is gone: the row must not go on
        // saying Installed, so the failure carries the status read afterwards.
        let fake = Fake::new(vec![Ok(String::new()), Err("boom".into()), Ok("[]".into())]);
        let Input::IntegrationDone(_, Task::Remove, status, Some(error)) =
            job(Task::Remove).run(&fake)
        else {
            panic!("failure not reported");
        };
        assert_eq!((status, error.as_str()), (Status::Missing, "boom"));

        // A failed install may have left the plugin there.
        let fake = Fake::new(vec![
            Ok(REGISTERED.into()),
            Ok("[]".into()),
            Err("denied".into()),
            Ok(plugin(true)),
        ]);
        let Input::IntegrationDone(_, Task::Install, status, Some(_)) =
            job(Task::Install).run(&fake)
        else {
            panic!("failure not reported");
        };
        assert_eq!(status, Status::Installed { trusted: None });

        // An update runs the install, which finds the plugin there and only updates it.
        let observer = r#"[{"id":"meerkat-link@meerkat","enabled":true,"version":"0.0.9"}]"#;
        let fake = Fake::new(vec![
            Ok(REGISTERED.into()),
            Ok(observer.into()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(plugin(true)),
        ]);
        assert!(matches!(
            job(Task::Update).run(&fake),
            Input::IntegrationDone(_, Task::Update, Status::Installed { .. }, None)
        ));
        assert_eq!(
            fake.calls()[2..4],
            [
                format!("{CLAUDE} plugin marketplace update meerkat"),
                format!("{CLAUDE} plugin update meerkat-link@meerkat"),
            ]
        );

        // A status check that cannot read the list is a status, not a failure.
        let fake = Fake::new(vec![Err("no cli".into())]);
        assert!(matches!(
            job(Task::Check).run(&fake),
            Input::IntegrationDone(_, Task::Check, Status::Unavailable(_), None)
        ));
    }
}
