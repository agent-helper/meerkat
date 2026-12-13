//! Newline-delimited JSON exchanged by the desktop and Hey Buddy.

use serde::{Deserialize, Serialize};

const MAX_FRAME_BYTES: usize = 512;
const QUESTION_FRAME_BYTES: usize = 4096;
const MAX_TEXT_BYTES: usize = 120;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum Incoming {
    #[serde(rename = "hello")]
    Hello {
        version: u32,
        model: String,
        #[serde(default)]
        questions: bool,
    },
    #[serde(rename = "error")]
    Error { code: String },
    #[serde(rename = "action.request")]
    ActionRequest {
        request_id: String,
        approval_id: String,
        #[serde(flatten)]
        decision: Decision,
    },
    #[serde(rename = "volume.state")]
    VolumeState {
        volume: Option<u8>,
        error: Option<String>,
    },
    #[serde(rename = "usage.open")]
    UsageOpen,
    #[serde(rename = "usage.visible")]
    UsageVisible { agent: String },
    #[serde(rename = "usage.close")]
    UsageClose,
    #[serde(rename = "unpair.result")]
    UnpairResult {
        request_id: String,
        cleared: bool,
        new_identity: bool,
    },
    #[serde(rename = "unpair.prepare")]
    UnpairPrepare { request_id: String },
    #[serde(rename = "unpair.cleared")]
    UnpairCleared { request_id: String },
    #[serde(rename = "bindings.state")]
    BindingsState { bindings: u32 },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "decision", rename_all = "lowercase")]
pub enum Decision {
    Approve,
    Deny,
    Skip,
    Answer { answers: Vec<Vec<u8>> },
}

#[derive(Serialize)]
#[serde(tag = "type")]
pub enum Outgoing<'a> {
    #[serde(rename = "hello")]
    Hello { version: u32, questions: bool },
    #[serde(rename = "volume.get")]
    VolumeGet,
    #[serde(rename = "volume.set")]
    VolumeSet { volume: u8 },
    #[serde(rename = "usage.agy")]
    AgyUsage {
        agy: &'a str,
        agy_available: Option<bool>,
        sampled_at: u64,
        agy_resets: &'a [Option<i64>],
    },
    #[serde(rename = "usage.state")]
    UsageState {
        codex: &'a str,
        claude: &'a str,
        codex_available: Option<bool>,
        claude_available: Option<bool>,
        sampled_at: u64,
        codex_resets: UsageResets,
        claude_resets: UsageResets,
    },
    #[serde(rename = "unpair")]
    Unpair { request_id: &'a str },
    #[serde(rename = "unpair.ready")]
    UnpairReady { request_id: &'a str },
    #[serde(rename = "bindings.get")]
    BindingsGet,
    #[serde(rename = "state.snapshot")]
    Snapshot {
        #[serde(skip_serializing_if = "Option::is_none")]
        running_count: Option<usize>,
        revision: u32,
        text: &'a str,
        sound: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        wake: Option<bool>,
        #[serde(flatten)]
        state: SnapshotState<'a>,
    },
    #[serde(rename = "action.result")]
    ActionResult {
        request_id: &'a str,
        accepted: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<&'a str>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UsageResets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weekly: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>,
    pub multi: bool,
    pub other: bool,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SnapshotState<'a> {
    Idle,
    Running,
    WaitingApproval {
        approval_id: &'a str,
        #[serde(skip_serializing_if = "is_true")]
        can_approve: bool,
        #[serde(skip_serializing_if = "is_true")]
        can_deny: bool,
    },
    WaitingQuestion {
        approval_id: &'a str,
        questions: &'a [Question],
    },
    Completed,
}

impl Outgoing<'_> {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let valid = match self {
            Self::Hello { version, .. } => *version == 1,
            Self::VolumeGet | Self::BindingsGet => true,
            Self::UsageState { codex, claude, .. } => [codex, claude]
                .into_iter()
                .all(|text| text.len() <= MAX_TEXT_BYTES && text.lines().all(valid_text)),
            Self::AgyUsage { agy, .. } => {
                agy.len() <= MAX_TEXT_BYTES && agy.lines().all(valid_text)
            }
            Self::VolumeSet { volume } => *volume <= 100,
            Self::Unpair { request_id } | Self::UnpairReady { request_id } => {
                valid_approval_id(request_id)
            }
            Self::Snapshot {
                revision,
                text,
                state,
                ..
            } => {
                *revision != 0
                    && valid_text(text)
                    && match state {
                        SnapshotState::WaitingApproval { approval_id, .. } => {
                            valid_approval_id(approval_id)
                        }
                        SnapshotState::WaitingQuestion {
                            approval_id,
                            questions,
                        } => {
                            valid_approval_id(approval_id)
                                && questions.len() <= 8
                                && questions.iter().all(|q| {
                                    valid_question_text(&q.text)
                                        && (1..=16).contains(&q.options.len())
                                        && q.options.iter().all(|s| valid_question_text(s))
                                })
                        }
                        _ => true,
                    }
            }
            Self::ActionResult {
                request_id, text, ..
            } => valid_request_id(request_id) && text.is_none_or(valid_text),
        };
        if !valid {
            return None;
        }
        let mut frame = serde_json::to_vec(self).ok()?;
        let limit = if matches!(
            self,
            Self::Snapshot {
                state: SnapshotState::WaitingQuestion { .. },
                ..
            }
        ) {
            QUESTION_FRAME_BYTES
        } else {
            MAX_FRAME_BYTES
        };
        if frame.len() > limit {
            return None;
        }
        frame.push(b'\n');
        Some(frame)
    }
}

/// Keep one decoder for the lifetime of a BLE connection.
#[derive(Default)]
pub struct Decoder {
    pending: Vec<u8>,
    discarding: bool,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Incoming> {
        let mut messages = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                if !self.discarding
                    && let Ok(message) = serde_json::from_slice(&self.pending)
                {
                    match &message {
                        Incoming::ActionRequest {
                            request_id,
                            approval_id,
                            ..
                        } if !valid_request_id(request_id) || !valid_approval_id(approval_id) => {}
                        Incoming::Hello { model, .. }
                            if model.trim().is_empty()
                                || model.len() > 64
                                || model.chars().any(char::is_control) => {}
                        Incoming::UnpairPrepare { request_id }
                        | Incoming::UnpairCleared { request_id }
                            if !valid_approval_id(request_id) => {}
                        Incoming::Unknown => {}
                        _ => messages.push(message),
                    }
                }
                self.pending.clear();
                self.discarding = false;
            } else if !self.discarding {
                if self.pending.len() == MAX_FRAME_BYTES || matches!(byte, b'\r' | 0) {
                    self.pending.clear();
                    self.discarding = true;
                } else {
                    self.pending.push(byte);
                }
            }
        }
        messages
    }
}

pub fn decode_bindings(value: u32) -> Option<[u8; 3]> {
    let [open, next, exit, high] = value.to_le_bytes();
    (high == 0 && open < 5 && next < 5 && exit < 5 && open != next && open != exit && next != exit)
        .then_some([open, next, exit])
}

fn valid_request_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_approval_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn is_true(value: &bool) -> bool {
    *value
}

fn valid_question_text(text: &str) -> bool {
    !text.trim().is_empty() && valid_text(text)
}

fn valid_text(text: &str) -> bool {
    text.len() <= MAX_TEXT_BYTES && !text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_model_from_the_buddy_handshake() {
        let messages = Decoder::default()
            .push(b"{\"type\":\"hello\",\"version\":1,\"model\":\"M5Stack StickS3 (K150)\"}\n");
        assert_eq!(
            messages,
            [Incoming::Hello {
                version: 1,
                model: "M5Stack StickS3 (K150)".into(),
                questions: false,
            }],
        );
    }

    #[test]
    fn rejects_invalid_models() {
        let models = [
            "".into(),
            "  ".into(),
            "line\nbreak".into(),
            "界".repeat(22),
        ];
        for model in models {
            let frame = format!(
                "{}\n",
                serde_json::json!({"type": "hello", "version": 1, "model": model})
            );
            assert!(Decoder::default().push(frame.as_bytes()).is_empty());
        }
    }

    #[test]
    fn resynchronizes_after_oversized_and_invalid_frames() {
        let mut decoder = Decoder::default();
        assert!(decoder.push(&[b'x'; 513]).is_empty());
        assert!(
            decoder
                .push(b"{\"type\":\"hello\",\"version\":1}")
                .is_empty()
        );
        assert_eq!(
            decoder.push(
                concat!(
                    "\n\0{\"type\":\"hello\",\"version\":1,\"model\":\"Custom Buddy\"}\n",
                    "{\"type\":\"hello\",",
                )
                .as_bytes()
            ),
            Vec::<Incoming>::new(),
        );
        assert_eq!(
            decoder.push(b"\"version\":1,\"model\":\"Custom Buddy\"}\n"),
            [Incoming::Hello {
                version: 1,
                model: "Custom Buddy".into(),
                questions: false,
            }]
        );
    }

    #[test]
    fn usage_carries_availability_and_known_resets() {
        let frame = Outgoing::UsageState {
            codex: "Codex usage\nWeek used: 15%",
            claude: "Claude usage\nNo plan limits",
            codex_available: Some(true),
            claude_available: Some(false),
            sampled_at: 1_800_000_000,
            codex_resets: UsageResets {
                five_hour: None,
                weekly: Some(1_800_100_000),
            },
            claude_resets: UsageResets::default(),
        }
        .encode()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "usage.state",
                "codex": "Codex usage\nWeek used: 15%",
                "claude": "Claude usage\nNo plan limits",
                "codex_available": true,
                "claude_available": false,
                "sampled_at": 1_800_000_000,
                "codex_resets": { "weekly": 1_800_100_000 },
                "claude_resets": {}
            })
        );
    }

    #[test]
    fn usage_marks_loading_with_explicit_null() {
        let frame = Outgoing::UsageState {
            codex: "Codex usage\nReading...",
            claude: "Claude usage\nReading...",
            codex_available: None,
            claude_available: None,
            sampled_at: 0,
            codex_resets: UsageResets::default(),
            claude_resets: UsageResets::default(),
        }
        .encode()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value.get("codex_available"), Some(&serde_json::Value::Null));
        assert_eq!(
            value.get("claude_available"),
            Some(&serde_json::Value::Null)
        );
    }

    #[test]
    fn waiting_snapshot_has_flat_state_and_approval_id() {
        let frame = Outgoing::Snapshot {
            running_count: None,
            revision: 1,
            sound: false,
            wake: None,
            text: "是否允许？",
            state: SnapshotState::WaitingApproval {
                approval_id: "approval_42",
                can_approve: true,
                can_deny: true,
            },
        }
        .encode()
        .unwrap();
        assert_eq!(frame.last(), Some(&b'\n'));
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value["sound"], false);
        assert_eq!(value["state"], "waiting_approval");
        assert_eq!(value["approval_id"], "approval_42");
        assert!(value.get("wake").is_none());
    }

    #[test]
    fn partial_approval_reports_the_unavailable_action() {
        let frame = Outgoing::Snapshot {
            revision: 1,
            running_count: None,
            sound: true,
            wake: None,
            text: "Review in Meerkat",
            state: SnapshotState::WaitingApproval {
                approval_id: "approval_1",
                can_approve: false,
                can_deny: true,
            },
        }
        .encode()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value["can_approve"], false);
        assert!(value.get("can_deny").is_none());
    }

    #[test]
    fn question_frames_can_span_the_legacy_limit_and_preserve_all_labels() {
        let questions = [Question {
            text: "颜色".into(),
            options: (0..9).map(|i| format!("{i}{}", "界".repeat(26))).collect(),
            multi: true,
            other: false,
        }];
        let frame = Outgoing::Snapshot {
            revision: 1,
            running_count: None,
            sound: true,
            wake: None,
            text: "Question",
            state: SnapshotState::WaitingQuestion {
                approval_id: "approval_1",
                questions: &questions,
            },
        }
        .encode()
        .unwrap();
        assert!(frame.len() > MAX_FRAME_BYTES);
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value["state"], "waiting_question");
        assert_eq!(value["questions"], serde_json::to_value(questions).unwrap());
    }

    #[test]
    fn running_snapshot_encodes_the_count_as_a_number() {
        let frame = Outgoing::Snapshot {
            revision: 2,
            running_count: Some(2),
            sound: false,
            wake: None,
            text: "Running",
            state: SnapshotState::Running,
        }
        .encode()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value["running_count"].as_u64(), Some(2));
        assert_eq!(value["state"], "running");
        assert_eq!(value["text"], "Running");
    }

    #[test]
    fn a_wait_without_buddy_controls_can_request_display_wake() {
        let frame = Outgoing::Snapshot {
            running_count: None,
            revision: 2,
            sound: false,
            wake: Some(true),
            text: "Waiting for input",
            state: SnapshotState::Running,
        }
        .encode()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value["state"], "running");
        assert_eq!(value["wake"], true);
        assert!(value.get("approval_id").is_none());
    }
}
