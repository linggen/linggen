//! What the engine adds to a memory call a session makes.
//!
//! Memory is an MCP server now, so a model's call goes out over the wire much
//! as it wrote it. Four things about that call are the *host's* to know, and
//! none of them survive a raw pass-through:
//!
//! - **which host is speaking** (`host`) — the caller naming itself, which is
//!   why this belongs on the client and was deliberately not ported into
//!   ling-mem: a daemon that also serves Claude Code and Cursor would
//!   mislabel their rows.
//! - **which session authored a row** (`source_session`) — what makes the
//!   scan pass's skip-by-session idempotency real.
//! - **where the session stands** (`cwd`, `root`, `scope_root`) — request-only
//!   paths the daemon turns into a row's stored `scope` and a search's recall
//!   scope
//!   (`linggen-memory/doc/scope-index-spec.md`). A session bound to a skill
//!   stands in that skill's dir (`~/.linggen/skills/<name>`), which is what
//!   keeps a focused app like CFO to its own rows: app isolation is keyed by
//!   path now, not by a forced `contexts` tag.
//! - **whether a write may overwrite the user's own words.** The daemon
//!   enforces the same floor for every frontend, but it cannot see the one
//!   case the merge law prescribes — that the user just answered an AskUser.
//!
//! This is argument shaping on the client side, not a second memory tool.
//! Nothing here republishes ling-mem's surface: that was the proxy idea the
//! MCP arc considered and dropped, because the plugin ships both servers and
//! two identical `memory_search` tools leave the model picking arbitrarily
//! (`doc/mcp-client-spec.md`).
//!
//! **Which fields get filled is read from the server's own advertised
//! schema, for the operation the call will run**, never from a list of tool
//! names kept here. A folded tool's schema is the union of its operations'
//! fields, so the call's branch is read off memory's catalogue the way the
//! server resolves it (`Catalog::branch_of`, the implicit `op` included):
//! `memory_search` op=semantic takes `scope_root` and op=get does not;
//! `memory_upkeep` op=session_start takes `cwd` and `root`, no other op
//! does. `memory_add` declares `host` and `source_session` (who authored the
//! row); every op that changes a row also declares `writer_host` and
//! `writer_session` (who wrote it last, for the claim on a task). These facts
//! live in memory's catalogue, where they belong, and this file follows
//! them.

use super::Tools;
use crate::engine::look::{look_write_refusal, unsaid_number, UNSAID_NUMBER};
use crate::mcp_client::{qualify, registry, AdvertisedTool, McpRegistry, BUILTIN_MEMORY};
use ling_mem::catalog::{memory::catalog, Branch, View};
use anyhow::Result;
use serde_json::Value;
use std::time::Duration;

/// How long an answered AskUser unlocks user-voice writes. Generous for the
/// ask→resolve flow (always seconds apart), tight enough that a stale ask
/// from earlier work doesn't legitimize an unrelated replace.
const ASK_USER_UNLOCK_WINDOW: Duration = Duration::from_secs(600);

/// The host name stamped on rows this engine writes. Not configurable: it is
/// this program saying which program it is.
const HOST: &str = "linggen";

/// Is this qualified name served by the memory server?
///
/// By the name the server is listed under, not by the tool's own name — a
/// third-party server that happens to advertise a `host` field must never
/// have this engine's session state filled into it. A user entry named
/// `memory` wins over the built-in one (see `mcp_client::config`), and it is
/// still the memory server, so it is still scoped.
/// The advertised tool, if this is one of the memory server's.
///
/// Returns the row rather than a bool because every caller wants it: asking
/// twice meant two lock-and-scan passes and two deep clones of a schema, per
/// memory call the model makes.
fn memory_tool_in(reg: &McpRegistry, qualified: &str) -> Option<AdvertisedTool> {
    reg.advertised_tool(qualified)
        .filter(|t| t.server == BUILTIN_MEMORY)
}

fn foreign_source(session_id: Option<&str>, args: &Value) -> bool {
    args.get("source_session").and_then(Value::as_str).is_some_and(|sid| session_id != Some(sid))
}

/// Fill in what the model could not know, and refuse what it may not do.
///
/// Returns the arguments to put on the wire. Non-memory tools pass through
/// untouched — this is the only place the engine treats one server specially,
/// and it does so for the session state it alone holds.
pub(crate) async fn augment(tools: &Tools, qualified: &str, args: Value) -> Result<Value> {
    augment_in(registry(), tools, qualified, args).await
}

/// [`augment`], the tool and the targets' voices read through `reg`.
async fn augment_in(
    reg: &McpRegistry,
    tools: &Tools,
    qualified: &str,
    mut args: Value,
) -> Result<Value> {
    let Some(tool) = memory_tool_in(reg, qualified) else {
        return Ok(args);
    };
    let takes = Takes::of(&tool, &args);
    look_refuses(tools, &takes, &args).await?;

    // The writing session, so a later scan knows this content is already
    // stored. Only when the model didn't supply one — the dream's promote path
    // carries the ORIGINAL row's session forward, and that must win.
    if takes.stamps("source_session", &args) && !has(&args, "source_session") {
        if let Some(sid) = tools.session_id.clone() {
            set(&mut args, "source_session", Value::String(sid));
        }
    }

    // The caller naming itself.
    if takes.stamps("host", &args) && !has(&args, "host") {
        set(&mut args, "host", Value::String(HOST.to_string()));
    }

    // Where the work is happening: the session cwd (`cwd`, a row's default
    // scope), its root (`root`, what a model's `scope` resolves against) and,
    // on a search, the recall scope (`scope_root` = root; `cwd_scope` on a
    // pre-v2 daemon — only the field the server declares is filled). The
    // daemon owns the rules — which dirs can be a scope, what a root sees —
    // so this only hands it the paths.
    //
    // The model is never asked for these. They are facts about the session,
    // not judgments, and a field the model has to copy by hand is a field that
    // ends up empty — which is the whole store bleeding into every question.
    //
    // Two refusals guard the stamp. A call that names ANOTHER session's row
    // (`source_session` ≠ this session — checked after the fill above, which
    // only ever inserts our own id) is the dream's promote or the scan's
    // backfill carrying the original row's origin: its scope, when it had one,
    // rides in the same call, and this session's paths stamped over the gap
    // would rescope someone else's memory to wherever the dream happened to
    // run. And a session that stands in no project (see [`memory_place`]) is
    // stamped nothing — the dream mission runs at `~/.linggen`, and its own
    // searches must see the whole store.
    let foreign_row = foreign_source(tools.session_id.as_deref(), &args);
    if !foreign_row {
        if let Some(place) = memory_place(tools).await {
            let stamps = [
                ("cwd", &place.cwd),
                ("root", &place.root),
                ("scope_root", &place.root),
                ("cwd_scope", &place.root),
            ];
            for (field, value) in stamps {
                if takes.stamps(field, &args) && wants_project(&args, field) {
                    set(&mut args, field, Value::String(value.clone()));
                }
            }
        }
    }

    stamp_whole_memory(tools, &takes, &mut args);
    stamp_writer(tools, &takes, &mut args);
    attribute_row(tools, &takes, &mut args);
    stamp_dream(tools, &takes, &mut args);
    guard_user_voice_in(reg, tools, &tool.server, takes.field("user_directed"), &mut args).await?;
    Ok(args)
}

/// A look beside a live talk (`engine::look`) changes memory while the
/// talk is open only when her voice's own `remember` ask is open (Hanli
/// 2026-12-21: the text side never keeps what it read in old rows as just
/// said); at a practice place (`Skill::practice`, `memory-scan: false`) the
/// last look after the hang-up needs it too: a sentence said to practise a
/// tense is not a fact about the person. The one place that decides it, for
/// every memory call an engine agent makes; the rule and its words are
/// [`look_write_refusal`] (`engine::look`), which the phone keeps too. A
/// typed turn, a spoken turn of a cascade talk and the after-class turn are
/// no looks, and write as ever. A new row of a look's is also held to what was
/// said in the talk ([`unsaid_number`]).
///
/// A write is read off the call's branch, not the tool's name: every op that
/// changes a row takes the writer stamp (`stamp_writer`). Nothing the model
/// sets passes it: `user_directed` is the model's to type, so it is not read.
async fn look_refuses(tools: &Tools, takes: &Takes<'_>, args: &Value) -> Result<()> {
    let Some(look) = &tools.look else {
        return Ok(());
    };
    if !takes.stamps("writer_session", args) {
        return Ok(());
    }
    let practice = at_a_practice_place(tools).await;
    if let Some(why) = look_write_refusal(look.talk_is_open(), practice, || look.remember_is_open()) {
        anyhow::bail!(why);
    }
    // A new row only: one that changes a kept row may carry its number on.
    let new = !has(args, "id") && !has(args, "replace_ids");
    let row = args.get("content").and_then(Value::as_str).filter(|_| new);
    if row.is_some_and(|row| unsaid_number(row, &look.words())) {
        anyhow::bail!(UNSAID_NUMBER);
    }
    Ok(())
}

/// Whether the running turn's place is an app that declares `memory-scan:
/// false`.
async fn at_a_practice_place(tools: &Tools) -> bool {
    let (Some(manager), Some(skill)) = (tools.get_manager(), tools.place().skill) else {
        return false;
    };
    manager
        .skills
        .reload_one(&skill)
        .await
        .is_some_and(|skill| skill.practice)
}

/// The fields the call that will run takes, as its server advertised them.
enum Takes<'a> {
    /// A folded memory tool: its schema, and the branch the call names.
    Branch(&'a Value, &'static Branch<&'static str>),
    /// A folded memory tool whose call names no branch: the server refuses
    /// it with the form that works, so nothing is filled in.
    Nothing,
    /// A tool memory's catalogue does not fold (an older server's): its own
    /// advertised schema.
    Schema(&'a Value),
}

impl<'a> Takes<'a> {
    fn of(tool: &'a AdvertisedTool, args: &Value) -> Self {
        let cat = catalog();
        if let Some(branch) = cat.branch_of(View::Local, &tool.original, args) {
            return Self::Branch(&tool.input_schema, branch);
        }
        if cat.tools().iter().any(|t| t.name == tool.original) {
            return Self::Nothing;
        }
        Self::Schema(&tool.input_schema)
    }

    /// Whether `field` is one the server shows for this call — never a
    /// field only another operation of the same tool takes, and never a
    /// hidden filter (`from` on a search).
    fn field(&self, field: &str) -> bool {
        match self {
            Self::Branch(schema, branch) => declares(schema, field) && branch.advertises(field),
            Self::Nothing => false,
            Self::Schema(schema) => declares(schema, field),
        }
    }

    /// Whether the call's branch takes `field` at all — advertised or hidden
    /// (the dream's stamp is hidden). An older server's tool takes none of
    /// the hidden fields.
    fn accepts(&self, field: &str) -> bool {
        match self {
            Self::Branch(_, branch) => branch.accepts(field),
            Self::Nothing | Self::Schema(_) => false,
        }
    }

    /// Whether the engine stamps `field` on this call: for a folded tool,
    /// what the catalogue says the host fills (`Branch::host_fills` — the
    /// same reading the plugin's hook is checked against); for an older
    /// server's tool, any field it declares.
    fn stamps(&self, field: &str, args: &Value) -> bool {
        match self {
            Self::Branch(schema, branch) => {
                declares(schema, field) && branch.host_fills(field, args)
            }
            Self::Nothing => false,
            Self::Schema(schema) => declares(schema, field),
        }
    }
}

/// Who is writing, for the claim on a task (`ling_mem` `ops::memory::claim`):
/// this session and this program, on every call that changes a row. The
/// host's to say, never the model's: any value the call carries is removed
/// first. The dream's own calls carry none: it takes no hold and meets none.
fn stamp_writer(tools: &Tools, takes: &Takes, args: &mut Value) {
    for field in ["writer_host", "writer_session"] {
        if let Some(obj) = args.as_object_mut() {
            obj.remove(field);
        }
    }
    if tools.agent_id() == Some(crate::agent_ids::MEMORY_AGENT_ID) {
        return;
    }
    let Some(sid) = tools.session_id.clone() else {
        return;
    };
    if takes.stamps("writer_session", args) {
        set(args, "writer_session", Value::String(sid));
        if takes.stamps("writer_host", args) {
            set(args, "writer_host", Value::String(HOST.to_string()));
        }
    }
}

/// A delegated brief is not the person's words. File such a claim as the
/// agent's row, and leave authorization of changes to user rows to the guard.
fn attribute_row(tools: &Tools, takes: &Takes, args: &mut Value) {
    if !tools.delegated_session || tools.person_spoke {
        return;
    }
    if takes.field("from")
        && args.get("from").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case("user"))
    {
        set(args, "from", Value::String("agent".into()));
    }
    if let Some(obj) = args.as_object_mut() {
        obj.remove("user_directed");
    }
}

/// At an app, the owner's own Ling searches what she searches at home, beside
/// the app's rows; everyone else there the app's rows alone. The engine's to
/// say, never the model's.
fn stamp_whole_memory(tools: &Tools, takes: &Takes, args: &mut Value) {
    if let Some(obj) = args.as_object_mut() {
        obj.remove("whole_memory");
    }
    if tools.whole_memory && takes.accepts("whole_memory") {
        set(args, "whole_memory", Value::Bool(true));
    }
}

/// The dream's warrant for a long-term write (`dream: true`, which the store
/// reads with the person's `user_directed` as the two ways a row is put in
/// `core` or `semantic`). It is the host's to say, never the model's: any
/// value the call carries is removed, and the stamp goes on only for the
/// `memory` agent — internal, run by the memory missions alone, addressed
/// by no person — on a branch that takes the field. Stronger than a flag a
/// model may type, weaker than a process boundary: it stops an agent that
/// follows its instructions, as the `user_directed` floor does.
///
/// With it goes `uncounted` on its searches: the dream's, the scan's and
/// the solve's reading is upkeep, not recall, and a row lives on by being
/// recalled (`ling_mem`'s `ops::recalls`).
fn stamp_dream(tools: &Tools, takes: &Takes, args: &mut Value) {
    let upkeep = tools.agent_id() == Some(crate::agent_ids::MEMORY_AGENT_ID);
    for field in ["dream", "uncounted"] {
        if let Some(obj) = args.as_object_mut() {
            obj.remove(field);
        }
        if upkeep && takes.accepts(field) {
            set(args, field, Value::Bool(true));
        }
    }
}

/// Where a session's memory stands: its cwd (a row's default scope) and its
/// root (git root, a skill's dir, or the cwd itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPlace {
    pub cwd: String,
    pub root: String,
}

/// This session's place: a skill-bound session stands in its skill's dir
/// (`~/.linggen/skills/<name>`) wherever its process cwd is; any other
/// session at its cwd when that is a project. `None` when it stands in no
/// project (`$HOME`, `~/.linggen`, temp).
pub(crate) async fn memory_place(tools: &Tools) -> Option<MemoryPlace> {
    if let Some(dir) = bound_skill_dir(tools).await {
        return place_of(&dir);
    }
    place_of(&tools.cwd())
}

/// The place for a cwd, if it is a project.
pub fn place_of(cwd: &std::path::Path) -> Option<MemoryPlace> {
    let root = memory_root(cwd)?;
    Some(MemoryPlace {
        cwd: cwd.to_string_lossy().to_string(),
        root: root.to_string_lossy().to_string(),
    })
}

/// A project's root for memory: a skill's own dir for anything inside it,
/// else the git root, else the dir itself. `None` when `cwd` is no project.
pub fn memory_root(cwd: &std::path::Path) -> Option<std::path::PathBuf> {
    if !is_project_dir(cwd) {
        return None;
    }
    if let Some(skill) = skill_dir_of(cwd) {
        return Some(skill);
    }
    Some(crate::project_root::find_git_root(cwd).unwrap_or_else(|| cwd.to_path_buf()))
}

/// `~/.linggen/skills/<name>` when `p` is that dir or inside it.
fn skill_dir_of(p: &std::path::Path) -> Option<std::path::PathBuf> {
    let skills = crate::paths::global_skills_dir();
    let first = p.strip_prefix(&skills).ok()?.components().next()?;
    Some(skills.join(first.as_os_str()))
}

/// Is this path a project, as far as memory scoping is concerned? Not the
/// home dir ("no particular work" — a scope there would claim every repo
/// underneath), not the engine's own `~/.linggen` (where every mission runs),
/// not a temp dir. A skill's own dir (`~/.linggen/skills/<name>`) is one: an
/// app's rows live there. Same rule the daemon applies
/// (`memory::scope::is_scope_dir`) and the plugin's hooks rely on.
pub(crate) fn is_project_dir(cwd: &std::path::Path) -> bool {
    if skill_dir_of(cwd).is_some() {
        return true;
    }
    if let Some(home) = dirs::home_dir() {
        if cwd == home || cwd.starts_with(home.join(".linggen")) {
            return false;
        }
    }
    !(cwd.starts_with(std::env::temp_dir())
        || cwd.starts_with("/tmp")
        || cwd.starts_with("/private/tmp")
        || cwd.starts_with("/private/var/folders"))
}

/// Does this call get the session's project stamped into `field`? Never over
/// a value the caller set, and never `cwd` on a row the model marked
/// `global: true` — a row about the person, not this project (the daemon
/// drops any cwd sent with it anyway).
fn wants_project(args: &Value, field: &str) -> bool {
    if has(args, field) {
        return false;
    }
    !(field == "cwd" && args.get("global").and_then(Value::as_bool) == Some(true))
}

/// Does the server accept this field for this tool?
fn declares(schema: &Value, field: &str) -> bool {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|props| props.contains_key(field))
}

fn has(args: &Value, field: &str) -> bool {
    args.get(field).is_some_and(|v| !v.is_null())
}

fn set(args: &mut Value, field: &str, value: Value) {
    if let Some(obj) = args.as_object_mut() {
        obj.insert(field.to_string(), value);
    }
}

/// The dir of the skill the call's place stands in (`Tools::place`), when
/// that skill uses memory (declares `memory-context`). Skills that don't
/// (e.g. Pulse) stand at their session cwd like any other session.
async fn bound_skill_dir(tools: &Tools) -> Option<std::path::PathBuf> {
    let manager = tools.get_manager()?;
    let skill_name = tools.place().skill?;
    let skill = manager.skills.reload_one(&skill_name).await?;
    skill
        .memory_context
        .filter(|c| !c.trim().is_empty())
        .map(|_| crate::paths::global_skills_dir().join(&skill_name))
}

/// Mechanical enforcement of the merge law's user-voice floor: a write that
/// replaces or rewrites `from=user` rows goes through only when (a) the model
/// asserts `user_directed` — the user's current message commanded the change —
/// or (b) an AskUser was answered within [`ASK_USER_UNLOCK_WINDOW`].
/// Everything else is the silent drifted overwrite the protocol forbids.
/// Derived rows (the agent's own notes) pass free.
///
/// The daemon enforces the same floor for every frontend and honours a
/// wire-level `user_directed`. The engine is the authority on its own path:
/// the model's raw assertion is taken off and put back on the wire only when
/// this guard lets it stand — on a write that touches no user row it is the
/// person's "remember this" (what puts a row in `core` or `semantic`), and
/// stands; on a write that does, only when it is authorized, including the
/// AskUser case the daemon cannot see. A call whose branch does not take the
/// flag never carries it.
///
/// Which writes are guarded is read off the **shape of the request**, not the
/// tool's name: `replace_ids` retires rows, and new `content` on an existing
/// `id` rewrites one. A metadata-only edit (tier, scope, summary) changes
/// nothing the row says and stays unguarded.
///
/// Each target's voice is read through `reg`.
async fn guard_user_voice_in(
    reg: &McpRegistry,
    tools: &Tools,
    server: &str,
    takes_flag: bool,
    args: &mut Value,
) -> Result<()> {
    let Some(obj) = args.as_object_mut() else {
        return Ok(());
    };
    // Take off the model's raw assertion — the engine decides what goes on
    // the wire, not the model.
    let asserted = obj
        .remove("user_directed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut targets: Vec<String> = obj
        .get("replace_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if obj.contains_key("content") {
        if let Some(id) = obj.get("id").and_then(Value::as_str) {
            targets.push(id.to_string());
        }
    }
    if targets.is_empty() {
        if asserted && takes_flag {
            obj.insert("user_directed".to_string(), Value::Bool(true));
        }
        return Ok(());
    }
    if asserted || tools.ask_user_recently(ASK_USER_UNLOCK_WINDOW) {
        // Authorized — assert the flag on the wire so the daemon's own floor
        // lets the write through.
        obj.insert("user_directed".to_string(), Value::Bool(true));
        return Ok(());
    }
    // The dream's stamp is on the call (`stamp_dream`, which runs first): the
    // store's warrant decides which of the user's rows the dream may replace
    // (`ops::memory::voice`), and says so when it may not. No second rule
    // here — a pre-flight would block the dream's replace before the store
    // saw it.
    if obj.get("dream").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }

    // Resolve each target's voice: `memory_search` op=get, one row by id.
    // A fetch miss is not the guard's problem — the daemon reports a missing
    // id on the real call, and its own floor still refuses a user-voice
    // write the engine did not authorize.
    let search = qualify(server, "memory_search");
    let mut offending: Vec<String> = Vec::new();
    for id in &targets {
        let get = serde_json::json!({"op": "get", "id": id});
        let Ok(text) = reg.call(&search, get).await else {
            continue;
        };
        let Ok(row) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if row.get("from").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let gist: String = row
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(60)
            .collect();
        offending.push(format!("{id} \"{gist}\""));
    }
    if offending.is_empty() {
        return Ok(());
    }

    anyhow::bail!(
        "BLOCKED by the user-voice merge guard: this write replaces, rewrites or reopens (status=todo or active) rows in the USER'S VOICE (from=user): {}. The user's voice changes only with the user (merge law). Recovery — pick ONE: (1) if the user's CURRENT message states this change as SETTLED — a command (\"update X to Y\", \"forget X\"), a declaration (\"my X is now Y\"), or a commitment (\"from now on, X\") — retry the exact same call with \"user_directed\": true; a hedged reflection (\"X feels about right to me\") does NOT qualify; (2) otherwise call AskUser to let the user choose, then retry after their answer (an answered AskUser unlocks this guard). Do NOT work around it by writing a new row without replace_ids — that creates the drift this guard exists to prevent.",
        offending.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_delegates_brief_is_not_user_voice() {
        let mut tools = Tools::new(std::path::PathBuf::from("/workspace")).unwrap();
        let schema = json!({"properties": {"from": {}}});
        let takes = Takes::Schema(&schema);
        let mut args = json!({"content": "A caller's finding", "from": "user", "user_directed": true});
        let original = args.clone();
        attribute_row(&tools, &takes, &mut args);
        assert_eq!(args, original);

        tools.delegated_session = true;
        attribute_row(&tools, &takes, &mut args);
        assert_eq!(args["from"], "agent");
        assert!(!has(&args, "user_directed"));

        tools.person_spoke = true;
        let mut typed = original.clone();
        attribute_row(&tools, &takes, &mut typed);
        assert_eq!(typed, original);
    }

    /// The folded tools as memory's server publishes them to this engine.
    fn folded(name: &str) -> AdvertisedTool {
        let def = catalog()
            .tools_list(View::Local)
            .into_iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not folded"));
        AdvertisedTool {
            qualified: qualify(BUILTIN_MEMORY, name),
            original: name.to_string(),
            server: BUILTIN_MEMORY.to_string(),
            description: String::new(),
            input_schema: def["inputSchema"].clone(),
        }
    }

    fn stamped(tool: &str, args: Value) -> Vec<&'static str> {
        let tool = folded(tool);
        let takes = Takes::of(&tool, &args);
        ["host", "source_session", "writer_host", "writer_session", "cwd", "root", "scope_root", "cwd_scope"]
            .into_iter()
            .filter(|f| takes.stamps(f, &args))
            .collect()
    }

    /// A folded tool's schema is the union of its operations' fields; what
    /// is filled in is the fields of the operation the call runs.
    #[test]
    fn only_the_running_operations_fields_are_filled() {
        assert_eq!(stamped("memory_search", json!({"query": "q"})), ["scope_root"], "an op-less query is a search");
        assert_eq!(stamped("memory_search", json!({"op": "semantic", "query": "q"})), ["scope_root"]);
        assert_eq!(stamped("memory_search", json!({"op": "list"})), ["scope_root"]);
        assert!(
            stamped("memory_search", json!({"op": "list", "day": "2026-11-01"})).is_empty(),
            "a day's worklist is never narrowed to a place"
        );
        assert!(stamped("memory_search", json!({"op": "get", "id": "a"})).is_empty(), "get takes no place");
        assert!(stamped("memory_search", json!({"id": "a"})).is_empty(), "no branch, nothing filled");
        assert_eq!(
            stamped("memory_add", json!({"content": "x"})),
            ["host", "source_session", "writer_host", "writer_session", "cwd", "root"]
        );
        // An edit re-authors nothing, but it is written by a session: the
        // claim on a task asks who (`ling_mem` `ops::memory::claim`).
        for (tool, args) in [
            ("memory_update", json!({"id": "a"})),
            ("memory_delete", json!({"id": "a"})),
            ("memory_upkeep", json!({"op": "task_commit", "message": "m", "sha": "abcdef1"})),
        ] {
            assert_eq!(stamped(tool, args), ["writer_host", "writer_session"], "{tool}");
        }
        assert_eq!(stamped("memory_upkeep", json!({"op": "session_start"})), ["cwd", "root"]);
        for op in ["days", "harvest_day", "sweep", "chains", "role"] {
            assert!(stamped("memory_upkeep", json!({"op": op})).is_empty(), "{op}");
        }
        // A delegate's search filter `from` is hidden on a search: never
        // rewritten as though it were a row's voice.
        let search = folded("memory_search");
        assert!(!Takes::of(&search, &json!({"query": "q", "from": "user"})).field("from"));
        assert!(Takes::of(&folded("memory_add"), &json!({"content": "x"})).field("from"));
    }

    /// Who wrote is the host's word: a model's own value is removed, this
    /// session's goes on a call that changes a row, and the dream's calls carry none.
    #[test]
    fn the_writer_is_the_engines_word() {
        let mut tools = Tools::new(std::path::PathBuf::from("/workspace")).unwrap();
        tools.set_session_id(Some("session-mine".into()));
        let stamp = |tools: &Tools, name: &str, mut args: Value| {
            let tool = folded(name);
            let asked = args.clone();
            stamp_writer(tools, &Takes::of(&tool, &asked), &mut args);
            args
        };
        let lie = json!({"id": "a", "status": "close", "writer_session": "someone-elses", "writer_host": "codex"});
        assert_eq!(
            stamp(&tools, "memory_update", lie.clone()),
            json!({"id": "a", "status": "close", "writer_session": "session-mine", "writer_host": "linggen"})
        );
        // A call that changes no row is not stamped, and the lie goes too.
        assert_eq!(stamp(&tools, "memory_search", json!({"op": "get", "id": "a", "writer_session": "x"})), json!({"op": "get", "id": "a"}));
        // No session, no stamp: the claim reads such a write as the person's.
        tools.set_session_id(None);
        assert_eq!(stamp(&tools, "memory_update", lie), json!({"id": "a", "status": "close"}));
    }

    /// Only a search takes it, and only the engine says it.
    #[test]
    fn whole_memory_is_the_engines_word() {
        let mut tools = Tools::new(std::path::PathBuf::from("/workspace")).unwrap();
        let stamp = |tools: &Tools, name: &str, mut args: Value| {
            let tool = folded(name);
            let asked = args.clone();
            stamp_whole_memory(tools, &Takes::of(&tool, &asked), &mut args);
            args
        };
        let asked = json!({"query": "q", "whole_memory": true});
        assert_eq!(stamp(&tools, "memory_search", asked.clone()), json!({"query": "q"}));
        tools.whole_memory = true;
        assert_eq!(stamp(&tools, "memory_search", json!({"query": "q"})), asked);
        assert_eq!(stamp(&tools, "memory_add", json!({"content": "c"})), json!({"content": "c"}));
        assert_eq!(stamp(&tools, "memory_search", json!({"op": "get", "id": "a"})), json!({"op": "get", "id": "a"}));
    }

    /// The rule that keeps this file from carrying a list of tool names: a
    /// field is filled only where the server said it takes one.
    #[test]
    fn a_field_the_server_never_declared_is_not_invented() {
        let add = json!({"properties": {"content": {}, "host": {}, "source_session": {}}});
        assert!(declares(&add, "host"));
        assert!(declares(&add, "source_session"));

        // memory_update declares neither — an edit does not re-author a row.
        let update = json!({"properties": {"id": {}, "content": {}, "summary": {}}});
        assert!(!declares(&update, "host"));
        assert!(!declares(&update, "source_session"));
        assert!(declares(&update, "summary"));

        // A tool with no properties at all, and a malformed schema, both say no
        // rather than panicking — a third-party server's schema is not ours.
        assert!(!declares(&json!({"type": "object"}), "host"));
        assert!(!declares(&json!("nonsense"), "host"));
    }

    /// An explicit value the model passed is never overwritten by a default —
    /// the dream's promote path carries the original row's session forward.
    #[test]
    fn an_explicit_value_wins_over_the_default() {
        assert!(has(&json!({"source_session": "abc"}), "source_session"));
        // Null is absence, not a value: models fill optional fields with it.
        assert!(!has(&json!({"source_session": null}), "source_session"));
        assert!(!has(&json!({}), "source_session"));
    }

    /// A row the model marked global is about the person: no project stamp,
    /// though a search from the same session is still scoped.
    #[test]
    fn a_global_row_gets_no_project_stamp() {
        assert!(wants_project(&json!({"content": "x"}), "cwd"));
        assert!(!wants_project(
            &json!({"content": "x", "global": true}),
            "cwd"
        ));
        assert!(wants_project(
            &json!({"content": "x", "global": false}),
            "cwd"
        ));
        assert!(!wants_project(&json!({"cwd": "/elsewhere"}), "cwd"));
        assert!(wants_project(
            &json!({"query": "q", "global": true}),
            "scope_root"
        ));
    }

    /// Guarded writes are recognised by shape, so a renamed or added tool
    /// cannot slip past by not being on a list.
    #[tokio::test]
    async fn a_metadata_only_edit_is_not_a_rewrite() {
        let tools = Tools::new(std::env::temp_dir()).unwrap();

        // Retiring rows and rewriting content are both guarded…
        let mut retire = json!({"content": "x", "replace_ids": ["a"]});
        assert!(guard_user_voice_in(registry(), &tools, "memory", true, &mut retire)
            .await
            .is_ok());
        let mut rewrite = json!({"id": "a", "content": "new words"});
        assert!(guard_user_voice_in(registry(), &tools, "memory", true, &mut rewrite)
            .await
            .is_ok());

        // …while moving a row's tier changes nothing it says. The guard must
        // not even reach for the store here, which is why this passes with no
        // server connected. The person's own flag stays: it is what lets the
        // row rise.
        let mut retier = json!({"id": "a", "tier": "core", "user_directed": true});
        guard_user_voice_in(registry(), &tools, "memory", true, &mut retier)
            .await
            .unwrap();
        assert_eq!(retier["user_directed"], json!(true));
        // A call whose branch does not take the flag never carries it.
        let mut search = json!({"query": "q", "user_directed": true});
        guard_user_voice_in(registry(), &tools, "memory", false, &mut search)
            .await
            .unwrap();
        assert!(search.get("user_directed").is_none());
    }

    /// The dirs a session sits in when it is not in any project must never
    /// become a scope — a row stamped with one is hidden from every
    /// project-scoped search (the dream mission runs at `~/.linggen`).
    #[tokio::test]
    async fn a_cwd_that_is_not_a_project_never_becomes_a_scope() {
        for non_project in [
            std::env::temp_dir(),
            dirs::home_dir().unwrap(),
            dirs::home_dir().unwrap().join(".linggen"),
            dirs::home_dir().unwrap().join(".linggen/missions"),
            crate::paths::global_skills_dir(),
        ] {
            assert!(
                place_of(&non_project).is_none(),
                "{non_project:?} is not a project"
            );
        }

        // A real repo checkout is one, rooted at its git root.
        let here = std::env::current_dir().unwrap();
        let tools = Tools::new(here.join("src")).unwrap();
        let place = memory_place(&tools).await.unwrap();
        assert!(place.cwd.ends_with("/src"));
        assert!(here.starts_with(&place.root));

        // A skill's own dir is one, and is its own root.
        let cfo = crate::paths::global_skills_dir().join("cfo");
        let place = place_of(&cfo.join("data")).unwrap();
        assert_eq!(place.root, cfo.to_string_lossy());
    }

    /// The guard reads each target's voice from a real store, the way the
    /// engine's agents reach it (`memory_search` op=get): a rewrite of the
    /// user's own row is refused by the guard itself, before the store's
    /// floor is ever asked; the agent's own rows pass.
    #[tokio::test]
    async fn the_guard_reads_the_rows_voice_through_the_folded_search() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = ling_mem::hosted::open_quiet_fake(dir.path(), base.clone())
            .await
            .unwrap();
        let app = ling_mem::hosted::router(state)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let reg = McpRegistry::empty();
        let mut cfgs = std::collections::BTreeMap::new();
        cfgs.insert(
            BUILTIN_MEMORY.to_string(),
            crate::mcp_client::McpServerConfig {
                url: Some(format!("{base}/mcp")),
                gated: false,
                ..Default::default()
            },
        );
        reg.connect_all(&cfgs).await;
        let add = |content: &str, from: &str| {
            let args = json!({"content": content, "from": from, "tier": "semantic"});
            let reg = &reg;
            async move {
                let text = reg.call(&qualify(BUILTIN_MEMORY, "memory_add"), args).await.unwrap();
                let added: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
                added["fact"]["id"].as_str().unwrap().to_string()
            }
        };
        let theirs = add("Alex takes green tea", "user").await;
        let mine = add("Alex's kettle is in the left cupboard", "agent").await;
        let tools = Tools::new(std::env::temp_dir()).unwrap();

        let mut replace = json!({"content": "Alex takes black tea", "replace_ids": [theirs]});
        let why = guard_user_voice_in(&reg, &tools, BUILTIN_MEMORY, true, &mut replace)
            .await
            .unwrap_err()
            .to_string();
        assert!(why.starts_with("BLOCKED by the user-voice merge guard"), "{why}");
        assert!(why.contains("Alex takes green tea"), "{why}");
        let mut rewrite = json!({"id": theirs, "content": "Alex takes black tea"});
        let why = guard_user_voice_in(&reg, &tools, BUILTIN_MEMORY, true, &mut rewrite)
            .await
            .unwrap_err()
            .to_string();
        assert!(why.starts_with("BLOCKED by the user-voice merge guard"), "{why}");

        let mut own = json!({"content": "The kettle moved", "replace_ids": [mine]});
        guard_user_voice_in(&reg, &tools, BUILTIN_MEMORY, true, &mut own)
            .await
            .unwrap();
        assert!(own.get("user_directed").is_none(), "{own}");
    }

    /// The dream's promote and the scan's backfill as `agents/memory.md`
    /// writes them run as written: the folded `memory_add` takes every field
    /// (the original row's session, its scope as `cwd`, its time), and a
    /// field the call carries is never filled over.
    #[test]
    fn the_promote_and_backfill_shapes_run_as_written() {
        let promote = json!({"content": "Alex keeps bees", "type": "fact", "from": "user", "tier": "semantic",
            "occurred_at": "2026-11-10T12:00:00Z", "source_session": "sess-original", "cwd": "/work/harbor", "summary": "bees"});
        let backfill = json!({"content": "Alex keeps bees", "type": "fact", "from": "user", "tier": "episodic",
            "occurred_at": "2026-11-10T12:00:00Z", "source_session": "cc-session", "cwd": "/work/harbor"});
        for sent in [promote, backfill] {
            let ran = match catalog().resolve(View::Local, "memory_add", sent.clone()) {
                ling_mem::catalog::Resolved::Call { branch, args } => {
                    assert_eq!(branch.op, "add");
                    args
                }
                ling_mem::catalog::Resolved::Refused(why) => panic!("{sent}: {why}"),
                ling_mem::catalog::Resolved::Unknown | ling_mem::catalog::Resolved::Retired(_) => panic!("memory_add is folded"),
            };
            for field in ["source_session", "cwd", "occurred_at", "from", "tier"] {
                assert_eq!(ran[field], sent[field], "{field}");
            }
            assert!(!wants_project(&sent, "cwd"), "the row's own scope is not stamped over");
            assert!(has(&sent, "source_session"), "the original session is not filled over");
        }
    }

    /// The engine's own agents, missions and prompts call memory by its
    /// folded tools: none of memory's retired tool names (a legacy name that
    /// is no folded tool) is left in them for a model to call into nothing.
    /// The names the engine's side of the door retired (the dream's two
    /// among them) are the door's catalogue's, checked over the same files
    /// by the door's repo check (`repo_check::
    /// no_live_file_names_a_retired_tool_address_or_namespace`) — no list of
    /// them is kept here.
    #[test]
    fn the_engines_own_prompts_name_only_the_folded_tools() {
        let cat = catalog();
        let retired: Vec<&str> = cat.retired().iter().map(|r| r.name).collect();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for dir in ["agents", "missions", "prompts"] {
            collect_text(&root.join(dir), &mut files);
        }
        assert!(files.len() > 5, "found {files:?}");
        let mut stale = Vec::new();
        for path in &files {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            for name in &retired {
                let named = text.match_indices(name).any(|(at, _)| {
                    let next = text[at + name.len()..].chars().next();
                    !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                });
                if named {
                    stale.push(format!("{}: {name}", path.display()));
                }
            }
        }
        assert!(stale.is_empty(), "retired memory tools named: {stale:#?}");
    }

    fn collect_text(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_text(&path, out);
            } else if matches!(path.extension().and_then(|e| e.to_str()), Some("md" | "toml")) {
                out.push(path);
            }
        }
    }

    /// The model's own assertion never reaches the daemon unexamined.
    #[tokio::test]
    async fn the_flag_is_stripped_then_re_asserted_only_when_earned() {
        let tools = Tools::new(std::env::temp_dir()).unwrap();

        let mut claimed = json!({"content": "x", "replace_ids": ["a"], "user_directed": true});
        guard_user_voice_in(registry(), &tools, "memory", true, &mut claimed)
            .await
            .unwrap();
        assert_eq!(claimed["user_directed"], json!(true));

        // Without the assertion the guard has to resolve each target's voice.
        // With no memory server connected every fetch misses, which is not the
        // guard's problem — the daemon reports a missing id on the real call.
        let mut unclaimed = json!({"content": "x", "replace_ids": ["a"]});
        guard_user_voice_in(registry(), &tools, "memory", true, &mut unclaimed)
            .await
            .unwrap();
        assert!(unclaimed.get("user_directed").is_none());
    }

    /// The person's "remember this" is what lets a plain add rise to
    /// long-term; the engine puts the model's assertion back on it (it used
    /// to be stripped unless a user row was touched).
    #[tokio::test]
    async fn a_plain_add_keeps_the_persons_remember_this() {
        let tools = Tools::new(std::env::temp_dir()).unwrap();
        let mut said = json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true});
        guard_user_voice_in(registry(), &tools, "memory", true, &mut said).await.unwrap();
        assert_eq!(said["user_directed"], json!(true));
        let mut unsaid = json!({"content": "Alex keeps bees", "tier": "semantic"});
        guard_user_voice_in(registry(), &tools, "memory", true, &mut unsaid).await.unwrap();
        assert!(unsaid.get("user_directed").is_none());
        // A delegated brief is not the person: its claim is removed first.
        let mut delegate = Tools::new(std::env::temp_dir()).unwrap();
        delegate.delegated_session = true;
        let add_tool = folded("memory_add");
        let takes = Takes::of(&add_tool, &said);
        let mut brief = said.clone();
        attribute_row(&delegate, &takes, &mut brief);
        guard_user_voice_in(registry(), &delegate, "memory", true, &mut brief).await.unwrap();
        assert!(brief.get("user_directed").is_none());
    }

    /// The dream's warrant is the engine's to give, to the memory keeper
    /// alone: a value a model supplies never survives, and the stamp goes
    /// only on the branches that take it.
    #[test]
    fn the_dream_stamp_goes_on_for_the_memory_agent_alone() {
        let as_agent = |id: &str| {
            let mut tools = Tools::new(std::env::temp_dir()).unwrap();
            tools.agent_id = Some(id.to_string());
            tools
        };
        let stamped_add = |tools: &Tools, claimed: Option<bool>| {
            let mut args = json!({"content": "Alex keeps bees", "tier": "semantic"});
            if let Some(c) = claimed {
                args["dream"] = json!(c);
            }
            let add_tool = folded("memory_add");
            let takes = Takes::of(&add_tool, &args);
            stamp_dream(tools, &takes, &mut args);
            args.get("dream").cloned()
        };
        let keeper = as_agent(crate::agent_ids::MEMORY_AGENT_ID);
        assert_eq!(stamped_add(&keeper, None), Some(json!(true)));
        assert_eq!(stamped_add(&keeper, Some(false)), Some(json!(true)));
        for other in ["ling", "yinyue", "some-skill-agent"] {
            let tools = as_agent(other);
            assert_eq!(stamped_add(&tools, None), None, "{other}");
            assert_eq!(stamped_add(&tools, Some(true)), None, "{other} claimed it");
        }
        assert_eq!(stamped_add(&Tools::new(std::env::temp_dir()).unwrap(), Some(true)), None, "no agent");
        // An update takes it; a search, which does not, never carries it.
        let mut update = json!({"id": "a", "tier": "semantic"});
        let update_tool = folded("memory_update");
        let takes = Takes::of(&update_tool, &update);
        stamp_dream(&keeper, &takes, &mut update);
        assert_eq!(update["dream"], json!(true));
        let mut search = json!({"query": "q", "dream": true});
        let search_tool = folded("memory_search");
        let takes = Takes::of(&search_tool, &search);
        stamp_dream(&keeper, &takes, &mut search);
        assert!(search.get("dream").is_none());
        // Its search is upkeep's reading; anyone else's is a recall.
        let mut search = json!({"query": "q"});
        let takes = Takes::of(&search_tool, &search);
        stamp_dream(&keeper, &takes, &mut search);
        assert_eq!(search["uncounted"], json!(true));
        assert!(update.get("uncounted").is_none());
        stamp_dream(&as_agent("ling"), &takes, &mut search);
        assert!(search.get("uncounted").is_none(), "ling claimed it");
    }

    /// The model is never shown the field: the stamp is the host's.
    #[test]
    fn no_model_is_shown_the_dream_field() {
        for tool in ["memory_add", "memory_update"] {
            let props = folded(tool).input_schema["properties"].clone();
            assert!(props.get("dream").is_none(), "{tool} advertises dream");
        }
    }

    /// End to end, through a real store behind memory's own door: the
    /// dream's promotion (the shape `agents/memory.md` writes) IS long-term
    /// when the memory keeper makes it, because the engine stamped it; the
    /// same call from any other agent lands short-term and says so; the
    /// person's own "remember this" goes straight in. This is the test that
    /// fails if the stamp goes missing — and with it every nightly
    /// promotion, silently.
    #[tokio::test]
    async fn a_promotion_is_long_term_only_with_the_engines_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = ling_mem::hosted::open_quiet_fake(dir.path(), base.clone())
            .await
            .unwrap();
        let app = ling_mem::hosted::router(state)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let reg = McpRegistry::empty();
        let mut cfgs = std::collections::BTreeMap::new();
        cfgs.insert(
            BUILTIN_MEMORY.to_string(),
            crate::mcp_client::McpServerConfig {
                url: Some(format!("{base}/mcp")),
                gated: false,
                ..Default::default()
            },
        );
        reg.connect_all(&cfgs).await;
        let add = qualify(BUILTIN_MEMORY, "memory_add");
        let as_agent = |id: &str| {
            let mut tools = Tools::new(std::env::temp_dir()).unwrap();
            tools.agent_id = Some(id.to_string());
            tools
        };
        let write = |agent: &'static str, args: Value| {
            let (reg, add) = (&reg, &add);
            async move {
                let sent = augment_in(reg, &as_agent(agent), add, args).await.unwrap();
                let text = reg.call(add, sent).await.unwrap();
                serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("{text}"))
            }
        };
        // The promote shape: the row's own words, tier semantic.
        let promote = |content: &str| {
            json!({"content": content, "type": "fact", "from": "user", "tier": "semantic",
                "occurred_at": "2026-11-10T12:00:00Z"})
        };

        let kept = write(crate::agent_ids::MEMORY_AGENT_ID, promote("Alex keeps bees")).await;
        assert_eq!(kept["fact"]["tier"], "semantic", "{kept}");
        assert!(kept.get("placed").is_none(), "{kept}");

        // A go-ahead from any other agent, in the user's words: short-term.
        let go = write("ling", promote("Go ahead with 3.0 at the current price")).await;
        assert_eq!(go["fact"]["tier"], "episodic", "{go}");
        let line = go["placed"].as_str().unwrap();
        assert!(line.starts_with("episodic: "), "{line}");
        assert!(!line.contains("user_directed"), "the answer teaches no retry flag: {line}");
        // A claim of the dream's warrant by a model is removed.
        let mut claim = promote("Alex's rent is due on the first");
        claim["dream"] = json!(true);
        let claimed = write("ling", claim).await;
        assert_eq!(claimed["fact"]["tier"], "episodic", "{claimed}");

        // The person's "remember this": straight in, from any agent.
        let mut told = promote("Alex's dog is called Mochi");
        told["user_directed"] = json!(true);
        let told = write("ling", told).await;
        assert_eq!(told["fact"]["tier"], "semantic", "{told}");
    }

    /// End to end through the engine's own pre-flight and a real store: the
    /// dream replaces one of the person's plain long-term rows (the engine
    /// adds no rule of its own; the store's warrant decides), is refused a
    /// standing rule with the line that has it say its doubt there, says it
    /// (one line under his words, no word of them changed), and an ordinary
    /// agent is still stopped by the engine's guard. This is the
    /// test that fails if the pre-flight blocks the dream before the store
    /// sees it.
    #[tokio::test]
    async fn the_dream_replaces_his_plain_rows_and_is_refused_his_rules() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = ling_mem::hosted::open_quiet_fake(dir.path(), base.clone())
            .await
            .unwrap();
        let app = ling_mem::hosted::router(state)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let reg = McpRegistry::empty();
        let mut cfgs = std::collections::BTreeMap::new();
        cfgs.insert(
            BUILTIN_MEMORY.to_string(),
            crate::mcp_client::McpServerConfig {
                url: Some(format!("{base}/mcp")),
                gated: false,
                ..Default::default()
            },
        );
        reg.connect_all(&cfgs).await;
        let add = qualify(BUILTIN_MEMORY, "memory_add");
        let as_agent = |id: &str| {
            let mut tools = Tools::new(std::env::temp_dir()).unwrap();
            tools.agent_id = Some(id.to_string());
            tools
        };
        let write = |agent: &'static str, args: Value| {
            let (reg, add) = (&reg, &add);
            async move {
                let sent = augment_in(reg, &as_agent(agent), add, args).await?;
                let text = match reg.call(add, sent).await {
                    Ok(text) => text,
                    Err(e) => return Ok(json!({"refused": format!("{e:#}")})),
                };
                Ok::<Value, anyhow::Error>(
                    serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({"refused": text})),
                )
            }
        };
        let dream = crate::agent_ids::MEMORY_AGENT_ID;
        let his = |content: &str, extra: Value| {
            let mut args = json!({"content": content, "from": "user", "tier": "semantic", "user_directed": true});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            args
        };
        let plain = write("ling", his("Ship 3.0 in December", json!({}))).await.unwrap();
        // A standing rule is one with an index line (the dream's call may fill it).
        let rule = write(dream, his("Always run the tests first", json!({"summary": "tests first"}))).await.unwrap();
        assert_eq!(rule["fact"]["summary"], "tests first", "{rule}");
        let (plain, rule) = (plain["fact"]["id"].clone(), rule["fact"]["id"].clone());
        assert_eq!(plain.is_string() && rule.is_string(), true);

        // Any other agent: the engine's guard stops the replace.
        let blocked = write(
            "ling",
            json!({"content": "Ship 3.0 in January", "from": "agent", "replace_ids": [plain]}),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(blocked.contains("BLOCKED by the user-voice merge guard"), "{blocked}");

        // The standing rule: refused by the store, in the dream's own words.
        let refused = write(
            dream,
            json!({"content": "Run the tests second", "from": "agent", "tier": "semantic", "replace_ids": [rule]}),
        )
        .await
        .unwrap();
        let text = refused.to_string();
        assert!(text.contains("NOT FOR THE DREAM"), "{text}");

        // Its doubt, on the rule itself; another agent may not add one.
        let update = qualify(BUILTIN_MEMORY, "memory_update");
        let doubt = json!({"id": rule, "status": "todo", "log_line": "still first? a newer note says last"});
        let sent = augment_in(&reg, &as_agent("ling"), &update, doubt.clone()).await.unwrap();
        let said = reg.call(&update, sent).await.unwrap_or_else(|e| format!("{e:#}"));
        assert!(said.contains("BLOCKED by the user-voice merge guard"), "{said}");
        let sent = augment_in(&reg, &as_agent(dream), &update, doubt).await.unwrap();
        let answer: Value = serde_json::from_str(&reg.call(&update, sent).await.unwrap()).unwrap();
        assert_eq!(answer["status"], "todo", "{answer}");
        let read = qualify(BUILTIN_MEMORY, "memory_search");
        let row: Value = serde_json::from_str(&reg.call(&read, json!({"op": "get", "id": rule})).await.unwrap()).unwrap();
        let content = row["content"].as_str().unwrap();
        assert!(content.starts_with("Always run the tests first\n["), "{content}");
        assert!(content.ends_with("] still first? a newer note says last"), "{content}");

        // The plain row: replaced, his row archived.
        let replaced = write(
            dream,
            json!({"content": "3.0 shipped on 2026-12-02 (was, 2026-11-20: ship 3.0 in December)",
                "from": "agent", "tier": "semantic", "replace_ids": [plain]}),
        )
        .await
        .unwrap();
        assert_eq!(replaced["replaced"], json!([plain]), "{replaced}");
    }
}
