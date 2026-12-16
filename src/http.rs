//! Shared HTTP plumbing for the provider adapters (not public API).

use std::time::Duration;

use serde_json::Value;

use crate::LlmError;

pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// One reqwest client plus base URL and default deadline. No retries by design.
#[derive(Debug, Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
    base_url: String,
    pub(crate) timeout: Duration,
}

impl Http {
    pub(crate) fn new(base_url: &str, timeout: Duration) -> Self {
        Self {
            client: reqwest::Client::new(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            timeout,
        }
    }

    pub(crate) fn set_base_url(&mut self, base_url: &str) {
        self.base_url = base_url.trim_end_matches('/').to_owned();
    }

    /// POSTs `body` as JSON and returns the 2xx body text. Non-2xx statuses become classified
    /// [`LlmError`]s; the message holds only the provider's error text, never the request.
    pub(crate) async fn post_json(
        &self,
        path: &str,
        headers: &[(&str, &str)],
        body: &Value,
        timeout: Option<Duration>,
    ) -> Result<String, LlmError> {
        let mut req = self
            .client
            .post(format!("{}{}", self.base_url, path))
            .timeout(timeout.unwrap_or(self.timeout))
            .json(body);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await.map_err(map_transport)?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let text = resp.text().await.map_err(map_transport)?;
        if status.is_success() {
            Ok(text)
        } else {
            Err(LlmError::from_status(
                status.as_u16(),
                retry_after,
                &error_message(&text),
            ))
        }
    }
}

fn map_transport(e: reqwest::Error) -> LlmError {
    let e = e.without_url();
    if e.is_timeout() {
        LlmError::Timeout
    } else {
        LlmError::Network(e.to_string())
    }
}

/// `error.message` of the common provider error envelope, else a generic text.
fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "provider returned an error status".to_owned())
}
