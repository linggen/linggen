//! Prompt template store.
//!
//! Loads prompt templates from structured TOML files under `prompts/` at compile
//! time, falling back to compiled-in defaults.  User overrides from
//! `~/.linggen/prompts/` (both `.toml` and legacy `.md`) are loaded at runtime.
//! Templates use `{variable}` placeholders substituted via [`PromptStore::render`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Well-known prompt keys (dot-notation: "{file_stem}.{table_name}")
// ---------------------------------------------------------------------------

pub mod keys {
    pub const WORK_CODE_CORE: &str = "work-code.core";
    pub const WORK_CODE_OPENAI: &str = "work-code.openai";
    pub const WORK_CODE_GEMINI: &str = "work-code.gemini";
    pub const WORK_CODE_DEEPSEEK: &str = "work-code.deepseek";
    // -- voice.* (a live voice, `engine::prompt::spoken`)
    pub const VOICE_LANGUAGE: &str = "voice.language";
    pub const VOICE_PLACE: &str = "voice.place";
    pub const VOICE_LINGGEN: &str = "voice.linggen";
    pub const VOICE_APPS: &str = "voice.apps";
    pub const VOICE_MANNER: &str = "voice.manner";
    pub const VOICE_PROMISE: &str = "voice.promise";
    pub const VOICE_INSTANT: &str = "voice.instant";
    pub const VOICE_NOW: &str = "voice.now";
    pub const VOICE_PROJECT: &str = "voice.project";
    pub const VOICE_ALOUD: &str = "voice.aloud";
    pub const VOICE_UNHEARD: &str = "voice.unheard";
    // -- talk.* (the text side's watch beside a live talk, `server::live_talk::watch`)
    pub const TALK_LOOK: &str = "talk.look";
    pub const TALK_AFTER: &str = "talk.after";
    pub const TALK_ASKED: &str = "talk.asked";
    pub const TALK_REMEMBER: &str = "talk.remember";
    pub const TALK_DROPPED: &str = "talk.dropped";
    pub const TALK_TASK_ENDED: &str = "talk.task_ended";
    // -- system-prompt.* --------------------------------------------------
    pub const SYSTEM_FALLBACK_IDENTITY: &str = "system-prompt.fallback_identity";
    pub const SYSTEM_SKILLS_HEADER: &str = "system-prompt.skills_header";
    pub const SYSTEM_APPS_HEADER: &str = "system-prompt.apps_header";
    pub const SYSTEM_APP_ENTRY: &str = "system-prompt.app_entry";
    pub const SYSTEM_SKILL_ENTRY: &str = "system-prompt.skill_entry";
    pub const SYSTEM_ACTIVE_SKILL_FRAME: &str = "system-prompt.active_skill_frame";
    pub const SYSTEM_APP_SKILL_DASHBOARD_HINT: &str = "system-prompt.app_skill_dashboard_hint";
    pub const SYSTEM_PROJECT_INSTRUCTIONS_HEADER: &str =
        "system-prompt.project_instructions_header";
    pub const SYSTEM_PROJECT_INSTRUCTIONS_ENTRY: &str = "system-prompt.project_instructions_entry";
    pub const SYSTEM_PROJECT_INSTRUCTIONS_FOOTER: &str =
        "system-prompt.project_instructions_footer";
    pub const SYSTEM_ENVIRONMENT_BLOCK: &str = "system-prompt.environment_block";
    pub const SYSTEM_RIGHT_NOW_BLOCK: &str = "system-prompt.right_now_block";
    pub const SYSTEM_WORLD_BLOCK: &str = "system-prompt.world_block";
    pub const SYSTEM_NOTES_BLOCK: &str = "system-prompt.notes_block";
    pub const SYSTEM_UNAVAILABLE_HEADER: &str = "system-prompt.unavailable_header";
    pub const SYSTEM_UNAVAILABLE_ENTRY: &str = "system-prompt.unavailable_entry";
    pub const SYSTEM_DELEGATION_HEADER: &str = "system-prompt.delegation_header";
    pub const SYSTEM_DELEGATION_ENTRY: &str = "system-prompt.delegation_entry";
    pub const CORE_MEMORY_BLOCK: &str = "system-prompt.core_memory_block";
    pub const CORE_MEMORY_BLOCK_EMPTY: &str = "system-prompt.core_memory_block_empty";
    pub const CORE_MEMORY_SHARED: &str = "system-prompt.core_memory_shared";
    pub const SYSTEM_CONSUMER_FRAME: &str = "system-prompt.consumer_frame";
    pub const SYSTEM_OTHERS_MAC: &str = "system-prompt.others_mac";
    pub const SYSTEM_THEIR_NAME: &str = "system-prompt.their_name";
    pub const SYSTEM_SIGNED_OUT_MAC: &str = "system-prompt.signed_out_mac";
    pub const SYSTEM_LANGUAGE_MISSION: &str = "system-prompt.language_mission";
    pub const SYSTEM_LANGUAGE_CHAT: &str = "system-prompt.language_chat";
    pub const SYSTEM_LANGUAGE_OF_TURN: &str = "system-prompt.language_of_turn";
    pub const SYSTEM_ABSENT_COMPANION: &str = "system-prompt.absent_companion";
    pub const SYSTEM_LANGUAGE_UNPROMPTED: &str = "system-prompt.language_unprompted";

    // -- system-reminder.* ------------------------------------------------
    pub const NUDGE_INVALID_JSON: &str = "system-reminder.nudge_invalid_json";
    pub const NUDGE_REPETITION: &str = "system-reminder.nudge_repetition";
    pub const NUDGE_REDUNDANT_TOOL: &str = "system-reminder.nudge_redundant_tool";
    pub const CARD_BESIDE: &str = "system-reminder.card_beside";
    pub const NUDGE_EMPTY_SEARCH: &str = "system-reminder.nudge_empty_search";
    pub const TOOL_NOT_ALLOWED: &str = "system-reminder.tool_not_allowed";
    pub const WRITE_SAFETY_BLOCKED: &str = "system-reminder.write_safety_blocked";
    pub const TOOL_EXEC_FAILED: &str = "system-reminder.tool_exec_failed";
    pub const PERMISSION_DENIED: &str = "system-reminder.permission_denied";
    pub const PERMISSION_DECLINED: &str = "system-reminder.permission_declined";
    pub const PERMISSION_TIMEOUT: &str = "system-reminder.permission_timeout";
    pub const DELEGATION_BLOCKED: &str = "system-reminder.delegation_blocked";
    pub const DELEGATION_VALIDATION_FAILED: &str = "system-reminder.delegation_validation_failed";
    pub const DELEGATION_FAILED: &str = "system-reminder.delegation_failed";
    pub const EXIT_PLAN_MODE_OUTSIDE_PLAN: &str = "system-reminder.exit_plan_mode_outside_plan";
    pub const INVALID_TASK_ARGS: &str = "system-reminder.invalid_task_args";

    // -- tool-result.* ----------------------------------------------------
    pub const FILE_NOT_FOUND_MEMORY: &str = "tool-result.file_not_found_memory";
    pub const FILE_NOT_FOUND_EXHAUSTED: &str = "tool-result.file_not_found_exhausted";
    pub const READ_IS_DIRECTORY: &str = "tool-result.read_is_directory";
    pub const SMART_SEARCH_REDIRECT: &str = "tool-result.smart_search_redirect";
    pub const SMART_SEARCH_REDIRECT_MULTI: &str = "tool-result.smart_search_redirect_multi";
    pub const ASKUSER_CLI_BLOCKED: &str = "tool-result.askuser_cli_blocked";
    pub const ASKUSER_CANCELLED: &str = "tool-result.askuser_cancelled";
    pub const ASKUSER_TIMEOUT: &str = "tool-result.askuser_timeout";
    pub const PLAN_SUBMITTED: &str = "tool-result.plan_submitted";
    pub const PLAN_UPDATED: &str = "tool-result.plan_updated";
    pub const OBSERVATION_WRAPPER: &str = "tool-result.observation_wrapper";

    // -- bailout.* --------------------------------------------------------
    pub const BAILOUT_MALFORMED_OUTPUT: &str = "bailout.malformed_output";
    pub const BAILOUT_REPETITION_LOOP: &str = "bailout.repetition_loop";

    // -- Single-table files (legacy compat) -------------------------------
    pub const RESPONSE_FORMAT: &str = "response-format.default";
    pub const RESPONSE_FORMAT_NATIVE: &str = "response-format.native";
    pub const RESPONSE_FORMAT_NATIVE_ASKUSER_BULLET: &str = "response-format.native_askuser_bullet";
    pub const RESPONSE_FORMAT_NATIVE_PICTURES_BULLET: &str =
        "response-format.native_pictures_bullet";
    pub const RESPONSE_FORMAT_NATIVE_CONVERSATIONAL: &str = "response-format.native_conversational";
    pub const RESPONSE_FORMAT_NATIVE_PLAN_MODE: &str = "response-format.native_plan_mode";
    pub const RESPONSE_FORMAT_NATIVE_UPDATE_PLAN: &str = "response-format.native_update_plan";
    pub const RESPONSE_FORMAT_NATIVE_RULES_BASE: &str = "response-format.native_rules_base";
    pub const RESPONSE_FORMAT_NATIVE_LEAN: &str = "response-format.native_lean";
    pub const PLAN_MODE: &str = "plan-mode.default";
    pub const PLAN_EXECUTE: &str = "plan-execute.default";
    pub const TASK_BOOTSTRAP: &str = "task-bootstrap.default";
}

// Legacy re-exports so existing `crate::prompts::RESPONSE_FORMAT` etc. still work.
pub use keys::{
    NUDGE_INVALID_JSON, NUDGE_REDUNDANT_TOOL, NUDGE_REPETITION, PLAN_EXECUTE, PLAN_MODE,
    RESPONSE_FORMAT, RESPONSE_FORMAT_NATIVE, TASK_BOOTSTRAP,
};

// ---------------------------------------------------------------------------
// Embedded TOML defaults (compile-time)
// ---------------------------------------------------------------------------

const TOML_DEFAULTS: &[(&str, &str)] = &[
    ("work-code", include_str!("../../../prompts/work-code.toml")),
    ("voice", include_str!("../../../prompts/voice.toml")),
    ("talk", include_str!("../../../prompts/talk.toml")),
    (
        "system-prompt",
        include_str!("../../../prompts/system-prompt.toml"),
    ),
    (
        "system-reminder",
        include_str!("../../../prompts/system-reminder.toml"),
    ),
    (
        "tool-result",
        include_str!("../../../prompts/tool-result.toml"),
    ),
    ("bailout", include_str!("../../../prompts/bailout.toml")),
    (
        "response-format",
        include_str!("../../../prompts/response-format.toml"),
    ),
    ("plan-mode", include_str!("../../../prompts/plan-mode.toml")),
    (
        "plan-execute",
        include_str!("../../../prompts/plan-execute.toml"),
    ),
    (
        "task-bootstrap",
        include_str!("../../../prompts/task-bootstrap.toml"),
    ),
];

// ---------------------------------------------------------------------------
// PromptStore
// ---------------------------------------------------------------------------

/// Runtime prompt template store.
///
/// On construction it parses embedded TOML defaults, then overlays any files
/// found in `override_dir` (typically `~/.linggen/prompts/`).  Supports both
/// `.toml` (grouped tables) and legacy `.md` (single-key) overrides.
pub struct PromptStore {
    prompts: HashMap<String, String>,
}

impl PromptStore {
    /// Create a store seeded with compiled-in defaults, optionally overlaid
    /// with files from `override_dir`.
    pub fn load(override_dir: Option<&Path>) -> Self {
        let mut prompts: HashMap<String, String> = HashMap::new();

        for (stem, src) in TOML_DEFAULTS {
            Self::load_toml_into(&mut prompts, stem, src);
        }

        if let Some(dir) = override_dir {
            Self::overlay_from_dir(&mut prompts, dir);
        }

        Self { prompts }
    }

    /// Get a raw template by key.  Returns `None` for unknown keys.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.prompts.get(key).map(|s| s.as_str())
    }

    /// Render a template, replacing every `{name}` with the corresponding
    /// value from `vars`.  Unknown keys in the template are left as-is.
    pub fn render(&self, key: &str, vars: &[(&str, &str)]) -> Option<String> {
        self.get(key).map(|tpl| Self::substitute(tpl, vars))
    }

    /// Render a template with fallback: returns `[missing prompt: key]` on miss.
    pub fn render_or_fallback(&self, key: &str, vars: &[(&str, &str)]) -> String {
        self.render(key, vars)
            .unwrap_or_else(|| format!("[missing prompt: {}]", key))
    }

    /// Substitute `{name}` placeholders in `tpl`.
    pub fn substitute(tpl: &str, vars: &[(&str, &str)]) -> String {
        let mut out = tpl.to_string();
        for (name, value) in vars {
            out = out.replace(&format!("{{{}}}", name), value);
        }
        out
    }

    /// Default prompts dir: `~/.linggen/prompts/`.
    pub fn default_override_dir() -> PathBuf {
        crate::paths::linggen_home().join("prompts")
    }

    // -- private -------------------------------------------------------------

    /// Parse a TOML source and insert each table's `text` field as
    /// `"{stem}.{table_name}"` into `prompts`.
    fn load_toml_into(prompts: &mut HashMap<String, String>, stem: &str, src: &str) {
        let table: toml::Table = match src.parse() {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("Failed to parse TOML prompt '{}': {}", stem, e);
                return;
            }
        };
        for (key, value) in &table {
            if let Some(inner) = value.as_table() {
                if let Some(text) = inner.get("text").and_then(|v| v.as_str()) {
                    prompts.insert(format!("{}.{}", stem, key), text.to_string());
                }
            }
        }
    }

    /// Read files in `dir` and insert/overwrite matching keys.
    /// Supports `.toml` (grouped tables) and legacy `.md` (single key = stem).
    fn overlay_from_dir(prompts: &mut HashMap<String, String>, dir: &Path) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return, // dir doesn't exist — that's fine
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str());
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            match ext {
                Some("toml") => {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        Self::load_toml_into(prompts, stem, &content);
                    }
                }
                Some("md") => {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        prompts.insert(stem.to_string(), content);
                    }
                }
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coding_core_says_when_to_stop_and_what_to_report() {
        let prompts = PromptStore::load(None);
        let text = prompts.get(keys::WORK_CODE_CORE).unwrap();
        assert!(text.contains("two different ways"), "missing the stop rule");
        assert!(text.contains("never what was asked or how far"));
        assert!(text.contains("say plainly what you did not do"));
    }

    #[test]
    fn embedded_defaults_load() {
        let store = PromptStore::load(None);
        // Legacy keys (now routed through TOML)
        assert!(store.get(RESPONSE_FORMAT).is_some());
        assert!(store.get(PLAN_MODE).is_some());
        assert!(store.get(TASK_BOOTSTRAP).is_some());
        assert!(store.get(NUDGE_INVALID_JSON).is_some());
        // New keys
        assert!(store.get(keys::SYSTEM_FALLBACK_IDENTITY).is_some());
        assert!(store.get(keys::BAILOUT_MALFORMED_OUTPUT).is_some());
        assert!(store.get(keys::OBSERVATION_WRAPPER).is_some());
    }

    /// Plan mode is only for work that changes things (code, docs, config,
    /// files); questions and research are answered, never planned
    /// (2026-10-22: a coffee-machine shortlist came back as a plan).
    #[test]
    fn plan_mode_trigger_names_changes_and_excludes_research() {
        let store = PromptStore::load(None);
        let enter = crate::engine::tools::json_schema::oai_tool_definitions(None)
            .into_iter()
            .find(|d| d["function"]["name"] == "EnterPlanMode")
            .map(|d| {
                d["function"]["description"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            })
            .expect("EnterPlanMode schema");
        let legacy = store.get(RESPONSE_FORMAT).unwrap();
        let legacy = legacy
            .split("### 2. Plan Mode")
            .nth(1)
            .expect("legacy plan section");
        let legacy = legacy.split("### 3.").next().unwrap_or("").to_string();
        let texts = [
            legacy,
            store
                .get(keys::RESPONSE_FORMAT_NATIVE_PLAN_MODE)
                .unwrap()
                .to_string(),
            enter,
        ];
        for text in &texts {
            let lower = text.to_lowercase();
            assert!(
                lower.contains("only for work that will change things"),
                "{text}"
            );
            for named in [
                "code",
                "docs",
                "config",
                "files",
                "research",
                "recommendations",
                "advice",
            ] {
                assert!(text.contains(named), "{named} missing: {text}");
            }
            // Claude Code's rule: proactive before non-trivial work, skipped for simple work.
            assert!(lower.contains("proactively"), "{text}");
            assert!(lower.contains("non-trivial implementation"), "{text}");
            assert!(lower.contains("spelled out in detail"), "{text}");
        }
    }

    #[test]
    fn progress_tracking_is_proactive_and_not_while_planning() {
        let store = PromptStore::load(None);
        let legacy = store.get(RESPONSE_FORMAT).unwrap();
        let native_plan = store.get(keys::RESPONSE_FORMAT_NATIVE_PLAN_MODE).unwrap();
        let native_progress = store.get("response-format.native_update_plan").unwrap();
        for text in [legacy, native_plan, native_progress] {
            assert!(text.contains("not available while planning"), "{text}");
        }
        for text in [legacy, native_progress] {
            assert!(text.contains("3 or more distinct steps"), "{text}");
            assert!(text.contains("proactively"), "{text}");
        }
        // Claude Code's todo rules: one in progress, completed at once, never while failing.
        let schema = crate::engine::tools::json_schema::oai_tool_definitions(None)
            .into_iter()
            .find(|d| d["function"]["name"] == "UpdatePlan")
            .map(|d| {
                d["function"]["description"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            })
            .expect("UpdatePlan schema");
        for text in [legacy, native_progress, schema.as_str()] {
            assert!(text.contains("ONE item"), "{text}");
            assert!(text.contains("tests fail"), "{text}");
            assert!(text.contains("never batch"), "{text}");
        }
        // The checklist comes from the approved plan's steps; execution updates it.
        let execution = store.get("plan-execute.default").unwrap();
        assert!(
            execution.contains("checklist already exists"),
            "{execution}"
        );
        assert!(execution.contains("{items}"), "{execution}");
        assert!(execution.contains("ONE item"), "{execution}");
    }

    /// Plans are short, Claude Code style: one approach, steps, Verification;
    /// ExitPlanMode no longer asks for a second list of items.
    #[test]
    fn plan_mode_asks_for_short_plans_without_items() {
        let store = PromptStore::load(None);
        let plan = store.get(PLAN_MODE).unwrap();
        for needed in [
            "## Steps",
            "## Verification",
            "ExitPlanMode",
            "same response",
            "clear the conversation",
        ] {
            assert!(plan.contains(needed), "{needed} missing: {plan}");
        }
        assert!(!plan.contains("`items`"), "{plan}");
        assert!(!plan.contains("old code and the new code"), "{plan}");
    }

    #[test]
    fn render_substitutes_vars() {
        let store = PromptStore::load(None);
        let rendered = store
            .render(NUDGE_REDUNDANT_TOOL, &[("tool", "Read")])
            .unwrap();
        assert!(rendered.contains("'Read'"));
        assert!(!rendered.contains("{tool}"));
    }

    #[test]
    fn render_preserves_unknown_vars() {
        let out = PromptStore::substitute("hello {name}, {unknown} world", &[("name", "alice")]);
        assert_eq!(out, "hello alice, {unknown} world");
    }

    #[test]
    fn render_or_fallback_missing_key() {
        let store = PromptStore::load(None);
        let out = store.render_or_fallback("nonexistent.key", &[]);
        assert_eq!(out, "[missing prompt: nonexistent.key]");
    }

    #[test]
    fn overlay_from_tempdir_toml() {
        let tmp = std::env::temp_dir().join("linggen_prompt_toml_test");
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(
            tmp.join("system-reminder.toml"),
            "[nudge_redundant_tool]\ntext = \"custom nudge for {tool}\"",
        )
        .unwrap();

        let store = PromptStore::load(Some(&tmp));
        let rendered = store
            .render(keys::NUDGE_REDUNDANT_TOOL, &[("tool", "Glob")])
            .unwrap();
        assert_eq!(rendered, "custom nudge for Glob");

        // cleanup
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn overlay_from_tempdir_md_legacy() {
        let tmp = std::env::temp_dir().join("linggen_prompt_md_test");
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(tmp.join("custom-key.md"), "legacy content").unwrap();

        let store = PromptStore::load(Some(&tmp));
        assert_eq!(store.get("custom-key").unwrap(), "legacy content");

        // cleanup
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn all_keys_resolve() {
        let store = PromptStore::load(None);
        let all_keys = [
            keys::SYSTEM_FALLBACK_IDENTITY,
            keys::SYSTEM_SKILLS_HEADER,
            keys::SYSTEM_SKILL_ENTRY,
            keys::SYSTEM_APPS_HEADER,
            keys::SYSTEM_APP_ENTRY,
            keys::SYSTEM_ACTIVE_SKILL_FRAME,
            keys::SYSTEM_APP_SKILL_DASHBOARD_HINT,
            keys::SYSTEM_PROJECT_INSTRUCTIONS_HEADER,
            keys::SYSTEM_PROJECT_INSTRUCTIONS_ENTRY,
            keys::SYSTEM_PROJECT_INSTRUCTIONS_FOOTER,
            keys::SYSTEM_ENVIRONMENT_BLOCK,
            keys::SYSTEM_RIGHT_NOW_BLOCK,
            keys::VOICE_LANGUAGE,
            keys::VOICE_PLACE,
            keys::VOICE_LINGGEN,
            keys::VOICE_APPS,
            keys::VOICE_MANNER,
            keys::VOICE_PROMISE,
            keys::VOICE_INSTANT,
            keys::VOICE_NOW,
            keys::VOICE_PROJECT,
            keys::VOICE_ALOUD,
            keys::VOICE_UNHEARD,
            keys::TALK_LOOK,
            keys::TALK_AFTER,
            keys::TALK_ASKED,
            keys::TALK_REMEMBER,
            keys::TALK_DROPPED,
            keys::TALK_TASK_ENDED,
            keys::SYSTEM_WORLD_BLOCK,
            keys::SYSTEM_NOTES_BLOCK,
            keys::SYSTEM_OTHERS_MAC,
            keys::SYSTEM_THEIR_NAME,
            keys::SYSTEM_SIGNED_OUT_MAC,
            keys::SYSTEM_UNAVAILABLE_HEADER,
            keys::SYSTEM_UNAVAILABLE_ENTRY,
            keys::SYSTEM_DELEGATION_HEADER,
            keys::SYSTEM_DELEGATION_ENTRY,
            keys::CORE_MEMORY_BLOCK,
            keys::CORE_MEMORY_BLOCK_EMPTY,
            keys::CORE_MEMORY_SHARED,
            keys::NUDGE_INVALID_JSON,
            keys::NUDGE_REPETITION,
            keys::NUDGE_REDUNDANT_TOOL,
            keys::CARD_BESIDE,
            keys::NUDGE_EMPTY_SEARCH,
            keys::TOOL_NOT_ALLOWED,
            keys::WRITE_SAFETY_BLOCKED,
            keys::TOOL_EXEC_FAILED,
            keys::PERMISSION_DENIED,
            keys::PERMISSION_DECLINED,
            keys::PERMISSION_TIMEOUT,
            keys::DELEGATION_BLOCKED,
            keys::DELEGATION_VALIDATION_FAILED,
            keys::DELEGATION_FAILED,
            keys::EXIT_PLAN_MODE_OUTSIDE_PLAN,
            keys::INVALID_TASK_ARGS,
            keys::FILE_NOT_FOUND_MEMORY,
            keys::FILE_NOT_FOUND_EXHAUSTED,
            keys::READ_IS_DIRECTORY,
            keys::SMART_SEARCH_REDIRECT,
            keys::SMART_SEARCH_REDIRECT_MULTI,
            keys::ASKUSER_CLI_BLOCKED,
            keys::ASKUSER_CANCELLED,
            keys::ASKUSER_TIMEOUT,
            keys::PLAN_SUBMITTED,
            keys::PLAN_UPDATED,
            keys::OBSERVATION_WRAPPER,
            keys::BAILOUT_MALFORMED_OUTPUT,
            keys::BAILOUT_REPETITION_LOOP,
            keys::RESPONSE_FORMAT,
            keys::RESPONSE_FORMAT_NATIVE,
            keys::RESPONSE_FORMAT_NATIVE_ASKUSER_BULLET,
            keys::RESPONSE_FORMAT_NATIVE_PICTURES_BULLET,
            keys::RESPONSE_FORMAT_NATIVE_CONVERSATIONAL,
            keys::RESPONSE_FORMAT_NATIVE_PLAN_MODE,
            keys::RESPONSE_FORMAT_NATIVE_UPDATE_PLAN,
            keys::RESPONSE_FORMAT_NATIVE_RULES_BASE,
            keys::RESPONSE_FORMAT_NATIVE_LEAN,
            keys::PLAN_MODE,
            keys::PLAN_EXECUTE,
            keys::TASK_BOOTSTRAP,
        ];
        for key in all_keys {
            assert!(
                store.get(key).is_some(),
                "Key '{}' not found in prompt store",
                key
            );
        }
    }
}
