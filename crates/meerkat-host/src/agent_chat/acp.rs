//! Maps Antigravity ACP notifications into the shared conversation display.
use super::{Conversation, Image};
use crate::agent_history::{
    activity::{Change, Doing, FileChange, Step, unified_diff},
    usage::{Tokens, Turn},
};
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

fn reply_key(update: &Value) -> String {
    update["messageId"]
        .as_str()
        .map_or_else(|| "acp-reply".into(), |id| format!("acp-message:{id}"))
}

pub(super) fn turn(result: &Value, after: usize, started: Option<SystemTime>) -> Option<Turn> {
    let duration_ms = started
        .and_then(|t| t.elapsed().ok())
        .and_then(|d| d.as_millis().try_into().ok());
    let usage = &result["usage"];
    let tokens = Tokens::codex(usage).map(|mut t| {
        t.cache_read = usage["cachedReadTokens"].as_u64().unwrap_or(t.cache_read);
        t.cache_write = usage["cachedWriteTokens"].as_u64().unwrap_or(t.cache_write);
        t.reasoning = usage["thoughtTokens"].as_u64().unwrap_or(t.reasoning);
        t
    });
    (duration_ms.is_some() || tokens.is_some()).then_some(Turn {
        after,
        duration_ms,
        tokens,
    })
}

fn command(call: &Value) -> Option<&str> {
    let input = &call["rawInput"];
    input["command"].as_str().or(input["CommandLine"].as_str())
}

fn input_path(call: &Value) -> Option<&str> {
    ["path", "AbsolutePath", "TargetFile"]
        .into_iter()
        .find_map(|key| call["rawInput"][key].as_str())
}

fn doing(kind: &str, call: &Value, title: &str) -> Doing {
    let input = &call["rawInput"];
    let path = call["locations"][0]["path"]
        .as_str()
        .or_else(|| input_path(call))
        .unwrap_or(title);
    match kind {
        "execute" => Doing::Running(command(call).unwrap_or(title).into()),
        "read" => Doing::Reading(path.into()),
        "edit" | "delete" | "move" => Doing::Editing(path.into()),
        "search" => Doing::Searching(input["query"].as_str().unwrap_or(title).into()),
        "fetch" => Doing::OpeningWeb(input["url"].as_str().unwrap_or(title).into()),
        _ => Doing::Calling(title.into()),
    }
}

fn file_steps(kind: &str, call: &Value) -> Vec<Step> {
    let mut steps = Vec::new();
    for block in call["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "diff")
    {
        let (Some(path), Some(new)) = (block["path"].as_str(), block["newText"].as_str()) else {
            continue;
        };
        let file = match block["oldText"].as_str() {
            None => FileChange::created(path.into(), new),
            Some(old) if kind == "delete" => FileChange::deleted(path.into(), old),
            Some(old) => {
                let diff = similar::TextDiff::configure()
                    .timeout(Duration::from_millis(100))
                    .diff_lines(old, new);
                FileChange::new(
                    path.into(),
                    None,
                    Change::Edit,
                    unified_diff(&diff.unified_diff().to_string()),
                )
            }
        };
        steps.push(Step::File(file));
    }
    if matches!(kind, "edit" | "delete" | "move") {
        let mut paths: std::collections::HashSet<String> = steps
            .iter()
            .filter_map(|s| match s {
                Step::File(f) => Some(f.path.clone()),
                _ => None,
            })
            .collect();
        for path in call["locations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["path"].as_str())
            .chain(input_path(call))
        {
            if paths.insert(path.to_owned()) {
                let change = if kind == "delete" {
                    Change::Delete
                } else {
                    Change::Edit
                };
                steps.push(Step::File(FileChange::new(
                    path.into(),
                    None,
                    change,
                    Vec::new(),
                )));
            }
        }
    }
    steps
}

impl Conversation {
    pub(super) fn acp_update(&mut self, update: &serde_json::Value) {
        use crate::agent_history::activity::{Command, Step};
        match update["sessionUpdate"].as_str() {
            Some("usage_update") => {
                self.transcript.context_window =
                    crate::agent_history::usage::context_window(&update["used"], &update["size"]);
            }
            Some("agent_message_chunk") => {
                let content = &update["content"];
                let key = reply_key(update);
                match content["type"].as_str() {
                    Some("text" | "resource" | "resource_link") => {
                        let text = content["text"]
                            .as_str()
                            .or(content["resource"]["text"].as_str())
                            .or(content["resource"]["uri"].as_str())
                            .or(content["uri"].as_str());
                        if let Some(text) = text {
                            let images = self
                                .outputs
                                .get(&key)
                                .map(|i| self.transcript.messages[*i].images.clone())
                                .unwrap_or_default();
                            self.output(&key, text, true, None);
                            if !images.is_empty() {
                                let message = Arc::make_mut(
                                    &mut self.transcript.messages[self.outputs[&key]],
                                );
                                for image in images {
                                    if !message.images.iter().any(|other| other.id == image.id) {
                                        message.images.push(image);
                                    }
                                }
                            }
                            self.replying = true;
                        }
                    }
                    Some("image") => {
                        use base64::Engine as _;
                        if let Some(bytes) = content["data"]
                            .as_str()
                            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                        {
                            if !self.outputs.contains_key(&key) {
                                self.output(&key, "", false, None);
                            }
                            let message =
                                Arc::make_mut(&mut self.transcript.messages[self.outputs[&key]]);
                            message.images.push(Image::from_bytes(bytes.into()));
                            self.replying = true;
                        }
                    }
                    _ => {}
                }
            }
            Some("session_info_update") => {
                if let Some(title) = update["title"].as_str().filter(|s| !s.trim().is_empty()) {
                    self.session.title = title.chars().take(200).collect();
                }
            }
            Some("plan") => {
                if let Some(plan) = crate::agent_history::plan::acp(&update["entries"]) {
                    self.transcript.plan.apply(plan);
                }
            }
            Some("agent_thought_chunk") => self.replying = false,
            Some("tool_call" | "tool_call_update") => {
                let Some(id) = update["toolCallId"].as_str() else {
                    return;
                };
                self.replying = false;
                // Replies that follow this tool belong after its activity row.
                self.outputs.clear();
                let tool = self
                    .tools
                    .entry(id.into())
                    .or_insert_with(|| (String::new(), serde_json::json!({})));
                if let Some(kind) = update["kind"].as_str() {
                    tool.0 = kind.to_owned();
                }
                for key in ["title", "rawInput", "locations", "content"] {
                    if !update[key].is_null() {
                        tool.1[key] = update[key].clone();
                    }
                }
                let title = tool.1["title"].as_str().unwrap_or("Antigravity tool");
                match update["status"].as_str() {
                    Some("completed" | "failed") => {
                        if tool.0 == "execute" {
                            let command = command(&tool.1).unwrap_or(title);
                            crate::agent_history::subagents::push(
                                &mut self.transcript.activity,
                                self.transcript.messages.len(),
                                Step::Command(Command {
                                    command: command.to_owned(),
                                    description: None,
                                    failed: update["status"] == "failed",
                                }),
                            );
                        }
                        if update["status"] == "completed" {
                            for step in file_steps(&tool.0, &tool.1) {
                                crate::agent_history::subagents::push(
                                    &mut self.transcript.activity,
                                    self.transcript.messages.len(),
                                    step,
                                );
                            }
                        }
                        self.tools.remove(id);
                        self.transcript.inflight.finish(id);
                    }
                    _ => self
                        .transcript
                        .inflight
                        .start(id, doing(&tool.0, &tool.1, title)),
                }
            }
            _ => {}
        }
    }
}
