//! The Host's own project list: which directories count as projects,
//! and how sessions group under them.
use crate::agent_history::{self, Project, is_worktree, leaf, project_key};
use crate::host_core::same_dir;
use crate::storage::{self, sql};
use crate::worktrees::Worktrees;
// The Host's own uses; clients take it from `meerkat_presentation::paths`.
pub(crate) use meerkat_presentation::paths::plain_path;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const FILE: &str = storage::FILE;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ProjectList {
    paths: Vec<String>,
    names: BTreeMap<String, String>,
}

impl ProjectList {
    pub fn load(path: &Path) -> Result<Self, String> {
        storage::read(path, |tx| {
            let mut statement = tx
                .prepare("SELECT path, name FROM projects ORDER BY position")
                .map_err(sql)?;
            let mut rows = statement.query([]).map_err(sql)?;
            let mut list = Self::default();
            while let Some(row) = rows.next().map_err(sql)? {
                let path: String = row.get(0).map_err(sql)?;
                let name = row.get(1).map_err(sql)?;
                if !path.trim().is_empty() && !is_root(&path) {
                    list.add_named(&path, name);
                }
            }
            Ok(list)
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        storage::write(path, |tx| {
            tx.execute("DELETE FROM projects", []).map_err(sql)?;
            let mut insert = tx
                .prepare("INSERT INTO projects (position, path, name) VALUES (?, ?, ?)")
                .map_err(sql)?;
            for (position, path) in (0_i64..).zip(&self.paths) {
                if !path.trim().is_empty() && !is_root(path) {
                    insert
                        .execute(rusqlite::params![position, path, self.names.get(path)])
                        .map_err(sql)?;
                }
            }
            Ok(())
        })
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    pub(crate) fn names(&self) -> HashMap<String, String> {
        let mut names = names(
            self.paths()
                .iter()
                .filter(|path| !self.names.contains_key(*path)),
        );
        names.extend(self.names.clone());
        names
    }

    pub(crate) fn custom_names(&self) -> impl Iterator<Item = &str> {
        self.names.values().map(String::as_str)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.paths.iter().any(|p| same_dir(p, path))
    }

    /// Appends `path` without trailing separators; `false` when already listed.
    pub fn add(&mut self, path: &str) -> bool {
        self.add_named(path, None)
    }

    pub(crate) fn add_named(&mut self, path: &str, name: Option<String>) -> bool {
        if self.contains(path) {
            return false;
        }
        let path = project_key(path).to_owned();
        if let Some(name) = name {
            self.names.insert(path.clone(), name);
        }
        self.paths.push(path);
        true
    }

    /// `false` when `path` was not listed.
    pub fn remove(&mut self, path: &str) -> bool {
        let before = self.paths.len();
        self.paths.retain(|p| !same_dir(p, path));
        self.names.retain(|p, _| !same_dir(p, path));
        self.paths.len() != before
    }
}

/// Why a directory cannot be added as a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    Home,
    Root,
    Projectless,
    Worktree,
}

/// Whether `path` is `/` or a drive root (`C:\`), on either separator.
fn is_root(path: &str) -> bool {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let drive =
        trimmed.len() == 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.ends_with(':');
    trimmed.is_empty() || drive
}

/// What keeps `path` from being a project, if anything.
pub fn refusal(
    path: &str,
    home: Option<&Path>,
    documents: Option<&Path>,
    temp: &[PathBuf],
) -> Option<Refusal> {
    if path.trim().is_empty() {
        Some(Refusal::Empty)
    } else if home.is_some_and(|home| same_dir(path, &home.to_string_lossy())) {
        Some(Refusal::Home)
    } else if is_root(path) {
        Some(Refusal::Root)
    } else if crate::agent_chat::projectless(documents, temp, path) {
        Some(Refusal::Projectless)
    } else if is_worktree(project_key(path)) {
        Some(Refusal::Worktree)
    } else {
        None
    }
}

/// Where projects are imported from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectSource {
    Claude,
    Codex,
    Antigravity,
}

/// What an import found worth adding, and the candidates it left out, by why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub paths: Vec<String>,
    /// Listed already, or offered again.
    pub already_listed: usize,
    /// Not there, or not allowed as a project.
    pub unavailable: usize,
}

/// What became of a source's candidates once added to the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportCounts {
    pub added: usize,
    pub already_listed: usize,
    pub unavailable: usize,
}

/// What importing from one source came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportOutcome {
    pub source: ProjectSource,
    /// What became of its candidates, or why the source could not be read.
    pub result: Result<ImportCounts, String>,
}

/// The folders Claude Code has registered (the keys of `projects` in `~/.claude.json`).
pub fn claude_registered(claude_json: &Path) -> Result<Vec<String>, String> {
    let text = match std::fs::read_to_string(claude_json) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot read {}: {e}", claude_json.display())),
    };
    let config: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("Invalid {}: {e}", claude_json.display()))?;
    Ok(config["projects"]
        .as_object()
        .into_iter()
        .flat_map(|projects| projects.keys().cloned())
        .collect())
}

/// Keeps the `candidates` that can become projects: still there (`canonical` gives their
/// real path, `None` when missing), not refused, not listed, and once each.
pub fn screen(
    candidates: Vec<String>,
    listed: &ProjectList,
    home: Option<&Path>,
    documents: Option<&Path>,
    temp: &[PathBuf],
    canonical: impl Fn(&str) -> Option<String>,
) -> Imported {
    let mut seen = listed.clone();
    let mut imported = Imported {
        paths: Vec::new(),
        already_listed: 0,
        unavailable: 0,
    };
    for candidate in candidates {
        match canonical(&candidate) {
            Some(path) if refusal(&path, home, documents, temp).is_none() => {
                if seen.add(&path) {
                    imported.paths.push(project_key(&path).to_owned());
                } else {
                    imported.already_listed += 1;
                }
            }
            _ => imported.unavailable += 1,
        }
    }
    imported
}

/// The listed project `cwd` belongs to: a Meerkat worktree counts as its main checkout;
/// else the one project a worktree is named after, else
/// the longest project containing `cwd`. Both separators count, whatever the platform.
pub fn owner<'a>(cwd: &str, projects: &'a [String], worktrees: &Worktrees) -> Option<&'a str> {
    let mapped = worktrees.mapped(cwd);
    let key = project_key(mapped.as_deref().unwrap_or(cwd));
    if mapped.is_none() && is_worktree(key) {
        let name = leaf(key);
        let mut named = projects.iter().filter(|p| leaf(project_key(p)) == name);
        if let (Some(only), None) = (named.next(), named.next()) {
            return Some(only);
        }
    }
    projects
        .iter()
        .filter(|p| {
            let root = project_key(p);
            key.strip_prefix(root).is_some_and(|rest| {
                rest.is_empty() || root.ends_with(['/', '\\']) || rest.starts_with(['/', '\\'])
            })
        })
        .max_by_key(|p| project_key(p).len())
        .map(String::as_str)
}

/// Display name of each project, by path: its last component, widened while two read alike.
fn names<'a>(projects: impl IntoIterator<Item = &'a String>) -> HashMap<String, String> {
    let mut groups: Vec<Project> = projects
        .into_iter()
        .map(|path| Project {
            cwd: path.clone(),
            name: leaf(path),
            updated: SystemTime::UNIX_EPOCH,
            sessions: Vec::new(),
        })
        .collect();
    agent_history::widen_names(&mut groups);
    groups.into_iter().map(|g| (g.cwd, g.name)).collect()
}

/// Groups `(cwd, updated)` entries under the listed `projects`; `Project::sessions` holds
/// indices into the entries. Entries that are `projectless` or owned by no project go to
/// the trailing group with an empty `cwd`. With `empty`, projects without entries are
/// listed too, after the active ones.
pub fn group_by_list<'a>(
    entries: impl IntoIterator<Item = (&'a str, SystemTime)>,
    projects: &ProjectList,
    worktrees: &Worktrees,
    projectless: impl Fn(&str) -> bool,
    empty: bool,
) -> Vec<Project> {
    let names = projects.names();
    let projects = projects.paths();
    let mut groups: Vec<Project> = Vec::new();
    let mut slots = HashMap::<&str, usize>::new();
    let mut loose: Option<Project> = None;
    for (index, (cwd, updated)) in entries.into_iter().enumerate() {
        let owned = if projectless(cwd) {
            None
        } else {
            owner(cwd, projects, worktrees)
        };
        let group = match owned {
            Some(path) => {
                let slot = *slots.entry(path).or_insert_with(|| {
                    groups.push(Project {
                        cwd: path.to_owned(),
                        name: names[path].clone(),
                        updated,
                        sessions: Vec::new(),
                    });
                    groups.len() - 1
                });
                &mut groups[slot]
            }
            None => loose.get_or_insert_with(|| Project {
                cwd: String::new(),
                name: String::new(),
                updated,
                sessions: Vec::new(),
            }),
        };
        group.updated = group.updated.max(updated);
        group.sessions.push(index);
    }
    groups.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.cwd.cmp(&b.cwd)));
    if empty {
        let mut idle: Vec<Project> = projects
            .iter()
            .filter(|p| !slots.contains_key(p.as_str()))
            .map(|path| Project {
                cwd: path.clone(),
                name: names[path].clone(),
                updated: SystemTime::UNIX_EPOCH,
                sessions: Vec::new(),
            })
            .collect();
        idle.sort_by(|a, b| a.name.cmp(&b.name));
        groups.extend(idle);
    }
    groups.extend(loose);
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn list_round_trips_and_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let legacy = dir.path().join("projects.json");
        std::fs::write(&legacy, b"unused").unwrap();
        assert_eq!(ProjectList::load(&path).unwrap(), ProjectList::default());
        let mut list = ProjectList::default();
        assert!(list.add("/a/repo/"));
        assert_eq!(list.paths(), ["/a/repo"]);
        list.save(&path).unwrap();
        assert_eq!(ProjectList::load(&path).unwrap(), list);
        assert_eq!(std::fs::read(&legacy).unwrap(), b"unused");
    }

    #[test]
    fn load_normalizes_dedupes_and_drops_empty_and_root_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        ProjectList::load(&path).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        for (path, name) in [
            ("", None),
            ("/", None),
            (r"C:\", None),
            ("/z/", Some("custom")),
            ("/a/x/", None),
            ("/a/x", Some("duplicate")),
        ] {
            db.execute(
                "INSERT INTO projects (path, name) VALUES (?, ?)",
                rusqlite::params![path, name],
            )
            .unwrap();
        }
        let list = ProjectList::load(&path).unwrap();
        assert_eq!(list.paths(), ["/z", "/a/x"]);
        assert_eq!(list.names()["/z"], "custom");
        assert!(!list.custom_names().any(|name| name == "duplicate"));
    }

    #[test]
    fn add_dedupes_by_same_dir_and_remove_drops_it() {
        let mut list = ProjectList::default();
        assert!(list.add("/a/repo"));
        assert!(!list.add("/a/repo/"));
        assert!(list.contains("/a/repo/"));
        assert!(list.remove("/a/repo/"));
        assert!(!list.remove("/a/repo"));
        assert!(list.paths().is_empty());
    }

    #[test]
    fn refusal_names_what_cannot_be_a_project() {
        let home = Path::new("/Users/me");
        let docs = Path::new("/Users/me/Documents");
        let temp = [PathBuf::from("/private/tmp")];
        let check = |path| refusal(path, Some(home), Some(docs), &temp);
        assert_eq!(check(""), Some(Refusal::Empty));
        assert_eq!(check("/Users/me/"), Some(Refusal::Home));
        assert_eq!(check("/"), Some(Refusal::Root));
        assert_eq!(check("/private/tmp/x"), Some(Refusal::Projectless));
        assert_eq!(
            check("/Users/me/Documents/Meerkat/chat"),
            Some(Refusal::Projectless)
        );
        assert_eq!(
            check("/Users/me/.codex/worktrees/ab12/app"),
            Some(Refusal::Worktree)
        );
        assert_eq!(check("/Users/me/Projects"), None);
    }

    #[test]
    fn owner_respects_separator_boundaries() {
        let none = Worktrees::default();
        let list = ["/a/repo".to_owned(), "/a/repo/sub".to_owned()];
        assert_eq!(owner("/a/repo", &list, &none), Some("/a/repo"));
        assert_eq!(owner("/a/repo/src", &list, &none), Some("/a/repo"));
        assert_eq!(owner("/a/repo/sub/x", &list, &none), Some("/a/repo/sub"));
        assert_eq!(owner("/a/repo2", &list, &none), None);
    }

    #[test]
    fn owner_folds_a_worktree_into_the_one_project_of_its_name() {
        let none = Worktrees::default();
        let list = ["/a/app".to_owned()];
        assert_eq!(
            owner("/Users/me/.codex/worktrees/ab12/app", &list, &none),
            Some("/a/app")
        );
        let two = ["/a/app".to_owned(), "/b/app".to_owned()];
        assert_eq!(
            owner("/Users/me/.codex/worktrees/ab12/app", &two, &none),
            None
        );
    }

    fn meerkat_worktrees(main: &str) -> Worktrees {
        let mut worktrees = Worktrees::default();
        worktrees.insert(crate::worktrees::Record {
            id: "ab12".into(),
            path: "/w/ab12/app".into(),
            main: main.into(),
            sub: String::new(),
            branch: "meerkat/ab12".into(),
            created_ms: 0,
            state: crate::worktrees::RecordState::Ready,
            owner: None,
        });
        worktrees
    }

    #[test]
    fn a_meerkat_worktree_belongs_to_its_main_project() {
        let worktrees = meerkat_worktrees("/p/app");
        let list = ["/p/app".to_owned()];
        assert_eq!(owner("/w/ab12/app/ios", &list, &worktrees), Some("/p/app"));
        let nested = ["/p/app".to_owned(), "/p/app/ios".to_owned()];
        assert_eq!(
            owner("/w/ab12/app/ios", &nested, &worktrees),
            Some("/p/app/ios")
        );
    }

    #[test]
    fn same_named_projects_do_not_confuse_a_meerkat_worktree() {
        let worktrees = meerkat_worktrees("/p/app");
        let list = ["/p/app".to_owned(), "/q/app".to_owned()];
        assert_eq!(owner("/w/ab12/app", &list, &worktrees), Some("/p/app"));
    }

    #[test]
    fn a_deleted_meerkat_worktree_still_belongs() {
        // The directory does not exist; only the record decides.
        let worktrees = meerkat_worktrees("/p/app");
        let list = ["/p/app".to_owned(), "/q/app".to_owned()];
        assert_eq!(owner("/w/ab12/app", &list, &worktrees), Some("/p/app"));
    }

    #[test]
    fn owner_and_refusal_handle_windows_paths() {
        let none = Worktrees::default();
        let list = [r"C:\work\app".to_owned()];
        assert_eq!(
            owner(r"C:\work\app\src", &list, &none),
            Some(r"C:\work\app")
        );
        assert_eq!(owner(r"C:\work\app2", &list, &none), None);
        assert_eq!(refusal(r"C:\", None, None, &[]), Some(Refusal::Root));
    }

    #[test]
    fn group_by_list_keeps_empty_projects_after_active_ones_and_no_project_last() {
        let mut projects = ProjectList::default();
        for path in ["/a/zeta", "/a/alpha", "/a/busy"] {
            projects.add(path);
        }
        let entries = [("/a/busy/src", at(5)), ("/x", at(9)), ("/tmp/t", at(7))];
        let projectless = |cwd: &str| cwd.starts_with("/tmp");
        let cwds = |empty| {
            group_by_list(
                entries,
                &projects,
                &Worktrees::default(),
                projectless,
                empty,
            )
            .into_iter()
            .map(|p| (p.cwd, p.sessions.len()))
            .collect::<Vec<_>>()
        };
        let s = |cwd: &str, n| (cwd.to_owned(), n);
        assert_eq!(
            cwds(true),
            [s("/a/busy", 1), s("/a/alpha", 0), s("/a/zeta", 0), s("", 2)]
        );
        assert_eq!(cwds(false), [s("/a/busy", 1), s("", 2)]);
        let all = group_by_list(entries, &projects, &Worktrees::default(), projectless, true);
        assert_eq!(all[0].name, "busy");
        assert_eq!(all[1].updated, SystemTime::UNIX_EPOCH);
        assert_eq!(all[3].name, "");
        assert_eq!(all[3].updated, at(9));
    }

    #[test]
    fn claude_registered_reads_the_project_keys() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        assert!(claude_registered(&file).unwrap().is_empty());
        std::fs::write(&file, "{").unwrap();
        assert!(claude_registered(&file).is_err());
        std::fs::write(&file, r#"{"projects":{"/a/x":{},"/b/y/":{}}}"#).unwrap();
        let mut keys = claude_registered(&file).unwrap();
        keys.sort();
        assert_eq!(keys, ["/a/x", "/b/y/"]);
    }

    #[test]
    fn screen_dedupes_across_sources_and_trailing_separators() {
        let mut listed = ProjectList::default();
        listed.add("/a/x");
        let home = Path::new("/home/u");
        let candidates = ["/a/x/", "/b/y", "/b/y/", "/gone", "/home/u", "/link/y"]
            .map(str::to_owned)
            .to_vec();
        let canonical = |p: &str| match p {
            "/gone" => None,
            "/link/y" => Some("/b/y".to_owned()),
            p => Some(p.to_owned()),
        };
        let imported = screen(candidates, &listed, Some(home), None, &[], canonical);
        assert_eq!(imported.paths, ["/b/y"]);
        // `/a/x/` is listed, `/b/y/` and `/link/y` are `/b/y` again.
        assert_eq!(imported.already_listed, 3);
        // `/gone` is not there, `/home/u` cannot be a project.
        assert_eq!(imported.unavailable, 2);
    }

    #[test]
    fn names_widen_on_a_clash() {
        let list = ["/a/app", "/b/app", "/c/tool"].map(str::to_owned);
        let names = names(&list);
        assert_eq!(names["/a/app"], "a/app");
        assert_eq!(names["/b/app"], "b/app");
        assert_eq!(names["/c/tool"], "tool");
    }
}
