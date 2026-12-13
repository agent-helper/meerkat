use crate::{
    CliOptions, ExitSummary, RequestId, SdkError,
    process::{self, Process},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

/// Methods that only read persisted threads, the model catalog, config.toml or the
/// logged-in account's rate limits; anything else is refused before sending.
const READ_ONLY: [&str; 8] = [
    "project/list",
    "thread/list",
    "thread/read",
    "thread/items/list",
    "thread/turns/list",
    "model/list",
    "config/read",
    "account/rateLimits/read",
];
/// At most this many pages of `model/list` are read.
pub(crate) const MODEL_PAGES: usize = 5;

/// Read-only request/response connection: never starts, resumes or changes a thread.
/// Calls are sequential; notifications are dropped and server requests declined.
pub struct Query {
    process: Process,
    options: CliOptions,
    sequence: u64,
}
impl Drop for Query {
    fn drop(&mut self) {
        self.process.shutdown.send_replace(true);
    }
}
impl Query {
    pub async fn connect(options: CliOptions) -> Result<Self, SdkError> {
        let process = process::spawn(&options)?;
        let mut query = Self {
            process,
            options,
            sequence: 0,
        };
        let timeout = query.options.limits.init_timeout;
        let initialized = async {
            query.request("initialize", json!({"clientInfo":{"name":"meerkat","title":"Meerkat","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}), timeout).await?;
            query.write(json!({"method":"initialized","params":{}}))
        }
        .await;
        match initialized {
            Ok(()) => Ok(query),
            Err(e) => {
                let _ = query.close().await;
                Err(e)
            }
        }
    }
    /// A rejected call keeps the connection; any other failure closes it.
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, SdkError> {
        if !READ_ONLY.contains(&method) {
            return Err(SdkError::UnsupportedControl);
        }
        if *self.process.shutdown.borrow() {
            return Err(SdkError::Closed);
        }
        let timeout = self.options.limits.control_timeout;
        let result = self.request(method, params, timeout).await;
        if matches!(&result, Err(e) if *e != SdkError::ControlRejected) {
            self.process.shutdown.send_replace(true);
        }
        result
    }
    /// The models `model/list` offers, every page of them, as [`Client::models`] reads them.
    ///
    /// [`Client::models`]: crate::Client::models
    pub async fn models(&mut self) -> Result<Vec<Value>, SdkError> {
        let mut rows = Vec::new();
        let mut cursor = Value::Null;
        for _ in 0..MODEL_PAGES {
            let page = self.call("model/list", json!({"cursor":cursor})).await?;
            rows.extend(page["data"].as_array().cloned().unwrap_or_default());
            cursor = page["nextCursor"].clone();
            if !cursor.is_string() {
                break;
            }
        }
        Ok(rows)
    }
    /// `config/read` as no project sees it: the user's config.toml, without what a trusted
    /// project's own adds.
    pub async fn config(&mut self) -> Result<Value, SdkError> {
        self.call("config/read", json!({})).await
    }
    /// `account/rateLimits/read`: the plan windows of the account Codex is logged in with,
    /// which app-server reads from the ChatGPT backend with that login.
    pub async fn rate_limits(&mut self) -> Result<Value, SdkError> {
        self.call("account/rateLimits/read", Value::Null).await
    }
    /// Waits for the owned process group to be reaped.
    pub async fn close(mut self) -> Result<ExitSummary, SdkError> {
        self.process.shutdown.send_replace(true);
        loop {
            if let Some(outcome) = self.process.outcome.borrow().clone() {
                return outcome.error.map_or(Ok(outcome.summary), Err);
            }
            if self.process.outcome.changed().await.is_err() {
                return Err(SdkError::Closed);
            }
        }
    }
    fn write(&self, v: Value) -> Result<(), SdkError> {
        if serde_json::to_vec(&v)
            .map_err(|_| SdkError::Protocol)?
            .len()
            > self.options.limits.frame_bytes
        {
            return Err(SdkError::FrameTooLarge);
        }
        self.process.writes.try_send(v).map_err(|e| match e {
            tokio::sync::mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            tokio::sync::mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
        })
    }
    async fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SdkError> {
        self.sequence += 1;
        let id = RequestId::String(format!("meerkat-{}", self.sequence));
        self.write(json!({"id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + timeout;
        loop {
            let frame = match timeout_at(deadline, self.process.frames.recv()).await {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    let failure = self.process.failure.lock().unwrap().clone();
                    return Err(failure.unwrap_or(SdkError::ChildExited));
                }
                Err(_) => return Err(SdkError::ControlTimeout),
            };
            match (frame.get("method"), frame.get("id")) {
                (Some(_), Some(server)) => self.write(
                    json!({"id":server,"error":{"code":-32601,"message":"Unsupported server request"}}),
                )?,
                (Some(_), None) => {}
                (None, Some(reply)) => {
                    // Calls are sequential, so any other response ID is invalid.
                    if serde_json::from_value::<RequestId>(reply.clone()).ok() != Some(id) {
                        return Err(SdkError::Protocol);
                    }
                    if let Some(error) = frame.get("error") {
                        return Err(
                            if frame.get("result").is_none() && error["code"].as_i64().is_some() {
                                SdkError::ControlRejected
                            } else {
                                SdkError::Protocol
                            },
                        );
                    }
                    return frame.get("result").cloned().ok_or(SdkError::Protocol);
                }
                (None, None) => return Err(SdkError::Protocol),
            }
        }
    }
}
