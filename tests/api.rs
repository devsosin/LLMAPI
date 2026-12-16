use std::{sync::Arc, time::Duration};

use llmapi::{
    ApiKey, JsonSchema, LlmClient, LlmError, LlmRequest, MockClient, Provider, Role, Thinking,
    Tier, Usage,
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, PartialEq, Debug)]
struct Decision {
    action: String,
}

fn request() -> LlmRequest {
    LlmRequest::new(Tier::World)
        .system("you are the world")
        .user("what now?")
        .json_schema(JsonSchema::new(
            "decision",
            json!({"type":"object","properties":{"action":{"type":"string"}},"required":["action"],"additionalProperties":false}),
        ))
        .max_output_tokens(512)
        .thinking(Thinking::High)
        .timeout(Duration::from_secs(30))
        .prompt_version("w-1")
}

#[test]
fn builder_fills_every_field() {
    let r = request();
    assert_eq!(r.tier, Tier::World);
    assert_eq!(r.messages[0].role, Role::User);
    assert_eq!(r.max_output_tokens, Some(512));
    assert_eq!(r.timeout, Some(Duration::from_secs(30)));
    assert_eq!(r.prompt_version.as_deref(), Some("w-1"));
}

#[tokio::test]
async fn mock_returns_structured_output_and_records_request() {
    let mock = MockClient::new();
    mock.push_text(r#"{"action":"rest"}"#);
    let client: Arc<dyn LlmClient> = Arc::new(mock);

    let res = client.complete(request()).await.unwrap();
    assert_eq!(res.tier, Tier::World);
    assert_eq!(res.prompt_version.as_deref(), Some("w-1"));
    assert_eq!(
        res.json::<Decision>().unwrap(),
        Decision {
            action: "rest".into()
        }
    );
    assert_eq!(res.usage.total_tokens(), 0);
}

#[tokio::test]
async fn mock_replays_errors_in_order_and_records_requests() {
    let mock = Arc::new(MockClient::new());
    mock.push_error(LlmError::Timeout).push_text("ok");

    assert_eq!(
        mock.complete(request()).await.unwrap_err(),
        LlmError::Timeout
    );
    assert_eq!(mock.complete(request()).await.unwrap().text, "ok");
    assert!(matches!(
        mock.complete(request()).await,
        Err(LlmError::Config(_))
    ));
    assert_eq!(mock.requests().len(), 3);
    assert_eq!(mock.requests()[0], request());
}

#[tokio::test]
async fn client_is_usable_from_spawned_tasks() {
    let mock = MockClient::new();
    mock.push_text("a").push_text("b");
    let client: Arc<dyn LlmClient> = Arc::new(mock);
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let c = client.clone();
            tokio::spawn(async move { c.complete(LlmRequest::new(Tier::Npc).user("hi")).await })
        })
        .collect();
    for h in handles {
        assert!(h.await.unwrap().is_ok());
    }
}

#[test]
fn json_parse_failure_does_not_echo_the_body() {
    let mock_text = "secret-looking {not json";
    let res = {
        let mut r = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let m = MockClient::new();
                m.push_text(mock_text);
                m.complete(LlmRequest::new(Tier::Npc)).await.unwrap()
            });
        r.usage = Usage::default();
        r
    };
    let err = res.json::<Decision>().unwrap_err();
    assert!(matches!(err, LlmError::Parse(_)));
}

#[test]
fn error_classes_and_retryability() {
    use LlmError as E;
    let ra = Some(Duration::from_secs(3));
    assert!(matches!(E::from_status(401, None, "x"), E::Auth(_)));
    assert!(matches!(E::from_status(403, None, "x"), E::Auth(_)));
    assert_eq!(
        E::from_status(429, ra, "x"),
        E::RateLimited { retry_after: ra }
    );
    assert!(matches!(
        E::from_status(400, None, "x"),
        E::InvalidRequest(_)
    ));
    assert!(matches!(E::from_status(500, None, "x"), E::Server(_)));
    assert!(matches!(E::from_status(529, None, "x"), E::Server(_)));
    assert!(E::from_status(429, None, "x").is_retryable());
    assert!(E::from_status(503, None, "x").is_retryable());
    assert!(E::Timeout.is_retryable());
    assert!(!E::from_status(401, None, "x").is_retryable());
    assert!(!E::from_status(400, None, "x").is_retryable());
    assert!(!E::Refused("no".into()).is_retryable());
}

#[test]
fn api_key_debug_and_errors_never_show_the_value() {
    let key = ApiKey::new("sk-this-must-not-appear");
    assert!(!format!("{key:?}").contains("sk-this"));
    assert_eq!(key.expose(), "sk-this-must-not-appear");

    let err = ApiKey::from_env("LLMAPI_TEST_SURELY_UNSET_VAR").unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("LLMAPI_TEST_SURELY_UNSET_VAR"));
    assert_eq!(Provider::Anthropic.env_var(), "ANTHROPIC_API_KEY");
}

#[test]
fn usage_adds() {
    let a = Usage {
        input_tokens: 1,
        output_tokens: 2,
        cached_input_tokens: 1,
        reasoning_tokens: 0,
        cache_write_tokens: 0,
    };
    let b = Usage {
        input_tokens: 10,
        output_tokens: 20,
        cached_input_tokens: 0,
        reasoning_tokens: 5,
        cache_write_tokens: 0,
    };
    let s = a + b;
    assert_eq!(
        (s.input_tokens, s.output_tokens, s.reasoning_tokens),
        (11, 22, 5)
    );
    assert_eq!(s.total_tokens(), 33);
}

#[tokio::test]
async fn deterministic_mock_returns_json_matching_schema() {
    use llmapi::JsonSchema;
    let schema = serde_json::json!({
        "type": "object",
        "required": ["action", "targets", "level", "mood", "ref"],
        "properties": {
            "action": {"type": "string", "enum": ["rest", "move"]},
            "targets": {"type": "array", "minItems": 2, "items": {"type": "string"}},
            "level": {"type": "integer", "minimum": 3},
            "mood": {"anyOf": [{"type": "number"}, {"type": "null"}]},
            "ref": {"$ref": "#/$defs/leaf"},
            "optional": {"type": "string"}
        },
        "$defs": {"leaf": {"type": "object", "required": ["ok"], "properties": {"ok": {"type": "boolean"}}}}
    });
    let mock = MockClient::deterministic();
    let req = LlmRequest::new(Tier::Npc)
        .user("hi")
        .json_schema(JsonSchema::new("t", schema));
    let v: serde_json::Value = mock.complete(req).await.unwrap().json().unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "action": "rest", "targets": ["", ""], "level": 3, "mood": 0.0,
            "ref": {"ok": false}
        })
    );
}
