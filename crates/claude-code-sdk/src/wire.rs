use crate::SdkError;
use serde_json::{Value, json};
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) fn required_str<'a>(v: &'a Value, key: &str) -> Result<&'a str, SdkError> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(SdkError::Protocol)
}
pub(crate) fn response(id: &str, payload: Value) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":payload}})
}
/// A fresh v4 uuid for a user message, from std's randomly keyed hasher.
pub(crate) fn command_uuid() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    // Each `RandomState` is keyed anew, so the two words differ.
    let word = || {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(n);
        h.finish()
    };
    let hi = (word() & !0xf000) | 0x4000;
    let lo = (word() >> 2) | (1 << 63);
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        hi >> 32,
        (hi >> 16) & 0xffff,
        hi & 0xffff,
        lo >> 48,
        lo & 0xffff_ffff_ffff
    )
}
pub(crate) fn error_response(id: &str) -> Value {
    json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"Unsupported control request"}})
}
