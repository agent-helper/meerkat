use super::Browser;
use gpui_kit::{Context, Task};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::{collections::HashSet, path::Path, time::Duration};
use tokio::sync::broadcast::{self, error::TryRecvError};

pub(super) fn start(root: &Path, cx: &mut Context<Browser>) -> Option<Task<()>> {
    // The deterministic GPUI scheduler requires event delivery from its own thread.
    if cx.background_executor().is_test() {
        return None;
    }
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let setup = cx.background_executor().spawn(async move {
        let dirs = crate::project_files::git::metadata_dirs(&root).unwrap_or_else(|err| {
            log::warn!("Cannot locate Git metadata for {root:?}: {err}");
            Vec::new()
        });
        let (tx, rx) = broadcast::channel(256);
        let initial = tx.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if !matches!(&event, Ok(e) if matches!(e.kind, EventKind::Access(_))) {
                let _ = tx.send(event.ok());
            }
        })?;
        watcher.watch(&root, RecursiveMode::Recursive)?;
        for dir in dirs.iter().filter(|dir| !dir.starts_with(&root)) {
            for (path, mode) in [
                (dir.clone(), RecursiveMode::NonRecursive),
                (dir.join("refs"), RecursiveMode::Recursive),
                (dir.join("reftable"), RecursiveMode::Recursive),
                (dir.join("info"), RecursiveMode::NonRecursive),
            ] {
                if path.exists()
                    && let Err(err) = watcher.watch(&path, mode)
                {
                    log::warn!("Cannot watch {path:?}: {err}");
                }
            }
        }
        // Cover edits between the initial browser reads and watcher registration.
        let _ = initial.send(None);
        Ok::<_, notify::Error>((root, dirs, watcher, rx))
    });
    Some(cx.spawn(async move |view, cx| match setup.await {
        Ok((root, dirs, watcher, rx)) => {
            if let Ok(task) = view.update(cx, |_, cx| receive(root, dirs, Some(watcher), rx, cx)) {
                task.await;
            }
        }
        Err(err) => log::warn!("Cannot start project file watcher: {err}"),
    }))
}

fn status_metadata(path: &Path) -> bool {
    if path.extension().is_some_and(|ext| ext == "lock") {
        return false;
    }
    path.as_os_str().is_empty()
        || [
            "HEAD",
            "index",
            "packed-refs",
            "config",
            "config.worktree",
            "info/exclude",
            "refs",
            "reftable",
        ]
        .iter()
        .any(|name| path.starts_with(name))
}

pub(super) fn receive(
    root: std::path::PathBuf,
    dirs: Vec<std::path::PathBuf>,
    watcher: Option<notify::RecommendedWatcher>,
    mut rx: broadcast::Receiver<Option<Event>>,
    cx: &mut Context<Browser>,
) -> Task<()> {
    cx.spawn(async move |view, cx| {
        let _watcher = watcher;
        let fallback = root.join(".git");
        loop {
            let first = rx.recv().await;
            if matches!(first, Err(broadcast::error::RecvError::Closed)) {
                break;
            }
            let mut rescan = first.is_err();
            let mut git_changed = false;
            let mut paths = HashSet::new();
            let mut collect = |event: Option<Event>| match event {
                Some(event) if !event.need_rescan() && !event.paths.is_empty() => {
                    paths.extend(event.paths.into_iter().filter_map(|path| {
                        let metadata = dirs.iter().filter_map(|dir| path.strip_prefix(dir).ok());
                        if let Some(relative) = metadata
                            .min_by_key(|p| p.components().count())
                            .or_else(|| path.strip_prefix(&fallback).ok())
                        {
                            git_changed |= status_metadata(relative);
                            return None;
                        }
                        let relative = path.strip_prefix(&root).ok()?;
                        git_changed = true;
                        Some(relative.to_owned())
                    }));
                }
                _ => rescan = true,
            };
            if let Ok(event) = first {
                collect(event);
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            loop {
                match rx.try_recv() {
                    Ok(event) => collect(event),
                    Err(TryRecvError::Lagged(_)) => {
                        rescan = true;
                        break;
                    }
                    Err(_) => break,
                }
            }
            if paths.is_empty() && !rescan && !git_changed {
                continue;
            }
            if view
                .update(cx, |view, cx| {
                    if git_changed || rescan {
                        view.git_changed(cx);
                    }
                    let affected =
                        |path: &Path| rescan || path.ancestors().any(|p| paths.contains(p));
                    let parents: HashSet<_> = paths.iter().filter_map(|p| p.parent()).collect();
                    let folders: Vec<_> = view
                        .folders
                        .keys()
                        .filter(|p| parents.contains(p.as_path()) || affected(p))
                        .cloned()
                        .collect();
                    for folder in folders {
                        view.load_folder(folder, cx);
                    }
                    if let Some((path, _)) = &view.selected
                        && affected(path)
                    {
                        view.load_file(path.clone(), cx);
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
}
