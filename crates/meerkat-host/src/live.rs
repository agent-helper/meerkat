//! Sessions running in other processes: Claude Code terminals (live registry) and
//! Codex threads held by another process (writer locks + rollout files).
use super::occupancy::{self, Holder};
use super::runtime::Provider;
use notify::{RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeLive {
    pub pid: u32,
    pub session_id: String,
    pub cwd: String,
    /// The registry's `status` is `busy`: the turn is working.
    pub busy: bool,
    /// The registry's `status` is `waiting`: a permission prompt or a question is open in
    /// the terminal.
    pub waiting: bool,
    /// The registry's `status` is `shell`: the turn has ended while a background command
    /// (a Bash run in the background, a Monitor) still runs. Background agents do not show
    /// there.
    pub shell: bool,
    /// While busy or waiting, when the turn began, read from the session's transcript.
    pub turn_since: Option<SystemTime>,
    /// While waiting, when the wait began.
    pub waiting_since: Option<SystemTime>,
    /// Nothing has been sent in the session yet (a terminal just opened): its transcript is
    /// not saved, or holds no prompt or reply. Claude Code registers the id as it starts and
    /// usually saves under it with the first prompt, but may save before: an empty file
    /// (`claude remote-control`), settings and a local command (`/resume` cancelled).
    pub unsent: bool,
    /// Where it is open, from the registry's `entrypoint`.
    pub place: Place,
    /// Raw `entrypoint` recorded in Claude's live session registry, if any.
    pub entrypoint: Option<String>,
}

/// Where a session another process holds is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// Not said: Codex's writer lock names no holder, and Claude Code may be run by an
    /// editor or the SDK (meerkat's own processes among them).
    #[default]
    Unknown,
    /// Claude's desktop app, which runs Claude Code for a session as soon as it is selected
    /// there.
    ClaudeDesktop,
    /// Claude Code in a terminal.
    Terminal,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodexLive {
    pub session: Option<crate::agent_history::Session>,
    pub thread_id: String,
    pub running: bool,
    /// While running, when the turn began, read from the rollout.
    pub turn_since: Option<SystemTime>,
    pub rollout: Option<PathBuf>,
    /// No user message or turn has been persisted yet; keep watching the writer lock.
    pub unsent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveSnapshot {
    pub agy_present: BTreeSet<String>,
    pub agy_running: std::sync::Arc<BTreeSet<String>>,
    pub claude: Vec<ClaudeLive>,
    pub codex: Vec<CodexLive>,
}

impl LiveSnapshot {
    /// Whether `provider`'s session `id` runs elsewhere: `Some(running a turn)`, or
    /// `None` when it is not live. Two processes of one session: running if either is.
    pub fn status(&self, provider: Provider, id: &str) -> Option<bool> {
        fn any(mut running: impl Iterator<Item = bool>) -> Option<bool> {
            let first = running.next()?;
            Some(first || running.any(|running| running))
        }
        match provider {
            Provider::Antigravity if self.agy_running.contains(id) => Some(true),
            Provider::Antigravity => self.agy_present.contains(id).then_some(false),
            Provider::Claude => any(self
                .claude
                .iter()
                .filter(|live| live.session_id == id)
                .map(|live| live.busy)),
            Provider::Codex => any(self
                .codex
                .iter()
                .filter(|live| live.thread_id == id)
                .map(|live| live.running)),
        }
    }

    /// Whether a process of `provider`'s session `id` waits on a permission prompt or a
    /// question. Codex threads held elsewhere do not say.
    pub fn waiting(&self, provider: Provider, id: &str) -> bool {
        provider == Provider::Claude
            && self
                .claude
                .iter()
                .any(|live| live.session_id == id && live.waiting)
    }

    /// Whether a process of `provider`'s session `id` has ended its turn with a background
    /// command still running. Codex threads held elsewhere do not say.
    pub fn background(&self, provider: Provider, id: &str) -> bool {
        provider == Provider::Claude
            && self
                .claude
                .iter()
                .any(|live| live.session_id == id && live.shell)
    }

    /// When the turn of `provider`'s session `id` began, the earliest among its processes;
    /// `None` when unknown.
    pub fn turn_since(&self, provider: Provider, id: &str) -> Option<SystemTime> {
        match provider {
            Provider::Antigravity => None,
            Provider::Claude => self
                .claude
                .iter()
                .filter(|live| live.session_id == id)
                .filter_map(|live| live.turn_since)
                .min(),
            Provider::Codex => self
                .codex
                .iter()
                .filter(|live| live.thread_id == id)
                .filter_map(|live| live.turn_since)
                .min(),
        }
    }

    /// Raw `entrypoint` recorded in Claude's live registry for `id`, if any.
    pub fn entrypoint(&self, provider: Provider, id: &str) -> Option<&str> {
        (provider == Provider::Claude)
            .then(|| {
                self.claude
                    .iter()
                    .find(|live| live.session_id == id)
                    .and_then(|live| live.entrypoint.as_deref())
            })
            .flatten()
    }

    /// Where `provider`'s session `id` is open in another process: the one place its
    /// processes that say name, else [`Place::Unknown`].
    pub fn place(&self, provider: Provider, id: &str) -> Place {
        if provider == Provider::Antigravity && self.status(provider, id).is_some() {
            return Place::Terminal;
        }
        let mut known = self
            .claude
            .iter()
            .filter(|live| provider == Provider::Claude && live.session_id == id)
            .map(|live| live.place)
            .filter(|&place| place != Place::Unknown);
        match known.next() {
            Some(first) if known.all(|place| place == first) => first,
            _ => Place::Unknown,
        }
    }

    /// When the wait of `provider`'s session `id` began, as [`Self::turn_since`]. Codex
    /// threads held elsewhere do not say.
    pub fn waiting_since(&self, provider: Provider, id: &str) -> Option<SystemTime> {
        if provider != Provider::Claude {
            return None;
        }
        self.claude
            .iter()
            .filter(|live| live.session_id == id)
            .filter_map(|live| live.waiting_since)
            .min()
    }
}

/// How much of a rollout or transcript is read at a time, searching back from its end.
const TAIL_BYTES: u64 = 256 * 1024;
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(300);
/// How often liveness is rechecked while sessions are live elsewhere.
const LIVENESS: Duration = Duration::from_secs(5);
/// How often a missing config directory is looked for: nothing above it is watched.
pub(crate) const ROOT_CHECK: Duration = Duration::from_secs(30);
/// How often a watched file is looked for while nothing on its path exists yet.
const FILE_CHECK: Duration = Duration::from_secs(2);
pub(crate) const MAX_BURST: Duration = Duration::from_secs(1);
/// Before a registry entry that does not parse is read again: it may be mid-write.
const REREAD: Duration = Duration::from_millis(20);

/// Lists live Claude Code processes and Codex threads whose writer lock another
/// process holds. Entries are sorted so snapshots compare deterministically.
/// Claude's registry is read only where a process's liveness can be checked (Unix and
/// Windows): elsewhere a crashed process's entry would show its session live for good.
pub fn scan(claude_root: &Path, codex_root: &Path) -> LiveSnapshot {
    let mut claude = if cfg!(any(unix, windows)) {
        scan_claude(claude_root)
    } else {
        Vec::new()
    };
    for live in &mut claude {
        let transcript = claude_transcript(claude_root, &live.session_id);
        live.unsent = transcript.as_deref().is_none_or(|path| {
            scan_back(path, |line| {
                let row: serde_json::Value = serde_json::from_slice(line).ok()?;
                crate::agent_history::claude_turn(&row).then_some(())
            })
            .is_none()
        });
        if live.busy || live.waiting {
            live.turn_since = transcript.as_deref().and_then(turn_start);
        }
    }
    claude.sort_by_key(|live| live.pid);
    let mut codex = scan_codex(codex_root);
    codex.sort_by(|a, b| a.thread_id.cmp(&b.thread_id));
    LiveSnapshot {
        claude,
        codex,
        ..Default::default()
    }
}

/// agy leaves presence files behind. Only an exclusive lock held by the CLI
/// identifies an open terminal, independently of whether it is processing a turn.
pub(crate) fn scan_presence(root: &Path) -> BTreeSet<String> {
    let Ok(entries) = root.join("presence").read_dir() else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_stem()?.to_str()?;
            if path.extension()? != "lock" || !crate::remote::updates::valid_uuid(id) {
                return None;
            }
            let file = std::fs::File::open(&path).ok()?;
            matches!(
                file.try_lock_shared(),
                Err(std::fs::TryLockError::WouldBlock)
            )
            .then(|| id.to_owned())
        })
        .collect()
}

pub(crate) fn scan_with_agy(claude: &Path, codex: &Path, agy: Option<&Path>) -> LiveSnapshot {
    let mut snapshot = scan(claude, codex);
    snapshot.agy_present = agy.map(scan_presence).unwrap_or_default();
    snapshot
}

/// Reads with `read`, which gives `None` for something gone and `Err` for something
/// that does not parse (yet): that is read once more, after `pause`.
fn read_settled<T, E>(
    pause: Duration,
    mut read: impl FnMut() -> Option<Result<T, E>>,
) -> Option<T> {
    match read()? {
        Ok(value) => Some(value),
        Err(_) => {
            std::thread::sleep(pause);
            read()?.ok()
        }
    }
}

pub(super) fn scan_claude(root: &Path) -> Vec<ClaudeLive> {
    let Ok(entries) = std::fs::read_dir(root.join("sessions")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| {
            // Caught mid-write, an entry would drop out and its session look ended.
            let entry = read_settled(REREAD, || {
                let bytes = std::fs::read(&path).ok()?;
                Some(serde_json::from_slice::<serde_json::Value>(&bytes))
            })?;
            let session_id = entry["sessionId"].as_str()?.to_owned();
            let pid = entry["pid"]
                .as_u64()
                .or_else(|| path.file_stem()?.to_str()?.parse().ok())
                .and_then(|pid| u32::try_from(pid).ok())
                .filter(|&pid| occupancy::alive(pid))?;
            let waiting = entry["status"] == "waiting";
            Some(ClaudeLive {
                pid,
                session_id,
                cwd: entry["cwd"].as_str().unwrap_or_default().to_owned(),
                busy: entry["status"] == "busy",
                waiting,
                shell: entry["status"] == "shell",
                turn_since: None,
                // The status changes as each wait begins: every permission prompt is one.
                waiting_since: entry["statusUpdatedAt"]
                    .as_u64()
                    .filter(|_| waiting)
                    .map(|ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms)),
                unsent: false,
                place: match entry["entrypoint"].as_str() {
                    Some("claude-desktop") => Place::ClaudeDesktop,
                    Some("cli") => Place::Terminal,
                    _ => Place::Unknown,
                },
                entrypoint: entry["entrypoint"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

/// Claude Code saves session `id` as `projects/<directory>/<id>.jsonl`, the directory
/// named after the cwd it was saved from: every project directory is looked in, since the
/// cwd may have changed since.
fn claude_transcript(root: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let name = format!("{id}.jsonl");
    std::fs::read_dir(root.join("projects"))
        .ok()?
        .flatten()
        .map(|dir| dir.path().join(&name))
        .filter(|path| path.is_file())
        .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok())
}

/// When the turn the transcript at `path` ends with began: the time of its first record.
/// Each record a turn adds on the user's side (its prompt, the tools' results) carries the
/// id of the prompt it answers. `None` once the last turn has ended (the next one's prompt
/// is not written yet), and for a file without prompt ids (an older Claude Code).
fn turn_start(path: &Path) -> Option<SystemTime> {
    let mut turn: Option<(String, SystemTime)> = None;
    scan_back(path, |line| match transcript_record(line)? {
        Record::TurnEnd => Some(()),
        Record::User { prompt, at } => match &mut turn {
            None => {
                turn = Some((prompt, at));
                None
            }
            Some((current, start)) if *current == prompt => {
                *start = at;
                None
            }
            Some(_) => Some(()),
        },
    });
    turn.map(|(_, start)| start)
}

enum Record {
    User { prompt: String, at: SystemTime },
    TurnEnd,
}

/// A record of the session's own turns (not a subagent's) that names its prompt, or the
/// end of a turn; `None` for any other line, including one still being written.
fn transcript_record(line: &[u8]) -> Option<Record> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Line {
        #[serde(rename = "type")]
        kind: String,
        subtype: Option<String>,
        prompt_id: Option<String>,
        timestamp: Option<String>,
        is_sidechain: Option<bool>,
    }
    let mentions = |word: &[u8]| line.windows(word.len()).any(|w| w == word);
    // Most lines are replies and other records: skip parsing them.
    if !(mentions(b"\"promptId\"") || mentions(b"turn_duration")) {
        return None;
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    match line.kind.as_str() {
        "system" if line.subtype.as_deref() == Some("turn_duration") => Some(Record::TurnEnd),
        "user" if line.is_sidechain != Some(true) => Some(Record::User {
            prompt: line.prompt_id?,
            at: utc(&line.timestamp?)?,
        }),
        _ => None,
    }
}

/// `YYYY-MM-DDTHH:MM:SS[.fraction]Z`, as Claude Code stamps its records, to the
/// millisecond.
pub fn utc(text: &str) -> Option<SystemTime> {
    fn number(
        part: Option<&str>,
        digits: usize,
        range: std::ops::RangeInclusive<i64>,
    ) -> Option<i64> {
        let part = part.filter(|p| p.len() == digits && p.bytes().all(|b| b.is_ascii_digit()))?;
        part.parse().ok().filter(|n| range.contains(n))
    }
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let (time, fraction) = time.split_once('.').unwrap_or((time, "000"));
    let (mut date, mut time) = (date.split('-'), time.split(':'));
    let year = number(date.next(), 4, 0..=9999)?;
    let month = number(date.next(), 2, 1..=12)?;
    let day = number(date.next(), 2, 1..=31)?;
    let hour = number(time.next(), 2, 0..=23)?;
    let minute = number(time.next(), 2, 0..=59)?;
    let second = number(time.next(), 2, 0..=60)?;
    if date.next().is_some()
        || time.next().is_some()
        || fraction.is_empty()
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let millis: i64 = format!("{fraction:0<3}")[..3].parse().ok()?;
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second;
    let ms = u64::try_from(seconds * 1_000 + millis).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_millis(ms))
}

/// Days since 1970-01-01 of a Gregorian date; Howard Hinnant's days_from_civil.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, yoe) = (year.div_euclid(400), year.rem_euclid(400));
    // Months from March, so that February's leap day ends the year.
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn scan_codex(root: &Path) -> Vec<CodexLive> {
    let Ok(entries) = std::fs::read_dir(root.join("thread-writer-locks")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lock"))
        .filter_map(|path| path.file_stem()?.to_str().map(str::to_owned))
        .filter(|id| occupancy::codex(root, id) == Holder::Writer)
        .filter_map(|thread_id| {
            let rollout = find_rollout(&root.join("sessions"), &thread_id);
            let inspected = rollout
                .as_deref()
                .map(|path| crate::agent_history::inspect_session_file(Provider::Codex, path));
            let session = match inspected {
                Some(Ok(None)) => return None,
                Some(Ok(Some(session))) if session.id == thread_id => Some(session),
                _ => None,
            };
            let unsent = rollout.as_deref().is_none_or(|path| {
                scan_back(path, |line| {
                    let row: serde_json::Value = serde_json::from_slice(line).ok()?;
                    let payload = &row["payload"];
                    ((row["type"] == "event_msg"
                        && matches!(
                            payload["type"].as_str(),
                            Some(
                                "user_message"
                                    | "agent_message"
                                    | "task_started"
                                    | "task_complete"
                                    | "turn_aborted"
                            )
                        ))
                        || (row["type"] == "response_item"
                            && payload["type"] == "message"
                            && payload["role"] == "assistant"))
                        .then_some(())
                })
                .is_none()
            });
            let turn = rollout.as_deref().and_then(rollout_turn);
            Some(CodexLive {
                session,
                unsent,
                thread_id,
                running: turn.is_some(),
                turn_since: turn.flatten(),
                rollout,
            })
        })
        .collect()
}

/// Rollouts live in `YYYY/MM/DD` directories. Search newest-first and stop at the
/// first directory that has a match; among several matches take the latest modified.
fn find_rollout(dir: &Path, thread_id: &str) -> Option<PathBuf> {
    let suffix = format!("-{thread_id}.jsonl");
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for path in std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()) {
        if path.is_dir() {
            dirs.push(path);
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(&suffix))
        {
            files.push(path);
        }
    }
    if let Some(found) = files
        .into_iter()
        .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok())
    {
        return Some(found);
    }
    dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    dirs.iter().find_map(|sub| find_rollout(sub, thread_id))
}

/// While a turn runs, `Some` of when it began (unknown from an older Codex); `None`
/// otherwise. A turn is running when the last `task_started` has no later `task_complete`
/// or `turn_aborted` (an interrupted turn writes the latter). The file is searched from
/// its end until the latest of these events: a long turn writes megabytes between its
/// start and its end.
fn rollout_turn(path: &Path) -> Option<Option<SystemTime>> {
    match scan_back(path, task_event)? {
        Task::Started(at) => Some(at),
        Task::Ended => None,
    }
}

/// Gives `visit` the lines of the file at `path` from its end back, read [`TAIL_BYTES`]
/// at a time, until it returns a value; `None` when it never does or the file cannot be
/// read.
fn scan_back<T>(path: &Path, mut visit: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut end = file.metadata().ok()?.len();
    // The start of the line that runs on past the chunk read last, up to that chunk's end.
    let mut carried = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(TAIL_BYTES);
        let mut chunk = vec![0; (end - start) as usize];
        if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut chunk).is_err() {
            return None;
        }
        chunk.extend_from_slice(&carried);
        // Unless this chunk starts the file, its first line may begin in the one before.
        let whole = match chunk.iter().position(|&b| b == b'\n') {
            Some(newline) if start > 0 => newline + 1,
            Some(_) => 0,
            None if start > 0 => chunk.len(),
            None => 0,
        };
        for line in chunk[whole..].rsplit(|&b| b == b'\n') {
            if let Some(found) = visit(line) {
                return Some(found);
            }
        }
        chunk.truncate(whole);
        carried = chunk;
        end = start;
    }
    None
}

enum Task {
    /// At the time its `started_at` gives, in unix seconds.
    Started(Option<SystemTime>),
    Ended,
}

/// Whether `line` starts a turn or ends one; `None` for any other line, including one
/// still being written.
fn task_event(line: &[u8]) -> Option<Task> {
    let mentions = |word: &[u8]| line.windows(word.len()).any(|w| w == word);
    // Most lines are other events: skip parsing them.
    if !(mentions(b"task_started") || mentions(b"task_complete") || mentions(b"turn_aborted")) {
        return None;
    }
    let value = serde_json::from_slice::<serde_json::Value>(line).ok()?;
    if value["type"] != "event_msg" {
        return None;
    }
    match value["payload"]["type"].as_str()? {
        "task_started" => {
            Some(Task::Started(value["payload"]["started_at"].as_u64().map(
                |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
            )))
        }
        "task_complete" | "turn_aborted" => Some(Task::Ended),
        _ => None,
    }
}

enum Msg {
    Event,
    Stop,
}

/// Dropping the watcher stops the background thread.
pub struct LiveWatcher {
    stop: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl LiveWatcher {
    /// A watcher whose drop runs `stop`, which tells the background thread to end.
    pub(crate) fn new(stop: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self {
            stop: Some(Box::new(stop)),
        }
    }

    /// Stops a thread that waits on `tx`.
    fn stopping(tx: Sender<Msg>) -> Self {
        Self::new(move || {
            let _ = tx.send(Msg::Stop);
        })
    }
}

impl Drop for LiveWatcher {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

/// Watches the registry and lock directories (plus the rollout of each held thread)
/// and calls `on_change` from a background thread when a debounced rescan differs
/// from the previous one. The initial state is not reported; call [`scan`] for it.
/// Nothing above either root is watched: a missing root is looked for every
/// [`ROOT_CHECK`] instead.
pub fn watch(
    claude_root: PathBuf,
    codex_root: PathBuf,
    on_change: impl Fn(LiveSnapshot) + Send + 'static,
) -> Result<LiveWatcher, String> {
    watch_checking(claude_root, codex_root, None, ROOT_CHECK, on_change)
}

pub(crate) fn watch_with_agy(
    claude: PathBuf,
    codex: PathBuf,
    agy: Option<PathBuf>,
    report: impl Fn(LiveSnapshot) + Send + 'static,
) -> Result<LiveWatcher, String> {
    watch_checking(claude, codex, agy, ROOT_CHECK, report)
}

/// [`watch`], looking for a missing root every `root_check`.
fn watch_checking(
    claude_root: PathBuf,
    codex_root: PathBuf,
    agy: Option<PathBuf>,
    root_check: Duration,
    on_change: impl Fn(LiveSnapshot) + Send + 'static,
) -> Result<LiveWatcher, String> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notifier(tx.clone())?;
    let mut watched = BTreeSet::new();
    // Watches go in before the baseline scan, so nothing slips in between.
    let mut last = refresh(
        &claude_root,
        &codex_root,
        agy.as_deref(),
        &mut watcher,
        &mut watched,
    );
    // Deaths leave no file event (a killed Claude keeps its entry, a Codex holder's
    // flock just goes away), so while anything is live, recheck on a timer; and look
    // for a missing root on one. Without either, the thread blocks until an event.
    let agy_root = agy.clone();
    let poll = move |claude_root: &Path, codex_root: &Path, snapshot: &LiveSnapshot| {
        let live = !snapshot.agy_present.is_empty()
            || !snapshot.claude.is_empty()
            || !snapshot.codex.is_empty();
        let missing = !claude_root.is_dir()
            || !codex_root.is_dir()
            || agy_root.as_ref().is_some_and(|r| !r.is_dir());
        [live.then_some(LIVENESS), missing.then_some(root_check)]
            .into_iter()
            .flatten()
            .min()
    };
    let initial_poll = poll(&claude_root, &codex_root, &last);
    debounced("meerkat-live-watch", rx, initial_poll, move || {
        let snapshot = refresh(
            &claude_root,
            &codex_root,
            agy.as_deref(),
            &mut watcher,
            &mut watched,
        );
        let next = poll(&claude_root, &codex_root, &snapshot);
        if snapshot != last {
            last = snapshot.clone();
            on_change(snapshot);
        }
        next
    })?;
    Ok(LiveWatcher::stopping(tx))
}

/// Calls `on_change` from a background thread when the file at `path` changes,
/// appears or disappears, debounced as [`watch`] is. A missing file is awaited through
/// its nearest existing ancestor, but never above `boundary` (the Agent's config
/// directory); while nothing on the path exists that far, it is looked for every
/// [`FILE_CHECK`]. The initial state is not reported.
pub fn watch_file(
    path: PathBuf,
    boundary: PathBuf,
    on_change: impl Fn() + Send + 'static,
) -> Result<LiveWatcher, String> {
    watch_file_checking(path, boundary, FILE_CHECK, on_change)
}

/// SQLite may keep every new step in a reused WAL until checkpoint. Observe
/// directory events, then compare committed data on one read-only connection.
/// Opening a transcript for display can itself touch the WAL without a commit.
pub(crate) fn watch_database(
    path: PathBuf,
    on_change: impl Fn() + Send + 'static,
) -> Result<LiveWatcher, String> {
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    let parent = path.parent().ok_or("Missing database directory")?;
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    let database = path.clone();
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    #[cfg(target_os = "macos")]
    let wal_watch = {
        let events = tx.clone();
        watch_wal_writes(&wal, move || {
            let _ = events.send(Msg::Event);
        })
        .map_err(|e| e.to_string())?
    };
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event
            .is_ok_and(|e| e.need_rescan() || e.paths.iter().any(|p| p == &database || p == &wal))
        {
            let _ = events.send(Msg::Event);
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(parent, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    let mut db = None;
    let mut identity = None;
    let mut version = move || {
        let created = std::fs::metadata(&path).ok()?.created().ok();
        if db.is_none() || created != identity {
            db = rusqlite::Connection::open_with_flags(
                &path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .ok();
            identity = created;
        }
        let version: i64 = db
            .as_ref()?
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .ok()?;
        Some((created, version))
    };
    let mut last = version();
    debounced("meerkat-database-watch", rx, None, move || {
        let _keep_watcher = &watcher;
        #[cfg(target_os = "macos")]
        let _keep_wal = &wal_watch;
        let current = version();
        if current != last {
            last = current;
            on_change();
        }
        None
    })?;
    Ok(LiveWatcher::stopping(tx))
}

/// FSEvents can defer a WAL modification until the writer closes its file.
/// A vnode write notification also fires when agy keeps its SQLite handle open.
#[cfg(target_os = "macos")]
pub(crate) fn watch_wal_writes(
    wal: &Path,
    wrote: impl Fn() + Send + 'static,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    use kqueue::{EventFilter, FilterFlag, Ident};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixStream;
    let (stop, stopped) = UnixStream::pair()?;
    let mut queue = kqueue::Watcher::new()?;
    queue.add_fd(
        stopped.as_raw_fd(),
        EventFilter::EVFILT_READ,
        FilterFlag::empty(),
    )?;
    let parent = wal
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing WAL directory"))?;
    queue.add_filename(parent, EventFilter::EVFILT_VNODE, FilterFlag::NOTE_WRITE)?;
    queue.watch()?;
    let wal = wal.to_owned();
    let wal_name = wal.to_string_lossy().into_owned();
    let mut inode = None;
    let mut arm = move |queue: &mut kqueue::Watcher| -> std::io::Result<bool> {
        let current = std::fs::metadata(&wal).ok().map(|m| m.ino());
        if current == inode {
            return Ok(false);
        }
        if inode.is_some() {
            let _ = queue.remove_filename(&wal, EventFilter::EVFILT_VNODE);
        }
        inode = None;
        if current.is_some() {
            match queue.add_filename(&wal, EventFilter::EVFILT_VNODE, FilterFlag::NOTE_WRITE) {
                Ok(()) => {
                    queue.watch()?;
                    inode = current;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    };
    arm(&mut queue)?;
    std::thread::Builder::new()
        .name("meerkat-wal-events".into())
        .spawn(move || {
            while let Some(event) = queue.poll_forever(None) {
                if event.ident == Ident::Fd(stopped.as_raw_fd()) {
                    break;
                }
                match arm(&mut queue) {
                    Ok(rearmed) if rearmed || matches!(event.ident, Ident::Filename(_, ref name) if name == &wal_name) => wrote(),
                    Ok(_) => (),
                    Err(e) => { log::warn!("Cannot watch agy WAL: {e}"); break; }
                }
            }
        })?;
    Ok(stop)
}

/// [`watch_file`], looking for a path with nothing to watch every `check`.
fn watch_file_checking(
    path: PathBuf,
    boundary: PathBuf,
    check: Duration,
    on_change: impl Fn() + Send + 'static,
) -> Result<LiveWatcher, String> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notifier(tx.clone())?;
    let mut watched = BTreeSet::new();
    let mut last = arm(&path, &boundary, &mut watcher, &mut watched);
    let poll = move |watched: &BTreeSet<PathBuf>| watched.is_empty().then_some(check);
    let initial_poll = poll(&watched);
    debounced("meerkat-file-watch", rx, initial_poll, move || {
        // Events of the ancestor that awaits the file are not changes of the file.
        let stamp = arm(&path, &boundary, &mut watcher, &mut watched);
        if stamp != last {
            last = stamp;
            on_change();
        }
        poll(&watched)
    })?;
    Ok(LiveWatcher::stopping(tx))
}

/// A notify watcher whose every event goes to `tx`.
fn notifier(tx: Sender<Msg>) -> Result<notify::RecommendedWatcher, String> {
    notify::recommended_watcher(move |_: notify::Result<notify::Event>| {
        let _ = tx.send(Msg::Event);
    })
    .map_err(|err| err.to_string())
}

/// Runs `rescan` on a background thread after each burst of events in `rx`, until a
/// stop. A burst ends after a quiet [`DEBOUNCE`], or [`MAX_BURST`] after its first event:
/// a continuously written file must not starve rescans.
fn debounced(
    name: &str,
    rx: mpsc::Receiver<Msg>,
    mut poll: Option<Duration>,
    mut rescan: impl FnMut() -> Option<Duration> + Send + 'static,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            loop {
                let idle = match poll {
                    Some(every) => rx.recv_timeout(every),
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match idle {
                    Ok(Msg::Event) => {}
                    Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {
                        poll = rescan();
                        continue;
                    }
                }
                let burst_end = Instant::now() + MAX_BURST;
                loop {
                    let left = burst_end.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(DEBOUNCE.min(left)) {
                        Ok(Msg::Event) => {}
                        Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => break,
                    }
                }
                poll = rescan();
            }
        })
        .map(drop)
        .map_err(|err| err.to_string())
}

/// Size and modification time of the file at `path`; `None` while it does not exist.
type Stamp = Option<(u64, std::time::SystemTime)>;

/// What awaits `path`: the path itself, else its nearest existing ancestor not above
/// `boundary` (FSEvents streams every event under a watched directory, so a watch on a
/// home directory would see everything); `None` while nothing that far exists. The
/// path itself counts even outside `boundary`.
fn nearest(path: &Path, boundary: &Path) -> Option<PathBuf> {
    path.ancestors()
        .enumerate()
        .take_while(|&(i, ancestor)| i == 0 || ancestor.starts_with(boundary))
        .map(|(_, ancestor)| ancestor)
        .find(|ancestor| ancestor.exists())
        .map(Path::to_path_buf)
}

/// Watches `path`, or what awaits it while it is missing (see [`nearest`]), and returns
/// its stamp. When that changed the watch, stamps again: the file may have appeared
/// before its watch existed.
pub(crate) fn arm(
    path: &Path,
    boundary: &Path,
    watcher: &mut notify::RecommendedWatcher,
    watched: &mut BTreeSet<PathBuf>,
) -> Stamp {
    let stamp = || {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.len(), meta.modified().ok()?))
    };
    let mut last = stamp();
    for _ in 0..3 {
        let desired: BTreeSet<PathBuf> = nearest(path, boundary).into_iter().collect();
        if !sync_watches(watcher, watched, &desired) {
            break;
        }
        last = stamp();
    }
    last
}

/// Scans, then installs the watches that scan calls for. When that changed the watch
/// set, scans again: a file may have appeared before its new watch existed.
fn refresh(
    claude_root: &Path,
    codex_root: &Path,
    agy: Option<&Path>,
    watcher: &mut notify::RecommendedWatcher,
    watched: &mut BTreeSet<PathBuf>,
) -> LiveSnapshot {
    let mut snapshot = scan_with_agy(claude_root, codex_root, agy);
    for _ in 0..3 {
        let mut desired = desired_watches(claude_root, codex_root, &snapshot);
        if let Some(root) = agy {
            desired.extend(nearest(&root.join("presence"), root));
        }
        if !sync_watches(watcher, watched, &desired) {
            break;
        }
        snapshot = scan_with_agy(claude_root, codex_root, agy);
    }
    snapshot
}

fn desired_watches(
    claude_root: &Path,
    codex_root: &Path,
    snapshot: &LiveSnapshot,
) -> BTreeSet<PathBuf> {
    let mut set = BTreeSet::new();
    for (root, dir) in [
        (claude_root, claude_root.join("sessions")),
        (codex_root, codex_root.join("thread-writer-locks")),
    ] {
        // A missing directory is awaited through its root; a missing root is looked
        // for on a timer (see `watch`), never through a directory above it.
        set.extend(nearest(&dir, root));
    }
    set.extend(
        snapshot
            .codex
            .iter()
            .filter_map(|live| live.rollout.clone()),
    );
    set
}

pub(crate) fn sync_watches(
    watcher: &mut notify::RecommendedWatcher,
    watched: &mut BTreeSet<PathBuf>,
    desired: &BTreeSet<PathBuf>,
) -> bool {
    let mut changed = false;
    for stale in watched.difference(desired).cloned().collect::<Vec<_>>() {
        let _ = watcher.unwatch(&stale);
        watched.remove(&stale);
        changed = true;
    }
    let added: Vec<_> = desired.difference(watched).cloned().collect();
    for path in &added {
        match watcher.watch(path, RecursiveMode::NonRecursive) {
            Ok(()) => {
                watched.insert(path.clone());
                changed = true;
            }
            // Retried on the next rescan.
            Err(err) => log::warn!("cannot watch {}: {err}", path.display()),
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_presence_requires_a_held_lock() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("presence");
        std::fs::create_dir(&dir).unwrap();
        let id = "f5f5cd68-315a-4056-a1b8-8db6ea1a2670";
        let lock = std::fs::File::create(dir.join(format!("{id}.lock"))).unwrap();
        lock.lock().unwrap();
        let mut live = LiveSnapshot {
            agy_present: scan_presence(root.path()),
            ..Default::default()
        };
        assert_eq!(live.status(Provider::Antigravity, id), Some(false));
        std::sync::Arc::make_mut(&mut live.agy_running).insert(id.into());
        assert_eq!(live.status(Provider::Antigravity, id), Some(true));
        drop(lock);
        assert!(scan_presence(root.path()).is_empty());
    }

    #[test]
    fn database_watch_reports_wal_commit_once() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("session.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE steps(idx)",
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let _watch = watch_database(path.clone(), move || {
            let _ = tx.send(());
        })
        .unwrap();
        db.execute_batch("INSERT INTO steps VALUES(1)").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let reader =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        reader
            .query_row("SELECT idx FROM steps", [], |_| Ok(()))
            .unwrap();
        drop(reader);
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
    }

    #[cfg(unix)]
    fn register(claude: &Path, pid: u32, session: &str, status: &str) {
        let sessions = claude.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join(format!("{pid}.json")),
            serde_json::json!({"pid": pid, "sessionId": session, "cwd": "/work", "status": status})
                .to_string(),
        )
        .unwrap();
    }

    fn event(kind: &str) -> String {
        format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"{kind}\"}}}}\n")
    }

    fn rollout(codex: &Path, id: &str, kinds: &[&str]) -> PathBuf {
        let dir = codex.join("sessions/2026/10/18");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("rollout-2026-10-18T01-02-03-{id}.jsonl"));
        std::fs::write(&path, kinds.iter().map(|k| event(k)).collect::<String>()).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn scan_reads_live_claude_sessions_and_held_codex_threads() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, codex) = (dir.path().join("claude"), dir.path().join("codex"));
        let own = std::process::id();
        register(&claude, own, "s-1", "busy");
        // Non-entry files in the registry directory are ignored.
        std::fs::write(claude.join("sessions/5.abc.key"), "{\"peerToken\":\"x\"}").unwrap();
        std::fs::write(claude.join("sessions/6.json"), "not json").unwrap();
        let locks = codex.join("thread-writer-locks");
        std::fs::create_dir_all(&locks).unwrap();
        let held = std::fs::File::create(locks.join("t1.lock")).unwrap();
        held.lock().unwrap();
        let path = rollout(&codex, "t1", &["task_started"]);

        let snapshot = scan(&claude, &codex);
        assert_eq!(
            snapshot.claude,
            vec![ClaudeLive {
                pid: own,
                session_id: "s-1".into(),
                cwd: "/work".into(),
                busy: true,
                unsent: true,
                ..Default::default()
            }]
        );
        assert_eq!(
            snapshot.codex,
            vec![CodexLive {
                session: None,
                thread_id: "t1".into(),
                running: true,
                rollout: Some(path),
                ..Default::default()
            }]
        );
    }

    #[cfg(unix)]
    #[test]
    fn registry_status_reads_busy_and_background_commands() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, codex) = (dir.path().join("claude"), dir.path().join("codex"));
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        let own = std::process::id();
        // Whether the entry Claude Code writes with `fields` says busy, and says a
        // background command runs.
        let read = |fields: serde_json::Value| {
            let mut entry = serde_json::json!({"pid": own, "sessionId": "s-1", "cwd": "/work"});
            entry
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let path = claude.join(format!("sessions/{own}.json"));
            std::fs::write(path, entry.to_string()).unwrap();
            let snapshot = scan(&claude, &codex);
            assert_eq!(snapshot.claude.len(), 1, "{fields}");
            let background = snapshot.background(Provider::Claude, "s-1");
            assert_eq!(background, snapshot.claude[0].shell);
            (snapshot.claude[0].busy, background)
        };
        assert_eq!(read(serde_json::json!({"status": "idle"})), (false, false));
        assert_eq!(read(serde_json::json!({"status": "busy"})), (true, false));
        // A permission dialog or a question is open in the terminal: waiting, not working.
        let waiting = |what: &str| serde_json::json!({"status": "waiting", "waitingFor": what});
        assert_eq!(read(waiting("permission prompt")), (false, false));
        assert_eq!(read(waiting("input needed")), (false, false));
        // The turn ended with a background Bash or a Monitor still running.
        assert_eq!(read(serde_json::json!({"status": "shell"})), (false, true));
        assert_eq!(read(serde_json::json!({})), (false, false));
    }

    #[cfg(unix)]
    #[test]
    fn registry_entrypoint_says_where_a_session_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, codex) = (dir.path().join("claude"), dir.path().join("codex"));
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        let own = std::process::id();
        let place = |entrypoint: serde_json::Value| {
            let entry =
                serde_json::json!({"pid": own, "sessionId": "s-1", "entrypoint": entrypoint});
            std::fs::write(
                claude.join(format!("sessions/{own}.json")),
                entry.to_string(),
            )
            .unwrap();
            let snapshot = scan(&claude, &codex);
            assert_eq!(
                snapshot.claude[0].place,
                snapshot.place(Provider::Claude, "s-1")
            );
            snapshot.claude[0].place
        };
        assert_eq!(place("claude-desktop".into()), Place::ClaudeDesktop);
        assert_eq!(place("cli".into()), Place::Terminal);
        // meerkat's own processes, and those of an editor.
        assert_eq!(place("sdk-cli".into()), Place::Unknown);
        assert_eq!(place(serde_json::Value::Null), Place::Unknown);
    }

    #[test]
    fn a_session_open_in_two_places_is_open_elsewhere() {
        let live = |pid, place| ClaudeLive {
            pid,
            session_id: "s-1".into(),
            place,
            ..Default::default()
        };
        let snapshot = |claude| LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude,
            codex: Vec::new(),
        };
        // meerkat's process says nothing of the terminal that resumed its session.
        let resumed = snapshot(vec![live(1, Place::Unknown), live(2, Place::Terminal)]);
        assert_eq!(resumed.place(Provider::Claude, "s-1"), Place::Terminal);
        assert_eq!(resumed.place(Provider::Codex, "s-1"), Place::Unknown);
        assert_eq!(resumed.place(Provider::Claude, "other"), Place::Unknown);
        let both = snapshot(vec![
            live(1, Place::ClaudeDesktop),
            live(2, Place::Terminal),
        ]);
        assert_eq!(both.place(Provider::Claude, "s-1"), Place::Unknown);
    }

    #[test]
    fn registry_entry_caught_mid_write_is_read_again() {
        use std::cell::Cell;
        let pause = Duration::from_millis(1);
        // Fails once, as an entry being written would: the second read counts.
        let reads = Cell::new(0);
        let settled = read_settled(pause, || {
            reads.set(reads.get() + 1);
            Some(if reads.get() == 1 {
                Err(())
            } else {
                Ok("entry")
            })
        });
        assert_eq!((settled, reads.get()), (Some("entry"), 2));
        // Still unreadable: skipped after the one retry.
        let reads = Cell::new(0);
        let settled = read_settled(pause, || {
            reads.set(reads.get() + 1);
            Some(Err::<(), _>(()))
        });
        assert_eq!((settled, reads.get()), (None, 2));
        // Gone (the process exited): not read again.
        let reads = Cell::new(0);
        let settled = read_settled(pause, || {
            reads.set(reads.get() + 1);
            None::<Result<(), ()>>
        });
        assert_eq!((settled, reads.get()), (None, 1));
    }

    #[test]
    fn stale_registry_and_free_locks_are_not_live() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, codex) = (dir.path().join("claude"), dir.path().join("codex"));
        #[cfg(unix)]
        register(&claude, 4_000_000, "s-dead", "busy");
        let locks = codex.join("thread-writer-locks");
        std::fs::create_dir_all(&locks).unwrap();
        std::fs::write(locks.join("t2.lock"), "").unwrap();
        rollout(&codex, "t2", &["task_started"]);
        assert_eq!(scan(&claude, &codex), LiveSnapshot::default());
    }

    #[test]
    fn codex_running_follows_the_last_task_event() {
        let dir = tempfile::tempdir().unwrap();
        let running = |kinds: &[&str]| rollout_turn(&rollout(dir.path(), "x", kinds)).is_some();
        assert!(!running(&[]));
        assert!(running(&["task_started"]));
        assert!(!running(&["task_started", "task_complete"]));
        assert!(running(&["task_started", "task_complete", "task_started"]));
        assert!(!running(&["task_started", "turn_aborted"]));
        assert!(running(&[
            "task_started",
            "turn_aborted",
            "task_started",
            "agent_message"
        ]));
    }

    #[test]
    fn codex_turn_starts_when_its_task_started_says() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = rollout(dir.path(), "x", &["task_started", "task_complete"]);
        let append = |text: &str| {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
        };
        // Codex stamps a turn's start in unix seconds.
        append(&format!(
            "{}\n",
            serde_json::json!({"type": "event_msg", "payload": {"type": "task_started", "turn_id": "t", "started_at": 1_792_773_011_u64}})
        ));
        append(&event("agent_message"));
        assert_eq!(rollout_turn(&path), Some(Some(ms(1_792_773_011_000))));
        append(&event("task_complete"));
        assert_eq!(rollout_turn(&path), None);
        // An older Codex: running, since an unknown time.
        append(&event("task_started"));
        assert_eq!(rollout_turn(&path), Some(None));
    }

    #[test]
    fn codex_running_survives_a_turn_longer_than_the_tail() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = rollout(dir.path(), "big", &["task_complete", "task_started"]);
        let append = |text: &str| {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
        };
        // One line longer than a whole chunk, then more than two chunks of other events:
        // lines straddle every chunk boundary on the way back to `task_started`.
        let long = format!(
            "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"agent_message\",\"message\":\"{}\"}}}}\n",
            "x".repeat(300 * 1024)
        );
        append(&long);
        append(&event("agent_message").repeat(12_000));
        assert!(std::fs::metadata(&path).unwrap().len() > 600 * 1024 + TAIL_BYTES);
        assert!(
            rollout_turn(&path).is_some(),
            "the turn started before the tail"
        );
        // A line still being written ends the file: it is skipped, not misread.
        append("{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_comp");
        assert!(rollout_turn(&path).is_some());
        append("lete\"}}\n");
        assert!(rollout_turn(&path).is_none(), "the turn has finished");
    }

    #[test]
    fn missing_root_is_not_watched_above_itself() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (claude, codex) = (root.join("claude"), root.join("codex"));
        let none = LiveSnapshot::default();
        assert!(
            desired_watches(&claude, &codex, &none).is_empty(),
            "neither root exists: nothing is watched, least of all their parent"
        );
        // A root without its registry awaits it through the root itself.
        std::fs::create_dir(&codex).unwrap();
        assert_eq!(
            desired_watches(&claude, &codex, &none),
            BTreeSet::from([codex.clone()])
        );
        std::fs::remove_dir(&codex).unwrap();

        // The watcher looks for a missing root on a timer, shortened here from 30 s.
        // Claude's registry is read on Unix only.
        #[cfg(unix)]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            let _watcher = watch_checking(
                claude.clone(),
                codex,
                None,
                Duration::from_millis(200),
                move |snapshot| {
                    let _ = tx.send(snapshot);
                },
            )
            .unwrap();
            std::fs::create_dir(&claude).unwrap();
            // Long enough for a check to find the root and watch it.
            std::thread::sleep(Duration::from_millis(600));
            register(&claude, std::process::id(), "s-1", "idle");
            let snapshot = rx.recv_timeout(Duration::from_secs(3)).expect("callback");
            assert_eq!(snapshot.claude.len(), 1);
            assert_eq!(snapshot.claude[0].session_id, "s-1");
        }
    }

    #[test]
    fn watch_file_never_watches_above_its_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // The Agent's config directory itself is missing.
        let boundary = root.join("claude");
        let path = boundary.join("projects/-work/s-1.jsonl");
        assert_eq!(nearest(&path, &boundary), None, "its parent is not watched");
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch_file_checking(
            path.clone(),
            boundary,
            Duration::from_millis(200),
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "one\n").unwrap();
        rx.recv_timeout(Duration::from_secs(3))
            .expect("found by the check, then reported");
    }

    // Claude's registry is read on Unix only.
    #[cfg(unix)]
    #[test]
    fn watch_reports_changes_once_after_debounce() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (claude, codex) = (root.join("claude"), root.join("codex"));
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch(claude.clone(), codex, move |snapshot| {
            let _ = tx.send(snapshot);
        })
        .unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "no callback for the initial state"
        );

        let own = std::process::id();
        register(&claude, own, "s-1", "idle");
        let snapshot = rx.recv_timeout(Duration::from_secs(2)).expect("callback");
        assert_eq!(snapshot.claude.len(), 1);
        assert_eq!(snapshot.claude[0].session_id, "s-1");

        register(&claude, own, "s-1", "idle");
        assert!(
            rx.recv_timeout(Duration::from_millis(800)).is_err(),
            "unchanged rewrite is not reported"
        );
    }

    #[test]
    fn snapshot_status_tells_running_from_idle_and_absent() {
        use crate::runtime::Provider;
        let claude = |busy: bool| ClaudeLive {
            pid: 1,
            session_id: "s-1".into(),
            cwd: "/work".into(),
            busy,
            ..Default::default()
        };
        let snapshot = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            // Two processes of one session: running if either is.
            claude: vec![claude(false), claude(true)],
            codex: vec![CodexLive {
                session: None,
                thread_id: "t-1".into(),
                running: false,
                rollout: None,
                ..Default::default()
            }],
        };
        assert_eq!(snapshot.status(Provider::Claude, "s-1"), Some(true));
        assert_eq!(snapshot.status(Provider::Codex, "t-1"), Some(false));
        assert_eq!(snapshot.status(Provider::Codex, "s-1"), None);
        assert_eq!(snapshot.status(Provider::Claude, "s-2"), None);
    }

    #[test]
    fn watch_file_reports_each_change_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("s-1.jsonl");
        std::fs::write(&path, "one\n").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch_file(path.clone(), root, move || {
            let _ = tx.send(());
        })
        .unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "no callback for the initial state"
        );
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("two\n");
        std::fs::write(&path, &text).unwrap();
        rx.recv_timeout(Duration::from_secs(2)).expect("callback");
        assert!(
            rx.recv_timeout(Duration::from_millis(800)).is_err(),
            "one change, one callback"
        );
    }

    #[test]
    fn watch_file_waits_for_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        // Neither the file nor its project directory exists yet.
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("projects/-work/s-1.jsonl");
        assert_eq!(nearest(&path, &root), Some(root.clone()));
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch_file(path.clone(), root, move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(800)).is_err(),
            "a new directory alone is no change of the file"
        );
        std::fs::write(&path, "one\n").unwrap();
        rx.recv_timeout(Duration::from_secs(2))
            .expect("the file appearing is a change");
    }

    // Claude's registry is read on Unix only.
    #[cfg(unix)]
    #[test]
    fn continuous_writes_do_not_starve_the_rescan() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (claude, codex) = (root.join("claude"), root.join("codex"));
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch(claude.clone(), codex, move |snapshot| {
            let _ = tx.send(snapshot);
        })
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let noise = {
            let (stop, path) = (stop.clone(), claude.join("sessions/noise.tmp"));
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                while started.elapsed() < Duration::from_millis(2500) {
                    let _ = std::fs::write(&path, started.elapsed().as_millis().to_string());
                    std::thread::sleep(Duration::from_millis(50));
                }
                stop.store(true, Ordering::SeqCst);
            })
        };
        std::thread::sleep(Duration::from_millis(300));
        register(&claude, std::process::id(), "s-1", "busy");
        let snapshot = rx.recv_timeout(Duration::from_millis(1800));
        assert!(
            !stop.load(Ordering::SeqCst) && snapshot.is_ok(),
            "callback must arrive while writes continue"
        );
        noise.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dead_holders_drop_out_without_file_events() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (claude, codex) = (root.join("claude"), root.join("codex"));
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        register(&claude, child.id(), "s-gone", "busy");
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch(claude.clone(), codex, move |snapshot| {
            let _ = tx.send(snapshot);
        })
        .unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        let snapshot = rx.recv_timeout(Duration::from_secs(7)).expect("callback");
        assert!(snapshot.claude.is_empty());
    }

    fn ms(ms: u64) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + Duration::from_millis(ms)
    }

    /// A Claude Code transcript record of turn `prompt` (a user's message or a tool's
    /// result: either carries it), made at `at`.
    fn user(prompt: &str, at: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({"type": "user", "promptId": prompt, "timestamp": at, "message": {"content": "go"}})
        )
    }

    fn reply(at: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({"type": "assistant", "timestamp": at, "message": {"content": []}})
        )
    }

    /// What Claude Code writes when a turn ends.
    fn turn_end(at: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({"type": "system", "subtype": "turn_duration", "timestamp": at})
        )
    }

    #[test]
    fn utc_timestamps_read_to_the_millisecond() {
        assert_eq!(utc("2026-10-25T16:46:00.694Z"), Some(ms(1_792_946_760_694)));
        assert_eq!(utc("1970-01-01T00:00:00Z"), Some(ms(0)));
        assert_eq!(utc("2024-02-29T23:59:59.5Z"), Some(ms(1_709_251_199_500)));
        assert_eq!(
            utc("2026-10-25T16:46:00.123456Z"),
            Some(ms(1_792_946_760_123))
        );
        for bad in [
            "",
            "2026-10-25",
            "2026-10-25T16:46:00",
            "2026-10-25T16:46:00+08:00",
            "2026-13-01T00:00:00Z",
            "x026-10-25T16:46:00Z",
        ] {
            assert_eq!(utc(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_turn_starts_at_its_first_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let write = |text: String| std::fs::write(&path, text).unwrap();
        let earlier = user("p1", "2026-10-25T16:00:00.000Z")
            + &reply("2026-10-25T16:00:05.000Z")
            + &turn_end("2026-10-25T16:00:05.100Z");
        // Its prompt, the tools' results and the replies all carry the turn's prompt id; a
        // subagent's records do not count.
        let running = earlier.clone()
            + &user("p2", "2026-10-25T16:46:00.694Z")
            + &reply("2026-10-25T16:46:03.000Z")
            + &user("p2", "2026-10-25T16:46:04.000Z")
            + &format!(
                "{}\n",
                serde_json::json!({"type": "user", "isSidechain": true, "promptId": "sub", "timestamp": "2026-10-25T16:46:05.000Z"})
            );
        write(running.clone());
        assert_eq!(turn_start(&path), Some(ms(1_792_946_760_694)));
        // A line still being written ends the file: skipped, not misread.
        write(running + "{\"type\":\"user\",\"promptId\":\"p3\",\"timest");
        assert_eq!(turn_start(&path), Some(ms(1_792_946_760_694)));
        // The last turn has ended and the next one's prompt is not written yet: unknown,
        // not the turn before.
        write(earlier);
        assert_eq!(turn_start(&path), None);
        write(String::new());
        assert_eq!(turn_start(&path), None);
        assert_eq!(turn_start(&dir.path().join("missing.jsonl")), None);
    }

    #[test]
    fn a_turn_longer_than_the_tail_starts_at_its_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        // A tool's result longer than a chunk, then more than two chunks of other records:
        // lines straddle every chunk boundary on the way back to the prompt.
        let long = format!(
            "{}\n",
            serde_json::json!({"type": "user", "promptId": "p2", "timestamp": "2026-10-25T16:47:00.000Z", "message": {"content": "x".repeat(300 * 1024)}})
        );
        let text = user("p1", "2026-10-25T16:00:00.000Z")
            + &user("p2", "2026-10-25T16:46:00.694Z")
            + &long
            + &reply("2026-10-25T16:48:00.000Z").repeat(8_000);
        std::fs::write(&path, text).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 600 * 1024 + TAIL_BYTES);
        assert_eq!(turn_start(&path), Some(ms(1_792_946_760_694)));
    }

    #[cfg(unix)]
    #[test]
    fn registry_and_transcript_time_a_terminal_turn() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, codex) = (dir.path().join("claude"), dir.path().join("codex"));
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        // Saved under the directory of the project it was started in, not its cwd now.
        let saved = claude.join("projects/-work-started-here");
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::write(
            saved.join("s-1.jsonl"),
            user("p1", "2026-10-25T16:46:00.694Z"),
        )
        .unwrap();
        let own = std::process::id();
        let read = |fields: serde_json::Value| {
            let mut entry = serde_json::json!({"pid": own, "sessionId": "s-1", "cwd": "/work", "statusUpdatedAt": 1_792_946_800_000_u64});
            entry
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            std::fs::write(
                claude.join(format!("sessions/{own}.json")),
                entry.to_string(),
            )
            .unwrap();
            scan(&claude, &codex).claude.remove(0)
        };
        let busy = read(serde_json::json!({"status": "busy"}));
        assert!(busy.busy && !busy.waiting);
        assert_eq!(busy.turn_since, Some(ms(1_792_946_760_694)));
        assert_eq!(busy.waiting_since, None);
        // A permission prompt is open: the wait began when the status last changed.
        let waiting =
            read(serde_json::json!({"status": "waiting", "waitingFor": "permission prompt"}));
        assert!(!waiting.busy && waiting.waiting);
        assert_eq!(waiting.turn_since, Some(ms(1_792_946_760_694)));
        assert_eq!(waiting.waiting_since, Some(ms(1_792_946_800_000)));
        // Idle: no turn runs.
        let idle = read(serde_json::json!({"status": "idle"}));
        assert!(!idle.busy && !idle.waiting);
        assert_eq!((idle.turn_since, idle.waiting_since), (None, None));
        // A Claude Code without the times: none.
        let entry = serde_json::json!({"pid": own, "sessionId": "s-2", "cwd": "/work", "status": "waiting"});
        std::fs::write(
            claude.join(format!("sessions/{own}.json")),
            entry.to_string(),
        )
        .unwrap();
        let old = scan(&claude, &codex).claude.remove(0);
        assert!(old.waiting);
        assert_eq!((old.turn_since, old.waiting_since), (None, None));
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_has_sent_nothing_until_its_transcript_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, codex) = (dir.path().join("claude"), dir.path().join("codex"));
        let own = std::process::id();
        register(&claude, own, "s-1", "idle");
        assert!(scan(&claude, &codex).claude[0].unsent);
        // Claude Code may save the file before the first prompt: empty (remote control), or
        // with settings, hook output and a local command (`/resume` cancelled).
        let saved = claude.join("projects/-work");
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::write(saved.join("s-1.jsonl"), "").unwrap();
        assert!(scan(&claude, &codex).claude[0].unsent);
        let setup = [
            serde_json::json!({"type": "permission-mode", "permissionMode": "auto", "sessionId": "s-1"}),
            serde_json::json!({"type": "attachment", "isSidechain": false, "attachment": {"type": "hook_success", "hookEvent": "SessionStart"}}),
            serde_json::json!({"type": "system", "subtype": "local_command", "isSidechain": false, "content": "<command-name>/resume</command-name>"}),
            serde_json::json!({"type": "user", "isMeta": true, "message": {"role": "user", "content": "Caveat"}}),
        ]
        .map(|row| format!("{row}\n"))
        .concat();
        std::fs::write(saved.join("s-1.jsonl"), &setup).unwrap();
        assert!(scan(&claude, &codex).claude[0].unsent);
        // The first prompt is sent, saved under the directory of the project it started in.
        std::fs::write(
            saved.join("s-1.jsonl"),
            setup + &user("p1", "2026-10-25T16:46:00.694Z"),
        )
        .unwrap();
        assert!(!scan(&claude, &codex).claude[0].unsent);
    }

    #[test]
    fn snapshot_times_take_a_session_s_earliest_process() {
        use crate::runtime::Provider;
        let claude = |turn: Option<u64>, waiting: Option<u64>| ClaudeLive {
            pid: 1,
            session_id: "s-1".into(),
            cwd: "/work".into(),
            busy: waiting.is_none(),
            waiting: waiting.is_some(),
            turn_since: turn.map(ms),
            waiting_since: waiting.map(ms),
            ..Default::default()
        };
        let snapshot = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![
                claude(Some(20), None),
                claude(Some(10), Some(30)),
                claude(None, Some(40)),
            ],
            codex: vec![CodexLive {
                thread_id: "t-1".into(),
                running: true,
                turn_since: Some(ms(50)),
                ..Default::default()
            }],
        };
        assert_eq!(snapshot.turn_since(Provider::Claude, "s-1"), Some(ms(10)));
        assert_eq!(
            snapshot.waiting_since(Provider::Claude, "s-1"),
            Some(ms(30))
        );
        assert!(snapshot.waiting(Provider::Claude, "s-1"));
        assert_eq!(snapshot.turn_since(Provider::Claude, "s-2"), None);
        assert!(!snapshot.waiting(Provider::Claude, "s-2"));
        assert_eq!(snapshot.turn_since(Provider::Codex, "s-1"), None);
        // A Codex rollout tells when its turn began, but not when a wait did.
        assert_eq!(snapshot.turn_since(Provider::Codex, "t-1"), Some(ms(50)));
        assert_eq!(snapshot.waiting_since(Provider::Codex, "t-1"), None);
        assert!(!snapshot.waiting(Provider::Codex, "t-1"));
    }
}

#[cfg(all(test, unix))]
mod codex_metadata_regressions {
    use super::*;
    #[test]
    fn codex_without_a_prompt_is_unsent_until_its_first_turn() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("thread-writer-locks")).unwrap();
        let lock = std::fs::File::create(root.join("thread-writer-locks/new.lock")).unwrap();
        lock.lock().unwrap();
        let read = || scan(&root.join("claude"), root).codex.remove(0);
        assert!(read().unsent);
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        let path = root.join("sessions/rollout-test-new.jsonl");
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"new","source":"cli"}});
        std::fs::write(&path, format!("{meta}\n")).unwrap();
        assert!(read().unsent);
        let prompt = serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":"","images":["image.png"]}});
        std::fs::write(&path, format!("{meta}\n{prompt}\n")).unwrap();
        assert!(!read().unsent, "image-only prompts count too");
    }

    #[test]
    fn live_codex_keeps_conversation_metadata_and_skips_helper_rollouts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("codex");
        std::fs::create_dir_all(root.join("thread-writer-locks")).unwrap();
        std::fs::create_dir_all(root.join("sessions/2026/10/21")).unwrap();
        let mut held = Vec::new();
        for (id, source) in [
            ("main", serde_json::json!("cli")),
            (
                "helper",
                serde_json::json!({"subagent":{"thread_spawn":{}}}),
            ),
        ] {
            let lock =
                std::fs::File::create(root.join(format!("thread-writer-locks/{id}.lock"))).unwrap();
            lock.lock().unwrap();
            held.push(lock);
            let meta = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":"/work/project","source":source}});
            let prompt = serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":"Investigate the failing build"}});
            std::fs::write(
                root.join(format!("sessions/2026/10/21/rollout-test-{id}.jsonl")),
                format!("{meta}\n{prompt}\n"),
            )
            .unwrap();
        }
        let snapshot = scan(&dir.path().join("claude"), &root);
        assert_eq!(
            snapshot.codex.len(),
            1,
            "helper threads must not reappear through writer locks"
        );
        let session = snapshot.codex[0].session.as_ref().unwrap();
        assert_eq!(session.title, "Investigate the failing build");
        assert_eq!(session.cwd, "/work/project");
    }
}
