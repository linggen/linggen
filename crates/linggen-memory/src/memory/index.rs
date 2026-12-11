//! Whether a row is in its directory's index, the list of standing rules
//! every session there starts with. Asked and said here and nowhere else
//! (the test below holds it): a row with a `summary` is in it, under that
//! line; a row without one is not. To take a row out is to clear its
//! `summary`. Core rows are never in it: they are shown whole.
//!
//! Until 2026-12 a flag beside the summary said so (`indexed`), and most
//! rows that were not in the index had a summary too. The store's step to
//! v3 (`ops::store_v3`) settled every summary by that flag
//! ([`unsettled_sql`]) and dropped the column. In JSON the flag is still
//! sent beside a summary, so a row of an older build's export or backup is
//! read as that build showed it ([`stored`]).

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

/// The summary of a row as JSON sent it: none where the flag does not
/// stand, and where it stands alone the line the index showed for it.
/// Every build sends the flag beside a summary (`types::Memory`'s JSON), so
/// an export from before the summary was the index restores as it read.
pub(super) fn stored(summary: Option<String>, flag: bool, content: &str) -> Option<String> {
    if !flag {
        return None;
    }
    summary.filter(|s| !s.trim().is_empty()).or_else(|| opening(content))
}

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

/// The line of a row that was put in the index without a summary.
fn opening(content: &str) -> Option<String> {
    line(content)
}

/// What a write says about the index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Asked {
    #[default]
    Nothing,
    /// In, under this line.
    In(String),
    /// In, under the line it has, else its opening: an older caller's
    /// `indexed: true` alone.
    InAsItIs,
    Out,
}

impl Asked {
    /// Read off the three ways a caller may say it: a `summary`, and an
    /// older one's `indexed` and `clear_summary`.
    pub(crate) fn of(summary: Option<&str>, indexed: Option<bool>, clear: bool) -> Self {
        match (indexed, summary.and_then(line)) {
            (Some(false), _) => Self::Out,
            (_, Some(line)) => Self::In(line),
            (Some(true), None) => Self::InAsItIs,
            (None, None) if clear => Self::Out,
            (None, None) => Self::Nothing,
        }
    }

    /// The summary the row has after the write: `was` before it, with
    /// `tier` and `content` as they are after it.
    pub(crate) fn summary(self, was: Option<&str>, tier: Tier, content: &str) -> Option<String> {
        if tier == Tier::Core {
            return None;
        }
        match self {
            Self::Nothing => was.map(str::to_string),
            Self::In(line) => Some(line),
            Self::InAsItIs => was.map(str::to_string).or_else(|| opening(content)),
            Self::Out => None,
        }
    }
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

/// The arguments of an `add` or `update` as every build reads them: what
/// they say about the index is said in the older words too, for a primary
/// one release older. An `update` whose whole change is an empty `summary`
/// clears it; beside other changes an empty one says nothing, since models
/// fill in fields they mean to leave alone.
pub(crate) fn in_older_words(verb: &str, args: &mut Value) {
    match verb {
        "add" => say_both(args),
        "add_batch" => {
            for row in args.get_mut("facts").and_then(Value::as_array_mut).into_iter().flatten() {
                say_both(row);
            }
        }
        "update" => {
            if let Some(fields) = args.as_object_mut() {
                read_empty_summary(fields);
            }
            say_both(args);
        }
        _ => {}
    }
}

/// An `update` whose whole change is an empty `summary`, said as what it
/// means.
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

fn say_both(args: &mut Value) {
    let flag = |name: &str| args.get(name).and_then(Value::as_bool);
    let said = Asked::of(
        args.get("summary").and_then(Value::as_str),
        flag("indexed"),
        flag("clear_summary") == Some(true),
    );
    match said {
        Asked::Nothing | Asked::InAsItIs => {}
        Asked::In(_) => args["indexed"] = json!(true),
        Asked::Out => {
            args["indexed"] = json!(false);
            args["clear_summary"] = json!(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};

    /// Where the question may be asked: here. Where the flag may be named
    /// at all: the column, the old fields callers still send, and the one
    /// line that puts it on a row on its way to another machine.
    #[test]
    fn only_this_file_asks_whether_a_row_is_in_the_index() {
        const ASKS: [&str; 7] = [
            "summary.is_some", "summary.is_none", "summary IS", "hook IS", "indexed = true", "indexed = false",
            "indexed IS",
        ];
        const MAY_NAME_THE_FLAG: [&str; 9] = [
            "memory/types.rs", "memory/schema.rs", "memory/store.rs",
            "ops/memory/dto.rs", "ops/memory/write.rs", "ops/memory/update.rs",
            "catalog/memory.rs", "cli/mod.rs", "cli/client.rs",
        ];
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
    fn a_stored_summary_counts_only_where_the_flag_stands() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(stored(some("tea"), true, "Alex drinks tea"), some("tea"));
        assert_eq!(stored(some("tea"), false, "Alex drinks tea"), None);
        assert_eq!(stored(None, true, "Alex drinks\n tea"), some("Alex drinks tea"));
        assert_eq!(stored(some(" "), true, "Alex"), some("Alex"));
        assert_eq!(stored(None, false, "Alex"), None);
    }

    #[test]
    fn what_a_write_says_in_old_words_and_new() {
        let row = |asked: Asked, was, tier| asked.summary(was, tier, "the text");
        let of = Asked::of;
        let some = |s: &str| Some(s.to_string());
        assert_eq!(row(of(Some("tea"), None, false), None, Tier::Episodic), some("tea"));
        assert_eq!(row(of(Some("tea"), Some(true), false), Some("was"), Tier::Semantic), some("tea"));
        assert_eq!(row(of(None, Some(true), false), None, Tier::Semantic), some("the text"));
        assert_eq!(row(of(None, Some(true), false), Some("was"), Tier::Semantic), some("was"));
        assert_eq!(row(of(Some("tea"), Some(false), false), Some("was"), Tier::Semantic), None);
        assert_eq!(row(of(None, None, true), Some("was"), Tier::Semantic), None);
        assert_eq!(row(of(Some(""), None, false), Some("was"), Tier::Semantic), some("was"));
        assert_eq!(row(of(Some("tea"), None, false), Some("was"), Tier::Core), None);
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
            in_older_words("update", &mut args);
            (args["clear_summary"].as_bool(), args["indexed"].as_bool())
        };
        let cleared = (Some(true), Some(false));
        assert_eq!(said(json!({"id": "a", "summary": ""})), cleared);
        assert_eq!(said(json!({"id": "a", "summary": "", "content": "", "global": false, "dream": true, "home": true})), cleared);
        assert_eq!(said(json!({"id": "a", "indexed": false})), cleared);
        for more in [json!({"content": "new words"}), json!({"status": "close"}), json!({"tier": "episodic"})] {
            let mut args = json!({"id": "a", "summary": ""});
            args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            assert_eq!(said(args), (None, None));
        }
        assert_eq!(said(json!({"id": "a", "summary": "tea"})), (None, Some(true)));
        assert_eq!(said(json!({"id": "a", "summary": null})), (None, None));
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
