//! Event-driven history discovery, including roots created after startup.
use crate::{remote::catalog::Catalog, runtime::Provider};
use notify::{RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::Hasher,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub struct HistoryWatch {
    stop: Arc<AtomicBool>,
    wake: mpsc::SyncSender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for HistoryWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
/// The history a [`HistoryWatch`] covers.
#[derive(Clone, Debug)]
pub struct HistoryRoots {
    pub agy: Option<PathBuf>,
    pub claude: PathBuf,
    pub codex: PathBuf,
    /// `~/.claude.json`, when there is a home directory.
    pub claude_json: Option<PathBuf>,
}
impl HistoryRoots {
    fn paths(&self) -> Vec<PathBuf> {
        [self.claude.clone(), self.codex.clone()]
            .into_iter()
            .chain(self.claude_json.clone())
            .chain(self.agy.clone())
            .collect()
    }
    fn canonical(self) -> Result<Self, String> {
        Ok(Self {
            agy: self.agy.map(canonical_root).transpose()?,
            claude: canonical_root(self.claude)?,
            codex: canonical_root(self.codex)?,
            claude_json: self.claude_json.map(canonical_root).transpose()?,
        })
    }
}
/// What changed for the history listings. Conversations whose files changed are
/// notified to their subscribers directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryChange {
    pub agy: bool,
    pub claude: bool,
    pub codex: bool,
    /// Only the catalog needs publishing again (Claude's project registry changed).
    pub republish: bool,
}
impl HistoryChange {
    fn relist(&mut self, provider: Provider) {
        match provider {
            Provider::Antigravity => self.agy = true,
            Provider::Claude => self.claude = true,
            Provider::Codex => self.codex = true,
        }
    }
    fn any(&self) -> bool {
        self.agy || self.claude || self.codex || self.republish
    }
}
impl HistoryWatch {
    pub fn start(
        roots: HistoryRoots,
        catalog: Catalog,
        changed: impl Fn(HistoryChange, Instant) + Send + 'static,
    ) -> Result<Self, String> {
        let roots = roots.canonical()?;
        let paths = roots.paths();
        let agy = roots.agy.clone();
        let shallow = agy
            .clone()
            .filter(|root| *root != roots.codex && *root != roots.claude);
        // Seed before scanning: reads can produce FSEvents writes without changing bytes.
        let mut databases = DatabaseContents::new(&paths);
        let pending = Arc::new(Mutex::new(PendingChanges::default()));
        let incoming = pending.clone();
        let (wake, events) = mpsc::sync_channel(1);
        let callback = wake.clone();
        let boundaries = paths.clone();
        let classified = roots.clone();
        let failed = Arc::new(AtomicBool::new(false));
        let failure = failed.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event)
                    if (relevant(&event) || history_topology(&event, &boundaries))
                        && (event.need_rescan()
                            || event.paths.iter().any(|path| {
                                boundaries
                                    .iter()
                                    .any(|root| path.starts_with(root) || root.starts_with(path))
                            })) =>
                {
                    let mut pending = incoming.lock().unwrap_or_else(|e| e.into_inner());
                    if event.need_rescan() {
                        pending.all = true;
                    } else {
                        let reshaped = reshaped(&event);
                        for path in &event.paths {
                            if database_file(path)
                                && (!agy_database(path)
                                    || path.parent() == classified.agy.as_deref())
                            {
                                pending.databases.insert(path.clone());
                                continue;
                            }
                            match classify(&classified, path, reshaped) {
                                Effect::Ignore => {}
                                Effect::Session {
                                    provider,
                                    id,
                                    relist,
                                } => {
                                    if relist {
                                        pending.change.relist(provider);
                                    }
                                    match id {
                                        Some(id) => {
                                            pending.conversations.insert((provider, id));
                                        }
                                        None => pending.all = true,
                                    }
                                }
                                Effect::Relist(provider) => pending.change.relist(provider),
                                Effect::Unknown(provider) => {
                                    pending.change.relist(provider);
                                    pending.all = true;
                                }
                                Effect::Above(above) => {
                                    pending.change.agy |= above.agy;
                                    pending.change.claude |= above.claude;
                                    pending.change.codex |= above.codex;
                                    pending.change.republish |= above.republish;
                                    // No event names the sessions it held.
                                    pending.all |= above.claude || above.codex;
                                }
                                Effect::Republish => pending.change.republish = true,
                            }
                        }
                    }
                    drop(pending);
                    let _ = callback.try_send(());
                }
                Err(_) => {
                    failure.store(true, Ordering::Release);
                    let _ = callback.try_send(());
                }
                _ => {}
            })
            .map_err(|e| e.to_string())?;
        let mut watched = BTreeMap::new();
        // Whatever changed before this went unwatched.
        let armed = Instant::now();
        arm(&mut watcher, &paths, shallow.as_deref(), &mut watched)?;
        catalog.updates_ready();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        #[cfg(target_os = "macos")]
        let mut index_watch = {
            let wake = wake.clone();
            let pending = pending.clone();
            let root = agy.clone();
            let mut guard = None;
            move || {
                let Some(root) = root.as_ref() else { return };
                if !root.is_dir() {
                    guard = None;
                    return;
                }
                if guard.is_none() {
                    let wal = root.join("conversation_summaries.db-wal");
                    let path = wal.clone();
                    let wake = wake.clone();
                    let pending = pending.clone();
                    guard = crate::live::watch_wal_writes(&wal, move || {
                        pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .databases
                            .insert(path.clone());
                        let _ = wake.try_send(());
                    })
                    .inspect_err(|e| log::warn!("Cannot follow agy index WAL: {e}"))
                    .ok();
                }
            }
        };
        #[cfg(target_os = "macos")]
        index_watch();
        let worker = thread::Builder::new()
            .name("meerkat-history-updates".into())
            .spawn(move || {
                // Close the startup scan/watch gap.
                changed(
                    HistoryChange {
                        agy: agy.is_some(),
                        claude: true,
                        codex: true,
                        republish: true,
                    },
                    armed,
                );
                while events.recv().is_ok() {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    // Bounded trailing batching, with a fixed deadline during sustained writes.
                    let deadline = Instant::now() + Duration::from_millis(75);
                    while events
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .is_ok()
                    {
                        if stopping.load(Ordering::Acquire) || Instant::now() >= deadline {
                            break;
                        }
                    }
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    if failed.load(Ordering::Acquire)
                        || arm(&mut watcher, &paths, shallow.as_deref(), &mut watched).is_err()
                    {
                        catalog.updates_failed();
                        break;
                    }
                    #[cfg(target_os = "macos")]
                    index_watch();
                    let pending =
                        std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
                    let mut change = pending.change;
                    // Evaluate every database path, even if Codex is already dirty.
                    for path in pending.databases {
                        let native_agy = agy
                            .as_deref()
                            .is_some_and(|root| path.parent() == Some(root) && agy_database(&path));
                        if databases.changed(path) {
                            if native_agy {
                                change.agy = true;
                            } else {
                                change.codex = true;
                            }
                        }
                    }
                    if pending.all {
                        catalog.invalidate_history();
                        change.agy |= agy.is_some();
                        change.claude = true;
                        change.codex = true;
                    } else {
                        for (provider, id) in &pending.conversations {
                            catalog.conversation_changed(*provider, id);
                        }
                    }
                    if change.any() {
                        changed(change, Instant::now());
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            stop,
            wake,
            worker: Some(worker),
        })
    }
}
#[derive(Default)]
struct PendingChanges {
    change: HistoryChange,
    /// The conversations whose session files changed.
    conversations: BTreeSet<(Provider, String)>,
    /// A change no conversation can be named for: every subscription refreshes.
    all: bool,
    databases: BTreeSet<PathBuf>,
}

/// What a change at one path means.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Ignore,
    /// A session file: its subscribers are told; `relist` when the listing may change.
    Session {
        provider: Provider,
        id: Option<String>,
        relist: bool,
    },
    Relist(Provider),
    /// A folder of sessions appeared, moved or went: that Agent relists and every
    /// subscription refreshes, as no event names the sessions inside.
    Unknown(Provider),
    /// A root, or a folder above roots, appeared or went: everything under it changed.
    Above(HistoryChange),
    Republish,
}
/// Whether `event` adds, removes or renames a path rather than writing to it.
fn reshaped(event: &notify::Event) -> bool {
    matches!(
        event.kind,
        notify::EventKind::Create(_)
            | notify::EventKind::Remove(_)
            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
    )
}
/// Claude's sessions are `projects/<dir>/<id>.jsonl` (deeper files are sub-agents'); a
/// Codex thread's rollout is named after it, and an append to one changes no listing
/// (Codex dates threads by recency, not file time). Other files are not history.
fn classify(roots: &HistoryRoots, path: &Path, reshaped: bool) -> Effect {
    if roots.claude_json.as_deref() == Some(path) {
        return Effect::Republish;
    }
    if reshaped {
        let above = HistoryChange {
            agy: roots
                .agy
                .as_ref()
                .is_some_and(|root| root.starts_with(path)),
            claude: roots.claude.starts_with(path),
            codex: roots.codex.starts_with(path),
            republish: roots
                .claude_json
                .as_ref()
                .is_some_and(|json| json.starts_with(path)),
        };
        if above.any() {
            return Effect::Above(above);
        }
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name == "settings.json" && path.parent() == roots.agy.as_deref() {
        return Effect::Relist(Provider::Antigravity);
    }
    if let Ok(relative) = path.strip_prefix(&roots.claude) {
        let parts: Vec<_> = relative.components().map(|part| part.as_os_str()).collect();
        return match parts.as_slice() {
            // `projects` or a project's folder: what it held is not named by any event.
            [projects] | [projects, _] if *projects == "projects" && reshaped => {
                Effect::Unknown(Provider::Claude)
            }
            [projects, _, _] if *projects == "projects" && name.ends_with(".jsonl") => {
                Effect::Session {
                    provider: Provider::Claude,
                    id: path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .filter(|id| !id.is_empty()),
                    relist: true,
                }
            }
            _ => Effect::Ignore,
        };
    }
    if let Ok(relative) = path.strip_prefix(&roots.codex) {
        if name == ".codex-global-state.json" {
            return Effect::Relist(Provider::Codex);
        }
        let first = relative.components().next().map(|part| part.as_os_str());
        let archived = first.is_some_and(|first| first == "archived_sessions");
        let live = first.is_some_and(|first| first == "sessions");
        if (live || archived) && name.starts_with("rollout-") && name.ends_with(".jsonl") {
            let stem = &name[..name.len() - ".jsonl".len()];
            let id = stem
                .len()
                .checked_sub(36)
                .and_then(|at| stem.get(at..))
                .filter(|id| super::valid_uuid(id))
                .map(str::to_owned);
            return Effect::Session {
                provider: Provider::Codex,
                relist: reshaped || archived || id.is_none(),
                id,
            };
        }
        if (live || archived) && reshaped {
            // A day's folder or the session tree itself.
            return Effect::Unknown(Provider::Codex);
        }
    }
    Effect::Ignore
}

/// Filesystem notifications describe operations, not changes to the history data.
/// In particular SQLite readers touch existing WALs and checkpoint unchanged DBs.
struct DatabaseContents(BTreeMap<PathBuf, Option<u64>>);
impl DatabaseContents {
    fn new(roots: &[PathBuf]) -> Self {
        let mut contents = Self(BTreeMap::new());
        for root in roots {
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if database_file(&path) {
                        contents.changed(path);
                    }
                }
            }
        }
        contents
    }
    fn changed(&mut self, path: PathBuf) -> bool {
        let Ok(fingerprint) = file_fingerprint(&path) else {
            // An unreadable or concurrently replaced DB must conservatively refresh.
            return true;
        };
        let previous = self.0.insert(path, fingerprint);
        previous.unwrap_or(None) != fingerprint
    }
}
fn agy_database(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("conversation_summaries.db" | "conversation_summaries.db-wal")
    )
}
fn database_file(path: &std::path::Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    agy_database(path)
        || name.starts_with("state_")
            && (name.ends_with(".sqlite") || name.ends_with(".sqlite-wal"))
}
fn file_fingerprint(path: &std::path::Path) -> std::io::Result<Option<u64>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut hash = std::hash::DefaultHasher::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.write(&buffer[..count]);
    }
    Ok(Some(hash.finish()))
}
fn history_topology(event: &notify::Event, roots: &[PathBuf]) -> bool {
    if !matches!(
        event.kind,
        notify::EventKind::Create(_)
            | notify::EventKind::Remove(_)
            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
    ) {
        return false;
    }
    event.paths.iter().any(|path| {
        roots.iter().any(|root| {
            // Re-arm roots that did not exist at startup. Runtime tmp directories,
            // extensionless shims and lock registries are not history topology.
            root.starts_with(path)
                || path.strip_prefix(root).is_ok_and(|relative| {
                    matches!(
                        relative
                            .components()
                            .next()
                            .and_then(|part| part.as_os_str().to_str()),
                        Some("sessions" | "archived_sessions" | "projects")
                    )
                })
        })
    })
}

// FSEvents reports physical paths (/private/var rather than /var).
fn canonical_root(root: PathBuf) -> Result<PathBuf, String> {
    let mut ancestor = root.as_path();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        suffix.push(
            ancestor
                .file_name()
                .ok_or("invalid history root")?
                .to_owned(),
        );
        ancestor = ancestor.parent().ok_or("invalid history root")?;
    }
    let mut path = ancestor.canonicalize().map_err(|e| e.to_string())?;
    for part in suffix.into_iter().rev() {
        path.push(part);
    }
    Ok(path)
}

fn arm(
    watcher: &mut notify::RecommendedWatcher,
    roots: &[PathBuf],
    agy: Option<&Path>,
    watched: &mut BTreeMap<PathBuf, RecursiveMode>,
) -> Result<(), String> {
    let mut desired = BTreeMap::new();
    for root in roots {
        let mut path = root.clone();
        while !path.is_dir() {
            if !path.pop() {
                return Err("cannot watch history root".into());
            }
        }
        let mode = if path == *root && Some(root.as_path()) != agy {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        desired
            .entry(path)
            .and_modify(|existing| {
                if mode == RecursiveMode::Recursive {
                    *existing = mode;
                }
            })
            .or_insert(mode);
    }
    for (path, mode) in &desired {
        if watched.get(path) == Some(mode) {
            continue;
        }
        if watched.remove(path).is_some() {
            watcher.unwatch(path).map_err(|e| e.to_string())?;
        }
        watcher.watch(path, *mode).map_err(|e| e.to_string())?;
        watched.insert(path.clone(), *mode);
    }
    for path in watched
        .keys()
        .filter(|path| !desired.contains_key(*path))
        .cloned()
        .collect::<Vec<_>>()
    {
        watcher.unwatch(&path).map_err(|e| e.to_string())?;
        watched.remove(&path);
    }
    Ok(())
}
fn relevant(event: &notify::Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    if !matches!(
        event.kind,
        notify::EventKind::Create(_) | notify::EventKind::Modify(_) | notify::EventKind::Remove(_)
    ) {
        return false;
    }
    event.paths.iter().any(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // Runtime heartbeat registries and app-server logs aren't history commits.
        path.extension().is_some_and(|ext| ext == "jsonl")
            || agy_database(path)
            || matches!(
                name.as_ref(),
                ".claude.json" | ".codex-global-state.json" | "settings.json"
            )
            || (name.starts_with("state_")
                && (name.ends_with(".sqlite")
                    || (name.ends_with(".sqlite-wal")
                        && path.metadata().is_ok_and(|meta| meta.len() > 32))))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Provider;

    fn conversation(provider: &str, id: &str) -> super::super::Change {
        super::super::Change::Scope(super::super::Scope::Conversation {
            provider: provider.into(),
            session_id: id.into(),
        })
    }

    /// Every change sent within `wait`, for a hub that is not expected to lag.
    fn drain(
        changes: &mut tokio::sync::broadcast::Receiver<super::super::Change>,
        wait: Duration,
    ) -> Vec<String> {
        std::thread::sleep(wait);
        let mut seen = Vec::new();
        while let Ok(change) = changes.try_recv() {
            seen.push(format!("{change:?}"));
        }
        seen
    }

    #[test]
    fn watches_unopened_history_and_new_roots_without_polling() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("history");
        let catalog = Catalog::default();
        catalog.updates_failed();
        let mut changes = catalog.subscribe_updates();
        let (reported, reports) = mpsc::channel();
        let roots = HistoryRoots {
            agy: None,
            claude: root.clone(),
            codex: dir.path().join("codex"),
            claude_json: None,
        };
        let watch = HistoryWatch::start(roots, catalog.clone(), move |change, _| {
            let _ = reported.send(change);
        })
        .unwrap();
        assert!(catalog.updates_available());
        reports.recv_timeout(Duration::from_secs(2)).unwrap();
        std::fs::create_dir(&root).unwrap();
        let created = reports.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(created.claude, "{created:?}");
        std::fs::create_dir_all(root.join("projects/p")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        while reports.try_recv().is_ok() {}
        while changes.try_recv().is_ok() {}
        std::fs::write(root.join("projects/p/external.jsonl"), "text").unwrap();
        reports.recv_timeout(Duration::from_secs(3)).unwrap();
        let seen = drain(&mut changes, Duration::from_millis(300));
        assert!(
            seen.contains(&format!("{:?}", conversation("claude", "external"))),
            "{seen:?}"
        );
        assert!(!seen.iter().any(|change| change == "All"), "{seen:?}");
        // Reads produce Access events at most, never invalidations.
        std::fs::read(root.join("projects/p/external.jsonl")).unwrap();
        drop(watch);
    }

    #[test]
    fn agy_index_created_after_startup_relists_only_antigravity() {
        let dir = tempfile::tempdir().unwrap();
        let agy = dir.path().join("antigravity-cli");
        let roots = HistoryRoots {
            agy: Some(agy.clone()),
            claude: dir.path().join("claude"),
            codex: dir.path().join("codex"),
            claude_json: None,
        };
        let (tx, rx) = mpsc::channel();
        let _watch = HistoryWatch::start(roots, Catalog::default(), move |change, _| {
            tx.send(change).unwrap();
        })
        .unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().agy);
        std::fs::create_dir(&agy).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().agy);
        std::fs::write(agy.join("conversation_summaries.db"), b"index").unwrap();
        let change = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(
            change,
            HistoryChange {
                agy: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_session_write_notifies_only_its_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let roots = HistoryRoots {
            agy: None,
            claude: dir.path().join("claude"),
            codex: dir.path().join("codex"),
            claude_json: Some(dir.path().join("claude.json")),
        };
        std::fs::create_dir_all(roots.claude.join("projects/p")).unwrap();
        std::fs::create_dir_all(&roots.codex).unwrap();
        let catalog = Catalog::default();
        let mut changes = catalog.subscribe_updates();
        let (reported, reports) = mpsc::channel();
        let claude = roots.claude.clone();
        let watch = HistoryWatch::start(roots, catalog, move |change, _| {
            let _ = reported.send(change);
        })
        .unwrap();
        let startup = reports.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            startup,
            HistoryChange {
                claude: true,
                codex: true,
                agy: false,
                republish: true
            }
        );
        std::thread::sleep(Duration::from_millis(300));
        while reports.try_recv().is_ok() {}
        while changes.try_recv().is_ok() {}
        std::fs::write(claude.join("projects/p/s1.jsonl"), "{}\n").unwrap();
        let change = reports.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(
            change,
            HistoryChange {
                claude: true,
                codex: false,
                agy: false,
                republish: false
            }
        );
        let seen = drain(&mut changes, Duration::from_millis(300));
        assert!(
            seen.contains(&format!("{:?}", conversation("claude", "s1"))),
            "{seen:?}"
        );
        assert!(!seen.iter().any(|change| change == "All"), "{seen:?}");
        drop(watch);
    }

    #[test]
    fn paths_are_classified_as_the_spec_table() {
        let roots = HistoryRoots {
            agy: None,
            claude: "/h/.claude".into(),
            codex: "/h/.codex".into(),
            claude_json: Some("/h/.claude.json".into()),
        };
        let classify =
            |path: &str, reshaped| classify(&roots, std::path::Path::new(path), reshaped);
        let uuid = "0199a1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b";
        let rollout =
            format!("/h/.codex/sessions/2026/10/24/rollout-2026-10-24T10-11-12-{uuid}.jsonl");
        let session = |provider, id: Option<&str>, relist| Effect::Session {
            provider,
            id: id.map(str::to_owned),
            relist,
        };
        assert_eq!(
            classify("/h/.claude/projects/-w-app/abc.jsonl", false),
            session(Provider::Claude, Some("abc"), true)
        );
        assert_eq!(
            classify(
                "/h/.claude/projects/-w-app/abc/subagents/agent-1.jsonl",
                false
            ),
            Effect::Ignore
        );
        assert_eq!(classify("/h/.claude/history.jsonl", false), Effect::Ignore);
        assert_eq!(
            classify(&rollout, false),
            session(Provider::Codex, Some(uuid), false)
        );
        assert_eq!(
            classify(&rollout, true),
            session(Provider::Codex, Some(uuid), true)
        );
        assert_eq!(
            classify(
                &format!("/h/.codex/archived_sessions/rollout-2026-10-24T10-11-12-{uuid}.jsonl"),
                false
            ),
            session(Provider::Codex, Some(uuid), true)
        );
        assert_eq!(
            classify("/h/.codex/sessions/2026/10/24/rollout-bad.jsonl", false),
            session(Provider::Codex, None, true)
        );
        assert_eq!(
            classify("/h/.codex/session_index.jsonl", false),
            Effect::Ignore
        );
        assert_eq!(classify("/h/.codex/history.jsonl", false), Effect::Ignore);
        assert_eq!(
            classify("/h/.codex/.codex-global-state.json", false),
            Effect::Relist(Provider::Codex)
        );
        assert_eq!(classify("/h/.claude.json", false), Effect::Republish);
        assert_eq!(
            classify("/h/.claude", true),
            Effect::Above(HistoryChange {
                claude: true,
                ..Default::default()
            })
        );
        assert_eq!(
            classify("/h", true),
            Effect::Above(HistoryChange {
                claude: true,
                codex: true,
                agy: false,
                republish: true
            }),
            "a folder above every root"
        );
    }

    #[test]
    fn moving_history_directories_is_unclassifiable() {
        let roots = HistoryRoots {
            agy: None,
            claude: "/h/.claude".into(),
            codex: "/h/.codex".into(),
            claude_json: Some("/h/.claude.json".into()),
        };
        let classify =
            |path: &str, reshaped| classify(&roots, std::path::Path::new(path), reshaped);
        assert_eq!(
            classify("/h/.claude/projects/-w-old", true),
            Effect::Unknown(Provider::Claude)
        );
        assert_eq!(
            classify("/h/.claude/projects", true),
            Effect::Unknown(Provider::Claude)
        );
        assert_eq!(
            classify("/h/.claude/projects/-w-old", false),
            Effect::Ignore
        );
        assert_eq!(
            classify("/h/.claude/projects/-w-app/abc", true),
            Effect::Ignore,
            "a session's own folder holds sub-agents"
        );
        assert_eq!(
            classify("/h/.codex/sessions/2026/10/24", true),
            Effect::Unknown(Provider::Codex)
        );
        assert_eq!(
            classify("/h/.codex/archived_sessions", true),
            Effect::Unknown(Provider::Codex)
        );
    }

    #[test]
    fn moving_a_project_folder_refreshes_everything() {
        let dir = tempfile::tempdir().unwrap();
        let roots = HistoryRoots {
            agy: None,
            claude: dir.path().join("claude"),
            codex: dir.path().join("codex"),
            claude_json: None,
        };
        let project = roots.claude.join("projects/-w-old");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("s1.jsonl"), "{}\n").unwrap();
        std::fs::create_dir_all(&roots.codex).unwrap();
        let catalog = Catalog::default();
        let mut changes = catalog.subscribe_updates();
        let (reported, reports) = mpsc::channel();
        let trash = dir.path().join("trash");
        let watch = HistoryWatch::start(roots, catalog, move |change, _| {
            let _ = reported.send(change);
        })
        .unwrap();
        reports.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        while reports.try_recv().is_ok() {}
        while changes.try_recv().is_ok() {}
        std::fs::rename(&project, &trash).unwrap();
        let change = reports.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(change.claude, "{change:?}");
        let seen = drain(&mut changes, Duration::from_millis(300));
        assert!(seen.iter().any(|change| change == "All"), "{seen:?}");
        drop(watch);
    }

    #[test]
    fn atomic_renames_are_classified() {
        let renamed = |path: &str| {
            notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Name(
                notify::event::RenameMode::To,
            )))
            .add_path(path.into())
        };
        assert!(relevant(&renamed("/h/.claude.json")));
        assert!(relevant(&renamed("/h/.claude/projects/-w-app/abc.jsonl")));
        assert!(reshaped(&renamed("/h/.claude.json")));
        let roots = HistoryRoots {
            agy: None,
            claude: "/h/.claude".into(),
            codex: "/h/.codex".into(),
            claude_json: Some("/h/.claude.json".into()),
        };
        assert_eq!(
            classify(&roots, "/h/.claude.json".as_ref(), true),
            Effect::Republish
        );
        assert_eq!(
            classify(
                &roots,
                "/h/.claude/projects/-w-app/abc.jsonl".as_ref(),
                true
            ),
            Effect::Session {
                provider: Provider::Claude,
                id: Some("abc".into()),
                relist: true
            }
        );
    }

    #[test]
    fn scanning_side_effects_do_not_schedule_another_scan() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state_5.sqlite");
        let wal = dir.path().join("state_5.sqlite-wal");
        std::fs::write(&db, [1; 128]).unwrap();
        std::fs::write(&wal, [2; 128]).unwrap();
        std::fs::create_dir_all(dir.path().join("sessions")).unwrap();
        let root = dir.path().to_path_buf();
        let scanned = root.clone();
        let (reported, reports) = mpsc::channel();
        let roots = HistoryRoots {
            agy: None,
            claude: root.join("claude"),
            codex: root.clone(),
            claude_json: None,
        };
        let watch = HistoryWatch::start(roots, Catalog::default(), move |change, _| {
            // app-server initialization/checkpointing reports writes even when the
            // database bytes are unchanged, and creates temporary runtime paths.
            for name in ["state_5.sqlite", "state_5.sqlite-wal"] {
                let path = scanned.join(name);
                let bytes = std::fs::read(&path).unwrap();
                std::fs::write(path, bytes).unwrap();
            }
            let temporary = scanned.join("tmp/codex-arg0-test");
            std::fs::create_dir_all(&temporary).unwrap();
            std::fs::write(temporary.join("apply_patch"), "runtime shim").unwrap();
            std::fs::remove_dir_all(scanned.join("tmp")).unwrap();
            let _ = reported.send(change);
        })
        .unwrap();
        reports.recv_timeout(Duration::from_secs(3)).unwrap();
        // FSEvents may still report this test's own just-made folders once or twice;
        // a scan whose side effects caused another would never fall quiet.
        let settled = (0..5).any(|_| reports.recv_timeout(Duration::from_millis(750)).is_err());
        assert!(
            settled,
            "a read's own filesystem side effects must not cause another scan"
        );
        std::fs::write(&wal, [3; 128]).unwrap();
        assert_eq!(
            reports.recv_timeout(Duration::from_secs(3)).unwrap(),
            HistoryChange {
                codex: true,
                ..Default::default()
            },
            "Codex's state database is Codex's alone"
        );
        assert!(
            reports.recv_timeout(Duration::from_millis(750)).is_err(),
            "a real commit must settle after one scan"
        );
        std::fs::write(root.join("sessions/rollout-x.jsonl"), "new history").unwrap();
        reports.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(watch);
    }

    #[test]
    fn sqlite_read_side_effects_are_silent_but_wal_writes_are_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("state_5.sqlite-wal");
        let shm = dir.path().join("state_5.sqlite-shm");
        std::fs::write(&wal, []).unwrap();
        std::fs::write(&shm, [0; 128]).unwrap();
        let event = |path| {
            notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Data(
                notify::event::DataChange::Any,
            )))
            .add_path(path)
        };
        assert!(!relevant(&event(wal.clone())));
        assert!(!relevant(&event(shm)));
        std::fs::write(&wal, [0; 128]).unwrap();
        assert!(relevant(&event(wal)));
    }
    #[test]
    fn access_events_are_silent_and_rescan_is_conservative() {
        let access = notify::Event::new(notify::EventKind::Access(notify::event::AccessKind::Any));
        assert!(!relevant(&access));
        let rescan =
            notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan);
        assert!(relevant(&rescan));
    }
}
