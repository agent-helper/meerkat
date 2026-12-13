//! SQLite storage scoped to a single Host instance.
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::{fs, path::Path, time::Duration};

pub(crate) const FILE: &str = "host.sqlite3";
const VERSION: i32 = 1;

pub(crate) fn sql(error: rusqlite::Error) -> String {
    format!("Host SQLite: {error}")
}

fn initialized(tx: &Transaction<'_>) -> Result<bool, String> {
    match tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql)?
    {
        0 => Ok(false),
        VERSION => Ok(true),
        version => Err(format!("Unsupported Host database version {version}")),
    }
}

fn access<T>(
    path: &Path,
    writing: bool,
    action: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let run = || -> Result<T, String> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(path) {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string()),
        }
        let mut conn = Connection::open(path).map_err(sql)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(sql)?;
        // Steady-state reads need only a shared lock. If initialization is needed,
        // release that snapshot and check again after acquiring the writer lock.
        if !writing {
            let tx = conn.transaction().map_err(sql)?;
            if initialized(&tx)? {
                return action(&tx);
            }
        }
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        if !initialized(&tx)? {
            tx.execute_batch(include_str!("schema.sql")).map_err(sql)?;
        }
        let result = action(&tx)?;
        tx.commit().map_err(sql)?;
        Ok(result)
    };
    run().map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn read<T>(
    path: &Path,
    action: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    access(path, false, action)
}

pub(crate) fn write<T>(
    path: &Path,
    action: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    access(path, true, action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn concurrent_first_open_initializes_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let gate = Arc::new(Barrier::new(4));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let gate = gate.clone();
                let path = &path;
                scope.spawn(move || {
                    gate.wait();
                    let count: i64 = read(path, |tx| {
                        tx.query_row("SELECT COUNT(*) FROM host_settings", [], |r| r.get(0))
                            .map_err(sql)
                    })
                    .unwrap();
                    assert_eq!(count, 1);
                });
            }
        });
    }

    #[test]
    fn newer_database_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join(FILE)).unwrap();
        db.pragma_update(None, "user_version", VERSION + 1).unwrap();
        let result = write(&dir.path().join(FILE), |_| Ok(()));
        assert!(
            result
                .unwrap_err()
                .contains("Unsupported Host database version")
        );
        let tables: i64 = db
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tables, 0);
    }
}
