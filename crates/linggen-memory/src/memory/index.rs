//! Whether a row is in its directory's index, the list of standing rules
//! every session there starts with. Asked and said here and nowhere else
//! (the test below holds it): a row with a `summary` is in it, under that
//! line; a row without one is not. To take a row out is to clear its
//! `summary`. Core rows are never in it: they are shown whole.
//!
//! The agent writes the summary, the nightly dream fills the ones that are
//! missing (Hanli 2026-12-17, `doc/memory-spec.md` § Scope & index): any
//! caller's line or clear is taken ([`Asked::In`], [`Asked::Out`]); a call
//! carrying the dream's stamp only fills a row that has none
//! ([`Asked::Fill`]), never rewrites or clears one. Only a long-term row
//! keeps a line: on an episodic or a core row it is dropped, never refused,
//! and the answer says why ([`Asked::settle`], under [`NOTE_KEY`]). A
//! `replace_ids` merge keeps its losers' line (`settle`'s `was`).
//!
//! Until 2026-12 a flag beside the summary said so (`indexed`), and most
//! rows that were not in the index had a summary too. The store's step to
//! v3 (`ops::store_v3`) settled every summary by that flag
//! ([`unsettled_sql`]) and dropped the column; no call or row JSON names
//! it any more.

use super::types::{Memory, Tier};
use serde_json::{json, Map, Value};

/// The longest a summary may be, in characters.
const MAX_CHARS: usize = 80;

/// Is the row in its directory's index?
pub fn in_index(row: &Memory) -> bool {
    row.summary.is_some()
}

/// [`in_index`] as a table is asked, where the table calls the summary
/// `column` (a v1 table: `hook`).
pub(super) fn sql(wanted: bool, column: &str) -> String {
    if wanted {
        format!("{column} IS NOT NULL")
    } else {
        format!("{column} IS NULL")
    }
}

/// The rows of a v2 table whose summary and retired flag do not say the
/// same: summaries of rows that are not in the index, where the table
/// calls the summary `column`, and rows in it that have none. Only the
/// store's step to v3 asks, before it drops the flag.
pub(super) fn unsettled_sql(column: &str) -> (String, String) {
    (
        format!("{column} IS NOT NULL AND (indexed IS NULL OR indexed = false)"),
        format!("{column} IS NULL AND indexed = true"),
    )
}

/// The rows of a v2 table its retired flag put in the index.
pub(super) const FLAGGED_SQL: &str = "indexed = true";

/// A summary as one line, trimmed, at most [`MAX_CHARS`] (cut with `…`
/// beyond); `None` when it says nothing.
fn line(raw: &str) -> Option<String> {
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= MAX_CHARS {
        return Some(line);
    }
    let cut: String = line.chars().take(MAX_CHARS - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// The line of a row that was put in the index without a summary (the v3
/// step, for a row its flag put there).
pub(super) fn opening(content: &str) -> Option<String> {
    line(content)
}

/// What the answer of a write whose summary was dropped says, under
/// [`NOTE_KEY`]: the row is not a standing rule (short-term).
pub const NOT_LONG_TERM: &str = "summary not taken: only a long-term row has an index line";

/// The same, for a core row: it is shown whole, never as a line.
pub const NOT_FOR_CORE: &str = "summary not taken: a core row is shown whole, not as an index line";

/// The same, for the dream's line or clear on a row that has one: the dream
/// only fills a missing line.
pub const THE_DREAM_ONLY_FILLS: &str = "summary kept: the dream only fills a missing line";

/// Where a write's answer says it ([`Asked::note`]): beside the row, never
/// in place of the row's own `summary`.
pub const NOTE_KEY: &str = "summary_note";

/// What a write says about the index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Asked {
    #[default]
    Nothing,
    /// In, under this line (an agent's, or anyone's but the dream's): the
    /// row's line from now on.
    In(String),
    /// The dream's line: taken only where the row has none.
    Fill(String),
    Out,
    /// The dream's clear: it fills, never takes a line away.
    DreamOut,
}

/// The summary a row has after a write, and what the answer says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settled {
    pub summary: Option<String>,
    /// Said under [`NOTE_KEY`]; `None` when the write's line or clear was
    /// taken, or there was none.
    pub note: Option<&'static str>,
}

impl Asked {
    /// Read off the two ways a caller may say it: a `summary`, and
    /// `clear_summary` (what an empty `summary` on its own becomes,
    /// [`read_empty_summary`]); `dream` = the call carries the dream's stamp
    /// (the raw stamp, not the tier warrant: the dream's call that also says
    /// `user_directed` is still the dream's).
    pub(crate) fn of(summary: Option<&str>, clear: bool, dream: bool) -> Self {
        match (summary.and_then(line), clear, dream) {
            (Some(line), _, false) => Self::In(line),
            (Some(line), _, true) => Self::Fill(line),
            (None, true, false) => Self::Out,
            (None, true, true) => Self::DreamOut,
            (None, false, _) => Self::Nothing,
        }
    }

    /// The summary the row has after the write, with `was` before it (for a
    /// new row, the line of the first row it replaces that has one) and
    /// `tier` as it is after it. Core has none, ever; a short-term row takes
    /// no new line (one it already has stays until cleared).
    pub(crate) fn settle(self, was: Option<&str>, tier: Tier) -> Settled {
        let was = was.map(str::to_string);
        let taken = |summary| Settled { summary, note: None };
        let kept = |note| Settled { summary: was.clone(), note: Some(note) };
        match (self, tier) {
            (Self::Nothing | Self::Out, Tier::Core) => taken(None),
            (Self::In(_) | Self::Fill(_) | Self::DreamOut, Tier::Core) => Settled { summary: None, note: Some(NOT_FOR_CORE) },
            (Self::Nothing, _) => taken(was),
            (Self::Out, _) => taken(None),
            (Self::In(_) | Self::Fill(_), Tier::Episodic) => kept(NOT_LONG_TERM),
            (Self::In(line), _) => taken(Some(line)),
            (Self::Fill(line), _) if was.is_none() => taken(Some(line)),
            (Self::Fill(_) | Self::DreamOut, _) => kept(THE_DREAM_ONLY_FILLS),
        }
    }
}

/// The line a new row that replaces `losers` keeps: the first of them (in
/// `replace_ids` order) that has one.
pub(crate) fn inherited<'a>(losers: impl IntoIterator<Item = &'a Memory>) -> Option<&'a str> {
    losers.into_iter().find_map(|row| row.summary.as_deref())
}

/// A row an equal text was written onto: in the index when either was,
/// under its own line first.
pub(crate) fn merge(merged: &mut Memory, candidate: &Memory) {
    if merged.tier != Tier::Core && !in_index(merged) {
        merged.summary = candidate.summary.clone();
    }
}

/// The fields of an `update` that name the row or the caller and change
/// nothing.
const NO_CHANGE: [&str; 7] = [
    "id", "episodic", "user_directed", "dream", "account", "home", "all_accounts",
];

/// An `update` whose whole change is an empty `summary`, said as what it
/// means (`clear_summary`); beside other changes an empty one says
/// nothing, since models fill in fields they mean to leave alone. Asked on
/// every call (`call::run`), and at the MCP doors before their check drops
/// empty fields (`catalog::memory::said_empty`).
pub(crate) fn read_empty_summary(fields: &mut Map<String, Value>) {
    if only_empties_the_summary(fields) {
        fields.remove("summary");
        fields.insert("clear_summary".into(), json!(true));
    }
}

fn only_empties_the_summary(fields: &Map<String, Value>) -> bool {
    // Off is no change either: a model fills in `global: false` too.
    let empty = |v: &Value| match v {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) => s.trim().is_empty(),
        _ => false,
    };
    fields.get("summary").is_some_and(|s| s.is_string() && empty(s))
        && fields
            .iter()
            .all(|(name, v)| NO_CHANGE.contains(&name.as_str()) || empty(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};

    /// Where the question may be asked: here. Where the retired flag may be
    /// named at all: the column, in the table's code and the v3 step.
    #[test]
    fn only_this_file_asks_whether_a_row_is_in_the_index() {
        const ASKS: [&str; 7] = [
            "summary.is_some", "summary.is_none", "summary IS", "hook IS", "indexed = true", "indexed = false",
            "indexed IS",
        ];
        // The table's column, and the door that refuses the retired name.
        const MAY_NAME_THE_FLAG: [&str; 4] =
            ["memory/schema.rs", "memory/store.rs", "ops/store_v3.rs", "call/mod.rs"];
        fn scan(dir: &std::path::Path, root: &std::path::Path) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, root);
                    continue;
                }
                let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
                if !name.ends_with(".rs") || name == "memory/index.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let production = text.split("#[cfg(test)]\nmod tests").next().unwrap();
                for line in production.lines().filter(|l| !l.trim_start().starts_with("//")) {
                    assert!(!ASKS.iter().any(|a| line.contains(a)), "{name}: {line}");
                    let named = line.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "indexed");
                    assert!(!named || MAY_NAME_THE_FLAG.contains(&name.as_str()), "{name}: {line}");
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        scan(&src, &src);
    }

    #[test]
    fn what_a_write_says_about_the_index() {
        let row = |asked: Asked, was, tier| asked.settle(was, tier).summary;
        let by_agent = |summary, clear| Asked::of(summary, clear, false);
        let some = |s: &str| Some(s.to_string());
        assert_eq!(row(by_agent(Some("tea"), false), None, Tier::Semantic), some("tea"));
        assert_eq!(row(by_agent(Some("tea"), false), Some("was"), Tier::Semantic), some("tea"));
        assert_eq!(row(by_agent(None, true), Some("was"), Tier::Semantic), None);
        assert_eq!(row(by_agent(Some(""), false), Some("was"), Tier::Semantic), some("was"));
        assert_eq!(row(by_agent(None, false), Some("was"), Tier::Semantic), some("was"));
        assert_eq!(row(by_agent(Some("tea"), false), Some("was"), Tier::Core), None);
        assert_eq!(opening("Alex drinks\n tea").as_deref(), Some("Alex drinks tea"));
    }

    /// The agent writes the line; a short-term row takes none (what it has
    /// stays, a clear still works) and a core row is never a line.
    #[test]
    fn only_a_long_term_row_takes_a_line() {
        let said = Asked::of(Some("tea"), false, false);
        let semantic = said.clone().settle(None, Tier::Semantic);
        assert_eq!((semantic.summary.as_deref(), semantic.note), (Some("tea"), None));
        let episodic = said.clone().settle(None, Tier::Episodic);
        assert_eq!((episodic.summary, episodic.note), (None, Some(NOT_LONG_TERM)));
        let kept = said.clone().settle(Some("was"), Tier::Episodic);
        assert_eq!((kept.summary.as_deref(), kept.note), (Some("was"), Some(NOT_LONG_TERM)));
        let core = said.settle(Some("was"), Tier::Core);
        assert_eq!((core.summary, core.note), (None, Some(NOT_FOR_CORE)));
        let cleared = Asked::of(None, true, false).settle(Some("was"), Tier::Episodic);
        assert_eq!((cleared.summary, cleared.note), (None, None));
        assert_eq!(Asked::of(Some(""), false, false), Asked::Nothing);
        assert_eq!(Asked::of(None, false, false).settle(None, Tier::Episodic).note, None);
    }

    /// The dream fills a missing line and nothing else: a line on a row that
    /// has one, or a clear, changes nothing and is said as kept.
    #[test]
    fn the_dream_only_fills_a_missing_line() {
        let dream = |summary, clear| Asked::of(summary, clear, true);
        let filled = dream(Some("tea"), false).settle(None, Tier::Semantic);
        assert_eq!((filled.summary.as_deref(), filled.note), (Some("tea"), None));
        for asked in [dream(Some("coffee"), false), dream(None, true), dream(Some(""), true)] {
            let kept = asked.clone().settle(Some("tea"), Tier::Semantic);
            assert_eq!((kept.summary.as_deref(), kept.note), (Some("tea"), Some(THE_DREAM_ONLY_FILLS)), "{asked:?}");
        }
        let episodic = dream(Some("tea"), false).settle(None, Tier::Episodic);
        assert_eq!((episodic.summary, episodic.note), (None, Some(NOT_LONG_TERM)));
        assert_eq!(dream(None, false).settle(Some("tea"), Tier::Semantic).summary.as_deref(), Some("tea"));
    }

    #[test]
    fn a_new_row_keeps_the_first_line_of_the_rows_it_replaces() {
        let row = |summary: Option<&str>| {
            let mut row = Memory::new("x", MemoryType::Fact, Origin::User);
            row.summary = summary.map(str::to_string);
            row
        };
        let losers = [row(None), row(Some("tea first")), row(Some("coffee"))];
        assert_eq!(inherited(&losers), Some("tea first"));
        assert_eq!(inherited(&[row(None)]), None);
    }

    #[test]
    fn a_long_summary_is_cut_to_one_line() {
        assert_eq!(line("  a\n b "), Some("a b".into()));
        assert_eq!(line(" \n "), None);
        let cut = line(&"x".repeat(200)).unwrap();
        assert_eq!(cut.chars().count(), MAX_CHARS);
        assert!(cut.ends_with('…'));
    }

    /// An empty summary clears when it is the whole change, and is no word
    /// at all when a model filled it in beside another.
    #[test]
    fn an_empty_summary_clears_only_on_its_own() {
        let said = |mut args: Value| {
            read_empty_summary(args.as_object_mut().unwrap());
            args["clear_summary"].as_bool()
        };
        assert_eq!(said(json!({"id": "a", "summary": ""})), Some(true));
        assert_eq!(said(json!({"id": "a", "summary": "", "content": "", "global": false, "dream": true, "home": true})), Some(true));
        for more in [json!({"content": "new words"}), json!({"status": "close"}), json!({"tier": "episodic"})] {
            let mut args = json!({"id": "a", "summary": ""});
            args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            assert_eq!(said(args), None);
        }
        assert_eq!(said(json!({"id": "a", "summary": "tea"})), None);
        assert_eq!(said(json!({"id": "a", "summary": null})), None);
    }

    #[test]
    fn a_merge_fills_an_empty_line_and_never_a_core_rows() {
        let mut row = Memory::new("x", MemoryType::Fact, Origin::User);
        let mut other = row.clone();
        other.summary = Some("tea".into());
        merge(&mut row, &other);
        assert!(in_index(&row));
        other.summary = Some("coffee".into());
        merge(&mut row, &other);
        assert_eq!(row.summary.as_deref(), Some("tea"));
        let mut core = Memory::new("x", MemoryType::Fact, Origin::User);
        core.tier = Tier::Core;
        merge(&mut core, &other);
        assert!(!in_index(&core));
    }
}
