use super::types::*;
use crate::message::ChatMessage;
use futures_util::StreamExt;

// ---------------------------------------------------------------------------
// Context window and compaction inside a run
// ---------------------------------------------------------------------------
//
// The session file stays the scrollback. A compaction writes one summary row
// into it; the next turn rebuilds its thread from that row. When to compact,
// what stays verbatim, where the summary goes and what the summarizer is
// asked are `engine::compaction`'s; see doc/session.md § Compaction.

impl AgentEngine {
    pub(crate) async fn refresh_context_window(&mut self) {
        self.context_window_tokens = self
            .model_manager
            .context_window(&self.model_id)
            .await
            .ok()
            .flatten();
        self.context_window_model = Some(self.model_id.clone());
    }

    /// The session's compaction settings (`session.yaml`, set by
    /// `POST /api/chat/compact_config`): the trigger fraction of the window
    /// and the hint the summary is written to. `None` keeps the default.
    pub fn set_compaction(&mut self, threshold: Option<f32>, focus: Option<String>) {
        self.compact_threshold = threshold;
        self.compact_focus = focus;
    }

    /// The trigger fraction asked for: the session's, else
    /// `agent.compact_threshold`. `None` is the default trigger, the window
    /// less a headroom (`compaction::trigger_tokens`).
    pub fn compact_threshold(&self) -> Option<f32> {
        self.compact_threshold
            .or(self.cfg.compact_threshold_default)
    }

    /// Note a compaction of this turn's thread made before the run (the
    /// day's, `chat::compact_rows`), so a turn that refills at once stops
    /// (`compaction::RefillWatch`).
    pub fn note_compaction(&mut self) {
        self.refills.compacted();
    }

    /// The session's summary hint, when it set one.
    pub fn compact_focus(&self) -> Option<&str> {
        self.compact_focus.as_deref()
    }

    /// The system prompt as last built, when one is cached.
    pub fn cached_system_prompt(&self) -> Option<&str> {
        self.cached_system_prompt.as_ref().map(|c| c.content.as_str())
    }

    /// The context size past which this run compacts: the session's or the
    /// global fraction of this model's window, else the window less a
    /// headroom (`compaction::trigger_tokens`, which the day's trigger asks
    /// too).
    pub(crate) fn context_soft_token_limit(&self) -> usize {
        super::compaction::trigger_tokens(self.context_window_tokens, self.compact_threshold())
    }

    pub(crate) fn context_soft_message_limit(&self) -> usize {
        // Message-count limit is a safety net, not the primary trigger,
        // which is the token count against `context_soft_token_limit`.
        self.context_window_tokens
            .map(|cw| (cw / 200).clamp(200, 800))
            .unwrap_or(200)
    }

    /// Token budget for the verbatim recent tail kept after a summary
    /// (`compaction::tail_budget`).
    pub(crate) fn context_tail_token_budget(&self) -> usize {
        super::compaction::tail_budget(self.context_window_tokens)
    }

    // Persistence + event helpers (writes to session files + emits UI events)

    /// A tool's result, saved: `failed` when the call did not succeed (an
    /// error, a cancel, a refusal) — the status a reload shows for it.
    pub async fn persist_observation(
        &self,
        tool: &str,
        rendered: &str,
        failed: bool,
        session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        self.persist_result(tool, rendered, failed, None, session_id).await
    }

    /// [`Self::persist_observation`] of a call that put `card` beside her
    /// words: kept on the same row, so a reload draws it as it was said.
    pub(crate) async fn persist_result(
        &self,
        tool: &str,
        rendered: &str,
        failed: bool,
        card: Option<super::tool_card::ToolCard>,
        session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        if self.tools.get_manager().is_some() {
            let aid = self
                .agent_id
                .clone()
                .unwrap_or_else(|| "unknown".to_string());
            // Subagents share the parent's `session_id`, so a raw write
            // would dump every subagent's tool observations into the
            // parent's messages.jsonl — those then leak back into the
            // chat on replay. The subagent's activity is already surfaced
            // through the SubagentSpawned / Activity / SubagentResult
            // event stream (rendered inside the subagent tree widget),
            // so skipping the persist here is non-lossy for the UI.
            if self.tools.builtins.delegation_depth() > 0 {
                return Ok(());
            }
            self.save_row(
                session_id,
                crate::state_fs::sessions::ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: aid.clone(),
                    from_id: "system".to_string(),
                    to_id: aid,
                    content: format!("Tool {}: {}", tool, rendered),
                    timestamp: crate::util::now_ts_secs(),
                    is_observation: true,
                    client_id: None,
                    failed,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                    card,
                },
            )
            .await;
        }
        Ok(())
    }

    /// Text the model wrote alongside its tool calls: shown live as a segment
    /// of the turn's bubble, and saved as its own row so a reload shows it
    /// too. Only a turn's final reply used to be saved, so a long tool-using
    /// turn — a game day is narration and AskUser in a loop — reloaded as an
    /// empty chat. No Message event: the live bubble already holds the text,
    /// and the UI's merge drops a saved row it can already see. Plan text
    /// travels by PlanUpdate instead; subagents never write the parent's log.
    pub(crate) async fn emit_text_segment(&self, text: String, session_id: Option<&str>) {
        if text.is_empty() || self.plan_mode || self.reply_held {
            return;
        }
        let agent_id = self
            .agent_id
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        self.emit(crate::engine::agent::AgentEvent::TextSegment {
            agent_id: agent_id.clone(),
            text: text.clone(),
            parent_id: self.parent_agent_id.clone(),
            run_id: None,
        })
        .await;
        self.emit(crate::engine::agent::AgentEvent::ContentBlockStart {
            agent_id: agent_id.clone(),
            block_id: uuid::Uuid::new_v4().to_string(),
            block_type: "text".to_string(),
            tool: None,
            args: Some(text.clone()),
            parent_id: self.parent_agent_id.clone(),
            run_id: self.run_id.clone(),
            parent_run_id: self.parent_run_id.clone(),
        })
        .await;
        if self.tools.builtins.delegation_depth() > 0 {
            return;
        }
        self.keep_answer_pictures(session_id, &text).await;
        self.save_row(
            session_id,
            crate::state_fs::sessions::ChatMsg {
                run_id: None,
                via: None,
                via_note: None,
                agent_id: agent_id.clone(),
                from_id: agent_id,
                to_id: self.outbound_target(),
                content: text,
                timestamp: crate::util::now_ts_secs(),
                is_observation: false,
                client_id: None,
                failed: false,
                images: Vec::new(),
                place: None,
                heard: false,
                side: None,
                offers: Vec::new(),
                card: None,
            },
        )
        .await;
    }

    pub async fn persist_assistant_message(
        &self,
        content: &str,
        session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        // A held reply (a turn the engine started) is the caller's to decide:
        // nothing of it is shown or kept here (`reply_held`).
        if self.reply_held {
            return Ok(());
        }
        if let Some(manager) = self.tools.get_manager() {
            let agent_id = self
                .agent_id
                .clone()
                .unwrap_or_else(|| "unknown".to_string());
            // A speaker label is metadata, never part of the words: a model
            // that saw `[Yinyue]: …` lines may echo the habit.
            let mut known = vec![agent_id.clone(), "user".to_string()];
            if let Ok(specs) = manager.list_agents(&self.cfg.ws_root).await {
                known.extend(specs.into_iter().map(|a| a.name));
            }
            let content = strip_speaker_tag(content, &known);
            let content = content.as_str();
            let target = self.outbound_target();
            // Emit to UI immediately, so structured messages are visible
            // even when no outer chat handler emits an explicit Outcome event.
            // The run stamps itself on (`emit`); a subagent's message also
            // names its parent, so the UI routes it into the SubagentPane
            // instead of the parent's main chat.
            let is_subagent = self.tools.builtins.delegation_depth() > 0;
            let parent_id = if is_subagent {
                self.parent_agent_id.clone()
            } else {
                None
            };
            self.emit(crate::engine::agent::AgentEvent::Message {
                from: agent_id.clone(),
                to: target.clone(),
                content: content.to_string(),
                run_id: None,
                parent_id,
            })
            .await;
            // Subagents inherit the parent's session_id. Persisting their
            // terminal message into the parent's messages.jsonl was making
            // contract status lines (e.g. the encoder's `ENCODED
            // encoded=0`) show up as their own chat bubbles on replay —
            // visible noise in the parent's transcript. The Message event
            // above already carries the text to the UI's subagent-tree
            // widget; SubagentResult also re-carries it as `outcome` for
            // event-ordering safety. So the on-disk persist is the only
            // step that needs to skip for delegated runs.
            let is_subagent = self.tools.builtins.delegation_depth() > 0;
            if !is_subagent {
                self.keep_answer_pictures(session_id, content).await;
                self.save_row(
                    session_id,
                    crate::state_fs::sessions::ChatMsg {
                        run_id: None,
                        via: None,
                        via_note: None,
                        agent_id: agent_id.clone(),
                        from_id: agent_id.clone(),
                        to_id: target,
                        content: content.to_string(),
                        timestamp: crate::util::now_ts_secs(),
                        is_observation: false,
                        client_id: None,
                        failed: false,
                        images: Vec::new(),
                        place: None,
                        heard: false,
                        side: None,
                        offers: Vec::new(),
                        card: None,
                    },
                )
                .await;

                // Nudge UI to refresh immediately.
                self.emit(crate::engine::agent::AgentEvent::StateUpdated)
                    .await;
            }
        }
        Ok(())
    }

    // Token estimation

    pub fn estimate_tokens_for_text(text: &str) -> usize {
        let chars = text.chars().count();
        if chars == 0 {
            0
        } else {
            chars.div_ceil(4)
        }
    }

    /// Shorten `text` to about `max_tokens`, keeping its start. Already-short
    /// text is returned unchanged.
    pub(crate) fn truncate_to_tokens(text: &str, max_tokens: usize) -> String {
        const NOTE: &str = "\n...[truncated to fit context]";
        if Self::estimate_tokens_for_text(text) <= max_tokens {
            return text.to_string();
        }
        let note_tokens = Self::estimate_tokens_for_text(NOTE).max(1);
        let body_tokens = max_tokens.saturating_sub(note_tokens).max(1);
        let mut out: String = text.chars().take(body_tokens.saturating_mul(4)).collect();
        out.push_str(NOTE);
        if out.chars().count() >= text.chars().count() {
            return NOTE.trim().to_string();
        }
        out
    }

    pub(crate) fn estimate_chars_for_messages(messages: &[ChatMessage]) -> usize {
        messages.iter().map(|m| m.content.chars().count()).sum()
    }

    pub fn estimate_tokens_for_messages(messages: &[ChatMessage]) -> usize {
        messages
            .iter()
            .map(|m| Self::estimate_tokens_for_text(&m.content))
            .sum()
    }

    // Message tracking

    /// Push a message to the messages vec, keeping `accumulated_token_estimate`
    /// in sync so the compaction trigger needn't re-scan every iteration.
    pub(crate) fn push_tracked_message(
        &mut self,
        messages: &mut Vec<ChatMessage>,
        msg: ChatMessage,
    ) {
        self.accumulated_token_estimate += Self::estimate_tokens_for_text(&msg.content);
        messages.push(msg);
    }

    // Context records

    pub(crate) fn push_context_record(
        &mut self,
        context_type: ContextType,
        name: Option<String>,
        from: Option<String>,
        to: Option<String>,
        content: String,
        meta: serde_json::Value,
    ) {
        let rec = ContextRecord {
            id: self.next_context_id,
            ts: crate::util::now_ts_secs(),
            context_type,
            name,
            from,
            to,
            content,
            meta,
        };
        self.next_context_id = self.next_context_id.saturating_add(1);
        self.context_records.push(rec);
    }

    pub(crate) fn upsert_context_record_by_type_name(
        &mut self,
        context_type: ContextType,
        name: &str,
        from: Option<String>,
        to: Option<String>,
        content: String,
        meta: serde_json::Value,
    ) {
        self.context_records.retain(|existing| {
            if existing.context_type != context_type {
                return true;
            }
            if let Some(existing_name) = &existing.name {
                !existing_name.eq_ignore_ascii_case(name)
            } else {
                true
            }
        });
        self.push_context_record(
            context_type,
            Some(name.to_string()),
            from,
            to,
            content,
            meta,
        );
    }

    // Observations

    pub(crate) fn observation_text(
        &self,
        observation_type: &str,
        name: &str,
        content: &str,
    ) -> String {
        self.prompt_store.render_or_fallback(
            crate::prompts::keys::OBSERVATION_WRAPPER,
            &[
                ("type", observation_type),
                ("name", name),
                ("content", content),
            ],
        )
    }

    pub(crate) fn observation_for_model(&self, obs: &ObservationRecord) -> String {
        self.observation_text(&obs.observation_type, &obs.name, &obs.content)
    }

    pub(crate) fn upsert_observation(
        &mut self,
        observation_type: &str,
        name: &str,
        content: String,
    ) {
        let context_type = if observation_type.eq_ignore_ascii_case("tool") {
            ContextType::ToolResult
        } else if observation_type.eq_ignore_ascii_case("error") {
            ContextType::Error
        } else if observation_type.eq_ignore_ascii_case("status") {
            ContextType::Status
        } else if observation_type.eq_ignore_ascii_case("summary") {
            ContextType::Summary
        } else {
            ContextType::Observation
        };
        self.upsert_context_record_by_type_name(
            context_type,
            name,
            Some("system".to_string()),
            self.agent_id.clone(),
            content.clone(),
            serde_json::json!({ "observation_type": observation_type }),
        );
        self.observations.retain(|existing| {
            !(existing
                .observation_type
                .eq_ignore_ascii_case(observation_type)
                && existing.name.eq_ignore_ascii_case(name))
        });
        self.observations.push(ObservationRecord {
            observation_type: observation_type.to_string(),
            name: name.to_string(),
            content,
        });
    }

    // Context usage event

    pub(crate) async fn emit_context_usage_event(
        &self,
        stage: &str,
        messages: &[ChatMessage],
        summary_count: usize,
    ) {
        let token_limit = self.context_window_tokens.or({
            // Fallback: not cached yet (shouldn't happen after loop start).
            None
        });
        let (actual_prompt, actual_completion) = match (&self.last_token_usage, stage) {
            (Some(u), stage) if stage != "fallback" => (u.prompt_tokens, u.completion_tokens),
            _ => (None, None),
        };
        self.emit(crate::engine::agent::AgentEvent::ContextUsage {
            agent_id: self
                .agent_id
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            stage: stage.to_string(),
            message_count: messages.len(),
            char_count: Self::estimate_chars_for_messages(messages),
            estimated_tokens: Self::estimate_tokens_for_messages(messages),
            token_limit,
            actual_prompt_tokens: actual_prompt,
            actual_completion_tokens: actual_completion,
            compressed: summary_count > 0,
            summary_count,
            run_id: None,
        })
        .await;
    }

    // Compaction inside a run (doc/session.md § Compaction)
    //
    // Two tiers, aligned with Claude Code:
    //   Tier 1 — evict stale tool_result bodies in place (cheap, no model call)
    //   Tier 2 — one structured-summary pass over the middle of the transcript
    // No per-message importance, no tool-pair reconciliation, no multi-pass
    // loop. A pass runs when the context passes the trigger (`Pass::Due`) or
    // after the provider refused the request as too long (`Pass::Overflow`).

    const TOOL_EVICTED_PLACEHOLDER: &'static str =
        "[tool output evicted to free context — re-run the tool if its result is needed]";

    /// Number of leading messages that are never compacted: 1 if a system
    /// prompt sits at index 0 (the auto path, `[system] + chat_history`),
    /// else 0 (the `/compact` path passes raw `chat_history`).
    fn head_len(messages: &[ChatMessage]) -> usize {
        match messages.first() {
            Some(m) if m.role == "system" => 1,
            _ => 0,
        }
    }

    /// Tier 1: replace the body of older `tool` (tool_result) messages with a
    /// short placeholder. Only `content` changes — message structure and
    /// tool_use↔tool_result pairing are untouched, so this is always safe.
    /// The protected head and everything from `protect_from` onward (the
    /// verbatim recent tail) are left intact. Returns tokens reclaimed.
    fn evict_old_tool_results(
        messages: &mut [ChatMessage],
        head: usize,
        protect_from: usize,
    ) -> usize {
        let placeholder_tokens = Self::estimate_tokens_for_text(Self::TOOL_EVICTED_PLACEHOLDER);
        let upper = protect_from.min(messages.len());
        let mut reclaimed = 0usize;
        for msg in messages.iter_mut().take(upper).skip(head) {
            if msg.role != "tool" || msg.content == Self::TOOL_EVICTED_PLACEHOLDER {
                continue;
            }
            let before = Self::estimate_tokens_for_text(&msg.content);
            if before <= placeholder_tokens {
                continue;
            }
            reclaimed += before - placeholder_tokens;
            msg.content = Self::TOOL_EVICTED_PLACEHOLDER.to_string();
        }
        reclaimed
    }

    /// Index where the verbatim recent tail begins. Walk back from the end
    /// accumulating token estimates until `tail_budget` is exceeded, never
    /// crossing the protected head. Then:
    ///  - pull the boundary back to the last assistant message so the
    ///    freshest exchange (the result the model just asked for) is always
    ///    kept verbatim, even if it alone exceeds `tail_budget`; otherwise a
    ///    single huge tool result would be evicted before the model sees it;
    ///  - advance past any leading `tool` messages so the tail never starts
    ///    with an orphaned tool_result whose tool_use was summarized away —
    ///    this is why no separate tool-pair reconciliation is needed.
    fn tail_start_index(messages: &[ChatMessage], head: usize, tail_budget: usize) -> usize {
        let mut acc = 0usize;
        let mut i = messages.len();
        while i > head {
            let t = Self::estimate_tokens_for_text(&messages[i - 1].content);
            if acc + t > tail_budget {
                break;
            }
            acc += t;
            i -= 1;
        }
        let mut start = i.max(head);
        if let Some(la) = messages.iter().rposition(|m| m.role == "assistant") {
            start = start.min(la).max(head);
        }
        while start < messages.len() && messages[start].role == "tool" {
            start += 1;
        }
        start
    }

    /// Auto-compaction, run once per loop iteration. Token-driven trigger
    /// (see `context_soft_token_limit`). Tier 1 first (cheap, in place); only
    /// if still over budget does Tier 2 (one structured summary) run. Returns
    /// the number of summaries produced (0 or 1); an error when the turn's
    /// context refills right after each compaction (`RefillWatch`).
    pub(crate) async fn maybe_compact_model_messages(
        &mut self,
        messages: &mut Vec<ChatMessage>,
        stage: &str,
    ) -> anyhow::Result<usize> {
        let soft_token_limit = self.context_soft_token_limit();
        let soft_message_limit = self.context_soft_message_limit();

        // Always re-measure. The incremental `accumulated_token_estimate`
        // misses every raw `messages.push` site (native tool results among
        // them) — a stale low estimate blinds this trigger while the actual
        // request grows past the provider's window. Observed: a ~400 KB
        // memory list result never entered the accumulator; requests
        // reached ~670 KB with the check stuck under the 64k threshold and
        // the provider killed the run. One pass over message strings per
        // loop iteration is negligible next to the model call.
        let token_est = Self::estimate_tokens_for_messages(messages);
        self.accumulated_token_estimate = token_est;

        if token_est <= soft_token_limit && messages.len() <= soft_message_limit {
            return Ok(0);
        }

        tracing::info!(
            "[compact] stage={stage} triggered: tokens={token_est}/{soft_token_limit} \
             msgs={}/{soft_message_limit}",
            messages.len(),
        );
        let (summaries, _) = self
            .compact_model_messages(messages, stage, Pass::Due)
            .await?;
        Ok(summaries)
    }

    /// The provider refused the request as bigger than the model's window:
    /// the estimate ran low (it counts characters / 4). Compact now —
    /// whatever the trigger says, and even while a plan runs, since the
    /// request cannot go out as it is — and shorten tool results to half the
    /// trigger. True when the request got smaller, so it is worth sending
    /// once more.
    pub(crate) async fn make_room_after_overflow(
        &mut self,
        messages: &mut Vec<ChatMessage>,
    ) -> anyhow::Result<bool> {
        tracing::info!(
            "[compact] the provider refused ~{} tokens as too long — compacting",
            Self::estimate_tokens_for_messages(messages)
        );
        let (_, changed) = self
            .compact_model_messages(messages, "overflow", Pass::Overflow)
            .await?;
        Ok(changed)
    }

    /// One compaction pass over the run's messages, written into the
    /// session file when it summarized. Returns the summaries made (0 or 1)
    /// and whether `messages` changed.
    async fn compact_model_messages(
        &mut self,
        messages: &mut Vec<ChatMessage>,
        stage: &str,
        pass: Pass,
    ) -> anyhow::Result<(usize, bool)> {
        let soft_token_limit = self.context_soft_token_limit();
        let soft_message_limit = self.context_soft_message_limit();
        let live_limit = match pass {
            Pass::Due => soft_token_limit,
            Pass::Overflow => soft_token_limit / 2,
        };
        let over = |t: usize, n: usize| t > soft_token_limit || n > soft_message_limit;
        let mut changed = false;

        // Tier 1: evict stale tool_result bodies before the verbatim tail.
        let head = Self::head_len(messages);
        let tail_start = Self::tail_start_index(messages, head, self.context_tail_token_budget());
        let reclaimed = Self::evict_old_tool_results(messages, head, tail_start);
        let mut token_est = Self::estimate_tokens_for_messages(messages);
        if reclaimed > 0 {
            changed = true;
            tracing::info!("[compact] tier1 reclaimed ~{reclaimed} tokens, now {token_est}");
        }

        // Tier 2: one structured-summary pass when still over budget, or
        // always after a refusal. The summary is written into the session,
        // so the next turn starts there instead of reloading the span this
        // pass just dropped.
        let mut summary = None;
        let summarize = match pass {
            Pass::Due => over(token_est, messages.len()),
            Pass::Overflow => true,
        };
        if summarize {
            if !self.refills.may_compact() {
                return Err(self.refilling_error());
            }
            let focus = self.compact_focus.clone();
            if let Some(text) = self.compact_once(messages, stage, focus).await {
                self.refills.compacted();
                summary = Some(text);
                changed = true;
                token_est = Self::estimate_tokens_for_messages(messages);
                tracing::info!(
                    "[compact] tier2 summarized; now tokens={token_est} msgs={}",
                    messages.len(),
                );
            }
        }

        // A kept tool result can be larger than the window by itself. Shorten
        // those until the request fits; the same cut is applied to the file
        // tail below so a reload does not bring the full body back.
        if Self::shrink_tool_messages(messages, live_limit) {
            changed = true;
            token_est = Self::estimate_tokens_for_messages(messages);
            tracing::info!("[compact] tail truncated; now tokens={token_est}");
        }

        // The summary goes into the file. This turn keeps sending
        // `messages`; the next turn rebuilds from the summary, which also
        // picks up tool rows written after this cut. Copying `messages`
        // into `chat_history` here would drop those rows — the next sync
        // treats this side's own rows as held already.
        let summaries = usize::from(summary.is_some());
        if summary.is_some() {
            let system = messages
                .first()
                .filter(|m| m.role == "system")
                .map(|m| Self::estimate_tokens_for_text(&m.content))
                .unwrap_or(0);
            let live_budget = live_limit.saturating_sub(system).max(1);
            if self.commit_compacted_thread(summary, live_budget) {
                self.reload_thread = true;
            }
        }

        self.accumulated_token_estimate = token_est;
        Ok((summaries, changed))
    }

    /// The error a turn ends on when its context refills right after each
    /// compaction (`compaction::RefillWatch`); the watch starts again, so
    /// the next run of this engine may compact.
    fn refilling_error(&mut self) -> anyhow::Error {
        use crate::provider::error::{ProviderError, ProviderErrorKind};
        tracing::warn!(
            "[compact] {} compactions in a row refilled at once — stopping the turn",
            super::compaction::MAX_REFILLS_IN_A_ROW
        );
        self.refills = Default::default();
        let err = ProviderError::new(
            ProviderErrorKind::ContextTooLong,
            super::compaction::REFILLING_WORDS.to_string(),
        )
        .into();
        self.note_cannot_run(&err);
        err
    }

    /// Write this pass into the session file: the summary row where the
    /// verbatim tail begins, then shorten tool rows that are still in the
    /// live tail and larger than the budget. Rows before the summary stay
    /// for scrollback. A subagent shares its parent's file and does not
    /// write it.
    fn commit_compacted_thread(&self, summary: Option<String>, live_budget: usize) -> bool {
        if self.tools.builtins.delegation_depth() > 0 {
            return false;
        }
        let Some(sid) = self.session_id.clone() else {
            return false;
        };
        let Some(manager) = self.tools.get_manager() else {
            return false;
        };
        let agent = self.agent_id.clone().unwrap_or_else(|| "ling".to_string());
        let tail_budget = self.context_tail_token_budget();
        let before = manager.global_sessions.rewrite_count(&sid);
        if let Err(e) = manager.global_sessions.edit_chat_history(&sid, |rows| {
            super::compaction::commit_compaction(
                rows,
                summary.clone(),
                &agent,
                tail_budget,
                live_budget,
            )
        }) {
            tracing::warn!("[compact] could not write the summary into {sid}: {e}");
            return false;
        }
        manager.global_sessions.rewrite_count(&sid) != before
    }

    /// Shorten the largest tool result, repeatedly, until `messages` fits
    /// in `limit` or no tool result can shrink further. Returns whether
    /// any body changed.
    fn shrink_tool_messages(messages: &mut [ChatMessage], limit: usize) -> bool {
        let floor = Self::estimate_tokens_for_text(Self::TOOL_EVICTED_PLACEHOLDER).max(8);
        let mut changed = false;
        loop {
            let total = Self::estimate_tokens_for_messages(messages);
            if total <= limit {
                break;
            }
            let Some((idx, this)) = messages
                .iter()
                .enumerate()
                .filter(|(_, m)| m.role == "tool")
                .map(|(i, m)| (i, Self::estimate_tokens_for_text(&m.content)))
                .filter(|(_, t)| *t > floor)
                .max_by_key(|(_, t)| *t)
            else {
                break;
            };
            let keep = this.saturating_sub(total - limit).max(floor);
            let next = Self::truncate_to_tokens(&messages[idx].content, keep);
            if next == messages[idx].content {
                break;
            }
            messages[idx].content = next;
            changed = true;
        }
        changed
    }

    /// Tier 2 core: replace everything between the system prompt and the
    /// verbatim recent tail with one structured summary. `focus` (the
    /// per-session, persisted `compact_focus` for the auto path, or the
    /// caller's override for `/compact`) is fed to the summary prompt.
    /// Returns the summary text, or None when there is nothing to summarize
    /// or the model summary failed — in which case the caller keeps the
    /// uncompacted messages rather than silently degrading.
    async fn compact_once(
        &mut self,
        messages: &mut Vec<ChatMessage>,
        stage: &str,
        focus: Option<String>,
    ) -> Option<String> {
        // Keep the protected head (system prompt on the auto path; nothing on
        // the `/compact` path, which passes raw chat_history).
        let head = Self::head_len(messages);
        let tail_start = Self::tail_start_index(messages, head, self.context_tail_token_budget());
        if tail_start <= head {
            return None;
        }

        let dropped: Vec<&ChatMessage> = messages[head..tail_start].iter().collect();
        let dropped_messages = dropped.len();
        let dropped_chars: usize = dropped.iter().map(|m| m.content.chars().count()).sum();
        let dropped_tokens: usize = dropped
            .iter()
            .map(|m| Self::estimate_tokens_for_text(&m.content))
            .sum();

        let summary = self.summarize_span(&dropped, focus.as_deref()).await?;

        messages.drain(head..tail_start);
        messages.insert(head, ChatMessage::new("user", summary.clone()));

        self.push_context_record(
            ContextType::Summary,
            Some(format!("{}_summary", stage)),
            Some("system".to_string()),
            self.agent_id.clone(),
            summary.clone(),
            serde_json::json!({
                "stage": stage,
                "dropped_messages": dropped_messages,
                "dropped_chars": dropped_chars,
                "dropped_estimated_tokens": dropped_tokens,
            }),
        );
        Some(summary)
    }

    /// Summarize a span of messages with the one summary prompt
    /// (`compaction::summary_prompt`), the standing
    /// `agent.compact_instructions` and `focus` added. Returns None if the
    /// model call fails or yields nothing — the caller then leaves the
    /// transcript uncompacted rather than silently degrading.
    async fn summarize_span(
        &mut self,
        dropped: &[&ChatMessage],
        focus: Option<&str>,
    ) -> Option<String> {
        if dropped.is_empty() {
            return None;
        }
        // Kept world blocks are readings as of a past moment: dropped with
        // the span, never repeated by the summary. This run's own replies
        // are under its member's name, as the day's transcript has them
        // (`chat::compact_rows::transcript`).
        let me = self.agent_id.as_deref().unwrap_or("ling");
        let transcript = dropped
            .iter()
            .filter(|m| !crate::engine::prompt::world::is_world_note(m))
            .map(|m| {
                let earlier = super::compaction::is_summary_text(&m.content);
                let who = match m.role.as_str() {
                    _ if earlier => super::compaction::EARLIER_SUMMARY,
                    "assistant" => me,
                    "tool" => "tool result",
                    role => role,
                };
                super::compaction::transcript_line(who, &m.content)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = super::compaction::summary_prompt(
            dropped.len(),
            &transcript,
            self.cfg.compact_instructions.as_deref(),
            focus,
        );

        let mut spent = crate::engine::spend::CallSpend::default();
        let summary = summarize_text(
            &self.model_manager,
            &self.model_id,
            (self.agent_effort_ask(), self.app_product()),
            prompt,
            &mut spent,
        )
        .await;
        // The summary is billed whether or not it came out usable.
        let model_id = self.model_id.clone();
        self.note_call(&model_id, &spent);
        let result = summary?;
        Some(super::compaction::summary_row_text(dropped.len(), &result))
    }
}

/// Why a run compacts: its context passed the trigger, or the provider
/// refused the request as too long for the model's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    Due,
    Overflow,
}

/// One summary of `prompt` by `model_id`; what the provider counted goes into
/// `spent`, kept even when the summary fails. `None` when the
/// model call fails or yields nothing — the caller then keeps the transcript
/// as it was rather than degrading it silently. The prompt is
/// `compaction::summary_prompt`'s, the only maker of a [`SummaryPrompt`].
///
/// [`SummaryPrompt`]: super::compaction::SummaryPrompt
pub async fn summarize_text(
    models: &crate::provider::models::ModelManager,
    model_id: &str,
    (effort, app): (crate::provider::models::EffortAsk<'_>, Option<&str>),
    prompt: super::compaction::SummaryPrompt,
    spent: &mut crate::engine::spend::CallSpend,
) -> Option<String> {
    let summarize_msgs = prompt.into_messages();
    let mut stream = match models
        .chat_text_stream(model_id, &summarize_msgs, effort, app)
        .await
    {
        Ok(stream) => stream,
        Err(e) => {
            tracing::warn!("[compact] summary model call failed, skipping compaction: {e}");
            return None;
        }
    };
    spent.opened();
    let mut result = String::new();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(crate::provider::models::StreamChunk::Token(t)) => result.push_str(&t),
            Ok(crate::provider::models::StreamChunk::Usage(u)) => spent.report(u),
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("[compact] summary stream error, skipping compaction: {e}");
                return None;
            }
        }
    }
    let result = result.trim();
    if result.is_empty() {
        tracing::warn!("[compact] summary model returned empty, skipping compaction");
        return None;
    }
    Some(result.to_string())
}

impl AgentEngine {
    /// The reply its caller reads (`last_assistant_text`): the newest. In a
    /// run that keeps its words over a silence (a look beside a live talk:
    /// `RunSetup::keeps_words_over_a_silence`), a SILENT after words keeps
    /// the words — told more at a next step, it had nothing to add. Every
    /// other run's caller reads its newest reply, SILENT or not.
    pub(crate) fn keep_last_reply(&mut self, raw: &str) {
        let said = self.last_assistant_text.as_deref().is_some_and(|t| !is_silence(t));
        if self.words_over_silence && said && is_silence(raw) {
            return;
        }
        self.last_assistant_text = Some(raw.to_string());
    }
}

/// The whole reply is the silence marker (`SILENT`, any case, bare
/// punctuation around it allowed).
pub(crate) fn is_silence(reply: &str) -> bool {
    reply
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || c == '\u{2026}')
        .eq_ignore_ascii_case("silent")
}

#[cfg(test)]
mod window_tests {
    use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
    use crate::provider::models::ModelManager;
    use std::sync::Arc;

    fn model(id: &str, window: usize) -> crate::config::ModelConfig {
        crate::config::ModelConfig {
            id: id.into(),
            provider: "openai".into(),
            url: "http://localhost:1".into(),
            model: id.into(),
            api_key: None,
            keep_alive: None,
            context_window: Some(window),
            tags: vec![],
            supports_tools: Some(true),
            auth_mode: None,
            reasoning_effort: None,
            max_output_tokens: None,
            provided_by: None,
            is_builtin: false,
        }
    }

    #[tokio::test]
    async fn refresh_tracks_model_switches_and_clears_unknown_windows() {
        let root = tempfile::tempdir().unwrap();
        let cfg = EngineConfig::from_app_config(
            &crate::config::Config::default(),
            root.path().into(),
            InterfaceMode::Web,
        );
        let models = Arc::new(ModelManager::new_with_credentials(
            vec![model("large", 128_000), model("small", 32_000)],
            &crate::credentials::Credentials::default(),
        ));
        let mut engine = AgentEngine::new(cfg, models, "large".into(), AgentRole::Lead).unwrap();
        for (id, limit) in [("large", 128_000), ("small", 32_000), ("large", 128_000)] {
            engine.model_id = id.into();
            engine.refresh_context_window().await;
            assert_eq!(engine.context_window_model.as_deref(), Some(id));
            assert_eq!(engine.context_window_tokens, Some(limit));
            assert_eq!(
                engine.context_soft_token_limit(),
                crate::engine::compaction::trigger_tokens(Some(limit), None),
                "a run compacts where the day does, on its own window"
            );
        }
        engine.model_id = "missing".into();
        engine.refresh_context_window().await;
        assert_eq!(engine.context_window_tokens, None);
        assert_eq!(engine.context_window_model.as_deref(), Some("missing"));
    }

    /// A SILENT after words keeps the words only in a run that asks so (a
    /// look); any other run's caller reads its newest reply.
    #[test]
    fn only_a_look_keeps_its_words_over_a_silence() {
        let root = tempfile::tempdir().unwrap();
        let cfg = EngineConfig::from_app_config(&crate::config::Config::default(), root.path().into(), InterfaceMode::Web);
        let models = Arc::new(ModelManager::new_with_credentials(vec![model("m", 32_000)], &crate::credentials::Credentials::default()));
        let mut engine = AgentEngine::new(cfg, models, "m".into(), AgentRole::Lead).unwrap();
        for (keeps, after) in [(false, "SILENT"), (true, "Found it.")] {
            engine.begin_turn(Default::default());
            engine.begin_run(crate::engine::turn_place::RunSetup::task("t").keeps_words_over_a_silence(keeps));
            engine.keep_last_reply("Found it.");
            engine.keep_last_reply("SILENT");
            assert_eq!(engine.last_assistant_text.as_deref(), Some(after), "keeps: {keeps}");
            engine.end_run();
        }
    }
}

#[cfg(test)]
mod silence_tests {
    use super::is_silence;

    #[test]
    fn only_the_bare_marker_is_silence() {
        assert!(is_silence("SILENT"));
        assert!(is_silence(" silent.\n"));
        assert!(!is_silence("The hall falls silent."));
        assert!(!is_silence(""));
    }
}

/// `text` without a leading `[Name]:` / `[Name]` speaker tag, when `Name`
/// (any case) is one of `known` agent ids. Labels are metadata for the
/// model's context, never part of a reply; a line that merely opens with a
/// bracket ("[scene] …", a markdown link) is left alone.
pub(crate) fn strip_speaker_tag(text: &str, known: &[String]) -> String {
    let t = text.trim_start();
    let Some(rest) = t.strip_prefix('[') else {
        return text.to_string();
    };
    let Some((name, after)) = rest.split_once(']') else {
        return text.to_string();
    };
    if !known.iter().any(|k| k.eq_ignore_ascii_case(name.trim())) {
        return text.to_string();
    }
    let after = after.strip_prefix(':').unwrap_or(after);
    // `[Ling](url)` is a link, not a tag.
    if after.starts_with('(') {
        return text.to_string();
    }
    after.trim_start().to_string()
}

impl AgentEngine {
    /// The pictures an answer shows, kept with the session before its row
    /// lands (`answer_refs::cache`), so the state the row's StateUpdated
    /// brings already draws them.
    async fn keep_answer_pictures(&self, session_id: Option<&str>, text: &str) {
        let (Some(manager), Some(sid)) = (self.tools.get_manager(), session_id) else {
            return;
        };
        crate::engine::answer_refs::cache::show(&manager.global_sessions, sid, text).await;
    }
}

#[cfg(test)]
mod speaker_tag_tests {
    use super::strip_speaker_tag;

    fn known() -> Vec<String> {
        vec!["ling".into(), "yinyue".into(), "user".into()]
    }

    #[test]
    fn a_leading_speaker_tag_is_dropped_from_a_reply() {
        assert_eq!(strip_speaker_tag("[Ling]: 3 songs.", &known()), "3 songs.");
        assert_eq!(strip_speaker_tag("[Ling] 3 songs.", &known()), "3 songs.");
        assert_eq!(strip_speaker_tag("[yinyue]:hi", &known()), "hi");
    }

    #[test]
    fn other_brackets_stay() {
        assert_eq!(strip_speaker_tag("[scene] dusk", &known()), "[scene] dusk");
        assert_eq!(
            strip_speaker_tag("[Ling](http://x) hi", &known()),
            "[Ling](http://x) hi"
        );
        assert_eq!(strip_speaker_tag("hi [Ling]: x", &known()), "hi [Ling]: x");
    }
}
