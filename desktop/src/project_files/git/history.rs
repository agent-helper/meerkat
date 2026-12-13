//! Commit history is anchored to the HEAD observed when the first page opens.
use super::{Patch, bounded_output, check_path, command, git_path, invalid, path_from_git, run};
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const PAGE_SIZE: usize = 40;

#[derive(Clone)]
pub(crate) struct Commit {
    pub(crate) id: String,
    pub(crate) subject: String,
    pub(crate) author: String,
    pub(crate) date: String,
}

pub(crate) struct Page {
    pub(crate) head: Option<String>,
    pub(crate) commits: Vec<Commit>,
    pub(crate) more: bool,
}

fn object_id(id: &str) -> io::Result<&str> {
    if matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(invalid())
    }
}

fn read_records(command: Command) -> io::Result<Vec<u8>> {
    bounded_output(command, false)?.ok_or_else(|| io::Error::other("Git result exceeds 256 KiB"))
}

pub(crate) fn page(root: &Path, anchor: Option<&str>, offset: usize) -> io::Result<Page> {
    let head = match anchor {
        Some(id) => object_id(id)?.to_owned(),
        None => {
            let result = command(root)?
                .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
                .output()?;
            if result.status.code() == Some(1) {
                return Ok(Page {
                    head: None,
                    commits: vec![],
                    more: false,
                });
            }
            if !result.status.success() {
                return Err(super::failure(result.status, &result.stderr));
            }
            object_id(String::from_utf8_lossy(&result.stdout).trim())?.to_owned()
        }
    };
    let mut cmd = command(root)?;
    cmd.args([
        "log",
        "--no-show-signature",
        "-z",
        "--format=%H%x00%an%x00%as%x00%s",
    ])
    .arg(format!("--skip={offset}"))
    .arg(format!("--max-count={}", PAGE_SIZE + 1))
    .arg(&head);
    // A registered subdirectory must see only commits touching its own files.
    let prefix = run(command(root)?.args(["rev-parse", "--show-prefix"]))?;
    if !matches!(prefix.as_slice(), b"\n" | b"\r\n") {
        cmd.args(["--", "."]);
    }
    let raw = read_records(cmd)?;
    let mut fields = raw.split(|byte| *byte == 0).peekable();
    let mut commits = Vec::new();
    while let Some(id) = fields.next() {
        if id.is_empty() && fields.peek().is_none() {
            break;
        }
        let mut next = || {
            fields
                .next()
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .ok_or_else(invalid)
        };
        commits.push(Commit {
            id: object_id(std::str::from_utf8(id).map_err(|_| invalid())?)?.to_owned(),
            author: next()?,
            date: next()?,
            subject: next()?,
        });
    }
    let more = commits.len() > PAGE_SIZE;
    commits.truncate(PAGE_SIZE);
    Ok(Page {
        head: Some(head),
        commits,
        more,
    })
}

fn show(root: &Path) -> io::Result<Command> {
    let mut cmd = command(root)?;
    cmd.args([
        "show",
        "--format=",
        "--no-show-signature",
        "--diff-merges=first-parent",
        "--root",
        "--no-renames",
        "--no-color",
        "--relative",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
    ]);
    Ok(cmd)
}

pub(crate) fn files(root: &Path, id: &str) -> io::Result<Vec<(char, PathBuf)>> {
    let mut cmd = show(root)?;
    cmd.args(["--name-status", "-z", object_id(id)?, "--", "."]);
    let raw = read_records(cmd)?;
    let mut fields = raw.split(|byte| *byte == 0).peekable();
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        if status.is_empty() && fields.peek().is_none() {
            break;
        }
        let [status] = status else {
            return Err(invalid());
        };
        let path = path_from_git(fields.next().ok_or_else(invalid)?)?;
        check_path(&path)?;
        files.push((char::from(*status), path));
    }
    Ok(files)
}

pub(crate) fn diff(root: &Path, id: &str, path: &Path) -> io::Result<Patch> {
    check_path(path)?;
    let mut cmd = show(root)?;
    cmd.args(["--patch", object_id(id)?, "--"])
        .arg(git_path(path, true));
    Ok(match bounded_output(cmd, false)? {
        Some(raw) => Patch::Text(String::from_utf8_lossy(&raw).into_owned()),
        None => Patch::TooLarge,
    })
}
