//! Linggen Cloud's chat models: what the site's price table holds, read from
//! `GET {site}/api/cloud/models`
//! (`{"updated","starter","models":[{"id","label","thinking":{"levels","default"}}]}`).
//! A model's thinking levels are declared there and nowhere else; the engine
//! only reads them ([`CloudModels::levels_of`], [`CloudModels::default_level_of`]).
//!
//! The engine names no Linggen Cloud model of its own: the last good answer
//! is kept in `~/.linggen/cache/cloud-models.json` for offline, and an engine
//! that has never read one knows only the first-run starter
//! ([`super::LINGGEN_CLOUD_MODEL_ID`]). Ticking is unchanged: a ticked model is
//! an ordinary row (`cloud_tick`).

use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, RwLock};

/// The words of a thinking level the site may declare, in the site's order
/// (`THINKING_LEVELS` of its `cloudPrices.ts`). "off" is no thinking; it is
/// sent as `reasoning_effort: "off"`, which the site turns into the model's own switch.
pub const LEVELS: [&str; 6] = ["off", "low", "medium", "high", "xhigh", "max"];

/// What a model offers: its levels in picker order, and the one it sits on
/// when nothing is chosen (the site always names it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudThinking {
    pub levels: Vec<String>,
    pub default: String,
}

/// Time-banded peak pricing window for a Linggen Cloud model, from `/api/cloud/models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudPeak {
    pub hours_utc: Vec<[u8; 2]>,
    pub ratio: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudModel {
    pub id: String,
    pub label: String,
    /// Absent: the site declares no choice (or an older site, or an old cache).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<CloudThinking>,
    /// Absent: flat-rate model (or an older site, or an old cache).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak: Option<CloudPeak>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudModels {
    #[serde(default)]
    pub updated: String,
    pub starter: String,
    pub models: Vec<CloudModel>,
}

impl CloudModels {
    /// What a first run with nothing kept knows: the starter alone.
    fn first_run() -> Self {
        let id = super::LINGGEN_CLOUD_MODEL_ID.to_string();
        Self { updated: String::new(), starter: id.clone(), models: vec![CloudModel { label: id.clone(), id, thinking: None, peak: None }] }
    }

    /// An answer worth keeping: some models, each with an id, and a starter among them.
    fn checked(self) -> Option<Self> {
        let ok = !self.models.is_empty()
            && self.models.iter().all(|m| !m.id.trim().is_empty())
            && self.models.iter().any(|m| m.id == self.starter);
        ok.then_some(self)
    }

    pub fn label_of(&self, id: &str) -> Option<&str> {
        self.models.iter().find(|m| m.id == id).map(|m| m.label.as_str())
    }

    pub fn peak_of(&self, id: &str) -> Option<&CloudPeak> {
        self.models.iter().find(|m| m.id == id)?.peak.as_ref()
    }

    fn thinking_of(&self, id: &str) -> Option<&CloudThinking> {
        self.models.iter().find(|m| m.id == id)?.thinking.as_ref()
    }

    /// The thinking levels model `id` offers, in the site's order; a word outside [`LEVELS`] is dropped.
    /// One level or none is no choice: empty.
    pub fn levels_of(&self, id: &str) -> Vec<&'static str> {
        let Some(thinking) = self.thinking_of(id) else { return Vec::new() };
        let known: Vec<&'static str> = thinking.levels.iter()
            .filter_map(|word| LEVELS.iter().copied().find(|level| level == word))
            .collect();
        if known.len() > 1 { known } else { Vec::new() }
    }

    /// The level model `id` sits on when nothing is chosen, if it is one of its [`levels_of`].
    pub fn default_level_of(&self, id: &str) -> Option<&'static str> {
        let want = &self.thinking_of(id)?.default;
        self.levels_of(id).into_iter().find(|level| level == want)
    }
}

static CURRENT: LazyLock<RwLock<Option<CloudModels>>> = LazyLock::new(|| RwLock::new(None));

fn kept_path() -> std::path::PathBuf {
    crate::paths::linggen_home().join("cache/cloud-models.json")
}

fn read_kept() -> Option<CloudModels> {
    let text = std::fs::read_to_string(kept_path()).ok()?;
    serde_json::from_str::<CloudModels>(&text).ok()?.checked()
}

/// The models in force: the last good answer, else the first-run starter.
pub fn current() -> CloudModels {
    if let Some(held) = CURRENT.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return held;
    }
    let read = read_kept().unwrap_or_else(CloudModels::first_run);
    // Another caller may have filled it while the file was read: theirs stands.
    let mut slot = CURRENT.write().unwrap_or_else(|e| e.into_inner());
    slot.get_or_insert(read).clone()
}

/// A test's own model among the ones in force (memory only, never kept on disk).
#[cfg(test)]
pub(crate) fn add_for_test(model: CloudModel) {
    let loaded = current();
    // Read and write under one lock: tests run in parallel, and a read-then-write
    // lets one test's add drop another's model.
    let mut slot = CURRENT.write().unwrap_or_else(|e| e.into_inner());
    let mut held = slot.take().unwrap_or(loaded);
    held.models.retain(|m| m.id != model.id);
    held.models.push(model);
    *slot = Some(held);
}

/// Take a body the site answered; keep it when it is good. True when it changed.
pub fn accept(body: &[u8]) -> bool {
    let Some(next) = serde_json::from_slice::<CloudModels>(body).ok().and_then(CloudModels::checked) else {
        return false;
    };
    if current() == next {
        return false;
    }
    let path = kept_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_vec(&next) {
        let _ = crate::state_fs::devices::write_atomic(&path, &text);
    }
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = Some(next);
    true
}

/// Ask the site once. True when the list changed. Never on a turn's path.
pub async fn refresh() -> bool {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default();
    let url = format!("{}/api/cloud/models", crate::account::site_url());
    let Ok(resp) = client.get(url).send().await else { return false };
    if !resp.status().is_success() {
        return false;
    }
    match resp.bytes().await {
        Ok(body) => accept(&body),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_good_answer_is_checked_and_a_bad_one_is_not_kept() {
        let good = serde_json::json!({"updated": "2026-11-26", "starter": "a", "models": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]});
        let models: CloudModels = serde_json::from_value(good).unwrap();
        assert_eq!(models.clone().checked().unwrap().label_of("b"), Some("B"));
        let no_starter = CloudModels { starter: "z".into(), ..models.clone() };
        assert!(no_starter.checked().is_none());
        let empty = CloudModels { models: vec![], ..models };
        assert!(empty.checked().is_none());
        assert!(!accept(b"not json"));
    }

    fn declared(body: serde_json::Value) -> CloudModels {
        serde_json::from_value::<CloudModels>(body).unwrap()
    }

    #[test]
    fn a_models_levels_and_default_are_the_sites() {
        let site = declared(serde_json::json!({"starter": "a", "models": [
            {"id": "a", "label": "A", "thinking": {"levels": ["off", "low", "xhigh", "future"], "default": "off"}},
            {"id": "only", "label": "O", "thinking": {"levels": ["low"], "default": "low"}},
            {"id": "odd", "label": "D", "thinking": {"levels": ["off", "high"], "default": "max"}},
            {"id": "old", "label": "Old"},
        ]}));
        assert_eq!(site.levels_of("a"), ["off", "low", "xhigh"], "an unknown word is dropped, the order kept");
        assert_eq!(site.default_level_of("a"), Some("off"));
        assert!(site.levels_of("only").is_empty(), "one level is no choice");
        assert_eq!(site.default_level_of("odd"), None, "a default the model does not offer is none");
        assert!(site.levels_of("old").is_empty() && site.default_level_of("old").is_none());
        assert!(site.levels_of("missing").is_empty());
    }

    #[test]
    fn a_kept_answer_without_levels_still_reads_and_one_with_levels_is_kept_whole() {
        let old = declared(serde_json::json!({"starter": "a", "models": [{"id": "a", "label": "A"}]}));
        assert!(old.models[0].thinking.is_none());
        let with = declared(serde_json::json!({"starter": "a", "models": [
            {"id": "a", "label": "A", "thinking": {"levels": ["off", "low"], "default": "off"}}]}));
        let again: CloudModels = serde_json::from_slice(&serde_json::to_vec(&with).unwrap()).unwrap();
        assert_eq!(again, with);
    }

    #[test]
    fn a_first_run_knows_only_the_starter() {
        let first = CloudModels::first_run();
        assert_eq!(first.models.len(), 1);
        assert_eq!(first.starter, super::super::LINGGEN_CLOUD_MODEL_ID);
    }

    #[test]
    fn peak_window_parses_when_present_and_old_cache_without_it_still_parses() {
        let old = declared(serde_json::json!({
            "starter": "a",
            "models": [{"id": "a", "label": "A"}]
        }));
        assert_eq!(old.peak_of("a"), None);
        let serialized_old = serde_json::to_string(&old).unwrap();
        assert!(!serialized_old.contains("peak"));

        let with_peak = declared(serde_json::json!({
            "starter": "a",
            "models": [
                {"id": "a", "label": "A"},
                {"id": "ds", "label": "DeepSeek", "peak": {"hours_utc": [[0, 14]], "ratio": 2}}
            ]
        }));
        assert_eq!(with_peak.peak_of("a"), None);
        assert_eq!(
            with_peak.peak_of("ds"),
            Some(&CloudPeak { hours_utc: vec![[0, 14]], ratio: 2.0 })
        );
        let roundtrip: CloudModels = serde_json::from_slice(&serde_json::to_vec(&with_peak).unwrap()).unwrap();
        assert_eq!(roundtrip, with_peak);
    }
}
