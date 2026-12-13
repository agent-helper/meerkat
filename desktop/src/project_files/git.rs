//! Git CLI access for the local project file browser. All calls block.
pub(crate) mod history;
use super::MAX_BYTES;
use meerkat_presentation::highlight::Token;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    io::{self, Read},
    ops::Range,
    path::{Component, Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
};

pub(crate) struct Snapshot {
    branch: String,
    branch_ref: Option<OsString>,
    ahead: u32,
    behind: u32,
    repository_root: bool,
    unborn: bool,
    upstream: bool,
    remotes: Vec<String>,
    branches: Vec<String>,
    changes: HashMap<PathBuf, Change>,
}

impl Snapshot {
    pub(crate) fn branch(&self) -> &str {
        &self.branch
    }

    pub(crate) fn branch_ref(&self) -> Option<&OsStr> {
        self.branch_ref.as_deref()
    }

    pub(crate) fn ahead(&self) -> u32 {
        self.ahead
    }

    pub(crate) fn behind(&self) -> u32 {
        self.behind
    }

    pub(crate) fn is_repository_root(&self) -> bool {
        self.repository_root
    }

    pub(crate) fn has_upstream(&self) -> bool {
        self.upstream
    }

    pub(crate) fn can_publish(&self) -> bool {
        !self.unborn && self.branch_ref.is_some() && !self.upstream
    }

    pub(crate) fn remotes(&self) -> &[String] {
        &self.remotes
    }

    pub(crate) fn branches(&self) -> &[String] {
        &self.branches
    }

    pub(crate) fn changes(&self) -> &HashMap<PathBuf, Change> {
        &self.changes
    }

    pub(crate) fn change(&self, path: &Path) -> Option<Change> {
        self.change_entry(path).map(|(_, change)| *change)
    }

    fn change_entry(&self, path: &Path) -> Option<(&PathBuf, &Change)> {
        let exact = self.changes.get_key_value(path);
        #[cfg(target_os = "macos")]
        return exact.or_else(|| {
            let text = path.to_str().filter(|text| !text.is_ascii())?;
            let name = objc2_foundation::NSString::from_str(text);
            let composed = PathBuf::from(name.precomposedStringWithCanonicalMapping().to_string());
            self.changes.get_key_value(&composed).or_else(|| {
                let decomposed =
                    PathBuf::from(name.decomposedStringWithCanonicalMapping().to_string());
                self.changes.get_key_value(&decomposed)
            })
        });
        #[cfg(not(target_os = "macos"))]
        exact
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChangeGroup {
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
}

impl ChangeGroup {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Conflicted => "conflicted",
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Untracked => "untracked",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Change([u8; 2]);

impl Change {
    pub(crate) fn staged(self) -> bool {
        !self.untracked() && !self.conflicted() && self.0[0] != b'.'
    }

    pub(crate) fn unstaged(self) -> bool {
        !self.untracked() && self.0[1] != b'.'
    }

    pub(crate) fn untracked(self) -> bool {
        self.0 == *b"??"
    }

    pub(crate) fn conflicted(self) -> bool {
        matches!(
            &self.0,
            b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU"
        )
    }

    pub(crate) fn staged_code(self) -> Option<char> {
        self.staged().then_some(self.0[0] as char)
    }

    pub(crate) fn unstaged_code(self) -> Option<char> {
        (self.unstaged() && !self.conflicted()).then_some(self.0[1] as char)
    }

    pub(crate) fn summary_code(self) -> char {
        if self.conflicted() {
            'U'
        } else if self.untracked() {
            '?'
        } else if self.0[1] != b'.' {
            self.0[1] as char
        } else {
            self.0[0] as char
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Diff {
    Staged,
    Unstaged,
    Untracked,
}

impl Diff {
    pub(crate) fn available(self, change: Change) -> bool {
        match self {
            Self::Staged => change.staged(),
            Self::Unstaged => change.unstaged(),
            Self::Untracked => change.untracked(),
        }
    }
}

pub(crate) enum Patch {
    Text(String),
    TooLarge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DiffRow {
    Hunk(String),
    Line {
        kind: DiffLineKind,
        old_line: Option<u32>,
        new_line: Option<u32>,
        text_range: Range<usize>,
    },
    Note(String),
}

pub(crate) struct ParsedDiff {
    pub(crate) text: String,
    pub(crate) tokens: Vec<(Range<usize>, Token)>,
    pub(crate) rows: Vec<DiffRow>,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) widest_row: Option<usize>,
    pub(crate) max_line_number: u32,
    pub(crate) binary: bool,
}

pub(crate) fn parse_diff(patch: &str, relative: &Path) -> ParsedDiff {
    let mut text = String::new();
    let mut rows = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut old_line = 0u32;
    let mut new_line = 0u32;
    let mut max_line_number = 0u32;
    let mut in_hunk = false;
    let mut binary = false;

    for raw in patch.lines() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if !in_hunk {
            if line.starts_with("Binary files ") || line == "GIT binary patch" {
                binary = true;
                continue;
            }
            if let Some((old_start, new_start)) = parse_hunk_header(line) {
                in_hunk = true;
                old_line = old_start;
                new_line = new_start;
                rows.push(DiffRow::Hunk(line.to_owned()));
            }
            continue;
        }
        if let Some((old_start, new_start)) = parse_hunk_header(line) {
            old_line = old_start;
            new_line = new_start;
            rows.push(DiffRow::Hunk(line.to_owned()));
            continue;
        }
        let mut chars = line.chars();
        match chars.next() {
            Some('+') => {
                let content = &line[1..];
                let start = text.len();
                text.push_str(content);
                let end = text.len();
                text.push('\n');
                let current = new_line;
                new_line = new_line.saturating_add(1);
                max_line_number = max_line_number.max(current);
                added += 1;
                rows.push(DiffRow::Line {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(current),
                    text_range: start..end,
                });
            }
            Some('-') => {
                let content = &line[1..];
                let start = text.len();
                text.push_str(content);
                let end = text.len();
                text.push('\n');
                let current = old_line;
                old_line = old_line.saturating_add(1);
                max_line_number = max_line_number.max(current);
                removed += 1;
                rows.push(DiffRow::Line {
                    kind: DiffLineKind::Removed,
                    old_line: Some(current),
                    new_line: None,
                    text_range: start..end,
                });
            }
            Some(' ') => {
                let content = &line[1..];
                let start = text.len();
                text.push_str(content);
                let end = text.len();
                text.push('\n');
                let cur_old = old_line;
                let cur_new = new_line;
                old_line = old_line.saturating_add(1);
                new_line = new_line.saturating_add(1);
                max_line_number = max_line_number.max(cur_old).max(cur_new);
                rows.push(DiffRow::Line {
                    kind: DiffLineKind::Context,
                    old_line: Some(cur_old),
                    new_line: Some(cur_new),
                    text_range: start..end,
                });
            }
            Some('\\') => {
                rows.push(DiffRow::Note(line.to_owned()));
            }
            _ => {
                if line.starts_with("diff --git ") {
                    in_hunk = false;
                }
            }
        }
    }
    if text.ends_with('\n') {
        text.pop();
    }
    let tokens = super::highlight_path(relative, &text);
    let widest_row = rows
        .iter()
        .enumerate()
        .max_by_key(|(_, row)| match row {
            DiffRow::Hunk(header) => header.len(),
            DiffRow::Line { text_range, .. } => text_range.len() + 14,
            DiffRow::Note(note) => note.len(),
        })
        .map(|(index, _)| index);
    ParsedDiff {
        text,
        tokens,
        rows,
        added,
        removed,
        widest_row,
        max_line_number,
        binary,
    }
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old_part, new_part) = ranges.split_once(" +")?;
    let old_start = old_part.split(',').next()?.parse().ok()?;
    let new_start = new_part.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

fn parse_ahead_behind(record: &[u8]) -> Option<(u32, u32)> {
    let text = std::str::from_utf8(record.strip_prefix(b"# branch.ab ")?).ok()?;
    let (ahead, behind) = text.split_once(' ')?;
    let ahead = ahead.strip_prefix('+')?.parse().ok()?;
    let behind = behind.strip_prefix('-')?.parse().ok()?;
    Some((ahead, behind))
}

fn command(root: &Path) -> io::Result<Command> {
    let executable = if cfg!(windows) { "git.exe" } else { "git" };
    let search = std::env::var_os("PATH").unwrap_or_default();
    #[cfg(target_os = "macos")]
    let additional = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from);
    #[cfg(windows)]
    let additional = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .flat_map(|dir| {
            let dir = PathBuf::from(dir);
            [dir.join("Git/cmd"), dir.join("Programs/Git/cmd")]
        });
    #[cfg(not(any(target_os = "macos", windows)))]
    let additional = std::iter::empty();
    let executable = std::env::split_paths(&search)
        .chain(additional)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(executable))
        .find(|path| path.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Git executable was not found"))?;
    let mut command = Command::new(executable);
    command
        .current_dir(root)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .stdin(Stdio::null())
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
        ]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    Ok(command)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid Git path or status output",
    )
}

fn check_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty()
        || path.components().any(|part| match part {
            Component::Normal(name) => super::is_git(name),
            _ => true,
        })
    {
        return Err(invalid());
    }
    Ok(())
}

fn path_from_git(bytes: &[u8]) -> io::Result<PathBuf> {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(bytes)
    };
    #[cfg(not(unix))]
    let name = OsStr::new(std::str::from_utf8(bytes).map_err(|_| invalid())?);
    Ok(name.into())
}

fn git_path(path: &Path, dot_prefix: bool) -> OsString {
    let mut result = OsString::new();
    if dot_prefix {
        result.push(".");
    }
    for part in path.components() {
        if !result.is_empty() {
            result.push("/");
        }
        result.push(part.as_os_str());
    }
    result
}

fn failure(status: ExitStatus, stderr: &[u8]) -> io::Error {
    let text = String::from_utf8_lossy(stderr);
    let detail = text.trim();
    io::Error::other(if detail.is_empty() {
        format!("Git exited with {status}")
    } else {
        detail.to_owned()
    })
}

fn run(command: &mut Command) -> io::Result<Vec<u8>> {
    let output = command.output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(failure(output.status, &output.stderr))
    }
}

pub(crate) fn metadata_dirs(project: &Path) -> io::Result<Vec<PathBuf>> {
    if !project.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(Vec::new());
    }
    let mut dirs = Vec::new();
    for flag in ["--git-dir", "--git-common-dir"] {
        let output = run(command(project)?.args(["rev-parse", "--path-format=absolute", flag]))?;
        let path = output.strip_suffix(b"\n").unwrap_or(&output);
        #[cfg(windows)]
        let path = path.strip_suffix(b"\r").unwrap_or(path);
        let dir = path_from_git(path)?.canonicalize()?;
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    Ok(dirs)
}

pub(crate) fn status(project: &Path) -> io::Result<Option<Snapshot>> {
    let Some(mut snapshot) = read_status(project)? else {
        return Ok(None);
    };
    if snapshot.is_repository_root() {
        snapshot.remotes = remote_names(project)?;
        snapshot.branches = local_branches(project)?;
        // Single-branch clones can have an upstream configured outside the fetch refspec.
        if !snapshot.upstream
            && let Some(branch) = snapshot.branch_ref()
        {
            snapshot.upstream = branch_config(project, branch)?.has_upstream();
        }
    }
    Ok(Some(snapshot))
}

fn read_status(project: &Path) -> io::Result<Option<Snapshot>> {
    let root = project.canonicalize()?;
    if !root
        .ancestors()
        .any(|dir| dir.join(".git").symlink_metadata().is_ok())
    {
        return Ok(None);
    }
    let prefix = run(command(&root)?.args(["rev-parse", "--show-prefix"]))?;
    let prefix = prefix.strip_suffix(b"\n").ok_or_else(invalid)?;
    #[cfg(windows)]
    let prefix = prefix.strip_suffix(b"\r").unwrap_or(prefix);
    let prefix = path_from_git(prefix)?;
    let records = run(command(&root)?.args([
        "--no-optional-locks",
        "status",
        "--porcelain=v2",
        "--branch",
        "--no-renames",
        "--untracked-files=all",
        "-z",
        "--",
        ".",
    ]))?;
    let mut snapshot = Snapshot {
        branch: String::new(),
        branch_ref: None,
        ahead: 0,
        behind: 0,
        repository_root: prefix.as_os_str().is_empty(),
        unborn: false,
        upstream: false,
        remotes: Vec::new(),
        branches: Vec::new(),
        changes: HashMap::new(),
    };
    for record in records
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        if let Some(branch) = record.strip_prefix(b"# branch.head ") {
            snapshot.branch = String::from_utf8_lossy(branch).into_owned();
            snapshot.branch_ref = if branch == b"(detached)" {
                // Git allows a local branch with the same name as this status marker.
                current_branch(&root)?
            } else {
                let mut reference = OsString::from("refs/heads/");
                reference.push(path_from_git(branch)?.as_os_str());
                Some(reference)
            };
        } else if record.starts_with(b"# branch.upstream ") {
            snapshot.upstream = true;
        } else if let Some((ahead, behind)) = parse_ahead_behind(record) {
            snapshot.ahead = ahead;
            snapshot.behind = behind;
        } else if record == b"# branch.oid (initial)" {
            snapshot.unborn = true;
        } else if let Some((code, name)) = parse_change(record)? {
            let full_path = path_from_git(name)?;
            if let Ok(path) = full_path.strip_prefix(&prefix) {
                check_path(path)?;
                snapshot.changes.insert(path.to_owned(), Change(code));
            }
        }
    }
    Ok(Some(snapshot))
}

fn remote_names(project: &Path) -> io::Result<Vec<String>> {
    run(command(project)?.arg("remote")).map(utf8_lines)
}

fn local_branches(project: &Path) -> io::Result<Vec<String>> {
    run(command(project)?.args(["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"]))
        .map(utf8_lines)
}

fn utf8_lines(bytes: Vec<u8>) -> Vec<String> {
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_change(record: &[u8]) -> io::Result<Option<([u8; 2], &[u8])>> {
    let fields = match record.first() {
        Some(b'1') => 9,
        Some(b'u') => 11,
        Some(b'?') => return Ok(Some((*b"??", record.get(2..).ok_or_else(invalid)?))),
        _ => return Ok(None),
    };
    let mut parts = record.splitn(fields, |byte| *byte == b' ');
    let code = parts
        .nth(1)
        .ok_or_else(invalid)?
        .try_into()
        .map_err(|_| invalid())?;
    let name = parts.nth(fields - 3).ok_or_else(invalid)?;
    Ok(Some((code, name)))
}

pub(crate) fn diff(project: &Path, path: &Path, kind: Diff) -> io::Result<Patch> {
    check_path(path)?;
    let mut command = command(project)?;
    command.args([
        "--no-optional-locks",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
    ]);
    match kind {
        Diff::Staged => {
            command.arg("--cached");
        }
        Diff::Unstaged => {}
        Diff::Untracked => {
            let metadata = super::resolve(project, path)?.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("Expected a regular file"));
            }
            if metadata.len() > MAX_BYTES {
                return Ok(Patch::TooLarge);
            }
            command.args(["--no-index", "--", "/dev/null"]);
        }
    }
    if kind != Diff::Untracked {
        command.arg("--");
    }
    // Prefix paths even after '--' because a file named '-' is stdin for --no-index.
    command.arg(git_path(path, true));

    Ok(match bounded_output(command, kind == Diff::Untracked)? {
        Some(output) => Patch::Text(String::from_utf8_lossy(&output).into_owned()),
        None => Patch::TooLarge,
    })
}

fn bounded_output(mut command: Command, allow_difference: bool) -> io::Result<Option<Vec<u8>>> {
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let mut output = Vec::new();
    let result = child
        .stdout
        .take()
        .expect("piped Git stdout")
        .take(MAX_BYTES + 1)
        .read_to_end(&mut output);
    if result.is_err() || output.len() as u64 > MAX_BYTES {
        let _ = child.kill();
    }
    let exit = child.wait()?;
    result?;
    if output.len() as u64 > MAX_BYTES {
        return Ok(None);
    }
    if !(exit.success() || allow_difference && exit.code() == Some(1)) {
        use std::io::Seek;
        stderr.rewind()?;
        let mut error = Vec::new();
        stderr.take(MAX_BYTES).read_to_end(&mut error)?;
        return Err(failure(exit, &error));
    }
    Ok(Some(output))
}

pub(crate) fn change_index(project: &Path, path: &Path, stage: bool) -> io::Result<()> {
    check_path(path)?;
    let snapshot = read_status(project)?.ok_or_else(invalid)?;
    let (path, change) = snapshot
        .change_entry(path)
        .ok_or_else(|| io::Error::other("The file change is no longer present"))?;
    if (stage && !(change.unstaged() || change.untracked())) || (!stage && !change.staged()) {
        return Err(io::Error::other("The file's staging state has changed"));
    }
    if stage
        && project
            .join(path)
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
    {
        return Err(io::Error::other("Stage a file instead of a directory"));
    }
    let mut command = command(project)?;
    if stage {
        command.arg("add");
    } else if snapshot.unborn {
        command.args(["rm", "--cached", "--force"]);
    } else {
        command.args(["restore", "--staged"]);
    }
    run(command.arg("--").arg(git_path(path, false))).map(|_| ())
}

pub(crate) fn commit(project: &Path, message: &str) -> io::Result<()> {
    let snapshot = read_status(project)?.ok_or_else(invalid)?;
    if !snapshot.is_repository_root() {
        return Err(io::Error::other("Open the repository root to commit"));
    }
    if message.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Commit message is empty",
        ));
    }
    run(command(project)?.args([OsString::from("commit"), "-m".into(), message.into()])).map(|_| ())
}

#[derive(Clone)]
pub(crate) enum Operation {
    StageAll,
    UnstageAll,
    Fetch,
    Pull,
    Push,
    Publish(String),
    CreateBranch(String),
    SwitchBranch(String),
}

pub(crate) fn operate(
    project: &Path,
    operation: Operation,
    expected_branch: Option<&OsStr>,
) -> io::Result<()> {
    let snapshot = read_status(project)?.ok_or_else(invalid)?;
    if !snapshot.is_repository_root() {
        return Err(io::Error::other(
            "Open the repository root to run this Git operation",
        ));
    }
    let configured_branch = || -> io::Result<_> {
        let branch = snapshot
            .branch_ref()
            .filter(|branch| Some(*branch) == expected_branch)
            .ok_or_else(branch_changed)?;
        Ok((branch, branch_config(project, branch)?))
    };
    let mut command = command(project)?;
    match operation {
        Operation::StageAll | Operation::UnstageAll => {
            if snapshot.changes.values().any(|change| change.conflicted()) {
                return Err(io::Error::other(
                    "Resolve conflicts before staging or unstaging all changes",
                ));
            }
            match operation {
                Operation::StageAll => command.args(["add", "--all", "--", "."]),
                _ if snapshot.unborn => {
                    command.args(["rm", "-rf", "--cached", "--ignore-unmatch", "--", "."])
                }
                _ => command.args(["restore", "--staged", "--", "."]),
            };
        }
        Operation::Fetch => {
            command.args(["fetch", "--all"]);
        }
        Operation::Pull => {
            let (branch, config) = configured_branch()?;
            let (remote, remote_ref) = config.upstream_branch()?;
            return pull(project, branch, remote, remote_ref, command);
        }
        Operation::Push => {
            let (branch, config) = configured_branch()?;
            let (remote, remote_ref) = config.upstream_branch()?;
            push_branch(&mut command, branch, remote, remote_ref, false);
        }
        Operation::Publish(remote) => {
            let (branch, config) = configured_branch()?;
            if snapshot.unborn || config.has_upstream() || !remote_names(project)?.contains(&remote)
            {
                return Err(io::Error::other(
                    "The branch or remote is no longer available for publishing",
                ));
            }
            push_branch(&mut command, branch, OsStr::new(&remote), branch, true);
        }
        Operation::CreateBranch(branch) => {
            command.args(["switch", "--no-overwrite-ignore", "-c", &branch]);
        }
        Operation::SwitchBranch(branch) => {
            if !local_branches(project)?.contains(&branch) {
                return Err(io::Error::other("The local branch no longer exists"));
            }
            command.args([
                "switch",
                "--no-overwrite-ignore",
                "--no-guess",
                "--",
                &branch,
            ]);
        }
    }
    run(&mut command).map(|_| ())
}

fn pull(
    project: &Path,
    branch: &OsStr,
    remote: &OsStr,
    remote_ref: &OsStr,
    mut fetch: Command,
) -> io::Result<()> {
    // Isolate the result from concurrent fetches, including when the upstream has
    // no remote-tracking ref (a single-branch clone can publish other branches).
    let temporary = tempfile::Builder::new().prefix("pull-").tempdir()?;
    let name = temporary
        .path()
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(invalid)?;
    let fetched_ref = format!("refs/meerkat/{name}");
    let mut refspec = remote_ref.to_os_string();
    refspec.push(":");
    refspec.push(&fetched_ref);
    let mut merge = command(project)?;
    let mut cleanup = command(project)?;
    let result = run(fetch
        .args(["fetch", "--no-write-fetch-head", "--"])
        .arg(remote)
        .arg(refspec))
    .and_then(|_| {
        if current_branch(project)?.as_deref() != Some(branch) {
            return Err(branch_changed());
        }
        // Unlike `git pull`, merge can explicitly protect ignored local files.
        run(merge.args([
            "merge",
            "--ff-only",
            "--no-autostash",
            "--no-squash",
            "--no-overwrite-ignore",
            "--",
            &fetched_ref,
        ]))
    });
    let cleaned = run(cleanup.args(["update-ref", "-d", &fetched_ref]));
    result.and(cleaned).map(|_| ())
}

fn push_branch(
    git: &mut Command,
    local_ref: &OsStr,
    remote: &OsStr,
    remote_ref: &OsStr,
    publish: bool,
) {
    git.args(["push", "--no-follow-tags", "--recurse-submodules=no"]);
    if publish {
        git.arg("--set-upstream");
    }
    let mut refspec = local_ref.to_os_string();
    refspec.push(":");
    refspec.push(remote_ref);
    git.arg("--").arg(remote).arg(refspec);
}

fn current_branch(project: &Path) -> io::Result<Option<OsString>> {
    let output = command(project)?
        .args(["symbolic-ref", "--quiet", "HEAD"])
        .output()?;
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(failure(output.status, &output.stderr));
    }
    let branch = output.stdout.strip_suffix(b"\n").ok_or_else(invalid)?;
    #[cfg(windows)]
    let branch = branch.strip_suffix(b"\r").unwrap_or(branch);
    Ok(Some(path_from_git(branch)?.into_os_string()))
}

#[derive(Default)]
struct BranchConfig {
    remote: Option<OsString>,
    merges: Vec<OsString>,
}

impl BranchConfig {
    fn has_upstream(&self) -> bool {
        self.remote.is_some() && !self.merges.is_empty()
    }

    fn upstream_branch(&self) -> io::Result<(&OsStr, &OsStr)> {
        let (Some(remote), [remote_ref]) = (self.remote.as_deref(), self.merges.as_slice()) else {
            return Err(io::Error::other(
                "The current branch needs exactly one upstream branch",
            ));
        };
        if !remote_ref.as_encoded_bytes().starts_with(b"refs/heads/") {
            return Err(io::Error::other("The upstream is not a branch"));
        }
        Ok((remote, remote_ref))
    }
}

fn branch_changed() -> io::Error {
    io::Error::other("The current branch changed. Try again on the displayed branch.")
}

fn branch_config(project: &Path, branch: &OsStr) -> io::Result<BranchConfig> {
    let output = command(project)?
        .args([
            "config",
            "-z",
            "--get-regexp",
            r"^branch\..*\.(remote|merge)$",
        ])
        .output()?;
    let mut config = BranchConfig::default();
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(config);
    }
    if !output.status.success() {
        return Err(failure(output.status, &output.stderr));
    }
    let name = branch
        .as_encoded_bytes()
        .strip_prefix(b"refs/heads/")
        .ok_or_else(invalid)?;
    let mut prefix = b"branch.".to_vec();
    prefix.extend_from_slice(name);
    prefix.push(b'.');
    for entry in output.stdout.split(|byte| *byte == 0) {
        let Some(entry) = entry.strip_prefix(prefix.as_slice()) else {
            continue;
        };
        let Some(separator) = entry.iter().position(|byte| *byte == b'\n') else {
            continue;
        };
        let key = &entry[..separator];
        let value = &entry[separator + 1..];
        match key {
            b"remote" if !value.is_empty() => {
                config.remote = Some(path_from_git(value)?.into_os_string())
            }
            b"merge" if !value.is_empty() => {
                config.merges.push(path_from_git(value)?.into_os_string())
            }
            _ => {}
        }
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn operate_on_current_branch(root: &Path, operation: Operation) -> io::Result<()> {
        let snapshot = read_status(root)?.ok_or_else(invalid)?;
        operate(root, operation, snapshot.branch_ref())
    }

    fn git(root: &Path, args: &[&str]) -> Vec<u8> {
        let output = Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=.git/no-hooks",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        output.stdout
    }

    #[test]
    fn commit_history_pages_stay_anchored_and_show_the_detached_worktrees_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("main");
        let linked = tmp.path().join("linked");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        assert!(history::page(&root, None, 0).unwrap().commits.is_empty());
        let path = Path::new("name[1].txt");
        std::fs::write(root.join(path), "initial\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "initial"]);
        git(
            &root,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        std::fs::remove_file(linked.join(path)).unwrap();
        git(&linked, &["commit", "-qam", "remove file"]);
        let detached = history::page(&linked, None, 0).unwrap();
        assert_eq!(detached.commits[0].subject, "remove file");
        let deleted = &detached.commits[0].id;
        assert_eq!(
            history::files(&linked, deleted).unwrap(),
            vec![('D', path.to_owned())]
        );
        let Patch::Text(patch) = history::diff(&linked, deleted, path).unwrap() else {
            panic!()
        };
        assert!(patch.contains("-initial"));
        let initial = &detached.commits[1].id;
        assert_eq!(
            history::files(&linked, initial).unwrap(),
            vec![('A', path.to_owned())]
        );
        assert!(history::diff(&linked, "--help", path).is_err());
        assert!(history::diff(&linked, deleted, Path::new("../outside")).is_err());

        for i in 0..history::PAGE_SIZE {
            git(
                &root,
                &["commit", "-q", "--allow-empty", "-m", &i.to_string()],
            );
        }
        let first = history::page(&root, None, 0).unwrap();
        assert!(first.more);
        assert_eq!(first.commits.len(), history::PAGE_SIZE);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "newer"]);
        let next = history::page(&root, first.head.as_deref(), history::PAGE_SIZE).unwrap();
        assert!(!next.more);
        assert_eq!(next.commits.len(), 1);
        assert_eq!(&next.commits[0].id, initial);
    }

    #[test]
    fn commit_history_of_subdirectory_uses_relative_paths_and_first_parent_for_merge() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["commit", "--allow-empty", "-qm", "initial"]);
        git(root, &["checkout", "-qb", "topic"]);
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("file"), "merged\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "topic"]);
        git(root, &["checkout", "-q", "main"]);
        std::fs::write(root.join("outside"), "outside\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "main"]);
        git(root, &["merge", "topic", "-qm", "merge"]);
        let page = history::page(root, None, 0).unwrap();
        let merge = &page.commits[0].id;
        assert_eq!(
            history::files(&sub, merge).unwrap(),
            vec![('A', PathBuf::from("file"))]
        );
        let Patch::Text(patch) = history::diff(&sub, merge, Path::new("file")).unwrap() else {
            panic!()
        };
        assert!(patch.contains("+merged"));
        assert!(
            history::page(&sub, None, 0)
                .unwrap()
                .commits
                .iter()
                .all(|c| c.subject != "main")
        );
    }

    #[test]
    fn publishes_fetches_and_pulls_without_merging_diverged_history() {
        let temp = tempfile::tempdir().unwrap();
        let remote = temp.path().join("remote.git");
        let local = temp.path().join("local");
        let peer = temp.path().join("peer");
        git(
            temp.path(),
            &["init", "--bare", "-qb", "main", remote.to_str().unwrap()],
        );
        git(
            temp.path(),
            &["init", "-qb", "main", local.to_str().unwrap()],
        );
        git(
            &local,
            &["remote", "add", "shared", remote.to_str().unwrap()],
        );
        git(&local, &["commit", "--allow-empty", "-qm", "initial"]);

        operate_on_current_branch(&local, Operation::Publish("shared".into())).unwrap();
        assert!(status(&local).unwrap().unwrap().has_upstream());
        git(
            temp.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                peer.to_str().unwrap(),
            ],
        );
        fs::write(peer.join("upstream.txt"), "published elsewhere").unwrap();
        git(&peer, &["add", "upstream.txt"]);
        git(&peer, &["commit", "-qm", "upstream"]);
        git(&peer, &["push", "-q"]);

        operate_on_current_branch(&local, Operation::Fetch).unwrap();
        assert_eq!(status(&local).unwrap().unwrap().behind(), 1);
        assert!(!local.join("upstream.txt").exists());
        let fetch_head = local.join(".git/FETCH_HEAD");
        fs::write(&fetch_head, "separate fetch state\n").unwrap();
        operate_on_current_branch(&local, Operation::Pull).unwrap();
        assert_eq!(
            fs::read_to_string(fetch_head).unwrap(),
            "separate fetch state\n"
        );
        assert_eq!(
            fs::read_to_string(local.join("upstream.txt")).unwrap(),
            "published elsewhere"
        );

        git(&local, &["commit", "--allow-empty", "-qm", "local change"]);
        operate_on_current_branch(&local, Operation::Push).unwrap();
        git(&peer, &["pull", "-q", "--ff-only"]);
        git(&peer, &["commit", "--allow-empty", "-qm", "peer diverges"]);
        git(&peer, &["push", "-q"]);
        git(
            &local,
            &["commit", "--allow-empty", "-qm", "local diverges"],
        );
        git(&local, &["config", "pull.rebase", "true"]);
        assert!(operate_on_current_branch(&local, Operation::Pull).is_err());
        let snapshot = status(&local).unwrap().unwrap();
        assert_eq!((snapshot.ahead(), snapshot.behind()), (1, 1));
        assert!(git(&local, &["for-each-ref", "refs/meerkat/"]).is_empty());
    }

    #[test]
    fn publication_checks_the_selected_branch_and_works_in_single_branch_clones() {
        let temp = tempfile::tempdir().unwrap();
        let upstream = temp.path().join("upstream");
        let local = temp.path().join("local");
        git(
            temp.path(),
            &["init", "-qb", "main", upstream.to_str().unwrap()],
        );
        git(&upstream, &["commit", "--allow-empty", "-qm", "initial"]);
        git(
            temp.path(),
            &[
                "clone",
                "-q",
                "--single-branch",
                upstream.to_str().unwrap(),
                local.to_str().unwrap(),
            ],
        );
        let main = status(&local).unwrap().unwrap();
        git(&local, &["switch", "-qc", "feature=sync"]);
        let publish = Operation::Publish("origin".into());
        assert!(operate(&local, publish.clone(), main.branch_ref()).is_err());
        assert!(git(&upstream, &["for-each-ref", "refs/heads/feature=sync"]).is_empty());

        operate_on_current_branch(&local, publish).unwrap();
        let published = status(&local).unwrap().unwrap();
        assert!(published.has_upstream());
        assert!(!published.can_publish());
        assert!(
            git(
                &local,
                &["for-each-ref", "refs/remotes/origin/feature=sync"]
            )
            .is_empty()
        );

        git(
            &local,
            &[
                "config",
                "remote.origin.push",
                "refs/heads/main:refs/heads/unintended",
            ],
        );
        git(&local, &["commit", "--allow-empty", "-qm", "local feature"]);
        operate_on_current_branch(&local, Operation::Push).unwrap();
        assert!(git(&upstream, &["for-each-ref", "refs/heads/unintended"]).is_empty());
        assert_eq!(
            git(&upstream, &["log", "-1", "--format=%s", "feature=sync"]),
            b"local feature\n"
        );

        git(&upstream, &["switch", "-q", "feature=sync"]);
        fs::write(upstream.join("upstream.txt"), "feature update").unwrap();
        git(&upstream, &["add", "upstream.txt"]);
        git(&upstream, &["commit", "-qm", "upstream feature"]);
        operate_on_current_branch(&local, Operation::Pull).unwrap();
        assert_eq!(
            fs::read_to_string(local.join("upstream.txt")).unwrap(),
            "feature update"
        );
        assert!(git(&local, &["for-each-ref", "refs/meerkat/"]).is_empty());
    }

    #[test]
    fn stages_and_unstages_the_repository_and_switches_local_branches() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-qb", "main"]);
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/first.txt"), "first").unwrap();
        fs::write(root.join("second.txt"), "second").unwrap();
        assert!(operate_on_current_branch(&root.join("sub"), Operation::StageAll).is_err());
        operate_on_current_branch(root, Operation::StageAll).unwrap();
        assert!(
            status(root)
                .unwrap()
                .unwrap()
                .changes()
                .values()
                .all(|change| change.staged())
        );
        operate_on_current_branch(root, Operation::UnstageAll).unwrap();
        let snapshot = status(root).unwrap().unwrap();
        assert_eq!(snapshot.changes().len(), 2);
        assert!(snapshot.changes().values().all(|change| change.untracked()));

        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "initial"]);
        operate_on_current_branch(root, Operation::CreateBranch("feature/test".into())).unwrap();
        assert_eq!(status(root).unwrap().unwrap().branch(), "feature/test");
        fs::write(root.join("second.txt"), "feature content").unwrap();
        git(root, &["commit", "-qam", "change file on feature"]);
        fs::write(root.join("second.txt"), "unsaved work").unwrap();
        assert!(operate_on_current_branch(root, Operation::SwitchBranch("main".into())).is_err());
        assert_eq!(
            fs::read_to_string(root.join("second.txt")).unwrap(),
            "unsaved work"
        );
        git(root, &["restore", "second.txt"]);
        operate_on_current_branch(root, Operation::SwitchBranch("main".into())).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("second.txt")).unwrap(),
            "second"
        );
    }

    #[test]
    fn pull_protects_ignored_local_files() {
        let (temp, upstream) = repository_with_ignored_file_collision();
        let local = temp.path().join("local");
        git(
            temp.path(),
            &[
                "clone",
                "-q",
                upstream.to_str().unwrap(),
                local.to_str().unwrap(),
            ],
        );
        fs::write(local.join("ignored.txt"), "local contents").unwrap();
        git(&upstream, &["merge", "-q", "--ff-only", "tracks-file"]);

        assert!(operate_on_current_branch(&local, Operation::Pull).is_err());
        assert_eq!(
            fs::read_to_string(local.join("ignored.txt")).unwrap(),
            "local contents"
        );
    }

    #[test]
    fn switching_branches_protects_ignored_local_files() {
        let (_temp, root) = repository_with_ignored_file_collision();
        fs::write(root.join("ignored.txt"), "local contents").unwrap();

        assert!(
            operate_on_current_branch(&root, Operation::SwitchBranch("tracks-file".into()))
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(root.join("ignored.txt")).unwrap(),
            "local contents"
        );
    }

    fn repository_with_ignored_file_collision() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("upstream");
        git(
            temp.path(),
            &["init", "-qb", "main", root.to_str().unwrap()],
        );
        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        git(&root, &["add", ".gitignore"]);
        git(&root, &["commit", "-qm", "ignore local file"]);
        git(&root, &["switch", "-qc", "tracks-file"]);
        fs::write(root.join("ignored.txt"), "tracked contents").unwrap();
        git(&root, &["add", "-f", "ignored.txt"]);
        git(&root, &["commit", "-qm", "track the ignored file"]);
        git(&root, &["switch", "-q", "main"]);
        (temp, root)
    }

    #[test]
    fn separates_index_and_worktree_and_keeps_paths_literal() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q"]);
        let path = Path::new("file [one].txt");
        fs::write(root.join(path), "first\n").unwrap();
        assert!(
            status(root)
                .unwrap()
                .unwrap()
                .change(path)
                .unwrap()
                .untracked()
        );
        assert!(
            matches!(diff(root, path, Diff::Untracked).unwrap(), Patch::Text(text) if text.contains("+first"))
        );
        change_index(root, path, true).unwrap();
        git(root, &["config", "user.name", "Test"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "commit.gpgsign", "false"]);
        git(root, &["config", "core.hooksPath", ".git/no-hooks"]);
        commit(root, "initial").unwrap();
        fs::write(root.join(path), "second\n").unwrap();
        change_index(root, path, true).unwrap();
        fs::write(root.join(path), "third\n").unwrap();
        let snapshot = status(root).unwrap().unwrap();
        let change = snapshot.change(path).unwrap();
        assert!(change.staged() && change.unstaged());
        assert!(
            matches!(diff(root, path, Diff::Staged).unwrap(), Patch::Text(text) if text.contains("+second"))
        );
        assert!(
            matches!(diff(root, path, Diff::Unstaged).unwrap(), Patch::Text(text) if text.contains("+third"))
        );
        change_index(root, path, false).unwrap();
        assert!(
            !status(root)
                .unwrap()
                .unwrap()
                .change(path)
                .unwrap()
                .staged()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn matches_filesystem_paths_when_git_precomposes_unicode() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q"]);
        git(root, &["config", "core.precomposeunicode", "true"]);
        let decomposed = Path::new("cafe\u{301}.txt");
        fs::write(root.join(decomposed), "content").unwrap();
        assert!(
            status(root)
                .unwrap()
                .unwrap()
                .change(decomposed)
                .unwrap()
                .untracked()
        );
        change_index(root, decomposed, true).unwrap();
        assert!(
            status(root)
                .unwrap()
                .unwrap()
                .change(decomposed)
                .unwrap()
                .staged()
        );
    }

    #[test]
    fn uses_the_linked_worktrees_own_branch_and_index() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("main");
        let linked = temp.path().join("linked");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        fs::write(main.join("shared.txt"), "initial").unwrap();
        git(&main, &["add", "shared.txt"]);
        git(&main, &["commit", "-qm", "initial"]);
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked",
                linked.to_str().unwrap(),
            ],
        );
        fs::write(linked.join("linked.txt"), "linked").unwrap();
        change_index(&linked, Path::new("linked.txt"), true).unwrap();
        let snapshot = status(&linked).unwrap().unwrap();
        assert_eq!(snapshot.branch(), "linked");
        assert!(snapshot.change(Path::new("linked.txt")).unwrap().staged());
        let snapshot = status(&main).unwrap().unwrap();
        assert_eq!(snapshot.branch(), "main");
        assert!(snapshot.changes().is_empty());
    }

    #[test]
    fn scopes_subdirectory_changes_and_blocks_repository_wide_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q"]);
        fs::create_dir(root.join("project")).unwrap();
        fs::write(root.join("outside.txt"), "").unwrap();
        fs::write(root.join("project/inside.txt"), "").unwrap();
        let project = root.join("project");
        let snapshot = status(&project).unwrap().unwrap();
        assert!(!snapshot.is_repository_root());
        assert!(snapshot.change(Path::new("inside.txt")).is_some());
        assert!(snapshot.change(Path::new("outside.txt")).is_none());
        assert!(change_index(&project, Path::new("../outside.txt"), true).is_err());
        assert!(commit(&project, "out of scope").is_err());
    }

    #[test]
    fn parses_unified_diff_hunks_line_numbers_counts_and_syntax() {
        let patch = "\
diff --git a/src/main.rs b/src/main.rs
index 1111111..2222222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,4 +1,6 @@ fn main()
 fn main() {
-    println!(\"old\");
+    let mode = \"dev\";
+    println!(\"{mode}\");
+    // done
 }
";
        let parsed = parse_diff(patch, Path::new("src/main.rs"));
        assert!(!parsed.binary);
        assert_eq!(parsed.added, 3);
        assert_eq!(parsed.removed, 1);
        assert_eq!(parsed.max_line_number, 5);
        assert_eq!(parsed.rows.len(), 7);
        assert_eq!(
            parsed.rows[0],
            DiffRow::Hunk("@@ -1,4 +1,6 @@ fn main()".to_owned())
        );
        assert!(matches!(
            &parsed.rows[1],
            DiffRow::Line {
                kind: DiffLineKind::Context,
                old_line: Some(1),
                new_line: Some(1),
                text_range,
            } if &parsed.text[text_range.clone()] == "fn main() {"
        ));
        assert!(matches!(
            &parsed.rows[2],
            DiffRow::Line {
                kind: DiffLineKind::Removed,
                old_line: Some(2),
                new_line: None,
                ..
            }
        ));
        assert!(matches!(
            &parsed.rows[3],
            DiffRow::Line {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(2),
                ..
            }
        ));
        assert!(
            parsed
                .tokens
                .iter()
                .any(|(_, token)| *token == Token::Keyword)
        );
        assert!(
            parsed
                .tokens
                .iter()
                .any(|(_, token)| *token == Token::Comment)
        );
    }

    #[test]
    fn detects_binary_diff_and_ahead_behind() {
        let binary = parse_diff(
            "diff --git a/a.png b/a.png\nBinary files a/a.png and b/a.png differ\n",
            Path::new("a.png"),
        );
        assert!(binary.binary);
        assert!(binary.rows.is_empty());
        assert_eq!(parse_ahead_behind(b"# branch.ab +3 -1"), Some((3, 1)));
        assert_eq!(parse_ahead_behind(b"# branch.head main"), None);
    }
}
