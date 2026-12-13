use std::path::Path;

/// Reject settings writes while leaving other database operations available.
pub fn reject_settings_writes(config_dir: &Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(config_dir.join("host.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_settings BEFORE INSERT ON host_settings
         BEGIN SELECT RAISE(ABORT, 'fixture settings write failure'); END;",
    )
    .unwrap();
    db
}
