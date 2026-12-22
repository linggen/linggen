//! A light turn: one line from the agent, or SILENT — no tools, no loop.
//!
//! Some kickoffs want a single line and nothing else (the one exchange after
//! the companion speaks in an app's chat). A full turn sends the whole
//! system prompt, the skill's body and every tool schema for it; this sends
//! the agent's soul, a short place, the chat's recent tail and the ask —
//! one model call through the engine's own routing and fallback. A line is
//! kept like any reply of the agent's; SILENT keeps nothing.

use crate::engine::AgentEngine;
use crate::message::ChatMessage;

/// How much of each tail message the light turn reads.
pub(crate) const TAIL_CHARS: usize = 280;

/// The messages a light turn sends: its persona, the tail's spoken lines,
/// then the ask.
pub(crate) fn light_messages(
    persona: String,
    tail: Vec<ChatMessage>,
    ask: &str,
) -> Vec<ChatMessage> {
    let mut msgs = Vec::with_capacity(tail.len() + 2);
    msgs.push(ChatMessage::new("system", persona));
    // Recall and compaction notes are memory, not the chat's words.
    msgs.extend(
        tail.into_iter()
            .filter(|m| m.role != "system")
            .map(|mut m| {
                m.content = cut(&m.content, TAIL_CHARS);
                m
            }),
    );
    msgs.push(ChatMessage::new("user", ask.to_string()));
    msgs
}

/// The line a reply leaves, if any: trimmed, `None` for silence or nothing.
pub(crate) fn kept_line(reply: &str) -> Option<String> {
    let line = reply.trim();
    (!line.is_empty() && !crate::engine::context::is_silence(line)).then(|| line.to_string())
}

/// The reply's words. No tool is offered here, yet a model whose tail holds
/// an unfinished job may write a call out as text: from there on it is not
/// words, and never shown or said.
fn words_of(reply: &str) -> &str {
    let call = ["<tool_call>", "<function="].iter().filter_map(|mark| reply.find(mark)).min();
    reply[..call.unwrap_or(reply.len())].trim()
}

fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

impl AgentEngine {
    /// One light turn in `session_id`: the agent answers `ask` after `tail`
    /// in one line, or is silent. The line is kept and shown as the agent's
    /// reply; silence leaves nothing. No tool schemas are sent, and the
    /// engine's cached thread is left as it is. A failed model call is the
    /// `Err`, so the caller can tell its session why (a spent allowance).
    pub async fn light_reply(
        &mut self,
        tail: Vec<ChatMessage>,
        ask: &str,
        session_id: &str,
    ) -> anyhow::Result<Option<String>> {
        let line = self.light_text(tail, ask, session_id).await?;
        let Some(line) = line.as_deref().and_then(kept_line) else {
            return Ok(None);
        };
        let _ = self
            .persist_assistant_message(&line, Some(session_id))
            .await;
        Ok(Some(line))
    }

    /// The model's whole reply to the ask, trimmed — `None` when it wrote
    /// nothing — kept nowhere and read for nothing: the caller decides what
    /// of it is said (`resident::spoken`).
    pub async fn light_text(
        &mut self,
        tail: Vec<ChatMessage>,
        ask: &str,
        session_id: &str,
    ) -> anyhow::Result<Option<String>> {
        self.session_id = Some(session_id.to_string());
        let msgs = light_messages(self.light_system_prompt(), tail, ask);
        // No run of its own: a stale one would read as stopped, and nothing
        // streams to a forwarder — a SILENT must never flash in the chat.
        self.set_run_id(None);
        self.thinking_tx = None;
        let effort = self.forced_effort.replace("low");
        let result = self.stream_with_fallback(&msgs, None).await;
        self.forced_effort = effort;
        let reply = match result {
            Ok(r) => r.full_text,
            Err(e) => {
                tracing::warn!("light turn in {session_id} failed: {e:#}");
                return Err(e);
            }
        };
        let reply = words_of(&reply);
        Ok((!reply.is_empty()).then(|| reply.to_string()))
    }
}

#[cfg(test)]
mod tests;
