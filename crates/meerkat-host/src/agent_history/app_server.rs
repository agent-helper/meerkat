//! Codex history through `codex app-server`: the thread store Codex Desktop reads,
//! which also holds threads whose rollout files were migrated away or imported.
use super::activity::{Record, codex_steps};
use super::{
    CodexProject, FILE_IMAGES, IMAGE_BLOCKS, Listing, MAX_MESSAGES, MAX_SESSIONS, Message, Origin,
    Sample, Session, Transcript, codex_item, file_image, has_blocks, rollout_file, rollout_images,
    rollout_plan, rollout_turns, saved_or_file, title_line, transcript,
};
use codex_app_server::{Query, SdkError};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Entries per request; app-server caps larger pages.
const PAGE: usize = 100;
/// Tool-heavy threads stop paging here and show a shortened preview.
const MAX_PAGES: usize = 50;
const RECENCY_PAGE: usize = 32;
const RECENCY_PAGES: usize = 4;
// Limit the extra RPC work for stores without a readable rollout.
const RECENCY_BUDGET: Duration = Duration::from_secs(3);

/// Runs read-only calls on a short-lived app-server and reaps it before returning.
fn with_query<T>(
    executable: &Path,
    root: &Path,
    budget: Option<Duration>,
    work: impl AsyncFnOnce(&mut Query) -> Result<T, SdkError>,
) -> Result<T, String> {
    let mut options =
        crate::runtime::codex_options(executable.to_owned(), root.to_owned(), root.to_owned());
    options.limits.init_timeout = Duration::from_secs(15);
    options.limits.control_timeout = Duration::from_secs(15);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Cannot start Codex app-server: {e}"))?;
    runtime
        .block_on(async {
            let read = async {
                let mut query = Query::connect(options).await?;
                let result = work(&mut query).await;
                let _ = query.close().await;
                result
            };
            match budget {
                Some(budget) => tokio::time::timeout(budget, read)
                    .await
                    .unwrap_or(Err(SdkError::ControlTimeout)),
                None => read.await,
            }
        })
        .map_err(|e| format!("Codex app-server: {e}"))
}

pub(super) fn list(executable: &Path, root: &Path) -> Result<Listing, String> {
    // Codex keeps user-facing thread names in its append-only session index;
    // app-server's thread/list may omit `name` for otherwise named threads.
    let indexed_titles = super::codex_titles(root);
    let (sessions, skipped, codex_projects) = with_query(executable, root, None, async |query| {
        let project_page = query.call("project/list", json!({})).await?;
        let codex_projects = project_page["data"]
            .as_array()
            .ok_or(SdkError::Protocol)?
            .iter()
            .filter_map(|project| {
                let id = project["id"].as_str()?.to_owned();
                let roots = project["roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|root| root["path"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>();
                // A project can have valid roots before Codex assigns it a
                // display name. Keep its identity so sessions still group
                // under the matching workspace instead of becoming temporary.
                let name = project["name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        roots
                            .first()
                            .and_then(|root| Path::new(root).file_name())
                            .and_then(|name| name.to_str())
                            .map(str::to_owned)
                    })
                    .or_else(|| roots.first().cloned())?;
                Some(CodexProject { id, name, roots })
            })
            .collect::<Vec<_>>();
        let mut sessions = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut skipped = 0;
        let mut cursor = Value::Null;
        'pages: loop {
            // Every model provider, like the native files; the state DB is never repaired.
            let page = query
                .call(
                    "thread/list",
                    json!({"cursor":cursor,"limit":PAGE,"sortKey":"recency_at","modelProviders":[],"useStateDbOnly":true}),
                )
                .await?;
            for thread in page["data"].as_array().ok_or(SdkError::Protocol)? {
                let Some(session) = session(thread, &indexed_titles) else {
                    skipped += 1;
                    continue;
                };
                // Recency can change between pages and repeat a thread.
                if !seen.insert(session.id.clone()) {
                    continue;
                }
                sessions.push((session, thread["path"].as_str().map(PathBuf::from)));
                if sessions.len() == MAX_SESSIONS {
                    break 'pages;
                }
            }
            cursor = page["nextCursor"].clone();
            if !cursor.is_string() {
                break;
            }
        }
        // Finish the listing before the optional lookups. A timed-out lookup
        // can leave a response in flight on this sequential connection.
        let deadline = tokio::time::Instant::now() + RECENCY_BUDGET;
        let mut listed = Vec::with_capacity(sessions.len());
        for (mut session, path) in sessions {
            let rollout_time = path
                .and_then(|path| Sample::read(&path).ok())
                .and_then(|sample| sample.last_message_time(session.provider));
            let message_time = match rollout_time {
                Some(time) => Some(time),
                None if tokio::time::Instant::now() < deadline => {
                    tokio::time::timeout_at(deadline, last_message_time(query, &session.id))
                        .await
                        .ok()
                        .flatten()
                }
                None => None,
            };
            if let Some(time) = message_time {
                session.updated = time;
            }
            listed.push(session);
        }
        Ok((listed, skipped, codex_projects))
    })?;
    Ok(Listing {
        gone_dirs: super::gone_dirs(&sessions),
        sessions,
        warning: (skipped > 0).then(|| {
            format!("{skipped} Codex threads could not be read. / 部分 Codex 会话无法读取。")
        }),
        codex_projects: Some(codex_projects),
        ..Default::default()
    })
}

fn session(
    thread: &Value,
    indexed_titles: &std::collections::HashMap<String, String>,
) -> Option<Session> {
    let id = thread["id"].as_str().filter(|id| !id.is_empty())?;
    // updatedAt includes tool events, even those arriving after the turn ended.
    let seconds = thread["recencyAt"]
        .as_u64()
        .filter(|time| *time > 0)
        .or_else(|| thread["createdAt"].as_u64())
        .unwrap_or_default();
    let title = thread["name"]
        .as_str()
        .filter(|title| !title.trim().is_empty())
        .or_else(|| indexed_titles.get(id).map(String::as_str))
        .or_else(|| {
            thread["preview"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
        })
        .unwrap_or("");
    let originator = thread["originator"].as_str();
    Some(Session {
        provider: crate::runtime::Provider::Codex,
        id: id.to_owned(),
        title: title_line(title, id),
        cwd: thread["cwd"].as_str().unwrap_or("").to_owned(),
        source: originator.map(super::codex_source),
        source_raw: originator.map(str::to_owned),
        origin: Origin::AppServer,
        updated: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
    })
}

async fn last_message_time(query: &mut Query, id: &str) -> Option<SystemTime> {
    let mut cursor = Value::Null;
    for _ in 0..RECENCY_PAGES {
        let page = query
            .call(
                "thread/items/list",
                json!({"threadId":id,"cursor":cursor,"limit":RECENCY_PAGE,"sortDirection":"desc"}),
            )
            .await
            .ok()?;
        for entry in page["data"].as_array()? {
            let item = &entry["item"];
            let user = matches!(item["type"].as_str(), Some("userMessage" | "UserMessage"));
            if codex_item(item, &mut |_| None).is_some()
                || (user && has_blocks(&item["content"], &IMAGE_BLOCKS))
            {
                // If the newest message is undated, use the thread's fallback.
                let ms = entry["completedAtMs"]
                    .as_u64()
                    .or_else(|| entry["startedAtMs"].as_u64())?;
                return SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms));
            }
        }
        cursor = page["nextCursor"].clone();
        cursor.as_str()?;
    }
    None
}

pub(super) fn read(
    executable: &Path,
    root: &Path,
    session: &Session,
) -> Result<Transcript, String> {
    read_bounded(executable, root, session, None)
}

pub(super) fn read_bounded(
    executable: &Path,
    root: &Path,
    session: &Session,
    budget: Option<Duration>,
) -> Result<Transcript, String> {
    let (mut items, pictured, named, complete) =
        with_query(executable, root, budget, async |query| {
            let mut items: Vec<Vec<Record>> = Vec::new();
            // User messages with images, read once the rollout's bytes for them are at hand:
            // the index of their chunk in `items`, their turn and the item.
            let mut pictured = Vec::new();
            let mut messages = 0;
            let mut cursor = Value::Null;
            let mut complete = false;
            for _ in 0..MAX_PAGES {
                let page = query
                .call(
                    "thread/items/list",
                    json!({"threadId":session.id,"cursor":cursor,"limit":PAGE,"sortDirection":"desc"}),
                )
                .await?;
                for entry in page["data"].as_array().ok_or(SdkError::Protocol)? {
                    // Newest first, like the pages: reversed per item below, so an item's
                    // steps keep their order.
                    let item = &entry["item"];
                    let anchor = entry["turnId"].as_str().filter(|id| !id.is_empty());
                    let user = matches!(item["type"].as_str(), Some("userMessage" | "UserMessage"));
                    let mut chunk: Vec<_> = if user && has_blocks(&item["content"], &IMAGE_BLOCKS)
                    {
                        pictured.push((items.len(), anchor.map(str::to_owned), item.clone()));
                        messages += 1;
                        Vec::new()
                    } else {
                        let message = codex_item(item, &mut file_image).map(|message| Message {
                            anchor: anchor.map(str::to_owned),
                            ..message
                        });
                        messages += usize::from(message.is_some());
                        message.map(Record::Message).into_iter().collect()
                    };
                    chunk.extend(codex_steps(item).into_iter().map(Record::Step));
                    items.push(chunk);
                }
                cursor = page["nextCursor"].clone();
                if !cursor.is_string() {
                    complete = true;
                    break;
                }
                // One message beyond the limit is enough to mark the preview shortened.
                if messages > MAX_MESSAGES {
                    break;
                }
            }
            // Where the rollout is: what each turn's requests took is counted there, and
            // Codex saved there the bytes of images that name their files.
            let read = query
                .call(
                    "thread/read",
                    json!({"threadId":session.id,"includeTurns":false}),
                )
                .await;
            let named = read
                .ok()
                .and_then(|read| read["thread"]["path"].as_str().map(PathBuf::from));
            Ok((items, pictured, named, complete))
        })
        .map_err(|e| format!("Cannot read session: {e}"))?;
    let rollout = rollout_file(root, &session.id, named);
    // Each file image takes the bytes the rollout saved for it in its turn (in order, oldest
    // first), else its file.
    let named_images = pictured
        .iter()
        .any(|(_, _, item)| has_blocks(&item["content"], &FILE_IMAGES));
    let mut saved = rollout
        .as_deref()
        .filter(|_| named_images)
        .map(rollout_images)
        .unwrap_or_default();
    for (index, turn, item) in pictured.into_iter().rev() {
        let key = turn.clone().unwrap_or_default();
        let message = codex_item(&item, &mut |block| {
            saved_or_file(saved.get_mut(&key).and_then(|turn| turn.pop_front()), block)
        });
        if let Some(message) = message {
            items[index].insert(
                0,
                Record::Message(Message {
                    anchor: turn,
                    ..message
                }),
            );
        }
    }
    items.reverse();
    let turns = rollout.as_deref().map(rollout_turns).unwrap_or_default();
    let context_window = turns.context_window;
    let mut read = transcript(
        turns.place(items.into_iter().flatten().collect()),
        false,
        false,
        false,
        !complete,
    );
    // Thread items keep no task list; the rollout keeps the calls that changed it.
    read.context_window = context_window;
    read.plan = rollout.as_deref().map(rollout_plan).unwrap_or_default();
    Ok(read)
}

#[cfg(test)]
mod timestamp_tests {
    use super::*;

    #[test]
    fn undated_history_falls_back_to_user_recency_or_creation() {
        for (fields, expected) in [
            (json!({"recencyAt":200,"updatedAt":900}), 200),
            (json!({"recencyAt":0,"createdAt":100,"updatedAt":900}), 100),
            (json!({"updatedAt":900}), 0),
        ] {
            let mut thread = fields;
            thread["id"] = json!("thread");
            assert_eq!(
                session(&thread, &Default::default()).unwrap().updated,
                SystemTime::UNIX_EPOCH + Duration::from_secs(expected)
            );
        }
    }
}
