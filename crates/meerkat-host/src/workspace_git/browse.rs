//! File selections are opened component by component without following links.
//! Use the opened handle for both type checks and reads.
use super::{Git, Result, io};
use meerkat_protocol::view::{
    MAX_BROWSE_TEXT_BYTES, MAX_WORKSPACE_FILES, WorkspaceEntry, workspace_browse_path,
    workspace_entry_name,
};
use std::{fs::File, io::Read, path::Path, time::Duration};

fn validate(path: &str, root: bool) -> Result<()> {
    if workspace_browse_path(path, root) {
        Ok(())
    } else {
        Err("Expected a literal project-relative path".into())
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};
    use std::io;

    pub(super) fn handle(root: &Path, path: &str, directory: bool) -> io::Result<File> {
        let common =
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
        let mut fd = open("/", common | OFlags::DIRECTORY, Mode::empty())?;
        if !root.is_absolute() {
            return Err(io::Error::other("Expected a canonical project root"));
        }
        for part in root.components() {
            if let std::path::Component::Normal(name) = part {
                fd = openat(fd, name, common | OFlags::DIRECTORY, Mode::empty())?;
            }
        }
        let mut parts = path.split('/').filter(|p| !p.is_empty()).peekable();
        while let Some(part) = parts.next() {
            let flags = if directory || parts.peek().is_some() {
                common | OFlags::DIRECTORY
            } else {
                common
            };
            let checked = statat(&fd, part, AtFlags::SYMLINK_NOFOLLOW)?;
            if !matches!(
                FileType::from_raw_mode(checked.st_mode),
                FileType::Directory | FileType::RegularFile
            ) {
                return Err(io::Error::other("Select a regular file or directory"));
            }
            // Some filesystems fold more than ASCII case when resolving ".git".
            // Compare the actual opened inode against the metadata entry in its parent.
            let child = openat(&fd, part, flags, Mode::empty())?;
            if let Ok(metadata) = statat(&fd, ".git", AtFlags::SYMLINK_NOFOLLOW) {
                let opened = rustix::fs::fstat(&child)?;
                if (opened.st_dev, opened.st_ino) == (metadata.st_dev, metadata.st_ino) {
                    return Err(io::Error::other("Project Git metadata cannot be browsed"));
                }
            }
            fd = child;
        }
        Ok(File::from(fd))
    }

    pub(super) fn entries(root: &Path, path: &str) -> Result<Vec<WorkspaceEntry>> {
        let fd = handle(root, path, true).map_err(super::io)?;
        let dir = Dir::read_from(&fd).map_err(|e| e.to_string())?;
        let mut entries = Vec::new();
        for (index, item) in dir.enumerate() {
            if index >= MAX_WORKSPACE_FILES + 2 {
                return Err("Directory exceeds the entry limit".into());
            }
            let entry = item.map_err(|e| e.to_string())?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if !workspace_entry_name(name) {
                continue;
            }
            let stat = match statat(&fd, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(rustix::io::Errno::NOENT) => continue,
                Err(error) => return Err(error.to_string()),
            };
            let kind = FileType::from_raw_mode(stat.st_mode);
            if matches!(kind, FileType::RegularFile | FileType::Directory) {
                entries.push(WorkspaceEntry {
                    name: name.into(),
                    directory: kind == FileType::Directory,
                });
            }
        }
        Ok(entries)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        io,
        os::windows::fs::OpenOptionsExt,
        path::PathBuf,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    };

    // Hold each directory without delete/write sharing until its child has been opened.
    // This pins the checked name and prevents junction replacement during enumeration.
    fn open_component(path: &Path, directory: bool) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let meta = file.metadata()?;
        if super::super::redirects_transfer(&meta) || (directory && !meta.is_dir()) {
            return Err(io::Error::other(
                "Cannot browse through a link or reparse point",
            ));
        }
        Ok(file)
    }
    fn handles(root: &Path, path: &str, directory: bool) -> io::Result<(PathBuf, Vec<File>)> {
        let mut guards = Vec::new();
        let mut current = root.to_owned();
        for part in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
            guards.push(open_component(part, true)?);
        }
        let mut parts = path.split('/').filter(|p| !p.is_empty()).peekable();
        while let Some(name) = parts.next() {
            current.push(name);
            guards.push(open_component(
                &current,
                directory || parts.peek().is_some(),
            )?);
            // Expand short-name aliases while the checked directories are pinned.
            if current
                .canonicalize()?
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
            {
                return Err(io::Error::other("Project Git metadata cannot be browsed"));
            }
        }
        Ok((current, guards))
    }
    pub(super) fn handle(root: &Path, path: &str, directory: bool) -> io::Result<File> {
        handles(root, path, directory)?
            .1
            .pop()
            .ok_or_else(|| io::Error::other("Missing root"))
    }
    pub(super) fn entries(root: &Path, path: &str) -> Result<Vec<WorkspaceEntry>> {
        let (dir, _guards) = handles(root, path, true).map_err(super::io)?;
        let mut entries = Vec::new();
        for (index, item) in fs::read_dir(dir).map_err(super::io)?.enumerate() {
            if index >= MAX_WORKSPACE_FILES {
                return Err("Directory exceeds the entry limit".into());
            }
            let entry = item.map_err(super::io)?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !workspace_entry_name(&name) {
                continue;
            }
            let meta = entry.metadata().map_err(super::io)?;
            if !super::super::redirects_transfer(&meta) && (meta.is_file() || meta.is_dir()) {
                entries.push(WorkspaceEntry {
                    name,
                    directory: meta.is_dir(),
                });
            }
        }
        Ok(entries)
    }
}

pub(crate) fn directory(root: &Path, path: &str) -> Result<Vec<WorkspaceEntry>> {
    validate(path, true)?;
    let mut entries = platform::entries(root, path)?;
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

fn text(bytes: Vec<u8>) -> Result<String> {
    if bytes.len() > MAX_BROWSE_TEXT_BYTES {
        return Err("Preview exceeds the 256 KiB limit".into());
    }
    if bytes.contains(&0) {
        return Err("Binary file cannot be previewed".into());
    }
    String::from_utf8(bytes).map_err(|_| "Preview requires UTF-8 text".into())
}

struct Version {
    text: String,
    mode: &'static str,
}

fn working_file(root: &Path, path: &str) -> Result<Option<Version>> {
    validate(path, false)?;
    let file = match platform::handle(root, path, false) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    let meta = file.metadata().map_err(io)?;
    if !meta.is_file() {
        return Err("Select a regular file".into());
    }
    if meta.len() > MAX_BROWSE_TEXT_BYTES as u64 {
        return Err("Preview exceeds the 256 KiB limit".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BROWSE_TEXT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o100 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    Ok(Some(Version {
        text: text(bytes)?,
        mode: if executable { "100755" } else { "100644" },
    }))
}

pub(crate) fn preview(root: &Path, path: &str) -> Result<String> {
    working_file(root, path)?
        .map(|file| file.text)
        .ok_or_else(|| "File no longer exists".into())
}

fn git_version(git: &Git, entry: &[u8], index: bool) -> Result<Option<Version>> {
    if entry.is_empty() {
        return Ok(None);
    }
    let record = entry.strip_suffix(&[0]).ok_or("Invalid Git file entry")?;
    if record.contains(&0) {
        return Err("Resolve the file's index conflict to preview its diff".into());
    }
    let tab = record
        .iter()
        .position(|b| *b == b'\t')
        .ok_or("Invalid Git file entry")?;
    let fields: Vec<_> = super::utf8(&record[..tab])?.split(' ').collect();
    let (mode, id) = match fields.as_slice() {
        [mode, id, "0"] if index => (*mode, *id),
        [mode, "blob", id] if !index => (*mode, *id),
        _ => return Err("Select a regular file without index conflicts".into()),
    };
    let mode = match mode {
        "100644" => "100644",
        "100755" => "100755",
        _ => return Err("Select a regular file".into()),
    };
    let size: usize = git
        .line(["cat-file", "-s", id])?
        .parse()
        .map_err(|_| "Invalid Git blob size")?;
    if size > MAX_BROWSE_TEXT_BYTES {
        return Err("Preview exceeds the 256 KiB limit".into());
    }
    Ok(Some(Version {
        text: text(git.bytes(["cat-file", "blob", id])?)?,
        mode,
    }))
}

fn diff_section(
    before: Option<&Version>,
    after: Option<&Version>,
    path: &str,
    title: &str,
) -> String {
    let old = before.map_or("", |v| v.text.as_str());
    let new = after.map_or("", |v| v.text.as_str());
    if old == new && before.map(|v| v.mode) == after.map(|v| v.mode) {
        return String::new();
    }
    let mut section = format!("{title}\n");
    match (before, after) {
        (None, Some(v)) => section.push_str(&format!("new file mode {}\n", v.mode)),
        (Some(v), None) => section.push_str(&format!("deleted file mode {}\n", v.mode)),
        (Some(a), Some(b)) if a.mode != b.mode => {
            section.push_str(&format!("old mode {}\nnew mode {}\n", a.mode, b.mode))
        }
        _ => {}
    }
    let changes = similar::TextDiff::configure()
        .timeout(Duration::from_millis(150))
        .diff_lines(old, new);
    let a = before.map_or_else(|| "/dev/null".into(), |_| format!("a/{path}"));
    let b = after.map_or_else(|| "/dev/null".into(), |_| format!("b/{path}"));
    section.push_str(&changes.unified_diff().header(&a, &b).to_string());
    section
}

pub(crate) fn diff(root: &Path, path: &str) -> Result<String> {
    let mut working = working_file(root, path)?;
    let git = Git::metadata(root)?;
    // Read Git's two snapshots by blob ID. Working-tree bytes come only from the
    // checked file handle, including when the index and working tree diverge.
    let head = git.optional(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
    let committed = if head.is_empty() {
        None
    } else {
        git_version(
            &git,
            &git.bytes(["ls-tree", "-z", "HEAD", "--", path])?,
            false,
        )?
    };
    let index = git_version(
        &git,
        &git.bytes(["ls-files", "--stage", "-z", "--", path])?,
        true,
    )?;
    if let (Some(working), Some(index)) = (&mut working, &index)
        && git.optional(["config", "--bool", "--get", "core.fileMode"])? == b"false\n"
    {
        working.mode = index.mode;
    }
    if committed.is_none() && index.is_none() && working.is_none() {
        return Err("File no longer exists".into());
    }
    let lines = [&working, &index, &committed]
        .into_iter()
        .flatten()
        .map(|v| v.text.lines().count())
        .sum::<usize>();
    if lines > 32_768 {
        return Err("Diff exceeds the 32768-line limit".into());
    }
    let mut patch = diff_section(committed.as_ref(), index.as_ref(), path, "Staged changes");
    let unstaged = diff_section(
        index.as_ref(),
        working.as_ref(),
        path,
        "Working tree changes",
    );
    if !patch.is_empty() && !unstaged.is_empty() {
        patch.push('\n');
    }
    patch.push_str(&unstaged);
    text(patch.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn browse_bounds_entries_and_regular_utf8_content() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join("folder/text"), "hello\n").unwrap();
        fs::write(root.join("binary"), [0, 1]).unwrap();
        fs::write(root.join("encoding"), [0xff]).unwrap();
        fs::write(root.join("large"), vec![b'a'; MAX_BROWSE_TEXT_BYTES + 1]).unwrap();
        assert!(
            directory(&root, "")
                .unwrap()
                .iter()
                .all(|e| e.name != ".git")
        );
        assert_eq!(
            directory(&root, "folder").unwrap(),
            [WorkspaceEntry {
                name: "text".into(),
                directory: false
            }]
        );
        assert_eq!(preview(&root, "folder/text").unwrap(), "hello\n");
        for path in [
            "folder",
            "binary",
            "encoding",
            "large",
            "../etc",
            ".GiT/config",
            "/absolute",
            "C:/root",
            "CON.txt",
            "GIT~1/config",
        ] {
            assert!(preview(&root, path).is_err(), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, root.join("link")).unwrap();
            assert!(
                Command::new("mkfifo")
                    .arg(root.join("pipe"))
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(preview(&root, "link/folder/text").is_err());
            assert!(directory(&root, "link").is_err());
            assert!(preview(&root, "pipe").is_err());
            assert!(
                directory(&root, "")
                    .unwrap()
                    .iter()
                    .all(|e| e.name != "link" && e.name != "pipe")
            );
        }
    }

    #[test]
    fn browse_diff_covers_unborn_staged_modified_deleted_and_clean() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    .args([
                        "-c",
                        "user.name=Test",
                        "-c",
                        "user.email=test@example.invalid",
                        "-c",
                        "commit.gpgSign=false",
                        "-c",
                        &format!("core.hooksPath={}", super::super::NULL)
                    ])
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        let name = "test file";
        fs::write(root.join(name), "original\n").unwrap();
        assert!(diff(&root, name).unwrap().contains("+original"));
        git(&["add", "--", name]);
        git(&["commit", "-qm", "initial"]);
        assert_eq!(diff(&root, name).unwrap(), "");
        fs::write(root.join(name), "staged\n").unwrap();
        git(&["add", "--", name]);
        fs::write(root.join(name), "working\n").unwrap();
        let patch = diff(&root, name).unwrap();
        assert!(patch.contains("-original") && patch.contains("+working"));
        fs::write(root.join(name), "original\n").unwrap();
        let reverted = diff(&root, name).unwrap();
        assert!(reverted.contains("Staged changes") && reverted.contains("+staged"));
        assert!(reverted.contains("Working tree changes") && reverted.contains("+original"));
        fs::write(root.join("new-file"), "").unwrap();
        git(&["add", "--", "new-file"]);
        fs::remove_file(root.join("new-file")).unwrap();
        let staged_deleted = diff(&root, "new-file").unwrap();
        assert!(staged_deleted.contains("new file mode 100644"));
        assert!(staged_deleted.contains("deleted file mode 100644"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            git(&["config", "core.fileMode", "true"]);
            fs::write(root.join(name), "staged\n").unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o755)).unwrap();
            let mode_only = diff(&root, name).unwrap();
            assert!(mode_only.contains("old mode 100644\nnew mode 100755"));
        }
        fs::remove_file(root.join(name)).unwrap();
        let patch = diff(&root, name).unwrap();
        assert!(patch.contains("+++ /dev/null") && patch.contains("-original"));
    }
}
