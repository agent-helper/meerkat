pub mod project_workspaces;

use meerkat_presentation::language::{Language, Locale};
use meerkat_protocol::view::SessionSourceFilter;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DesktopAnimation {
    #[default]
    Meerkat,
    Otter,
    Custom,
}
impl DesktopAnimation {
    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Meerkat => locale.text("Meerkat — sentry", "狐獴 — 哨兵"),
            Self::Otter => locale.text("Sea otter — shell smash", "海獭 — 敲贝壳"),
            Self::Custom => locale.text("Custom", "自定义"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Idle,
    Working,
    Error,
}
impl Status {
    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Idle => locale.text("Idle", "空闲"),
            Self::Working => locale.text("Working", "工作中"),
            Self::Error => locale.text("Error", "错误"),
        }
    }
}

/// One presentation preference for both messages and their input surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputStyle {
    Chat,
    #[default]
    Command,
}

impl InputStyle {
    pub fn is_chat(self) -> bool {
        self == Self::Chat
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionFoldStrategy {
    Active1Day,
    Active3Days,
    Active7Days,
    #[default]
    Recent5,
    Recent10,
    Recent20,
}

/// Window colour scheme; `System` follows the OS appearance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}
impl Appearance {
    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::System => locale.text("Follow system", "跟随系统"),
            Self::Light => locale.text("Light", "浅色"),
            Self::Dark => locale.text("Dark", "深色"),
        }
    }
}

/// Stable built-in theme IDs. Missing selections use the default of their group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemePreferences {
    pub light: Option<String>,
    pub dark: Option<String>,
}

/// Whether Meerkat offers to install an Agent's reporting plugin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Prompt {
    #[default]
    Ask,
    Never,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationPrompts {
    pub claude: Prompt,
    pub codex: Prompt,
}

/// A remote Host this desktop paired with: where it is and what it knows this device by.
/// No secret: the device's private key is in the Keychain, never in this file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteHostConfig {
    /// The Host's persistent ID, as its authenticated handshake reported it.
    pub host_id: String,
    /// What the Host calls its computer: when it paired, then as each connection says.
    pub name: String,
    /// The name given to the Host here, shown instead of `name`; this desktop's alone,
    /// never sent to the Host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// The ID the Host gave this device.
    pub device_id: String,
    /// Disconnected here by the user: not connected (at startup either) until connected
    /// again; the pairing and the device key stay.
    #[serde(default)]
    pub disconnected: bool,
    /// Validated signed peer binding and public route hints; never contains a secret.
    pub peer: meerkat_client::pairing_link::PeerHostRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<meerkat_connectivity::managed::ControlConfig>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub managed_route_revision: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Which external sessions this desktop includes across every connected Host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalSessions {
    pub show: bool,
    pub claude: ExternalSessionSources,
    pub codex: ExternalSessionSources,
    pub antigravity: ExternalSessionSources,
}

impl Default for ExternalSessions {
    fn default() -> Self {
        Self {
            show: true,
            claude: ExternalSessionSources::default(),
            codex: ExternalSessionSources::default(),
            antigravity: ExternalSessionSources::default(),
        }
    }
}

impl ExternalSessions {
    pub fn source_filter(self) -> SessionSourceFilter {
        SessionSourceFilter {
            hide_claude_official: !(self.show && self.claude.official),
            hide_claude_third_party: !(self.show && self.claude.third_party),
            hide_codex_official: !(self.show && self.codex.official),
            hide_codex_third_party: !(self.show && self.codex.third_party),
            hide_antigravity_official: !(self.show && self.antigravity.official),
            hide_antigravity_third_party: !(self.show && self.antigravity.third_party),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalSessionSources {
    pub official: bool,
    pub third_party: bool,
}

impl Default for ExternalSessionSources {
    fn default() -> Self {
        Self {
            official: true,
            third_party: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBuddy {
    pub id: String,
    pub name: String,
    pub approval_sound: bool,
    pub completion_sound: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSizes {
    pub interface: u8,
    pub content: u8,
    pub code: u8,
}

impl Default for FontSizes {
    fn default() -> Self {
        Self {
            interface: 13,
            content: 14,
            code: 12,
        }
    }
}

impl FontSizes {
    pub const RANGE: std::ops::RangeInclusive<u8> = 10..=24;

    pub fn is_valid(self) -> bool {
        [self.interface, self.content, self.code]
            .into_iter()
            .all(|size| Self::RANGE.contains(&size))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language: Language,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buddy_devices: Vec<SavedBuddy>,
    pub appearance: Appearance,
    pub themes: ThemePreferences,
    pub font_sizes: FontSizes,
    pub input_style: InputStyle,
    pub show_desktop: bool,
    pub animate_desktop: bool,
    pub desktop_animation: DesktopAnimation,
    pub custom_sprite_playback: crate::custom_sprite::Playback,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_sprite_id: Option<String>,
    pub fps: u32,
    pub position: [f32; 2],
    pub status: Status,
    pub desktop_position: Option<crate::positions::WindowPosition>,
    pub settings_position: Option<crate::positions::WindowPosition>,
    /// Main window inner size in logical points; `None` opens it at the default size.
    pub main_window_size: Option<[f32; 2]>,
    pub main_window_maximized: bool,
    pub main_window_position: Option<crate::positions::WindowPosition>,
    pub integration_prompts: IntegrationPrompts,
    /// What the side panel's Open button opens files with, as last chosen from its menu: an
    /// opener's key, which a version that does not know it ignores.
    pub open_with: Option<String>,
    /// Whether this machine's Host service is used (installed and started when needed);
    /// off: only remote Hosts, and the desktop's client to it disconnects (the service runs
    /// on).
    pub use_local_host: bool,
    /// Whether starting the desktop also starts this machine's installed Host service when
    /// it is stopped. Off: it is only connected to when it already runs.
    pub launch_local_host: bool,
    /// Whether quitting the desktop also stops this machine's Host service. Off: quitting
    /// only disconnects and the service runs on.
    pub stop_local_host_on_quit: bool,
    /// Bundled Host executable hashes whose update notice has actually been shown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub host_update_notices_seen: Vec<String>,
    /// This desktop has successfully connected to a prepared local Host.
    pub local_host_prepared: bool,
    /// Whether the main window shows the sidebar: the history of conversations by Host and
    /// project. Off by default: tabs fill the window, and the search center finds sessions.
    pub show_history: bool,
    /// Whether the sidebar shows workspaces instead of Host projects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sidebar_workspaces: bool,
    /// Last selected workspace ID in the sidebar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_workspace: Option<u64>,
    pub session_fold_strategy: SessionFoldStrategy,
    /// Restore the previous conversation tabs and pane layout at startup.
    pub restore_sessions: bool,
    pub external_sessions: ExternalSessions,
    /// Versioned desktop workspace; interpreted by State, never sent to a Host.
    pub workspace: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "project_workspaces::Catalog::is_default")]
    pub project_workspaces: project_workspaces::Catalog,
    /// Whether a session that needs you, finishes or fails sends an OS notification when it
    /// is not on screen.
    pub system_notify: bool,
    /// Whether the notifications for a session waiting on you play the system sound.
    pub notify_sound: bool,
    /// Remote Hosts paired from here, in the order added.
    pub remote_hosts: Vec<RemoteHostConfig>,
    /// The Host Settings' Host pages manage: a remote Host's ID; `None` is this machine's.
    pub settings_host: Option<String>,
    /// Extra desktop preferences are written back as they were.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            language: Default::default(),
            buddy_devices: Vec::new(),
            appearance: Appearance::default(),
            themes: Default::default(),
            font_sizes: Default::default(),
            input_style: InputStyle::default(),
            show_desktop: true,
            animate_desktop: true,
            desktop_animation: DesktopAnimation::default(),
            custom_sprite_playback: Default::default(),
            custom_sprite_id: None,
            fps: 30,
            position: [100., 200.],
            status: Status::Idle,
            desktop_position: None,
            settings_position: None,
            main_window_size: None,
            main_window_maximized: false,
            main_window_position: None,
            integration_prompts: IntegrationPrompts::default(),
            open_with: None,
            use_local_host: true,
            launch_local_host: true,
            stop_local_host_on_quit: false,
            host_update_notices_seen: Vec::new(),
            local_host_prepared: false,
            show_history: false,
            sidebar_workspaces: false,
            sidebar_workspace: None,
            restore_sessions: true,
            session_fold_strategy: SessionFoldStrategy::default(),
            external_sessions: ExternalSessions::default(),
            workspace: None,
            project_workspaces: Default::default(),
            system_notify: true,
            notify_sound: false,
            remote_hosts: Vec::new(),
            settings_host: None,
            rest: Default::default(),
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if !self.font_sizes.is_valid() {
            return Err("Font sizes must be between 10 and 24 px".into());
        }
        if !(1..=30).contains(&self.fps) {
            return Err("FPS must be between 1 and 30".into());
        }
        if self.position.iter().any(|x| !x.is_finite()) {
            return Err("Window position must be finite".into());
        }
        for placement in [
            &self.desktop_position,
            &self.settings_position,
            &self.main_window_position,
        ]
        .into_iter()
        .flatten()
        {
            if placement.offset.iter().any(|x| !x.is_finite()) {
                return Err("Window position must be finite".into());
            }
        }
        if self
            .main_window_size
            .is_some_and(|size| size.iter().any(|x| !x.is_finite() || *x <= 0.))
        {
            return Err("Window size must be positive".into());
        }
        if self.rest.contains_key("version") || self.rest.contains_key("connectivity_schema") {
            return Err("Unsupported settings schema".into());
        }
        self.project_workspaces
            .validate()
            .map_err(|problem| problem.text(Locale::English).to_owned())?;
        let mut ids = std::collections::HashSet::new();
        for host in &self.remote_hosts {
            if !ids.insert(&host.host_id) {
                return Err(format!("Remote Host {} is listed twice", host.host_id));
            }
            if meerkat_protocol::view::HostId::new(host.host_id.clone()).is_err()
                || host.device_id.is_empty()
            {
                return Err("A remote Host is missing its identity".into());
            }
            if host.peer.binding().host_id != host.host_id {
                return Err("Remote Host ID differs from its peer binding".into());
            }
            let candidates = host.peer.candidates();
            if candidates.addresses.is_empty() && candidates.relay_urls.is_empty() {
                return Err("Remote peer Host has no route".into());
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match read_settings(path).map_err(|e| format!("Cannot read settings: {e}"))? {
            Some(bytes) => Self::decode(&bytes),
            None => Ok(Self::default()),
        }
    }

    fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
            return Err("Settings must be a JSON object".into());
        }
        let config: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("Invalid settings: {e}"))?;
        config.validate()?;
        Ok(config)
    }

    fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let value =
            serde_json::to_value(self).map_err(|e| format!("Cannot encode settings: {e}"))?;
        let mut bytes = serde_json::to_vec_pretty(&value)
            .map_err(|e| format!("Cannot encode settings: {e}"))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let bytes = self.encode()?;
        fs::create_dir_all(parent_dir(path))
            .map_err(|e| format!("Cannot create settings directory: {e}"))?;
        let _lock = lock_settings(path).map_err(|e| format!("Cannot lock settings: {e}"))?;
        if let Some(previous) =
            read_settings(path).map_err(|e| format!("Cannot read settings: {e}"))?
        {
            Self::decode(&previous)?;
            if previous == bytes {
                return Ok(());
            }
        }
        publish_settings(path, &bytes).map_err(|e| format!("Cannot replace settings: {e}"))
    }

    pub fn reset_to_defaults(path: &Path) -> Result<Self, String> {
        let _lock = lock_settings(path).map_err(|e| format!("Cannot lock settings: {e}"))?;
        let config = Self::default();
        let bytes = config.encode()?;
        publish_settings(path, &bytes).map_err(|e| format!("Cannot reset settings: {e}"))?;
        Ok(config)
    }
}

fn related_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn read_settings(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => match fs::symlink_metadata(path) {
            Err(missing) if missing.kind() == ErrorKind::NotFound => Ok(None),
            _ => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// Keep the inode in place so concurrent writers always lock the same file.
fn lock_settings(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(related_path(path, ".write-lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(ErrorKind::WouldBlock.into()),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn replace_settings(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent_dir(path))?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> std::io::Result<()> {
    Ok(())
}

fn publish_settings(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    replace_settings(path, bytes)?;
    if let Err(error) = sync_directory(parent_dir(path)) {
        log::warn!("Settings were replaced, but their directory could not be synced: {error}");
    }
    Ok(())
}

#[cfg(test)]
mod external_sessions_tests {
    use super::*;

    #[test]
    fn default_shows_all_sources_and_legacy_cli_desktop_fields_load_cleanly() {
        let defaults = ExternalSessions::default();
        assert_eq!(defaults.source_filter(), SessionSourceFilter::default());

        let legacy: ExternalSessions = serde_json::from_str(
            r#"{"show":true,"claude":{"cli":false,"desktop":true},"codex":{"cli":true,"desktop":false}}"#,
        )
        .unwrap();
        assert_eq!(legacy.source_filter(), SessionSourceFilter::default());

        let filtered = ExternalSessions {
            show: true,
            claude: ExternalSessionSources {
                official: true,
                third_party: false,
            },
            codex: ExternalSessionSources {
                official: false,
                third_party: true,
            },
            antigravity: ExternalSessionSources {
                official: false,
                third_party: false,
            },
        };
        assert_eq!(
            filtered.source_filter(),
            SessionSourceFilter {
                hide_claude_official: false,
                hide_claude_third_party: true,
                hide_codex_official: true,
                hide_codex_third_party: false,
                hide_antigravity_official: true,
                hide_antigravity_third_party: true,
            }
        );
    }
}
