//! Durable unread, archive and ownership marks for native sessions.
use crate::runtime::Provider;
use crate::storage;
use rusqlite::Transaction;
use std::{collections::BTreeSet, path::Path};

pub type Key = (Provider, String);

/// Whether `key` stands in for a conversation of meerkat's that has no native id yet
/// (`live-N`, which no native id starts with). Such keys are never marked: the next
/// launch numbers its first conversation `live-0` again.
pub fn placeholder(key: &Key) -> bool {
    key.1.starts_with("live-")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub unread: BTreeSet<Key>,
    pub archived: BTreeSet<Key>,
    pub managed: BTreeSet<Key>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Unread,
    Archived,
    Managed,
}

impl Mark {
    fn name(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Archived => "archived",
            Self::Managed => "managed",
        }
    }

    pub(crate) fn set(self, marks: &mut Marks, key: &Key, enabled: bool) -> bool {
        let set = match self {
            Self::Unread => &mut marks.unread,
            Self::Archived => &mut marks.archived,
            Self::Managed => &mut marks.managed,
        };
        if enabled {
            set.insert(key.clone())
        } else {
            set.remove(key)
        }
    }

    pub(crate) fn save(self, path: &Path, key: &Key, enabled: bool) -> Result<(), String> {
        storage::write(path, |tx| {
            let statement = if enabled {
                "INSERT INTO session_marks(provider, session_id, kind) VALUES (?1, ?2, ?3)
                     ON CONFLICT(provider, session_id, kind) DO NOTHING"
            } else {
                "DELETE FROM session_marks WHERE provider = ?1 AND session_id = ?2 AND kind = ?3"
            };
            tx.execute(statement, [provider_name(key.0), &key.1, self.name()])
                .map_err(storage::sql)?;
            Ok(())
        })
    }
}

fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Antigravity => "antigravity",
        Provider::Codex => "codex",
    }
}

fn provider_from_name(name: &str) -> Option<Provider> {
    match name {
        "claude" => Some(Provider::Claude),
        "antigravity" => Some(Provider::Antigravity),
        "codex" => Some(Provider::Codex),
        _ => None,
    }
}

impl Marks {
    fn store(&self, tx: &Transaction<'_>) -> Result<(), String> {
        tx.execute("DELETE FROM session_marks", [])
            .map_err(storage::sql)?;
        let mut insert = tx
            .prepare("INSERT INTO session_marks(provider, session_id, kind) VALUES (?1, ?2, ?3)")
            .map_err(storage::sql)?;
        for (kind, sessions) in [
            ("unread", &self.unread),
            ("archived", &self.archived),
            ("managed", &self.managed),
        ] {
            for (provider, id) in sessions.iter().filter(|key| !placeholder(key)) {
                insert
                    .execute([provider_name(*provider), id, kind])
                    .map_err(storage::sql)?;
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Marks, String> {
        storage::read(path, |tx| {
            let mut query = tx
                .prepare("SELECT provider, session_id, kind FROM session_marks")
                .map_err(storage::sql)?;
            let mut rows = query.query([]).map_err(storage::sql)?;
            let mut marks = Self::default();
            while let Some(row) = rows.next().map_err(storage::sql)? {
                let provider: String = row.get(0).map_err(storage::sql)?;
                let provider = provider_from_name(&provider).ok_or_else(|| {
                    format!("Invalid session marks: unknown provider {provider:?}")
                })?;
                let id: String = row.get(1).map_err(storage::sql)?;
                let kind: String = row.get(2).map_err(storage::sql)?;
                let sessions = match kind.as_str() {
                    "unread" => &mut marks.unread,
                    "archived" => &mut marks.archived,
                    "managed" => &mut marks.managed,
                    _ => return Err(format!("Invalid session marks: unknown mark {kind:?}")),
                };
                sessions.insert((provider, id));
            }
            Ok(marks)
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        storage::write(path, |tx| self.store(tx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ConnectionId;
    use crate::host_core::tests::fixtures;

    fn key(provider: Provider, id: &str) -> Key {
        (provider, id.to_string())
    }

    #[test]
    fn marks_round_trip_and_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(storage::FILE);
        assert_eq!(Marks::load(&path).unwrap(), Marks::default());
        let mut marks = Marks::default();
        marks.unread.insert(key(Provider::Claude, "a"));
        marks.archived.insert(key(Provider::Codex, "b"));
        marks.save(&path).unwrap();
        assert_eq!(Marks::load(&path).unwrap(), marks);
        assert!(path.exists());
    }

    /// A Host keeping its marks in `dir`, and the local user's connection to it.
    fn core_in(dir: &Path) -> (crate::host_core::HostCore, ConnectionId) {
        let mut core = crate::host_core::HostCore::new(fixtures::options(dir));
        let connection = fixtures::connect(&mut core);
        (core, connection)
    }

    /// `c` archives (`on`) or unarchives the session with `key`, as a client does.
    fn archive(core: &mut crate::host_core::HostCore, c: ConnectionId, key: Key, on: bool) {
        fixtures::set_marks(core, c, &key, Some(on), None);
    }

    /// `c` marks the session with `key` unread (`on`) or read, as a turn finishing unseen
    /// and a row being viewed do.
    fn unread(core: &mut crate::host_core::HostCore, c: ConnectionId, key: Key, on: bool) {
        fixtures::set_marks(core, c, &key, None, Some(on));
    }

    #[test]
    fn unreadable_database_reports_errors_and_preserves_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(storage::FILE);
        std::fs::write(&path, b"broken database").unwrap();
        let (mut core, c) = core_in(dir.path());
        assert!(core.marks_error.is_some());
        assert_eq!(core.marks, Marks::default().into());
        unread(&mut core, c, key(Provider::Claude, "a"), true);
        archive(&mut core, c, key(Provider::Codex, "b"), true);
        assert!(core.marks_error.is_some());
        assert_eq!(std::fs::read(&path).unwrap(), b"broken database");
    }

    #[test]
    fn archive_repairs_invalid_marks_after_automatic_changes_remain_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(storage::FILE);
        Marks::load(&path).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO session_marks VALUES ('unknown', 'x', 'unread')",
            [],
        )
        .unwrap();
        let (mut core, c) = core_in(dir.path());
        assert!(core.marks_error.is_some());
        unread(&mut core, c, key(Provider::Claude, "a"), true);
        assert!(Marks::load(&path).unwrap_err().contains("unknown provider"));
        archive(&mut core, c, key(Provider::Codex, "b"), true);
        assert!(core.marks_error.is_none());
        assert_eq!(Marks::load(&path).unwrap(), *core.marks);
    }

    #[test]
    fn normal_edit_writes_one_mark_and_retry_restores_pending_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(storage::FILE);
        let (mut core, c) = core_in(dir.path());
        let session = key(Provider::Codex, "s1");
        archive(&mut core, c, session.clone(), true);
        let db = rusqlite::Connection::open(dir.path().join(storage::FILE)).unwrap();
        db.execute_batch(
            "CREATE TRIGGER keep_archive BEFORE DELETE ON session_marks
             WHEN OLD.kind = 'archived' BEGIN SELECT RAISE(ABORT, 'archive in use'); END",
        )
        .unwrap();

        // The same session's unread flag can change without touching the archive row.
        unread(&mut core, c, session.clone(), true);
        assert!(core.marks_error.is_none());
        assert_eq!(Marks::load(&path).unwrap(), *core.marks);
        archive(&mut core, c, session.clone(), false);
        assert!(core.marks_error.is_some());
        assert!(!core.marks.archived.contains(&session));
        assert!(Marks::load(&path).unwrap().archived.contains(&session));

        db.execute_batch("DROP TRIGGER keep_archive").unwrap();
        unread(&mut core, c, session, false);
        assert!(core.marks_error.is_none());
        assert_eq!(Marks::load(&path).unwrap(), Marks::default());
    }

    #[test]
    fn archive_and_unarchive_persist_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(storage::FILE);
        let (mut core, c) = core_in(dir.path());
        let k = key(Provider::Codex, "s1");
        archive(&mut core, c, k.clone(), true);
        unread(&mut core, c, key(Provider::Claude, "u"), true);
        assert_eq!(Marks::load(&path).unwrap(), *core.marks);
        assert!(core.marks.archived.contains(&k));
        archive(&mut core, c, k.clone(), false);
        unread(&mut core, c, key(Provider::Claude, "u"), false);
        assert_eq!(Marks::load(&path).unwrap(), Marks::default());
        // A no-op does not write.
        let mut persisted = Marks::default();
        persisted.managed.insert(k.clone());
        persisted.save(&path).unwrap();
        archive(&mut core, c, k.clone(), false);
        unread(&mut core, c, k, false);
        assert_eq!(Marks::load(&path).unwrap(), persisted);
        // A directory that loads cleanly but cannot be written keeps the change in
        // memory and reports the error only once the save fails.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = dir.path().join("locked");
            std::fs::create_dir(&locked).unwrap();
            let (mut core, c) = core_in(&locked);
            assert!(core.marks_error.is_none());
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
            let writable = tempfile::NamedTempFile::new_in(&locked).is_ok();
            let marks =
                fixtures::set_marks(&mut core, c, &key(Provider::Claude, "z"), Some(true), None);
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            if !writable {
                assert!(core.marks_error.is_some());
                assert_eq!(marks.error.map(|e| e.code), Some("marks_unsaved".into()));
            }
            assert!(core.marks.archived.contains(&key(Provider::Claude, "z")));
        }
    }
}
