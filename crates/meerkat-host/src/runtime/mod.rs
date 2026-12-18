//! Discover installed engines; never attach to an existing desktop/terminal session.
pub mod host_tools;
pub mod login_env;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Provider {
    #[default]
    Codex,
    Claude,
    Antigravity,
}
impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
        }
    }
    fn command(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "agy",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimePaths {
    pub codex: Option<PathBuf>,
    pub claude: Option<PathBuf>,
    pub antigravity: Option<PathBuf>,
}
impl RuntimePaths {
    pub fn get(&self, provider: Provider) -> Option<&Path> {
        match provider {
            Provider::Codex => self.codex.as_deref(),
            Provider::Claude => self.claude.as_deref(),
            Provider::Antigravity => self.antigravity.as_deref(),
        }
    }
    pub fn set(&mut self, provider: Provider, path: Option<PathBuf>) {
        *match provider {
            Provider::Codex => &mut self.codex,
            Provider::Claude => &mut self.claude,
            Provider::Antigravity => &mut self.antigravity,
        } = path;
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeSource {
    Custom,
    Cached,
    Path,
    Installed,
    Desktop,
}
#[derive(Clone, Debug)]
pub struct ResolvedRuntime {
    pub provider: Provider,
    pub executable: PathBuf,
    pub source: RuntimeSource,
    /// Version probe only. Adapter handshake must still succeed before use.
    pub version: String,
}
/// The CLIs macOS desktop apps bundle, relative to the folder holding the app.
fn desktop_bundled(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Codex => &[
            "Codex.app/Contents/Resources/codex",
            "Codex.app/Contents/Resources/codex-cli/bin/codex",
            "ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
            "ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
        ],
        Provider::Antigravity => &[],
        Provider::Claude => &[
            "Claude.app/Contents/Resources/claude",
            "Claude.app/Contents/Resources/claude-code/claude",
            "Claude.app/Contents/Resources/claude-code/bin/claude",
        ],
    }
}
/// The `provider` CLI bundled in the desktop app at `app`, wherever the app is, e.g.
/// when the app itself is chosen as the executable.
pub fn bundled_executable(provider: Provider, app: &Path) -> Option<PathBuf> {
    let (root, name) = (app.parent()?, app.file_name()?);
    desktop_bundled(provider)
        .iter()
        .filter(|relative| Path::new(relative).starts_with(name))
        .map(|relative| root.join(relative))
        .find(|path| path.is_file())
}
#[derive(Clone, Debug, Default)]
pub struct SearchPaths {
    pub path: Vec<PathBuf>,
    pub install_dirs: Vec<PathBuf>,
    pub desktop_candidates: Vec<(Provider, PathBuf)>,
}
#[cfg(windows)]
mod windows;
impl SearchPaths {
    pub fn system() -> Self {
        let mut paths = Self {
            path: login_env::var_os("PATH")
                .map(|p| {
                    std::env::split_paths(&p)
                        .filter(|p| p.is_absolute())
                        .collect()
                })
                .unwrap_or_default(),
            ..Self::default()
        };
        let home = dirs::home_dir();
        if cfg!(unix) {
            paths
                .install_dirs
                .extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
            if let Some(home) = &home {
                paths.install_dirs.extend(
                    [".local/bin", ".npm-global/bin", ".npm/bin", ".volta/bin"]
                        .map(|p| home.join(p)),
                );
                if let Some(prefix) = login_env::var_os("NPM_CONFIG_PREFIX")
                    .or_else(|| login_env::var_os("npm_config_prefix"))
                {
                    paths.install_dirs.push(PathBuf::from(prefix).join("bin"));
                }
            }
        }
        if cfg!(target_os = "linux") {
            // Homebrew on Linux: its default prefix, else the user's own.
            paths
                .install_dirs
                .push("/home/linuxbrew/.linuxbrew/bin".into());
            if let Some(home) = &home {
                paths.install_dirs.push(home.join(".linuxbrew/bin"));
            }
        }
        if cfg!(target_os = "macos") {
            let mut apps = vec![PathBuf::from("/Applications")];
            if let Some(home) = &home {
                apps.push(home.join("Applications"));
            }
            for root in apps {
                for provider in [Provider::Codex, Provider::Claude] {
                    let bundled = desktop_bundled(provider).iter();
                    paths
                        .desktop_candidates
                        .extend(bundled.map(|relative| (provider, root.join(relative))));
                }
            }
            // Claude Desktop can install its engine outside the app bundle.
            if let Some(home) = &home {
                let root = home.join("Library/Application Support/Claude/claude-code");
                paths.desktop_candidates.extend(
                    claude_desktop_engines(&root)
                        .into_iter()
                        .map(|engine| (Provider::Claude, engine)),
                );
            }
        }
        if cfg!(windows) {
            for key in ["LOCALAPPDATA", "APPDATA"] {
                if let Some(root) = login_env::var_os(key) {
                    paths.install_dirs.push(PathBuf::from(root).join("npm"));
                }
            }
            if let Some(home) = home {
                paths.install_dirs.push(home.join(".local/bin"));
            }
        }
        #[cfg(windows)]
        windows::extend(&mut paths);
        paths
    }
}
/// The engines Claude Desktop keeps under `root`, newest version first: each version
/// folder holds `claude`, or a hash folder with `claude.app` in it.
fn claude_desktop_engines(root: &Path) -> Vec<PathBuf> {
    let folders = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect()
            })
            .unwrap_or_default()
    };
    // By number, so that 2.1.308 is newer than 2.1.99.
    let number = |version: &Path| -> Vec<u64> {
        let name = version.file_name().unwrap_or_default().to_string_lossy();
        name.split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    let mut versions = folders(root);
    versions.sort_by_key(|version| std::cmp::Reverse(number(version)));
    let mut engines = Vec::new();
    for version in versions.into_iter().take(32) {
        engines.push(version.join("claude"));
        let mut builds = folders(&version);
        builds.sort_by_key(|build| {
            std::cmp::Reverse(build.metadata().and_then(|m| m.modified()).ok())
        });
        engines.extend(
            builds
                .into_iter()
                .map(|build| build.join("claude.app/Contents/MacOS/claude")),
        );
    }
    engines.retain(|engine| engine.is_file());
    engines
}
#[derive(Clone, Debug)]
pub struct RuntimeResolver {
    paths: SearchPaths,
    timeout: Duration,
}
impl Default for RuntimeResolver {
    fn default() -> Self {
        Self::new(SearchPaths::system(), Duration::from_secs(3))
    }
}
impl RuntimeResolver {
    pub fn new(paths: SearchPaths, timeout: Duration) -> Self {
        Self { paths, timeout }
    }
    pub async fn resolve(
        &self,
        provider: Provider,
        custom: Option<&Path>,
    ) -> Result<ResolvedRuntime, String> {
        self.resolve_cached(provider, custom, None).await
    }
    /// `custom` when set, and only it: its errors never fall back. Otherwise the first of
    /// these that runs: a standalone CLI, on PATH as a terminal finds it, then in the
    /// usual install folders; `cached`, the one found last, if it is a standalone CLI no
    /// longer in those folders; a CLI that a desktop app bundles.
    pub async fn resolve_cached(
        &self,
        provider: Provider,
        custom: Option<&Path>,
        cached: Option<&Path>,
    ) -> Result<ResolvedRuntime, String> {
        if let Some(path) = custom {
            return self
                .probe(provider, path.to_path_buf(), RuntimeSource::Custom)
                .await;
        }
        let filename = if cfg!(windows) {
            format!("{}.exe", provider.command())
        } else {
            provider.command().to_owned()
        };
        let mut candidates = Vec::new();
        for (directories, source) in [
            (&self.paths.path, RuntimeSource::Path),
            (&self.paths.install_dirs, RuntimeSource::Installed),
        ] {
            candidates.extend(directories.iter().map(|d| (d.join(&filename), source)));
        }
        let desktop: Vec<_> = self
            .paths
            .desktop_candidates
            .iter()
            .filter(|(p, _)| *p == provider)
            .map(|(_, p)| (p.clone(), RuntimeSource::Desktop))
            .collect();
        // A cached app engine waits its turn among the apps.
        if let Some(cached) = cached.filter(|cached| !desktop.iter().any(|(p, _)| p == cached)) {
            candidates.push((cached.to_path_buf(), RuntimeSource::Cached));
        }
        candidates.extend(desktop);
        let mut failures = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (path, source) in candidates {
            if !path.is_file() || !seen.insert(path.clone()) {
                continue;
            }
            match self.probe(provider, path, source).await {
                Ok(runtime) => return Ok(runtime),
                Err(error) => failures.push(error),
            }
        }
        Err(format!(
            "{} runtime unavailable. Install its CLI or set a custom executable path. {}",
            provider.label(),
            failures.join("; ")
        ))
    }
    async fn probe(
        &self,
        provider: Provider,
        path: PathBuf,
        source: RuntimeSource,
    ) -> Result<ResolvedRuntime, String> {
        let fail = |reason: &str| format!("{}: {reason}", path.display());
        if !path.is_absolute() || !path.is_file() {
            return Err(fail("expected an absolute executable file path"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(&path)
                .map_err(|_| fail("cannot read executable"))?
                .permissions()
                .mode()
                & 0o111
                == 0
            {
                return Err(fail("file is not executable"));
            }
        }
        #[cfg(windows)]
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(fail("only native .exe is supported"));
        }
        let mut command = Command::new(&path);
        command
            .envs(launch_env(&path, provider))
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        let (mut child, _job) = process_guard::Job::spawn(&mut command).map_err(|_| {
            fail("cannot launch owned version probe (check permissions and dependencies)")
        })?;
        #[cfg(not(windows))]
        let mut child = command.spawn().map_err(|_| {
            fail("cannot launch version probe (check permissions and dependencies)")
        })?;
        // Always kill the owned group, including descendants retaining stdout, on timeout/exit.
        let _group = ProbeGroup(child.id());
        let mut stdout = child.stdout.take().expect("piped stdout").take(4097);
        let result = tokio::time::timeout(self.timeout, async {
            let mut bytes = Vec::new();
            stdout
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| fail("cannot read version"))?;
            if bytes.len() > 4096 {
                return Err(fail("version output too large"));
            }
            let status = child
                .wait()
                .await
                .map_err(|_| fail("cannot wait for version probe"))?;
            if !status.success() {
                return Err(fail("version probe failed"));
            }
            let version = String::from_utf8(bytes)
                .map_err(|_| fail("invalid version output"))?
                .trim()
                .to_owned();
            let correct = match provider {
                Provider::Codex => version.starts_with("codex-cli "),
                Provider::Antigravity => {
                    version.split('.').count() == 3
                        && version.split('.').all(|part| {
                            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
                        })
                }
                Provider::Claude => version.contains("Claude Code"),
            };
            if !correct || version.contains(['\n', '\r']) {
                return Err(fail("unexpected provider version output"));
            }
            Ok(ResolvedRuntime {
                provider,
                executable: path.clone(),
                source,
                version,
            })
        })
        .await;
        if !matches!(&result, Ok(Ok(_))) {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        result.map_err(|_| fail("version probe timed out"))?
    }
}
struct ProbeGroup(Option<u32>);
impl Drop for ProbeGroup {
    fn drop(&mut self) {
        let _ = self.0;
        #[cfg(unix)]
        if let Some(id) = self.0 {
            // SAFETY: the child was placed in its own group before exec; no user process is attached.
            unsafe {
                libc::kill(-(id as i32), libc::SIGKILL);
            }
        }
    }
}
impl ResolvedRuntime {
    /// Keep config/workspace selection explicit, including isolated validation directories.
    pub fn codex_options(
        &self,
        cwd: PathBuf,
        config_dir: PathBuf,
    ) -> Result<codex_app_server::CliOptions, String> {
        if self.provider != Provider::Codex {
            return Err("Expected Codex runtime".into());
        }
        Ok(codex_options(self.executable.clone(), cwd, config_dir))
    }
    pub fn claude_options(
        &self,
        cwd: PathBuf,
        config_dir: Option<PathBuf>,
    ) -> Result<claude_code_sdk::CliOptions, String> {
        if self.provider != Provider::Claude {
            return Err("Expected Claude runtime".into());
        }
        Ok(claude_code_sdk::CliOptions {
            executable: self.executable.clone(),
            cwd,
            config_dir,
            env: launch_env(&self.executable, self.provider),
            model: None,
            effort: None,
            resume: None,
            fork_session: false,
            resume_session_at: None,
            permission_mode: None,
            no_session_persistence: false,
            append_system_prompt: None,
            config_scope: claude_code_sdk::ConfigScope::User,
            limits: Default::default(),
        })
    }
}
/// Launch options for a Codex executable resolved earlier, with the same environment as a probe.
pub fn codex_options(
    executable: PathBuf,
    cwd: PathBuf,
    config_dir: PathBuf,
) -> codex_app_server::CliOptions {
    let mut options = codex_app_server::CliOptions::new(executable, cwd, config_dir);
    options.env = launch_env(&options.executable, Provider::Codex);
    options.permission = None;
    options
}
fn launch_env(executable: &Path, provider: Provider) -> BTreeMap<OsString, OsString> {
    // The login-shell environment, minus what the SDK sets itself.
    let reserved: &[&str] = match provider {
        Provider::Codex => &["CODEX_HOME"],
        Provider::Antigravity => &[],
        Provider::Claude => &[
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_SDK_READS_SESSION_STATE",
        ],
    };
    let mut env = (*login_env::current()).clone();
    env.retain(|name, _| {
        !reserved.iter().any(|key| {
            name == std::ffi::OsStr::new(key) || (cfg!(windows) && name.eq_ignore_ascii_case(key))
        })
    });
    let search = SearchPaths::system();
    let mut directories: Vec<_> = executable
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    directories.extend(search.path);
    directories.extend(search.install_dirs);
    if let Ok(path) = std::env::join_paths(directories) {
        #[cfg(windows)]
        env.retain(|key, _| !key.eq_ignore_ascii_case("PATH"));
        env.insert("PATH".into(), path);
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_desktop_engines_list_the_newest_version_first_in_either_layout() {
        let d = tempfile::tempdir().unwrap();
        let engine = |relative: &str| {
            let path = d.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        };
        let old = engine("2.1.99/claude");
        let new = engine("2.1.308/a93ded4b1b47/claude.app/Contents/MacOS/claude");
        // A folder without an engine adds nothing.
        std::fs::create_dir_all(d.path().join("2.1.400/unpacking")).unwrap();
        assert_eq!(claude_desktop_engines(d.path()), [new, old]);
        assert!(claude_desktop_engines(&d.path().join("missing")).is_empty());
    }

    /// Linux has no desktop App bundles to search; Homebrew there lives in its own prefix.
    #[test]
    fn linux_searches_the_homebrew_on_linux_prefix_and_no_app_bundles() {
        let paths = SearchPaths::system();
        let linuxbrew = Path::new("/home/linuxbrew/.linuxbrew/bin");
        assert_eq!(
            paths.install_dirs.iter().any(|dir| dir == linuxbrew),
            cfg!(target_os = "linux")
        );
        if cfg!(target_os = "linux") {
            assert!(paths.desktop_candidates.is_empty());
            let home = dirs::home_dir().unwrap();
            for dir in [".local/bin", ".linuxbrew/bin"] {
                assert!(paths.install_dirs.contains(&home.join(dir)), "{dir}");
            }
        }
    }
}
