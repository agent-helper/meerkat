//! Meerkat-created git worktrees: the records, the mapping from a worktree
//! directory back to its main checkout, and the note that tells the Agent where it runs.
//! Pure data and metadata checks; git itself runs only in [`git`], off the Host's thread.
use crate::agent_history::project_key;
use crate::runtime::Provider;
use crate::storage::{self, sql};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub mod git;

pub const FILE: &str = storage::FILE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordState {
    Creating,
    Ready,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub provider: Provider,
    pub session_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    /// The worktree checkout directory (`<root>/<id>/<main dir name>`).
    pub path: String,
    /// The main checkout this worktree was created from.
    pub main: String,
    /// The project's location relative to `main`; empty when the project is the repository root.
    pub sub: String,
    pub branch: String,
    pub created_ms: u64,
    pub state: RecordState,
    pub owner: Option<Owner>,
}

impl Record {
    /// The directory a session in this worktree runs in: `path` joined with `sub`.
    pub fn cwd(&self) -> PathBuf {
        if self.sub.is_empty() {
            PathBuf::from(&self.path)
        } else {
            Path::new(&self.path).join(&self.sub)
        }
    }
}

/// A worktree still being created, or whose creation failed, as the pending session sees it.
#[derive(Clone, Debug, PartialEq)]
pub enum WorktreePending {
    Creating,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktrees {
    records: Vec<Record>,
}

impl Worktrees {
    pub fn load(path: &Path) -> Result<Self, String> {
        storage::read(path, |tx| {
            let mut select = tx.prepare(
                "SELECT id, path, main, sub, branch, created_ms, state, owner_provider, owner_session_id
                 FROM worktrees ORDER BY position",
            ).map_err(sql)?;
            let mut records = Vec::new();
            let mut rows = select.query([]).map_err(sql)?;
            while let Some(row) = rows.next().map_err(sql)? {
                let state: String = row.get(6).map_err(sql)?;
                let state = match state.as_str() {
                    "creating" => RecordState::Creating,
                    "ready" => RecordState::Ready,
                    "removed" => RecordState::Removed,
                    _ => return Err(format!("Invalid worktree state: {state}")),
                };
                let owner = match row.get::<_, Option<String>>(7).map_err(sql)? {
                    Some(label) => {
                        let provider = match label.as_str() {
                            "Claude" => Provider::Claude,
                            "Codex" => Provider::Codex,
                            "Antigravity" => Provider::Antigravity,
                            _ => {
                                return Err(format!("Invalid worktree owner provider: {label}"));
                            }
                        };
                        Some(Owner {
                            provider,
                            session_id: row.get(8).map_err(sql)?,
                        })
                    }
                    None => None,
                };
                records.push(Record {
                    id: row.get(0).map_err(sql)?,
                    path: row.get(1).map_err(sql)?,
                    main: row.get(2).map_err(sql)?,
                    sub: row.get(3).map_err(sql)?,
                    branch: row.get(4).map_err(sql)?,
                    created_ms: row
                        .get::<_, String>(5)
                        .map_err(sql)?
                        .parse()
                        .map_err(|e| format!("Invalid worktree creation time: {e}"))?,
                    state,
                    owner,
                });
            }
            Ok(Self { records })
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        storage::write(path, |tx| {
            tx.execute("DELETE FROM worktrees", []).map_err(sql)?;
            let mut insert = tx.prepare(
                "INSERT INTO worktrees
                 (position, id, path, main, sub, branch, created_ms, state, owner_provider, owner_session_id)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            ).map_err(sql)?;
            for (position, record) in (0_i64..).zip(&self.records) {
                let state = match record.state {
                    RecordState::Creating => "creating",
                    RecordState::Ready => "ready",
                    RecordState::Removed => "removed",
                };
                let owner = record.owner.as_ref();
                insert
                    .execute(rusqlite::params![
                        position,
                        record.id,
                        record.path,
                        record.main,
                        record.sub,
                        record.branch,
                        record.created_ms.to_string(),
                        state,
                        owner.map(|owner| owner.provider.label()),
                        owner.map(|owner| &owner.session_id)
                    ])
                    .map_err(sql)?;
            }
            Ok(())
        })
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn insert(&mut self, record: Record) {
        self.records.push(record);
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Record> {
        self.records.iter_mut().find(|r| r.id == id)
    }

    /// Drops the record; `false` when there was none.
    pub fn forget(&mut self, id: &str) -> bool {
        let before = self.records.len();
        self.records.retain(|r| r.id != id);
        self.records.len() != before
    }

    /// The record whose `path` is `cwd` or contains it, on a path-separator boundary.
    pub fn find(&self, cwd: &str) -> Option<&Record> {
        self.records
            .iter()
            .find(|r| rest_under(&r.path, cwd).is_some())
    }

    /// The same place in the main checkout: `main` plus whatever follows the worktree `path`.
    pub fn mapped(&self, cwd: &str) -> Option<String> {
        self.records.iter().find_map(|r| {
            let rest = rest_under(&r.path, cwd)?;
            Some(format!("{}{rest}", project_key(&r.main)))
        })
    }

    pub fn plan(&self, root: &Path, project: &Path, now_ms: u64) -> Option<Record> {
        self.plan_with(root, project, now_ms, random_ids())
    }

    /// Allocates the first id of `ids` that no record uses and whose `root/<id>` is free.
    fn plan_with(
        &self,
        root: &Path,
        project: &Path,
        now_ms: u64,
        mut ids: impl Iterator<Item = u16>,
    ) -> Option<Record> {
        let main = repo_root(project)?;
        let id = ids.find_map(|n| {
            let id = format!("{n:04x}");
            let taken = self.records.iter().any(|r| r.id == id) || root.join(&id).exists();
            (!taken).then_some(id)
        })?;
        let sub = project
            .strip_prefix(&main)
            .ok()?
            .to_string_lossy()
            .into_owned();
        let name = main.file_name()?;
        Some(Record {
            path: root.join(&id).join(name).to_string_lossy().into_owned(),
            main: main.to_string_lossy().into_owned(),
            sub,
            branch: format!("meerkat/{id}"),
            id,
            created_ms: now_ms,
            state: RecordState::Creating,
            owner: None,
        })
    }
}

/// What follows `base` in `cwd` (empty, or starting with a separator) when `cwd` is `base` or
/// below it; `/w/ab12/application` is not under `/w/ab12/app`.
fn rest_under<'a>(base: &str, cwd: &'a str) -> Option<&'a str> {
    let base = project_key(base);
    let cwd = project_key(cwd);
    let rest = cwd.strip_prefix(base)?;
    (rest.is_empty() || rest.starts_with(['/', '\\']) || base.ends_with(['/', '\\']))
        .then_some(rest)
}

/// Endless 16-bit ids from the standard library's randomly keyed hasher and the clock.
fn random_ids() -> impl Iterator<Item = u16> {
    use std::hash::{BuildHasher, Hasher};
    let state = std::collections::hash_map::RandomState::new();
    let mut counter = 0u64;
    std::iter::from_fn(move || {
        let mut hasher = state.build_hasher();
        hasher.write_u64(counter);
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        counter += 1;
        Some(hasher.finish() as u16)
    })
}

/// `cwd` itself or the nearest ancestor holding `.git` (a directory, or a file in a worktree).
pub fn repo_root(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .find(|dir| dir.join(".git").symlink_metadata().is_ok())
        .map(Path::to_path_buf)
}

/// The repository of project folder `cwd`, as [`repo_root`] finds it; none without a project
/// (`""`) or for a relative path, which would be looked up from the process's own folder.
pub fn project_repo(cwd: &str) -> Option<PathBuf> {
    let path = Path::new(cwd);
    if path.is_absolute() {
        repo_root(path)
    } else {
        None
    }
}

/// Where removing a worktree stands, as the management page shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Removal {
    Running,
    Done { branch_kept: bool },
    Failed(git::RemoveError),
}

/// Ids of the records whose `path` still exists.
pub fn present(records: &[Record]) -> BTreeSet<String> {
    records
        .iter()
        .filter(|r| Path::new(&r.path).exists())
        .map(|r| r.id.clone())
        .collect()
}

/// The English note given to the Agent at start; the paths in its commands are quoted for
/// the shell.
pub fn note(record: &Record) -> String {
    let (path, branch, main) = (&record.path, &record.branch, &record.main);
    let (shell_path, shell_main) = (shell_quoted(path), shell_quoted(main));
    format!(
        "This session runs in a git worktree at {path}, on branch {branch}, created from the repository at {main}.\n\
Commit your work on this branch. To bring it into the main checkout, run git there (git -C {shell_main} ...).\n\
To delete this worktree, run `git -C {shell_main} worktree remove {shell_path}`, then `git -C {shell_main} branch -d {branch}`: git deletes the branch only if it is merged, and otherwise keeps it with its commits.\n\
Deleting the worktree removes this session's working directory; the session cannot continue afterwards."
    )
}

/// `text` in single quotes, as a POSIX shell reads it back.
fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, path: &str, main: &str, state: RecordState) -> Record {
        Record {
            id: id.into(),
            path: path.into(),
            main: main.into(),
            sub: String::new(),
            branch: format!("meerkat/{id}"),
            created_ms: 7,
            state,
            owner: None,
        }
    }

    #[test]
    fn load_of_a_missing_file_is_empty_and_save_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let legacy = dir.path().join("worktrees.json");
        std::fs::write(&legacy, b"unused").unwrap();
        assert_eq!(Worktrees::load(&file).unwrap(), Worktrees::default());
        let mut list = Worktrees::default();
        list.insert(record("ab12", "/w/ab12/app", "/p/app", RecordState::Ready));
        let mut second = record("cd34", "/w/cd34/app", "/p/app", RecordState::Creating);
        second.sub = "ios".into();
        second.owner = Some(Owner {
            provider: Provider::Claude,
            session_id: "s1".into(),
        });
        second.created_ms = u64::MAX;
        list.insert(second);
        list.save(&file).unwrap();
        assert_eq!(Worktrees::load(&file).unwrap(), list);
        assert_eq!(std::fs::read(&legacy).unwrap(), b"unused");
    }

    #[test]
    fn find_and_mapped_follow_the_worktree_path() {
        let mut list = Worktrees::default();
        list.insert(record("ab12", "/w/ab12/app", "/p/app", RecordState::Ready));
        assert_eq!(
            list.mapped("/w/ab12/app/ios").as_deref(),
            Some("/p/app/ios")
        );
        assert_eq!(list.mapped("/w/ab12/app").as_deref(), Some("/p/app"));
        assert_eq!(list.mapped("/w/ab12/application"), None);
        assert!(list.find("/w/ab12/app").is_some());
        assert!(list.find("/w/ab12/app/").is_some());
        assert!(list.find("/w/ab12/application").is_none());
        assert_eq!(
            list.mapped(r"/w/ab12/app\ios").as_deref(),
            Some(r"/p/app\ios")
        );
    }

    #[test]
    fn plan_puts_a_subdirectory_project_at_the_same_place() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("ios")).unwrap();
        let root = dir.path().join("w");
        let plan = Worktrees::default()
            .plan(&root, &repo.join("ios"), 5)
            .unwrap();
        assert_eq!(plan.sub, "ios");
        assert_eq!(plan.branch, format!("meerkat/{}", plan.id));
        assert_eq!(
            plan.path,
            root.join(&plan.id).join("repo").to_string_lossy()
        );
        assert_eq!(plan.main, repo.to_string_lossy());
        assert_eq!(plan.state, RecordState::Creating);
        assert_eq!(plan.created_ms, 5);
        assert_eq!(plan.id.len(), 4);
        assert!(plan.id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        let outside = dir.path().join("plain");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(Worktrees::default().plan(&root, &outside, 5).is_none());
    }

    #[test]
    fn plan_skips_ids_already_taken() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let root = dir.path().join("w");
        std::fs::create_dir_all(root.join("cd34")).unwrap();
        let mut list = Worktrees::default();
        list.insert(record(
            "ab12",
            "/w/ab12/repo",
            "/p/repo",
            RecordState::Ready,
        ));
        let plan = list
            .plan_with(&root, &repo, 1, [0xab12, 0xcd34, 0x0001].into_iter())
            .unwrap();
        assert_eq!(plan.id, "0001");
        assert_eq!(plan.sub, "");
    }

    #[test]
    fn repo_root_accepts_a_git_file() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("a/b")).unwrap();
        std::fs::write(repo.join(".git"), "gitdir: elsewhere\n").unwrap();
        assert_eq!(repo_root(&repo.join("a/b")), Some(repo.clone()));
        assert_eq!(repo_root(&repo), Some(repo));
    }

    #[test]
    fn present_checks_the_path_exists() {
        let dir = tempfile::tempdir().unwrap();
        let there = record(
            "0001",
            &dir.path().to_string_lossy(),
            "/m",
            RecordState::Ready,
        );
        let gone = record("0002", "/definitely/not/here", "/m", RecordState::Ready);
        assert_eq!(
            present(&[there, gone]),
            BTreeSet::from(["0001".to_string()])
        );
    }

    #[test]
    fn forget_and_cwd() {
        let mut list = Worktrees::default();
        let mut r = record("0001", "/w/0001/app", "/p/app", RecordState::Ready);
        assert_eq!(r.cwd(), PathBuf::from("/w/0001/app"));
        r.sub = "ios".into();
        assert_eq!(r.cwd(), PathBuf::from("/w/0001/app/ios"));
        list.insert(r);
        assert!(list.get_mut("0001").is_some());
        assert!(list.forget("0001"));
        assert!(!list.forget("0001"));
    }

    #[test]
    fn note_names_the_path_branch_and_main() {
        let r = record("ab12", "/w/ab12/my app", "/p/my app", RecordState::Ready);
        let expected = "This session runs in a git worktree at /w/ab12/my app, on branch meerkat/ab12, created from the repository at /p/my app.\n\
Commit your work on this branch. To bring it into the main checkout, run git there (git -C '/p/my app' ...).\n\
To delete this worktree, run `git -C '/p/my app' worktree remove '/w/ab12/my app'`, then `git -C '/p/my app' branch -d meerkat/ab12`: git deletes the branch only if it is merged, and otherwise keeps it with its commits.\n\
Deleting the worktree removes this session's working directory; the session cannot continue afterwards.";
        assert_eq!(note(&r), expected);
    }

    #[test]
    fn note_quotes_a_quote_in_a_path_for_the_shell() {
        let r = record("ab12", "/w/ab12/it's", "/p/it's", RecordState::Ready);
        assert!(note(&r).contains(r"`git -C '/p/it'\''s' worktree remove '/w/ab12/it'\''s'`"));
    }
}
