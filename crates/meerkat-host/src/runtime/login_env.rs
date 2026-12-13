//! Capture the user's login-shell environment so agents behave as they do in a terminal.
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub type Env = BTreeMap<OsString, OsString>;

/// Claude session markers inherited from a parent Claude process; they disable transcript saving.
pub const SESSION_MARKERS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
];

static INSTALLED: RwLock<Option<Arc<Env>>> = RwLock::new(None);

fn strip_markers(env: &mut Env) {
    env.retain(|key, _| {
        !SESSION_MARKERS.iter().any(|marker| {
            key == OsStr::new(marker) || (cfg!(windows) && key.eq_ignore_ascii_case(marker))
        })
    });
}

#[cfg(unix)]
fn os_string(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec())
}
#[cfg(not(unix))]
fn os_string(bytes: &[u8]) -> OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Take the `KEY=VALUE\0` entries between two `marker\0` tokens; everything outside is rc noise.
pub fn parse(output: &[u8], marker: &str) -> Result<Env, String> {
    let mut token = marker.as_bytes().to_vec();
    token.push(0);
    let start =
        find(output, &token).ok_or("login shell output has no opening marker")? + token.len();
    let length =
        find(&output[start..], &token).ok_or("login shell output has no closing marker")?;
    let mut env = Env::new();
    for entry in output[start..start + length].split(|b| *b == 0) {
        if let Some(eq) = entry.iter().position(|b| *b == b'=')
            && eq > 0
        {
            env.insert(os_string(&entry[..eq]), os_string(&entry[eq + 1..]));
        }
    }
    strip_markers(&mut env);
    Ok(env)
}

fn random_marker() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("MEERKAT_ENV_{}_{nanos:x}", std::process::id())
}

/// Run `shell -l -i -c` and read back its environment, killing the process group on timeout.
pub fn capture(shell: &Path, timeout: Duration) -> Result<Env, String> {
    let marker = random_marker();
    let script = format!("printf '%s\\0' {marker}; /usr/bin/env -0; printf '%s\\0' {marker}");
    let mut command = Command::new(shell);
    command
        .args(["-l", "-i", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A new session, not only a new process group: an interactive shell sharing a
        // controlling terminal meerkat was started from takes that terminal's foreground
        // and is stopped (SIGTTOU) until the timeout. As session leader the shell also
        // leads its own process group, so `kill_group` still reaches what it started.
        // SAFETY: only the async-signal-safe `setsid` runs between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot launch {}: {e}", shell.display()))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&buffer);
    let eof = Arc::new(AtomicBool::new(false));
    let reader_eof = Arc::clone(&eof);
    // Detached on purpose: a daemon that outlives the shell may hold the pipe open forever.
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = stdout.read(&mut chunk) {
            if n == 0 {
                break;
            }
            sink.lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend_from_slice(&chunk[..n]);
        }
        reader_eof.store(true, Ordering::Release);
    });
    let deadline = Instant::now() + timeout;
    // Done once the closing marker arrived, regardless of pipe EOF.
    let mut result = None;
    let mut exited = false;
    loop {
        if result.is_none() {
            let bytes = buffer.lock().unwrap_or_else(|e| e.into_inner()).clone();
            result = parse(&bytes, &marker).ok();
        }
        if !exited {
            match child.try_wait() {
                Ok(Some(_)) => exited = true,
                Ok(None) => {}
                Err(e) => {
                    kill_group(&mut child);
                    return Err(format!("cannot wait for login shell: {e}"));
                }
            }
        }
        if result.is_some() && exited {
            return Ok(result.unwrap_or_default());
        }
        if exited {
            // Shell is gone; give already-written output a last chance, then stop waiting.
            let bytes = buffer.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if eof.load(Ordering::Acquire) || Instant::now() >= deadline {
                return parse(&bytes, &marker);
            }
        } else if Instant::now() >= deadline {
            kill_group(&mut child);
            return result
                .ok_or_else(|| format!("login shell timed out after {}ms", timeout.as_millis()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The shell whose login environment [`capture`] reads: `$SHELL`, which launchd and the
/// systemd user manager both set from the account. Without it, macOS uses zsh; Linux
/// asks the password database, then uses `/bin/sh`.
pub fn login_shell() -> PathBuf {
    let shell = std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .map(PathBuf::from);
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        pick_shell(shell, account_shell)
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        shell.unwrap_or_else(|| "/bin/zsh".into())
    }
}

/// A service account's shell may refuse logins (`nologin`, `false`) yet its profile is
/// worth reading: then, or for a relative path, `/bin/sh` reads it.
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
fn pick_shell(shell: Option<PathBuf>, account: impl FnOnce() -> Option<PathBuf>) -> PathBuf {
    shell
        .or_else(account)
        .filter(|shell| {
            shell.is_absolute()
                && !matches!(
                    shell.file_name().and_then(OsStr::to_str),
                    Some("nologin" | "false")
                )
        })
        .unwrap_or_else(|| "/bin/sh".into())
}

/// This account's shell from the password database.
#[cfg(all(unix, not(target_os = "macos")))]
fn account_shell() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: an all-zero `passwd` (integers and null pointers) is a valid value.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: `entry`, `buffer` (for its stated length) and `found` are valid for writes;
    // getuid has no preconditions.
    let code = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if code != 0 || found.is_null() || entry.pw_shell.is_null() {
        return None;
    }
    // SAFETY: on success `pw_shell` points to a NUL-terminated string inside `buffer`.
    let shell = unsafe { std::ffi::CStr::from_ptr(entry.pw_shell) };
    Some(PathBuf::from(OsStr::from_bytes(shell.to_bytes()))).filter(|s| !s.as_os_str().is_empty())
}

fn kill_group_of(child: &std::process::Child) {
    #[cfg(unix)]
    // SAFETY: the child was started as leader of its own session and process group.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child;
}

fn kill_group(child: &mut std::process::Child) {
    kill_group_of(child);
    let _ = child.kill();
    let _ = child.wait();
}

pub fn install(env: Env) {
    let mut env = env;
    strip_markers(&mut env);
    *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(env));
}

pub fn current() -> Arc<Env> {
    if let Some(env) = INSTALLED.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return env;
    }
    let mut env: Env = std::env::vars_os().collect();
    strip_markers(&mut env);
    Arc::new(env)
}

/// Read a variable from the current environment; an empty value counts as unset.
pub fn var_os(key: &str) -> Option<OsString> {
    current()
        .iter()
        .find(|(name, _)| {
            *name == OsStr::new(key) || (cfg!(windows) && name.eq_ignore_ascii_case(key))
        })
        .map(|(_, value)| value)
        .filter(|v| !v.is_empty())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write_fake_shell(dir: &Path, rc: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-shell");
        let script =
            format!("#!/bin/sh\n{rc}\nfor last in \"$@\"; do :; done\nexec /bin/sh -c \"$last\"\n");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn parse_keeps_only_marked_block_and_drops_session_markers() {
        let out = b"motd noise\nMARK\0PATH=/a:/b\0CLAUDECODE=1\0EMPTY=\0MARK\0prompt% ";
        let env = parse(out, "MARK").unwrap();
        assert_eq!(env.get(OsStr::new("PATH")).unwrap(), "/a:/b");
        assert_eq!(env.get(OsStr::new("EMPTY")).unwrap(), "");
        assert!(!env.contains_key(OsStr::new("CLAUDECODE")));
    }
    #[test]
    fn parse_rejects_output_without_both_markers() {
        assert!(parse(b"MARK\0PATH=/a\0", "MARK").is_err());
    }
    /// Linux: a service account's shell may refuse logins; its profile is still read.
    #[cfg(unix)]
    #[test]
    fn the_login_shell_falls_back_to_the_account_then_sh() {
        let account = || Some(PathBuf::from("/usr/bin/fish"));
        assert_eq!(
            pick_shell(Some("/bin/bash".into()), account),
            PathBuf::from("/bin/bash")
        );
        assert_eq!(pick_shell(None, account), PathBuf::from("/usr/bin/fish"));
        assert_eq!(pick_shell(None, || None), PathBuf::from("/bin/sh"));
        for refused in [
            "/usr/sbin/nologin",
            "/sbin/nologin",
            "/bin/false",
            "/usr/bin/false",
        ] {
            assert_eq!(
                pick_shell(Some(refused.into()), account),
                PathBuf::from("/bin/sh"),
                "{refused}"
            );
        }
        assert_eq!(
            pick_shell(Some("bash".into()), account),
            PathBuf::from("/bin/sh"),
            "a relative SHELL is not run"
        );
    }
    /// The service has no terminal and a minimal environment: the system's own shells
    /// still take `-l -i -c` and report their environment. A clean HOME keeps the user's
    /// rc files out of the test.
    #[cfg(unix)]
    #[test]
    fn capture_works_with_the_systems_shells_and_no_terminal() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        for shell in ["/bin/sh", "/bin/bash"] {
            if !Path::new(shell).is_file() {
                continue;
            }
            let wrapper = dir.path().join("clean-shell");
            std::fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexec /usr/bin/env -i HOME='{}' PATH=/usr/bin:/bin {shell} \"$@\"\n",
                    home.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
            let started = Instant::now();
            let env = capture(&wrapper, Duration::from_secs(5)).unwrap();
            assert_eq!(
                env.get(OsStr::new("HOME")).map(PathBuf::from),
                Some(home.clone()),
                "{shell}"
            );
            assert!(env.contains_key(OsStr::new("PATH")), "{shell}");
            assert!(started.elapsed() < Duration::from_secs(3), "{shell}");
        }
    }
    #[cfg(unix)]
    #[test]
    fn capture_reads_a_login_shell_environment() {
        // fake shell: ignores -l -i, runs the -c script with /bin/sh after exporting a value
        let dir = tempfile::tempdir().unwrap();
        let shell = write_fake_shell(
            dir.path(),
            "export MEERKAT_TEST_VALUE=from-rc; echo rc-noise",
        );
        let env = capture(&shell, Duration::from_secs(5)).unwrap();
        assert_eq!(
            env.get(OsStr::new("MEERKAT_TEST_VALUE")).unwrap(),
            "from-rc"
        );
    }
    #[cfg(unix)]
    #[test]
    fn capture_returns_even_if_a_detached_process_holds_stdout() {
        let dir = tempfile::tempdir().unwrap();
        let shell = write_fake_shell(dir.path(), "perl -MPOSIX -e 'POSIX::setsid(); sleep 30' &");
        let started = Instant::now();
        let env = capture(&shell, Duration::from_secs(5)).unwrap();
        assert!(env.contains_key(OsStr::new("PATH")));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
    #[cfg(unix)]
    #[test]
    fn capture_times_out_and_ignores_rc_noise() {
        let dir = tempfile::tempdir().unwrap();
        let shell = write_fake_shell(dir.path(), "echo waiting; sleep 30");
        let started = Instant::now();
        assert!(capture(&shell, Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
    /// meerkat started from a terminal: an interactive zsh that shares that controlling
    /// terminal takes its foreground and is stopped (SIGTTOU) until the timeout. The test
    /// reruns itself under `script`, which gives the rerun a pseudo-terminal of its own.
    #[cfg(target_os = "macos")]
    #[test]
    fn capture_returns_promptly_under_a_controlling_terminal() {
        const INSIDE: &str = "MEERKAT_TEST_INSIDE_PTY";
        if std::env::var_os(INSIDE).is_some() {
            assert!(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open("/dev/tty")
                    .is_ok(),
                "the rerun has no controlling terminal"
            );
            let dir = tempfile::tempdir().unwrap();
            // A real interactive zsh, without the user's rc files.
            let shell = dir.path().join("zsh-without-rc");
            std::fs::write(&shell, "#!/bin/sh\nexec /bin/zsh -f \"$@\"\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
            let started = Instant::now();
            let env = capture(&shell, Duration::from_secs(5)).unwrap();
            assert!(env.contains_key(OsStr::new("PATH")));
            assert!(started.elapsed() < Duration::from_secs(3));
            return;
        }
        let module = module_path!().split_once("::").unwrap().1;
        let output = Command::new("/usr/bin/script")
            .args(["-q", "/dev/null"])
            .arg(std::env::current_exe().unwrap())
            .args([
                &format!("{module}::capture_returns_promptly_under_a_controlling_terminal"),
                "--exact",
            ])
            .env(INSIDE, "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
    }
}
