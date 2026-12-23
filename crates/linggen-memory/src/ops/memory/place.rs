//! Where a written row lands: its tier and its scope (`add`, `add_batch` and
//! `update` share these rules).

use crate::error::MemError;
use crate::memory::Memory as Row;
use crate::memory::{MemoryType, Origin, Tier};
use crate::ops::memory::dto::AddRequest;

/// Who stands behind a write that asks for long-term memory. Built in one
/// place ([`Warrant::of`]) from the two request fields; read in one place
/// ([`lock_tier`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Warrant {
    /// Nobody: an agent's own call. It lands in the staging tier.
    None,
    /// The person said "remember this" (`user_directed`).
    Person,
    /// The nightly dream (`dream`, which the engine stamps for its `memory`
    /// agent alone and removes from every other caller's call).
    Dream,
}

impl Warrant {
    /// The person outranks the dream: the stamp is on every call of the
    /// memory agent, and an attended solve's fix, once the person has
    /// answered, carries `user_directed` as well.
    pub(super) fn of(user_directed: bool, dream: bool) -> Self {
        match (user_directed, dream) {
            (true, _) => Self::Person,
            (false, true) => Self::Dream,
            (false, false) => Self::None,
        }
    }

    fn lets_a_row_rise(self) -> bool {
        self != Self::None
    }
}

/// The tier a write asks for. Asked-for wins (`episodic: true` or `tier`);
/// a replacement keeps its losers' highest tier; anything else is episodic —
/// the protocol's default per-turn capture, which the nightly dream promotes
/// from. A `summary` does not raise a tier: the index reads both tables.
pub(super) fn resolve_tier(asked: Option<Tier>, episodic: bool, losers: &[Row]) -> Tier {
    if episodic {
        return Tier::Episodic;
    }
    asked.unwrap_or_else(|| floor_of(losers))
}

/// The tier a write may always land in: its losers' highest, else episodic.
pub(super) fn floor_of(losers: &[Row]) -> Tier {
    losers
        .iter()
        .map(|l| l.tier)
        .max_by_key(|t| tier_rank(*t))
        .unwrap_or(Tier::Episodic)
}

/// The longest content a semantic or core row may have, in characters.
pub(super) const SEMANTIC_MAX_CHARS: usize = 600;

/// What the answer says when a row lands episodic though long-term was
/// asked: one plain line, no flag to retry with.
fn placed_no_warrant(at: Tier) -> String {
    format!("{at}: the nightly dream decides what becomes long-term")
}
const PLACED_LOG_ROW: &str =
    "episodic: progress, status and built/fixed/tried rows are staged there";

/// The tier-lock: THE one place that decides where a write may land (see
/// doc/memory-spec.md "Where a row goes"), for every path — add, batch,
/// replacement, the dream, an update that raises a row.
///
/// In order: an episodic ask stays episodic; built / fixed / tried rows are
/// staged (the person's own words excepted); a write that raises a row
/// above `floor` (its losers' tier, or its current one) needs a [`Warrant`]
/// and without one stays at `floor`, whoever's words it carries; semantic
/// and core hold one short conclusion (the cap).
///
/// Returns the tier and, when the lock moved the row, the line the answer
/// says it with.
pub(super) fn lock_tier(
    asked: Tier,
    floor: Tier,
    ty: MemoryType,
    from: Origin,
    content: &str,
    warrant: Warrant,
) -> Result<(Tier, Option<String>), MemError> {
    if asked == Tier::Episodic {
        return Ok((asked, None));
    }
    let is_log_row = matches!(
        ty,
        MemoryType::Built | MemoryType::Fixed | MemoryType::Tried
    );
    if is_log_row && from != Origin::User {
        return Ok((Tier::Episodic, Some(PLACED_LOG_ROW.to_string())));
    }
    if tier_rank(asked) > tier_rank(floor) && !warrant.lets_a_row_rise() {
        check_cap(floor, from, content)?;
        return Ok((floor, Some(placed_no_warrant(floor))));
    }
    if asked == Tier::Core && floor != Tier::Core && ty != MemoryType::Fact && warrant != Warrant::Person {
        check_cap(Tier::Semantic, from, content)?;
        return Ok((Tier::Semantic, Some("semantic: core holds only facts of who the person is".to_string())));
    }
    check_cap(asked, from, content)?;
    Ok((asked, None))
}

/// The cap alone, for a write that is already at its tier (an update).
pub(super) fn check_cap(tier: Tier, from: Origin, content: &str) -> Result<(), MemError> {
    let chars = content.chars().count();
    if from != Origin::User && tier != Tier::Episodic && chars > SEMANTIC_MAX_CHARS {
        return Err(MemError::bad_request(format!(
            "too long for semantic: {chars} characters, the limit is {SEMANTIC_MAX_CHARS}. Shorten it to one conclusion + a path and write it again; details in a file or episodic"
        )));
    }
    Ok(())
}

/// The scope a new row is stored with. Core rows and `global` rows have
/// none. A `scope` the model named wins when it resolves to a valid dir for
/// this session; a replacement with no named scope takes its losers' common
/// scope; otherwise the host's stamped session cwd, if it can be a scope.
pub(super) fn resolve_scope(req: &AddRequest, losers: &[Row], tier: Tier) -> Option<String> {
    given_scope(req, losers, tier).unwrap_or_else(|| session_scope(req))
}

/// A new task's scope, and the folder it was not given: the folder is said,
/// never guessed (`doc/memory-spec.md` § Decided 2026-12-23: which task is
/// brought up). Most tasks are a person's errands, wherever they were told;
/// the session's folder is handed back for the answer to name.
pub(super) fn task_scope(req: &AddRequest, losers: &[Row], tier: Tier) -> (Option<String>, Option<String>) {
    match given_scope(req, losers, tier) {
        Some(scope) => (scope, None),
        None => (None, session_scope(req)),
    }
}

/// The host's stamped session cwd, if it can be a scope.
fn session_scope(req: &AddRequest) -> Option<String> {
    session_dir(req).map(|s| s.to_string_lossy().to_string())
}

fn session_dir(req: &AddRequest) -> Option<std::path::PathBuf> {
    let home = crate::memory::scope::home();
    req.cwd
        .as_deref()
        .and_then(|c| crate::memory::scope::expand(c, &home))
        .filter(|c| crate::memory::scope::is_scope_dir(c, &home))
}

/// The scope the write itself says: `Some(None)` = it says there is none;
/// `None` = it says nothing (or names no valid directory).
fn given_scope(req: &AddRequest, losers: &[Row], tier: Tier) -> Option<Option<String>> {
    if req.global || tier == Tier::Core {
        return Some(None);
    }
    let home = crate::memory::scope::home();
    let session = session_dir(req);
    let root = req
        .root
        .as_deref()
        .and_then(|r| crate::memory::scope::expand(r, &home))
        .or_else(|| {
            session
                .as_deref()
                .map(|s| crate::memory::scope::find_root(s, &home))
        });
    if let Some(named) = req.scope.as_deref().filter(|s| !s.trim().is_empty()) {
        let chosen = match root.as_deref() {
            Some(r) => crate::memory::scope::resolve(named, Some(r), &home)
                .filter(|d| crate::memory::scope::is_valid_for(d, r, &home)),
            // No host stamp (Codex cannot rewrite tool input): nothing to
            // check the choice against, and falling back would store the row
            // with no scope — "about the person", recalled everywhere — the
            // opposite of what naming a directory says. An absolute (or ~/)
            // existing directory that can hold rows is taken as named.
            None => crate::memory::scope::resolve(named, None, &home)
                .filter(|d| d.is_dir() && crate::memory::scope::is_scope_dir(d, &home)),
        };
        if let Some(dir) = chosen {
            return Some(Some(dir.to_string_lossy().to_string()));
        }
    } else if !losers.is_empty() {
        let scopes: Vec<Option<String>> = losers.iter().map(|l| l.scope.clone()).collect();
        return Some(crate::memory::scope::common(&scopes, &home));
    }
    None
}

/// The `scope` a batch-imported row is stored with: `global` wins, an empty
/// string is no scope.
pub(super) fn written_scope(scope: Option<String>, global: bool) -> Option<String> {
    if global {
        None
    } else {
        scope.filter(|c| !c.trim().is_empty())
    }
}

/// An update's `scope` change. `global` clears it and wins over a new value;
/// otherwise set wins over clear, and nothing given leaves it alone.
pub(super) fn scope_patch(
    scope: Option<String>,
    clear: bool,
    global: bool,
) -> Option<Option<String>> {
    match (scope, clear) {
        _ if global => Some(None),
        (Some(v), _) => Some(Some(v)),
        (None, true) => Some(None),
        (None, false) => None,
    }
}

/// Tier rank for the "higher wins on cross-tier dedup" rule.
/// Higher number = higher tier. Core (2) > Semantic (1) > Episodic (0).
pub(super) fn tier_rank(tier: crate::memory::Tier) -> u8 {
    use crate::memory::Tier::*;
    match tier {
        Core => 2,
        Semantic => 1,
        Episodic => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};
    use serde_json::{json, Value};

    #[test]
    fn global_wins_over_a_stamped_scope() {
        assert_eq!(written_scope(Some("/u/w/p".into()), true), None);
        assert_eq!(
            written_scope(Some("/u/w/p".into()), false).as_deref(),
            Some("/u/w/p")
        );
        // An explicit empty cwd is no project, not a project named "".
        assert_eq!(written_scope(Some("".into()), false), None);
    }

    fn row(tier: Tier, cwd: Option<&str>) -> Row {
        let mut m = Row::new("x", MemoryType::Fact, Origin::Agent);
        m.tier = tier;
        m.scope = cwd.map(str::to_string);
        m
    }

    #[test]
    fn an_omitted_tier_is_episodic_unless_something_says_otherwise() {
        assert_eq!(resolve_tier(None, false, &[]), Tier::Episodic);
        assert_eq!(resolve_tier(Some(Tier::Core), false, &[]), Tier::Core);
        assert_eq!(resolve_tier(Some(Tier::Core), true, &[]), Tier::Episodic);
        // A replacement keeps its losers' highest tier.
        let losers = [row(Tier::Semantic, None), row(Tier::Core, None)];
        assert_eq!(resolve_tier(None, false, &losers), Tier::Core);
    }

    fn lock(asked: Tier, floor: Tier, from: Origin, warrant: Warrant) -> (Tier, bool) {
        let (tier, note) = lock_tier(
            asked,
            floor,
            MemoryType::Fact,
            from,
            "one conclusion",
            warrant,
        )
        .unwrap();
        (tier, note.is_some())
    }

    /// The one rule: a write above its floor needs a warrant, whoever's
    /// words it carries; with one it is kept; asking for no more than the
    /// floor (a merge into long-term rows) never needs one.
    #[test]
    fn a_row_rises_above_its_floor_only_with_a_warrant() {
        use Tier::*;
        for from in [Origin::Agent, Origin::User] {
            assert_eq!(
                lock(Semantic, Episodic, from, Warrant::None),
                (Episodic, true)
            );
            assert_eq!(lock(Core, Episodic, from, Warrant::None), (Episodic, true));
            assert_eq!(lock(Core, Semantic, from, Warrant::None), (Semantic, true));
            for warrant in [Warrant::Person, Warrant::Dream] {
                assert_eq!(lock(Semantic, Episodic, from, warrant), (Semantic, false));
                assert_eq!(lock(Core, Episodic, from, warrant), (Core, false));
            }
            // Not a rise: kept as asked, no note.
            assert_eq!(
                lock(Semantic, Semantic, from, Warrant::None),
                (Semantic, false)
            );
            assert_eq!(lock(Episodic, Core, from, Warrant::None), (Episodic, false));
        }
    }

    #[test]
    fn core_rises_reserve_non_facts_for_the_person() {
        let place = |floor, ty, warrant| {
            lock_tier(Tier::Core, floor, ty, Origin::Agent, "one conclusion", warrant).unwrap()
        };
        let line = Some("semantic: core holds only facts of who the person is".to_string());
        assert_eq!(place(Tier::Episodic, MemoryType::Preference, Warrant::Dream), (Tier::Semantic, line.clone()));
        assert_eq!(place(Tier::Semantic, MemoryType::Preference, Warrant::Dream), (Tier::Semantic, line));
        assert_eq!(place(Tier::Episodic, MemoryType::Fact, Warrant::Dream), (Tier::Core, None));
        assert_eq!(place(Tier::Episodic, MemoryType::Preference, Warrant::Person), (Tier::Core, None));
        assert_eq!(place(Tier::Core, MemoryType::Preference, Warrant::Dream), (Tier::Core, None));
        assert_eq!(place(Tier::Episodic, MemoryType::Preference, Warrant::None), (Tier::Episodic, Some(placed_no_warrant(Tier::Episodic))));
        assert!(lock_tier(Tier::Core, Tier::Episodic, MemoryType::Preference, Origin::Agent, &"x".repeat(601), Warrant::Dream).is_err());
    }

    #[test]
    fn a_warrant_is_one_of_three_and_the_dream_outranks_a_claim() {
        assert_eq!(Warrant::of(false, false), Warrant::None);
        assert_eq!(Warrant::of(true, false), Warrant::Person);
        assert_eq!(Warrant::of(false, true), Warrant::Dream);
        assert_eq!(Warrant::of(true, true), Warrant::Person);
    }

    #[test]
    fn the_answer_to_an_unwarranted_write_names_no_flag() {
        let (_, note) = lock_tier(
            Tier::Semantic,
            Tier::Episodic,
            MemoryType::Fact,
            Origin::User,
            "x",
            Warrant::None,
        )
        .unwrap();
        let note = note.unwrap();
        assert!(
            !note.contains("user_directed") && !note.contains("dream:"),
            "{note}"
        );
        assert!(!note.contains('\n'));
    }

    fn add_req(v: Value) -> AddRequest {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn scope_resolution_on_add() {
        let home = crate::memory::scope::home();
        // A real dir under home: this crate's checkout is one.
        let here = std::env::current_dir().unwrap();
        if !here.starts_with(&home) {
            return; // CI outside home: the rules are covered in memory::scope
        }
        let root = here.to_string_lossy().to_string();
        let src = here.join("src").to_string_lossy().to_string();
        // The model's scope wins when it is a dir inside root.
        let r = add_req(json!({"content": "x", "cwd": root, "root": root, "scope": src}));
        assert_eq!(
            resolve_scope(&r, &[], Tier::Semantic).as_deref(),
            Some(src.as_str())
        );
        // A scope outside root falls back to the session cwd.
        let r = add_req(json!({"content": "x", "cwd": root, "root": root, "scope": "/etc"}));
        assert_eq!(
            resolve_scope(&r, &[], Tier::Semantic).as_deref(),
            Some(root.as_str())
        );
        // A parent of root is fine.
        let parent = here.parent().unwrap().to_string_lossy().to_string();
        let r = add_req(json!({"content": "x", "cwd": root, "root": root, "scope": parent}));
        if here.parent().unwrap() != home {
            assert_eq!(
                resolve_scope(&r, &[], Tier::Semantic).as_deref(),
                Some(parent.as_str())
            );
        }
        // Home itself is never a scope.
        let h = home.to_string_lossy().to_string();
        let r = add_req(json!({"content": "x", "cwd": h}));
        assert_eq!(resolve_scope(&r, &[], Tier::Episodic), None);
        // Core and global rows have none.
        let r = add_req(json!({"content": "x", "cwd": root}));
        assert_eq!(resolve_scope(&r, &[], Tier::Core), None);
        let r = add_req(json!({"content": "x", "cwd": root, "global": true}));
        assert_eq!(resolve_scope(&r, &[], Tier::Semantic), None);
        // A merge takes its losers' common scope, not the session's.
        let r = add_req(json!({"content": "x", "cwd": root}));
        let a = home.join("w/a/x").to_string_lossy().to_string();
        let b = home.join("w/a/y").to_string_lossy().to_string();
        let losers = [row(Tier::Semantic, Some(&a)), row(Tier::Semantic, Some(&b))];
        assert_eq!(
            resolve_scope(&r, &losers, Tier::Semantic),
            Some(home.join("w/a").to_string_lossy().to_string())
        );
        let losers = [row(Tier::Semantic, Some(&a)), row(Tier::Semantic, None)];
        assert_eq!(resolve_scope(&r, &losers, Tier::Semantic), None);
    }

    /// The 2026-10-05 session: started in a non-git workspace holding two
    /// repos, shell cd'd into one of them. With the session's root stamped,
    /// a candidate as the line shows it, an absolute dir under root, no scope
    /// and a dir outside root each land where the spec says.
    #[test]
    fn scope_from_a_nested_repo_resolves_against_the_session_root() {
        use std::path::{Path, PathBuf};
        let home = crate::memory::scope::home();
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("scope-nested-{}", std::process::id()))
            .join("linggen");
        if !ws.starts_with(&home) {
            return; // CI outside home: the rules are covered in memory::scope
        }
        let engine = ws.join("linggen");
        let cfo = ws.join("skills").join("cfo");
        std::fs::create_dir_all(engine.join(".git")).unwrap();
        std::fs::create_dir_all(ws.join("skills").join(".git")).unwrap();
        std::fs::create_dir_all(&cfo).unwrap();
        let s = |p: &Path| p.to_string_lossy().to_string();
        let at = |cwd: &Path, scope: Option<String>| {
            let mut v = json!({"content": "x", "cwd": s(cwd), "root": s(&ws)});
            if let Some(sc) = scope {
                v["scope"] = json!(sc);
            }
            resolve_scope(&add_req(v), &[], Tier::Episodic)
        };
        // Relative candidate (shown relative to root's parent), from skills/cfo.
        assert_eq!(at(&cfo, Some("linggen/linggen".into())), Some(s(&engine)));
        // Absolute dir under root, from the other repo.
        assert_eq!(at(&engine, Some(s(&cfo))), Some(s(&cfo)));
        // No scope: the session cwd.
        assert_eq!(at(&cfo, None), Some(s(&cfo)));
        // Outside root: falls back to the session cwd.
        assert_eq!(at(&engine, Some("/etc".into())), Some(s(&engine)));
        // The pre-fix stamp (root = the shell cwd's git root) dropped the
        // candidate: the hook, not the daemon, must send the session's root.
        let v = json!({"content": "x", "cwd": s(&cfo), "root": s(&ws.join("skills")), "scope": "linggen/linggen"});
        assert_eq!(
            resolve_scope(&add_req(v), &[], Tier::Episodic),
            Some(s(&cfo))
        );
        let _ = std::fs::remove_dir_all(ws.parent().unwrap());
    }

    /// An unstamped add (Codex) that names an existing directory keeps it;
    /// one naming nothing real stays unscoped.
    #[test]
    fn an_unstamped_add_keeps_a_named_directory() {
        let dir = std::env::current_dir().unwrap();
        let named = dir.to_string_lossy().to_string();
        let r = add_req(json!({"content": "x", "scope": named}));
        assert_eq!(resolve_scope(&r, &[], Tier::Semantic), Some(named));
        let r = add_req(json!({"content": "x", "scope": "/no/such/dir/anywhere"}));
        assert_eq!(resolve_scope(&r, &[], Tier::Semantic), None);
        let r = add_req(json!({"content": "x", "scope": "relative/dir"}));
        assert_eq!(resolve_scope(&r, &[], Tier::Semantic), None);
    }

    #[test]
    fn global_on_update_clears_the_scope() {
        assert_eq!(scope_patch(None, false, true), Some(None));
        assert_eq!(scope_patch(Some("/x".into()), false, true), Some(None));
        assert_eq!(
            scope_patch(Some("/x".into()), true, false),
            Some(Some("/x".into()))
        );
        assert_eq!(scope_patch(None, true, false), Some(None));
        assert_eq!(scope_patch(None, false, false), None);
    }
}
