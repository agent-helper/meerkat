//! Blocking Git operations on an already authorized workspace. All client file selections are
//! literal, repository-relative paths. Transfer a working-tree snapshot without changing the index.
pub(crate) mod browse;

use crate::runtime::{SearchPaths, login_env};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs,
    io::{Seek, Write},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    runtime::Runtime,
    time::Instant,
};

use meerkat_protocol::view::{
    MAX_WORKSPACE_FILES as MAX_FILES, MAX_WORKSPACE_PATCH_BYTES as LIMIT,
};
const NULL: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
type Result<T> = std::result::Result<T, String>;

#[derive(Debug)]
pub struct Change {
    pub path: String,
    pub status: String,
}
#[derive(Debug)]
pub struct Status {
    pub branch: String,
    pub head: String,
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
    pub remote_url: String,
    pub worktrees: Vec<String>,
    pub changes: Vec<Change>,
}

fn io(error: std::io::Error) -> String {
    error.to_string()
}
fn utf8(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| "Git returned a non-UTF-8 path or ref".into())
}

async fn bounded(stream: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(io)?;
    if bytes.len() > LIMIT {
        return Err("Git output exceeds the 4 MiB limit".into());
    }
    Ok(bytes)
}

struct Git<'a> {
    dir: &'a Path,
    exe: PathBuf,
    search_path: OsString,
    overrides: Vec<String>,
    index: Option<PathBuf>,
    runtime: Runtime,
    deadline: Instant,
}
impl<'a> Git<'a> {
    fn command_context(dir: &'a Path, timeout: Duration) -> Result<Self> {
        let search = SearchPaths::system();
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let exe = search
            .path
            .iter()
            .chain(&search.install_dirs)
            .map(|p| p.join(name))
            .find(|p| p.is_absolute() && p.is_file())
            .ok_or("Git executable unavailable")?;
        Ok(Self {
            dir,
            exe,
            search_path: std::env::join_paths(
                search
                    .path
                    .iter()
                    .chain(&search.install_dirs)
                    .filter(|p| p.is_absolute()),
            )
            .map_err(|e| e.to_string())?,
            overrides: vec![],
            index: None,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(io)?,
            deadline: Instant::now() + timeout,
        })
    }
    fn new(dir: &'a Path) -> Result<Self> {
        let mut git = Self::command_context(dir, Duration::from_secs(9 * 60))?;
        // A checked-out .gitattributes may name any filter installed on the host. Suppress all
        // configured drivers before status, checkout or staging in our private transfer index.
        let keys = git.optional([
            "config",
            "-z",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process|required)$",
        ])?;
        for key in keys.split(|b| *b == 0).filter(|k| !k.is_empty()) {
            let key = utf8(key)?;
            let value = if key.ends_with(".required") {
                "false"
            } else {
                ""
            };
            git.overrides.push(format!("{key}={value}"));
        }
        Ok(git)
    }
    fn repo(dir: &'a Path) -> Result<Self> {
        Self::new(dir)?.at_repo_root()
    }
    // Inspection reads refs/config only and never checks out or stages filtered files.
    fn metadata(dir: &'a Path) -> Result<Self> {
        Self::command_context(dir, Duration::from_secs(5))?.at_repo_root()
    }
    fn at_repo_root(self) -> Result<Self> {
        let root = PathBuf::from(self.line(["rev-parse", "--show-toplevel"])?);
        if root.canonicalize().map_err(io)? != self.dir.canonicalize().map_err(io)? {
            return Err("Choose the root of a Git working tree".into());
        }
        Ok(self)
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .envs(login_env::current().iter().filter(|(key, _)| {
                !key.to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("GIT_")
            }))
            .env("PATH", &self.search_path)
            .env("NoDefaultCurrentDirectoryInExePath", "1")
            .env("GIT_ALLOW_PROTOCOL", "https:ssh")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes -oConnectTimeout=15")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("LC_ALL", "C")
            .arg("--no-pager")
            .arg("-C")
            .arg(self.dir);
        for option in [
            format!("core.hooksPath={NULL}"),
            "core.fsmonitor=false".into(),
            "fetch.writeCommitGraph=false".into(),
            "core.protectNTFS=true".into(),
            "core.protectHFS=true".into(),
            "submodule.recurse=false".into(),
            "fetch.recurseSubmodules=false".into(),
            "push.recurseSubmodules=no".into(),
            "gc.auto=0".into(),
            "maintenance.auto=false".into(),
            "commit.gpgSign=false".into(),
            "push.gpgSign=false".into(),
            "http.lowSpeedLimit=1".into(),
            "http.lowSpeedTime=60".into(),
        ] {
            cmd.arg("-c").arg(option);
        }
        for entry in &self.overrides {
            cmd.arg("-c").arg(entry);
        }
        if let Some(index) = &self.index {
            // Git binary deltas encode their result size inside the compressed stream. Bound
            // allocations even when a packet advertises a small delta for a much larger result.
            cmd.env("GIT_INDEX_FILE", index)
                .env("GIT_ALLOC_LIMIT", "16m");
        }
        cmd
    }
    fn run(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        input: Option<&[u8]>,
        optional: bool,
    ) -> Result<Vec<u8>> {
        let mut cmd = self.command();
        if let Some(input) = input {
            let mut f = tempfile::tempfile().map_err(io)?;
            f.write_all(input).map_err(io)?;
            f.rewind().map_err(io)?;
            cmd.stdin(f);
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.args(args)
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        self.runtime.block_on(async {
            #[cfg(windows)]
            let (mut child, _job) = process_guard::Job::spawn(&mut cmd).map_err(io)?;
            #[cfg(not(windows))]
            let mut child = cmd.spawn().map_err(io)?;
            #[cfg(unix)]
            let group = child.id();
            let stdout = child.stdout.take().expect("piped stdout");
            let stderr = child.stderr.take().expect("piped stderr");
            let read_and_wait = async {
                tokio::try_join!(bounded(stdout), bounded(stderr), async {
                    child.wait().await.map_err(io)
                })
            };
            let result = tokio::time::timeout_at(self.deadline, read_and_wait).await;
            let (stdout, stderr, status) = match result {
                Ok(Ok(done)) => done,
                failed => {
                    #[cfg(unix)]
                    if let Some(pid) = group {
                        // SAFETY: the spawned Git process leads its own process group.
                        unsafe {
                            libc::kill(-(pid as i32), libc::SIGKILL);
                        }
                    }
                    #[cfg(windows)]
                    _job.terminate();
                    let _ = child.kill().await;
                    return Err(match failed {
                        Ok(Err(reason)) => reason,
                        _ => "Git workspace operation timed out".into(),
                    });
                }
            };
            if status.success() {
                return Ok(stdout);
            }
            if optional && status.code() == Some(1) {
                return Ok(vec![]);
            }
            let detail = if stderr.is_empty() { stdout } else { stderr };
            Err(format!(
                "Git {status}: {}",
                String::from_utf8_lossy(&detail[..detail.len().min(2048)]).trim()
            ))
        })
    }
    fn bytes(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Vec<u8>> {
        self.run(args, None, false)
    }
    fn optional(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Vec<u8>> {
        self.run(args, None, true)
    }
    fn line(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<String> {
        Ok(utf8(&self.bytes(args)?)?
            .trim_end_matches(['\r', '\n'])
            .into())
    }
    fn worktrees(&self) -> Result<Vec<String>> {
        self.bytes(["worktree", "list", "--porcelain", "-z"])?
            .split(|b| *b == 0)
            .filter_map(|f| f.strip_prefix(b"worktree "))
            .map(|p| utf8(p).map(str::to_owned))
            .collect()
    }
    fn head(&self) -> Result<String> {
        self.line(["rev-parse", "--verify", "HEAD^{commit}"])
    }
    fn branch(&self) -> Result<String> {
        Ok(
            utf8(&self.optional(["symbolic-ref", "--quiet", "--short", "HEAD"])?)?
                .trim_end()
                .into(),
        )
    }
    fn tracking(&self, branch: &str) -> Result<(String, String)> {
        if branch.is_empty() {
            return Ok((String::new(), String::new()));
        }
        let refs = self.line([
            "for-each-ref",
            "--format=%(upstream:remotename)%09%(upstream:remoteref)",
            "--",
            &format!("refs/heads/{branch}"),
        ])?;
        Ok(refs
            .split_once('\t')
            .map(|(r, b)| (r.to_owned(), b.to_owned()))
            .unwrap_or_default())
    }
    fn check_remote(&self, remote: &str, push: bool) -> Result<()> {
        if !self
            .optional(["config", "--get", &format!("remote.{remote}.vcs")])?
            .is_empty()
        {
            return Err("Custom Git remote helpers are unsupported".into());
        }
        let mut args = vec!["remote", "get-url", "--all"];
        if push {
            args.push("--push");
        }
        args.extend(["--", remote]);
        let urls = self.line(args)?;
        if urls.is_empty() || !urls.lines().all(valid_url) {
            return Err("Workspace network operations require an HTTPS or SSH remote without embedded credentials".into());
        }
        Ok(())
    }
    fn fetch(&self, remote: &str) -> Result<()> {
        self.check_remote(remote, false)?;
        self.bytes([
            "fetch",
            "--no-recurse-submodules",
            "--upload-pack=git-upload-pack",
            "--",
            remote,
        ])?;
        Ok(())
    }
    fn require_clean(&self) -> Result<()> {
        if !self.changes()?.is_empty() {
            return Err("Pull requires a clean working tree, including untracked files".into());
        }
        Ok(())
    }
    fn changes(&self) -> Result<Vec<Change>> {
        let out = self.bytes([
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=all",
        ])?;
        if out.iter().filter(|b| **b == 0).count() > MAX_FILES {
            return Err("Git status exceeds the 4096 file limit".into());
        }
        out.split(|b| *b == 0)
            .filter(|b| !b.is_empty())
            .map(|entry| {
                if entry.len() < 4 || entry[2] != b' ' {
                    return Err("Unexpected Git status record".into());
                }
                let path = utf8(&entry[3..])?;
                if path.chars().any(char::is_control) {
                    return Err("Unsupported control character in workspace path".into());
                }
                Ok(Change {
                    status: utf8(&entry[..2])?.into(),
                    path: path.into(),
                })
            })
            .collect()
    }
}

/// The Host checks both paths against its local trust policy before running a repository action.
pub(crate) fn metadata_dirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let git = Git::metadata(dir)?;
    ["--git-dir", "--git-common-dir"]
        .into_iter()
        .map(|field| {
            let path = git.line(["rev-parse", "--path-format=absolute", field])?;
            Path::new(&path).canonicalize().map_err(io)
        })
        .collect()
}

/// Resolve the requested cwd against the registered repository's linked worktrees.
pub(crate) fn github_checkout(root: &Path, cwd: &Path) -> Result<PathBuf> {
    let cwd = Git::command_context(cwd, Duration::from_secs(5))?;
    let top = PathBuf::from(cwd.line(["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .map_err(io)?;
    let git = Git::metadata(root)?;
    let listed = git
        .worktrees()?
        .into_iter()
        .filter_map(|p| Path::new(&p).canonicalize().ok())
        .any(|p| p == top);
    let common_dir = |git: &Git<'_>| -> Result<PathBuf> {
        PathBuf::from(git.line(["rev-parse", "--path-format=absolute", "--git-common-dir"])?)
            .canonicalize()
            .map_err(io)
    };
    if !listed || common_dir(&git)? != common_dir(&cwd)? {
        return Err("The session checkout is outside this project's worktrees".into());
    }
    Ok(top)
}

/// Derive both repository choices and the current branch from this checkout.
pub(crate) fn github_remotes(dir: &Path) -> Result<(String, String, String)> {
    let git = Git::metadata(dir)?;
    let remote = |key| -> Result<String> {
        let raw = git.optional(["config", "--local", "--no-includes", "--get", key])?;
        if raw.len() > 8192 {
            return Err("Git remote URL is too long".into());
        }
        Ok(utf8(&raw)?.trim().to_owned())
    };
    Ok((
        remote("remote.origin.url")?,
        remote("remote.upstream.url")?,
        git.branch()?,
    ))
}

pub fn status(dir: &Path) -> Result<Status> {
    let git = Git::repo(dir)?;
    let branch = git.branch()?;
    let head = utf8(&git.optional(["rev-parse", "--verify", "--quiet", "HEAD"])?)?
        .trim_end()
        .to_owned();
    let upstream = if branch.is_empty() {
        String::new()
    } else {
        git.line([
            "for-each-ref",
            "--format=%(upstream:short)",
            "--",
            &format!("refs/heads/{branch}"),
        ])?
    };
    let (ahead, behind) = if !upstream.is_empty()
        && !git
            .optional(["rev-parse", "--verify", "--quiet", "@{upstream}"])?
            .is_empty()
    {
        let counts = git.line(["rev-list", "--left-right", "--count", "HEAD...@{upstream}"])?;
        let mut c = counts.split_whitespace().map(str::parse::<u32>);
        (
            c.next().and_then(|v| v.ok()).ok_or("Invalid ahead count")?,
            c.next()
                .and_then(|v| v.ok())
                .ok_or("Invalid behind count")?,
        )
    } else {
        (0, 0)
    };
    let (remote, _) = git.tracking(&branch)?;
    let remote = if remote.is_empty() { "origin" } else { &remote };
    let raw = utf8(&git.optional(["config", "--get", &format!("remote.{remote}.url")])?)?
        .trim()
        .to_owned();
    let remote_url = if valid_url(&raw) { raw } else { String::new() };
    let worktrees = git.worktrees()?;
    Ok(Status {
        branch,
        head,
        upstream,
        ahead,
        behind,
        remote_url,
        worktrees,
        changes: git.changes()?,
    })
}

pub fn fetch(dir: &Path) -> Result<()> {
    let git = Git::repo(dir)?;
    let (remote, _) = git.tracking(&git.branch()?)?;
    git.fetch(if remote.is_empty() { "origin" } else { &remote })
}
pub fn pull(dir: &Path) -> Result<()> {
    let git = Git::repo(dir)?;
    git.require_clean()?;
    let branch = git.branch()?;
    let before = git.head()?;
    let (remote, reference) = git.tracking(&branch)?;
    if remote.is_empty() || reference.is_empty() {
        return Err("Current branch has no upstream".into());
    }
    git.fetch(&remote)?;
    if git.branch()? != branch || git.head()? != before {
        return Err("Current branch changed during fetch".into());
    }
    git.require_clean()?;
    git.bytes([
        "merge",
        "--ff-only",
        "--no-autostash",
        "--no-overwrite-ignore",
        "--no-edit",
        "@{upstream}",
    ])?;
    Ok(())
}
pub fn push(dir: &Path) -> Result<()> {
    let git = Git::repo(dir)?;
    let branch = git.branch()?;
    if branch.is_empty() {
        return Err("Choose a branch before pushing".into());
    }
    let (remote, reference) = git.tracking(&branch)?;
    git.check_remote(if remote.is_empty() { "origin" } else { &remote }, true)?;
    if remote.is_empty() {
        git.bytes([
            "push",
            "--no-follow-tags",
            "--receive-pack=git-receive-pack",
            "--set-upstream",
            "--",
            "origin",
            &format!("refs/heads/{branch}:refs/heads/{branch}"),
        ])?;
    } else {
        if !reference.starts_with("refs/heads/") {
            return Err("Upstream is not a branch".into());
        }
        git.bytes([
            "push",
            "--no-follow-tags",
            "--receive-pack=git-receive-pack",
            "--",
            &remote,
            &format!("refs/heads/{branch}:{reference}"),
        ])?;
    }
    Ok(())
}
pub fn verify(dir: &Path) -> Result<()> {
    let git = Git::repo(dir)?;
    for option in ["--cached", "--"] {
        git.bytes([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--check",
            option,
        ])?;
    }
    Ok(())
}

fn valid_url(s: &str) -> bool {
    if s.is_empty()
        || s.starts_with('-')
        || s.contains(['\\', '%', '?', '#'])
        || s.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    if let Ok(u) = url::Url::parse(s)
        && (s.starts_with("https://") || s.starts_with("ssh://"))
    {
        return u.host_str().is_some_and(|host| {
            !host.starts_with('-')
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        }) && u
            .username()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            && !u.username().starts_with('-')
            && u.password().is_none()
            && (u.username().is_empty() || u.scheme() == "ssh")
            && u.path().len() > 1;
    }
    // Common Git SCP syntax, e.g. git@example.org:team/project.git.
    if let Some((authority, path)) = s.split_once(':')
        && let Some((user, host)) = authority.split_once('@')
    {
        return !user.is_empty()
            && !host.is_empty()
            && !host.starts_with('-')
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            && user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            && !path.is_empty()
            && !path.starts_with('-')
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"./_-".contains(&b));
    }
    false
}
fn relative(path: &str) -> Result<()> {
    if path.is_empty()
        || path.chars().any(char::is_control)
        || path.contains(['\\', ':'])
        || path
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == ".." || s.eq_ignore_ascii_case(".git"))
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Expected a relative workspace file path".into());
    }
    Ok(())
}
pub fn clone_into(root: &Path, url: &str, name: &str, branch: &str) -> Result<PathBuf> {
    relative(name)?;
    if name.contains('/') || name.starts_with('.') || !valid_url(url) {
        return Err("Choose a directory name and an HTTPS or SSH Git URL".into());
    }
    let root = root.canonicalize().map_err(io)?;
    let target = root.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err("Clone destination already exists".into());
    }
    let stage = tempfile::Builder::new()
        .prefix(".meerkat-clone-")
        .tempdir_in(&root)
        .map_err(io)?;
    let git = Git::new(stage.path())?;
    let mut args = vec![
        "clone",
        "--template=",
        "--no-checkout",
        "--no-local",
        "--no-recurse-submodules",
    ];
    if !branch.is_empty() {
        if branch.starts_with('-') || branch == "HEAD" {
            return Err("Invalid clone branch".into());
        }
        git.bytes(["check-ref-format", &format!("refs/heads/{branch}")])?;
        args.extend(["--branch", branch]);
    }
    args.extend(["--", url, name]);
    git.bytes(args)?;
    let staged_repo = stage.path().join(name);
    // A conditional gitconfig may select additional filter drivers inside the cloned repo.
    let mut checkout = Git::repo(&staged_repo)?;
    checkout.deadline = git.deadline;
    if !checkout
        .optional(["rev-parse", "--verify", "--quiet", "HEAD"])?
        .is_empty()
    {
        checkout.bytes(["read-tree", "--reset", "-u", "HEAD"])?;
    }
    // POSIX rename can replace an existing empty directory. Reserve this name first.
    // Windows refuses directory replacement, so rename itself reserves the name there.
    #[cfg(unix)]
    fs::create_dir(&target).map_err(io)?;
    if let Err(error) = fs::rename(&staged_repo, &target) {
        #[cfg(unix)]
        let _ = fs::remove_dir(&target);
        return Err(io(error));
    }
    Ok(target)
}

fn selected(paths: &[String]) -> Result<()> {
    if paths.is_empty() || paths.len() > MAX_FILES {
        return Err("Select between 1 and 4096 changed files".into());
    }
    for path in paths {
        relative(path)?;
    }
    Ok(())
}
fn redirects_transfer(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT also covers junctions and mounted folders.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn transfer_file(root: &Path, path: &str) -> Result<()> {
    let mut current = root.to_path_buf();
    let leaf = root.join(path);
    for part in path.split('/') {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) if redirects_transfer(&meta) => {
                return Err(format!(
                    "Cannot transfer through a link or reparse point: {path}"
                ));
            }
            Ok(meta) if current == leaf && !meta.is_file() => {
                return Err(format!("Select a regular file: {path}"));
            }
            Ok(meta) if meta.is_file() && meta.len() > LIMIT as u64 => {
                return Err(format!("{path} exceeds the 4 MiB file limit"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(io(e)),
        }
    }
    Ok(())
}

pub fn export(dir: &Path, paths: &[String]) -> Result<(String, Vec<u8>)> {
    selected(paths)?;
    let mut git = Git::repo(dir)?;
    let base = git.head()?;
    let changes: HashSet<_> = git.changes()?.into_iter().map(|c| c.path).collect();
    let mut names = Vec::new();
    for path in paths {
        if !changes.contains(path) {
            return Err(format!("File is no longer changed: {path}"));
        }
        transfer_file(dir, path)?;
        names.extend_from_slice(path.as_bytes());
        names.push(0);
    }
    let temporary = tempfile::tempdir().map_err(io)?;
    git.index = Some(temporary.path().join("index"));
    git.bytes(["read-tree", &base])?;
    git.run(
        ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"],
        Some(&names),
        false,
    )?;
    let patch = git.bytes([
        "diff",
        "--cached",
        "--binary",
        "--full-index",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--no-color",
        "--ignore-submodules=all",
        &base,
        "--",
    ])?;
    validate_patch(&patch)?;
    Ok((base, patch))
}

fn validate_patch(patch: &[u8]) -> Result<()> {
    if patch.is_empty() || patch.len() > LIMIT || !patch.starts_with(b"diff --git ") {
        return Err("Expected a nonempty Git patch up to 4 MiB".into());
    }
    for line in patch.split(|b| *b == b'\n') {
        if [
            b"rename from ".as_slice(),
            b"rename to ",
            b"copy from ",
            b"copy to ",
        ]
        .iter()
        .any(|p| line.starts_with(p))
        {
            return Err("Transfer renamed files as a deletion and an addition".into());
        }
        if [
            b"old mode ".as_slice(),
            b"new mode ",
            b"new file mode ",
            b"deleted file mode ",
            b"index ",
        ]
        .iter()
        .any(|p| line.starts_with(p))
            && (line.ends_with(b" 120000") || line.ends_with(b" 160000"))
        {
            return Err("Only regular files can be transferred".into());
        }
        if let Some(size) = line
            .strip_prefix(b"literal ")
            .or_else(|| line.strip_prefix(b"delta "))
            && utf8(size)?.parse::<usize>().map_or(true, |n| n > LIMIT)
        {
            return Err("Git binary patch exceeds the file limit".into());
        }
    }
    Ok(())
}

pub fn apply(dir: &Path, base: &str, patch: &[u8]) -> Result<()> {
    validate_patch(patch)?;
    let mut git = Git::repo(dir)?;
    if git.head()? != base {
        return Err("Target HEAD differs from the source base commit".into());
    }
    let stats = git.run(["apply", "-p1", "--numstat", "-z", "-"], Some(patch), false)?;
    let paths = stats
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let path = s
                .splitn(3, |b| *b == b'\t')
                .nth(2)
                .ok_or("Invalid Git patch path")?;
            Ok(utf8(path)?.to_owned())
        })
        .collect::<Result<Vec<String>>>()?;
    selected(&paths)?;
    let ignore_case =
        utf8(&git.optional(["config", "--bool", "--get", "core.ignorecase"])?)?.trim() == "true";
    let path_key = |path: &str| {
        if ignore_case {
            path.to_uppercase()
        } else {
            path.to_owned()
        }
    };
    let dirty: HashSet<_> = git
        .changes()?
        .into_iter()
        .map(|c| path_key(&c.path))
        .collect();
    let mut touched = HashSet::new();
    for path in &paths {
        transfer_file(dir, path)?;
        let key = path_key(path);
        if dirty.contains(&key) {
            return Err(format!("Target already has changes in {path}"));
        }
        if !touched.insert(key) {
            return Err(format!("Patch paths collide on this target: {path}"));
        }
    }
    // --index makes Git check complete preimages and refuses untracked collisions. A private
    // index keeps transferred changes unstaged and preserves unrelated local staging.
    let temporary = tempfile::tempdir().map_err(io)?;
    git.index = Some(temporary.path().join("index"));
    git.bytes(["read-tree", base])?;
    git.bytes(["update-index", "-q", "--ignore-submodules", "--refresh"])?;
    git.run(
        [
            "apply",
            "-p1",
            "--index",
            "--check",
            "--whitespace=nowarn",
            "-",
        ],
        Some(patch),
        false,
    )?;
    if git.head()? != base {
        return Err("Target HEAD changed during preflight".into());
    }
    git.run(
        ["apply", "-p1", "--index", "--whitespace=nowarn", "-"],
        Some(patch),
        false,
    )?;
    Ok(())
}
