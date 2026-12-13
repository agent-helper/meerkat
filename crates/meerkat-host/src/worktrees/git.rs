//! Blocking git calls for worktree creation and removal. Meant for a background thread; holds no
//! Host state. Decisions rest on exit codes and `--porcelain` output, never on error text.
use super::Record;
use crate::runtime::{SearchPaths, login_env};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq)]
pub enum CreateError {
    Taken,
    Git(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Removed {
    pub branch_kept: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RemoveError {
    Busy,
    Dirty(String),
    Unknown(String),
    Git(String),
}

pub struct Git {
    exe: PathBuf,
    env: Arc<login_env::Env>,
}

pub fn locate() -> Result<Git, String> {
    let paths = SearchPaths::system();
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    paths
        .path
        .iter()
        .chain(&paths.install_dirs)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .map(|exe| Git {
            exe,
            env: login_env::current(),
        })
        .ok_or_else(|| "git was not found".to_owned())
}

fn stderr_text(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if text.is_empty() {
        format!("git exited with {}", output.status)
    } else {
        text
    }
}

/// Compare paths robustly (`/var` vs `/private/var`): canonicalize when the path exists,
/// otherwise canonicalize the parent.
fn normalize(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    match (
        path.parent().and_then(|p| p.canonicalize().ok()),
        path.file_name(),
    ) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

impl Git {
    fn run<I, S>(&self, dir: &Path, args: I) -> Result<Output, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = Command::new(&self.exe);
        command
            .envs(&*self.env)
            .env("LC_ALL", "C")
            .arg("-C")
            .arg(dir)
            .args(args);
        // The Host runs without a console on Windows: git must not open a window of its own.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        command
            .output()
            .map_err(|error| format!("could not run git: {error}"))
    }

    /// This git without the user's or the system's git configuration, for tests.
    #[cfg(test)]
    pub(crate) fn without_user_config(mut self) -> Self {
        let mut env = (*self.env).clone();
        env.insert("GIT_CONFIG_GLOBAL".into(), "/dev/null".into());
        env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
        self.env = Arc::new(env);
        self
    }

    fn branch_exists(&self, main: &Path, branch: &str) -> Result<bool, String> {
        let output = self.run(
            main,
            [
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
        )?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(stderr_text(&output)),
        }
    }

    pub fn create(&self, record: &Record) -> Result<(), CreateError> {
        let main = Path::new(&record.main);
        let path = Path::new(&record.path);
        if self
            .branch_exists(main, &record.branch)
            .map_err(CreateError::Git)?
        {
            return Err(CreateError::Taken);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| CreateError::Git(format!("{}: {error}", parent.display())))?;
        }
        let output = self
            .run(
                main,
                [
                    OsStr::new("worktree"),
                    OsStr::new("add"),
                    OsStr::new("-b"),
                    OsStr::new(&record.branch),
                    path.as_os_str(),
                    OsStr::new("HEAD"),
                ],
            )
            .map_err(CreateError::Git)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(CreateError::Git(stderr_text(&output)))
        }
    }

    fn is_listed(&self, main: &Path, path: &Path) -> Result<bool, String> {
        let output = self.run(main, ["worktree", "list", "--porcelain"])?;
        if !output.status.success() {
            return Err(stderr_text(&output));
        }
        let wanted = normalize(path);
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .any(|listed| normalize(Path::new(listed)) == wanted))
    }

    pub fn remove(&self, record: &Record, force: bool) -> Result<Removed, RemoveError> {
        let main = Path::new(&record.main);
        let path = Path::new(&record.path);
        let listed = self.is_listed(main, path).map_err(RemoveError::Git)?;
        if !listed {
            let output = self
                .run(main, ["worktree", "prune"])
                .map_err(RemoveError::Git)?;
            if !output.status.success() {
                return Err(RemoveError::Git(stderr_text(&output)));
            }
            if path.exists() {
                return Err(RemoveError::Unknown(record.path.clone()));
            }
        } else {
            if !force {
                let output = self
                    .run(
                        path,
                        [
                            // Names as they are, not octal escapes, in the text shown.
                            "-c",
                            "core.quotePath=false",
                            "status",
                            "--porcelain",
                            "--untracked-files=normal",
                            "--ignore-submodules=none",
                        ],
                    )
                    .map_err(RemoveError::Git)?;
                if !output.status.success() {
                    return Err(RemoveError::Git(stderr_text(&output)));
                }
                if !output.stdout.iter().all(u8::is_ascii_whitespace) {
                    return Err(RemoveError::Dirty(
                        String::from_utf8_lossy(&output.stdout).into_owned(),
                    ));
                }
            }
            let mut args = vec![OsStr::new("worktree"), OsStr::new("remove")];
            if force {
                args.push(OsStr::new("--force"));
            }
            args.push(path.as_os_str());
            let output = self.run(main, args).map_err(RemoveError::Git)?;
            if !output.status.success() {
                return Err(RemoveError::Git(stderr_text(&output)));
            }
        }
        let branch_kept = if self
            .branch_exists(main, &record.branch)
            .map_err(RemoveError::Git)?
        {
            let output = self
                .run(main, ["branch", "-d", &record.branch])
                .map_err(RemoveError::Git)?;
            !output.status.success()
        } else {
            false
        };
        Ok(Removed { branch_kept })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::RecordState;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false", "-C"])
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn repo(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(&path).unwrap();
        git(&path, &["init", "-q"]);
        std::fs::write(path.join("a.txt"), "one").unwrap();
        git(&path, &["add", "a.txt"]);
        git(&path, &["commit", "-q", "-m", "init"]);
        path
    }

    fn record(root: &Path, main: &Path, id: &str) -> Record {
        Record {
            id: id.to_owned(),
            path: root.join(id).join("wt").to_string_lossy().into_owned(),
            main: main.to_string_lossy().into_owned(),
            sub: String::new(),
            branch: format!("meerkat/{id}"),
            created_ms: 0,
            state: RecordState::Creating,
            owner: None,
        }
    }

    fn tool() -> Git {
        locate().expect("git").without_user_config()
    }

    #[test]
    fn create_adds_a_branch_from_head_in_its_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        let rec = record(&dir.path().join("root"), &main, "ab12");
        tool().create(&rec).unwrap();
        let path = Path::new(&rec.path);
        assert!(path.is_dir());
        assert_eq!(
            git(path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "meerkat/ab12"
        );
        assert_eq!(
            git(path, &["rev-parse", "HEAD"]),
            git(&main, &["rev-parse", "HEAD"])
        );
    }

    #[test]
    fn create_refuses_a_taken_branch() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        git(&main, &["branch", "meerkat/ab12"]);
        let rec = record(&dir.path().join("root"), &main, "ab12");
        assert_eq!(tool().create(&rec), Err(CreateError::Taken));
    }

    #[test]
    fn create_from_a_detached_head_and_dirty_main() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        git(&main, &["checkout", "-q", "--detach"]);
        std::fs::write(main.join("a.txt"), "dirty").unwrap();
        let rec = record(&dir.path().join("root"), &main, "ab12");
        tool().create(&rec).unwrap();
        assert_eq!(
            std::fs::read_to_string(Path::new(&rec.path).join("a.txt")).unwrap(),
            "one"
        );
    }

    #[test]
    fn paths_with_spaces_and_chinese_work() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "my app 应用");
        let rec = record(&dir.path().join("root 根"), &main, "ab12");
        let tool = tool();
        tool.create(&rec).unwrap();
        assert!(Path::new(&rec.path).is_dir());
        tool.remove(&rec, false).unwrap();
        assert!(!Path::new(&rec.path).exists());
    }

    #[test]
    fn remove_refuses_uncommitted_changes_until_forced() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        let rec = record(&dir.path().join("root"), &main, "ab12");
        let tool = tool();
        tool.create(&rec).unwrap();
        std::fs::write(Path::new(&rec.path).join("new.txt"), "x").unwrap();
        assert!(matches!(
            tool.remove(&rec, false),
            Err(RemoveError::Dirty(_))
        ));
        assert!(Path::new(&rec.path).is_dir());
        assert!(tool.remove(&rec, true).is_ok());
        assert!(!Path::new(&rec.path).exists());
    }

    #[test]
    fn remove_keeps_an_unmerged_branch() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        let tool = tool();
        let rec = record(&dir.path().join("root"), &main, "ab12");
        tool.create(&rec).unwrap();
        let path = Path::new(&rec.path);
        std::fs::write(path.join("b.txt"), "x").unwrap();
        git(path, &["add", "b.txt"]);
        git(path, &["commit", "-q", "-m", "more"]);
        assert_eq!(tool.remove(&rec, false), Ok(Removed { branch_kept: true }));
        git(
            &main,
            &["show-ref", "--verify", "--quiet", "refs/heads/meerkat/ab12"],
        );

        let rec = record(&dir.path().join("root"), &main, "cd34");
        tool.create(&rec).unwrap();
        assert_eq!(tool.remove(&rec, false), Ok(Removed { branch_kept: false }));
        assert!(git(&main, &["branch", "--list", "meerkat/cd34"]).is_empty());
    }

    #[test]
    fn remove_never_deletes_a_directory_git_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        let rec = record(&dir.path().join("root"), &main, "ab12");
        std::fs::create_dir_all(&rec.path).unwrap();
        assert!(matches!(
            tool().remove(&rec, true),
            Err(RemoveError::Unknown(_))
        ));
        assert!(Path::new(&rec.path).is_dir());
    }

    #[test]
    fn dirty_check_names_files_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        let rec = record(&dir.path().join("root"), &main, "ab12");
        let tool = tool();
        tool.create(&rec).unwrap();
        std::fs::write(Path::new(&rec.path).join("新.txt"), "x").unwrap();
        let Err(RemoveError::Dirty(text)) = tool.remove(&rec, false) else {
            panic!("not dirty")
        };
        assert!(text.contains("新.txt"), "{text}");
    }

    #[test]
    fn dirty_check_ignores_status_config_hiding_untracked_files() {
        let dir = tempfile::tempdir().unwrap();
        let main = repo(dir.path(), "app");
        git(&main, &["config", "status.showUntrackedFiles", "no"]);
        let rec = record(&dir.path().join("root"), &main, "ab12");
        let tool = tool();
        tool.create(&rec).unwrap();
        std::fs::write(Path::new(&rec.path).join("new.txt"), "x").unwrap();
        assert!(matches!(
            tool.remove(&rec, false),
            Err(RemoveError::Dirty(_))
        ));
        assert!(Path::new(&rec.path).is_dir());
    }
}
