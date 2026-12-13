//! The plan usage of the account each Agent's CLI is logged in with on this Host. The
//! Agent reads it with its own login: Claude Code answers `get_usage`, Codex's app-server
//! `account/rateLimits/read`; Meerkat never handles that login.
//!
//! One shared result per Agent. A client's read starts a fetch only when none was made,
//! the last is older than [`FRESH_FOR`], or the client asks for a refresh; nothing polls.
//! What the Agents report in the sessions Meerkat runs keeps it current in between: Codex's
//! `account/rateLimits/updated` is merged in, and Claude's `rate_limit_event` (sent when the
//! limit's standing changes) marks it out of date, so the clients watching read it again.
//! While one watches, a Claude session's activity also reads it once out of date, through
//! that session's process.
use crate::runtime::Provider;
use meerkat_protocol::view::{
    AccountUsage, MAX_USAGE_WINDOWS, UsageWindow, UsageWindowKind, UsedPercent,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

/// A result older than this is read again when a client reads it.
pub const FRESH_FOR: Duration = Duration::from_secs(10 * 60);
/// A Claude `rate_limit_event` marks the result out of date at most this soon after a read.
const SIGNAL_AFTER: Duration = Duration::from_secs(60);
const FIVE_HOURS: u32 = 5 * 60;
const WEEK: u32 = 7 * 24 * 60;

/// Where a read of one Agent stands, as clients are told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageState {
    /// Never read.
    Unknown,
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Default)]
struct Entry {
    usage: Option<AccountUsage>,
    error: Option<String>,
    /// When the last read ended, or the last report was merged in; `None`: out of date.
    fresh_at: Option<SystemTime>,
    retry_after: Option<SystemTime>,
    failures: u32,
    reading: bool,
    /// The read runs in a process of its own, which always answers.
    probing: bool,
    revision: u64,
}

#[derive(Debug, Default)]
pub struct AccountUsages {
    entries: HashMap<Provider, Entry>,
    reads: Vec<Provider>,
}

impl AccountUsages {
    /// A client reads `provider`'s usage at `now`: a fetch starts unless one runs, when it
    /// is out of date or `refresh` asks for it.
    pub fn want(&mut self, provider: Provider, refresh: bool, now: SystemTime) {
        if self.start(provider, refresh, now) {
            self.queue(provider);
        }
    }

    /// Whether a read of `provider` starts at `now`: none runs, and the usage is out of date
    /// or `force` asks for it. The caller then asks a running session, or [`queue`]s it.
    ///
    /// [`queue`]: Self::queue
    pub fn start(&mut self, provider: Provider, force: bool, now: SystemTime) -> bool {
        self.start_read(provider, force, false, now)
    }

    pub fn start_read(
        &mut self,
        provider: Provider,
        force: bool,
        visible: bool,
        now: SystemTime,
    ) -> bool {
        let entry = self.entries.entry(provider).or_default();
        if entry.reading || (!force && entry.retry_after.is_some_and(|until| now < until)) {
            return false;
        }
        let ttl = match (visible, provider) {
            (true, Provider::Antigravity) => Duration::from_secs(120),
            (true, _) => Duration::from_secs(60),
            _ => FRESH_FOR,
        };
        let reset_due = visible
            && entry.usage.as_ref().is_some_and(|usage| {
                usage
                    .windows
                    .iter()
                    .filter_map(|window| window.resets_at)
                    .any(|reset| {
                        let due = reset.saturating_add(5).saturating_mul(1000);
                        entry.fresh_at.is_some_and(|at| millis(at) < due) && due <= millis(now)
                    })
            });
        let stale = entry
            .fresh_at
            .is_none_or(|at| now.duration_since(at).unwrap_or_default() >= ttl);
        if !(force || stale || reset_due || entry.retry_after.is_some()) {
            return false;
        }
        entry.reading = true;
        entry.revision += 1;
        true
    }

    /// A read [`start`](Self::start)ed goes to a process of its own.
    pub fn queue(&mut self, provider: Provider) {
        if !self.reads.contains(&provider) {
            self.reads.push(provider);
        }
    }

    /// A process of its own reads `provider`'s usage (see [`queue`](Self::queue)).
    pub fn probing(&mut self, provider: Provider) {
        self.entries.entry(provider).or_default().probing = true;
    }

    /// A session asked for `provider`'s usage may have ended without answering: unless a
    /// process of its own reads it, the next read asks again.
    pub fn lost(&mut self, provider: Provider) {
        if let Some(entry) = self.entries.get_mut(&provider)
            && entry.reading
            && !entry.probing
            && !self.reads.contains(&provider)
        {
            entry.reading = false;
            entry.revision += 1;
        }
    }

    /// The fetches to start, taken.
    pub fn take_reads(&mut self) -> Vec<Provider> {
        std::mem::take(&mut self.reads)
    }

    /// What a fetch of `provider` found. A failure keeps the usage read before.
    pub fn read(
        &mut self,
        provider: Provider,
        read: Result<AccountUsage, String>,
        now: SystemTime,
    ) {
        let entry = self.entries.entry(provider).or_default();
        entry.reading = false;
        entry.probing = false;
        entry.revision += 1;
        match read {
            Ok(usage) => {
                entry.fresh_at = Some(now);
                entry.retry_after = None;
                entry.failures = 0;
                entry.usage = Some(usage);
                entry.error = None;
            }
            Err(error) => {
                log::warn!("Cannot read {provider:?}'s account usage: {error}");
                entry.failures = entry.failures.saturating_add(1);
                let delay = (60u64 << (entry.failures - 1).min(4)).min(600);
                entry.retry_after = now.checked_add(Duration::from_secs(delay));
                entry.error = Some(error);
            }
        }
    }

    /// A message from a session Meerkat runs, which may report the account's limits.
    pub fn observe(&mut self, payload: &Value, now: SystemTime) {
        if payload["method"] == "account/rateLimits/updated" {
            let windows = codex_windows(&payload["params"]["rateLimits"], None);
            let entry = self.entries.entry(Provider::Codex).or_default();
            let Some(usage) = &mut entry.usage else {
                // Sparse: a first full read still has to tell the whole of it.
                return;
            };
            if windows.is_empty() {
                return;
            }
            for window in windows {
                match usage.windows.iter().position(|w| same_window(w, &window)) {
                    Some(kept) => usage.windows[kept] = window,
                    None if usage.windows.len() < MAX_USAGE_WINDOWS => usage.windows.push(window),
                    None => {}
                }
            }
            if let Some(plan) = plan(&payload["params"]["rateLimits"]["planType"]) {
                usage.plan = Some(plan);
            }
            usage.plan_limits = true;
            usage.read_at_ms = millis(now);
            entry.fresh_at = Some(now);
            entry.retry_after = None;
            entry.failures = 0;
            entry.error = None;
            entry.revision += 1;
        } else if payload["type"] == "rate_limit_event" {
            let entry = self.entries.entry(Provider::Claude).or_default();
            let recent = entry
                .fresh_at
                .is_some_and(|at| now.duration_since(at).unwrap_or_default() < SIGNAL_AFTER);
            if entry.usage.is_some() && entry.fresh_at.is_some() && !recent {
                entry.fresh_at = None;
                entry.revision += 1;
            }
        }
    }

    /// Where `provider`'s read stands, the usage last read and the last read's error.
    pub fn view(&self, provider: Provider) -> (UsageState, Option<&AccountUsage>, Option<&str>) {
        let Some(entry) = self.entries.get(&provider) else {
            return (UsageState::Unknown, None, None);
        };
        let state = if entry.reading {
            UsageState::Loading
        } else if entry.error.is_some() {
            UsageState::Failed
        } else if entry.usage.is_some() {
            UsageState::Ready
        } else {
            UsageState::Unknown
        };
        (state, entry.usage.as_ref(), entry.error.as_deref())
    }

    /// Changes with anything [`view`](Self::view) tells, or with the result going out of
    /// date.
    pub fn revision(&self, provider: Provider) -> u64 {
        self.entries
            .get(&provider)
            .map_or(0, |entry| entry.revision)
    }
}

fn millis(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn same_window(a: &UsageWindow, b: &UsageWindow) -> bool {
    a.kind == b.kind && a.scope == b.scope && a.duration_minutes == b.duration_minutes
}

/// A plan or scope name an Agent gave: shown as is, so only a short line of text.
fn label(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty() && text.len() <= max && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

fn plan(value: &Value) -> Option<String> {
    label(value, 64)
}

/// Unix seconds of an ISO 8601 time in UTC (`Z` or `+00:00`), as Claude Code gives them.
fn unix_seconds(text: &str) -> Option<i64> {
    let text = text
        .strip_suffix("+00:00")
        .map_or(text.to_owned(), |t| format!("{t}Z"));
    let at = crate::live::utc(&text)?;
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(secs).ok()
}

/// Each statusLine bucket reports a remaining fraction. A missing value, credit balance,
/// or disabled bucket does not represent a percentage.
pub(crate) fn from_antigravity(row: &Value, now: SystemTime) -> Result<AccountUsage, String> {
    let mut windows = Vec::new();
    for (id, bucket) in row["quota"].as_object().into_iter().flatten() {
        let Some(left) = bucket["remaining_fraction"]
            .as_f64()
            .filter(|n| (0.0..=1.0).contains(n))
        else {
            continue;
        };
        if bucket["disabled"] == true {
            continue;
        }
        let (group, kind, minutes) = if let Some(group) = id.strip_suffix("-5h") {
            (group, UsageWindowKind::FiveHour, Some(FIVE_HOURS))
        } else if let Some(group) = id.strip_suffix("-weekly") {
            (group, UsageWindowKind::Weekly, Some(WEEK))
        } else {
            (id.as_str(), UsageWindowKind::Unknown(0), None)
        };
        let scope = match group {
            "3p" => "Claude / GPT",
            "gemini" => "Gemini",
            other => other,
        };
        if scope.is_empty() || scope.len() > 128 || scope.chars().any(char::is_control) {
            continue;
        }
        windows.push(UsageWindow {
            kind,
            scope: Some(scope.to_owned()),
            used: UsedPercent::new((1.0 - left) * 100.0).unwrap(),
            resets_at: bucket["reset_time"]
                .as_str()
                .and_then(unix_seconds)
                .or_else(|| {
                    (millis(now) / 1000).checked_add(bucket["reset_in_seconds"].as_i64()?.max(0))
                }),
            duration_minutes: minutes,
        });
        if windows.len() == MAX_USAGE_WINDOWS {
            break;
        }
    }
    if windows.is_empty() {
        return Err("Antigravity reported no percentage-based account quota".into());
    }
    Ok(AccountUsage {
        plan: plan(&row["plan_tier"]),
        plan_limits: true,
        windows,
        read_at_ms: millis(now),
    })
}

/// What Claude Code's `get_usage` answered: the plan's 5-hour and weekly windows, those
/// kept for one model, and the weekly windows per model it lists.
pub fn from_claude(answer: &Value, now: SystemTime) -> Result<AccountUsage, String> {
    if !answer.is_object() || answer["rate_limits_available"].as_bool().is_none() {
        return Err("Claude Code gave no usage".into());
    }
    let limits = &answer["rate_limits"];
    let plan_limits = answer["rate_limits_available"] == true && limits.is_object();
    let mut windows: Vec<UsageWindow> = Vec::new();
    if plan_limits {
        let named = [
            ("five_hour", UsageWindowKind::FiveHour, None, FIVE_HOURS),
            ("seven_day", UsageWindowKind::Weekly, None, WEEK),
            (
                "seven_day_opus",
                UsageWindowKind::Weekly,
                Some("Opus"),
                WEEK,
            ),
            (
                "seven_day_sonnet",
                UsageWindowKind::Weekly,
                Some("Sonnet"),
                WEEK,
            ),
        ];
        let per_model = limits["model_scoped"].as_array().into_iter().flatten();
        let windows_read = named
            .into_iter()
            .map(|(key, kind, scope, minutes)| {
                (&limits[key], kind, scope.map(String::from), minutes)
            })
            .chain(per_model.map(|row| {
                let scope = label(&row["display_name"], 128);
                (row, UsageWindowKind::Weekly, scope, WEEK)
            }));
        for (row, kind, scope, minutes) in windows_read {
            let Some(used) = row["utilization"].as_f64().and_then(UsedPercent::new) else {
                continue;
            };
            let window = UsageWindow {
                kind,
                scope,
                used,
                resets_at: row["resets_at"].as_str().and_then(unix_seconds),
                duration_minutes: Some(minutes),
            };
            // A model's weekly window may be both named and listed.
            if windows.len() < MAX_USAGE_WINDOWS
                && !windows.iter().any(|w| {
                    w.kind == window.kind
                        && w.scope.as_deref().map(str::to_lowercase)
                            == window.scope.as_deref().map(str::to_lowercase)
                })
            {
                windows.push(window);
            }
        }
    }
    Ok(AccountUsage {
        plan: plan(&answer["subscription_type"]),
        plan_limits,
        windows,
        read_at_ms: millis(now),
    })
}

/// The windows of one Codex rate-limit snapshot; `scope` names a limit other than the
/// plan's own.
fn codex_windows(snapshot: &Value, scope: Option<String>) -> Vec<UsageWindow> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| {
            let window = &snapshot[key];
            let used = window["usedPercent"].as_f64().and_then(UsedPercent::new)?;
            let minutes = window["windowDurationMins"]
                .as_u64()
                .and_then(|m| u32::try_from(m).ok())
                .filter(|m| *m > 0);
            Some(UsageWindow {
                kind: match minutes {
                    Some(FIVE_HOURS) => UsageWindowKind::FiveHour,
                    Some(WEEK) => UsageWindowKind::Weekly,
                    _ => UsageWindowKind::Unknown(0),
                },
                scope: scope.clone(),
                used,
                resets_at: window["resetsAt"].as_i64(),
                duration_minutes: minutes,
            })
        })
        .collect()
}

/// What Codex's `account/rateLimits/read` answered: the plan's own limit first, then any
/// other limit by its name.
pub fn from_codex(answer: &Value, now: SystemTime) -> Result<AccountUsage, String> {
    let main = &answer["rateLimits"];
    if !main.is_object() {
        return Err("Codex gave no rate limits".into());
    }
    let main_id = main["limitId"].as_str();
    let mut windows = codex_windows(main, None);
    let mut others: Vec<(&String, &Value)> = answer["rateLimitsByLimitId"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| Some(id.as_str()) != main_id)
        .collect();
    others.sort_by_key(|(id, _)| *id);
    for (id, snapshot) in others {
        let scope =
            label(&snapshot["limitName"], 128).or_else(|| label(&Value::from(id.as_str()), 128));
        windows.extend(codex_windows(snapshot, scope));
    }
    windows.truncate(MAX_USAGE_WINDOWS);
    Ok(AccountUsage {
        plan: plan(&main["planType"]),
        plan_limits: !windows.is_empty(),
        windows,
        read_at_ms: millis(now),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn antigravity_quota_maps_groups_and_skips_unreported_percentages() {
        let row = json!({"plan_tier":"Pro","quota":{
            "gemini-weekly":{"remaining_fraction":0.9935,"reset_time":"2026-01-01T00:00:00Z"},
            "3p-5h":{"remaining_fraction":0,"reset_in_seconds":120},
            "disabled":{"disabled":true,"remaining_fraction":1},
            "credits":{"remaining_amount":50},
            "bad":{"remaining_fraction":1.1}
        }});
        let usage = from_antigravity(&row, at(100)).unwrap();
        assert_eq!(usage.plan.as_deref(), Some("Pro"));
        assert_eq!(usage.windows.len(), 2);
        let short = usage
            .windows
            .iter()
            .find(|w| w.kind == UsageWindowKind::FiveHour)
            .unwrap();
        assert_eq!(
            (
                short.scope.as_deref(),
                short.used.percent(),
                short.resets_at
            ),
            (Some("Claude / GPT"), 100., Some(220))
        );
        let week = usage
            .windows
            .iter()
            .find(|w| w.kind == UsageWindowKind::Weekly)
            .unwrap();
        assert_eq!(
            (week.scope.as_deref(), week.used.percent(), week.resets_at),
            (Some("Gemini"), 0.65, Some(1767225600))
        );
        assert!(from_antigravity(&json!({"quota":{}}), at(0)).is_err());
    }

    fn usage(windows: Vec<UsageWindow>) -> AccountUsage {
        AccountUsage {
            plan: Some("plus".into()),
            plan_limits: true,
            windows,
            read_at_ms: 0,
        }
    }

    /// As Claude Code 2.1.316 answered `get_usage` with `skip_behaviors` (a Pro plan).
    fn claude_answer() -> Value {
        json!({
            "session": {"total_cost_usd": 0},
            "subscription_type": "pro",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": {"utilization": 11, "resets_at": "2026-11-03T03:49:59.515356+00:00"},
                "seven_day": {"utilization": 60, "resets_at": "2026-11-06T12:59:59.515374+00:00"},
                "seven_day_opus": null,
                "seven_day_sonnet": null,
                "model_scoped": [
                    {"display_name": "Fable", "utilization": 0, "resets_at": "2026-11-06T13:00:00+00:00"}
                ],
                "extra_usage": {"is_enabled": false}
            },
            "behaviors": null
        })
    }

    /// As Codex 0.166.0 answered `account/rateLimits/read` (a Plus plan).
    fn codex_answer() -> Value {
        let snapshot = json!({
            "limitId": "codex", "limitName": null, "planType": "plus",
            "primary": {"usedPercent": 2, "windowDurationMins": 300, "resetsAt": 1_793_677_786},
            "secondary": {"usedPercent": 82, "windowDurationMins": 10_080, "resetsAt": 1_793_806_146},
        });
        json!({"rateLimits": snapshot, "rateLimitsByLimitId": {"codex": snapshot}})
    }

    #[test]
    fn claude_reads_the_plans_windows_and_each_models() {
        let read = from_claude(&claude_answer(), at(5)).unwrap();
        assert_eq!(read.plan.as_deref(), Some("pro"));
        assert!(read.plan_limits);
        assert_eq!(read.read_at_ms, 5_000);
        let shown: Vec<_> = read
            .windows
            .iter()
            .map(|w| (w.kind, w.scope.as_deref(), w.used.percent(), w.resets_at))
            .collect();
        assert_eq!(
            shown,
            [
                (UsageWindowKind::FiveHour, None, 11., Some(1_793_677_799)),
                (UsageWindowKind::Weekly, None, 60., Some(1_793_969_999)),
                (
                    UsageWindowKind::Weekly,
                    Some("Fable"),
                    0.,
                    Some(1_793_970_000)
                ),
            ]
        );
    }

    #[test]
    fn claude_without_a_plan_has_no_windows() {
        let answer =
            json!({"subscription_type": null, "rate_limits_available": false, "rate_limits": null});
        let read = from_claude(&answer, at(0)).unwrap();
        assert_eq!(
            (read.plan, read.plan_limits, read.windows.len()),
            (None, false, 0)
        );
        assert!(
            from_claude(&json!({}), at(0)).is_err(),
            "not an answer to get_usage"
        );
    }

    #[test]
    fn claude_lists_a_models_window_once() {
        let mut answer = claude_answer();
        answer["rate_limits"]["seven_day_opus"] = json!({"utilization": 7, "resets_at": null});
        answer["rate_limits"]["model_scoped"] = json!([{"display_name": "opus", "utilization": 7}]);
        let read = from_claude(&answer, at(0)).unwrap();
        let opus: Vec<_> = read.windows.iter().filter(|w| w.scope.is_some()).collect();
        assert_eq!(opus.len(), 1);
        assert_eq!(opus[0].resets_at, None);
    }

    #[test]
    fn codex_reads_the_plans_limit_then_the_others_by_name() {
        let mut answer = codex_answer();
        answer["rateLimitsByLimitId"]["gpt-x"] = json!({
            "limitId": "gpt-x", "limitName": "GPT-X",
            "primary": {"usedPercent": 40.5, "windowDurationMins": 10_080, "resetsAt": 9}
        });
        let read = from_codex(&answer, at(1)).unwrap();
        assert_eq!(read.plan.as_deref(), Some("plus"));
        let shown: Vec<_> = read
            .windows
            .iter()
            .map(|w| {
                (
                    w.kind,
                    w.scope.as_deref(),
                    w.used.percent(),
                    w.duration_minutes,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (UsageWindowKind::FiveHour, None, 2., Some(300)),
                (UsageWindowKind::Weekly, None, 82., Some(10_080)),
                (UsageWindowKind::Weekly, Some("GPT-X"), 40.5, Some(10_080)),
            ]
        );
        assert!(from_codex(&json!({"error": "no"}), at(0)).is_err());
    }

    #[test]
    fn a_read_starts_when_out_of_date_or_asked_and_never_twice_at_once() {
        let mut usages = AccountUsages::default();
        usages.want(Provider::Codex, false, at(0));
        usages.want(Provider::Codex, true, at(0));
        assert_eq!(usages.take_reads(), [Provider::Codex], "one read at a time");
        assert_eq!(usages.view(Provider::Codex).0, UsageState::Loading);
        usages.read(Provider::Codex, from_codex(&codex_answer(), at(10)), at(10));
        assert_eq!(usages.view(Provider::Codex).0, UsageState::Ready);
        usages.want(Provider::Codex, false, at(10 + 599));
        assert!(usages.take_reads().is_empty(), "fresh");
        usages.want(Provider::Codex, true, at(10 + 1));
        assert_eq!(usages.take_reads(), [Provider::Codex], "asked");
        usages.read(Provider::Codex, Err("offline".into()), at(20));
        let (state, kept, error) = usages.view(Provider::Codex);
        assert_eq!(
            (state, kept.is_some(), error),
            (UsageState::Failed, true, Some("offline"))
        );
        usages.want(Provider::Codex, false, at(20 + 59));
        assert!(
            usages.take_reads().is_empty(),
            "a failure is not retried on every read"
        );
        usages.want(Provider::Codex, false, at(20 + 60));
        assert_eq!(usages.take_reads(), [Provider::Codex], "out of date");
    }

    #[test]
    fn visible_reads_share_freshness_and_refresh_once_after_a_reset() {
        for (provider, ttl) in [
            (Provider::Codex, 60),
            (Provider::Claude, 60),
            (Provider::Antigravity, 120),
        ] {
            let mut usages = AccountUsages::default();
            let mut usage = from_codex(&codex_answer(), at(100)).unwrap();
            usage.windows[0].resets_at = Some(110);
            usages.read(provider, Ok(usage.clone()), at(100));
            assert!(!usages.start_read(provider, false, true, at(114)));
            assert!(usages.start_read(provider, false, true, at(115)));
            assert!(!usages.start_read(provider, false, true, at(115)));
            usages.read(provider, Ok(usage), at(116));
            assert!(!usages.start_read(provider, false, true, at(116 + ttl - 1)));
            assert!(!usages.start(provider, false, at(116 + ttl)));
            assert!(usages.start_read(provider, false, true, at(116 + ttl)));
        }
    }

    #[test]
    fn a_read_a_session_was_asked_for_and_lost_is_asked_again() {
        let mut usages = AccountUsages::default();
        assert!(usages.start(Provider::Claude, false, at(0)));
        assert!(!usages.start(Provider::Claude, true, at(0)), "one runs");
        assert!(usages.take_reads().is_empty(), "a session was asked");
        let asked = usages.revision(Provider::Claude);
        usages.lost(Provider::Claude);
        assert!(usages.revision(Provider::Claude) > asked);
        assert_eq!(usages.view(Provider::Claude).0, UsageState::Unknown);
        usages.want(Provider::Claude, false, at(1));
        assert_eq!(usages.take_reads(), [Provider::Claude]);
        usages.probing(Provider::Claude);
        usages.lost(Provider::Claude);
        assert_eq!(
            usages.view(Provider::Claude).0,
            UsageState::Loading,
            "a process of its own answers"
        );
    }

    #[test]
    fn codex_reports_are_merged_into_a_read() {
        let mut usages = AccountUsages::default();
        let report = json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
            "limitId": "codex",
            "primary": {"usedPercent": 30, "windowDurationMins": 300, "resetsAt": 5}
        }}});
        usages.observe(&report, at(1));
        assert_eq!(
            usages.view(Provider::Codex).1,
            None,
            "nothing to merge into yet"
        );
        usages.want(Provider::Codex, false, at(1));
        let _ = usages.take_reads();
        usages.read(Provider::Codex, from_codex(&codex_answer(), at(2)), at(2));
        let before = usages.revision(Provider::Codex);
        usages.observe(&report, at(3));
        assert!(usages.revision(Provider::Codex) > before);
        let merged = usages.view(Provider::Codex).1.unwrap();
        assert_eq!(merged.windows[0].used.percent(), 30.);
        assert_eq!(
            merged.windows[1].used.percent(),
            82.,
            "the weekly one was not reported"
        );
        assert_eq!(merged.read_at_ms, 3_000);
        usages.want(Provider::Codex, false, at(4));
        assert!(usages.take_reads().is_empty(), "the report counts as fresh");
    }

    #[test]
    fn a_claude_limit_report_marks_the_usage_out_of_date_at_most_once_a_minute() {
        let mut usages = AccountUsages::default();
        let report =
            json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed_warning"}});
        usages.want(Provider::Claude, false, at(0));
        let _ = usages.take_reads();
        usages.read(
            Provider::Claude,
            from_claude(&claude_answer(), at(0)),
            at(0),
        );
        let read = usages.revision(Provider::Claude);
        usages.observe(&report, at(30));
        assert_eq!(usages.revision(Provider::Claude), read, "just read");
        usages.observe(&report, at(90));
        assert!(usages.revision(Provider::Claude) > read);
        usages.want(Provider::Claude, false, at(91));
        assert_eq!(
            usages.take_reads(),
            [Provider::Claude],
            "read again when next shown"
        );
    }

    #[test]
    fn a_window_kept_matches_by_kind_scope_and_length() {
        let window = |kind, scope: Option<&str>| UsageWindow {
            kind,
            scope: scope.map(String::from),
            used: UsedPercent::new(1.).unwrap(),
            resets_at: None,
            duration_minutes: Some(300),
        };
        let kept = usage(vec![window(UsageWindowKind::FiveHour, None)]);
        assert!(same_window(
            &kept.windows[0],
            &window(UsageWindowKind::FiveHour, None)
        ));
        assert!(!same_window(
            &kept.windows[0],
            &window(UsageWindowKind::FiveHour, Some("x"))
        ));
    }
}
