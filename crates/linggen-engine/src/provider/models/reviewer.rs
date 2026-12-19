//! Which models review an Auto action, in the order they are tried: the one
//! place that picks them (`engine::tool_exec::approval` only calls them).
//!
//! 1. The reviewer the person set (`agent.reviewer_model`), when it is in
//!    the list and signed in.
//! 2. The small model of the chat's own provider ([`SMALL_MODEL_OF`]), when
//!    the person has it in the list and signed in. Matched by provider and
//!    model name: a row's id says nothing (`fam-860fd43a63`).
//! 3. Linggen Cloud's model ([`LINGGEN_CLOUD_MODEL_ID`]), when signed in to
//!    linggen.dev — never for a chat whose model runs on this machine: its
//!    words and actions do not leave the Mac for a review.
//! 4. The chat's own model, in a separate call with no tools.
//!
//! A model missing from the list is passed over, never added. Hanli
//! 2026-12-18.

use super::{on_this_machine, ModelManager, LINGGEN_CLOUD_MODEL_ID};
use crate::config::{ModelConfig, ProviderKind};

/// The small, fast model each provider reviews with: (provider, model). ChatGPT's is
/// [`CHATGPT_SMALL_FAMILY`] instead, read from the catalog.
const SMALL_MODEL_OF: &[(&str, &str)] = &[
    ("anthropic", "claude-haiku-5-5"),
    ("gemini", "gemini-3.5-flash-lite"),
    ("deepseek", "deepseek-flash"),
    ("ollama", "qwen4:35b-a3b-nvfp4"),
];

/// ChatGPT's small model, as a family of `chatgpt_catalog` — the one place a ChatGPT id is
/// named — so it follows the family when the backend moves it on.
const CHATGPT_SMALL_FAMILY: &str = "luna";

/// The small model `row`'s provider reviews with, if it has one.
fn small_model_of(row: &ModelConfig) -> Option<String> {
    if row.provider_kind() == ProviderKind::ChatGpt {
        let catalog = super::chatgpt_catalog::current();
        return catalog
            .family(CHATGPT_SMALL_FAMILY)
            .map(|family| catalog.effective(family).to_string());
    }
    SMALL_MODEL_OF
        .iter()
        .find(|(provider, _)| *provider == row.provider_name())
        .map(|(_, model)| model.to_string())
}

/// A model served on this machine.
fn runs_here(row: &ModelConfig) -> bool {
    row.provider_kind() == ProviderKind::Ollama || on_this_machine(&row.url)
}

impl ModelManager {
    /// The reviewer ids to try for a chat on `current`, first to last, each
    /// once. Empty only when no step has a usable model.
    pub(crate) fn reviewer_chain(&self, configured: Option<&str>, current: &str) -> Vec<String> {
        let usable = |id: &str| self.has_model(id) && self.model_auth_ok(id);
        let mut chain: Vec<String> = Vec::new();
        let mut take = |id: String| {
            if !chain.contains(&id) {
                chain.push(id);
            }
        };

        if let Some(id) = configured.map(str::trim).filter(|id| !id.is_empty()) {
            if usable(id) {
                take(self.resolve_id(id).unwrap_or_else(|| id.to_string()));
            }
        }

        let own = self.models.get(self.key(current).as_ref()).map(|m| &m.config);
        if let Some(row) = own {
            if let Some(small) = small_model_of(row) {
                let mut found: Vec<&str> = self
                    .models
                    .values()
                    .map(|m| &m.config)
                    .filter(|c| c.provider_name() == row.provider_name() && c.model == small)
                    .filter(|c| !self.hidden.contains(&c.id) && usable(&c.id))
                    .map(|c| c.id.as_str())
                    .collect();
                found.sort_unstable();
                if let Some(id) = found.first() {
                    take(id.to_string());
                }
            }
        }

        if !own.is_some_and(runs_here) && usable(LINGGEN_CLOUD_MODEL_ID) {
            take(LINGGEN_CLOUD_MODEL_ID.to_string());
        }

        if let Some(row) = own {
            take(row.id.clone());
        }
        chain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::Credentials;

    fn row(id: &str, provider: &str, url: &str, model: &str) -> ModelConfig {
        serde_json::from_value(serde_json::json!({
            "id": id, "provider": provider, "url": url, "model": model, "api_key": "k",
        }))
        .unwrap()
    }

    fn manager(rows: Vec<ModelConfig>) -> ModelManager {
        ModelManager::new_with_credentials(rows, &Credentials::default())
    }

    fn sonnet() -> ModelConfig {
        row("fam-sonnet", "anthropic", "https://api.anthropic.com", "claude-sonnet-5-5")
    }
    fn haiku() -> ModelConfig {
        row("fam-haiku", "anthropic", "https://api.anthropic.com", "claude-haiku-5-5")
    }
    // Keyed here, so usable without a linggen.dev sign-in.
    fn cloud() -> ModelConfig {
        row(LINGGEN_CLOUD_MODEL_ID, "openai", "https://linggen.dev/api/llm", LINGGEN_CLOUD_MODEL_ID)
    }
    fn local_big() -> ModelConfig {
        row("qwen3.8:27b-mlx", "ollama", "http://127.0.0.1:11434", "qwen3.8:27b-mlx")
    }
    fn local_small() -> ModelConfig {
        row("own-small", "ollama", "http://127.0.0.1:11434", "qwen4:35b-a3b-nvfp4")
    }

    /// ChatGPT's small model is the catalog's Luna, whatever id Luna has now.
    #[test]
    fn chatgpt_reviews_with_the_catalogs_luna() {
        let chatgpt = row("fam-chatgpt", "chatgpt", "https://chatgpt.com/backend-api/codex", "gpt-6.1-terra");
        let small = small_model_of(&chatgpt).expect("the catalog has Luna");
        assert!(small.starts_with("gpt-") && small.ends_with("-luna"), "{small}");
        assert_eq!(small_model_of(&sonnet()).as_deref(), Some("claude-haiku-5-5"));
        let other = row("own-other", "openai", "https://example.invalid/v1", "some-model");
        assert_eq!(small_model_of(&other), None);
    }

    #[test]
    fn the_providers_small_model_then_cloud_then_the_chats_own() {
        let m = manager(vec![sonnet(), haiku(), cloud()]);
        assert_eq!(m.reviewer_chain(None, "fam-sonnet"), ["fam-haiku", LINGGEN_CLOUD_MODEL_ID, "fam-sonnet"]);
    }

    #[test]
    fn a_small_model_not_in_the_list_is_passed_over_never_added() {
        let m = manager(vec![sonnet(), cloud()]);
        assert_eq!(m.reviewer_chain(None, "fam-sonnet"), [LINGGEN_CLOUD_MODEL_ID, "fam-sonnet"]);
        let m = manager(vec![sonnet()]);
        assert_eq!(m.reviewer_chain(None, "fam-sonnet"), ["fam-sonnet"]);
    }

    #[test]
    fn the_set_reviewer_comes_first_and_a_missing_one_is_skipped() {
        let m = manager(vec![sonnet(), haiku(), cloud()]);
        assert_eq!(m.reviewer_chain(Some(LINGGEN_CLOUD_MODEL_ID), "fam-sonnet"), [LINGGEN_CLOUD_MODEL_ID, "fam-haiku", "fam-sonnet"]);
        assert_eq!(m.reviewer_chain(Some("gone"), "fam-sonnet"), ["fam-haiku", LINGGEN_CLOUD_MODEL_ID, "fam-sonnet"]);
        assert_eq!(m.reviewer_chain(Some("  "), "fam-sonnet"), ["fam-haiku", LINGGEN_CLOUD_MODEL_ID, "fam-sonnet"]);
    }

    #[test]
    fn a_chat_on_this_machine_is_never_reviewed_in_the_cloud() {
        let m = manager(vec![local_big(), local_small(), cloud()]);
        assert_eq!(m.reviewer_chain(None, "qwen3.8:27b-mlx"), ["own-small", "qwen3.8:27b-mlx"]);
        let m = manager(vec![local_big(), cloud()]);
        assert_eq!(m.reviewer_chain(None, "qwen3.8:27b-mlx"), ["qwen3.8:27b-mlx"]);
    }

    #[test]
    fn a_reviewer_that_is_the_chats_own_model_is_tried_once() {
        let m = manager(vec![haiku()]);
        assert_eq!(m.reviewer_chain(None, "fam-haiku"), ["fam-haiku"]);
    }

    #[test]
    fn a_provider_with_no_small_model_goes_to_cloud_then_itself() {
        let other = row("own-x", "my-gateway", "https://gw.example.com/v1", "big");
        let m = manager(vec![other, cloud()]);
        assert_eq!(m.reviewer_chain(None, "own-x"), [LINGGEN_CLOUD_MODEL_ID, "own-x"]);
    }
}
