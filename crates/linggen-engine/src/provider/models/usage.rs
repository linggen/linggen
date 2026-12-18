//! Token accounting and the chunks a streaming chat call yields.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Token usage tracking from API responses
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
    pub total_tokens: Option<usize>,
    /// Prompt tokens the provider served from its cache — a part of
    /// `prompt_tokens`, not an addition to it.
    #[serde(default)]
    pub cached_tokens: Option<usize>,
    /// Prompt tokens the provider wrote to its cache on this call — also a
    /// part of `prompt_tokens`. Only a provider that bills the write reports
    /// it (Anthropic's `cache_creation_input_tokens`).
    #[serde(default)]
    pub cache_write_tokens: Option<usize>,
    /// `cached_tokens` is absent because the provider did not say, not
    /// because the cache read was zero. Ollama before 0.33.3 omits
    /// `prompt_eval_cached_count`; a zero there is a real zero.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cache_unknown: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl TokenUsage {
    /// A later report fills what an earlier one left out: Anthropic sends
    /// the prompt at `message_start` and the output at `message_delta`.
    pub fn merged(self, later: TokenUsage) -> TokenUsage {
        let prompt_tokens = later.prompt_tokens.or(self.prompt_tokens);
        let completion_tokens = later.completion_tokens.or(self.completion_tokens);
        let cached_tokens = later.cached_tokens.or(self.cached_tokens);
        TokenUsage {
            prompt_tokens,
            completion_tokens,
            total_tokens: later
                .total_tokens
                .or(self.total_tokens)
                .or(prompt_tokens.zip(completion_tokens).map(|(p, c)| p + c)),
            cached_tokens,
            cache_write_tokens: later.cache_write_tokens.or(self.cache_write_tokens),
            // A number is what the provider said. None stays "unknown"
            // only when a report in this call said it did not know.
            cache_unknown: cached_tokens.is_none() && (self.cache_unknown || later.cache_unknown),
        }
    }

    /// What the Linggen Cloud meter counts for the call: [`Tokens::metered`]
    /// of a report with its prompt and its output, else the report's
    /// `total_tokens`. The test
    /// `the_cloud_meter_counts_what_the_ledger_holds_bar_the_cache_read`
    /// pins its numbers.
    pub fn metered(&self) -> u64 {
        match (self.prompt_tokens, self.completion_tokens) {
            (Some(_), Some(_)) => Tokens::of(self).map_or(0, |t| t.metered()),
            _ => self.total_tokens.unwrap_or(0) as u64,
        }
    }
}

/// What model calls used, in the four kinds a provider bills apart. `input`
/// is the prompt not served from the provider's cache and not written to it;
/// the prompt is `input + cache_read + cache_write`. [`Tokens::of`] is the
/// one reading of a provider's report: the ledger, a run's `RunUsage` and
/// the cloud meter all take their counts from it (locked by
/// `server/model_locks.rs`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    /// What one call used, or `None` when its provider reported no usage.
    pub fn of(u: &TokenUsage) -> Option<Tokens> {
        if u.prompt_tokens.is_none() && u.completion_tokens.is_none() {
            return None;
        }
        let prompt = u.prompt_tokens.unwrap_or(0) as u64;
        let read = u.cached_tokens.unwrap_or(0) as u64;
        let write = u.cache_write_tokens.unwrap_or(0) as u64;
        Some(Tokens {
            input: prompt.saturating_sub(read + write),
            output: u.completion_tokens.unwrap_or(0) as u64,
            cache_read: read,
            cache_write: write,
        })
    }

    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    /// What a pace counts: everything but the cache read — what the player
    /// did, not the cached world. A cache write is counted like fresh input.
    pub fn metered(&self) -> u64 {
        self.input + self.cache_write + self.output
    }

    pub fn add(&mut self, other: &Tokens) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    pub fn minus(&self, other: &Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(other.input),
            output: self.output.saturating_sub(other.output),
            cache_read: self.cache_read.saturating_sub(other.cache_read),
            cache_write: self.cache_write.saturating_sub(other.cache_write),
        }
    }

    pub fn is_zero(&self) -> bool {
        *self == Tokens::default()
    }
}

/// What a model used in a session, summed over its calls of one kind — the
/// session ledger's record (`state_fs::session_usage`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTally {
    pub calls: u64,
    /// Calls whose provider reported no usage — the sums miss those.
    #[serde(default)]
    pub unreported: u64,
    /// Calls that reported a prompt but not how much of it was cached.
    /// Their `tokens.cache_read` is not a measured zero.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub cache_unknown: u64,
    pub tokens: Tokens,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

impl ModelTally {
    pub fn add(&mut self, usage: Option<&TokenUsage>) {
        self.calls += 1;
        match usage.and_then(Tokens::of) {
            Some(used) => {
                self.tokens.add(&used);
                if usage.is_some_and(|u| u.cache_unknown) {
                    self.cache_unknown += 1;
                }
            }
            None => self.unreported += 1,
        }
    }
}

/// What a run spent, summed over its model calls. A mission's run history
/// keeps it, so a skill can see what a night of its mission costs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunUsage {
    pub calls: usize,
    pub prompt: usize,
    /// A part of `prompt`, not an addition to it.
    pub cached: usize,
    /// A part of `prompt` too: what the call wrote to the provider's cache.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write: usize,
    pub output: usize,
    /// Calls whose provider reported no usage — the sums miss those.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unreported: usize,
    /// The models that answered, in order of first use. More than one means
    /// a fallback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl RunUsage {
    pub fn add(&mut self, model: &str, usage: Option<&TokenUsage>) {
        self.calls += 1;
        if !self.models.iter().any(|m| m == model) {
            self.models.push(model.to_string());
        }
        let Some(t) = usage.and_then(Tokens::of) else {
            self.unreported += 1;
            return;
        };
        self.prompt += t.prompt() as usize;
        self.cached += t.cache_read as usize;
        self.cache_write += t.cache_write as usize;
        self.output += t.output as usize;
    }

    pub fn is_empty(&self) -> bool {
        self.calls == 0
    }
}

/// Items yielded by the streaming chat API.
#[derive(Debug, Clone)]
pub enum StreamChunk {
    /// A text token (content or thinking).
    Token(String),
    /// Final usage stats from the API (emitted at end of stream).
    Usage(TokenUsage),
    /// A tool call chunk from native function calling (incremental or complete).
    ToolCall(ToolCallChunk),
    /// The provider stopped the reply at its output limit (Anthropic's
    /// `max_tokens`, the Responses API's `max_output_tokens`, Chat
    /// Completions' `length`): what came is all there is, and a tool call
    /// still being written is incomplete.
    Cut,
}

/// An incremental tool call chunk from the streaming API.
/// For OpenAI: arguments arrive in pieces, keyed by `index`.
/// For Ollama: tool_calls arrive as complete objects per chunk.
#[derive(Debug, Clone)]
pub struct ToolCallChunk {
    /// Index within the tool_calls array (for accumulation).
    pub index: usize,
    /// Tool call ID (usually only present in the first chunk for this index).
    pub id: Option<String>,
    /// Function name (usually only present in the first chunk for this index).
    pub name: Option<String>,
    /// Incremental arguments JSON string fragment.
    pub arguments_delta: Option<String>,
    /// Gemini thought signature (opaque token that must be echoed back).
    pub thought_signature: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_merges_split_reports_and_meters_what_was_not_cached() {
        // Anthropic: prompt at message_start, output at message_delta.
        let start = TokenUsage {
            prompt_tokens: Some(19_000),
            cached_tokens: Some(17_500),
            ..Default::default()
        };
        let delta = TokenUsage {
            completion_tokens: Some(400),
            ..Default::default()
        };
        let u = start.merged(delta);
        assert_eq!(u.total_tokens, Some(19_400));
        assert!(!u.cache_unknown);
        assert_eq!(u.metered(), 1_900); // 19,000 − 17,500 + 400
                                        // A provider that never said stays unknown until a number arrives.
        let unknown = TokenUsage {
            prompt_tokens: Some(20),
            cache_unknown: true,
            ..Default::default()
        };
        let told = unknown.clone().merged(TokenUsage {
            cached_tokens: Some(15),
            ..Default::default()
        });
        assert_eq!(told.cached_tokens, Some(15));
        assert!(!told.cache_unknown);
        assert!(unknown.merged(TokenUsage::default()).cache_unknown);
        // No cache accounting: the whole prompt counts.
        let plain = TokenUsage {
            prompt_tokens: Some(100),
            completion_tokens: Some(50),
            ..Default::default()
        };
        assert_eq!(plain.metered(), 150);
        // Only a total known: it is what we have.
        let total = TokenUsage {
            total_tokens: Some(77),
            ..Default::default()
        };
        assert_eq!(total.metered(), 77);
    }

    /// One real Anthropic call (the frames `tests/system/spend.rs` scripts:
    /// 1,200 fresh input, 3,000 written to the cache, 5,000 read from it,
    /// 400 out), as `anthropic.rs` parses it: the prompt is all three.
    fn anthropic_call() -> TokenUsage {
        TokenUsage {
            prompt_tokens: Some(1_200 + 3_000 + 5_000),
            cached_tokens: Some(5_000),
            cache_write_tokens: Some(3_000),
            ..Default::default()
        }
        .merged(TokenUsage {
            completion_tokens: Some(400),
            ..Default::default()
        })
    }

    /// The Linggen Cloud meter and the cost ledger read one call through
    /// `Tokens::of`: the meter's count is the ledger's fresh input, cache
    /// write and output (4,600 here); the ledger keeps the cache write in a
    /// column of its own (1,200 input + 3,000 cache_write). A report without
    /// both parts meters its total; the numbers below are the meter's.
    #[test]
    fn the_cloud_meter_counts_what_the_ledger_holds_bar_the_cache_read() {
        let u = anthropic_call();
        let t = Tokens::of(&u).unwrap();
        assert_eq!(
            (t.input, t.cache_write, t.cache_read, t.output),
            (1_200, 3_000, 5_000, 400)
        );
        assert_eq!(t.metered(), 4_600);
        assert_eq!(u.metered(), t.metered());

        let prompt_only = TokenUsage {
            prompt_tokens: Some(9_200),
            cached_tokens: Some(5_000),
            cache_write_tokens: Some(3_000),
            ..Default::default()
        };
        assert_eq!(prompt_only.metered(), 0);
        assert_eq!(Tokens::of(&prompt_only).unwrap().prompt(), 9_200);
        let total_only = TokenUsage {
            total_tokens: Some(77),
            ..Default::default()
        };
        assert_eq!(total_only.metered(), 77);
        assert_eq!(Tokens::of(&total_only), None);
        // Cache read and write together over the prompt (no provider reports
        // it — Anthropic's prompt is all three): the fresh input reads as 0.
        let over = TokenUsage {
            prompt_tokens: Some(100),
            cached_tokens: Some(80),
            cache_write_tokens: Some(50),
            completion_tokens: Some(10),
            ..Default::default()
        };
        assert_eq!(over.metered(), 60);
    }

    #[test]
    fn run_usage_sums_calls_and_names_each_model_once() {
        let mut run = RunUsage::default();
        let call = TokenUsage {
            prompt_tokens: Some(9_000),
            cached_tokens: Some(6_000),
            completion_tokens: Some(200),
            ..Default::default()
        };
        let total_only = TokenUsage {
            total_tokens: Some(5),
            ..Default::default()
        };
        run.add("flash", Some(&call));
        run.add("flash", Some(&call));
        run.add("fallback", None);
        run.add("fallback", Some(&total_only));
        let sums = (run.calls, run.prompt, run.cached, run.output);
        assert_eq!(sums, (4, 18_000, 12_000, 400));
        assert_eq!(run.unreported, 2);
        assert_eq!(run.models, vec!["flash", "fallback"]);
        assert!(RunUsage::default().is_empty());
    }

    /// Ollama without `prompt_eval_cached_count`: the prompt is known, the
    /// cache read is not, and the ledger does not call that zero.
    #[test]
    fn a_call_that_did_not_report_its_cache_is_not_stored_as_zero() {
        let unknown = TokenUsage {
            prompt_tokens: Some(41_536),
            completion_tokens: Some(2),
            cache_unknown: true,
            ..Default::default()
        };
        let mut tally = ModelTally::default();
        tally.add(Some(&unknown));
        assert_eq!(tally.cache_unknown, 1);
        assert_eq!(tally.tokens.cache_read, 0);
        assert_eq!(tally.tokens.prompt(), 41_536);
        tally.add(Some(&TokenUsage {
            prompt_tokens: Some(100),
            completion_tokens: Some(1),
            cached_tokens: Some(80),
            ..Default::default()
        }));
        assert_eq!(tally.cache_unknown, 1);
        assert_eq!(tally.tokens.cache_read, 80);
    }
}
