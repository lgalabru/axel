//! One Gemini call answered by Nous: translated to chat completions, sent,
//! and the whole answer translated back (ADR 0018).
//!
//! The answer is not streamed: a streaming call gets it as one server-sent
//! event, which `agy` accepts, and which spares translating stream deltas
//! (tool-call arguments split across chunks) at the cost of the first token
//! arriving with the last.

use std::time::{Duration, Instant};

use axel_store::ModelProvider;
use bytes::Bytes;
use http::header::{self, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use serde_json::Value;

use crate::analyze::Analysis;
use crate::gemini;
use crate::nous::{self, NousKey, model_for_nous};
use crate::observe::Usage;
use crate::record::{Failure, ProxyBody, Recording};
use crate::route::{Endpoint, Side};
use crate::server::Shared;
use crate::upstream::{CHAT_COMPLETIONS_PATH, Credential, Upstream};

/// The longest one model call may take, answer included. A high-effort turn
/// writing a large file runs a few minutes; ten is past that, and ends a
/// call whose provider stalled.
const CALL_TIMEOUT_MS: u64 = 600_000;
/// The largest answer read: 65,536 output tokens are under 1 MiB of JSON.
const ANSWER_BYTES_MAX: usize = 32 * 1024 * 1024;
/// Calls per request: the one asked for, and one with the fallback model
/// when the organization refuses the first by policy.
const ATTEMPTS_MAX: u32 = 2;

/// What Nous answered: its status and body, or why there was none.
struct Answer {
    status: StatusCode,
    body: Value,
    bytes: u64,
}

/// Answer `body`, a Gemini call for `model`, from the session's chat upstream.
pub(crate) async fn serve(shared: &Shared, endpoint: Endpoint, model: &str, body: &Bytes, started: Instant) -> Response<ProxyBody> {
    assert_eq!(endpoint.side(), Side::Gemini);
    let (Some(chat), Credential::Nous(key)) = (&shared.upstreams.chat, &shared.upstreams.credential) else {
        unreachable!("the Gemini side is routed only when the session runs on Nous");
    };
    let Ok(call) = serde_json::from_slice::<Value>(body) else {
        return gemini_error(StatusCode::BAD_REQUEST, "the request body is not JSON");
    };
    let Some(slug) = model_for_nous(Side::Gemini, model) else {
        return gemini_error(StatusCode::NOT_FOUND, "not a model name");
    };
    let analysis = Analysis { model: Some(slug.clone()), breakdown: None };
    let recording = Recording::start(shared.sink.clone(), shared.owner(), ModelProvider::Nous, endpoint, analysis, body.len() as u64, started);

    let mut slug = slug;
    let mut attempt = 0;
    let answer = loop {
        attempt += 1;
        assert!(attempt <= ATTEMPTS_MAX);
        let request = gemini::chat_request(&call, &slug);
        let answer = match post(shared, chat, key, &request).await {
            Ok(answer) => answer,
            Err(failure) => {
                recording.fail(failure);
                return gemini_error(StatusCode::BAD_GATEWAY, "Nous could not be reached");
            }
        };
        match fallback(shared, &answer, &slug) {
            Some(fallback) if attempt < ATTEMPTS_MAX => slug = fallback,
            _ => break answer,
        }
    };
    respond(endpoint, answer, recording)
}

/// The model to retry with: the fallback, when Nous refused `slug` by the
/// organization's policy and the fallback is another model.
fn fallback(shared: &Shared, answer: &Answer, slug: &str) -> Option<String> {
    let is_refused_by_policy = answer.status == StatusCode::FORBIDDEN && answer.body.get("code").and_then(Value::as_str) == Some("model_blocked_by_org_policy");
    let fallback = shared.upstreams.gemini_fallback_model.as_deref()?;
    (is_refused_by_policy && fallback != slug).then(|| fallback.to_string())
}

fn respond(endpoint: Endpoint, answer: Answer, recording: Recording) -> Response<ProxyBody> {
    let usage = usage(&answer.body);
    if !answer.status.is_success() {
        let message = provider_message(&answer.body);
        recording.complete(answer.status, usage, answer.bytes);
        return gemini_error(answer.status, &message);
    }
    let Some(translated) = gemini::gemini_response(&answer.body) else {
        recording.complete(StatusCode::BAD_GATEWAY, usage, answer.bytes);
        return gemini_error(StatusCode::BAD_GATEWAY, "Nous answered without a choice");
    };
    recording.complete(answer.status, usage, answer.bytes);
    match endpoint {
        Endpoint::GeminiStreamGenerate => whole(StatusCode::OK, "text/event-stream", format!("data: {translated}\r\n\r\n").into_bytes()),
        Endpoint::GeminiGenerate => whole(StatusCode::OK, "application/json", translated.to_string().into_bytes()),
        other => unreachable!("{other:?} is not a Gemini endpoint"),
    }
}

/// POST `request` to `chat`'s chat completions with the owner's key, and
/// read the whole answer within [`CALL_TIMEOUT_MS`] and [`ANSWER_BYTES_MAX`].
async fn post(shared: &Shared, chat: &Upstream, key: &NousKey, request: &Value) -> Result<Answer, Failure> {
    let mut outgoing = Request::new(Full::new(Bytes::from(request.to_string())));
    *outgoing.method_mut() = Method::POST;
    *outgoing.uri_mut() = chat.uri_for(CHAT_COMPLETIONS_PATH, None);
    let headers = outgoing.headers_mut();
    headers.insert(header::HOST, chat.host());
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.insert(header::AUTHORIZATION, key.bearer().clone());
    headers.insert(header::USER_AGENT, nous::user_agent());
    let call = async {
        let response = shared.client.request(outgoing).await.map_err(|e| if e.is_connect() { Failure::Connect } else { Failure::Request })?;
        let status = response.status();
        let collected = Limited::new(response.into_body(), ANSWER_BYTES_MAX).collect().await.map_err(|_| Failure::Stream)?;
        let bytes = collected.to_bytes();
        // A non-JSON answer (a proxy's HTML 502) keeps its status; its body says nothing usable.
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(Answer { status, body, bytes: bytes.len() as u64 })
    };
    tokio::time::timeout(Duration::from_millis(CALL_TIMEOUT_MS), call).await.unwrap_or(Err(Failure::Stream))
}

/// The row's usage, from a chat completions answer.
fn usage(body: &Value) -> Usage {
    let count = |pointer: &str| body.pointer(pointer).and_then(Value::as_u64);
    let cached = count("/usage/prompt_tokens_details/cached_tokens");
    let prompt = count("/usage/prompt_tokens");
    Usage {
        model: body.get("model").and_then(Value::as_str).and_then(crate::analyze::clean_model),
        // The row counts uncached input; chat completions counts it all.
        input_tokens: prompt.map(|p| p.saturating_sub(cached.unwrap_or(0))),
        output_tokens: count("/usage/completion_tokens"),
        cache_read_tokens: cached,
        cache_write_tokens: count("/usage/prompt_tokens_details/cache_write_tokens"),
        reasoning_tokens: count("/usage/completion_tokens_details/reasoning_tokens"),
        stop_reason: body.pointer("/choices/0/finish_reason").and_then(Value::as_str).and_then(short_code),
        error_type: body.get("code").and_then(Value::as_str).and_then(short_code),
    }
}

/// Longest stop reason or error code kept: provider enums are short.
const CODE_BYTES_MAX: usize = 64;

fn short_code(code: &str) -> Option<String> {
    let is_code = !code.is_empty() && code.len() <= CODE_BYTES_MAX && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    is_code.then(|| code.to_string())
}

/// Nous's error message for `agy` to show, bounded; never the request.
fn provider_message(body: &Value) -> String {
    let message = body.pointer("/error/message").or_else(|| body.get("message")).and_then(Value::as_str);
    let message = message.unwrap_or("Nous refused the call");
    message.chars().take(MESSAGE_CHARS_MAX).collect()
}

/// Longest provider message relayed to the harness.
const MESSAGE_CHARS_MAX: usize = 500;

fn gemini_error(status: StatusCode, message: &str) -> Response<ProxyBody> {
    whole(status, "application/json", gemini::error_body(status.as_u16(), message).to_string().into_bytes())
}

fn whole(status: StatusCode, content_type: &'static str, body: Vec<u8>) -> Response<ProxyBody> {
    let mut response = Response::new(ProxyBody::Whole(Some(Bytes::from(body))));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_counts_uncached_input_like_every_other_row() {
        let usage = usage(&json!({
            "model": "google/gemini-4-carbon",
            "choices": [{"finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 60}, "completion_tokens_details": {"reasoning_tokens": 5}},
        }));
        assert_eq!(usage.model.as_deref(), Some("google/gemini-4-carbon"));
        assert_eq!((usage.input_tokens, usage.cache_read_tokens, usage.output_tokens, usage.reasoning_tokens), (Some(40), Some(60), Some(7), Some(5)));
        assert_eq!(usage.stop_reason.as_deref(), Some("tool_calls"));
    }

    #[test]
    fn provider_text_is_bounded_and_codes_are_plain() {
        assert_eq!(provider_message(&json!({"message": "x".repeat(2000)})).len(), MESSAGE_CHARS_MAX);
        assert_eq!(provider_message(&Value::Null), "Nous refused the call");
        assert_eq!(short_code("model_blocked_by_org_policy").as_deref(), Some("model_blocked_by_org_policy"));
        assert_eq!(short_code("<script>"), None);
    }
}
