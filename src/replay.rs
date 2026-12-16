//! Record/replay of LLM calls for tests and high time-scale e2e runs.
//!
//! Snapshots are one JSON file per request key (see [`request_key`](crate::request_key)).
//! `Replay` never touches the network and fails with [`LlmError::NoRecording`] when a
//! snapshot is missing. `Record` is an explicit opt-in that spends real money once per key.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    FallbackInfo, FinishReason, LlmClient, LlmError, LlmRequest, LlmResponse, ModelId, Provider,
    Tier, Usage, hash::request_key,
};

/// What a [`RecordReplayClient`] does with a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayMode {
    /// Serve the snapshot if it exists, else call the inner client once and save the answer.
    /// Real calls cost money: use only by hand for a deliberate recording run.
    Record,
    /// Snapshots only. A missing one is [`LlmError::NoRecording`]; the inner client is never called.
    Replay,
    /// Always call the inner client; nothing is read or written.
    Passthrough,
}

type TargetFn = Arc<dyn Fn(Tier) -> Option<(Provider, ModelId)> + Send + Sync>;

/// Wraps a client (usually the [`Router`](crate::Router)) and records or replays answers.
pub struct RecordReplayClient<C> {
    inner: C,
    dir: PathBuf,
    mode: ReplayMode,
    overwrite: bool,
    target: Option<TargetFn>,
}

impl<C: LlmClient> RecordReplayClient<C> {
    pub fn new(inner: C, dir: impl Into<PathBuf>, mode: ReplayMode) -> Self {
        Self {
            inner,
            dir: dir.into(),
            mode,
            overwrite: false,
            target: None,
        }
    }

    /// Reads `LLM_REPLAY_MODE` (`record`|`replay`|`passthrough`) and `LLM_REPLAY_DIR`.
    /// Returns `Ok(None)` when the mode variable is unset or empty, so recording can never
    /// switch on by accident. A bad value or a missing dir is a [`LlmError::Config`].
    pub fn from_env(
        inner: C,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, LlmError> {
        let Some(mode) = lookup("LLM_REPLAY_MODE").filter(|v| !v.trim().is_empty()) else {
            return Ok(None);
        };
        let mode = match mode.trim().to_lowercase().as_str() {
            "record" => ReplayMode::Record,
            "replay" => ReplayMode::Replay,
            "passthrough" => ReplayMode::Passthrough,
            _ => {
                return Err(LlmError::Config(
                    "LLM_REPLAY_MODE must be record, replay or passthrough".into(),
                ));
            }
        };
        let dir = lookup("LLM_REPLAY_DIR")
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| LlmError::Config("LLM_REPLAY_DIR is not set".into()))?;
        Ok(Some(Self::new(inner, dir, mode)))
    }

    /// Tells the client which provider/model a tier targets; they become part of the key.
    /// Use `Router::configured_target`, which does not depend on keys being present.
    pub fn with_target(
        mut self,
        target: impl Fn(Tier) -> Option<(Provider, ModelId)> + Send + Sync + 'static,
    ) -> Self {
        self.target = Some(Arc::new(target));
        self
    }

    /// In `Record` mode, re-record even when a snapshot exists.
    pub fn overwrite(mut self, yes: bool) -> Self {
        self.overwrite = yes;
        self
    }

    pub fn mode(&self) -> ReplayMode {
        self.mode
    }

    /// Mode to give a [`MeteredClient`](crate::MeteredClient) wrapped around this client.
    pub fn metering_mode(&self) -> crate::Mode {
        match self.mode {
            ReplayMode::Replay => crate::Mode::Replay,
            ReplayMode::Record | ReplayMode::Passthrough => crate::Mode::Live,
        }
    }

    /// The snapshot key of `req` as this client computes it.
    pub fn key_for(&self, req: &LlmRequest) -> String {
        let target = self.target.as_ref().and_then(|t| t(req.tier));
        request_key(req, target.as_ref().map(|(p, m)| (*p, m)))
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }
}

#[async_trait::async_trait]
impl<C: LlmClient> LlmClient for RecordReplayClient<C> {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        if self.mode == ReplayMode::Passthrough {
            return self.inner.complete(req).await;
        }
        let key = self.key_for(&req);
        let path = self.path(&key);
        let may_read = self.mode == ReplayMode::Replay || !self.overwrite;
        if may_read && let Some(snap) = load(&path)? {
            return Ok(snap.into_response(&req));
        }
        if self.mode == ReplayMode::Replay {
            return Err(LlmError::NoRecording(format!(
                "no snapshot {key} in {} (tier {}, prompt_version {:?}); record it once with LLM_REPLAY_MODE=record",
                self.dir.display(),
                req.tier,
                req.prompt_version,
            )));
        }
        let resp = self.inner.complete(req).await?;
        save(&path, &key, &resp)?;
        Ok(resp)
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    key: String,
    meta: Meta,
    response: Stored,
}

#[derive(Serialize, Deserialize)]
struct Meta {
    tier: Tier,
    provider: Provider,
    model: ModelId,
    prompt_version: Option<String>,
    /// Set when the recorded answer came from the tier's fallback. Absent in older snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fallback: Option<StoredFallback>,
}

/// Only the error class is kept (no provider message); replay rebuilds a placeholder error.
#[derive(Serialize, Deserialize)]
struct StoredFallback {
    primary_provider: Provider,
    primary_model: ModelId,
    primary_error_kind: String,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    text: String,
    input_tokens: u32,
    output_tokens: u32,
    cached_input_tokens: u32,
    reasoning_tokens: u32,
    /// Absent in snapshots recorded before v0.1.1.
    #[serde(default)]
    cache_write_tokens: u32,
    latency_ms: u64,
    finish_reason: String,
}

const SNAPSHOT_VERSION: u32 = 1;

impl Snapshot {
    fn into_response(self, req: &LlmRequest) -> LlmResponse {
        let r = self.response;
        LlmResponse {
            text: r.text,
            usage: Usage {
                input_tokens: r.input_tokens,
                output_tokens: r.output_tokens,
                cached_input_tokens: r.cached_input_tokens,
                reasoning_tokens: r.reasoning_tokens,
                cache_write_tokens: r.cache_write_tokens,
            },
            latency: Duration::from_millis(r.latency_ms),
            tier: req.tier,
            provider: self.meta.provider,
            model: self.meta.model,
            response_id: None,
            finish_reason: match r.finish_reason.as_str() {
                "stop" => FinishReason::Stop,
                "max_tokens" => FinishReason::MaxTokens,
                _ => FinishReason::Other,
            },
            prompt_version: req.prompt_version.clone(),
            fallback: self.meta.fallback.map(|f| FallbackInfo {
                primary_provider: f.primary_provider,
                primary_model: f.primary_model,
                primary_error: error_of_kind(&f.primary_error_kind),
            }),
        }
    }
}

/// Rebuilds an error of the stored class with a placeholder message.
fn error_of_kind(kind: &str) -> LlmError {
    let m = || "recorded fallback reason".to_owned();
    match kind {
        "auth" => LlmError::Auth(m()),
        "rate_limited" => LlmError::RateLimited { retry_after: None },
        "timeout" => LlmError::Timeout,
        "invalid_request" => LlmError::InvalidRequest(m()),
        "refused" => LlmError::Refused(m()),
        "filtered" => LlmError::Filtered(m()),
        "server" => LlmError::Server(m()),
        "parse" => LlmError::Parse(m()),
        "network" => LlmError::Network(m()),
        "config" => LlmError::Config(m()),
        _ => LlmError::Unavailable(m()),
    }
}

fn load(path: &Path) -> Result<Option<Snapshot>, LlmError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(LlmError::Config(format!(
                "cannot read {}: {e}",
                path.display()
            )));
        }
    };
    let snap: Snapshot = serde_json::from_str(&text)
        .map_err(|e| LlmError::Parse(format!("bad snapshot {}: {e}", path.display())))?;
    if snap.version != SNAPSHOT_VERSION {
        return Err(LlmError::Parse(format!(
            "snapshot {} has version {}, expected {SNAPSHOT_VERSION}",
            path.display(),
            snap.version
        )));
    }
    Ok(Some(snap))
}

fn save(path: &Path, key: &str, resp: &LlmResponse) -> Result<(), LlmError> {
    let snap = Snapshot {
        version: SNAPSHOT_VERSION,
        key: key.to_owned(),
        meta: Meta {
            tier: resp.tier,
            provider: resp.provider,
            model: resp.model.clone(),
            prompt_version: resp.prompt_version.clone(),
            fallback: resp.fallback.as_ref().map(|f| StoredFallback {
                primary_provider: f.primary_provider,
                primary_model: f.primary_model.clone(),
                primary_error_kind: f.primary_error.kind().to_owned(),
            }),
        },
        response: Stored {
            text: resp.text.clone(),
            input_tokens: resp.usage.input_tokens,
            output_tokens: resp.usage.output_tokens,
            cached_input_tokens: resp.usage.cached_input_tokens,
            reasoning_tokens: resp.usage.reasoning_tokens,
            cache_write_tokens: resp.usage.cache_write_tokens,
            latency_ms: u64::try_from(resp.latency.as_millis()).unwrap_or(u64::MAX),
            finish_reason: match resp.finish_reason {
                FinishReason::Stop => "stop",
                FinishReason::MaxTokens => "max_tokens",
                FinishReason::Other => "other",
            }
            .to_owned(),
        },
    };
    let io = |e: std::io::Error| LlmError::Config(format!("cannot write {}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let body = serde_json::to_string_pretty(&snap).map_err(|e| LlmError::Parse(e.to_string()))?;
    // write then rename so a crash never leaves half a snapshot
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body + "\n").map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)
}
