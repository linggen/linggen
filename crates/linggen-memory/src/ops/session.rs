//! `session_start`, the verb behind `POST /api/memory/session_start` — what
//! every host loads when a session begins, rendered once, in the daemon, so
//! every host injects the same text:
//!
//! - **core** — who the user is (`tier = core`). Every session.
//! - **candidates** — given a `cwd`, the scopes a row written here may take
//!   (see `memory::scope`), as one line the model reads once.
//! - **open** — given a `cwd`, the open tasks about its project
//!   (`ops::tasks::open_here`, active first), one line each, within
//!   [`OPEN_BUDGET_CHARS`], under the words of `ops::reminders`; of the other
//!   folders' tasks only the count.
//! - **index** — given a `cwd`, the summaries of the rows filed anywhere in
//!   its project (the session root and every folder below it) and at the
//!   parents up to `$HOME`: the cwd's own directory first, then its parents,
//!   then the project's other folders, nearest first; within
//!   [`INDEX_BUDGET_CHARS`], the furthest folders cut first. One line each;
//!   the agent reads a row in full by its id (`memory_search` op=get).
//! - **upkeep** — only when the host asks (`upkeep`): the one line about
//!   undreamed days and review items, the block's last line.
//!
//! Everything else surfaces by subject through per-turn recall. A host that
//! sends no `cwd` gets core alone; one standing in no project gets the
//! global index (`global_filters`). `budget_chars` (sent by 1.9.0-era hosts)
//! is ignored.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::scope;
use crate::memory::{AccountScope, Filters, Memory as Row, RecallScope, SortOrder, Tier};
use crate::ops::days::{self, DaysRequest};
use crate::ops::memory::dto::AccountScopeDTO;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Core is meant to be a handful of rows; the cap keeps a runaway tag from
/// inflating every session.
const CORE_LIMIT: usize = 200;

/// The index's share of a session's start, in characters, across every
/// directory of the project: the nearest fill it first and the furthest
/// folders are cut (Hanli 2026-12-17: the index covers the whole project).
pub const INDEX_BUDGET_CHARS: usize = 10000;

/// Indexed rows fetched per session start before the budget cut.
const INDEX_FETCH: usize = 500;

/// The open block's share of a session's start, in characters, words and
/// "more" line included.
pub const OPEN_BUDGET_CHARS: usize = 2000;

/// Where the host says its Linggen is, when it asks for the upkeep line:
/// only a Linggen on the host's own machine can be offered `dream_run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpkeepOffer {
    /// Linggen runs on the host's machine.
    Local,
    /// Linggen is another machine's: the dream runs with the host's model.
    Remote,
}

#[derive(Debug, Deserialize)]
pub struct SessionStartRequest {
    /// Whose core and index: the call's fitted account.
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
    /// The session's working directory. Absent = core only.
    #[serde(default)]
    pub cwd: Option<String>,
    /// The session's root (git root, or where it started). Absent = found
    /// from `cwd`.
    #[serde(default)]
    pub root: Option<String>,
    /// Include the core rows. A skill's own session asks for its index
    /// alone (`false`) — core is the person, and an app's prompt stays lean.
    #[serde(default = "yes")]
    pub core: bool,
    /// Ask for the upkeep line (undreamed days, review items). Absent = no
    /// line: Linggen's own prompt is rebuilt every turn and must not say
    /// it every turn; a host that loads the block once at session start asks.
    #[serde(default)]
    pub upkeep: Option<UpkeepOffer>,
    /// Name the open tasks. Ling's own talk says no: there a task comes up
    /// at its moment (`ops::tasks::near`), not at the head of every turn.
    #[serde(default = "yes")]
    pub tasks: bool,
}

fn yes() -> bool {
    true
}

impl Default for SessionStartRequest {
    fn default() -> Self {
        Self {
            scope: AccountScopeDTO::default(),
            cwd: None,
            root: None,
            core: true,
            upkeep: None,
            tasks: true,
        }
    }
}

pub(in crate::ops) async fn session_start(
    state: &Memory,
    req: SessionStartRequest,
) -> Result<Value, MemError> {
    // The upkeep days are counted for the same person: a copy of the fitted
    // scope, since `scope()` consumes it.
    let upkeep_scope = AccountScopeDTO {
        account: req.scope.account.clone(),
        home: req.scope.home,
        all_accounts: req.scope.all_accounts,
    };
    let account = req.scope.scope();
    let core = if req.core {
        state
            .store
            .list(
                &Filters {
                    tier: Some(Tier::Core),
                    ..Filters::of(account.clone())
                },
                SortOrder::Newest,
                CORE_LIMIT,
                0,
            )
            .await?
    } else {
        Vec::new()
    };
    let place = Place::of(req.cwd.as_deref(), req.root.as_deref());
    // In a project, its index; standing in none (home, `~/.linggen`, temp),
    // the global one (`global_filters`). No cwd, no index.
    let index_filters = match &place {
        Some(p) => p.index_filters(&account),
        None if req.cwd.is_some() => global_filters(&account, &scope::home()),
        None => Vec::new(),
    };
    let mut index = Vec::new();
    for filters in index_filters {
        for store in [&state.store, &state.episodic] {
            index.extend(
                store
                    .list(&filters, SortOrder::Newest, INDEX_FETCH, 0)
                    .await?,
            );
        }
    }
    let mut open = (Vec::new(), 0);
    if let Some((_, _, root)) = paths(req.cwd.as_deref(), req.root.as_deref()).filter(|_| req.tasks) {
        let root = root.to_string_lossy().to_string();
        open = crate::ops::tasks::open_here(state, account, Some(&root)).await?;
    }
    let upkeep = match req.upkeep {
        Some(offer) => upkeep_line(state, upkeep_scope, offer).await,
        None => String::new(),
    };
    Ok(SessionStart::build(core, index, open, upkeep, place.as_ref()).to_json())
}

/// What the upkeep line is made of, from one `days` call (the same worklist
/// the dream reads). A failed call is no line, never a failed start.
async fn upkeep_line(state: &Memory, scope: AccountScopeDTO, offer: UpkeepOffer) -> String {
    let req = DaysRequest {
        undreamed_only: true,
        scope,
        ..DaysRequest::default()
    };
    let Ok(days) = days::days(state, req).await else {
        return String::new();
    };
    let undreamed = days["days"].as_array().map_or(0, Vec::len);
    let oldest = days["days"][0]["date"].as_str().unwrap_or("");
    let to_check = days["open_issues"].as_u64().unwrap_or(0);
    render_upkeep(undreamed, oldest, to_check, offer)
}

/// Where a session stands, resolved from the paths its host sent. `None`
/// when it stands nowhere a row can be about (`$HOME`, `~/.linggen`, temp).
pub struct Place {
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub root: PathBuf,
    /// `cwd` and its parents that can hold rows, nearest first.
    pub chain: Vec<PathBuf>,
    /// The project the index reaches down into (`scope::index_tree`).
    pub tree: PathBuf,
}

/// `$HOME`, the session's cwd and its root, from the paths a host sent:
/// the root it sent, else found from the cwd. `None` without a cwd.
fn paths(cwd: Option<&str>, root: Option<&str>) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let home = scope::home();
    let cwd = scope::expand(cwd?, &home)?;
    // A root the cwd is not inside is not this session's project (a host
    // that stamped its own root while asking about another folder): found
    // from the cwd instead, so `~/.linggen` gets the global index and `~`
    // never takes every project as its tree.
    let root = root
        .and_then(|r| scope::expand(r, &home))
        .filter(|r| cwd.starts_with(r))
        .unwrap_or_else(|| scope::find_root(&cwd, &home));
    Some((home, cwd, root))
}

impl Place {
    pub fn of(cwd: Option<&str>, root: Option<&str>) -> Option<Self> {
        let (home, cwd, root) = paths(cwd, root)?;
        if RecallScope::of(&root.to_string_lossy(), &home) == RecallScope::NoRoot {
            return None;
        }
        let chain = scope::index_chain(&cwd, &home);
        let tree = scope::index_tree(&cwd, &root, &home);
        Some(Self {
            home,
            cwd,
            root,
            chain,
            tree,
        })
    }

    /// The index queries: every indexed row filed in the project tree, and
    /// every one filed at a parent of the tree. The one place that says which
    /// rows a session's index takes; [`Place::rank`] orders what they return.
    fn index_filters(&self, account: &AccountScope) -> Vec<Filters> {
        let text = |d: &Path| d.to_string_lossy().to_string();
        let parents: Vec<String> = self
            .chain
            .iter()
            .filter(|d| !d.starts_with(&self.tree))
            .map(|d| text(d))
            .collect();
        let mut filters = vec![Filters {
            in_index: Some(true),
            scope_under: vec![text(&self.tree)],
            ..Filters::of(account.clone())
        }];
        if !parents.is_empty() {
            filters.push(Filters {
                in_index: Some(true),
                scope_in: parents,
                ..Filters::of(account.clone())
            });
        }
        filters
    }

    /// Where a directory sits in the index, nearest first: the cwd and its
    /// parents in chain order, then the project's other folders by distance
    /// from the cwd. `None` for a directory the index does not take.
    fn rank(&self, dir: &Path) -> Option<(u8, usize)> {
        if let Some(at) = self.chain.iter().position(|d| d == dir) {
            return Some((0, at));
        }
        dir.starts_with(&self.tree)
            .then(|| (1, scope::tree_distance(&self.cwd, dir)))
    }

    fn display(&self, p: &Path) -> String {
        scope::display(p, &self.root, &self.home)
    }
}

/// The global index's queries, for a session that stands in no project
/// (Hanli 2026-12-18 「否则集成全局的索引」): the indexed rows about the
/// person (no scope), and those filed at a folder right under `$HOME`
/// (`~/workspace`) — never every project's rules, which recall reaches.
fn global_filters(account: &AccountScope, home: &Path) -> Vec<Filters> {
    let mut filters = vec![Filters {
        in_index: Some(true),
        // `$HOME` as the root is the no-root reading: rows with no scope.
        scope_root: Some(home.to_string_lossy().to_string()),
        ..Filters::of(account.clone())
    }];
    let under_home = folders_under_home(home);
    if !under_home.is_empty() {
        filters.push(Filters {
            in_index: Some(true),
            scope_in: under_home,
            ..Filters::of(account.clone())
        });
    }
    filters
}

/// The folders right under `$HOME` a row can be about.
fn folders_under_home(home: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(home) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && scope::is_scope_dir(p, home))
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

/// Which index a session's rows are ranked and headed for: its project's,
/// or the global one when it stands in none. The one place that says how
/// each orders, heads and closes its block.
enum IndexOf<'a> {
    Project(&'a Place),
    Global(&'a Path),
}

impl IndexOf<'_> {
    fn rank(&self, scope: Option<&str>) -> Option<(u8, usize)> {
        match self {
            IndexOf::Project(p) => scope.and_then(|s| p.rank(Path::new(s))),
            IndexOf::Global(home) if scope::is_persons(scope, home) => Some((0, 0)),
            IndexOf::Global(home) => {
                scope.and_then(|s| (Path::new(s).parent() == Some(*home)).then_some((1, 0)))
            }
        }
    }

    fn heading(&self, scope: Option<&str>) -> String {
        match (self, scope) {
            (IndexOf::Project(p), Some(s)) => p.display(Path::new(s)),
            (IndexOf::Global(home), s) if scope::is_persons(s, home) => "you".to_string(),
            // No project root to show it under: as a path from home (`~/w`).
            (IndexOf::Global(home), Some(s)) => scope::display(Path::new(s), Path::new("/"), home),
            (_, None) => "you".to_string(),
        }
    }

    fn footer(&self) -> &'static str {
        match self {
            IndexOf::Project(_) => INDEX_FOOTER,
            IndexOf::Global(_) => GLOBAL_INDEX_FOOTER,
        }
    }
}

fn line(row: &Row) -> String {
    format!("- {} (id={})", row.content.trim(), row.id)
}

/// One index line: the row's summary, which is what put it there.
fn index_line(row: &Row) -> String {
    format!("- {} (id={})", row.summary.as_deref().unwrap_or_default(), row.id)
}

pub struct SessionStart {
    pub core: Vec<Row>,
    pub index: Vec<Row>,
    /// The open rows the budget let in.
    pub open: Vec<Row>,
    pub core_block: String,
    pub candidates: Vec<(String, String)>,
    pub candidates_line: String,
    pub index_block: String,
    pub skipped: usize,
    pub open_block: String,
    pub open_skipped: usize,
    pub upkeep: String,
    pub block: String,
}

impl SessionStart {
    /// `open` is the open tasks about this project (the budget cuts them here)
    /// and how many are about other folders; `upkeep` the upkeep line, empty when the host did not ask.
    pub fn build(
        core: Vec<Row>,
        index: Vec<Row>,
        (open, elsewhere): (Vec<Row>, usize),
        upkeep: String,
        place: Option<&Place>,
    ) -> Self {
        let core_block = render(&core);
        let (candidates, candidates_line) = match place {
            Some(p) => (
                scope::candidates(&p.root, &p.cwd, &p.home)
                    .iter()
                    .map(|c| (c.to_string_lossy().to_string(), p.display(c)))
                    .collect(),
                scope::candidates_line(&p.root, &p.cwd, &p.home),
            ),
            None => (Vec::new(), String::new()),
        };
        // With no place, the rows fetched (if any) are the global index's.
        let home = scope::home();
        let reach = match place {
            Some(p) => IndexOf::Project(p),
            None => IndexOf::Global(&home),
        };
        let (index, index_block, skipped) = render_reach(index, &reach);
        let (open, open_block, open_skipped) = render_open(open, elsewhere);
        // The profile and the scope line, then what is not settled, then the
        // index; the upkeep line is last.
        let block = [
            &core_block,
            &candidates_line,
            &open_block,
            &index_block,
            &upkeep,
        ]
        .iter()
        .filter(|b| !b.is_empty())
        .map(|b| b.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
        Self {
            core,
            index,
            open,
            core_block,
            candidates,
            candidates_line,
            index_block,
            skipped,
            open_block,
            open_skipped,
            upkeep,
            block,
        }
    }

    pub fn to_json(&self) -> Value {
        let candidates: Vec<Value> = self
            .candidates
            .iter()
            .map(|(path, shown)| json!({"path": path, "display": shown}))
            .collect();
        json!({
            "core": crate::ops::memory::dto::facts_public(&self.core),
            "index": crate::ops::memory::dto::facts_public(&self.index),
            "open": crate::ops::memory::dto::facts_public(&self.open),
            "candidates": candidates,
            "candidates_line": self.candidates_line,
            "core_block": self.core_block,
            "index_block": self.index_block,
            "index_skipped": self.skipped,
            "open_block": self.open_block,
            "open_skipped": self.open_skipped,
            "upkeep": self.upkeep,
            "block": self.block,
            "chars": self.block.chars().count(),
            // The task rules a host's hook keeps in its own rules file
            // (`plugins/linggen/scripts/rules-block.sh`); never part of `block`.
            "rules_block": crate::ops::reminders::RULES_BLOCK,
        })
    }
}

fn render(core: &[Row]) -> String {
    if core.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = core.iter().map(line).collect();
    format!("## Profile — who the user is\n\n{}", rows.join("\n"))
}


/// One open line: the task's title, the day it was last written, its id.
fn open_line(row: &Row) -> String {
    let (title, day) = (crate::ops::tasks::title(row), crate::ops::tasks::touched_day(row));
    if crate::ops::memory::settle::waiting(row.status) {
        crate::ops::reminders::waiting_line(&title, crate::ops::tasks::waiting_for(&row.content), &day, &row.id)
    } else {
        format!("- {title} ({day}, id={})", row.id)
    }
}

/// The open tasks in the order [`crate::ops::tasks`] gives them (active
/// first), within [`OPEN_BUDGET_CHARS`] (words and "more" line included).
/// Returns the rows shown, the block and how many the budget left out. With
/// `elsewhere` tasks about other folders the block ends with their count; with
/// no rows it is that line alone, and with neither it is empty.
fn render_open(mut rows: Vec<Row>, elsewhere: usize) -> (Vec<Row>, String, usize) {
    let others = match elsewhere {
        0 => String::new(),
        n => crate::ops::reminders::open_elsewhere(n),
    };
    if rows.is_empty() {
        return (rows, others, 0);
    }
    let lines: Vec<String> = rows.iter().map(open_line).collect();
    let size = |n: usize| {
        crate::ops::reminders::OPEN_HEADER.chars().count()
            + others.chars().count()
            + 1
            + lines[..n]
                .iter()
                .map(|l| 1 + l.chars().count())
                .sum::<usize>()
    };
    let mut shown = rows.len();
    if size(shown) > OPEN_BUDGET_CHARS {
        let note = crate::ops::reminders::open_more(rows.len()).chars().count();
        shown = (0..=rows.len())
            .rev()
            .find(|n| size(*n) + note <= OPEN_BUDGET_CHARS)
            .unwrap_or(0);
    }
    let skipped = rows.len() - shown;
    rows.truncate(shown);
    let mut block = crate::ops::reminders::OPEN_HEADER.to_string();
    for l in &lines[..shown] {
        block.push('\n');
        block.push_str(l);
    }
    if skipped > 0 {
        block.push_str(&crate::ops::reminders::open_more(skipped));
    }
    if !others.is_empty() {
        block.push('\n');
        block.push_str(&others);
    }
    (rows, block, skipped)
}

/// The upkeep line, in the words it has always had: two or more undreamed
/// days, and review items awaiting a solve. `dream_run` is offered only
/// when Linggen is on the host's own machine. Empty when there is nothing
/// to say.
fn render_upkeep(undreamed: usize, oldest: &str, to_check: u64, offer: UpkeepOffer) -> String {
    let mut lines = Vec::new();
    if undreamed >= 2 {
        let mut l = format!(
            "memory upkeep: {undreamed} days undreamed (oldest {oldest}) — offer to run the dream: /linggen:dream runs it with this session's model"
        );
        if offer == UpkeepOffer::Local {
            l.push_str("; memory_upkeep op=dream_run offloads it to the Linggen engine");
        }
        lines.push(l);
    }
    if to_check >= 1 {
        lines.push(format!(
            "memory upkeep: {to_check} item(s) awaiting review — offer /linggen:solve (memory_upkeep op=chains kind=solve has the facts)"
        ));
    }
    lines.join("\n")
}

/// The index, nearest directory first ([`Place::rank`]), newest first within
/// one; cut at [`INDEX_BUDGET_CHARS`] from the far end: the first row that
/// does not fit and every row after it (the furthest folders) are left out.
/// Returns the rows shown, the block and how many rows the budget skipped.
#[cfg(test)]
fn render_index(rows: Vec<Row>, place: &Place) -> (Vec<Row>, String, usize) {
    render_reach(rows, &IndexOf::Project(place))
}

/// [`render_index`] for either reach: a project's, or the global one.
fn render_reach(mut rows: Vec<Row>, reach: &IndexOf) -> (Vec<Row>, String, usize) {
    let rank = |r: &Row| reach.rank(r.scope.as_deref());
    rows.retain(|r| rank(r).is_some());
    // One folder's rows stay together (the path breaks a tie in distance), so
    // each gets one heading.
    rows.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.scope.cmp(&b.scope))
            .then(b.activity_timestamp().cmp(&a.activity_timestamp()))
    });
    rows.dedup_by(|a, b| a.id == b.id);
    // The footer and the skipped note are part of the block, so the budget
    // pays for them first (the note sized for the most rows it could count).
    let reserve = reach.footer().chars().count() + skipped_note(rows.len()).chars().count();
    let budget = INDEX_BUDGET_CHARS.saturating_sub(reserve);
    let mut shown: Vec<Row> = Vec::new();
    let mut out = String::new();
    let mut used = 0usize;
    let mut current: Option<String> = None;
    let total = rows.len();
    for row in rows {
        let dir = row.scope.clone().unwrap_or_default();
        let heading = (current.as_deref() != Some(dir.as_str()))
            .then(|| format!("## Index — {}\n", reach.heading(row.scope.as_deref())));
        let entry = format!("{}\n", index_line(&row));
        let cost = heading.as_ref().map_or(0, |h| h.chars().count() + 1) + entry.chars().count();
        if used + cost > budget {
            break;
        }
        if let Some(h) = heading {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&h);
            current = Some(dir);
        }
        out.push_str(&entry);
        used += cost;
        shown.push(row);
    }
    let skipped = total - shown.len();
    if shown.is_empty() {
        return (shown, String::new(), skipped);
    }
    out.push_str(reach.footer());
    if skipped > 0 {
        out.push_str(&skipped_note(skipped));
    }
    (shown, out, skipped)
}

const INDEX_FOOTER: &str = "\nThese are standing rows filed in this project and above it: read one in full by its id (memory_search op=get) when its summary bears on the task.";

const GLOBAL_INDEX_FOOTER: &str = "\nThese are standing rows about the person and the folders right under home; this session stands in no project, so no project's own rows are here (recall reaches them). Read one in full by its id (memory_search op=get) when its summary bears on the task.";

fn skipped_note(skipped: usize) -> String {
    format!(
        "\n({skipped} more row(s) of the furthest folders left out over the {INDEX_BUDGET_CHARS}-char budget — memory_search reaches them.)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};
    use chrono::Local;

    #[test]
    fn the_block_is_core_rows_with_ids() {
        let mut core = Row::new("Alex — founder", MemoryType::Fact, Origin::User);
        core.tier = Tier::Core;
        let s = SessionStart::build(vec![core.clone()], vec![], (vec![], 0), String::new(), None);
        assert_eq!(
            s.block,
            format!(
                "## Profile — who the user is\n\n- Alex — founder (id={})",
                core.id
            )
        );
        let json = s.to_json();
        assert_eq!(json["chars"], json!(s.block.chars().count()));
        assert!(json.get("rules").is_none());
        assert!(json["core"][0].get("vector").is_none());
        // The task rules ride beside the block for the hook to keep in its
        // host's rules file, never inside it.
        assert_eq!(json["rules_block"], crate::ops::reminders::RULES_BLOCK);
        assert!(!s.block.contains(crate::ops::reminders::RULES_BEGIN));
    }

    #[test]
    fn an_old_host_sending_cwd_and_budget_still_parses() {
        let req: SessionStartRequest =
            serde_json::from_value(json!({"cwd": "/u/w/p", "budget_chars": 6000})).unwrap();
        assert!(!req.scope.is_named());
        assert!(req.core);
    }

    fn place(cwd: &str) -> Place {
        place_in(cwd, "/Users/alex/w/linggen/skills")
    }

    fn place_in(cwd: &str, root: &str) -> Place {
        let home = PathBuf::from("/Users/alex");
        let (cwd, root) = (PathBuf::from(cwd), PathBuf::from(root));
        Place {
            chain: scope::index_chain(&cwd, &home),
            tree: scope::index_tree(&cwd, &root, &home),
            root,
            cwd,
            home,
        }
    }

    fn rule(content: &str, cwd: &str, summary: Option<&str>) -> Row {
        let mut m = Row::new(content, MemoryType::Preference, Origin::User);
        m.scope = Some(cwd.into());
        m.summary = Some(summary.unwrap_or(content).to_string());
        m
    }

    #[test]
    fn the_index_is_nearest_first_under_dir_headings() {
        let p = place("/Users/alex/w/linggen/skills/lingjing");
        let far = rule(
            "commit on main",
            "/Users/alex/w",
            Some("commit straight to main"),
        );
        let near = rule(
            "rules in DESIGN",
            "/Users/alex/w/linggen/skills/lingjing",
            Some("写作规则见 DESIGN.md"),
        );
        let elsewhere = rule("sanji", "/Users/alex/w/rust/sanji", Some("sanji"));
        let (shown, block, skipped) = render_index(vec![far.clone(), elsewhere, near.clone()], &p);
        assert_eq!(shown.len(), 2);
        assert_eq!(skipped, 0);
        let near_at = block.find("## Index — skills/lingjing").unwrap();
        let far_at = block.find("## Index — ~/w").unwrap();
        assert!(near_at < far_at, "{block}");
        assert!(block.contains(&format!("- 写作规则见 DESIGN.md (id={})", near.id)));
        assert!(!block.contains("sanji"));
    }

    /// The project of the tests below: rows at `~/w` (its root), `~/w/a`,
    /// `~/w/b/c`, a parent `~`-side dir, another project and `~` itself.
    fn project_rows() -> Vec<Row> {
        ["/Users/alex/w", "/Users/alex/w/a", "/Users/alex/w/b/c", "/Users/alex", "/Users/alex/x", "/Users/alexa/w"]
            .iter()
            .map(|d| rule(d, d, Some(d)))
            .collect()
    }

    fn shown_dirs(block: &str) -> Vec<&str> {
        block
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|l| l.split(" (id=").next().unwrap())
            .collect()
    }

    #[test]
    fn a_session_at_the_project_root_sees_every_folder_of_the_project() {
        let p = place_in("/Users/alex/w", "/Users/alex/w");
        let (shown, block, skipped) = render_index(project_rows(), &p);
        assert_eq!(skipped, 0);
        assert_eq!(shown.len(), 3, "{block}");
        // The root first, then the project's other folders by distance.
        assert_eq!(
            shown_dirs(&block),
            ["/Users/alex/w", "/Users/alex/w/a", "/Users/alex/w/b/c"],
            "{block}"
        );
        // Home holds no rows, a sibling of the project is not in it.
        assert!(!block.contains("/Users/alex/x") && !block.contains("alexa"));
    }

    #[test]
    fn a_session_in_a_folder_sees_it_first_then_its_parents_then_the_rest() {
        let mut rows = project_rows();
        rows.push(rule("up", "/Users/alex/work", Some("/Users/alex/work")));
        let p = place_in("/Users/alex/w/a", "/Users/alex/w");
        let (_, block, _) = render_index(rows, &p);
        assert_eq!(
            shown_dirs(&block),
            ["/Users/alex/w/a", "/Users/alex/w", "/Users/alex/w/b/c"],
            "{block}"
        );
        // A parent above the project's root, up to home (never home).
        let above = place_in("/Users/alex/w/a", "/Users/alex/w/a");
        let mut rows = project_rows();
        rows.extend(["/Users/alex/w/z"].map(|d| rule(d, d, Some(d))));
        let (_, block, _) = render_index(rows, &above);
        assert_eq!(
            shown_dirs(&block),
            ["/Users/alex/w/a", "/Users/alex/w"],
            "{block}"
        );
    }

    #[test]
    fn outside_a_project_the_index_is_the_persons_rows_and_the_folders_under_home() {
        let home = PathBuf::from("/Users/alex");
        let mut person = rule("reply in Chinese", "/x", Some("reply in Chinese"));
        person.scope = None;
        let rows = vec![
            person.clone(),
            rule("w", "/Users/alex/w", Some("workspace rule")),
            rule("proj", "/Users/alex/w/linggen", Some("a project's rule")),
            rule("app", "/Users/alex/.linggen/skills/dj", Some("an app's rule")),
        ];
        let (shown, block, skipped) = render_reach(rows, &IndexOf::Global(&home));
        assert_eq!(skipped, 0);
        assert_eq!(shown_dirs(&block), ["reply in Chinese", "workspace rule"], "{block}");
        // The person's rows first, then `~/w`; no project's, no app's.
        assert!(block.find("## Index — you").unwrap() < block.find("## Index — ~/w").unwrap());
        assert!(block.ends_with(GLOBAL_INDEX_FOOTER), "{block}");
    }

    #[test]
    fn a_root_the_cwd_is_not_inside_is_not_its_project() {
        let home = scope::home();
        let h = |p: &str| home.join(p).to_string_lossy().to_string();
        // A host's stamped root does not make `~/.linggen` or `~` a project.
        for cwd in [h(".linggen"), home.to_string_lossy().to_string()] {
            assert!(
                Place::of(Some(&cwd), Some(&h("workspace/proj"))).is_none(),
                "{cwd} took a project from a root it is not in"
            );
        }
        // The root still holds for a cwd inside it.
        let (_, _, root) = paths(Some(&h("w/p/src")), Some(&h("w/p"))).unwrap();
        assert_eq!(root, home.join("w/p"));
    }

    #[test]
    fn the_global_filters_ask_for_the_person_and_each_folder_under_home() {
        // Not under the OS temp dir: a folder there is never a scope.
        let home = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        for d in ["workspace", "Documents", ".linggen"] {
            std::fs::create_dir(home.path().join(d)).unwrap();
        }
        std::fs::write(home.path().join("notes.txt"), "").unwrap();
        let f = global_filters(&AccountScope::Home(None), home.path());
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].scope_root.as_deref(), Some(home.path().to_str().unwrap()));
        assert_eq!(f[0].in_index, Some(true));
        let want: Vec<String> = ["Documents", "workspace"]
            .iter()
            .map(|d| home.path().join(d).to_string_lossy().to_string())
            .collect();
        // Folders only, never `~/.linggen` (the engine's own).
        assert_eq!(f[1].scope_in, want);
    }

    #[test]
    fn the_index_filters_ask_for_the_tree_and_the_parents_above_it() {
        let account = AccountScope::Home(None);
        let p = place_in("/Users/alex/w/linggen/skills", "/Users/alex/w/linggen");
        let f = p.index_filters(&account);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].scope_under, ["/Users/alex/w/linggen"]);
        assert!(f[0].scope_in.is_empty());
        // Only the parents above the root, never `~` (no row is filed there).
        assert!(f[1].scope_under.is_empty());
        assert_eq!(f[1].scope_in, ["/Users/alex/w"]);
        // A root directly under `~` has no parent to ask for.
        assert_eq!(place_in("/Users/alex/w", "/Users/alex/w").index_filters(&account).len(), 1);
        // A skill's session: its dir and below, no parents.
        let skill = place_in("/Users/alex/.linggen/skills/dj/data", "/Users/alex/w");
        let f = skill.index_filters(&account);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].scope_under, ["/Users/alex/.linggen/skills/dj"]);
    }

    #[test]
    fn a_skills_session_stops_at_its_own_dir() {
        let skill = "/Users/alex/.linggen/skills/dj";
        let p = place_in(&format!("{skill}/data"), skill);
        let rows: Vec<Row> = [skill, &format!("{skill}/data"), "/Users/alex/.linggen/skills", "/Users/alex/.linggen/skills/other", "/Users/alex/w"]
            .iter()
            .map(|d| rule(d, d, Some(d)))
            .collect();
        let (_, block, _) = render_index(rows, &p);
        assert_eq!(
            shown_dirs(&block),
            [format!("{skill}/data").as_str(), skill],
            "{block}"
        );
    }

    #[test]
    fn the_budget_cuts_the_furthest_folders_first_and_says_how_many() {
        let p = place_in("/Users/alex/w/a", "/Users/alex/w");
        let line = "x".repeat(300);
        let mut rows = Vec::new();
        // Near folders first by rank: the cwd, its parent, then 3 and 4 steps away.
        for dir in ["/Users/alex/w/a", "/Users/alex/w", "/Users/alex/w/b", "/Users/alex/w/c/d/e"] {
            for i in 0..12 {
                rows.push(rule(&format!("{dir}{i}"), dir, Some(&format!("{i}{line}"))));
            }
        }
        let (shown, block, skipped) = render_index(rows, &p);
        assert!(skipped > 0 && shown.len() + skipped == 48);
        assert!(block.chars().count() <= INDEX_BUDGET_CHARS, "{}", block.chars().count());
        assert!(block.contains("## Index — w/a\n"), "{block}");
        // What is shown is a prefix of the nearest-first order: no folder is
        // shown while a nearer one lost a row.
        let order = ["/Users/alex/w/a", "/Users/alex/w", "/Users/alex/w/b", "/Users/alex/w/c/d/e"];
        let last = shown.last().unwrap().scope.as_deref().unwrap();
        let at = order.iter().position(|d| *d == last).unwrap();
        assert!(shown.iter().filter(|r| r.scope.as_deref() == Some(last)).count() <= 12);
        for nearer in &order[..at] {
            assert_eq!(shown.iter().filter(|r| r.scope.as_deref() == Some(*nearer)).count(), 12);
        }
        assert!(at < 3, "the furthest folder was cut");
        assert!(
            block.ends_with(&format!(
                "({skipped} more row(s) of the furthest folders left out over the {INDEX_BUDGET_CHARS}-char budget — memory_search reaches them.)"
            )),
            "{}",
            &block[block.len().saturating_sub(200)..]
        );
    }

    #[test]
    fn the_index_respects_its_budget() {
        let p = place("/Users/alex/w/linggen/skills");
        let rows: Vec<Row> = (0..200)
            .map(|i| {
                rule(
                    &format!("row {i}"),
                    "/Users/alex/w/linggen/skills",
                    Some(&"x".repeat(70)),
                )
            })
            .collect();
        let (shown, block, skipped) = render_index(rows, &p);
        assert!(skipped > 0);
        assert_eq!(shown.len() + skipped, 200);
        assert!(block.contains("more row(s) of the furthest folders left out"));
        // The whole block, footer and note included, stays within budget.
        assert!(
            block.chars().count() <= INDEX_BUDGET_CHARS,
            "{}",
            block.chars().count()
        );
    }

    fn open_row(content: &str, at: &str) -> Row {
        let mut m = Row::new(content, MemoryType::Decision, Origin::Agent);
        m.status = crate::memory::Status::Todo;
        m.updated_at = Some(at.parse().unwrap());
        m
    }

    fn open_words() -> String {
        format!("{}\n- ", crate::ops::reminders::OPEN_HEADER)
    }

    #[test]
    fn the_open_block_has_its_words_and_one_line_per_row_in_the_order_given() {
        let old = open_row(
            "move the dentist\nsecond line stays out",
            "2026-12-01T12:00:00Z",
        );
        let new = open_row("pick the flight", "2026-12-03T12:00:00Z");
        let (shown, block, skipped) = render_open(vec![new.clone(), old.clone()], 0);
        assert_eq!((shown.len(), skipped), (2, 0));
        let want = format!(
            "{}pick the flight ({}, id={})\n- move the dentist ({}, id={})",
            open_words(),
            crate::ops::tasks::touched_day(&new),
            new.id,
            crate::ops::tasks::touched_day(&old),
            old.id
        );
        assert_eq!(block, want);
        assert!(!block.contains("second line"));
    }

    #[test]
    fn an_open_line_is_the_first_line_cut_at_160_characters() {
        let long = open_row(&"x".repeat(300), "2026-12-01T12:00:00Z");
        let line = open_line(&long);
        assert!(
            line.starts_with(&format!("- {} (", "x".repeat(160))),
            "{line}"
        );
        assert!(!line.contains(&"x".repeat(161)));
        // Counted in characters, not bytes.
        let zh = open_row(&"改".repeat(200), "2026-12-01T12:00:00Z");
        assert!(open_line(&zh).contains(&"改".repeat(160)));
        assert!(!open_line(&zh).contains(&"改".repeat(161)));
    }

    #[test]
    fn an_unwritten_row_is_dated_by_its_creation() {
        let mut r = Row::new("never edited", MemoryType::Fact, Origin::Agent);
        r.status = crate::memory::Status::Todo;
        assert_eq!(
            crate::ops::tasks::touched_day(&r),
            r.created_at
                .with_timezone(&Local)
                .format("%Y-%m-%d")
                .to_string()
        );
    }

    #[test]
    fn the_open_block_keeps_to_its_budget_and_counts_what_it_left_out() {
        let rows: Vec<Row> = (0..60)
            .map(|i| {
                open_row(
                    &format!("{i:02} {}", "y".repeat(100)),
                    &format!("2026-11-{:02}T12:00:00Z", 1 + i % 28),
                )
            })
            .collect();
        let given: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
        let (shown, block, skipped) = render_open(rows, 0);
        assert!(skipped > 0 && shown.len() + skipped == 60);
        assert!(
            block.chars().count() <= OPEN_BUDGET_CHARS,
            "{}",
            block.chars().count()
        );
        assert!(
            block.ends_with(&format!(
                "({skipped} more: task_get lists them)"
            )),
            "{block}"
        );
        // What is shown is a prefix of the order given (`ops::tasks`).
        let shown: Vec<String> = shown.iter().map(|r| r.id.clone()).collect();
        assert_eq!(shown, given[..shown.len()]);
    }

    #[test]
    fn all_rows_that_fit_carry_no_more_line() {
        let rows = vec![open_row("one", "2026-12-01T12:00:00Z")];
        let (_, block, skipped) = render_open(rows, 0);
        assert_eq!(skipped, 0);
        assert!(!block.contains("more:"));
    }

    #[test]
    fn tasks_about_other_folders_are_a_count_and_no_name() {
        let line = crate::ops::reminders::open_elsewhere(7);
        let (_, block, _) = render_open(vec![open_row("one", "2026-12-01T12:00:00Z")], 7);
        assert!(block.ends_with(&format!("\n{line}")), "{block}");
        // None of its own: that line alone, with no heading over an empty list.
        assert_eq!(render_open(vec![], 7).1, line);
    }

    #[test]
    fn no_open_rows_no_block() {
        let (shown, block, skipped) = render_open(vec![], 0);
        assert!(shown.is_empty() && block.is_empty() && skipped == 0);
        let s = SessionStart::build(vec![], vec![], (vec![], 0), String::new(), None);
        assert_eq!(s.open_block, "");
        assert_eq!(s.to_json()["open"], json!([]));
    }

    #[test]
    fn the_block_runs_profile_scope_open_index_upkeep() {
        let p = place("/Users/alex/w/linggen/skills");
        let mut core = Row::new("Alex — founder", MemoryType::Fact, Origin::User);
        core.tier = Tier::Core;
        let idx = rule("rules", "/Users/alex/w/linggen/skills", Some("the rule"));
        let open = open_row("not settled", "2026-12-01T12:00:00Z");
        let upkeep = render_upkeep(3, "2026-12-01", 0, UpkeepOffer::Local);
        let s = SessionStart::build(vec![core], vec![idx], (vec![open], 0), upkeep.clone(), Some(&p));
        let at = |needle: &str| {
            s.block
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} not in {}", s.block))
        };
        let order = [
            at("## Profile"),
            at("Memory scopes"),
            at("## Open tasks"),
            at("## Index"),
            at("memory upkeep:"),
        ];
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "{order:?}\n{}",
            s.block
        );
        assert!(s.block.ends_with(&upkeep));
        let json = s.to_json();
        assert_eq!(json["open"].as_array().unwrap().len(), 1);
        assert_eq!(json["open_block"], json!(s.open_block));
        assert_eq!(json["upkeep"], json!(upkeep));
        // An app's read-only start reads core_block and index_block alone.
        assert!(!json["core_block"].as_str().unwrap().contains("Open tasks"));
        assert!(!json["index_block"]
            .as_str()
            .unwrap()
            .contains("Open tasks"));
    }

    #[test]
    fn the_upkeep_line_keeps_its_words_and_dream_run_stays_on_this_machine() {
        assert_eq!(
            render_upkeep(1, "2026-12-01", 0, UpkeepOffer::Local),
            "",
            "one day is noise"
        );
        assert_eq!(render_upkeep(0, "", 0, UpkeepOffer::Local), "");
        assert_eq!(
            render_upkeep(2, "2026-12-01", 0, UpkeepOffer::Local),
            "memory upkeep: 2 days undreamed (oldest 2026-12-01) — offer to run the dream: /linggen:dream runs it with this session's model; memory_upkeep op=dream_run offloads it to the Linggen engine"
        );
        let remote = render_upkeep(2, "2026-12-01", 4, UpkeepOffer::Remote);
        assert_eq!(
            remote,
            "memory upkeep: 2 days undreamed (oldest 2026-12-01) — offer to run the dream: /linggen:dream runs it with this session's model\nmemory upkeep: 4 item(s) awaiting review — offer /linggen:solve (memory_upkeep op=chains kind=solve has the facts)"
        );
        assert!(!remote.contains("dream_run"));
    }

    #[test]
    fn an_old_host_that_asks_for_no_upkeep_gets_none() {
        let req: SessionStartRequest = serde_json::from_value(json!({"cwd": "/u/w/p"})).unwrap();
        assert!(req.upkeep.is_none());
        let req: SessionStartRequest = serde_json::from_value(json!({"upkeep": "remote"})).unwrap();
        assert_eq!(req.upkeep, Some(UpkeepOffer::Remote));
    }

    #[test]
    fn an_empty_store_renders_nothing() {
        let s = SessionStart::build(vec![], vec![], (vec![], 0), String::new(), None);
        assert_eq!(s.block, "");
    }
}
