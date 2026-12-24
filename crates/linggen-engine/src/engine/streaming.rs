use super::types::*;
use crate::crisis_numbers::Talk;
use crate::engine::actions;
use crate::engine::model_choice::FallbackReason;
use crate::engine::render::normalize_tool_path_arg;
use crate::engine::spend::CallSpend;
use crate::message::ChatMessage;
use anyhow::Result;
use std::collections::HashSet;
use std::path::Path;
use tokio_stream::StreamExt as TokioStreamExt;
use tracing::warn;

// ---------------------------------------------------------------------------
// Think-tag stripping
// ---------------------------------------------------------------------------

/// A reply as it is kept: no `<think>` blocks, every number it writes in the
/// plain `[turn2image1]` form (`answer_refs::plain_refs`), and no crisis
/// number but the ones she has (`crisis_numbers`).
fn final_text(raw: &str, talk: &Talk) -> String {
    let text = strip_think_tags(raw);
    let text = crate::engine::answer_refs::plain_refs(&text);
    crate::crisis_numbers::checked(&text, talk)
}

/// The talk in `messages`, as the check on her numbers reads it.
pub(crate) fn talk_of(messages: &[ChatMessage]) -> Talk {
    let lines = messages.iter().filter_map(|m| match m.role.as_str() {
        "user" => Some((true, m.content.as_str())),
        "assistant" if !m.content.trim().is_empty() => Some((false, m.content.as_str())),
        _ => None,
    });
    Talk::here(lines)
}

/// Strip `<think>...</think>` blocks that many local models (Qwen, DeepSeek)
/// emit for chain-of-thought reasoning. These should not appear in user-facing
/// text responses. Also handles unclosed `<think>` (strips to end of string).
pub(crate) fn strip_think_tags(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut remaining = text;
    while let Some(start) = remaining.find("<think>") {
        result.push_str(&remaining[..start]);
        remaining = &remaining[start + 7..]; // skip "<think>"
        if let Some(end) = remaining.find("</think>") {
            remaining = &remaining[end + 8..]; // skip "</think>"
        } else {
            // Unclosed <think> — strip everything after it
            remaining = "";
        }
    }
    result.push_str(remaining);
    result
}

/// What of a streamed reply is shown live: the text outside `<think>`
/// blocks, decided token by token — the same text `strip_think_tags` keeps.
/// A tag split across tokens is held until it is whole.
#[derive(Default)]
pub(crate) struct ThinkFilter {
    /// Inside a think block.
    hidden: bool,
    /// The end of the last token, which may be the start of a tag.
    held: String,
}

impl ThinkFilter {
    /// The part of `token` that is shown.
    pub(crate) fn feed(&mut self, token: &str) -> String {
        let mut text = std::mem::take(&mut self.held);
        text.push_str(token);
        let mut shown = String::new();
        let mut rest = text.as_str();
        loop {
            let tag = if self.hidden { "</think>" } else { "<think>" };
            if let Some(at) = rest.find(tag) {
                if !self.hidden {
                    shown.push_str(&rest[..at]);
                }
                rest = &rest[at + tag.len()..];
                self.hidden = !self.hidden;
                continue;
            }
            let keep = partial_tag_len(rest, tag);
            let (now, later) = rest.split_at(rest.len() - keep);
            if !self.hidden {
                shown.push_str(now);
            }
            self.held = later.to_string();
            return shown;
        }
    }

    /// What is still held back when the stream ends: a start of a tag that
    /// never became one is text, shown unless inside a block.
    pub(crate) fn finish(&mut self) -> String {
        let held = std::mem::take(&mut self.held);
        if self.hidden {
            String::new()
        } else {
            held
        }
    }
}

/// How many bytes at the end of `text` could begin `tag`.
fn partial_tag_len(text: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&n| text.ends_with(&tag[..n]))
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// JSON recovery helpers
// ---------------------------------------------------------------------------

/// Extract the first valid JSON object from a string that may contain multiple
/// concatenated JSON objects (e.g. `{"a":1}{"b":2}`). Some models produce this
/// when they try to emit multiple tool calls under a single delta index.
fn extract_first_json_object(s: &str) -> Option<serde_json::Value> {
    let trimmed = s.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    // Use serde_json's streaming deserializer to read just the first object
    let mut de = serde_json::Deserializer::from_str(trimmed).into_iter::<serde_json::Value>();
    if let Some(Ok(val)) = de.next() {
        if val.is_object() {
            return Some(val);
        }
    }
    None
}

// ---------------------------------------------------------------------------
/// What a reply cut at the output limit was writing: the last tool call it
/// had begun (an empty name with empty arguments is a phantom, not a call),
/// else text.
fn cut_at_of(names: &[Option<String>], args: &[String]) -> CutAt {
    let begun = names
        .iter()
        .zip(args)
        .rev()
        .find(|(name, args)| name.as_deref().is_some_and(|n| !n.is_empty()) || !args.is_empty());
    match begun {
        Some((name, _)) => CutAt::ToolCall(name.clone().filter(|n| !n.is_empty())),
        None => CutAt::Text,
    }
}

// Free functions for parallel tool execution
// ---------------------------------------------------------------------------

/// Returns true for tools that are safe to execute in parallel.
/// Includes read-only tools and write tools (Write/Edit) which are
/// parallelizable when targeting different files (checked separately).
pub(crate) fn can_parallel_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Read"
            | "Glob"
            | "Grep"
            | "WebSearch"
            | "WebFetch"
            | "ImageSearch"
            | "VideoSearch"
            | "Skill"
            | "Write"
            | "Edit"
    )
}

/// Check if a batch of parallelizable actions has write-path conflicts
/// (multiple Write/Edit targeting the same file). Returns true if conflicts
/// exist, meaning the batch must fall back to sequential execution.
pub(crate) fn has_write_path_conflicts(actions: &[(&str, &serde_json::Value)], cwd: &Path) -> bool {
    let mut write_paths: HashSet<String> = HashSet::new();
    for (tool, args) in actions {
        if matches!(*tool, "Write" | "Edit") {
            match normalize_tool_path_arg(cwd, args) {
                Some(path) => {
                    if !write_paths.insert(path) {
                        return true; // duplicate path
                    }
                }
                None => return true, // can't determine path — be safe
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// AgentEngine model streaming methods
// ---------------------------------------------------------------------------

impl AgentEngine {
    /// App product for per-app usage attribution on the Linggen Cloud proxy
    /// (X-Linggen-App): what the session's bound skill declares as its
    /// `product`. Everything else meters the shared 'linggen' bucket.
    pub(crate) fn app_product(&self) -> Option<&str> {
        self.active_skill.as_ref()?.product.as_deref()
    }

    /// Stream model output with thinking-token forwarding.
    ///
    /// Uses `chat_text_stream` (no format constraint) instead of `chat_json`
    /// so the model can emit prose "thinking" tokens before the JSON action.
    /// Thinking tokens are shown by `self.stream` and the full
    /// accumulated text is returned for action parsing.
    pub(crate) async fn stream_with_thinking_model(
        &self,
        model_id: &str,
        messages: &[ChatMessage],
        spent: &mut CallSpend,
    ) -> Result<StreamResult> {
        use crate::provider::models::StreamChunk;
        let session_effort = self.session_effort();
        let effort = self.effort_ask(session_effort.as_deref());
        self.tell_if_effort_held_back(model_id, &effort).await;
        let mut stream = self
            .model_manager
            .chat_text_stream(model_id, messages, effort, self.app_product())
            .await?;
        spent.opened();
        let mut accumulated = String::new();
        let mut thinking_ended = false;
        let mut first_action: Option<(actions::ModelAction, usize)> = None;
        let mut steered = false;
        let mut cut = false;

        'stream: loop {
            // A user cancel must not wait out the rest of the stream — a long
            // silent thinking phase is exactly when the stop button gets
            // pressed, so poll the flag between chunks rather than only when
            // one happens to arrive.
            let chunk_result = loop {
                if self.is_cancelled().await {
                    anyhow::bail!("run cancelled");
                }
                if self.tools.builtins.steer_pending() {
                    steered = true;
                    break 'stream;
                }
                match tokio::time::timeout(
                    std::time::Duration::from_millis(250),
                    TokioStreamExt::next(&mut stream),
                )
                .await
                {
                    Ok(Some(result)) => break result,
                    Ok(None) => break 'stream, // stream ended
                    Err(_) => continue,        // no chunk yet — re-check cancel
                }
            };
            let chunk = chunk_result?;
            match chunk {
                StreamChunk::Token(token) => {
                    accumulated.push_str(&token);
                    if !thinking_ended {
                        if Self::looks_like_json_action_start(&accumulated) {
                            thinking_ended = true;
                            self.stream(ThinkingEvent::Done).await;
                        } else {
                            self.stream(ThinkingEvent::Token(token)).await;
                        }
                    }
                    // After thinking ended, try to parse the first complete action
                    // from the accumulated buffer. This avoids double-parsing later.
                    if thinking_ended && first_action.is_none() {
                        if let Some(parsed) = actions::try_parse_first_action(&accumulated) {
                            first_action = Some(parsed);
                        }
                    }
                }
                StreamChunk::Usage(usage) => spent.report(usage),
                StreamChunk::Cut => cut = true,
                StreamChunk::ToolCall(_) => {
                    // Tool call chunks are not expected in legacy streaming mode;
                    // they are handled by stream_with_tool_calling().
                }
            }
        }

        // If thinking never ended (entire response was prose), signal done.
        if !thinking_ended {
            self.stream(ThinkingEvent::Done).await;
        }

        // Strip <think>...</think> blocks from the accumulated text.
        let accumulated = final_text(&accumulated, &talk_of(messages));

        Ok(StreamResult {
            full_text: accumulated,
            token_usage: spent.usage().cloned(),
            first_action: first_action.filter(|_| !steered && !cut),
            tool_calls: Vec::new(),
            steered,
            // An action the reply had begun is a call; otherwise words.
            cut: cut.then_some(if thinking_ended {
                CutAt::ToolCall(None)
            } else {
                CutAt::Text
            }),
        })
    }

    /// Stream model output with native tool calling support.
    ///
    /// Sends tool definitions via the `tools` parameter and accumulates
    /// `StreamChunk::ToolCall` deltas into complete `ParsedToolCall` objects.
    /// Text content is shown as it comes by `self.stream`.
    pub(crate) async fn stream_with_tool_calling(
        &self,
        model_id: &str,
        messages: &[ChatMessage],
        tools: Vec<serde_json::Value>,
        spent: &mut CallSpend,
    ) -> Result<StreamResult> {
        use crate::provider::models::StreamChunk;

        let session_effort = self.session_effort();
        let effort = self.effort_ask(session_effort.as_deref());
        self.tell_if_effort_held_back(model_id, &effort).await;
        let mut stream = self
            .model_manager
            .chat_tool_stream(model_id, messages, tools, effort, self.app_product())
            .await?;
        spent.opened();

        let mut accumulated_text = String::new();
        // What of the text is shown live: none of a <think> block.
        let mut think = ThinkFilter::default();
        let talk = talk_of(messages);
        let mut numbers = crate::crisis_numbers::Filter::new(&talk);
        // Accumulate tool call deltas keyed by index
        let mut tc_ids: Vec<Option<String>> = Vec::new();
        let mut tc_names: Vec<Option<String>> = Vec::new();
        let mut tc_args: Vec<String> = Vec::new();
        let mut tc_thought_sigs: Vec<Option<String>> = Vec::new();
        let mut steered = false;
        let mut cut = false;

        'stream: loop {
            // Same cancel-poll as stream_with_thinking_model: a stop must not
            // wait for the next chunk of a long silent thinking phase.
            let chunk_result = loop {
                if self.is_cancelled().await {
                    anyhow::bail!("run cancelled");
                }
                if self.tools.builtins.steer_pending() {
                    steered = true;
                    break 'stream;
                }
                match tokio::time::timeout(
                    std::time::Duration::from_millis(250),
                    TokioStreamExt::next(&mut stream),
                )
                .await
                {
                    Ok(Some(result)) => break result,
                    Ok(None) => break 'stream, // stream ended
                    Err(_) => continue,        // no chunk yet — re-check cancel
                }
            };
            let chunk = chunk_result?;
            match chunk {
                StreamChunk::Token(token) => {
                    accumulated_text.push_str(&token);
                    // Stream content tokens so the UI shows progress in real time,
                    // none of a <think> block.
                    // Plan mode tokens stream normally — the UI shows them as
                    // a generating message. When PlanUpdate arrives the frontend
                    // replaces the streaming text with the PlanBlock.
                    let shown = numbers.feed(&think.feed(&token));
                    if !shown.is_empty() {
                        self.stream(ThinkingEvent::ContentToken(shown)).await;
                    }
                }
                StreamChunk::Usage(usage) => spent.report(usage),
                StreamChunk::Cut => cut = true,
                StreamChunk::ToolCall(tc) => {
                    let idx = tc.index;
                    // Grow accumulators if needed
                    while tc_ids.len() <= idx {
                        tc_ids.push(None);
                        tc_names.push(None);
                        tc_args.push(String::new());
                        tc_thought_sigs.push(None);
                    }
                    if let Some(id) = tc.id {
                        tc_ids[idx] = Some(id);
                    }
                    if let Some(ref name) = tc.name {
                        tc_names[idx] = Some(name.clone());
                    }
                    if let Some(args_delta) = tc.arguments_delta {
                        // Plan text streaming removed — the PlanBlock from
                        // finalize_plan_mode renders the full plan cleanly.
                        // Streaming caused: wrong position, \n formatting bugs,
                        // content disappearing due to finalizeMessage race.
                        tc_args[idx].push_str(&args_delta);
                    }
                    if tc.thought_signature.is_some() {
                        tc_thought_sigs[idx] = tc.thought_signature;
                    }
                }
            }
        }

        let shown = numbers.feed(&think.finish()) + &numbers.finish();
        if !shown.is_empty() {
            self.stream(ThinkingEvent::ContentToken(shown)).await;
        }
        // Signal content stream done (not thinking done — avoids re-enabling
        // the UI thinking indicator after content tokens have been streamed).
        self.stream(ThinkingEvent::ContentDone).await;

        // What a cut reply was writing: the call it had begun, else words.
        let cut_at = cut.then(|| cut_at_of(&tc_names, &tc_args));

        // Build ParsedToolCall objects from accumulated deltas.
        // Skip phantom entries (empty name + empty args) caused by Responses API
        // output_index gaps (text blocks occupy indices before function calls).
        // A steered stream keeps none: a call with no result breaks history.
        let mut tool_calls = Vec::new();
        // A cut stream keeps none either: the call it was writing is incomplete.
        let begun_calls = if steered || cut { 0 } else { tc_ids.len() };
        for i in 0..begun_calls {
            let name = tc_names[i].clone().unwrap_or_default();
            let args_str = &tc_args[i];
            if name.is_empty() && args_str.is_empty() {
                tracing::debug!(
                    "Skipping phantom tool call at index {} (empty name and args)",
                    i
                );
                continue;
            }
            let id = tc_ids[i]
                .clone()
                .unwrap_or_else(|| format!("fc_fallback_{}", i));
            let arguments = if args_str.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(args_str).unwrap_or_else(|_| {
                    // Some models (e.g. Qwen) concatenate multiple JSON objects
                    // into a single tool call delta: {"a":1}{"b":2}{"c":3}
                    // Try to extract the first valid JSON object.
                    extract_first_json_object(args_str).unwrap_or_else(|| {
                        warn!("Failed to parse tool call arguments as JSON: {}", args_str);
                        serde_json::json!({})
                    })
                })
            };
            let thought_signature = tc_thought_sigs.get(i).and_then(|s| s.clone());
            tool_calls.push(ParsedToolCall {
                id,
                name,
                arguments,
                thought_signature,
            });
        }

        // Strip <think>...</think> blocks from the accumulated text.
        let accumulated_text = final_text(&accumulated_text, &talk);

        if accumulated_text.is_empty() && tool_calls.is_empty() {
            warn!(
                "Model '{}' returned empty response (no text, no tool calls). Raw accumulated len={}, tool call deltas={}",
                model_id, accumulated_text.len(), tc_ids.len()
            );
        }

        Ok(StreamResult {
            full_text: accumulated_text,
            token_usage: spent.usage().cloned(),
            first_action: None,
            tool_calls,
            steered,
            cut: cut_at,
        })
    }

    /// Call the LLM using the configured model, falling back through the
    /// routing chain on rate-limit / context-limit / transient errors
    /// (`is_fallback_worthy_error`). Candidates: `routing.default_models`
    /// in order, then the always-injected Linggen Cloud model as last
    /// resort. Gated by `routing.model_fallback`. A quota error on one
    /// backend cascades — a same-backend sibling that 429s too just moves
    /// the chain along. A successful fallback sticks for the rest of the
    /// run via `self.model_id`; `default_model_id` restores the preferred
    /// model next turn. A bad request from a model switched to in this call
    /// also moves on (`refusal_of_switched_model`); if none is left the call
    /// ends on the first model's error.
    ///
    /// When `tools` is `Some`, uses native function calling via `stream_with_tool_calling()`.
    /// When `tools` is `None`, uses legacy JSON action format via `stream_with_thinking_model()`.
    pub(crate) async fn stream_with_fallback(
        &mut self,
        messages: &[ChatMessage],
        tools: Option<Vec<serde_json::Value>>,
    ) -> Result<StreamResult> {
        self.stream_on_chain(messages, tools)
            .await
            .map_err(|e| self.call_failed(e))
    }

    /// A loop step's model call ([`stream_with_fallback`](Self::stream_with_fallback)),
    /// which makes room once when the provider refuses the request as bigger
    /// than the model's window: the run's messages are compacted
    /// (`make_room_after_overflow`) and the call is sent again. A second
    /// refusal, or nothing left to compact, ends the call on the refusal.
    /// The run is noted as unable to go on only when the call finally fails.
    pub(crate) async fn stream_making_room(
        &mut self,
        messages: &mut Vec<ChatMessage>,
        tools: Option<Vec<serde_json::Value>>,
    ) -> Result<StreamResult> {
        let first = self.stream_on_chain(messages, tools.clone()).await;
        let result = match first {
            Err(e) if is_too_long(&e) => {
                if self.make_room_after_overflow(messages).await? {
                    self.stream_on_chain(messages, tools).await
                } else {
                    Err(e)
                }
            }
            other => other,
        };
        match result {
            Ok(streamed) => {
                self.refills.answered();
                Ok(streamed)
            }
            Err(e) => Err(self.call_failed(e)),
        }
    }

    /// A model call that failed for good: noted on the run as why it cannot
    /// go on, and worded with the next step the person can take.
    fn call_failed(&self, e: anyhow::Error) -> anyhow::Error {
        self.note_cannot_run(&e);
        crate::engine::model_choice::say_next_step(e, &self.model_manager, self.model_asker())
    }

    /// Why a failed model call means the run cannot go on, typed here where
    /// the error still is one (its provider kind, its reset), noted on the
    /// run: its outcome carries it to `agent_status`, the wait stream's last
    /// frame and a mission run's record. The model is the one that failed.
    pub(super) fn note_cannot_run(&self, err: &anyhow::Error) {
        let (Some(manager), Some(run_id)) = (self.tools.get_manager(), &self.run_id) else {
            return;
        };
        let model = manager
            .run_store
            .get_run(run_id)
            .and_then(|r| r.model)
            .unwrap_or_else(|| self.model_id.clone());
        let auth = self
            .model_manager
            .list_models()
            .into_iter()
            .find(|m| m.id == model)
            .map(|m| m.sign_in());
        let why = crate::cannot_run::CannotRun::of_model_error(err, Some(&model), auth);
        if let Some(why) = why {
            manager.run_store.set_cannot_run(run_id, why);
        }
    }

    /// [`stream_with_fallback`](Self::stream_with_fallback)'s calls: the
    /// preferred model, then the chain when the session may switch.
    async fn stream_on_chain(
        &mut self,
        messages: &[ChatMessage],
        tools: Option<Vec<serde_json::Value>>,
    ) -> Result<StreamResult> {
        crate::engine::cloud_meter::before_call(self).await?;
        let preferred = self.model_id.clone();
        let mut tried: Vec<String> = Vec::new();
        let mut model_id = preferred.clone();
        let mut fallback_reason: Option<FallbackReason> = None;

        // Two switches decide whether this call may move to another model: the
        // routing config's, and the session's own (`SessionMeta::model_fallback`,
        // off for a session a host made through `agent_run`). Asked once per
        // call (`model_choice::Switching`); the stored session's switch is read
        // then, so the picker's takes hold on the next call of a turn running.
        let switching = self.switching(self.session_id.as_deref());
        let session_switch = switching.session_allows();
        let may_switch = switching.may();

        // A room's guest runs only what the room shares — before any call,
        // whatever the session's switch says.
        if let Err(why) =
            crate::engine::model_choice::live(&self.model_manager, self.model_asker(), &model_id)
        {
            if why == crate::engine::model_choice::Why::NotShared {
                self.note_run_model(&model_id);
                return Err(anyhow::anyhow!("model '{model_id}' is {}", why.says()));
            }
        }

        // A session that may not switch cannot be saved by the chain either:
        // a model this machine does not have fails here, named, instead of
        // as "Model x not found" from deep in a client.
        if !session_switch && !crate::engine::model_choice::is_here(&self.model_manager, &model_id) {
            self.note_run_model(&model_id);
            return Err(self.model_manager.failed_without_switching(
                &model_id,
                &anyhow::anyhow!("that model is not configured on this machine"),
            ));
        }

        // Not `model_choice`'s: the cooldown skip and the stall retry below are
        // this call's own, about a model that failed a moment ago — `resolve`
        // chooses a turn's model before it starts, not during the call.
        //
        // A model that has already told us it is refusing is not worth a
        // round trip: spend the turn on something that can answer. Only when
        // the chain has an alternative — otherwise try it anyway and let the
        // provider's own error be the one the user reads.
        if may_switch && crate::provider::models::in_cooldown(&model_id) {
            if let Some(next) = self.next_fallback_model(&[model_id.clone()]) {
                // Why it is benched is what the board kept, not always a rate limit.
                let reason = crate::provider::models::standing(&model_id)
                    .map_or(FallbackReason::Unavailable, |s| FallbackReason::of_kind(s.kind));
                warn!("model '{model_id}' is still benched ({reason:?}); starting on '{next}'");
                fallback_reason = Some(reason);
                tried.push(model_id.clone());
                model_id = next;
            }
        }

        // Models that already stalled once this call: a second stall moves on.
        let mut stalled: Vec<String> = Vec::new();
        // The model and error that began the switch: what the call ends on if
        // a model it switched to then refuses the request and none is left.
        let mut switch_began_with: Option<(String, anyhow::Error)> = None;

        loop {
            // A fallback to a model of another family gets that family's
            // lines of the session's work section (`prompt::work`).
            let adjusted = self.messages_for_model(&model_id, messages);
            let attempt_messages = adjusted.as_deref().unwrap_or(messages);
            // What this attempt's provider counted, kept whether the attempt
            // ends well or not: a stopped or failed call is billed too.
            let mut spent = CallSpend::default();
            let result = if let Some(ref tool_defs) = tools {
                self.stream_with_tool_calling(&model_id, attempt_messages, tool_defs.clone(), &mut spent)
                    .await
            } else {
                self.stream_with_thinking_model(&model_id, attempt_messages, &mut spent).await
            };

            match result {
                Ok(result) => {
                    self.last_token_usage = result.token_usage.clone();
                    if let Some(u) = result.token_usage.as_ref() {
                        tracing::debug!(
                            "model call {model_id}: {:?}",
                            crate::provider::models::Tokens::of(u)
                        );
                    }
                    crate::provider::models::note_healthy(&model_id);
                    self.remember_call(&model_id, attempt_messages, tools.as_ref(), &result);
                    self.note_call(&model_id, &spent);
                    self.note_run_model(&model_id);
                    crate::engine::cloud_meter::after_call(self, result.token_usage.as_ref());
                    if model_id != preferred {
                        self.model_id = model_id.clone();
                        self.refresh_context_window().await;
                        // Show the model that actually answered. The picker is
                        // the user's only view of which one is running, and a
                        // switch it doesn't show is a switch they can't undo.
                        self.pin_session_model(&model_id).await;
                        self.emit_model_fallback_event(&preferred, &model_id, fallback_reason.unwrap_or(FallbackReason::Unavailable))
                            .await;
                        self.emit_context_usage_event("fallback", messages, 0).await;
                    }
                    return Ok(result);
                }
                Err(e) => {
                    self.note_call(&model_id, &spent);
                    // A backend that said nothing at all for the first-event
                    // window changed nothing: ask the same model once more
                    // before blaming it (a second silence benches it and
                    // moves down the chain like any other failure).
                    if stall_worth_retrying(&e, &model_id, &stalled) {
                        warn!("model '{model_id}' stalled ({e}); asking it once more");
                        stalled.push(model_id.clone());
                        continue;
                    }
                    crate::provider::models::note_unavailable(&model_id, &e);
                    tried.push(model_id.clone());
                    self.note_run_model(&model_id);
                    let worthy = crate::provider::models::is_fallback_worthy_error(&e);
                    let on_preferred = model_id == preferred;
                    let refused = refusal_of_switched_model(&e, on_preferred);
                    if !may_switch || !(worthy || refused) {
                        // The refusal another model would have answered: with
                        // the session's switch off, say which model failed and
                        // why, and that no other was tried.
                        return Err(if !session_switch && worthy {
                            self.model_manager.failed_without_switching(&model_id, &e)
                        } else {
                            e
                        });
                    }
                    let Some(next) = self.next_fallback_model(&tried) else {
                        if refused {
                            // The switch began with the first model's error;
                            // the later refusal is only for the log.
                            warn!("model '{model_id}' refused the request ({e}); no model left");
                            if let Some((first_model, first_error)) = switch_began_with.take() {
                                self.note_run_model(&first_model);
                                return Err(first_error);
                            }
                        }
                        return Err(e);
                    };
                    let why = if refused {
                        "refused the request"
                    } else {
                        "failed with fallback-worthy error"
                    };
                    warn!("model '{model_id}' {why} ({e}); falling back to '{next}'");
                    if fallback_reason.is_none() {
                        fallback_reason = Some(FallbackReason::of_error(&e));
                        switch_began_with = Some((model_id.clone(), e));
                    }
                    model_id = next;
                }
            }
        }
    }

    /// Record on the run which model answered (or failed) its latest model
    /// call — what `agent_status` reports as the run's `model`.
    fn note_run_model(&self, model_id: &str) {
        if let (Some(manager), Some(run_id)) = (self.tools.get_manager(), &self.run_id) {
            manager.run_store.set_model(run_id, model_id);
        }
    }

    /// Next untried, registered fallback candidate: the routing chain in
    /// order, then the always-injected Linggen Cloud model. Candidates whose
    /// credentials are absent are skipped — falling back to a model that can
    /// only bail AUTH_REQUIRED would replace the real error (a BYOK rate
    /// limit, say) with a sign-in demand for a model the user never chose.
    fn next_fallback_model(&self, tried: &[String]) -> Option<String> {
        crate::engine::model_choice::next_down(
            &self.model_manager,
            self.model_asker(),
            &self.default_models,
            tried,
        )
    }

    /// Who this turn asks for models as: a room's guest under its policy,
    /// else the owner.
    fn model_asker(&self) -> crate::engine::model_choice::Asker<'_> {
        self.tools
            .builtins
            .session_policy
            .as_ref()
            .map_or(crate::engine::model_choice::Asker::Owner, |p| p.asker())
    }

    /// Record the model actually in use as this member's in the session, so
    /// the picker shows it and its next turn starts there instead of walking the same failing
    /// chain again.
    async fn pin_session_model(&self, model_id: &str) {
        let (Some(manager), Some(session_id)) = (self.tools.get_manager(), &self.session_id) else {
            return;
        };
        let Some(agent) = self.agent_id.as_deref() else {
            return;
        };
        // The one writer of a member's kept model, as a picked one is written.
        crate::engine::session_members::set_model(&manager, session_id, agent, Some(model_id.to_string())).await;
    }

    /// Emit a ModelFallback event via the agent manager.
    pub(crate) async fn emit_model_fallback_event(
        &self,
        preferred: &str,
        actual: &str,
        reason: FallbackReason,
    ) {
        let agent_id = self
            .agent_id
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        self.emit(crate::engine::agent::AgentEvent::ModelFallback {
            agent_id,
            // The names are the model picker's (`ModelManager::display_name`).
            preferred_name: self.model_manager.name_of(preferred),
            actual_name: self.model_manager.name_of(actual),
            preferred_model: preferred.to_string(),
            actual_model: actual.to_string(),
            reason,
            run_id: self.run_id.clone(),
            subagent: self.parent_run_id.is_some(),
        })
        .await;
    }

    /// Drain any pending tool progress lines from the channel and forward
    /// them as AgentEvent::ToolProgress to the manager.
    pub(crate) async fn drain_tool_progress(
        &self,
        progress_rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, String, String)>,
    ) {
        let agent_id = self
            .agent_id
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        while let Ok((tool, stream, line)) = progress_rx.try_recv() {
            self.emit(crate::engine::agent::AgentEvent::ToolProgress {
                agent_id: agent_id.clone(),
                tool,
                line,
                stream,
                run_id: None,
            })
            .await;
        }
    }

    pub(crate) fn looks_like_json_action_start(text: &str) -> bool {
        if let Some(brace_idx) = text.rfind('{') {
            text[brace_idx..].contains("\"type\"")
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(tokens: &[&str]) -> String {
        let mut filter = ThinkFilter::default();
        let mut out: String = tokens.iter().map(|t| filter.feed(t)).collect();
        out.push_str(&filter.finish());
        out
    }

    /// Live text shows exactly what the kept text keeps: a second think
    /// section, a section opened and closed in one chunk, and a tag split
    /// across chunks all stay hidden.
    #[test]
    fn live_text_hides_every_think_section() {
        let two = ["<think>first", "</think>A", " <think>", "second", "</think>B"];
        assert_eq!(shown(&two), "A B");
        assert_eq!(shown(&two), strip_think_tags(&two.concat()));
        assert_eq!(shown(&["Hi <think>secret</think> there"]), "Hi  there");
        assert_eq!(shown(&["x<thi", "nk>hidden</th", "ink>y"]), "xy");
        assert_eq!(shown(&["a <b> c", " <thin"]), "a <b> c <thin");
        assert_eq!(shown(&["<think>never closed"]), "");
    }

    #[test]
    fn strip_think_tags_basic() {
        assert_eq!(
            strip_think_tags("<think>reasoning here</think>Hello!"),
            "Hello!"
        );
    }

    #[test]
    fn strip_think_tags_no_tags() {
        assert_eq!(strip_think_tags("Hello world"), "Hello world");
    }

    #[test]
    fn strip_think_tags_unclosed() {
        assert_eq!(
            strip_think_tags("Before<think>reasoning without end"),
            "Before"
        );
    }

    #[test]
    fn strip_think_tags_multiple() {
        assert_eq!(
            strip_think_tags("<think>first</think>A<think>second</think>B"),
            "AB"
        );
    }

    #[test]
    fn strip_think_tags_with_newlines() {
        let input = "<think>\nThe user said hi.\nI should respond.\n</think>\nHi! How can I help?";
        assert_eq!(strip_think_tags(input), "\nHi! How can I help?");
    }
}

/// The provider refused the request as bigger than the model's window.
fn is_too_long(err: &anyhow::Error) -> bool {
    use crate::provider::error::{kind_of, ProviderErrorKind};
    kind_of(err) == ProviderErrorKind::ContextTooLong
}

/// A bad request from a model this call switched to: the conversation it was
/// handed may be what that model cannot take (history another model made), so
/// the chain goes on. On the preferred model the same refusal is the caller's
/// own, and is returned at once.
fn refusal_of_switched_model(err: &anyhow::Error, on_preferred: bool) -> bool {
    use crate::provider::error::{kind_of, ProviderErrorKind};
    !on_preferred && kind_of(err) == ProviderErrorKind::BadRequest
}

/// A first-event stall on a model that has not stalled yet in this call.
fn stall_worth_retrying(err: &anyhow::Error, model_id: &str, stalled: &[String]) -> bool {
    use crate::provider::error::{kind_of, ProviderErrorKind};
    kind_of(err) == ProviderErrorKind::Stalled && !stalled.iter().any(|m| m == model_id)
}

#[cfg(test)]
mod stall_tests {
    use super::*;
    use crate::provider::error::{ProviderError, ProviderErrorKind};

    fn stall() -> anyhow::Error {
        ProviderError::new(
            ProviderErrorKind::Stalled,
            "no response (first-event guard)".into(),
        )
        .into()
    }

    #[test]
    fn a_first_stall_is_asked_again_a_second_moves_on() {
        let err = stall();
        assert!(stall_worth_retrying(&err, "m1", &[]));
        assert!(!stall_worth_retrying(&err, "m1", &["m1".to_string()]));
        // Another model in the chain still gets its own one retry.
        assert!(stall_worth_retrying(&err, "m2", &["m1".to_string()]));
    }

    #[test]
    fn only_a_stall_is_retried_on_the_same_model() {
        let other: anyhow::Error =
            ProviderError::new(ProviderErrorKind::Server5xx, "502".into()).into();
        assert!(!stall_worth_retrying(&other, "m1", &[]));
    }

    #[test]
    fn a_stall_is_a_reason_to_try_the_next_model() {
        assert!(ProviderErrorKind::Stalled.is_fallback_worthy());
    }
}

#[cfg(test)]
mod fallback_window_tests {
    use super::*;
    use crate::engine::agent::{AgentEvent, AgentManager};
    use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
    use crate::provider::models::ModelManager;
    use axum::{
        extract::State,
        http::StatusCode,
        routing::{get, post},
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct Fake {
        requests: Arc<Mutex<Vec<serde_json::Value>>>,
        backup_fails: bool,
        window_fails: bool,
    }

    async fn chat(
        State(fake): State<Fake>,
        Json(body): Json<serde_json::Value>,
    ) -> (StatusCode, String) {
        fake.requests.lock().unwrap().push(body.clone());
        if body["model"] == "primary" || fake.backup_fails {
            return (StatusCode::INTERNAL_SERVER_ERROR, "server error".into());
        }
        (StatusCode::OK, concat!(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"ok\"},\"done\":false}\n",
            "{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"prompt_eval_count\":20,\"eval_count\":2}\n"
        ).into())
    }

    async fn refusal_chat(
        State(requests): State<Arc<Mutex<Vec<serde_json::Value>>>>,
        Json(body): Json<serde_json::Value>,
    ) -> (StatusCode, String) {
        requests.lock().unwrap().push(body.clone());
        match body["model"].as_str().unwrap() {
            "primary" => (StatusCode::INTERNAL_SERVER_ERROR, "overloaded".into()),
            "bad" => (StatusCode::BAD_REQUEST, "reasoning_content required".into()),
            _ => (StatusCode::OK, concat!(
                "{\"message\":{\"role\":\"assistant\",\"content\":\"ok\"},\"done\":false}\n",
                "{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true}\n"
            ).into()),
        }
    }

    async fn refusal_case(preferred_bad: bool, third: bool) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new().route("/api/chat", post(refusal_chat)).with_state(requests.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let config = crate::config::Config::default();
        let cfg = EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
        let port = url.rsplit(':').next().unwrap();
        let ids: Vec<_> = ["primary", "bad", "third"].iter().map(|name| format!("refusal-{name}-{port}")).collect();
        let models: Vec<_> = ["primary", "bad", "third"].iter().zip(&ids).map(|(name, id)| {
            let mut m = model(name, &url, Some(32_000));
            m.id = id.clone();
            m
        }).collect();
        let models = Arc::new(ModelManager::new_with_credentials(models, &crate::credentials::Credentials::default()));
        let preferred = if preferred_bad { &ids[1] } else { &ids[0] };
        let mut engine = AgentEngine::new(cfg, models, preferred.clone(), AgentRole::Lead).unwrap();
        engine.agent_id = Some("ling".into());
        engine.default_models = if preferred_bad { vec![ids[1].clone(), ids[2].clone()] } else if third { ids.clone() } else { ids[..2].to_vec() };
        let (mut manager, mut events) = AgentManager::new(config, None, Arc::new(crate::engine::test_registries::Empty), Arc::new(crate::engine::test_registries::Empty), Arc::new(crate::engine::test_registries::Empty), InterfaceMode::Web);
        Arc::get_mut(&mut manager).unwrap().global_sessions = crate::state_fs::SessionStore::leaked(root.path().join("sessions"));
        let session = format!("s-refusal-{port}");
        manager.global_sessions.add_session(&crate::state_fs::sessions::SessionMeta { id: session.clone(), agents: vec![crate::state_fs::sessions::SessionMember::new("ling")], ..Default::default() }).unwrap();
        engine.set_manager_context(manager.clone());
        engine.session_id = Some(session.clone());
        // Hermetic: the always-injected Linggen Cloud model must not answer
        // from this machine's own account when the chain runs out.
        let cloud = crate::provider::models::LINGGEN_CLOUD_MODEL_ID;
        crate::provider::models::note_unavailable(cloud, &anyhow::anyhow!("429 Too Many Requests: rate limit"));
        let result = engine.stream_with_fallback(&[ChatMessage::new("user", "hello")], None).await;
        crate::provider::models::note_healthy(cloud);
        let pinned = manager.global_sessions.get_session_meta(&session).unwrap().unwrap().agents[0].model.clone();
        let asked: Vec<_> = requests.lock().unwrap().iter().map(|r| r["model"].as_str().unwrap().to_string()).collect();
        if preferred_bad {
            assert!(result.err().unwrap().to_string().contains("reasoning_content"));
            assert_eq!(asked, ["bad"]);
            assert_eq!(engine.model_id, ids[1]);
            assert_eq!(pinned, None);
        } else if third {
            assert_eq!(result.unwrap().full_text, "ok");
            assert_eq!(asked, ["primary", "bad", "third"]);
            assert_eq!(engine.model_id, ids[2]);
            assert_eq!(pinned.as_deref(), Some(ids[2].as_str()));
            assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|(e, _)| matches!(e, AgentEvent::ModelFallback { actual_model, .. } if actual_model == ids[2])));
        } else {
            let error = result.err().unwrap().to_string();
            assert!(error.contains("overloaded") && !error.contains("reasoning_content"), "{error}");
            assert_eq!(asked, ["primary", "bad"]);
            assert_eq!(engine.model_id, ids[0]);
            assert_eq!(pinned, None);
        }
        assert!(!crate::provider::models::in_cooldown(&ids[1]));
        server.abort();
    }

    #[tokio::test]
    async fn fallback_bad_request_moves_on_to_third_model() { refusal_case(false, true).await; }
    #[tokio::test]
    async fn fallback_bad_request_without_next_returns_first_error() { refusal_case(false, false).await; }
    #[tokio::test]
    async fn preferred_bad_request_does_not_switch() { refusal_case(true, true).await; }

    async fn show(State(fake): State<Fake>) -> (StatusCode, &'static str) {
        if fake.window_fails {
            (StatusCode::INTERNAL_SERVER_ERROR, "unavailable")
        } else {
            (StatusCode::OK, "{}")
        }
    }

    fn model(id: &str, url: &str, window: Option<usize>) -> crate::config::ModelConfig {
        crate::config::ModelConfig {
            id: id.into(),
            provider: "ollama".into(),
            url: url.into(),
            model: id.into(),
            api_key: None,
            keep_alive: None,
            context_window: window,
            tags: vec![],
            supports_tools: Some(true),
            auth_mode: None,
            reasoning_effort: None,
            max_output_tokens: None,
            provided_by: None,
            is_builtin: false,
        }
    }

    async fn run_case(window: Option<usize>, backup_fails: bool, window_fails: bool) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake {
            requests: requests.clone(),
            backup_fails,
            window_fails,
        };
        let app = Router::new()
            .route("/api/chat", post(chat))
            .route(
                "/api/ps",
                get(|| async { Json(serde_json::json!({"models": []})) }),
            )
            .route("/api/show", post(show))
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let config = crate::config::Config::default();
        let cfg = EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
        let primary = format!("fallback-test-primary-{}", url.rsplit(':').next().unwrap());
        let backup = format!("fallback-test-backup-{}", url.rsplit(':').next().unwrap());
        let mut primary_model = model("primary", &url, Some(128_000));
        primary_model.id = primary.clone();
        let mut backup_model = model("backup", &url, window);
        backup_model.id = backup.clone();
        let models = Arc::new(ModelManager::new_with_credentials(
            vec![primary_model, backup_model],
            &crate::credentials::Credentials::default(),
        ));
        let mut engine = AgentEngine::new(cfg, models, primary.clone(), AgentRole::Lead).unwrap();
        // The manager is wired only to an engine with an agent id.
        engine.agent_id = Some("ling".into());
        engine.default_models = vec![primary.clone(), backup.clone()];
        engine.context_window_tokens = Some(128_000);
        engine.context_window_model = Some(primary.clone());
        let (manager, mut events) = AgentManager::new(
            config,
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        engine.set_manager_context(manager);
        let messages = vec![ChatMessage::new("user", "unchanged input")];
        // Hermetic: the always-injected Linggen Cloud model would answer from
        // this machine's own account once the backup fails. Bench it here.
        let cloud = crate::provider::models::LINGGEN_CLOUD_MODEL_ID;
        if backup_fails {
            crate::provider::models::note_unavailable(
                cloud,
                &anyhow::anyhow!("429 Too Many Requests: rate limit"),
            );
            assert!(crate::provider::models::in_cooldown(cloud));
        }
        let result = engine.stream_with_fallback(&messages, None).await;
        if backup_fails {
            crate::provider::models::note_healthy(cloud);
        }
        let calls = requests.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["model"], "primary");
        assert_eq!(calls[1]["model"], "backup");
        assert_eq!(calls[0]["messages"], calls[1]["messages"]);
        let events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .map(|(event, _)| event)
            .collect();
        if backup_fails {
            assert!(result.is_err());
            assert_eq!(engine.model_id, primary);
            assert_eq!(engine.context_window_tokens, Some(128_000));
            assert_eq!(
                engine.context_window_model.as_deref(),
                Some(primary.as_str())
            );
            assert!(!events.iter().any(|e| matches!(
                e,
                AgentEvent::ModelFallback { .. } | AgentEvent::ContextUsage { .. }
            )));
        } else {
            assert_eq!(result.unwrap().full_text, "ok");
            assert_eq!(engine.model_id, backup);
            assert_eq!(engine.context_window_tokens, window);
            assert_eq!(
                engine.context_window_model.as_deref(),
                Some(backup.as_str())
            );
            assert!(events.iter().any(|e| matches!(e, AgentEvent::ModelFallback { preferred_model, actual_model, reason, .. } if preferred_model == &primary && actual_model == &backup && *reason != FallbackReason::NotConfigured)));
            assert!(events.iter().any(|e| matches!(e, AgentEvent::ContextUsage { stage, token_limit, actual_prompt_tokens: None, actual_completion_tokens: None, compressed: false, message_count: 1, .. } if stage == "fallback" && *token_limit == window)));
        }
        server.abort();
    }

    #[tokio::test]
    async fn fallback_refreshes_window_and_emits_events() {
        run_case(Some(32_000), false, false).await;
    }
    #[tokio::test]
    async fn fallback_clears_unknown_window() {
        run_case(None, false, false).await;
    }
    #[tokio::test]
    async fn fallback_clears_window_when_lookup_fails() {
        run_case(None, false, true).await;
    }
    #[tokio::test]
    async fn failed_backup_keeps_primary_window_and_emits_no_switch() {
        run_case(Some(32_000), true, false).await;
    }

    /// A model benched for a stall is skipped on the next turn, and the notice
    /// says it stopped answering — not that it is rate-limited.
    #[tokio::test]
    async fn a_benched_models_skip_tells_why_it_was_benched() {
        use crate::provider::error::{ProviderError, ProviderErrorKind};
        let requests = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake { requests: requests.clone(), backup_fails: false, window_fails: false };
        let app = Router::new()
            .route("/api/chat", post(chat))
            .route("/api/ps", get(|| async { Json(serde_json::json!({"models": []})) }))
            .route("/api/show", post(show))
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let config = crate::config::Config::default();
        let cfg = EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
        let tag = url.rsplit(':').next().unwrap();
        let (primary, backup) = (format!("bench-skip-primary-{tag}"), format!("bench-skip-backup-{tag}"));
        let mut a = model("primary", &url, Some(128_000));
        a.id = primary.clone();
        let mut b = model("backup", &url, Some(32_000));
        b.id = backup.clone();
        let models = Arc::new(ModelManager::new_with_credentials(vec![a, b], &crate::credentials::Credentials::default()));
        let mut engine = AgentEngine::new(cfg, models, primary.clone(), AgentRole::Lead).unwrap();
        engine.agent_id = Some("ling".into());
        engine.default_models = vec![primary.clone(), backup.clone()];
        let (manager, mut events) = AgentManager::new(
            config,
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        engine.set_manager_context(manager);
        crate::provider::models::note_unavailable(
            &primary,
            &ProviderError::new(ProviderErrorKind::Stalled, "no first event".into()).into(),
        );
        let result = engine.stream_with_fallback(&[ChatMessage::new("user", "hi")], None).await;
        crate::provider::models::note_healthy(&primary);
        assert_eq!(result.unwrap().full_text, "ok");
        let asked: Vec<_> = requests.lock().unwrap().iter().map(|r| r["model"].as_str().unwrap().to_string()).collect();
        assert_eq!(asked, ["backup"], "the benched primary is not asked");
        let events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).map(|(e, _)| e).collect();
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ModelFallback { preferred_model, actual_model, reason, .. }
            if preferred_model == &primary && actual_model == &backup && *reason == FallbackReason::Stalled)));
        server.abort();
    }

    /// One failing primary and a healthy backup, in a session whose model
    /// switch is `flag`: the result, the models the fake was asked, the model
    /// the run records as its last answerer, and the session's stored model.
    async fn run_session_case(
        flag: Option<bool>,
    ) -> (
        Result<StreamResult>,
        Vec<String>,
        Option<String>,
        String,
        String,
    ) {
        run_session_case_as(flag, None).await
    }

    /// [`run_session_case`] for a room's guest the room shares only the
    /// primary (`Some(true)`) or only the backup (`Some(false)`) with.
    async fn run_session_case_as(
        flag: Option<bool>,
        guest_shares_primary: Option<bool>,
    ) -> (
        Result<StreamResult>,
        Vec<String>,
        Option<String>,
        String,
        String,
    ) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake {
            requests: requests.clone(),
            backup_fails: false,
            window_fails: false,
        };
        let app = Router::new()
            .route("/api/chat", post(chat))
            .route(
                "/api/ps",
                get(|| async { Json(serde_json::json!({"models": []})) }),
            )
            .route("/api/show", post(show))
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let config = crate::config::Config::default();
        let cfg = EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
        let port = url.rsplit(':').next().unwrap();
        let (primary, backup) = (format!("nf-primary-{port}"), format!("nf-backup-{port}"));
        let (mut a, mut b) = (model("primary", &url, None), model("backup", &url, None));
        (a.id, b.id) = (primary.clone(), backup.clone());
        let models = Arc::new(ModelManager::new_with_credentials(
            vec![a, b],
            &crate::credentials::Credentials::default(),
        ));
        let mut engine = AgentEngine::new(cfg, models, primary.clone(), AgentRole::Lead).unwrap();
        engine.agent_id = Some("ling".into());
        engine.default_models = vec![primary.clone(), backup.clone()];
        let (mut manager, _events) = AgentManager::new(
            config,
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        // The session store in a temp dir — never the person's own.
        let sessions = root.path().join("sessions");
        Arc::get_mut(&mut manager)
            .expect("a fresh manager")
            .global_sessions = crate::state_fs::SessionStore::leaked(sessions);
        let session = format!("s-nf-{port}");
        manager
            .global_sessions
            .add_session(&crate::state_fs::sessions::SessionMeta {
                id: session.clone(),
                model_fallback: flag,
                effort: None,
                agents: vec![crate::state_fs::sessions::SessionMember::new("ling")],
                ..Default::default()
            })
            .unwrap();
        let run_id = manager
            .begin_agent_run(root.path(), Some(&session), "ling", None, None)
            .await
            .unwrap();
        engine.set_manager_context(manager.clone());
        engine.session_id = Some(session.clone());
        engine.set_run_id(Some(run_id.clone()));
        if let Some(primary_only) = guest_shares_primary {
            let shared = if primary_only { &primary } else { &backup };
            crate::engine::session_policy::SessionPolicy::consumer(
                crate::engine::session_policy::ConsumerCeiling {
                    models: vec![shared.clone()],
                    ..Default::default()
                },
            )
            .apply(&mut engine);
        }
        let messages = vec![ChatMessage::new("user", "hello")];
        let result = engine.stream_with_fallback(&messages, None).await;
        let asked: Vec<String> = requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r["model"].as_str().unwrap().to_string())
            .collect();
        let run_model = manager.run_store.get_run(&run_id).and_then(|r| r.model);
        server.abort();
        (result, asked, run_model, primary, backup)
    }

    #[tokio::test]
    async fn a_session_that_may_switch_models_falls_back_as_before() {
        for flag in [None, Some(true)] {
            let (result, asked, run_model, _primary, backup) = run_session_case(flag).await;
            assert_eq!(result.unwrap().full_text, "ok");
            assert_eq!(asked, ["primary", "backup"]);
            assert_eq!(run_model.as_deref(), Some(backup.as_str()));
        }
    }

    #[tokio::test]
    async fn a_session_that_may_not_switch_fails_on_its_model_and_calls_no_other() {
        let (result, asked, run_model, primary, _backup) = run_session_case(Some(false)).await;
        let err = result.err().expect("the primary's failure is the run's");
        let said = err.to_string();
        assert!(
            said.starts_with(crate::provider::error::NO_FALLBACK_MARK),
            "{said}"
        );
        // Named as the picker names it (`ModelManager::failed_without_switching`): this row's wire model,
        // not its config id.
        assert!(
            said.contains("model 'primary' failed") && !said.contains(primary.as_str()),
            "names the model: {said}"
        );
        assert!(
            said.contains("provider error (5xx)") && said.contains("server error"),
            "{said}"
        );
        assert!(said.contains("no other model was tried"), "{said}");
        assert_eq!(asked, ["primary"], "no second model is called");
        assert_eq!(run_model.as_deref(), Some(primary.as_str()));
        // The refusal keeps its kind: still a 5xx to whatever reads it next.
        assert_eq!(
            crate::provider::error::kind_of(&err),
            crate::provider::error::ProviderErrorKind::Server5xx
        );
    }

    /// A guest's turn falls back only to a model the room shares.
    #[tokio::test]
    async fn a_guest_falls_back_only_to_a_shared_model() {
        let (result, asked, _run_model, _primary, _backup) =
            run_session_case_as(None, Some(true)).await;
        assert!(result.is_err(), "the primary's failure is the turn's");
        assert_eq!(asked, ["primary"], "the unshared backup is never called");
    }

    /// A guest's turn on a model the room does not share never starts.
    #[tokio::test]
    async fn a_guest_never_runs_a_model_the_room_does_not_share() {
        let (result, asked, _run_model, primary, _backup) =
            run_session_case_as(None, Some(false)).await;
        let said = result.err().expect("refused").to_string();
        assert!(said.contains(&format!("'{primary}'")), "{said}");
        assert!(said.contains("not shared in this room"), "{said}");
        assert!(asked.is_empty(), "no model is called: {asked:?}");
    }

    /// The model a fallback pins as the member's goes through the writer a
    /// picked model does (`session_members::set_model`): a member the session
    /// had not seated yet joins the table as the lead's guest, and the lead
    /// stays at it.
    #[tokio::test]
    async fn a_pinned_model_is_written_as_a_picked_one_is() {
        let root = tempfile::tempdir().unwrap();
        let config = crate::config::Config::default();
        let cfg = EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
        let models = Arc::new(ModelManager::new_with_credentials(
            vec![],
            &crate::credentials::Credentials::default(),
        ));
        let mut engine = AgentEngine::new(cfg, models, "gpt-6-luna".into(), AgentRole::Lead).unwrap();
        engine.agent_id = Some("yinyue".into());
        let (mut manager, _events) = AgentManager::new(
            config,
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        Arc::get_mut(&mut manager)
            .expect("a fresh manager")
            .global_sessions = crate::state_fs::SessionStore::leaked(root.path().join("sessions"));
        manager
            .global_sessions
            .add_session(&crate::state_fs::sessions::SessionMeta {
                id: "s-pin".into(),
                agents: vec![],
                ..Default::default()
            })
            .unwrap();
        engine.set_manager_context(manager.clone());
        engine.session_id = Some("s-pin".into());
        engine.pin_session_model("gpt-6.1-terra").await;
        let meta = manager.global_sessions.get_session_meta("s-pin").unwrap().unwrap();
        let seated: Vec<(&str, Option<&str>)> = meta
            .agents
            .iter()
            .map(|m| (m.id.as_str(), m.model.as_deref()))
            .collect();
        assert_eq!(seated, [("ling", None), ("yinyue", Some("gpt-6.1-terra"))]);
    }

    #[tokio::test]
    async fn a_model_this_machine_lacks_fails_named_when_switching_is_off() {
        let root = tempfile::tempdir().unwrap();
        let config = crate::config::Config::default();
        let cfg = EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
        let models = Arc::new(ModelManager::new_with_credentials(
            vec![],
            &crate::credentials::Credentials::default(),
        ));
        let mut engine =
            AgentEngine::new(cfg, models, "ghost-model".into(), AgentRole::Lead).unwrap();
        engine.agent_id = Some("ling".into());
        let (mut manager, _events) = AgentManager::new(
            config,
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        Arc::get_mut(&mut manager)
            .expect("a fresh manager")
            .global_sessions =
            crate::state_fs::SessionStore::leaked(root.path().join("sessions"));
        manager
            .global_sessions
            .add_session(&crate::state_fs::sessions::SessionMeta {
                id: "s-ghost".into(),
                model_fallback: Some(false),
                effort: None,
                ..Default::default()
            })
            .unwrap();
        engine.set_manager_context(manager);
        engine.session_id = Some("s-ghost".into());
        let err = engine
            .stream_with_fallback(&[ChatMessage::new("user", "hi")], None)
            .await
            .err()
            .expect("no such model, and no other to try");
        let said = err.to_string();
        assert!(
            said.starts_with(crate::provider::error::NO_FALLBACK_MARK),
            "{said}"
        );
        assert!(
            said.contains("'ghost-model'") && said.contains("not configured"),
            "{said}"
        );
    }
}
