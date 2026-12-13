//! What each turn took: its time and the tokens of its requests. A number the source does
//! not give stays unknown.
use super::activity::Record;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::SystemTime,
};

pub(crate) fn context_window(
    used: &Value,
    capacity: &Value,
) -> Option<meerkat_protocol::view::ContextWindow> {
    meerkat_protocol::view::ContextWindow::new(used.as_u64()?, capacity.as_u64()?)
}

/// The tokens of a turn's requests, summed. `input` is all of the input; `cache_read` and
/// `cache_write` are the parts of it the prompt cache served and stored. `output` holds
/// `reasoning`, what the model thought before it answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    /// Claude's `usage`, whose `input_tokens` leaves out what the cache read and wrote.
    pub fn claude(usage: &Value) -> Option<Self> {
        let output = usage["output_tokens"].as_u64()?;
        let n = |key: &str| usage[key].as_u64().unwrap_or(0);
        let (cache_read, cache_write) = (
            n("cache_read_input_tokens"),
            n("cache_creation_input_tokens"),
        );
        Some(Self {
            input: n("input_tokens") + cache_read + cache_write,
            cache_read,
            cache_write,
            output,
            reasoning: usage["output_tokens_details"]["thinking_tokens"]
                .as_u64()
                .unwrap_or(0),
        })
    }

    /// A Codex count, as app-server (camelCase) or a rollout (snake_case) writes it: its
    /// `input_tokens` already holds what the cache served.
    pub fn codex(count: &Value) -> Option<Self> {
        let n = |snake: &str, camel: &str| count[snake].as_u64().or(count[camel].as_u64());
        Some(Self {
            input: n("input_tokens", "inputTokens")?,
            cache_read: n("cached_input_tokens", "cachedInputTokens").unwrap_or(0),
            cache_write: n("cache_write_input_tokens", "cacheWriteInputTokens").unwrap_or(0),
            output: n("output_tokens", "outputTokens")?,
            reasoning: n("reasoning_output_tokens", "reasoningOutputTokens").unwrap_or(0),
        })
    }

    /// All the tokens, in and out.
    pub fn total(self) -> u64 {
        self.input + self.output
    }

    /// What a running count added since it was `before`.
    fn since(self, before: Self) -> Self {
        Self {
            input: self.input.saturating_sub(before.input),
            cache_read: self.cache_read.saturating_sub(before.cache_read),
            cache_write: self.cache_write.saturating_sub(before.cache_write),
            output: self.output.saturating_sub(before.output),
            reasoning: self.reasoning.saturating_sub(before.reasoning),
        }
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.output += other.output;
        self.reasoning += other.reasoning;
    }
}

/// A turn's numbers; a turn with neither is not kept.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Turn {
    /// The messages before the turn's end: its last reply is the last of them.
    pub after: usize,
    pub duration_ms: Option<u64>,
    pub tokens: Option<Tokens>,
}

/// The turn a Claude `result` ends, after the first `after` messages. Its `usage` and
/// `duration_ms` are the turn's own; `total_cost_usd` and `modelUsage` add up the process.
pub fn claude_result(result: &Value, after: usize) -> Option<Turn> {
    let duration_ms = result["duration_ms"].as_u64();
    let tokens = Tokens::claude(&result["usage"]);
    (duration_ms.is_some() || tokens.is_some()).then_some(Turn {
        after,
        duration_ms,
        tokens,
    })
}

/// The turn a Codex `turn/completed` ends, after the first `after` messages, with the
/// `tokens` its requests were counted.
pub fn codex_result(completed: &Value, tokens: Option<Tokens>, after: usize) -> Option<Turn> {
    let duration_ms = completed["params"]["turn"]["durationMs"].as_u64();
    (duration_ms.is_some() || tokens.is_some()).then_some(Turn {
        after,
        duration_ms,
        tokens,
    })
}

/// What a running Codex turn's requests take of its thread's count, as app-server tells it
/// (`thread/tokenUsage/updated`): a running total of the thread, and the request just made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodexCount {
    /// The thread's total as last told.
    total: Option<Tokens>,
    /// The running turn's tokens so far.
    turn: Option<Tokens>,
}

impl CodexCount {
    /// A `thread/tokenUsage/updated`'s `params`.
    pub fn update(&mut self, params: &Value) {
        let usage = &params["tokenUsage"];
        let Some(total) = Tokens::codex(&usage["total"]) else {
            return;
        };
        // The count told again, as at the start of a turn after an interrupted one, is
        // no request: the request it names is counted already.
        if self.total == Some(total) {
            return;
        }
        let added = match self.total {
            Some(before) => total.since(before),
            // Joined a thread that had run before: only the request just made is known.
            None => Tokens::codex(&usage["last"]).unwrap_or(total),
        };
        *self.turn.get_or_insert_default() += added;
        self.total = Some(total);
    }

    /// The running turn's tokens; the next turn counts from none.
    pub fn take_turn(&mut self) -> Option<Tokens> {
        self.turn.take()
    }
}

/// What a history row tells of its turn, read in the order of the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// A prompt starts a turn, written at this time.
    Asked(Option<SystemTime>),
    /// A response to one request, the rows of which repeat its `id` and usage. One that
    /// ends the turn (`end_turn`) is its last.
    Response {
        id: String,
        tokens: Tokens,
        at: Option<SystemTime>,
        last: bool,
    },
    /// The turn's time as Claude Code measured it, which ends it (`turn_duration`). Only
    /// a terminal session writes it.
    Took(u64),
    /// A whole turn, as the Agent counted it (Codex's rollout).
    Turn {
        duration_ms: Option<u64>,
        tokens: Option<Tokens>,
    },
}

/// The mark a Claude Code history row of the session's own thread makes.
pub(crate) fn claude(row: &Value) -> Option<Mark> {
    let at = || crate::live::utc(row["timestamp"].as_str()?);
    let message = &row["message"];
    match row["type"].as_str()? {
        "user" => {
            let content = message["content"].as_array().into_iter().flatten();
            let result = content
                .into_iter()
                .any(|block| block["type"] == "tool_result");
            (row["isMeta"] != true && !result).then(|| Mark::Asked(at()))
        }
        // An error Claude Code writes as a reply comes from no request.
        "assistant" if message["model"] != "<synthetic>" => Some(Mark::Response {
            id: message["id"]
                .as_str()
                .filter(|id| !id.is_empty())?
                .to_owned(),
            tokens: Tokens::claude(&message["usage"])?,
            at: at(),
            last: message["stop_reason"] == "end_turn",
        }),
        "system" if row["subtype"] == "turn_duration" => row["durationMs"].as_u64().map(Mark::Took),
        _ => None,
    }
}

/// Gathers the marks between a transcript's messages into turns.
#[derive(Default)]
pub(crate) struct Tally {
    turns: Vec<Turn>,
    open: Option<Open>,
}

/// The turn the marks so far are in.
#[derive(Default)]
struct Open {
    since: Option<SystemTime>,
    /// When its newest response was written.
    until: Option<SystemTime>,
    responses: HashSet<String>,
    tokens: Option<Tokens>,
    /// Where its last response put its end.
    end: Option<usize>,
}

impl Tally {
    /// `mark`, after the first `after` messages.
    pub(crate) fn add(&mut self, after: usize, mark: Mark) {
        match mark {
            Mark::Asked(at) => {
                self.close(after, None);
                self.open = Some(Open {
                    since: at,
                    ..Open::default()
                });
            }
            Mark::Response {
                id,
                tokens,
                at,
                last,
            } => {
                // A response after the last one is a turn of the CLI's own: a background
                // agent's completion woke it, with no prompt to say when.
                if self.open.as_ref().is_some_and(|open| open.end.is_some()) {
                    self.close(after, None);
                }
                let open = self.open.get_or_insert_default();
                if open.responses.insert(id) {
                    *open.tokens.get_or_insert_default() += tokens;
                }
                open.until = at.or(open.until);
                if last {
                    open.end = Some(after);
                }
            }
            Mark::Took(ms) => self.close(after, Some(ms)),
            Mark::Turn {
                duration_ms,
                tokens,
            } => {
                self.close(after, None);
                if duration_ms.is_some() || tokens.is_some() {
                    self.turns.push(Turn {
                        after,
                        duration_ms,
                        tokens,
                    });
                }
            }
        }
    }

    /// Ends the open turn, at its last response or else after the first `after` messages.
    fn close(&mut self, after: usize, took: Option<u64>) {
        let Some(open) = self.open.take() else {
            return;
        };
        let duration_ms = took.or_else(|| {
            let took = open.until?.duration_since(open.since?).ok()?;
            Some(took.as_millis() as u64)
        });
        if duration_ms.is_some() || open.tokens.is_some() {
            self.turns.push(Turn {
                after: open.end.unwrap_or(after),
                duration_ms,
                tokens: open.tokens,
            });
        }
    }

    /// The turns, the last ending with the `after` messages read.
    pub(crate) fn finish(mut self, after: usize) -> Vec<Turn> {
        self.close(after, None);
        self.turns
    }
}

/// What a Codex rollout says of its turns, by turn id: the tokens of each from its last
/// `token_usage_record` (whose `turn_token_usage` counts the turn so far), and its time from
/// `task_complete` or `turn_aborted`. The turns a fork copied, and those of a thread
/// imported from Claude Code, are timed at most: neither has records of its requests.
#[derive(Debug, Default)]
pub(crate) struct CodexTurns {
    turns: HashMap<String, (Option<u64>, Option<Tokens>)>,
    pub context_window: Option<meerkat_protocol::view::ContextWindow>,
}

impl CodexTurns {
    /// A rollout `row` in `turn`, the turn the rows before it named.
    pub(crate) fn add(&mut self, row: &Value, turn: Option<&str>) {
        let p = &row["payload"];
        if row["type"] == "event_msg" && p["type"] == "token_count" && p["info"].is_object() {
            let info = &p["info"];
            self.context_window = context_window(
                &info["last_token_usage"]["total_tokens"],
                &info["model_context_window"],
            );
        }
        let turn = p["turn_id"].as_str().filter(|id| !id.is_empty()).or(turn);
        let Some(turn) = turn else {
            return;
        };
        if row["type"] == "token_usage_record" {
            if let Some(tokens) = Tokens::codex(&p["turn_token_usage"]) {
                self.turns.entry(turn.to_owned()).or_default().1 = Some(tokens);
            }
        } else if row["type"] == "event_msg"
            && matches!(p["type"].as_str(), Some("task_complete" | "turn_aborted"))
            && let Some(ms) = p["duration_ms"].as_u64()
        {
            self.turns.entry(turn.to_owned()).or_default().0 = Some(ms);
        }
    }

    /// `records` with each turn's numbers after the last message it anchors.
    pub(crate) fn place(mut self, records: Vec<Record>) -> Vec<Record> {
        let mut placed = Vec::with_capacity(records.len() + self.turns.len());
        let mut current: Option<String> = None;
        let mut end = |placed: &mut Vec<Record>, turn: Option<String>| {
            if let Some((duration_ms, tokens)) = turn.and_then(|turn| self.turns.remove(&turn)) {
                placed.push(Record::Mark(Mark::Turn {
                    duration_ms,
                    tokens,
                }));
            }
        };
        for record in records {
            if let Record::Message(message) = &record
                && let Some(anchor) = &message.anchor
                && current.as_ref() != Some(anchor)
            {
                end(&mut placed, current.replace(anchor.clone()));
            }
            placed.push(record);
        }
        end(&mut placed, current);
        placed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tally(rows: &[(usize, Value)]) -> Vec<Turn> {
        let mut tally = Tally::default();
        for (after, row) in rows {
            if let Some(mark) = claude(row) {
                tally.add(*after, mark);
            }
        }
        tally.finish(rows.last().map_or(0, |(after, _)| *after))
    }

    fn prompt(at: &str) -> Value {
        json!({"type":"user","timestamp":at,"message":{"content":"hi"}})
    }

    fn response(id: &str, at: &str, stop: &str, output: u64) -> Value {
        json!({"type":"assistant","timestamp":at,"message":{"id":id,"model":"claude-opus-5-5",
            "stop_reason":stop,"usage":{"input_tokens":2,"cache_read_input_tokens":100,
            "cache_creation_input_tokens":30,"output_tokens":output}}})
    }

    #[test]
    fn claude_usage_counts_cached_input_as_input() {
        let tokens = Tokens::claude(
            &json!({"input_tokens":4,"cache_creation_input_tokens":15648,
            "cache_read_input_tokens":47901,"output_tokens":113,
            "output_tokens_details":{"thinking_tokens":40}}),
        );
        assert_eq!(
            tokens,
            Some(Tokens {
                input: 63553,
                cache_read: 47901,
                cache_write: 15648,
                output: 113,
                reasoning: 40
            })
        );
        assert_eq!(tokens.unwrap().total(), 63666);
        assert_eq!(Tokens::claude(&Value::Null), None);
    }

    #[test]
    fn claude_result_reads_the_turn_and_nothing_without_numbers() {
        // As the CLI sends it: usage and duration_ms are this turn's alone.
        let result = json!({"type":"result","duration_ms":5517,"duration_api_ms":8501,
            "total_cost_usd":0.26,"usage":{"input_tokens":4,"cache_creation_input_tokens":15648,
            "cache_read_input_tokens":47901,"output_tokens":113}});
        let turn = claude_result(&result, 4).unwrap();
        assert_eq!((turn.after, turn.duration_ms), (4, Some(5517)));
        assert_eq!(turn.tokens.unwrap().output, 113);
        // What meerkat makes of a turn cancelled before it ran.
        let idle = json!({"type":"result","subtype":"error_during_execution","is_error":true});
        assert_eq!(claude_result(&idle, 4), None);
    }

    #[test]
    fn rows_of_one_response_count_once_and_time_runs_from_the_prompt() {
        let turns = tally(&[
            (0, prompt("2026-10-27T10:00:00.000Z")),
            (
                1,
                response("m1", "2026-10-27T10:00:02.000Z", "tool_use", 10),
            ),
            (
                1,
                response("m1", "2026-10-27T10:00:02.100Z", "tool_use", 10),
            ),
            (
                1,
                json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}),
            ),
            (2, response("m2", "2026-10-27T10:00:07.500Z", "end_turn", 5)),
        ]);
        assert_eq!(
            turns,
            vec![Turn {
                after: 2,
                duration_ms: Some(7500),
                tokens: Some(Tokens {
                    input: 264,
                    cache_read: 200,
                    cache_write: 60,
                    output: 15,
                    reasoning: 0
                }),
            }]
        );
    }

    #[test]
    fn a_terminal_turn_takes_the_time_it_measured() {
        let turns = tally(&[
            (0, prompt("2026-10-27T10:00:00.000Z")),
            (
                1,
                response("m1", "2026-10-27T10:00:02.000Z", "end_turn", 10),
            ),
            (
                1,
                json!({"type":"system","subtype":"turn_duration","durationMs":2400}),
            ),
            (1, prompt("2026-10-27T10:01:00.000Z")),
            (
                2,
                response("m2", "2026-10-27T10:01:03.000Z", "end_turn", 10),
            ),
        ]);
        let times: Vec<_> = turns.iter().map(|t| (t.after, t.duration_ms)).collect();
        assert_eq!(times, vec![(1, Some(2400)), (2, Some(3000))]);
    }

    #[test]
    fn a_turn_the_cli_starts_itself_is_its_own() {
        let turns = tally(&[
            (0, prompt("2026-10-27T10:00:00.000Z")),
            (
                1,
                response("m1", "2026-10-27T10:00:02.000Z", "end_turn", 10),
            ),
            // A background agent finished minutes later and woke the CLI.
            (2, response("m2", "2026-10-27T10:05:00.000Z", "end_turn", 7)),
        ]);
        let shown: Vec<_> = turns
            .iter()
            .map(|t| (t.after, t.duration_ms, t.tokens.map(|t| t.output)))
            .collect();
        assert_eq!(
            shown,
            vec![(1, Some(2000), Some(10)), (2, None, Some(7))],
            "no prompt says when the second began"
        );
    }

    #[test]
    fn an_interrupted_turn_ends_at_the_next_prompt() {
        let turns = tally(&[
            (0, prompt("2026-10-27T10:00:00.000Z")),
            (
                1,
                response("m1", "2026-10-27T10:00:04.000Z", "tool_use", 10),
            ),
            (1, prompt("2026-10-27T10:00:09.000Z")),
            (
                2,
                json!({"type":"assistant","message":{"id":"x","model":"<synthetic>",
                "usage":{"input_tokens":0,"output_tokens":0}}}),
            ),
        ]);
        let times: Vec<_> = turns.iter().map(|t| (t.after, t.duration_ms)).collect();
        assert_eq!(
            times,
            vec![(1, Some(4000))],
            "a synthetic reply is no request"
        );
    }

    fn codex_count(total: u64, last: u64) -> Value {
        let count = |n: u64| {
            json!({"totalTokens":n,"inputTokens":n - 10,"cachedInputTokens":n / 2,
            "cacheWriteInputTokens":0,"outputTokens":10,"reasoningOutputTokens":4})
        };
        json!({"threadId":"th","turnId":"tu","tokenUsage":{"total":count(total),"last":count(last),
            "modelContextWindow":475000}})
    }

    #[test]
    fn codex_counts_hold_cached_input_in_input() {
        let rollout = json!({"input_tokens":18048,"cached_input_tokens":9000,
            "cache_write_input_tokens":0,"output_tokens":180,"reasoning_output_tokens":100,
            "total_tokens":18228});
        let tokens = Tokens::codex(&rollout).unwrap();
        assert_eq!(
            (tokens.input, tokens.cache_read, tokens.output),
            (18048, 9000, 180)
        );
        assert_eq!((tokens.reasoning, tokens.total()), (100, 18228));
        // app-server's own names.
        let told = Tokens::codex(&codex_count(48823, 27749)["tokenUsage"]["total"]).unwrap();
        assert_eq!(told.total(), 48823);
    }

    #[test]
    fn a_codex_turn_takes_what_the_thread_count_grew_by() {
        let mut count = CodexCount::default();
        // Joined a thread that ran before: its first request is what is known.
        count.update(&codex_count(48823, 27749));
        count.update(&codex_count(60000, 11177));
        assert_eq!(count.take_turn().map(Tokens::total), Some(27749 + 11177));
        // The next turn after an interrupted one is told the count so far again first.
        count.update(&codex_count(60000, 11177));
        assert_eq!(count.take_turn(), None, "a repeat is no request");
        count.update(&codex_count(65316, 5316));
        assert_eq!(count.take_turn().map(Tokens::total), Some(5316));
        let completed = json!({"method":"turn/completed","params":{"turn":{"id":"tu",
            "status":"completed","durationMs":5170}}});
        let turn = codex_result(&completed, None, 3).unwrap();
        assert_eq!(
            (turn.after, turn.duration_ms, turn.tokens),
            (3, Some(5170), None)
        );
        let imported = json!({"method":"turn/completed","params":{"turn":{"id":"tu"}}});
        assert_eq!(codex_result(&imported, None, 3), None);
    }

    #[test]
    fn a_codex_rollout_puts_each_turn_after_its_last_message() {
        use crate::agent_history::{Message, Role};
        let usage = |turn: u64, n: u64| {
            json!({"type":"token_usage_record","payload":{
            "turn_id":format!("t{turn}"),"usage":{"input_tokens":1,"output_tokens":1},
            "turn_token_usage":{"input_tokens":n,"cached_input_tokens":0,"output_tokens":10,
            "reasoning_output_tokens":0,"total_tokens":n + 10}}})
        };
        let ended = |kind: &str, ms: Option<u64>| {
            json!({"type":"event_msg","payload":{"type":kind,
            "duration_ms":ms}})
        };
        let mut turns = CodexTurns::default();
        for (row, turn) in [
            (usage(1, 100), None),
            // The turn's count so far: the last one is the turn's.
            (usage(1, 250), None),
            (ended("task_complete", Some(26250)), Some("t1")),
            // A fork's copy of its parent's turn: timed, no requests.
            (ended("task_complete", Some(900)), Some("t2")),
            // Imported from Claude Code: neither.
            (ended("task_complete", None), Some("t3")),
            (ended("turn_aborted", Some(3051)), Some("t4")),
        ] {
            turns.add(&row, turn);
        }
        let message = |role, turn: &str| {
            Record::Message(Message {
                anchor: Some(turn.into()),
                ..Message::new(role, turn.into())
            })
        };
        let records = turns.place(vec![
            message(Role::User, "t1"),
            message(Role::Assistant, "t1"),
            message(Role::User, "t2"),
            message(Role::Assistant, "t2"),
            message(Role::User, "t3"),
            message(Role::Assistant, "t3"),
            message(Role::User, "t4"),
        ]);
        let (_, _, turns, _) = super::super::activity::split(records);
        let shown: Vec<_> = turns
            .iter()
            .map(|t| (t.after, t.duration_ms, t.tokens.map(Tokens::total)))
            .collect();
        assert_eq!(
            shown,
            [
                (2, Some(26250), Some(260)),
                (4, Some(900), None),
                (7, Some(3051), None)
            ]
        );
    }
}
