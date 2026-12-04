//! `session_start`, the verb behind `POST /api/memory/session_start` — what
//! every host loads when a session begins, rendered once, in the daemon, so
//! every host injects the same text:
//!
//! - **core** — who the user is (`tier = core`). Every session.
//! - **candidates** — given a `cwd`, the scopes a row written here may take
//!   (see `memory::scope`), as one line the model reads once.
//! - **open** — given a `cwd`, the short-term rows with `status = solve` this
//!   session's recall could see, one line each, within [`OPEN_BUDGET_CHARS`].
//!   The agent updates THAT row when one moves on (`doc/memory-spec.md`
//!   "When the agent is told": said here once, never as a count per turn).
//! - **index** — given a `cwd`, the summaries of `indexed` rows filed at that
//!   directory or a parent, nearest first, within [`INDEX_BUDGET_CHARS`].
//!   One line each; the agent reads a row in full by its id (`memory_search` op=get).
//! - **upkeep** — only when the host asks (`upkeep`): the one line about
//!   undreamed days and review items, the block's last line.
//!
//! Everything else surfaces by subject through per-turn recall. A host that
//! sends no `cwd` gets core alone; `budget_chars` (sent by 1.9.0-era hosts)
//! is ignored.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::scope;
use crate::memory::{Filters, Memory as Row, RecallScope, SortOrder, Status, Tier};
use crate::ops::days::{self, DaysRequest};
use crate::ops::memory::dto::AccountScopeDTO;
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Core is meant to be a handful of rows; the cap keeps a runaway tag from
/// inflating every session.
const CORE_LIMIT: usize = 200;

/// The index's share of a session's start, in characters, across every
/// directory. Nearest directories fill it first.
pub const INDEX_BUDGET_CHARS: usize = 3000;

/// Indexed rows fetched per session start before the budget cut.
const INDEX_FETCH: usize = 500;

/// The open block's share of a session's start, in characters, words and
/// "more" line included.
pub const OPEN_BUDGET_CHARS: usize = 2000;

/// The most characters of a row's first line an open line carries.
const OPEN_LINE_CHARS: usize = 160;

/// Open rows fetched per session start before the budget cut.
const OPEN_FETCH: usize = 500;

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
    let mut index = Vec::new();
    if let Some(p) = &place {
        let filters = Filters {
            indexed: Some(true),
            scope_in: p
                .chain
                .iter()
                .map(|d| d.to_string_lossy().to_string())
                .collect(),
            ..Filters::of(account.clone())
        };
        for store in [&state.store, &state.episodic] {
            index.extend(
                store
                    .list(&filters, SortOrder::Newest, INDEX_FETCH, 0)
                    .await?,
            );
        }
    }
    let mut open = Vec::new();
    if let Some((_, _, root)) = paths(req.cwd.as_deref(), req.root.as_deref()) {
        // Short-term rows only, under the same scope rule as recall: the
        // store reads `scope_root` as a session root.
        let filters = Filters {
            status: Some(Status::Solve),
            scope_root: Some(root.to_string_lossy().to_string()),
            ..Filters::of(account)
        };
        open = state
            .episodic
            .list(&filters, SortOrder::Newest, OPEN_FETCH, 0)
            .await?;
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
}

/// `$HOME`, the session's cwd and its root, from the paths a host sent:
/// the root it sent, else found from the cwd. `None` without a cwd.
fn paths(cwd: Option<&str>, root: Option<&str>) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let home = scope::home();
    let cwd = scope::expand(cwd?, &home)?;
    let root = root
        .and_then(|r| scope::expand(r, &home))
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
        Some(Self {
            home,
            cwd,
            root,
            chain,
        })
    }

    fn display(&self, p: &Path) -> String {
        scope::display(p, &self.root, &self.home)
    }
}

fn line(row: &Row) -> String {
    format!("- {} (id={})", row.content.trim(), row.id)
}

/// One index line: the summary, or the content's opening when a row has none.
fn index_line(row: &Row) -> String {
    let text = row.summary.clone().unwrap_or_else(|| {
        let flat = row.content.split_whitespace().collect::<Vec<_>>().join(" ");
        if flat.chars().count() <= 80 {
            flat
        } else {
            format!("{}…", flat.chars().take(79).collect::<String>())
        }
    });
    format!("- {text} (id={})", row.id)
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
    /// `open` is every open row the session could see (the budget cuts it
    /// here); `upkeep` the upkeep line, empty when the host did not ask.
    pub fn build(
        core: Vec<Row>,
        index: Vec<Row>,
        open: Vec<Row>,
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
        let (index, index_block, skipped) = match place {
            Some(p) => render_index(index, p),
            None => (Vec::new(), String::new(), 0),
        };
        let (open, open_block, open_skipped) = render_open(open);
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
        let public = |rows: &[Row]| -> Vec<Value> {
            rows.iter()
                .map(|r| {
                    let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
                    if let Some(o) = v.as_object_mut() {
                        o.remove("vector");
                    }
                    v
                })
                .collect()
        };
        let candidates: Vec<Value> = self
            .candidates
            .iter()
            .map(|(path, shown)| json!({"path": path, "display": shown}))
            .collect();
        json!({
            "core": public(&self.core),
            "index": public(&self.index),
            "open": public(&self.open),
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

/// The words that open the block of rows not settled. Said once at session
/// start (and again after a compaction), with one example line.
const OPEN_HEADER: &str = "## Not settled yet\nWhen one of these moves on: read it by id, then memory_update THAT row: correct the top to what holds now, and add one line `[date] what changed`. Finished or given up: status=solved.\nExample line: [2026-12-02] moved to Wednesday, \"a few days later\"";

fn open_more_note(more: usize) -> String {
    format!("\n({more} more: memory_search op=list status=solve)")
}

/// The local day a row was last written (`updated_at`, else `created_at`).
fn written_day(row: &Row) -> String {
    let at: DateTime<Utc> = row.activity_timestamp();
    at.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

/// One open line: the row's first line cut at [`OPEN_LINE_CHARS`], the day it
/// was last written, its id.
fn open_line(row: &Row) -> String {
    let first = row.content.trim().lines().next().unwrap_or("").trim();
    let text: String = first.chars().take(OPEN_LINE_CHARS).collect();
    format!("- {text} ({}, id={})", written_day(row), row.id)
}

/// The rows not settled, latest written first, within
/// [`OPEN_BUDGET_CHARS`] (words and "more" line included). Returns the rows
/// shown, the block and how many the budget left out; no rows, no block.
fn render_open(mut rows: Vec<Row>) -> (Vec<Row>, String, usize) {
    if rows.is_empty() {
        return (rows, String::new(), 0);
    }
    rows.sort_by(|a, b| b.activity_timestamp().cmp(&a.activity_timestamp()));
    let lines: Vec<String> = rows.iter().map(open_line).collect();
    let size = |n: usize| {
        OPEN_HEADER.chars().count()
            + lines[..n]
                .iter()
                .map(|l| 1 + l.chars().count())
                .sum::<usize>()
    };
    let mut shown = rows.len();
    if size(shown) > OPEN_BUDGET_CHARS {
        let note = open_more_note(rows.len()).chars().count();
        shown = (0..=rows.len())
            .rev()
            .find(|n| size(*n) + note <= OPEN_BUDGET_CHARS)
            .unwrap_or(0);
    }
    let skipped = rows.len() - shown;
    rows.truncate(shown);
    let mut block = OPEN_HEADER.to_string();
    for l in &lines[..shown] {
        block.push('\n');
        block.push_str(l);
    }
    if skipped > 0 {
        block.push_str(&open_more_note(skipped));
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

/// The index, nearest directory first, newest first within one; cut at
/// [`INDEX_BUDGET_CHARS`]. Returns the rows shown, the block and how many
/// rows the budget skipped.
fn render_index(mut rows: Vec<Row>, place: &Place) -> (Vec<Row>, String, usize) {
    let depth = |r: &Row| {
        r.scope
            .as_deref()
            .and_then(|c| place.chain.iter().position(|d| d.to_string_lossy() == c))
            .unwrap_or(usize::MAX)
    };
    rows.retain(|r| depth(r) != usize::MAX);
    rows.sort_by(|a, b| {
        depth(a)
            .cmp(&depth(b))
            .then(b.activity_timestamp().cmp(&a.activity_timestamp()))
    });
    rows.dedup_by(|a, b| a.id == b.id);
    // The footer and the skipped note are part of the block, so the budget
    // pays for them first (the note sized for the most rows it could count).
    let reserve = INDEX_FOOTER.chars().count() + skipped_note(rows.len()).chars().count();
    let budget = INDEX_BUDGET_CHARS.saturating_sub(reserve);
    let mut shown: Vec<Row> = Vec::new();
    let mut out = String::new();
    let mut used = 0usize;
    let mut current: Option<String> = None;
    let mut skipped = 0usize;
    for row in rows {
        let dir = row.scope.clone().unwrap_or_default();
        let heading = (current.as_deref() != Some(dir.as_str()))
            .then(|| format!("## Index — {}\n", place.display(Path::new(&dir))));
        let entry = format!("{}\n", index_line(&row));
        let cost = heading.as_ref().map_or(0, |h| h.chars().count() + 1) + entry.chars().count();
        if used + cost > budget {
            skipped += 1;
            continue;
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
    if shown.is_empty() {
        return (shown, String::new(), skipped);
    }
    out.push_str(INDEX_FOOTER);
    if skipped > 0 {
        out.push_str(&skipped_note(skipped));
    }
    (shown, out, skipped)
}

const INDEX_FOOTER: &str = "\nThese are standing rows filed for this directory: read one in full by its id (memory_search op=get) when its summary bears on the task.";

fn skipped_note(skipped: usize) -> String {
    format!(
        "\n({skipped} more indexed row(s) over the {INDEX_BUDGET_CHARS}-char budget — memory_search reaches them.)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};

    #[test]
    fn the_block_is_core_rows_with_ids() {
        let mut core = Row::new("Alex — founder", MemoryType::Fact, Origin::User);
        core.tier = Tier::Core;
        let s = SessionStart::build(vec![core.clone()], vec![], vec![], String::new(), None);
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
    }

    #[test]
    fn an_old_host_sending_cwd_and_budget_still_parses() {
        let req: SessionStartRequest =
            serde_json::from_value(json!({"cwd": "/u/w/p", "budget_chars": 6000})).unwrap();
        assert!(!req.scope.is_named());
        assert!(req.core);
    }

    fn place(cwd: &str) -> Place {
        let home = PathBuf::from("/Users/alex");
        let cwd = PathBuf::from(cwd);
        Place {
            chain: scope::index_chain(&cwd, &home),
            root: PathBuf::from("/Users/alex/w/linggen/skills"),
            cwd,
            home,
        }
    }

    fn indexed(content: &str, cwd: &str, summary: Option<&str>) -> Row {
        let mut m = Row::new(content, MemoryType::Preference, Origin::User);
        m.scope = Some(cwd.into());
        m.summary = summary.map(str::to_string);
        m.indexed = true;
        m
    }

    #[test]
    fn the_index_is_nearest_first_under_dir_headings() {
        let p = place("/Users/alex/w/linggen/skills/lingjing");
        let far = indexed(
            "commit on main",
            "/Users/alex/w",
            Some("commit straight to main"),
        );
        let near = indexed(
            "rules in DESIGN",
            "/Users/alex/w/linggen/skills/lingjing",
            Some("写作规则见 DESIGN.md"),
        );
        let elsewhere = indexed("sanji", "/Users/alex/w/rust/sanji", Some("sanji"));
        let (shown, block, skipped) = render_index(vec![far.clone(), elsewhere, near.clone()], &p);
        assert_eq!(shown.len(), 2);
        assert_eq!(skipped, 0);
        let near_at = block.find("## Index — skills/lingjing").unwrap();
        let far_at = block.find("## Index — ~/w").unwrap();
        assert!(near_at < far_at, "{block}");
        assert!(block.contains(&format!("- 写作规则见 DESIGN.md (id={})", near.id)));
        assert!(!block.contains("sanji"));
    }

    #[test]
    fn the_index_respects_its_budget() {
        let p = place("/Users/alex/w/linggen/skills");
        let rows: Vec<Row> = (0..200)
            .map(|i| {
                indexed(
                    &format!("row {i}"),
                    "/Users/alex/w/linggen/skills",
                    Some(&"x".repeat(70)),
                )
            })
            .collect();
        let (shown, block, skipped) = render_index(rows, &p);
        assert!(skipped > 0);
        assert_eq!(shown.len() + skipped, 200);
        assert!(block.contains("more indexed row(s)"));
        // The whole block, footer and note included, stays within budget.
        assert!(
            block.chars().count() <= INDEX_BUDGET_CHARS,
            "{}",
            block.chars().count()
        );
    }

    #[test]
    fn a_hookless_row_shows_its_opening() {
        let r = indexed(&"y".repeat(200), "/x", None);
        let l = index_line(&r);
        assert!(l.starts_with("- yyyy"));
        assert!(l.contains("…"));
    }

    fn open_row(content: &str, at: &str) -> Row {
        let mut m = Row::new(content, MemoryType::Decision, Origin::Derived);
        m.status = Status::Solve;
        m.updated_at = Some(at.parse().unwrap());
        m
    }

    const OPEN_WORDS: &str = "## Not settled yet\nWhen one of these moves on: read it by id, then memory_update THAT row: correct the top to what holds now, and add one line `[date] what changed`. Finished or given up: status=solved.\nExample line: [2026-12-02] moved to Wednesday, \"a few days later\"\n- ";

    #[test]
    fn the_open_block_has_its_words_and_one_line_per_row_latest_first() {
        let old = open_row(
            "move the dentist\nsecond line stays out",
            "2026-12-01T12:00:00Z",
        );
        let new = open_row("pick the flight", "2026-12-03T12:00:00Z");
        let (shown, block, skipped) = render_open(vec![old.clone(), new.clone()]);
        assert_eq!((shown.len(), skipped), (2, 0));
        let want = format!(
            "{OPEN_WORDS}pick the flight ({}, id={})\n- move the dentist ({}, id={})",
            written_day(&new),
            new.id,
            written_day(&old),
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
        let mut r = Row::new("never edited", MemoryType::Fact, Origin::Derived);
        r.status = Status::Solve;
        assert_eq!(
            written_day(&r),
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
        let (shown, block, skipped) = render_open(rows);
        assert!(skipped > 0 && shown.len() + skipped == 60);
        assert!(
            block.chars().count() <= OPEN_BUDGET_CHARS,
            "{}",
            block.chars().count()
        );
        assert!(
            block.ends_with(&format!(
                "({skipped} more: memory_search op=list status=solve)"
            )),
            "{block}"
        );
        // Latest written first: what is shown is a prefix of the order.
        assert!(shown
            .windows(2)
            .all(|w| w[0].activity_timestamp() >= w[1].activity_timestamp()));
    }

    #[test]
    fn all_rows_that_fit_carry_no_more_line() {
        let rows = vec![open_row("one", "2026-12-01T12:00:00Z")];
        let (_, block, skipped) = render_open(rows);
        assert_eq!(skipped, 0);
        assert!(!block.contains("more:"));
    }

    #[test]
    fn no_open_rows_no_block() {
        let (shown, block, skipped) = render_open(vec![]);
        assert!(shown.is_empty() && block.is_empty() && skipped == 0);
        let s = SessionStart::build(vec![], vec![], vec![], String::new(), None);
        assert_eq!(s.open_block, "");
        assert_eq!(s.to_json()["open"], json!([]));
    }

    #[test]
    fn the_block_runs_profile_scope_open_index_upkeep() {
        let p = place("/Users/alex/w/linggen/skills");
        let mut core = Row::new("Alex — founder", MemoryType::Fact, Origin::User);
        core.tier = Tier::Core;
        let idx = indexed("rules", "/Users/alex/w/linggen/skills", Some("the rule"));
        let open = open_row("not settled", "2026-12-01T12:00:00Z");
        let upkeep = render_upkeep(3, "2026-12-01", 0, UpkeepOffer::Local);
        let s = SessionStart::build(vec![core], vec![idx], vec![open], upkeep.clone(), Some(&p));
        let at = |needle: &str| {
            s.block
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} not in {}", s.block))
        };
        let order = [
            at("## Profile"),
            at("Memory scopes"),
            at("## Not settled yet"),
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
        assert!(!json["core_block"].as_str().unwrap().contains("Not settled"));
        assert!(!json["index_block"]
            .as_str()
            .unwrap()
            .contains("Not settled"));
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
        let s = SessionStart::build(vec![], vec![], vec![], String::new(), None);
        assert_eq!(s.block, "");
    }
}
