//! Built-in core memory — `tier=core` rows, pulled from the user's memory
//! store (`session_start`) and injected into every owner session, with —
//! for a session that stands in a project — the scope candidates line and
//! the index (the summaries of the rows filed at the session dir or a parent;
//! `linggen-memory/doc/scope-index-spec.md`). Everything else surfaces by
//! subject through per-turn recall.
//!
//! Per `doc/memory-spec.md` § Tiers, the core tier lives as rows in the
//! `semantic` LanceDB table, not as files on disk. The engine reads
//! them in-process from the store it hosts (`memory_host`) — the same
//! store every memory surface reads, reached here as a program rather
//! than as a tool call — and renders the bodies as a bullet list for
//! the prompt template. Promotion in and out of the core tier happens
//! through ordinary memory writes (`memory_add` with `tier: "core"`)
//! and the dashboard — there is no second markdown substrate to keep
//! in sync.

use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::Duration;

/// Upper bound on rows pulled into the system prompt. Core is meant to
/// be tiny (a handful of universals); the cap keeps a runaway tag from
/// silently inflating every prompt.
const CORE_LIMIT: usize = 200;

/// Wall-clock cap on the core list call. `load_core` runs on every
/// stable-prompt build (per session start / rebuild), so a hung daemon
/// — e.g. ling-mem holding a LanceDB lock during an encoder run —
/// would freeze the whole engine loop before the model request ever
/// fires. The cap means "no core injected this turn" instead of "agent
/// stuck indefinitely". 2s is generous for a localhost JSON list call
/// yet still bounds the worst case.
const LOAD_CORE_TIMEOUT: Duration = Duration::from_secs(2);

/// Pre-rendered core memory block. `facts` is the markdown body the
/// prompt template inlines verbatim — a bullet list of `tier=core` row
/// contents, newest first.
pub(crate) struct CoreContent {
    pub facts: String,
}

#[derive(Deserialize)]
struct CoreRow {
    content: String,
    /// Row id — surfaced in the rendered line so the agent can act on
    /// duplicates / conflicts directly (`ling-mem delete <id>`,
    /// `memory_add({replace_ids:[<id>], ...})`). Without this, the
    /// agent sees content-only bullets and has to round-trip through
    /// `memory_search` just to learn the ids. Optional so a
    /// malformed row degrades to a content-only line instead of failing
    /// to parse the whole batch.
    #[serde(default)]
    id: Option<String>,
    #[serde(default, rename = "type")]
    row_type: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

/// Said under the core rows when there are ≥2 of them: what to do with a
/// row that is wrong. Memory's words (`ling_mem::reminders`), the same a
/// turn's recall says under its rows on every host.
fn reconcile_footer() -> String {
    format!("\n\n{}", ling_mem::reminders::RECONCILE_NOTE)
}

/// What an owner session standing in `cwd` asks for. In a project, its cwd
/// and root (the project's index). Anywhere else (home, `~/.linggen`, temp)
/// the cwd alone: memory answers with the global index and what the person
/// left unsettled (Hanli 2026-12-18 「否则集成全局的索引」).
/// In Ling's own talk (`own_talk`) no open task is named.
fn owner_start_args(cwd: &std::path::Path, own_talk: bool) -> serde_json::Value {
    let mut args = serde_json::json!({"verb": "session_start", "core": true, "tasks": !own_talk});
    if let Some(p) = crate::engine::tools::place_of(cwd) {
        args["cwd"] = serde_json::json!(p.cwd);
        args["root"] = serde_json::json!(p.root);
    } else {
        // Standing in no project (home, `~/.linggen`, temp): the cwd alone,
        // so memory answers with the global index and the open tasks.
        args["cwd"] = serde_json::json!(cwd);
    }
    args
}

/// What a `session_start` call produced for an owner session: the rendered
/// memory block for the system prompt, the `[memory-start core=N index=M]`
/// note for the UI chip, and whether the store actually answered (false on
/// timeout or unreachable store, so callers know not to memoize the fallback).
#[derive(Clone)]
pub struct OwnerMemory {
    pub block: String,
    pub start_note: Option<String>,
    pub answered: bool,
}

/// An owner session's memory section, for a session standing in `cwd`:
/// core (or the empty-store bootstrap when there is none), then the shared
/// tail, then the task rules — the same text the plugin keeps in the other
/// agents' rules files (`ling_mem::reminders::RULES_TEXT`; Linggen's reader of
/// those files leaves that block out, `instruction_files`), and in Ling's own
/// talk when a task comes up there (`reminders::TALK_TASKS`).
/// Returned with it: the `[memory-start core=N index=M]`
/// chip note built from the same `session_start` answer (`UI: MemoryStartMessage.tsx`
/// reads the header). `start_note` is `None` when memory gave no block.
pub fn owner_block_with_note(
    store: &crate::prompts::PromptStore,
    cwd: &std::path::Path,
    own_talk: bool,
) -> OwnerMemory {
    let fetched = fetch(owner_start_args(cwd, own_talk), LOAD_CORE_TIMEOUT);
    let mut mem = owner_memory_from_fetched(store, fetched, load_core_rows_only);
    if own_talk {
        mem.block.push_str("\n\n");
        mem.block.push_str(ling_mem::reminders::TALK_TASKS);
    }
    mem
}

fn owner_memory_from_fetched(
    store: &crate::prompts::PromptStore,
    fetched: Option<Result<serde_json::Value, String>>,
    rows_only: impl FnOnce() -> Option<CoreContent>,
) -> OwnerMemory {
    use crate::prompts::keys;
    let start_note = match &fetched {
        Some(Ok(value)) => start_note_of(value),
        _ => None,
    };
    let fetched_ok = matches!(&fetched, Some(Ok(_)));
    let resolved = resolve_session_start(fetched, true, rows_only);
    let answered = fetched_ok || resolved.as_ref().is_some_and(|c| c.facts != CORE_NOT_LOADED);
    let head = match resolved {
        Some(c) => store.render_or_fallback(keys::CORE_MEMORY_BLOCK, &[("core_facts", &c.facts)]),
        None => store.render_or_fallback(keys::CORE_MEMORY_BLOCK_EMPTY, &[]),
    };
    let block = format!(
        "{head}{}\n\n{}\n{}",
        store.render_or_fallback(keys::CORE_MEMORY_SHARED, &[]),
        ling_mem::reminders::RULES_TEXT,
        ling_mem::reminders::PERSON_GOES_ON
    );
    OwnerMemory { block, start_note, answered }
}

fn start_note_of(value: &serde_json::Value) -> Option<String> {
    let count = |k: &str| value.get(k).and_then(|v| v.as_array()).map_or(0, Vec::len);
    let text = session_block(value)?.facts;
    Some(format!(
        "[memory-start core={} index={}]\n{text}",
        count("core"),
        count("index")
    ))
}

/// What an app's session loads: core (when `core`) and the index of the
/// app's own dir (given its `place`) — read-only, so without the scope line
/// or the reconcile footer, which speak to memory tools it doesn't have.
/// Nothing from any other project or app.
pub(crate) fn load_app_start(
    place: Option<&crate::engine::tools::MemoryPlace>,
    core: bool,
) -> Option<String> {
    if !core && place.is_none() {
        return None;
    }
    let mut args = serde_json::json!({"verb": "session_start", "core": core});
    if let Some(p) = place {
        args["cwd"] = serde_json::json!(p.cwd);
        args["root"] = serde_json::json!(p.root);
    }
    app_block(&fetch(args, LOAD_CORE_TIMEOUT)?.ok()?)
}

/// The core and index parts of a `session_start` answer, joined.
fn app_block(value: &serde_json::Value) -> Option<String> {
    let part = |k: &str| value.get(k).and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    let text = [part("core_block"), part("index_block")]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then_some(text)
}

/// Said in place of core when the daemon answered too late. A timeout is
/// not an empty store: rendering the empty-store bootstrap would tell the
/// model core has no rows and to start saving them. The prompt is rebuilt
/// every turn, so the next turn carries the real block.
pub(crate) const CORE_NOT_LOADED: &str = "The profile did not load in time for this turn (the memory store was busy or still starting). It is not empty — it loads again next turn. Do not add profile rows to fill the gap.";

/// What a `session_start` answer becomes. `None` = no answer in time: a
/// session that asked for core says so ([`CORE_NOT_LOADED`]); one that
/// asked for its index alone loads nothing. An error answer is an older
/// daemon: core falls back to the row list.
fn resolve_session_start(
    fetched: Option<Result<serde_json::Value, String>>,
    core: bool,
    rows_only: impl FnOnce() -> Option<CoreContent>,
) -> Option<CoreContent> {
    match fetched {
        Some(Ok(value)) => session_block(&value),
        Some(Err(_)) if core => rows_only(),
        None if core => Some(CoreContent {
            facts: CORE_NOT_LOADED.to_string(),
        }),
        _ => None,
    }
}

/// The daemon's rendered block, with the reconcile footer when there is
/// more than one row to reconcile.
fn session_block(value: &serde_json::Value) -> Option<CoreContent> {
    let block = value.get("block")?.as_str()?.trim();
    if block.is_empty() {
        return None;
    }
    let rows = value
        .get("core")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    let facts = if rows > 1 {
        format!("{block}{}", reconcile_footer())
    } else {
        block.to_string()
    };
    Some(CoreContent { facts })
}

/// The pre-1.9 path: `tier=core` rows only, rendered here.
fn load_core_rows_only() -> Option<CoreContent> {
    let rows = fetch_core_rows(LOAD_CORE_TIMEOUT)?;
    if rows.is_empty() {
        return None;
    }

    let bullets = rows.iter().map(render_row).collect::<Vec<_>>().join("\n");
    let facts = if rows.len() > 1 {
        format!("{bullets}{}", reconcile_footer())
    } else {
        bullets
    };
    Some(CoreContent { facts })
}

/// The user's name, as core memory states it — core is the one authority
/// for who the user is, so every surface that labels their messages reads
/// it from here. Deterministic extraction, no model in the loop: a row
/// saying "…name is X" or 「用户叫X」 wins, X in any script; else the identity
/// row shape "X — …". `None` until the name is genuinely in core — callers
/// show nothing rather than a placeholder.
pub fn user_name_from_core() -> Option<String> {
    let rows = fetch_core_rows(LOAD_CORE_TIMEOUT)?;
    user_name_from_rows(&rows)
}

/// One word of any script: letters with their marks and digits, joined
/// inside by an apostrophe, a hyphen or a middle dot (O'Brien, 阿凡·提).
const NAME_WORD: &str = r"[\p{L}\p{M}\p{N}]+(?:['’·・-][\p{L}\p{M}\p{N}]+)*";

/// The explicit statements, tried in this order on every row.
static NAME_STATED: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // "The user's name is X", "call them X": the shape Yinyue's onboarding writes.
        // Another's name is no name of theirs: `whose` is read, "her daughter's name is Mia" is not.
        r"(?i:(?:(?P<whose>\S+)['’]s (?:\w+ )?)?name is|call them|call me|be called|goes by) ",
        // 「用户叫X」「用户的名字是X」「我叫X」, at the head of a clause: 「她女儿名叫X」 names someone else.
        r"(?:^|[\s，。；、,.;])(?:用户|我|本人)(?:的?(?:中文名|名字|姓名|全名|名)\s*(?:叫做|叫作|叫|是|为|：|:)|叫做|叫作|叫)\s*",
        // 「请叫我X」「希望别人叫他X」.
        r"(?:请|希望|喜欢)[^，。；,.;\n]{0,8}?(?:称呼|称|叫)(?:用户|我|他|她|TA)(?:为|作|做)?\s*",
    ]
    .iter()
    .map(|said| Regex::new(&format!(r#"{said}["“「]?(?P<name>{NAME_WORD})"#)).expect("name statement"))
    .collect()
});

fn user_name_from_rows(rows: &[CoreRow]) -> Option<String> {
    for r in rows {
        for said in NAME_STATED.iter() {
            let named = said
                .captures_iter(&r.content)
                .filter(|c| c.name("whose").is_none_or(|w| matches!(w.as_str().to_lowercase().as_str(), "user" | "person" | "owner")))
                .map(|c| c["name"].to_string());
            if let Some(name) = named.into_iter().find(|n| is_name_shaped(n)) {
                return Some(name);
            }
        }
    }
    // The identity-dash row: "Alex — sole founder …". Only a capital tells a
    // name from a word there, so a script without capitals (「早起 — 每天六点」)
    // is not read. Agent names are not the user, however their rows are phrased.
    for r in rows {
        if let Some((head, _)) = r.content.trim().split_once(" — ") {
            let capital = head.chars().next().is_some_and(char::is_uppercase);
            if capital && is_name_shaped(head) && !matches!(head, "Yinyue" | "Ling") {
                return Some(head.to_string());
            }
        }
    }
    None
}

/// What a name looks like: one word ([`NAME_WORD`]) that begins with a letter,
/// a capital where the script has them ("name is unknown" is none). Han runs
/// on without spaces, so more than four characters is a sentence.
fn is_name_shaped(s: &str) -> bool {
    static WHOLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!("^{NAME_WORD}$")).expect("name word"));
    static HAN_RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Han}{5}").expect("han run"));
    s.chars().count() <= 24
        && s.chars().next().is_some_and(|c| c.is_alphabetic() && !c.is_lowercase())
        && WHOLE.is_match(s)
        && !HAN_RUN.is_match(s)
}

/// `- (type, host, YYYY-MM-DD, id=<id>): content` — matches the line
/// shape `recall.sh` prints, so a row reads the same in linggen's core
/// block and in CC's recall context.
fn render_row(r: &CoreRow) -> String {
    let row_type = r.row_type.as_deref().unwrap_or("fact");
    let host = r.host.as_deref().unwrap_or("unknown");
    let date = r
        .created_at
        .as_deref()
        .map(|s| &s[..s.len().min(10)])
        .unwrap_or("");
    let content = r.content.trim();
    match r.id.as_deref() {
        Some(id) => format!("- ({row_type}, {host}, {date}, id={id}): {content}"),
        None => format!("- ({row_type}, {host}, {date}): {content}"),
    }
}

/// List `tier=core` rows, bounded by `timeout`.
fn fetch_core_rows(timeout: Duration) -> Option<Vec<CoreRow>> {
    let args = serde_json::json!({"verb": "list", "tier": "core", "limit": CORE_LIMIT});
    let value = fetch(args, timeout)?.ok()?;
    parse_rows(&value)
}

/// One memory call as the owner, bounded by `timeout` (`memory_http`'s
/// blocking form: the verb runs on memory's runtime while prompt assembly,
/// which is sync, waits). On timeout the engine proceeds with no core
/// injected this turn and the verb finishes on memory's runtime.
///
/// `None` = no answer in time; `Some(Err)` = memory answered with an
/// error (e.g. an older store without this verb), or there is none here.
fn fetch(
    args: serde_json::Value,
    timeout: Duration,
) -> Option<Result<serde_json::Value, String>> {
    let answer = crate::engine::tools::memory_http::call_memory_blocking(
        ling_mem::Who::Owner,
        "core block",
        args,
        timeout,
    );
    let Some(answer) = answer else {
        tracing::warn!(
            ?timeout,
            "core block over ling-mem HTTP timed out; core not loaded this turn"
        );
        return None;
    };
    if let Err(e) = &answer {
        tracing::debug!(error = %e, "core block over ling-mem HTTP failed");
    }
    Some(answer.map_err(|e| e.to_string()))
}

/// Parse the daemon's list payload (a JSON array of rows). A malformed
/// row degrades to a skipped line instead of blanking the whole core.
fn parse_rows(value: &serde_json::Value) -> Option<Vec<CoreRow>> {
    let arr = value.as_array()?;
    let rows = arr
        .iter()
        .filter_map(|v| match serde_json::from_value::<CoreRow>(v.clone()) {
            Ok(row) => Some(row),
            Err(e) => {
                tracing::debug!(error = %e, "skipping malformed ling-mem row");
                None
            }
        })
        .collect();
    Some(rows)
}

#[cfg(test)]
mod tests {
    /// A session standing in no project (a temp folder) is still sent its
    /// cwd, so memory answers with the global index and the open tasks.
    #[test]
    fn a_session_outside_any_project_still_names_its_cwd() {
        let args = super::owner_start_args(&std::env::temp_dir(), false);
        assert!(args["cwd"].is_string(), "{args}");
        assert!(args.get("root").is_none(), "{args}");
    }

    #[test]
    fn the_start_note_counts_core_and_index_and_carries_the_block() {
        let v = serde_json::json!({"block": "- a\n- b", "core": [{}, {}], "index": [{}]});
        let note = super::start_note_of(&v).unwrap();
        assert!(note.starts_with("[memory-start core=2 index=1]\n- a\n- b"), "{note}");
        assert!(super::start_note_of(&serde_json::json!({"block": ""})).is_none());
    }

    #[test]
    fn owner_memory_from_fetched_builds_block_and_start_note_together() {
        let store = crate::prompts::PromptStore::load(None);
        let v = serde_json::json!({
            "block": "## Profile\n- Alex (id=a)",
            "core": [{"id": "a"}],
            "index": [{"id": "i1"}, {"id": "i2"}],
        });
        let built = super::owner_memory_from_fetched(&store, Some(Ok(v)), || None);
        assert!(built.answered);
        let note = built.start_note.expect("start_note present");
        assert_eq!(note, "[memory-start core=1 index=2]\n## Profile\n- Alex (id=a)");
        assert!(built.block.contains("## Profile\n- Alex (id=a)"));
        assert!(built.block.ends_with(ling_mem::reminders::PERSON_GOES_ON), "after the task rules");

        // Empty store still answered cleanly (cacheable), with no start_note chip.
        let empty = super::owner_memory_from_fetched(
            &store,
            Some(Ok(serde_json::json!({"block": "", "core": [], "index": []}))),
            || None,
        );
        assert!(empty.answered);
        assert!(empty.start_note.is_none());

        // Timeout produces CORE_NOT_LOADED and is not cacheable so the next turn retries.
        let timed_out = super::owner_memory_from_fetched(&store, None, || None);
        assert!(!timed_out.answered);
        assert!(timed_out.start_note.is_none());
        assert!(timed_out.block.contains(super::CORE_NOT_LOADED));

        // Unreachable store (Err + no fallback rows) is not cacheable either.
        let unreachable = super::owner_memory_from_fetched(&store, Some(Err("down".into())), || None);
        assert!(!unreachable.answered);
        assert!(unreachable.start_note.is_none());
    }


    /// An app's session takes core and its own index only: no scope line,
    /// no reconcile footer — it has no memory tools to act on them.
    #[test]
    fn an_app_start_is_core_and_its_own_index_alone() {
        let v = serde_json::json!({
            "core_block": "## Core\n- a",
            "index_block": "## Index — app\n- b",
            "candidates_line": "Memory scopes here: app",
            "block": "everything",
        });
        assert_eq!(app_block(&v).as_deref(), Some("## Core\n- a\n\n## Index — app\n- b"));
        assert_eq!(app_block(&serde_json::json!({"core_block": "", "index_block": ""})), None);
        assert_eq!(load_app_start(None, false), None, "no core, no app: nothing asked");
    }
    use super::*;

    #[test]
    fn session_block_takes_the_daemons_block_and_adds_the_footer() {
        let value = serde_json::json!({
            "core": [{"id": "a", "content": "Alex"}, {"id": "b", "content": "Lives in Toronto"}],
            "block": "## Profile — who the user is\n\n- Alex (id=a)\n- Lives in Toronto (id=b)",
        });
        let c = session_block(&value).unwrap();
        assert!(c.facts.starts_with("## Profile"));
        assert!(c.facts.contains("- Lives in Toronto (id=b)"));
        assert!(c.facts.ends_with(&reconcile_footer()));

        // One row: nothing to reconcile against.
        let one = serde_json::json!({"core": [{"id": "a"}], "block": "- Alex (id=a)"});
        assert_eq!(session_block(&one).unwrap().facts, "- Alex (id=a)");

        // An empty store injects nothing.
        let empty = serde_json::json!({"core": [], "block": ""});
        assert!(session_block(&empty).is_none());
    }

    /// A daemon too slow to answer is not an empty store: the session that
    /// asked for core is told it did not load, never the empty-store
    /// bootstrap; an index-only session loads nothing.
    #[test]
    fn a_timeout_is_not_an_empty_store() {
        let c = resolve_session_start(None, true, || panic!("no fallback on a timeout")).unwrap();
        assert_eq!(c.facts, CORE_NOT_LOADED);
        assert!(resolve_session_start(None, false, || None).is_none());

        // An answer renders as before; an error (older daemon) falls back.
        let value = serde_json::json!({"core": [{"id": "a"}], "block": "- Alex (id=a)"});
        let c = resolve_session_start(Some(Ok(value)), true, || None).unwrap();
        assert_eq!(c.facts, "- Alex (id=a)");
        let fell_back = resolve_session_start(Some(Err("404".into())), true, || {
            Some(CoreContent {
                facts: "rows".into(),
            })
        });
        assert_eq!(fell_back.unwrap().facts, "rows");
        assert!(resolve_session_start(Some(Err("404".into())), false, || None).is_none());
    }

    #[test]
    fn parses_list_payload() {
        let value = serde_json::json!([
            {"content": "I'm a founder"},
            {"content": "Prefer terse replies"},
        ]);
        let rows = parse_rows(&value).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content, "I'm a founder");
        assert_eq!(rows[1].content, "Prefer terse replies");
    }

    #[test]
    fn empty_payload_returns_empty_rows() {
        let rows = parse_rows(&serde_json::json!([])).unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn malformed_rows_are_skipped_not_fatal() {
        let value = serde_json::json!([
            {"content": "keep me"},
            {"no_content_field": true},
            {"content": "and me"},
        ]);
        let rows = parse_rows(&value).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content, "keep me");
        assert_eq!(rows[1].content, "and me");
    }

    #[test]
    fn non_array_payload_returns_none() {
        assert!(parse_rows(&serde_json::json!({"ok": true})).is_none());
    }

    fn row(content: &str) -> CoreRow {
        CoreRow {
            content: content.to_string(),
            id: None,
            row_type: None,
            host: None,
            created_at: None,
        }
    }

    #[test]
    fn name_from_explicit_statement() {
        let rows = [row("The user's name is Wei; they run a bakery.")];
        assert_eq!(user_name_from_rows(&rows).as_deref(), Some("Wei"));
    }

    #[test]
    fn name_from_a_preference_to_be_called() {
        let rows = [row("User prefers to be called Alex.")];
        assert_eq!(user_name_from_rows(&rows).as_deref(), Some("Alex"));
    }

    #[test]
    fn name_from_identity_dash_row() {
        let rows = [
            row("Prefers terse replies over long ones."),
            row("Alex — sole founder and developer of Linggen; the builder."),
        ];
        assert_eq!(user_name_from_rows(&rows).as_deref(), Some("Alex"));
    }

    #[test]
    fn agent_identity_rows_are_not_the_user() {
        let rows = [row("Yinyue — pet and assistant agent on the phone.")];
        assert_eq!(user_name_from_rows(&rows), None);
    }

    #[test]
    fn prose_dash_rows_do_not_look_like_names() {
        let rows = [row(
            "Alex is in the ATLANTIC time zone (ADT/AST, UTC-3 in summer) — NOT Eastern.",
        )];
        assert_eq!(user_name_from_rows(&rows), None);
    }

    /// Text whose lower-case form is longer than itself (`İ` folds to two
    /// chars) still yields the right name, and never a panic.
    #[test]
    fn name_after_text_whose_case_folding_changes_length() {
        let rows = [row("İİ name is Wei")];
        assert_eq!(user_name_from_rows(&rows).as_deref(), Some("Wei"));
        let rows = [row("İİİİİİİİİİİİ name is Wei")];
        assert_eq!(user_name_from_rows(&rows).as_deref(), Some("Wei"));
    }

    /// A name in any script is read whole, from a row in either language.
    #[test]
    fn a_name_in_any_script_is_read() {
        for (said, name) in [
            ("The user's name is 沈芒", "沈芒"),
            ("The user's name is 沈芒.", "沈芒"),
            ("The user's name is Shen (沈芒).", "Shen"),
            ("The user's name is \"沈芒\"; first-year student", "沈芒"),
            ("用户叫沈芒", "沈芒"),
            ("用户叫沈芒，大一学生。", "沈芒"),
            ("用户的名字是沈芒。", "沈芒"),
            ("大一学生。用户的姓名：沈芒", "沈芒"),
            ("用户叫 Alex。", "Alex"),
            ("我叫「沈芒」。", "沈芒"),
            ("希望别人叫他小芒。", "小芒"),
            ("The user's name is Мария.", "Мария"),
            ("The user's name is 김민준.", "김민준"),
            ("The user's name is さくら.", "さくら"),
            ("The user's name is अमित.", "अमित"),
            ("The user's name is O'Brien.", "O'Brien"),
        ] {
            assert_eq!(user_name_from_rows(&[row(said)]).as_deref(), Some(name), "{said}");
        }
    }

    /// Words that are not the person's name leave the placeholder.
    #[test]
    fn what_is_no_name_is_not_read_as_one() {
        for said in [
            "The user's name is unknown.",
            "The user has a daughter; her daughter's name is Mia.",
            "The user's cat's name is 旺财.",
            "用户叫沈芒是因为外婆喜欢这个字",
            "用户的女儿名叫小雨。",
            "狗的名字叫旺财。",
            "早起 — 每天六点。",
            "用户是大一学生。",
        ] {
            assert_eq!(user_name_from_rows(&[row(said)]), None, "{said}");
        }
    }

    #[test]
    fn no_name_row_means_none() {
        assert_eq!(user_name_from_rows(&[row("Enjoys hiking.")]), None);
    }
}
