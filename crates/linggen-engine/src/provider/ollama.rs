use crate::message::ChatMessage;
use crate::provider::models::{StreamChunk, TokenUsage};
use anyhow::Result;
use futures_util::Stream;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tokio_util::codec::{FramedRead, LinesCodec};

/// Convert a canonical tool def into Ollama's wire shape. Ollama
/// natively accepts the OpenAI-nested form (`{type:"function",
/// function:{name, description, parameters}}`), so this is an
/// identity pass-through. Exists for parity with the other providers'
/// `wire_tool_def` so the system-prompt export can use a uniform
/// per-provider dispatch.
pub fn wire_tool_def(canonical: &serde_json::Value) -> Option<serde_json::Value> {
    Some(canonical.clone())
}

/// Build a compact summary of message roles + lengths for error logs.
fn summarize_messages(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .map(|m| {
            let tc = m.tool_calls.len();
            if tc > 0 {
                format!("{}({}ch,{}tc)", m.role, m.content.len(), tc)
            } else {
                format!("{}({}ch)", m.role, m.content.len())
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Clone)]
pub struct OllamaClient {
    http: Client,
    base_url: String,
    api_key: Option<String>,
}

impl OllamaClient {
    pub fn new(base_url: String, api_key: Option<String>) -> Self {
        // Idle limit generous because local models can pause long between
        // tokens under load.
        let http = crate::provider::stream_http(std::time::Duration::from_secs(300));
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
        }
    }

    pub async fn chat_text_with_keep_alive(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
    ) -> Result<String> {
        self.chat_text_inner(model, messages, keep_alive, None).await
    }

    /// Auto approval reviewer text call: disables Ollama thinking (`think: false`).
    pub(crate) async fn chat_text_for_reviewer(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
    ) -> Result<String> {
        self.chat_text_inner(model, messages, keep_alive, Some(false))
            .await
    }

    async fn chat_text_inner(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
        think: Option<bool>,
    ) -> Result<String> {
        let total_len: usize = messages.iter().map(|m| m.content.len()).sum();
        tracing::info!(
            "Ollama Request (Text): model={}, messages={}, total_chars={}",
            model,
            messages.len(),
            total_len
        );

        let url = format!("{}/api/chat", self.base_url);
        let req = ChatRequest {
            model: model.to_string(),
            messages: messages.iter().map(|m| m.sanitize_for_ollama()).collect(),
            stream: Some(false),
            format: None,
            keep_alive,
            think,
            tools: None,
        };

        let mut rb = self.http.post(url).json(&req);
        if let Some(key) = &self.api_key {
            rb = rb.header("Authorization", format!("Bearer {}", key));
        }
        let resp = rb.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            tracing::error!(
                "Ollama chat_text error ({}): {} | model={} msgs=[{}]",
                status,
                text,
                model,
                summarize_messages(messages)
            );
            if let Ok(body) = serde_json::to_string(&req) {
                let truncated_body = if body.len() > 500 {
                    format!(
                        "{}… ({} chars)",
                        &body[..body.floor_char_boundary(500)],
                        body.len()
                    )
                } else {
                    body
                };
                tracing::debug!("Ollama failed request body: {}", truncated_body);
            }
            let truncated_err = if text.len() > 500 {
                format!(
                    "{}… ({} chars)",
                    &text[..text.floor_char_boundary(500)],
                    text.len()
                )
            } else {
                text
            };
            return Err(crate::provider::error::ProviderError::http(
                status,
                &truncated_err,
                format!("ollama error ({}): {}", status, truncated_err),
            )
            .into());
        }

        let payload: ChatResponse = resp.json().await?;
        // Concat thinking + content so the engine's stream_with_thinking
        // can split them naturally via looks_like_json_action_start.
        let mut result = String::new();
        if let Some(thinking) = &payload.message.thinking {
            if !thinking.is_empty() {
                result.push_str(thinking);
                result.push('\n');
            }
        }
        result.push_str(&payload.message.content);
        Ok(result)
    }

    pub async fn chat_text_stream_with_keep_alive(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
    ) -> Result<impl Stream<Item = Result<StreamChunk>> + Send> {
        self.chat_text_stream_inner(model, messages, keep_alive, None)
            .await
    }

    /// Auto approval reviewer text stream: disables Ollama thinking (`think: false`).
    pub(crate) async fn chat_text_stream_for_reviewer(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
    ) -> Result<impl Stream<Item = Result<StreamChunk>> + Send> {
        self.chat_text_stream_inner(model, messages, keep_alive, Some(false))
            .await
    }

    async fn chat_text_stream_inner(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
        think: Option<bool>,
    ) -> Result<impl Stream<Item = Result<StreamChunk>> + Send> {
        let total_len: usize = messages.iter().map(|m| m.content.len()).sum();
        tracing::info!(
            "Ollama stream: model={} msgs={} chars={}",
            model,
            messages.len(),
            total_len
        );
        if let Some(last) = messages.last() {
            tracing::debug!("Last msg ({}): {:.200}", last.role, last.content);
        }

        let url = format!("{}/api/chat", self.base_url);
        let req = ChatRequest {
            model: model.to_string(),
            messages: messages.iter().map(|m| m.sanitize_for_ollama()).collect(),
            stream: Some(true),
            format: None,
            keep_alive,
            think,
            tools: None,
        };

        let mut rb = self.http.post(url).json(&req);
        if let Some(key) = &self.api_key {
            rb = rb.header("Authorization", format!("Bearer {}", key));
        }
        let resp = rb.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            tracing::error!(
                "Ollama chat_text_stream error ({}): {} | model={} msgs=[{}]",
                status,
                text,
                model,
                summarize_messages(messages)
            );
            if let Ok(body) = serde_json::to_string(&req) {
                let truncated_body = if body.len() > 500 {
                    format!(
                        "{}… ({} chars)",
                        &body[..body.floor_char_boundary(500)],
                        body.len()
                    )
                } else {
                    body
                };
                tracing::debug!("Ollama failed request body: {}", truncated_body);
            }
            let truncated_err = if text.len() > 500 {
                format!(
                    "{}… ({} chars)",
                    &text[..text.floor_char_boundary(500)],
                    text.len()
                )
            } else {
                text
            };
            return Err(crate::provider::error::ProviderError::http(
                status,
                &truncated_err,
                format!("ollama error ({}): {}", status, truncated_err),
            )
            .into());
        }

        let stream = resp
            .bytes_stream()
            .map(|item| item.map_err(std::io::Error::other));
        let reader = tokio_util::io::StreamReader::new(stream);
        let lines = FramedRead::new(reader, LinesCodec::new());

        let token_stream = lines.filter_map(|line_result| async move {
            let line = match line_result {
                Ok(l) => l,
                Err(e) => return Some(Err(crate::provider::stream_read_error(e))),
            };
            if line.trim().is_empty() {
                return None;
            }
            if let Some(err) = stream_error_line(&line) {
                return Some(Err(err));
            }
            // Ollama sends one JSON object per line
            let payload: ChatStreamResponse = match serde_json::from_str(&line) {
                Ok(p) => p,
                Err(e) => {
                    let truncated = if line.len() > 300 {
                        format!(
                            "{}… ({} chars)",
                            &line[..line.floor_char_boundary(300)],
                            line.len()
                        )
                    } else {
                        line.clone()
                    };
                    return Some(Err(anyhow::anyhow!(
                        "json parse error: {} (line: {})",
                        e,
                        truncated
                    )));
                }
            };

            // When done==true, Ollama includes token usage stats.
            if payload.done.unwrap_or(false) {
                return Some(Ok(StreamChunk::Usage(usage_of(
                    payload.prompt_eval_count,
                    payload.prompt_eval_cached_count,
                    payload.eval_count,
                ))));
            }

            // Emit thinking tokens followed by content tokens
            let mut result = String::new();
            if let Some(thinking) = &payload.message.thinking {
                result.push_str(thinking);
            }
            result.push_str(&payload.message.content);
            if result.is_empty() {
                None
            } else {
                Some(Ok(StreamChunk::Token(result)))
            }
        });

        Ok(token_stream)
    }

    /// Streaming chat with native tool calling support.
    /// Sends `tools` in the request and parses tool_calls from responses.
    /// Ollama emits tool_calls as complete objects in the final chunk (not incrementally).
    pub async fn chat_tool_stream_with_keep_alive(
        &self,
        model: &str,
        messages: &[ChatMessage],
        keep_alive: Option<String>,
        tools: Vec<serde_json::Value>,
    ) -> Result<impl Stream<Item = Result<StreamChunk>> + Send> {
        let total_len: usize = messages.iter().map(|m| m.content.len()).sum();
        tracing::info!(
            "Ollama tool stream: model={} msgs={} chars={} tools={}",
            model,
            messages.len(),
            total_len,
            tools.len()
        );

        let url = format!("{}/api/chat", self.base_url);
        let req = ChatRequest {
            model: model.to_string(),
            messages: messages.iter().map(|m| m.sanitize_for_ollama()).collect(),
            stream: Some(true),
            format: None,
            keep_alive,
            think: None,
            tools: Some(tools),
        };

        let mut rb = self.http.post(url).json(&req);
        if let Some(key) = &self.api_key {
            rb = rb.header("Authorization", format!("Bearer {}", key));
        }
        let resp = rb.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            tracing::error!(
                "Ollama chat_tool_stream error ({}): {} | model={} tools={} msgs=[{}]",
                status,
                text,
                model,
                req.tools.as_ref().map_or(0, |t| t.len()),
                summarize_messages(messages)
            );
            if let Ok(body) = serde_json::to_string(&req) {
                let truncated_body = if body.len() > 500 {
                    format!(
                        "{}… ({} chars)",
                        &body[..body.floor_char_boundary(500)],
                        body.len()
                    )
                } else {
                    body
                };
                tracing::debug!("Ollama failed request body: {}", truncated_body);
            }
            let truncated_err = if text.len() > 500 {
                format!(
                    "{}… ({} chars)",
                    &text[..text.floor_char_boundary(500)],
                    text.len()
                )
            } else {
                text
            };
            return Err(crate::provider::error::ProviderError::http(
                status,
                &truncated_err,
                format!("ollama error ({}): {}", status, truncated_err),
            )
            .into());
        }

        let stream = resp
            .bytes_stream()
            .map(|item| item.map_err(std::io::Error::other));
        let reader = tokio_util::io::StreamReader::new(stream);
        let lines = FramedRead::new(reader, LinesCodec::new());

        // Use map + flat_map instead of filter_map so that a single Ollama
        // response line can yield multiple StreamChunks (e.g. parallel tool calls).
        // Calls already read in earlier lines: a streaming Ollama can send
        // parallel calls one per line, each array numbered from 0 — numbered
        // per line, they would merge into one call.
        let mut calls_seen = 0usize;
        let token_stream = lines
            .map(move |line_result| {
                let line = match line_result {
                    Ok(l) => l,
                    Err(e) => return vec![Err(crate::provider::stream_read_error(e))],
                };
                if line.trim().is_empty() {
                    return vec![];
                }
                if let Some(err) = stream_error_line(&line) {
                    return vec![Err(err)];
                }

                // Parse as generic JSON to handle both text tokens and tool_calls.
                let payload: serde_json::Value = match serde_json::from_str(&line) {
                    Ok(p) => p,
                    Err(e) => {
                        let truncated = if line.len() > 300 {
                            format!(
                                "{}… ({} chars)",
                                &line[..line.floor_char_boundary(300)],
                                line.len()
                            )
                        } else {
                            line.clone()
                        };
                        return vec![Err(anyhow::anyhow!(
                            "json parse error: {} (line: {})",
                            e,
                            truncated
                        ))];
                    }
                };

                let done = payload
                    .get("done")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                if done {
                    let prompt_eval = payload.get("prompt_eval_count").and_then(|v| v.as_u64());
                    let eval = payload.get("eval_count").and_then(|v| v.as_u64());
                    // Present, including 0: a measured cache read. Absent
                    // (Ollama before 0.33.3): unknown, not zero.
                    let cached = payload
                        .get("prompt_eval_cached_count")
                        .and_then(|v| v.as_u64());
                    return vec![Ok(StreamChunk::Usage(usage_of(prompt_eval, cached, eval)))];
                }

                let message = match payload.get("message") {
                    Some(m) => m,
                    None => return vec![],
                };

                // Check for tool_calls in the message.
                // One StreamChunk per tool call, numbered across the stream.
                if let Some(tool_calls) = message.get("tool_calls").and_then(|v| v.as_array()) {
                    return tool_call_chunks(tool_calls, &mut calls_seen);
                }

                // Regular text content — only emit `content`, not `thinking`.
                // Ollama separates reasoning into message.thinking; we discard it
                // here because in native tool calling mode text goes directly to
                // the user and thinking is internal model reasoning.
                let result = message
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if result.is_empty() {
                    vec![]
                } else {
                    vec![Ok(StreamChunk::Token(result))]
                }
            })
            .flat_map(futures_util::stream::iter);

        Ok(token_stream)
    }

    /// Get the status of currently running models in Ollama.
    pub async fn get_ps(&self) -> Result<OllamaPsResponse> {
        let url = format!("{}/api/ps", self.base_url);
        let mut rb = self.http.get(url);
        if let Some(key) = &self.api_key {
            rb = rb.header("Authorization", format!("Bearer {}", key));
        }
        let resp = rb.send().await?;
        let payload: OllamaPsResponse = resp.json().await?;
        Ok(payload)
    }

    /// Best-effort: fetch the *effective* context window for a model.
    ///
    /// Prefers the live `context_length` from `/api/ps` (what Ollama actually
    /// loaded the model with — this is what determines real-world overflow),
    /// then falls back to `/api/show` metadata (the model's architectural max,
    /// e.g. 262K for qwen3) when the model isn't currently loaded.
    pub async fn get_model_context_window(&self, model: &str) -> Result<Option<usize>> {
        if let Ok(Some(running)) = self.get_running_context_length(model).await {
            return Ok(Some(running));
        }
        self.get_model_max_context_window(model).await
    }

    /// Live `context_length` from `/api/ps` for the named model, if loaded.
    pub async fn get_running_context_length(&self, model: &str) -> Result<Option<usize>> {
        let ps = self.get_ps().await?;
        let entry = ps
            .models
            .iter()
            .find(|m| m.name == model || m.model == model);
        Ok(entry.and_then(|m| m.context_length))
    }

    /// Metadata max context from /api/show — what the model architecture supports,
    /// not necessarily what's loaded.
    async fn get_model_max_context_window(&self, model: &str) -> Result<Option<usize>> {
        let url = format!("{}/api/show", self.base_url);
        let req = serde_json::json!({ "name": model });
        let mut rb = self.http.post(url).json(&req);
        if let Some(key) = &self.api_key {
            rb = rb.header("Authorization", format!("Bearer {}", key));
        }
        let resp = rb.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let truncated = if text.len() > 500 {
                format!("{}…", &text[..text.floor_char_boundary(500)])
            } else {
                text
            };
            return Err(crate::provider::error::ProviderError::http(
                status,
                &truncated,
                format!("ollama error ({}): {}", status, truncated),
            )
            .into());
        }

        let payload: OllamaShowResponse = resp.json().await?;

        // 1) parameters object or text
        if let Some(params) = payload.parameters.as_ref() {
            match params {
                OllamaShowParameters::Map(map) => {
                    if let Some(v) = map.get("num_ctx").and_then(parse_usize_value) {
                        return Ok(Some(v));
                    }
                    if let Some(v) = map.get("context_length").and_then(parse_usize_value) {
                        return Ok(Some(v));
                    }
                }
                OllamaShowParameters::Text(text) => {
                    if let Some(v) = parse_num_ctx_from_text(text) {
                        return Ok(Some(v));
                    }
                }
            }
        }

        // 2) parse from model_info keys like "<arch>.context_length"
        if let Some(model_info) = payload.model_info.as_ref() {
            for (key, value) in model_info {
                let key_lc = key.to_ascii_lowercase();
                if key_lc == "context_length"
                    || key_lc.ends_with(".context_length")
                    || key_lc.ends_with("_context_length")
                {
                    if let Some(v) = parse_usize_value(value) {
                        return Ok(Some(v));
                    }
                }
            }
        }

        // 3) parse from details object when available
        if let Some(details) = payload.details.as_ref() {
            for k in ["context_length", "num_ctx"] {
                if let Some(v) = details.get(k).and_then(parse_usize_value) {
                    return Ok(Some(v));
                }
            }
        }

        // 4) parse from modelfile text
        if let Some(modelfile) = payload.modelfile.as_deref() {
            if let Some(v) = parse_num_ctx_from_text(modelfile) {
                return Ok(Some(v));
            }
        }

        Ok(None)
    }

    /// Check if a model supports vision (image input) via /api/show capabilities.
    pub async fn get_model_has_vision(&self, model: &str) -> Result<bool> {
        let url = format!("{}/api/show", self.base_url);
        let req = serde_json::json!({ "name": model });
        let mut rb = self.http.post(url).json(&req);
        if let Some(key) = &self.api_key {
            rb = rb.header("Authorization", format!("Bearer {}", key));
        }
        let resp = rb.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let truncated = if text.len() > 500 {
                format!("{}…", &text[..text.floor_char_boundary(500)])
            } else {
                text
            };
            return Err(crate::provider::error::ProviderError::http(
                status,
                &truncated,
                format!("ollama error ({}): {}", status, truncated),
            )
            .into());
        }
        let payload: OllamaShowResponse = resp.json().await?;
        Ok(payload.capabilities.iter().any(|c| c == "vision"))
    }
}

fn parse_usize_value(value: &serde_json::Value) -> Option<usize> {
    if let Some(v) = value.as_u64() {
        return usize::try_from(v).ok();
    }
    if let Some(s) = value.as_str() {
        return parse_usize_token(s);
    }
    None
}

fn parse_usize_token(raw: &str) -> Option<usize> {
    let cleaned = raw.trim().trim_matches('"').trim_matches('\'');
    if let Ok(v) = cleaned.parse::<usize>() {
        return Some(v);
    }
    for token in cleaned.split(|c: char| c.is_whitespace() || c == '=' || c == ':') {
        let t = token.trim().trim_matches(',').trim_matches(';');
        if t.is_empty() {
            continue;
        }
        if let Ok(v) = t.parse::<usize>() {
            return Some(v);
        }
    }
    None
}

fn parse_num_ctx_from_line(line: &str) -> Option<usize> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix("PARAMETER") {
        s = rest.trim();
    }
    if s.is_empty() {
        return None;
    }

    if let Some((k, v)) = s.split_once('=') {
        let key = k.trim().to_ascii_lowercase();
        if key == "num_ctx" || key == "context_length" {
            return parse_usize_token(v);
        }
    }
    if let Some((k, v)) = s.split_once(':') {
        let key = k.trim().to_ascii_lowercase();
        if key == "num_ctx" || key == "context_length" {
            return parse_usize_token(v);
        }
    }

    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 2 {
        let key = parts[0].trim().to_ascii_lowercase();
        if key == "num_ctx" || key == "context_length" {
            return parse_usize_token(parts[1]);
        }
    }
    None
}

fn parse_num_ctx_from_text(text: &str) -> Option<usize> {
    for line in text.lines() {
        if let Some(v) = parse_num_ctx_from_line(line) {
            return Some(v);
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OllamaShowResponse {
    #[serde(default)]
    parameters: Option<OllamaShowParameters>,
    #[serde(default)]
    modelfile: Option<String>,
    #[serde(default)]
    model_info: Option<HashMap<String, serde_json::Value>>,
    #[serde(default)]
    details: Option<HashMap<String, serde_json::Value>>,
    #[serde(default)]
    capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum OllamaShowParameters {
    Map(HashMap<String, serde_json::Value>),
    Text(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaPsResponse {
    pub models: Vec<OllamaPsModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaPsModel {
    pub name: String,
    pub model: String,
    pub size: u64,
    pub size_vram: u64,
    pub details: OllamaPsModelDetails,
    /// Live context window Ollama loaded this model with (num_ctx).
    /// Present on recent Ollama versions; absent on older ones.
    #[serde(default)]
    pub context_length: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaPsModelDetails {
    pub parent_model: String,
    pub format: String,
    pub family: String,
    pub parameter_size: String,
    pub quantization_level: String,
}

// ---------------------------------------------------------------------------
// Native tool calling types (OpenAI-compatible)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep_alive: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    think: Option<bool>,
    /// OpenAI-compatible tool definitions for native function calling.
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone, Deserialize)]
struct ChatResponse {
    message: ChatMessage,
}

/// Extended response type for streaming chunks, includes token usage fields.
#[derive(Debug, Clone, Deserialize)]
struct ChatStreamResponse {
    message: ChatMessage,
    #[serde(default)]
    done: Option<bool>,
    #[serde(default)]
    prompt_eval_count: Option<u64>,
    /// Prompt tokens served from the prefix cache. Absent on Ollama
    /// before 0.33.3 — unknown, not a measured zero.
    #[serde(default)]
    prompt_eval_cached_count: Option<u64>,
    #[serde(default)]
    eval_count: Option<u64>,
}

/// One finished Ollama line's counts.
///
/// `prompt_eval_count` is the whole prompt, cached tokens included.
/// `cached` is `prompt_eval_cached_count` when the daemon sent it.
/// `prompt_eval_duration` covers only the uncached tokens and does not
/// yield a count, so a missing `cached` stays unknown.
fn usage_of(prompt_eval: Option<u64>, cached: Option<u64>, eval: Option<u64>) -> TokenUsage {
    TokenUsage {
        cache_write_tokens: None,
        prompt_tokens: prompt_eval.map(|v| v as usize),
        completion_tokens: eval.map(|v| v as usize),
        cached_tokens: cached.map(|v| v as usize),
        cache_unknown: cached.is_none(),
        total_tokens: match (prompt_eval, eval) {
            (Some(p), Some(c)) => Some((p + c) as usize),
            _ => None,
        },
    }
}

/// An `{"error": …}` line Ollama sends inside an open stream: the provider's
/// error, with its message, classified like any other.
fn stream_error_line(line: &str) -> Option<anyhow::Error> {
    #[derive(Deserialize)]
    struct ErrorLine {
        error: String,
    }
    let said: ErrorLine = serde_json::from_str(line).ok()?;
    Some(crate::provider::error::ProviderError::stream_event(said.error).into())
}

/// One line's `tool_calls` → one chunk per call, numbered after the
/// `calls_seen` earlier lines held. Ollama streams parallel calls one per
/// line, each array starting at 0: numbered per line, the second call
/// overwrote the first's name and appended to its arguments.
fn tool_call_chunks(
    tool_calls: &[serde_json::Value],
    calls_seen: &mut usize,
) -> Vec<Result<StreamChunk>> {
    use crate::provider::models::ToolCallChunk;
    let first = *calls_seen;
    *calls_seen += tool_calls.len();
    let mut chunks = Vec::with_capacity(tool_calls.len());
    for (idx, tc) in tool_calls.iter().enumerate() {
        let Some(func) = tc.get("function") else {
            continue;
        };
        let name = func
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let arguments = func.get("arguments").map(|v| v.to_string());
        let id = format!(
            "call_{}",
            &uuid::Uuid::new_v4().to_string().replace('-', "")[..24]
        );
        chunks.push(Ok(StreamChunk::ToolCall(ToolCallChunk {
            index: first + idx,
            id: Some(id),
            name,
            arguments_delta: arguments,
            thought_signature: None,
        })));
    }
    chunks
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use crate::provider::models::{ModelTally, Tokens};

    /// Ollama 0.33.3 sends `prompt_eval_cached_count` (the log line
    /// `matched=41413` of `total=41536`). Older daemons omit it.
    #[test]
    fn a_reported_cache_is_part_of_the_prompt_and_a_missing_one_is_unknown() {
        let hit = usage_of(Some(41_536), Some(41_413), Some(2));
        let tokens = Tokens::of(&hit).unwrap();
        assert_eq!(
            (tokens.input, tokens.cache_read, tokens.prompt()),
            (123, 41_413, 41_536)
        );
        assert!(!hit.cache_unknown);

        let cold = usage_of(Some(21), Some(0), Some(8));
        assert_eq!(cold.cached_tokens, Some(0));
        assert!(!cold.cache_unknown);

        let line = r#"{"message":{"role":"assistant","content":""},"done":true,"prompt_eval_count":41536,"prompt_eval_cached_count":41413,"eval_count":2}"#;
        let parsed: ChatStreamResponse = serde_json::from_str(line).unwrap();
        let from_line = usage_of(
            parsed.prompt_eval_count,
            parsed.prompt_eval_cached_count,
            parsed.eval_count,
        );
        assert_eq!(from_line.cached_tokens, Some(41_413));

        let old_line = r#"{"message":{"role":"assistant","content":""},"done":true,"prompt_eval_count":20,"eval_count":2}"#;
        let old: ChatStreamResponse = serde_json::from_str(old_line).unwrap();
        let unknown = usage_of(
            old.prompt_eval_count,
            old.prompt_eval_cached_count,
            old.eval_count,
        );
        assert!(unknown.cache_unknown);
        let mut tally = ModelTally::default();
        tally.add(Some(&unknown));
        assert_eq!((tally.cache_unknown, tally.tokens.cache_read), (1, 0));

        // The tool stream reads the same field off the raw line.
        let raw: serde_json::Value = serde_json::from_str(line).unwrap();
        let cached = raw.get("prompt_eval_cached_count").and_then(|v| v.as_u64());
        assert_eq!(cached, Some(41_413));
        let bare: serde_json::Value = serde_json::from_str(old_line).unwrap();
        assert!(bare.get("prompt_eval_cached_count").is_none());
    }
}

#[cfg(test)]
mod tool_call_tests {
    use super::*;
    use serde_json::json;

    /// Recorded from qwen3.8 on Ollama (2026-10-26): two parallel calls, one
    /// per streamed line, each line's array numbered from 0.
    #[test]
    fn parallel_calls_on_separate_lines_stay_separate() {
        let lines = [
            json!([{"id": "call_x", "function": {"index": 0, "name": "WebSearch",
                    "arguments": {"query": "pressurized basket"}}}]),
            json!([{"id": "call_y", "function": {"index": 1, "name": "ImageSearch",
                    "arguments": {"query": "basket photo"}}}]),
        ];
        let mut seen = 0;
        let calls: Vec<_> = lines
            .iter()
            .flat_map(|l| tool_call_chunks(l.as_array().unwrap(), &mut seen))
            .map(|c| match c.unwrap() {
                StreamChunk::ToolCall(tc) => {
                    (tc.index, tc.name.unwrap(), tc.arguments_delta.unwrap())
                }
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            calls,
            vec![
                (
                    0,
                    "WebSearch".into(),
                    r#"{"query":"pressurized basket"}"#.into()
                ),
                (
                    1,
                    "ImageSearch".into(),
                    r#"{"query":"basket photo"}"#.into()
                ),
            ]
        );
    }
}

#[cfg(test)]
mod stream_error_tests {
    use super::*;
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const SAID: &str =
        "model runner has unexpectedly stopped, this may be due to resource limitations";

    /// An Ollama that streams one token and then its own error line.
    async fn ollama_that_fails_mid_stream() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 65536];
            let _ = sock.read(&mut buf).await;
            let body = format!(
                "{}\n{{\"error\":\"{SAID}\"}}\n",
                r#"{"message":{"role":"assistant","content":"hi"},"done":false}"#
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/x-ndjson\r\nconnection: close\r\n\r\n{body}"
            );
            let _ = sock.write_all(reply.as_bytes()).await;
        });
        format!("http://{addr}")
    }

    fn the_error(items: Vec<Result<StreamChunk>>) -> anyhow::Error {
        items
            .into_iter()
            .find_map(|i| i.err())
            .expect("the provider's error reaches the caller")
    }

    #[tokio::test]
    async fn a_mid_stream_error_line_is_the_providers_error_in_a_text_stream() {
        let client = OllamaClient::new(ollama_that_fails_mid_stream().await, None);
        let msgs = vec![ChatMessage::new("user", "hi")];
        let stream = client
            .chat_text_stream_with_keep_alive("m", &msgs, None)
            .await
            .unwrap();
        let err = the_error(stream.collect().await);
        assert_eq!(err.to_string(), SAID);
        assert!(err
            .downcast_ref::<crate::provider::error::ProviderError>()
            .is_some());
    }

    #[tokio::test]
    async fn a_mid_stream_error_line_is_the_providers_error_in_a_tool_stream() {
        let client = OllamaClient::new(ollama_that_fails_mid_stream().await, None);
        let msgs = vec![ChatMessage::new("user", "hi")];
        let stream = client
            .chat_tool_stream_with_keep_alive("m", &msgs, None, vec![])
            .await
            .unwrap();
        let err = the_error(stream.collect().await);
        assert_eq!(err.to_string(), SAID);
        assert!(err
            .downcast_ref::<crate::provider::error::ProviderError>()
            .is_some());
    }

    async fn ollama_recording_request() -> (String, tokio::sync::oneshot::Receiver<serde_json::Value>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 65536];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let raw = String::from_utf8_lossy(&buf[..n]);
            let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("");
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(body_str) {
                let _ = tx.send(val);
            }
            let body = format!(
                "{}\n{}\n",
                r#"{"message":{"role":"assistant","content":"ALLOW"},"done":false}"#,
                r#"{"message":{"role":"assistant","content":""},"done":true}"#
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/x-ndjson\r\nconnection: close\r\n\r\n{body}"
            );
            let _ = sock.write_all(reply.as_bytes()).await;
        });
        (format!("http://{addr}"), rx)
    }

    #[tokio::test]
    async fn reviewer_stream_sends_think_false_while_normal_chat_omits_think() {
        let msgs = vec![ChatMessage::new("user", "review")];

        let (url, rx) = ollama_recording_request().await;
        let client = OllamaClient::new(url, None);
        let stream = client
            .chat_text_stream_for_reviewer("qwen3.8:27b-mlx", &msgs, None)
            .await
            .unwrap();
        let _: Vec<_> = stream.collect().await;
        let req = rx.await.unwrap();
        assert_eq!(req.get("think"), Some(&serde_json::Value::Bool(false)));

        let (url, rx) = ollama_recording_request().await;
        let client = OllamaClient::new(url, None);
        let stream = client
            .chat_text_stream_with_keep_alive("qwen3.8:27b-mlx", &msgs, None)
            .await
            .unwrap();
        let _: Vec<_> = stream.collect().await;
        let req = rx.await.unwrap();
        assert!(req.get("think").is_none());
    }
}
