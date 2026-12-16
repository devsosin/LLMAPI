//! Local mock HTTP server and the conformance suite every adapter must pass.
//! No real network, no real keys.
#![allow(dead_code)]

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use llmapi::{LlmClient, LlmError, LlmRequest, Tier};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

type ErrCheck = fn(&LlmError) -> bool;

pub const FAKE_KEY: &str = "test-key-not-a-secret-123";
pub const PROMPT: &str = "PROMPT-MARKER-xyz";

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub delay: Duration,
}

impl Reply {
    pub fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.to_owned(),
            delay: Duration::ZERO,
        }
    }

    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_owned(), v.to_owned()));
        self
    }

    pub fn delay(mut self, d: Duration) -> Self {
        self.delay = d;
        self
    }
}

#[derive(Debug, Clone)]
pub struct Recorded {
    pub path: String,
    /// Lower-cased header names.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).expect("request body is JSON")
    }
}

/// Serves scripted replies in order (the last one repeats) on 127.0.0.1.
pub struct MockServer {
    pub url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl MockServer {
    pub async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        tokio::spawn(async move {
            let mut n = 0usize;
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let reply = replies[n.min(replies.len() - 1)].clone();
                n += 1;
                let log = log.clone();
                tokio::spawn(async move {
                    let Some(rec) = read_request(&mut sock).await else {
                        return;
                    };
                    log.lock().expect("lock").push(rec);
                    tokio::time::sleep(reply.delay).await;
                    let mut head = format!(
                        "HTTP/1.1 {} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n",
                        reply.status,
                        reply.body.len()
                    );
                    for (k, v) in &reply.headers {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(reply.body.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        Self { url, requests }
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().expect("lock").clone()
    }
}

async fn read_request(sock: &mut tokio::net::TcpStream) -> Option<Recorded> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = sock.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.lines();
    let path = lines.next()?.split_whitespace().nth(1)?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_owned()))
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = sock.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Recorded {
        path,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}

pub fn request() -> LlmRequest {
    LlmRequest::new(Tier::World).system("sys").user(PROMPT)
}

/// What an adapter must do, whatever the provider. `make` builds a client for a base URL
/// with `FAKE_KEY` and a model for every tier except `Tier::Npc`.
pub struct Conformance<F> {
    pub make: F,
    /// A valid success body whose text is `expected_text`.
    pub ok_body: String,
    pub expected_text: String,
}

impl<F: Fn(&str) -> Arc<dyn LlmClient>> Conformance<F> {
    pub async fn run_all(&self) {
        self.success().await;
        self.status_mapping().await;
        self.timeout_and_cancel().await;
        self.no_secrets_in_errors().await;
        self.send_and_unconfigured_tier().await;
    }

    async fn success(&self) {
        let s = MockServer::start(vec![Reply::json(200, &self.ok_body)]).await;
        let c = (self.make)(&s.url);
        let r = c
            .complete(request().prompt_version("p1"))
            .await
            .expect("ok");
        assert_eq!(r.text, self.expected_text);
        assert_eq!(r.prompt_version.as_deref(), Some("p1"));
        assert_eq!(r.tier, Tier::World);
        assert!(r.usage.input_tokens > 0 && r.usage.output_tokens > 0);
        // Usage meaning (see `Usage` docs): cached and reasoning are subsets.
        assert!(r.usage.cached_input_tokens <= r.usage.input_tokens);
        assert!(r.usage.reasoning_tokens <= r.usage.output_tokens);
    }

    async fn status_mapping(&self) {
        let err = r#"{"error":{"message":"provider says no"}}"#;
        let cases: Vec<(Reply, ErrCheck)> = vec![
            (Reply::json(401, err), |e| matches!(e, LlmError::Auth(_))),
            (Reply::json(403, err), |e| matches!(e, LlmError::Auth(_))),
            (
                Reply::json(400, err),
                |e| matches!(e, LlmError::InvalidRequest(m) if m == "provider says no"),
            ),
            (Reply::json(429, err).header("retry-after", "7"), |e| {
                *e == LlmError::RateLimited {
                    retry_after: Some(Duration::from_secs(7)),
                }
            }),
            (Reply::json(500, err), |e| matches!(e, LlmError::Server(_))),
            (Reply::json(503, "not json"), |e| {
                matches!(e, LlmError::Server(_))
            }),
            (Reply::json(529, err), |e| matches!(e, LlmError::Server(_))),
            (Reply::json(200, "not json"), |e| {
                matches!(e, LlmError::Parse(_))
            }),
        ];
        for (reply, check) in cases {
            let status = reply.status;
            let s = MockServer::start(vec![reply]).await;
            let e = (self.make)(&s.url)
                .complete(request())
                .await
                .expect_err("error");
            assert!(check(&e), "status {status} mapped to {e:?}");
        }
        // retryable classes agree with the caller-facing helper
        assert!(LlmError::Server(String::new()).is_retryable());
    }

    async fn timeout_and_cancel(&self) {
        let slow = Reply::json(200, &self.ok_body).delay(Duration::from_millis(600));
        let s = MockServer::start(vec![slow, Reply::json(200, &self.ok_body)]).await;
        let c = (self.make)(&s.url);
        let e = c
            .complete(request().timeout(Duration::from_millis(100)))
            .await
            .expect_err("timeout");
        assert_eq!(e, LlmError::Timeout);
        assert!(e.is_retryable());

        // An absolute deadline cuts the call the same way, even with a long `timeout`.
        let s3 = MockServer::start(vec![
            Reply::json(200, &self.ok_body).delay(Duration::from_millis(600)),
        ])
        .await;
        let c3 = (self.make)(&s3.url);
        let e = c3
            .complete(
                request()
                    .timeout(Duration::from_secs(30))
                    .deadline(Instant::now() + Duration::from_millis(100)),
            )
            .await
            .expect_err("deadline");
        assert_eq!(e, LlmError::Timeout);
        // A deadline that has passed fails at once.
        let e = c3
            .complete(request().deadline(Instant::now()))
            .await
            .expect_err("passed deadline");
        assert_eq!(e, LlmError::Timeout);

        // Dropping the future (cancel) must not poison the client.
        let s2 = MockServer::start(vec![
            Reply::json(200, &self.ok_body).delay(Duration::from_millis(600)),
            Reply::json(200, &self.ok_body),
        ])
        .await;
        let c2 = (self.make)(&s2.url);
        let cancelled =
            tokio::time::timeout(Duration::from_millis(100), c2.complete(request())).await;
        assert!(cancelled.is_err(), "future was still pending");
        c2.complete(request()).await.expect("usable after cancel");
    }

    async fn no_secrets_in_errors(&self) {
        // unreachable port: transport error text must not carry the key or the prompt
        let c = (self.make)("http://127.0.0.1:1");
        let e = c.complete(request()).await.expect_err("refused");
        assert!(matches!(e, LlmError::Network(_)), "{e:?}");
        let text = format!("{e} {e:?}");
        assert!(!text.contains(FAKE_KEY) && !text.contains(PROMPT));
        assert!(
            !text.contains("127.0.0.1"),
            "url should be stripped: {text}"
        );
    }

    async fn send_and_unconfigured_tier(&self) {
        let s = MockServer::start(vec![Reply::json(200, &self.ok_body)]).await;
        let c = (self.make)(&s.url);
        let c2 = c.clone();
        // `spawn` needs a Send future
        let h = tokio::spawn(async move { c2.complete(request()).await });
        h.await.expect("join").expect("ok");
        let e = c
            .complete(LlmRequest::new(Tier::Npc).user("x"))
            .await
            .expect_err("no model for npc");
        // adapters answer Config, the Router answers Unavailable; neither may touch the network
        assert!(
            matches!(e, LlmError::Config(_) | LlmError::Unavailable(_)),
            "{e:?}"
        );
        assert_eq!(
            s.requests().len(),
            1,
            "config error must not hit the network"
        );
    }
}
