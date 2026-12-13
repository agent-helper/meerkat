use crate::{SdkError, wire::required_str};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use tokio::{sync::oneshot, time::Instant};

type Reply = oneshot::Sender<Result<Value, SdkError>>;
pub(crate) struct ControlRouter {
    next: u64,
    pending: HashMap<String, (Instant, Reply)>,
}
impl ControlRouter {
    pub fn new() -> Self {
        Self {
            next: 0,
            pending: HashMap::new(),
        }
    }
    pub fn register(
        &mut self,
        request: Value,
        timeout: Duration,
    ) -> (String, Value, oneshot::Receiver<Result<Value, SdkError>>) {
        self.next += 1;
        let id = format!("rust-{}", self.next);
        let (tx, rx) = oneshot::channel();
        self.pending
            .insert(id.clone(), (Instant::now() + timeout, tx));
        (
            id.clone(),
            json!({"type":"control_request","request_id":id,"request":request}),
            rx,
        )
    }
    pub fn route(&mut self, v: &Value) -> Result<(), SdkError> {
        let response = v.get("response").ok_or(SdkError::Protocol)?;
        let id = required_str(response, "request_id")?;
        let result = match required_str(response, "subtype")? {
            // A success without a payload (`apply_flag_settings`) acknowledges it all the same.
            "success" => Ok(Some(response.get("response").unwrap_or(&Value::Null))
                .filter(|v| v.is_object() || v.is_null())
                .ok_or(SdkError::Protocol)?
                .clone()),
            "error" => {
                response
                    .get("error")
                    .and_then(Value::as_str)
                    .ok_or(SdkError::Protocol)?;
                Err(SdkError::ControlRejected)
            }
            _ => return Err(SdkError::Protocol),
        };
        if let Some((deadline, tx)) = self.pending.remove(id) {
            let _ = tx.send(if deadline <= Instant::now() {
                Err(SdkError::ControlTimeout)
            } else {
                result
            });
        }
        Ok(())
    }
    pub fn expire(&mut self) {
        let now = Instant::now();
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, p)| p.0 <= now)
            .map(|(k, _)| k.clone())
            .collect();
        for id in expired {
            if let Some((_, tx)) = self.pending.remove(&id) {
                let _ = tx.send(Err(SdkError::ControlTimeout));
            }
        }
    }
    pub fn fail_all(&mut self, e: SdkError) {
        for (_, (_, tx)) in self.pending.drain() {
            let _ = tx.send(Err(e.clone()));
        }
    }
    pub fn len(&self) -> usize {
        self.pending.len()
    }
    pub fn register_with_reply(&mut self, request: Value, timeout: Duration, tx: Reply) -> Value {
        self.next += 1;
        let id = format!("rust-{}", self.next);
        self.pending
            .insert(id.clone(), (Instant::now() + timeout, tx));
        json!({"type":"control_request","request_id":id,"request":request})
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.values().map(|p| p.0).min()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn responses_are_correlated_once_and_redacted() {
        let mut r = ControlRouter::new();
        let (a, _, ar) = r.register(json!({"subtype":"interrupt"}), Duration::from_secs(60));
        let (b, _, br) = r.register(json!({"subtype":"interrupt"}), Duration::from_secs(60));
        r.route(&json!({"response":{"subtype":"error","request_id":b,"error":"secret"}}))
            .unwrap();
        r.route(&json!({"response":{"subtype":"success","request_id":a,"response":{"ok":true}}}))
            .unwrap();
        assert_eq!(ar.await.unwrap().unwrap(), json!({"ok":true}));
        assert_eq!(br.await.unwrap(), Err(SdkError::ControlRejected));
        r.route(&json!({"response":{"subtype":"success","request_id":a,"response":{}}}))
            .unwrap();
        assert!(r.pending.is_empty());
        assert!(r.route(&json!({"response":{}})).is_err());
    }
    #[tokio::test]
    async fn null_success_payload_is_a_valid_ack() {
        let mut r = ControlRouter::new();
        let (id, _, rx) = r.register(json!({"subtype":"interrupt"}), Duration::from_secs(1));
        r.route(&json!({"response":{"subtype":"success","request_id":id,"response":null}}))
            .unwrap();
        assert_eq!(rx.await.unwrap(), Ok(Value::Null));
    }
    #[tokio::test]
    async fn success_without_a_payload_is_a_valid_ack() {
        // As Claude Code 2.1.310 answers `apply_flag_settings`.
        let mut r = ControlRouter::new();
        let (id, _, rx) = r.register(json!({"subtype":"get_settings"}), Duration::from_secs(1));
        r.route(&json!({"response":{"subtype":"success","request_id":id}}))
            .unwrap();
        assert_eq!(rx.await.unwrap(), Ok(Value::Null));
        let (id, _, _rx) = r.register(json!({}), Duration::from_secs(1));
        let wrong = json!({"response":{"subtype":"success","request_id":id,"response":"text"}});
        assert_eq!(r.route(&wrong), Err(SdkError::Protocol));
    }
    #[tokio::test(start_paused = true)]
    async fn deadline_and_exit_drain_pending() {
        let mut r = ControlRouter::new();
        let (_, _, rx) = r.register(json!({}), Duration::from_secs(60));
        tokio::time::advance(Duration::from_secs(61)).await;
        r.expire();
        assert_eq!(rx.await.unwrap(), Err(SdkError::ControlTimeout));
        assert!(r.pending.is_empty());
        let (_, _, rx) = r.register(json!({}), Duration::from_secs(60));
        r.fail_all(SdkError::ChildExited);
        assert_eq!(rx.await.unwrap(), Err(SdkError::ChildExited));
    }
}
