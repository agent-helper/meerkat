//! The task list an Agent keeps of its work, as its transcript last left it: Claude Code's
//! task tools (`TaskCreate`, `TaskUpdate`, `TodoWrite`), Claude Desktop's `update_plan`
//! and Codex's `update_plan`. Every view draws it under the last message.
use meerkat_protocol::v1 as pb;
use serde_json::Value;
use std::collections::HashMap;

/// Steps kept; an Agent's list is rarely a dozen.
pub const MAX_STEPS: usize = 50;
/// Characters kept of a step's text.
const MAX_TEXT: usize = 200;
/// Claude Desktop shows at most this many steps of its `update_plan` list.
const DESKTOP_STEPS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Status {
    Pending,
    InProgress,
    Completed,
}

impl Status {
    /// Claude's and Codex's names for it; anything else is pending.
    fn parse(value: &Value) -> Self {
        match value.as_str() {
            Some("in_progress" | "inProgress") => Self::InProgress,
            Some("completed") => Self::Completed,
            _ => Self::Pending,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Step {
    pub text: String,
    pub status: Status,
    /// The id `TaskCreate` gave it, which `TaskUpdate` names.
    id: Option<String>,
}

impl Step {
    /// Snapshot cloning copies the private task ID as well as displayed text.
    pub(crate) fn cloned_source_bytes(&self) -> usize {
        self.text
            .len()
            .saturating_add(self.id.as_ref().map_or(0, String::len))
    }
    /// A step of `text`, its spaces collapsed and cut to a length kept; `None` when empty.
    pub fn new(text: &str, status: Status) -> Option<Self> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then(|| Self {
            text: text.chars().take(MAX_TEXT).collect(),
            status,
            id: None,
        })
    }
}

/// One change a tool call made to the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// The whole list: `TodoWrite`, `update_plan` with items.
    Replace(Vec<Step>),
    /// Claude Desktop's `{"done": [n], "start": m}` and `{"advance": true}`, steps counted
    /// from 1.
    Advance {
        done: Vec<usize>,
        start: Option<usize>,
        next: bool,
    },
    /// `TaskCreate`: a pending step under the id the call returned.
    Create { id: String, text: String },
    /// `TaskUpdate` of step `id`; status `None` with `deleted` removes it.
    Change {
        id: String,
        text: Option<String>,
        status: Option<Status>,
        deleted: bool,
    },
    /// Claude Desktop's `wrap_up`: the turn's work is done, unless a background agent still
    /// works on it. The steps keep their status for the changes that follow.
    WrapUp,
}

/// The list and what happened since it last changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// The user sent a prompt since: the list may be about something else now, and stays
    /// hidden until the Agent changes it again. What wakes the Agent without the user (a
    /// background agent finishing) is no prompt.
    pub prompted: bool,
    /// Claude Desktop's `wrap_up` came after the last change.
    wrapped: bool,
}

impl Plan {
    /// No list, as [`Default`] has it; a `static` can hold it.
    pub const EMPTY: Self = Self {
        steps: Vec::new(),
        prompted: false,
        wrapped: false,
    };

    pub fn apply(&mut self, update: Update) {
        let finished = self.steps.iter().all(|s| s.status == Status::Completed);
        match update {
            Update::Replace(steps) => self.steps = steps,
            Update::Advance { done, start, next } => {
                let len = self.steps.len();
                let valid = |n: usize| (1..=len).contains(&n);
                for n in done.into_iter().filter(|n| valid(*n)) {
                    self.steps[n - 1].status = Status::Completed;
                }
                if let Some(n) = start.filter(|n| valid(*n)) {
                    self.steps[n - 1].status = Status::InProgress;
                }
                if next {
                    let current = self.position(Status::InProgress);
                    if let Some(i) = current {
                        self.steps[i].status = Status::Completed;
                    }
                    let after = current.map_or(0, |i| i + 1);
                    let pending = |s: &Step| s.status == Status::Pending;
                    let following = self.steps[after..].iter().position(pending);
                    if let Some(i) = following
                        .map(|i| i + after)
                        .or(self.position(Status::Pending))
                    {
                        self.steps[i].status = Status::InProgress;
                    }
                }
            }
            Update::Create { id, text } => {
                // A new request's tasks start a new list once the last one is done.
                if self.prompted && finished {
                    self.steps.clear();
                }
                if self.steps.len() < MAX_STEPS
                    && let Some(mut step) = Step::new(&text, Status::Pending)
                {
                    step.id = Some(id);
                    self.steps.push(step);
                }
            }
            Update::Change {
                id,
                text,
                status,
                deleted,
            } => {
                let Some(i) = self.steps.iter().position(|s| s.id.as_ref() == Some(&id)) else {
                    return;
                };
                if deleted {
                    self.steps.remove(i);
                } else {
                    let step = &mut self.steps[i];
                    if let Some(text) = text.and_then(|text| Step::new(&text, step.status)) {
                        step.text = text.text;
                    }
                    if let Some(status) = status {
                        step.status = status;
                    }
                }
            }
            Update::WrapUp => {
                self.prompted = false;
                self.wrapped = true;
                return;
            }
        }
        self.prompted = false;
        self.wrapped = false;
    }

    /// The user sent a prompt.
    pub fn prompt(&mut self) {
        self.prompted = !self.steps.is_empty();
    }

    fn position(&self, status: Status) -> Option<usize> {
        self.steps.iter().position(|s| s.status == status)
    }

    /// The steps to show under the last message, if any: while a turn is `running`; after
    /// it, while a process runs the session (`alive`) and the Agent stopped short of the
    /// end. A list wrapped up, or left with only its last step in progress, counts as done
    /// once no background agent runs (`agents_running`): Agents often forget to check off
    /// the last step.
    pub fn shown(&self, running: bool, alive: bool, agents_running: bool) -> Option<&[Step]> {
        if self.steps.is_empty() || self.prompted {
            return None;
        }
        if running {
            return Some(&self.steps);
        }
        if self.wrapped && !agents_running {
            return None;
        }
        let open = self
            .steps
            .iter()
            .filter(|s| s.status != Status::Completed)
            .count();
        let last_only = open == 1
            && self
                .steps
                .last()
                .is_some_and(|s| s.status == Status::InProgress);
        (alive && open > 0 && !(last_only && !agents_running)).then_some(&self.steps)
    }
}

/// The list as the remote protocol sends it when shown (see [`Plan::shown`]).
pub fn wire(transcript: &super::Transcript, running: bool, alive: bool) -> Option<pb::Plan> {
    let agents = alive && super::subagents::running(&transcript.activity);
    let steps = transcript.plan.shown(running, alive, agents)?;
    Some(pb::Plan {
        steps: steps
            .iter()
            .map(|step| pb::PlanStep {
                text: step.text.clone(),
                status: match step.status {
                    Status::Pending => pb::PlanStatus::Pending,
                    Status::InProgress => pb::PlanStatus::InProgress,
                    Status::Completed => pb::PlanStatus::Completed,
                } as i32,
            })
            .collect(),
    })
}

/// What the tool results of a Claude Code user row changed in the list. `tools` maps each
/// `tool_use` id seen so far to its name and input; a call that failed changes nothing.
pub fn claude(row: &Value, tools: &HashMap<String, (String, Value)>) -> Vec<Update> {
    let Some(blocks) = row["message"]["content"].as_array() else {
        return Vec::new();
    };
    let result = row
        .get("toolUseResult")
        .filter(|v| v.is_object())
        .unwrap_or(&row["tool_use_result"]);
    let mut updates = Vec::new();
    for block in blocks {
        if block["type"] != "tool_result" || block["is_error"] == true {
            continue;
        }
        let Some((name, input)) = block["tool_use_id"].as_str().and_then(|id| tools.get(id)) else {
            continue;
        };
        updates.extend(claude_call(name, input, result, &block["content"]));
    }
    updates
}

fn claude_call(name: &str, input: &Value, result: &Value, content: &Value) -> Option<Update> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    match name {
        "TodoWrite" => Some(Update::Replace(steps(
            &input["todos"],
            "content",
            MAX_STEPS,
        ))),
        "TaskCreate" => {
            // The text result says `Task #1 created successfully: …` where no object came.
            let id = text(&result["task"]["id"]).or_else(|| {
                let said = super::text(content);
                let number = said.strip_prefix("Task #")?;
                let digits: String = number.chars().take_while(char::is_ascii_digit).collect();
                (!digits.is_empty()).then_some(digits)
            })?;
            Some(Update::Create {
                id,
                text: text(&input["subject"])?,
            })
        }
        "TaskUpdate" if result["success"] != false => {
            let deleted = input["status"] == "deleted";
            Some(Update::Change {
                id: text(&input["taskId"])?,
                text: text(&input["subject"]),
                status: (!deleted && input["status"].is_string())
                    .then(|| Status::parse(&input["status"])),
                deleted,
            })
        }
        "mcp__ccd_turn__update_plan" if input["items"].is_array() => Some(Update::Replace(steps(
            &input["items"],
            "content",
            DESKTOP_STEPS,
        ))),
        "mcp__ccd_turn__update_plan" => {
            let number = |v: &Value| v.as_u64().map(|n| n as usize);
            Some(Update::Advance {
                done: input["done"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(number)
                    .collect(),
                start: number(&input["start"]),
                next: input["advance"] == true || input["advance"] == "true",
            })
        }
        "mcp__ccd_turn__wrap_up" => Some(Update::WrapUp),
        _ => None,
    }
}

/// The steps of a list, each an object with its text under `key` and a `status`.
fn steps(items: &Value, key: &str, most: usize) -> Vec<Step> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| Step::new(item[key].as_str()?, Status::parse(&item["status"])))
        .take(most)
        .collect()
}

pub(crate) fn acp(entries: &Value) -> Option<Update> {
    entries
        .as_array()
        .map(|_| Update::Replace(steps(entries, "content", MAX_STEPS)))
}

/// A Codex `update_plan` call's arguments (`{"plan": [{"step", "status"}]}`) as the list.
pub fn codex(arguments: &Value) -> Option<Update> {
    arguments["plan"]
        .is_array()
        .then(|| Update::Replace(steps(&arguments["plan"], "step", MAX_STEPS)))
}

/// The `update_plan` calls of a Codex rollout row: a `function_call` with JSON arguments,
/// or, in code mode, `tools.update_plan({...})` in the JavaScript an `exec` call ran.
pub fn codex_row(row: &Value) -> Vec<Update> {
    let p = &row["payload"];
    if row["type"] != "response_item" {
        return Vec::new();
    }
    match p["type"].as_str() {
        Some("function_call") if p["name"] == "update_plan" => p["arguments"]
            .as_str()
            .and_then(|args| serde_json::from_str(args).ok())
            .and_then(|args: Value| codex(&args))
            .into_iter()
            .collect(),
        Some("custom_tool_call") if p["name"] == "exec" => p["input"]
            .as_str()
            .map(js_calls)
            .unwrap_or_default()
            .iter()
            .filter_map(codex)
            .collect(),
        _ => Vec::new(),
    }
}

/// The argument of each `tools.update_plan(...)` call in `code`, when it is written out as
/// an object literal; read as JSON, with bare keys and strings in any quotes. A call
/// passed anything else (a variable, a template with `${}`) is skipped.
fn js_calls(code: &str) -> Vec<Value> {
    const CALL: &str = "tools.update_plan(";
    let mut calls = Vec::new();
    let mut rest = code;
    while let Some(at) = rest.find(CALL) {
        rest = &rest[at + CALL.len()..];
        let mut literal = Literal {
            bytes: rest.as_bytes(),
            at: 0,
        };
        calls.extend(literal.value());
    }
    calls
}

/// A JavaScript literal being read.
struct Literal<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Literal<'_> {
    fn value(&mut self) -> Option<Value> {
        self.space();
        match *self.bytes.get(self.at)? {
            b'{' => {
                self.at += 1;
                let mut object = serde_json::Map::new();
                while !self.close(b'}')? {
                    self.space();
                    let key = match *self.bytes.get(self.at)? {
                        b'"' | b'\'' | b'`' => self.string()?,
                        _ => self.word()?,
                    };
                    self.space();
                    self.expect(b':')?;
                    object.insert(key, self.value()?);
                }
                Some(Value::Object(object))
            }
            b'[' => {
                self.at += 1;
                let mut array = Vec::new();
                while !self.close(b']')? {
                    array.push(self.value()?);
                }
                Some(Value::Array(array))
            }
            b'"' | b'\'' | b'`' => self.string().map(Value::String),
            _ => match self.word()?.as_str() {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                "null" => Some(Value::Null),
                word => serde_json::from_str::<serde_json::Number>(word)
                    .ok()
                    .map(Value::Number),
            },
        }
    }

    /// Past the separator before the next entry: true at the closing `end`, after it.
    fn close(&mut self, end: u8) -> Option<bool> {
        self.space();
        if self.bytes.get(self.at) == Some(&b',') {
            self.at += 1;
            self.space();
        }
        let closed = *self.bytes.get(self.at)? == end;
        self.at += usize::from(closed);
        Some(closed)
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        (*self.bytes.get(self.at)? == byte).then(|| self.at += 1)
    }

    fn space(&mut self) {
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    fn word(&mut self) -> Option<String> {
        let start = self.at;
        while self
            .bytes
            .get(self.at)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b"_$.-+".contains(b))
        {
            self.at += 1;
        }
        (self.at > start).then(|| String::from_utf8_lossy(&self.bytes[start..self.at]).into())
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.bytes[self.at];
        self.at += 1;
        let mut text = Vec::new();
        loop {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            match byte {
                _ if byte == quote => return String::from_utf8(text).ok(),
                b'$' if quote == b'`' && self.bytes.get(self.at) == Some(&b'{') => return None,
                b'\\' => {
                    let escaped = *self.bytes.get(self.at)?;
                    self.at += 1;
                    match escaped {
                        b'n' => text.push(b'\n'),
                        b't' => text.push(b'\t'),
                        b'r' => text.push(b'\r'),
                        b'u' => {
                            let hex = self.bytes.get(self.at..self.at + 4)?;
                            self.at += 4;
                            let code =
                                u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
                            let c = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                            text.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        other => text.push(other),
                    }
                }
                _ => text.push(byte),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(updates: impl IntoIterator<Item = Update>) -> Plan {
        let mut plan = Plan::default();
        for update in updates {
            plan.apply(update);
        }
        plan
    }

    fn shown(plan: &Plan) -> Vec<(&str, Status)> {
        plan.steps
            .iter()
            .map(|s| (s.text.as_str(), s.status))
            .collect()
    }

    fn tools(calls: &[(&str, &str, Value)]) -> HashMap<String, (String, Value)> {
        calls
            .iter()
            .map(|(id, name, input)| (id.to_string(), (name.to_string(), input.clone())))
            .collect()
    }

    fn result(id: &str, result: Value) -> Value {
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":"ok"}]},"toolUseResult":result})
    }

    #[test]
    fn claude_desktop_list_and_its_steps() {
        let calls = tools(&[
            (
                "a",
                "mcp__ccd_turn__update_plan",
                json!({"items":[{"content":"Read","status":"in_progress"},{"content":"Build","status":"pending"},{"content":"Ship","status":"pending"}],"scope":"first_task"}),
            ),
            (
                "b",
                "mcp__ccd_turn__update_plan",
                json!({"done":[1],"start":2}),
            ),
            ("c", "mcp__ccd_turn__update_plan", json!({"advance":true})),
        ]);
        let mut list = Plan::default();
        for id in ["a", "b"] {
            for update in claude(&result(id, json!({})), &calls) {
                list.apply(update);
            }
        }
        assert_eq!(
            shown(&list),
            [
                ("Read", Status::Completed),
                ("Build", Status::InProgress),
                ("Ship", Status::Pending)
            ]
        );
        // A turn wrapped up while the work goes on: the next turn takes the steps as they were.
        list.apply(Update::WrapUp);
        for update in claude(&result("c", json!({})), &calls) {
            list.apply(update);
        }
        assert_eq!(
            shown(&list),
            [
                ("Read", Status::Completed),
                ("Build", Status::Completed),
                ("Ship", Status::InProgress)
            ]
        );
    }

    #[test]
    fn a_failed_call_changes_nothing() {
        let calls = tools(&[(
            "a",
            "mcp__ccd_turn__update_plan",
            json!({"items":[{"content":"Read","status":"pending"}]}),
        )]);
        let row = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true,"content":"items also needs scope"}]}});
        assert_eq!(claude(&row, &calls), []);
    }

    #[test]
    fn claude_code_tasks_by_their_ids() {
        let calls = tools(&[
            (
                "a",
                "TaskCreate",
                json!({"subject":"alpha","description":"alpha"}),
            ),
            (
                "b",
                "TaskCreate",
                json!({"subject":"beta","description":"beta"}),
            ),
            (
                "c",
                "TaskUpdate",
                json!({"taskId":"1","status":"in_progress"}),
            ),
            ("d", "TaskUpdate", json!({"taskId":"2","status":"deleted"})),
            (
                "e",
                "TaskUpdate",
                json!({"taskId":"9","status":"completed"}),
            ),
        ]);
        let mut list = Plan::default();
        let rows = [
            result("a", json!({"task":{"id":"1","subject":"alpha"}})),
            // An older CLI's text result only.
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":"Task #2 created successfully: beta"}]}}),
            result("c", json!({"success":true,"taskId":"1"})),
        ];
        for row in &rows {
            for update in claude(row, &calls) {
                list.apply(update);
            }
        }
        assert_eq!(
            shown(&list),
            [("alpha", Status::InProgress), ("beta", Status::Pending)]
        );
        for row in [
            result("d", json!({"success":true,"taskId":"2"})),
            result(
                "e",
                json!({"success":false,"taskId":"9","error":"Task not found"}),
            ),
        ] {
            for update in claude(&row, &calls) {
                list.apply(update);
            }
        }
        assert_eq!(shown(&list), [("alpha", Status::InProgress)]);
    }

    #[test]
    fn todo_write_replaces_the_list() {
        let calls = tools(&[(
            "a",
            "TodoWrite",
            json!({"todos":[{"content":"Fix  bug\n","status":"completed","activeForm":"Fixing"},{"content":"","status":"pending"}]}),
        )]);
        let list = plan(claude(&result("a", json!({})), &calls));
        assert_eq!(shown(&list), [("Fix bug", Status::Completed)]);
    }

    #[test]
    fn a_prompt_hides_the_list_until_it_changes() {
        let mut list = plan([Update::Replace(vec![
            Step::new("a", Status::InProgress).unwrap(),
        ])]);
        list.prompt();
        assert_eq!(list.shown(true, true, false), None);
        list.apply(Update::Advance {
            done: vec![1],
            start: None,
            next: false,
        });
        assert!(list.shown(true, true, false).is_some());
    }

    #[test]
    fn new_tasks_after_a_finished_list_start_over() {
        let mut list = plan([
            Update::Create {
                id: "1".into(),
                text: "old".into(),
            },
            Update::Change {
                id: "1".into(),
                text: None,
                status: Some(Status::Completed),
                deleted: false,
            },
        ]);
        list.prompt();
        list.apply(Update::Create {
            id: "2".into(),
            text: "new".into(),
        });
        assert_eq!(shown(&list), [("new", Status::Pending)]);
    }

    #[test]
    fn when_the_list_shows() {
        let steps = |statuses: &[Status]| Plan {
            steps: statuses
                .iter()
                .map(|s| Step::new("x", *s).unwrap())
                .collect(),
            ..Plan::default()
        };
        let (done, doing, todo) = (Status::Completed, Status::InProgress, Status::Pending);
        // While a turn runs, even when all is done.
        assert!(steps(&[done, done]).shown(true, true, false).is_some());
        // After it: only stopped short, and only while a process runs the session.
        assert!(steps(&[done, done]).shown(false, true, false).is_none());
        assert!(
            steps(&[done, doing, todo])
                .shown(false, true, false)
                .is_some()
        );
        assert!(
            steps(&[done, doing, todo])
                .shown(false, false, false)
                .is_none()
        );
        // The last step left in progress is done, unless a background agent works on it.
        assert!(steps(&[done, doing]).shown(false, true, false).is_none());
        assert!(steps(&[done, doing]).shown(false, true, true).is_some());
        // So is a list wrapped up.
        let mut wrapped = steps(&[done, doing, todo]);
        wrapped.apply(Update::WrapUp);
        assert!(wrapped.shown(false, true, false).is_none());
        assert!(wrapped.shown(false, true, true).is_some());
        assert!(Plan::default().shown(true, true, false).is_none());
    }

    #[test]
    fn codex_plan_in_function_calls_and_code() {
        let call = json!({"type":"response_item","payload":{"type":"function_call","name":"update_plan","arguments":"{\"explanation\":null,\"plan\":[{\"step\":\"alpha\",\"status\":\"in_progress\"}]}"}});
        assert_eq!(
            codex_row(&call),
            [Update::Replace(vec![
                Step::new("alpha", Status::InProgress).unwrap()
            ])]
        );
        let code = json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"await tools.update_plan({explanation:\"probe\",plan:[{step:\"alpha\",status:\"in_progress\"},{step:'beta \\'b\\'',status:\"pending\",},]});\nconst p = [];\nawait tools.update_plan({plan:p});\nawait tools.update_plan({plan:[{step:`a${x}`,status:\"completed\"}]});\nawait tools.update_plan({ \"plan\": [ { \"step\": \"\\u00e9t\\u00e9\", \"status\": \"completed\" } ] })"}});
        assert_eq!(
            codex_row(&code),
            [
                Update::Replace(vec![
                    Step::new("alpha", Status::InProgress).unwrap(),
                    Step::new("beta 'b'", Status::Pending).unwrap(),
                ]),
                Update::Replace(vec![Step::new("été", Status::Completed).unwrap()]),
            ]
        );
        assert_eq!(
            codex(&json!({"plan":[{"step":"a","status":"inProgress"}]})),
            Some(Update::Replace(vec![
                Step::new("a", Status::InProgress).unwrap()
            ]))
        );
    }
}
