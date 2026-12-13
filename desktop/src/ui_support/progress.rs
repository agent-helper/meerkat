//! What the session shown is doing, in words: the status line under the last message and
//! the elapsed time in the header. `transcript` draws it.
use crate::state::sessions::Transcript;
use crate::state::{Selection, State};
use meerkat_presentation::language::Locale;
use meerkat_presentation::paths::plain_path;
use meerkat_protocol::view::{
    ActivityKind, InFlightCall, InFlightKind, PendingKind, SubagentDetails, SubagentState,
    TokenUsage,
};
use std::time::{Duration, SystemTime};

/// How long a step stays up before the next replaces it, so quick calls stay readable.
const HOLD: f64 = 0.5;

/// The status line: what runs, on what, beside how many others, and since when.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RunLine {
    pub words: String,
    pub object: Option<String>,
    /// `object` is a file path, which gives way in its folders (see `elide_path`).
    pub path: bool,
    /// The whole of `object`, every line: what hovering it shows.
    pub full: Option<String>,
    /// Other tool calls in flight beside `object`.
    pub others: usize,
    pub since: Option<SystemTime>,
    /// A spinner turns; false while it waits on the user.
    pub working: bool,
}

impl RunLine {
    /// What makes one step differ from the next; the clock and spinner do not.
    fn key(&self) -> (&str, Option<&str>, usize) {
        (&self.words, self.object.as_deref(), self.others)
    }
}

/// A Host time in milliseconds since the Unix epoch.
pub(crate) fn at_ms(ms: Option<i64>) -> Option<SystemTime> {
    let ms = u64::try_from(ms?).ok()?;
    Some(std::time::UNIX_EPOCH + Duration::from_millis(ms))
}

/// The same status projection for any visible pane, without changing selection.
pub(crate) fn run_line_of(state: &State, key: &Selection) -> Option<RunLine> {
    let locale = state.locale();
    let shown = state.shown_of(key)?;
    let summary = shown.summary?;
    let detail = shown.detail;
    let cwd = summary.cwd.as_str();
    let line = |words: &str, since, working| RunLine {
        words: words.to_owned(),
        object: None,
        path: false,
        full: None,
        others: 0,
        since,
        working,
    };
    let in_flight: &[InFlightCall] = detail.map_or(&[], |d| d.in_flight.as_slice());
    let doing = |since| match in_flight.last() {
        Some(call) => RunLine {
            words: verb(call.kind, locale).to_owned(),
            object: shown_object(call, cwd),
            path: on_path(call.kind),
            full: shown_full(call, cwd),
            others: in_flight.len() - 1,
            since,
            working: true,
        },
        None => line(locale.text("Running", "运行中"), since, true),
    };
    let state_ = &summary.state;
    let running_since = at_ms(state_.running_since_ms);
    let waiting_since = at_ms(state_.waiting_since_ms);
    let transcript = state.transcript_of(key);
    if shown.external() {
        if state_.waiting_approval || state_.waiting_input {
            let words = locale.text("Waiting for approval in the terminal", "等待终端里的审批");
            return Some(line(words, waiting_since, false));
        }
        if state_.running {
            return Some(doing(running_since));
        }
        if state_.background {
            return Some(background(locale));
        }
        return agents_line(transcript.as_ref(), locale);
    }
    if shown.draft.is_some() {
        return None;
    }
    let pending = detail.map_or(&[][..], |d| d.pending.as_slice());
    if state_.running && !pending.is_empty() {
        let asking = pending.iter().all(|p| p.kind == PendingKind::Question);
        let words = if asking {
            locale.text("Waiting for an answer", "等待回答")
        } else {
            locale.text("Waiting for approval", "等待审批")
        };
        return Some(line(words, waiting_since, false));
    }
    if state_.running && detail.is_some_and(|d| d.pending_unavailable_reason.is_some()) {
        return Some(line(
            locale.text("Waiting for an answer", "等待回答"),
            None,
            false,
        ));
    }
    if state_.running {
        if !in_flight.is_empty() {
            return Some(doing(running_since));
        }
        let replying = summary.presentation.as_ref().is_some_and(|p| p.replying);
        let words = if replying {
            locale.text("Responding", "正在回复")
        } else {
            locale.text("Thinking", "正在思考")
        };
        return Some(line(words, running_since, true));
    }
    if state_.background {
        return Some(background(locale));
    }
    agents_line(transcript.as_ref(), locale)
}

/// The turn has ended while a background command (a Bash run in the background, a Monitor)
/// still runs; since when is not known.
fn background(locale: Locale) -> RunLine {
    RunLine {
        words: locale
            .text("Background commands running", "后台命令运行中")
            .to_owned(),
        object: None,
        path: false,
        full: None,
        others: 0,
        since: None,
        working: true,
    }
}

fn agents_line(transcript: Option<&Transcript<'_>>, locale: Locale) -> Option<RunLine> {
    let agents = running_agents(transcript?);
    let n = agents.len();
    if n == 0 {
        return None;
    }
    let words = match locale {
        Locale::Chinese => format!("{n} 个后台 Agent 正在运行"),
        Locale::English => format!("{n} background {} running", plural(n, "agent")),
    };
    Some(RunLine {
        words,
        object: None,
        path: false,
        full: None,
        others: 0,
        since: agents.into_iter().filter_map(started).min(),
        working: true,
    })
}

/// `word`, or its plural for any `n` but one.
pub(crate) fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        word.to_owned()
    } else {
        format!("{word}s")
    }
}

/// `12s`, `1m 05s`, `1h 02m`, as the phone's `ActivityClock` reads.
pub(crate) fn clock(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// The clock since `since`, if it is known.
pub(crate) fn since_text(since: Option<SystemTime>) -> Option<String> {
    let elapsed = SystemTime::now().duration_since(since?).unwrap_or_default();
    Some(clock(elapsed))
}

/// `18240` as `18,240`.
pub(crate) fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `n` in three figures at most: `113`, `63.6k`, `636k`, `1.2M`.
pub(crate) fn compact(n: u64) -> String {
    let short = |value: f64, unit: &str| {
        let figures = if value < 100. {
            format!("{value:.1}")
        } else {
            format!("{value:.0}")
        };
        let figures = figures.strip_suffix(".0").unwrap_or(&figures);
        format!("{figures}{unit}")
    };
    match n {
        0..1_000 => n.to_string(),
        1_000..999_500 => short(n as f64 / 1e3, "k"),
        _ => short(n as f64 / 1e6, "M"),
    }
}

/// Duration label shown at the top of an assistant turn: `Took 5s` / `用时 5s`.
pub(crate) fn turn_duration_words(ms: u64, locale: Locale) -> String {
    let took = clock(Duration::from_millis(ms));
    match locale {
        Locale::Chinese => format!("用时 {took}"),
        Locale::English => format!("Took {took}"),
    }
}

/// Compact token count shown alongside message hover actions: `63.7k tokens`.
pub(crate) fn turn_token_words(tokens: TokenUsage) -> String {
    format!("{} tokens", compact(total(tokens)))
}

/// What a turn took, under its last reply: `Took 5s · 63.7k tokens`.
#[cfg(test)]
pub(crate) fn turn_words(turn: &meerkat_protocol::view::TurnUsage, locale: Locale) -> String {
    let mut parts = Vec::new();
    if let Some(ms) = turn.duration_ms {
        parts.push(turn_duration_words(ms, locale));
    }
    if let Some(tokens) = turn.tokens {
        parts.push(turn_token_words(tokens));
    }
    parts.join(" · ")
}

/// What a turn's tokens add up to: what went in and what came out.
fn total(tokens: TokenUsage) -> u64 {
    tokens.input + tokens.output
}

/// A turn's tokens in full, on hovering its row: the total, then input and output, each
/// with what of it the cache served or stored, or the model reasoned, where there was any.
pub(crate) fn turn_detail(tokens: TokenUsage, locale: Locale) -> String {
    let of = |count: u64, words: (&str, &str)| match locale {
        Locale::Chinese => format!("{} {}", words.1, grouped(count)),
        Locale::English => format!("{} {}", grouped(count), words.0),
    };
    let line = |words: (&str, &str), count: u64, parts: &[(u64, (&str, &str))]| {
        let parts: Vec<_> = parts
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|&(count, words)| of(count, words))
            .collect();
        let words = match locale {
            Locale::Chinese => words.1,
            Locale::English => words.0,
        };
        let head = format!("{words} {}", grouped(count));
        match (parts.is_empty(), locale) {
            (true, _) => head,
            (false, Locale::Chinese) => format!("{head}（{}）", parts.join(" · ")),
            (false, Locale::English) => format!("{head} ({})", parts.join(" · ")),
        }
    };
    let input = line(
        ("Input", "输入"),
        tokens.input,
        &[
            (tokens.cache_read, ("read from cache", "缓存读取")),
            (tokens.cache_write, ("written to cache", "缓存写入")),
        ],
    );
    let output = line(
        ("Output", "输出"),
        tokens.output,
        &[(tokens.reasoning, ("reasoning", "推理"))],
    );
    format!("{} tokens\n{input}\n{output}", grouped(total(tokens)))
}

/// The background agents still running, as the Host says (it counts none running where no
/// process runs the session).
pub(crate) fn running_agents<'a>(transcript: &Transcript<'a>) -> Vec<&'a SubagentDetails> {
    agents(transcript)
        .filter(|agent| agent_state(agent) == AgentState::Running)
        .collect()
}

/// What every view says of a background agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentState {
    Running,
    Finished(SubagentState),
    Unknown,
}

pub(crate) fn agent_state(agent: &SubagentDetails) -> AgentState {
    match agent.status {
        SubagentState::Running => AgentState::Running,
        SubagentState::Unknown(_) => AgentState::Unknown,
        status => AgentState::Finished(status),
    }
}

/// `state` in the words of the agent list and the activity step.
pub(crate) fn agent_words(state: AgentState, locale: Locale) -> &'static str {
    match state {
        AgentState::Running => locale.text("Running", "运行中"),
        AgentState::Finished(SubagentState::Failed) => locale.text("Failed", "失败"),
        AgentState::Finished(SubagentState::Stopped) => locale.text("Stopped", "已停止"),
        AgentState::Finished(_) => locale.text("Finished", "已结束"),
        AgentState::Unknown => locale.text("Unknown", "状态未知"),
    }
}

/// Every background agent of `transcript`, in the order they were launched.
pub(crate) fn agents<'a, 't>(
    transcript: &'t Transcript<'a>,
) -> impl Iterator<Item = &'a SubagentDetails> + 't {
    transcript
        .activities()
        .flat_map(|activity| &activity.steps)
        .filter_map(|step| match &step.kind {
            ActivityKind::Subagent(agent) => Some(agent),
            _ => None,
        })
}

pub(crate) fn started(agent: &SubagentDetails) -> Option<SystemTime> {
    at_ms(agent.started_at_ms)
}

/// `path` without the project folder in front, when it is inside it (whole folders only).
pub(crate) fn shown_path(path: &str, cwd: &str) -> String {
    let path = plain_path(path);
    let cwd = plain_path(cwd);
    match std::path::Path::new(&path).strip_prefix(&cwd) {
        Ok(inside) if !cwd.is_empty() && !inside.as_os_str().is_empty() => {
            inside.to_string_lossy().into_owned()
        }
        _ => path,
    }
}

/// What `call` acts on, on one line: its first with anything on it; none when there is
/// nothing to name.
pub(crate) fn shown_object(call: &InFlightCall, cwd: &str) -> Option<String> {
    shown(call, cwd, true)
}

/// What `call` acts on, every line of it.
pub(crate) fn shown_full(call: &InFlightCall, cwd: &str) -> Option<String> {
    shown(call, cwd, false)
}

/// Whether what a call of `kind` acts on is a file path.
fn on_path(kind: InFlightKind) -> bool {
    matches!(
        kind,
        InFlightKind::Editing | InFlightKind::Creating | InFlightKind::Reading
    )
}

fn shown(call: &InFlightCall, cwd: &str, first_line: bool) -> Option<String> {
    if call.kind == InFlightKind::LaunchingAgent {
        return None;
    }
    let text = if first_line {
        call.target
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())?
    } else {
        call.target.trim()
    };
    if text.is_empty() {
        return None;
    }
    Some(if on_path(call.kind) {
        shown_path(text, cwd)
    } else {
        text.to_owned()
    })
}

fn verb(kind: InFlightKind, locale: Locale) -> &'static str {
    match kind {
        InFlightKind::Running => locale.text("Running", "正在运行"),
        InFlightKind::Editing => locale.text("Editing", "正在编辑"),
        InFlightKind::Creating => locale.text("Creating", "正在创建"),
        InFlightKind::Reading => locale.text("Reading", "正在读取"),
        InFlightKind::Searching => locale.text("Searching", "正在搜索"),
        InFlightKind::SearchingWeb => locale.text("Searching the web", "正在搜索网页"),
        InFlightKind::OpeningWeb => locale.text("Opening", "正在打开网页"),
        InFlightKind::LaunchingAgent => {
            locale.text("Starting a background agent", "正在启动后台 Agent")
        }
        InFlightKind::Calling | InFlightKind::Unknown(_) => locale.text("Calling", "正在调用"),
    }
}

/// Keeps the line shown a step on the screen for `HOLD` seconds before another words,
/// object or count replaces it. `previous` is the line shown and when it began showing;
/// gives the line to show and when its content began.
pub(crate) fn held(previous: Option<(RunLine, f64)>, next: RunLine, now: f64) -> (RunLine, f64) {
    let Some((shown, at)) = previous else {
        return (next, now);
    };
    if shown.key() == next.key() {
        (next, at)
    } else if now - at < HOLD {
        (shown, at)
    } else {
        (next, now)
    }
}

/// Seconds the line shown still stays up when `held` kept it over `next`.
pub(crate) fn hold_left(shown: &RunLine, next: &RunLine, at: f64, now: f64) -> Option<f64> {
    (shown.key() != next.key()).then(|| (HOLD - (now - at)).max(0.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::view::TurnUsage;

    fn call(kind: InFlightKind, target: &str) -> InFlightCall {
        InFlightCall {
            id: "call".into(),
            kind,
            target: target.into(),
        }
    }

    #[test]
    fn clock_reads_as_the_phone_does() {
        assert_eq!(clock(Duration::from_secs(0)), "0s");
        assert_eq!(clock(Duration::from_secs(12)), "12s");
        assert_eq!(clock(Duration::from_secs(59)), "59s");
        assert_eq!(clock(Duration::from_secs(60)), "1m 00s");
        assert_eq!(clock(Duration::from_secs(3599)), "59m 59s");
        assert_eq!(clock(Duration::from_secs(3600)), "1h 00m");
        assert_eq!(clock(Duration::from_secs(65)), "1m 05s");
        assert_eq!(clock(Duration::from_secs(3720)), "1h 02m");
    }

    #[test]
    fn token_counts_shorten_to_three_figures() {
        let shown = [
            113, 1_000, 1_049, 63_553, 99_960, 636_000, 999_499, 999_500, 1_250_000,
        ]
        .map(compact);
        assert_eq!(
            shown,
            [
                "113", "1k", "1k", "63.6k", "100k", "636k", "999k", "1M", "1.2M"
            ]
        );
        assert_eq!(grouped(63_553), "63,553");
    }

    #[test]
    fn a_turn_reads_what_it_took_in_either_language() {
        let tokens = TokenUsage {
            input: 63_553,
            cache_read: 47_901,
            cache_write: 0,
            output: 113,
            reasoning: 0,
        };
        let turn = TurnUsage {
            after: 2,
            native_turn_id: None,
            duration_ms: Some(5_517),
            tokens: Some(tokens),
        };
        assert_eq!(turn_words(&turn, Locale::English), "Took 5s · 63.7k tokens");
        assert_eq!(turn_words(&turn, Locale::Chinese), "用时 5s · 63.7k tokens");
        let untimed = TurnUsage {
            duration_ms: None,
            ..turn.clone()
        };
        assert_eq!(turn_words(&untimed, Locale::English), "63.7k tokens");
        // A fork's copied turn: Codex timed it, and counted none of its requests.
        let untold = TurnUsage {
            tokens: None,
            ..turn
        };
        assert_eq!(turn_words(&untold, Locale::Chinese), "用时 5s");
        assert_eq!(
            turn_detail(tokens, Locale::Chinese),
            "63,666 tokens\n输入 63,553（缓存读取 47,901）\n输出 113"
        );
        let codex = TokenUsage {
            input: 18_048,
            cache_read: 0,
            cache_write: 0,
            output: 180,
            reasoning: 100,
        };
        assert_eq!(
            turn_detail(codex, Locale::English),
            "18,228 tokens\nInput 18,048\nOutput 180 (100 reasoning)"
        );
    }

    #[test]
    fn objects_show_one_line_and_paths_inside_the_project_relative() {
        use InFlightKind::{Editing, LaunchingAgent, Running};
        let shown = |kind, target| shown_object(&call(kind, target), "/p");
        assert_eq!(shown(Running, "cargo test"), Some("cargo test".into()));
        assert_eq!(
            shown(Running, "cargo test\nmore"),
            Some("cargo test".into())
        );
        assert_eq!(shown(Editing, "/p/src/a.rs"), Some("src/a.rs".into()));
        assert_eq!(
            shown(Editing, "/elsewhere/a.rs"),
            Some("/elsewhere/a.rs".into())
        );
        assert_eq!(
            shown(Editing, "/pp/a.rs"),
            Some("/pp/a.rs".into()),
            "only whole folders"
        );
        assert_eq!(shown_path(r"\\?\C:\outside\file", ""), r"C:\outside\file");
        #[cfg(windows)]
        assert_eq!(shown_path(r"\\?\C:\work\file", r"C:\work"), "file");
        assert_eq!(shown(LaunchingAgent, "Look"), None);
        // Nothing to name: the bare verb.
        assert_eq!(shown(Editing, ""), None);
        assert_eq!(shown(Running, "  \n"), None);
        // The first line with something on it; the whole on hover.
        let blank_first = call(Running, "  \nx\ny");
        assert_eq!(shown_object(&blank_first, "/p"), Some("x".into()));
        assert_eq!(shown_full(&blank_first, "/p"), Some("x\ny".into()));
    }

    #[test]
    fn a_step_shows_for_half_a_second_before_the_next() {
        let line = |words: &str| RunLine {
            words: words.into(),
            object: None,
            path: false,
            full: None,
            others: 0,
            since: None,
            working: true,
        };
        let (shown, at) = held(None, line("a"), 10.0);
        assert_eq!((shown.words.as_str(), at), ("a", 10.0));
        let (shown, at) = held(Some((line("a"), 10.0)), line("b"), 10.2);
        assert_eq!((shown.words.as_str(), at), ("a", 10.0));
        let (shown, at) = held(Some((line("a"), 10.0)), line("b"), 10.6);
        assert_eq!((shown.words.as_str(), at), ("b", 10.6));
    }

    #[test]
    fn only_agents_the_host_says_run_are_running() {
        let agent = |id: &str, status| SubagentDetails {
            tool_use_id: id.into(),
            agent_id: None,
            title: Some("Look".into()),
            agent_type: None,
            background: Some(true),
            status,
            started_at_ms: Some(1_000),
            duration_ms: None,
            total_tokens: None,
            tool_count: None,
            summary: None,
        };
        // The Host counts an agent of a session no process runs as unknown.
        let activity = crate::state::fixtures::work(
            0,
            vec![
                ActivityKind::Subagent(agent("a", SubagentState::Running)),
                ActivityKind::Subagent(agent("b", SubagentState::Unknown(0))),
                ActivityKind::Subagent(agent("c", SubagentState::Completed)),
            ],
        );
        let mut page = crate::state::fixtures::page(Vec::new());
        page.activities = vec![activity];
        let transcript = Transcript {
            earlier: Vec::new(),
            latest: &page,
        };
        let running = running_agents(&transcript);
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].tool_use_id, "a");
        assert_eq!(started(running[0]), at_ms(Some(1_000)));
        let states: Vec<_> = agents(&transcript).map(agent_state).collect();
        assert_eq!(
            states,
            [
                AgentState::Running,
                AgentState::Unknown,
                AgentState::Finished(SubagentState::Completed)
            ]
        );
    }
}
