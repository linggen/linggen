//! [`MemoryStore`] — LanceDB wrapper around one memory table.
//!
//! The store is opened once per `ling-mem` invocation (CLI is one-shot in
//! v0.1). It owns a LanceDB [`Connection`] and a [`Table`] handle for one
//! table; the table is auto-created on first open if missing. `open_semantic`
//! binds the `semantic` table (curated long-term memory), `open_episodic`
//! the `episodic` table (staged short-term memory) — same connection, same
//! schema, per-table ANN-index isolation.
//!
//! Each column of a row: `doc/memory-spec.md` § Fields. This module holds the
//! storage primitives: `open_semantic`, `insert`, `get`.

use super::schema::{
    build_schema, memories_to_record_batch, record_batch_to_memories, EPISODIC_TABLE_NAME,
    SEMANTIC_TABLE_NAME,
};
use super::scope::RecallScope;
use super::types::{LastWriter, Memory, MemoryType, Origin, Status, Tier};
use anyhow::{anyhow, Context, Result};
use arrow_array::{Array, RecordBatch, RecordBatchIterator, RecordBatchReader};
use chrono::{DateTime, NaiveDate, SubsecRound, Utc};
use futures::TryStreamExt;
use lancedb::{
    connect,
    query::{ExecutableQuery, QueryBase},
    table::NewColumnTransform,
    Connection, DistanceType, Table,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The Lance file format new tables are written in (lancedb's
/// `new_table_data_storage_version`), pinned at the version memory has
/// always written. Existing tables keep the format they were made with.
const NEW_TABLE_FILE_FORMAT: (&str, &str) = ("new_table_data_storage_version", "2.1");

/// Whose rows a query sees. One account at a time, always: the store holds
/// the home account's memory and every other account's that wrote here —
/// a phone's person, or another account signed in at this machine — and a
/// recall that mixed them would hand one person the other's life.
///
/// Which scope a caller gets is decided once, when its call is fitted
/// (`call::who`); this type only renders it.
#[derive(Debug, Clone, PartialEq)]
pub enum AccountScope {
    /// The home account's rows: every row with no account, and the rows
    /// stamped with its id (`None`: a home with no account yet — the
    /// unstamped rows alone).
    Home(Option<String>),
    /// One other account's rows, and only those.
    Id(String),
    /// Everyone's. For maintenance that walks the whole store (a backup, a
    /// device's re-stamp), never a person's read.
    Any,
}

impl AccountScope {
    /// The scope a fitted request names: `all_accounts` beats the rest;
    /// `home` with an `account` is that home account, `home` alone a home
    /// with no account yet; an `account` alone is that account. A request
    /// that names none is the unstamped rows alone.
    pub fn from_args(account: Option<String>, home: bool, all_accounts: bool) -> Self {
        if all_accounts {
            return Self::Any;
        }
        let account = account
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty());
        match (account, home) {
            (Some(id), false) => Self::Id(id),
            (id, _) => Self::Home(id),
        }
    }

    /// The key a per-account sidecar keeps this scope's data under: the home
    /// account is one key whether or not the machine is signed in, any other
    /// account has its own. `None` for [`Self::Any`], which is no person's.
    pub fn slot(&self) -> Option<String> {
        match self {
            Self::Home(_) => Some("home".into()),
            Self::Id(id) => Some(format!("account:{id}")),
            Self::Any => None,
        }
    }

    /// Does a row fall inside this scope? The post-fetch twin of the SQL
    /// clause, for the by-id verbs (`get` / `update` / `delete`) that
    /// fetch first and must not touch another person's row.
    pub fn admits(&self, fact: &Memory) -> bool {
        self.admits_account(fact.account_id.as_deref())
    }

    /// [`Self::admits`] for a row known by its account alone.
    pub fn admits_account(&self, account: Option<&str>) -> bool {
        match (self, account) {
            (Self::Any, _) => true,
            (Self::Home(_), None) => true,
            (Self::Home(home), Some(id)) => home.as_deref() == Some(id),
            (Self::Id(mine), Some(id)) => mine == id,
            (Self::Id(_), None) => false,
        }
    }

    /// Is this the home account's scope (the one that holds the unstamped
    /// rows)?
    pub fn is_home(&self) -> bool {
        matches!(self, Self::Home(_))
    }

    /// The SQL twin of [`Self::admits`]; `None` = no clause (everyone's).
    fn sql(&self) -> Option<String> {
        match self {
            Self::Home(None) => Some("account_id IS NULL".to_string()),
            Self::Home(Some(id)) => Some(format!(
                "(account_id IS NULL OR account_id = '{}')",
                escape_sql(id)
            )),
            Self::Id(id) => Some(format!("account_id = '{}'", escape_sql(id))),
            Self::Any => None,
        }
    }
}

/// Filter criteria shared by [`MemoryStore::search`] and [`MemoryStore::list`].
///
/// All filter fields combine with AND. Within `types` and `apps`, any one
/// entry matches (OR). Every filter names whose rows it reads: outside
/// tests it is made only by [`Filters::of`] (or with every field named), so
/// no query can leave the account out.
#[derive(Debug, Clone)]
pub struct Filters {
    /// Rows scoped to any of these skills' dirs (`~/.linggen/skills/<name>`
    /// and below). The phone's pull: "the rows of any app I run".
    pub apps: Vec<String>,
    /// Only the rows in their directory's index, or only the rest (`index`).
    pub in_index: Option<bool>,
    /// Only rows whose `scope` is exactly one of these — the index query.
    pub scope_in: Vec<String>,
    /// Only rows whose `scope` is one of these directories or below it
    /// (OR within) — the index query's project half; `scope_in` is its
    /// parents.
    pub scope_under: Vec<String>,
    /// No app's own rows (those under `~/.linggen/skills` but the person's). Set by
    /// [`Filters::for_search`] on a search outside a skill: weights replace
    /// the scope filter there, but app rows stay out of non-app recall.
    pub no_skills: bool,
    /// Set by the store, never by callers: the table still carries the v1
    /// `contexts` column (migration not yet accepted), so app and skill
    /// scopes also match rows tagged with the app's name there.
    pub(crate) legacy_contexts: bool,
    /// Set by the store, never by callers: the table still names the scope
    /// column `cwd` (the v1 name), so the SQL says `cwd`.
    pub(crate) legacy_cwd: bool,
    /// Set by the store, never by callers: the table still names the
    /// summary column `hook` (the v1 name).
    pub(crate) legacy_hook: bool,
    /// The table is the short-term one, whose rows are dated by their life
    /// clock. Set by the store, never by a caller.
    pub(crate) short_term: bool,
    /// Whose rows; see [`AccountScope`].
    pub account: AccountScope,
    pub types: Vec<MemoryType>,
    /// Rows of none of these types. Per-turn recall skips `preference`
    /// rows because session start already loaded them.
    pub exclude_types: Vec<MemoryType>,
    pub origin: Option<Origin>,
    pub tier: Option<Tier>,
    /// Only rows whose status is one of these; empty = any. Which sets
    /// mean what is `ops::memory::settle`'s.
    pub status: Vec<Status>,
    /// Leave out rows whose status is one of these.
    pub status_not: Vec<Status>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    /// Only rows about something that happened on this local day or later, by
    /// `occurred_at`, else `created_at`: the same clock in both tables,
    /// unlike `since`, which in the short-term one is the dream's day.
    pub happened_from: Option<NaiveDate>,
    /// Only rows about something that happened on this local day or before.
    pub happened_to: Option<NaiveDate>,
    /// Only rows that have one of these uses (ids of `memory::uses`).
    pub uses: Vec<String>,
    /// Only rows last written before this instant (`updated_at`, else
    /// `created_at`): what `list past_ttl` asks, the SQL twin of
    /// `memory::expiry::expired`, so it agrees with the sweep.
    pub written_before: Option<DateTime<Utc>>,
    /// Only rows last written at or after this instant (`updated_at`, else
    /// `created_at`, never the back-dated `occurred_at`). A judged day's new
    /// work is exactly its rows written since the day's `remembered_at`.
    pub written_since: Option<DateTime<Utc>>,
    /// Narrow to a single `source_session` id. Used by dashboard
    /// deep-links (`?session=<sid>`) to show only rows the agent wrote
    /// during one engine session.
    pub source_session: Option<String>,
    /// The session's recall scope, given as its root (or cwd): see
    /// [`RecallScope`]. On `list` it filters in SQL: an owner root sees rows
    /// under it, rows at its parents and rows about the person
    /// (`scope::is_persons`); a skill's dir sees only rows under it; `$HOME`,
    /// `~/.linggen` and temp dirs see only rows about the person. On search ([`Filters::for_search`]) a skill's dir
    /// still filters the same way; any other root weighs every non-app row
    /// by its directory's distance ([`super::scope::Kin`]) instead.
    pub scope_root: Option<String>,
    /// With a `scope_root` that is a skill's dir: the asker is the owner's own
    /// agent standing at that app, so it reads what it reads at home beside
    /// the app's rows. Other apps' rows stay out.
    pub whole_memory: bool,
    /// Include archived rows (`expired_at IS NOT NULL`). Default `false`:
    /// live memory only — the archive exists for provenance and unpack,
    /// not for recall.
    pub include_expired: bool,
    /// Only the rows one survivor replaced — the unpack query for a merge
    /// or digest. Implies `include_expired` (the members are archived by
    /// definition).
    pub superseded_by: Option<String>,
}

/// Tests read the rows they wrote, which carry no account: the unstamped
/// rows alone. Only tests have a default — production code names whose
/// rows it reads ([`Filters::of`]).
#[cfg(test)]
impl Default for Filters {
    fn default() -> Self {
        Self::of(AccountScope::Home(None))
    }
}

impl Filters {
    /// Every row of `account`, no other criterion — the base every query
    /// outside tests starts from.
    pub fn of(account: AccountScope) -> Self {
        Self {
            apps: Vec::new(),
            in_index: None,
            scope_in: Vec::new(),
            scope_under: Vec::new(),
            no_skills: false,
            legacy_contexts: false,
            legacy_cwd: false,
            legacy_hook: false,
            short_term: false,
            account,
            types: Vec::new(),
            exclude_types: Vec::new(),
            origin: None,
            tier: None,
            status: Vec::new(),
            status_not: Vec::new(),
            since: None,
            until: None,
            happened_from: None,
            happened_to: None,
            uses: Vec::new(),
            written_before: None,
            written_since: None,
            source_session: None,
            scope_root: None,
            whole_memory: false,
            include_expired: false,
            superseded_by: None,
        }
    }

    /// No selective criterion set. `include_expired` alone doesn't count —
    /// it widens rather than narrows. The `forget` guard keys on this
    /// (NOT on `to_sql()` returning `None`, which the always-on archive
    /// gate would defeat: an empty filter still renders
    /// `expired_at IS NULL`).
    pub fn is_empty(&self) -> bool {
        // `account` deliberately doesn't count: it narrows to a person, and
        // "forget everyone this person is" must be a by-id decision, not a
        // filter that reads like a scope.
        self.apps.is_empty()
            && self.in_index.is_none()
            && self.scope_in.is_empty()
            && self.scope_under.is_empty()
            && !self.no_skills
            && self.types.is_empty()
            && self.origin.is_none()
            && self.tier.is_none()
            && self.status.is_empty()
            && self.status_not.is_empty()
            && self.since.is_none()
            && self.until.is_none()
            && self.happened_from.is_none()
            && self.happened_to.is_none()
            && self.uses.is_empty()
            && self.written_before.is_none()
            && self.written_since.is_none()
            && self.source_session.is_none()
            && self.scope_root.is_none()
            && self.superseded_by.is_none()
    }

    /// The rendered WHERE clause, for tests outside this module.
    #[cfg(test)]
    pub(crate) fn to_sql_for_test(&self) -> String {
        self.to_sql().unwrap_or_default()
    }

    /// Render this filter set as a SQL WHERE-clause fragment (without the
    /// `WHERE` keyword itself). Returns `None` only when no clause renders
    /// at all (an empty filter with `include_expired` set); the default
    /// archive gate means an otherwise-empty filter still renders
    /// `expired_at IS NULL`.
    ///
    /// `since` / `until` (and a `day`) compare against the table's own
    /// clock: long-term rows by when it happened, short-term ones by
    /// `memory::expiry::day_clock`, the day the dream judges them on.
    fn to_sql(&self) -> Option<String> {
        let mut clauses: Vec<String> = Vec::new();
        let home = super::scope::home();

        if !self.apps.is_empty() {
            let or = self
                .apps
                .iter()
                .map(|name| {
                    let dir = home.join(super::scope::SKILLS_REL).join(name);
                    self.skill_sql(&dir.to_string_lossy(), name)
                })
                .collect::<Vec<_>>()
                .join(" OR ");
            clauses.push(format!("({or})"));
        }

        if let Some(wanted) = self.in_index {
            let column = if self.legacy_hook { "hook" } else { "summary" };
            clauses.push(super::index::sql(wanted, column));
        }

        if self.no_skills {
            clauses.push(format!("({})", self.no_app_sql(&home)));
        }

        if !self.scope_in.is_empty() {
            let list = self
                .scope_in
                .iter()
                .map(|c| format!("'{}'", escape_sql(c)))
                .collect::<Vec<_>>()
                .join(", ");
            clauses.push(format!("{} IN ({list})", self.col()));
        }

        if !self.scope_under.is_empty() {
            let or = self
                .scope_under
                .iter()
                .map(|d| self.subtree_sql(d))
                .collect::<Vec<_>>()
                .join(" OR ");
            clauses.push(format!("({or})"));
        }

        if let Some(clause) = self.account.sql() {
            clauses.push(clause);
        }

        if !self.types.is_empty() {
            let or = self
                .types
                .iter()
                .map(|t| format!("type = '{}'", t.as_str()))
                .collect::<Vec<_>>()
                .join(" OR ");
            clauses.push(format!("({or})"));
        }

        if !self.exclude_types.is_empty() {
            let list = self
                .exclude_types
                .iter()
                .map(|t| format!("'{}'", t.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            clauses.push(format!("type NOT IN ({list})"));
        }

        // NOTE: `from` is intentionally NOT pushed as a SQL clause here.
        // The column name `from` is a SQL keyword, and LanceDB / DataFusion
        // returns 0 rows for `"from" = 'value'` even though the column does
        // hold values that match — likely a parser bug in the keyword path.
        // Origin filtering happens post-fetch in `apply_origin_filter` below;
        // skipping it in SQL avoids the keyword collision entirely. If the
        // upstream parser is fixed later, restore the SQL clause and drop the
        // post-filter for one less Rust pass over the rows.

        // Unlike `from`, `tier` is not a SQL keyword, so the plain equality
        // clause is safe to push down — no post-fetch filter needed.
        if let Some(t) = self.tier {
            clauses.push(format!("tier = '{}'", t.as_str()));
        }
        if !self.status.is_empty() {
            clauses.push(status_sql(&self.status, true));
        }
        if !self.status_not.is_empty() {
            clauses.push(status_sql(&self.status_not, false));
        }

        // The SQL twin of the dates in `memory::expiry::day_clock`
        // (short-term) and `Memory::effective_timestamp` (long-term).
        let dated = if self.short_term {
            "COALESCE(updated_at, occurred_at, created_at)"
        } else {
            "COALESCE(occurred_at, created_at)"
        };

        if let Some(since) = self.since {
            clauses.push(format!(
                "{dated} >= TIMESTAMP '{}'",
                since.format("%Y-%m-%d %H:%M:%S%.6f")
            ));
        }

        if let Some(until) = self.until {
            clauses.push(format!(
                "{dated} < TIMESTAMP '{}'",
                until.format("%Y-%m-%d %H:%M:%S%.6f")
            ));
        }

        if let Some(day) = self.happened_from {
            clauses.push(happened_sql(">=", day));
        }
        if let Some(next) = self.happened_to.and_then(|day| day.succ_opt()) {
            clauses.push(happened_sql("<", next));
        }

        if !self.uses.is_empty() {
            let list: Vec<String> = self.uses.iter().map(|u| format!("'{}'", escape_sql(u))).collect();
            clauses.push(format!("array_has_any(uses, make_array({}))", list.join(", ")));
        }

        if let Some(before) = self.written_before {
            clauses.push(format!(
                "COALESCE(updated_at, created_at) < TIMESTAMP '{}'",
                before.format("%Y-%m-%d %H:%M:%S%.6f")
            ));
        }

        if let Some(written) = self.written_since {
            clauses.push(format!(
                "COALESCE(updated_at, created_at) >= TIMESTAMP '{}'",
                written.format("%Y-%m-%d %H:%M:%S%.6f")
            ));
        }

        if let Some(sid) = &self.source_session {
            clauses.push(format!("source_session = '{}'", escape_sql(sid)));
        }

        // Archive gate. Ordinary queries see live rows only; the unpack
        // query (`superseded_by`) targets archived members and implies
        // include_expired.
        if let Some(succ) = &self.superseded_by {
            clauses.push(format!("superseded_by = '{}'", escape_sql(succ)));
        } else if !self.include_expired {
            clauses.push("expired_at IS NULL".to_string());
        }

        if let Some(p) = &self.scope_root {
            clauses.push(match RecallScope::of(p, &home) {
                RecallScope::Skill { dir, .. } if self.whole_memory => {
                    format!("({} OR {})", self.no_app_sql(&home), self.subtree_sql(&dir))
                }
                scope => self.recall_sql(&scope, &home),
            });
        }

        if clauses.is_empty() {
            None
        } else {
            Some(clauses.join(" AND "))
        }
    }
}

/// How a search weighs each candidate row by its scope. `None` root: the
/// session sent a path that does not parse — every filed row is far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeWeigher {
    pub root: Option<PathBuf>,
}

impl ScopeWeigher {
    pub fn weight(&self, scope: Option<&str>, home: &Path) -> f32 {
        super::scope::Kin::of(self.root.as_deref(), scope, home).weight()
    }
}

impl Filters {
    /// The filter a search runs, and how it weighs rows. A skill's own
    /// session keeps its hard filter (only its rows, no weights: app
    /// isolation is a standing rule), unless the asker has the owner's whole
    /// memory there ([`Filters::whole_memory`]). Any other `scope_root` stops
    /// filtering by scope and weighs instead, minus every app's rows. No
    /// `scope_root`: unchanged, unweighted.
    pub fn for_search(&self) -> (Filters, Option<ScopeWeigher>) {
        let Some(raw) = &self.scope_root else {
            return (self.clone(), None);
        };
        let home = super::scope::home();
        let root = super::scope::expand(raw, &home);
        if let RecallScope::Skill { .. } = RecallScope::of(raw, &home) {
            return (self.clone(), self.whole_memory.then_some(ScopeWeigher { root }));
        }
        let mut f = self.clone();
        f.scope_root = None;
        f.no_skills = true;
        (f, Some(ScopeWeigher { root }))
    }

    /// Every row but the apps' own: those under `~/.linggen/skills` that are
    /// not the person's.
    fn no_app_sql(&self, home: &Path) -> String {
        let skills = home.join(super::scope::SKILLS_REL);
        format!("{} OR NOT ({})", self.person_sql(home), self.subtree_sql(&skills.to_string_lossy()))
    }

    /// Rows about the person: `scope::is_persons` in SQL.
    fn person_sql(&self, home: &Path) -> String {
        let mut or = format!("{} IS NULL", self.col());
        for dir in super::scope::own_talk_dirs(home) {
            or.push_str(&format!(" OR {}", self.subtree_sql(&dir.to_string_lossy())));
        }
        or
    }

    /// A directory and everything under it. The trailing separator on the
    /// LIKE keeps `…/linggen` from claiming `…/linggen-mobile`.
    fn subtree_sql(&self, dir: &str) -> String {
        let p = escape_sql(dir.trim_end_matches('/'));
        let c = self.col();
        format!("{c} = '{p}' OR {c} LIKE '{p}/%'")
    }

    /// The scope column's name on this table: `scope`, or `cwd` on a v1
    /// table not yet renamed.
    fn col(&self) -> &'static str {
        if self.legacy_cwd {
            "cwd"
        } else {
            "scope"
        }
    }

    /// One skill's rows: under its dir — and, while the v1 `contexts`
    /// column survives, rows tagged with its name (the old namespace).
    fn skill_sql(&self, dir: &str, name: &str) -> String {
        let mut or = self.subtree_sql(dir);
        if self.legacy_contexts {
            or.push_str(&format!(" OR array_has(contexts, '{}')", escape_sql(name)));
        }
        format!("({or})")
    }

    fn recall_sql(&self, scope: &RecallScope, home: &Path) -> String {
        match scope {
            RecallScope::Owner { root, ancestors } => {
                let mut or = format!("{} OR {}", self.person_sql(home), self.subtree_sql(root));
                if !ancestors.is_empty() {
                    let list = ancestors
                        .iter()
                        .map(|a| format!("'{}'", escape_sql(a)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    or.push_str(&format!(" OR {} IN ({list})", self.col()));
                }
                format!("({or})")
            }
            // A skill's own session sees its dir only — never the old tag,
            // which coding sessions also wrote on their notes about the app.
            // (The phone's `apps` pull keeps the tag until the drop, see
            // `skill_sql`; its rows are filtered to the person's types.)
            RecallScope::Skill { dir, .. } => format!("({})", self.subtree_sql(dir)),
            RecallScope::NoRoot => format!("({})", self.person_sql(home)),
        }
    }
}

/// Apply the `origin` filter post-fetch. `Filters::to_sql` deliberately
/// skips `from` because LanceDB / DataFusion mis-handles the SQL keyword
/// even when double-quoted (returns 0 rows). Cheap O(N) over the limited
/// row set we already pulled.
fn apply_origin_filter(facts: &mut Vec<Memory>, origin: Option<Origin>) {
    if let Some(o) = origin {
        facts.retain(|f| f.origin == o);
    }
}

/// Sort order for [`MemoryStore::list`]. Search is ordered by similarity and
/// doesn't use this.
#[derive(Debug, Clone, Copy, Default)]
pub enum SortOrder {
    /// Newest first (by `activity_timestamp`, i.e. `updated_at ?? created_at`).
    #[default]
    Newest,
    /// Oldest first.
    Oldest,
}

/// What the dream said one row is for ([`MemoryStore::put_cues`]).
#[derive(Debug, Clone)]
pub(crate) struct Cue {
    pub id: String,
    /// The words it was read from.
    pub content: String,
    pub keywords: Vec<String>,
    pub uses: Vec<String>,
    pub vector: Option<Vec<f32>>,
}

/// Per-field changes for [`MemoryStore::update`].
///
/// Each field carries **three** states: `None` means "leave unchanged";
/// `Some(value)` applies the value. For nullable schema fields (`summary`,
/// `scope`, `occurred_at`, `source_session`, `vector`) the inner value is
/// itself an `Option` — `Some(Some(x))` sets, `Some(None)` clears to null.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemoryPatch {
    pub content: Option<String>,
    pub summary: Option<Option<String>>,
    pub r#type: Option<MemoryType>,
    pub tier: Option<Tier>,
    pub status: Option<Status>,
    pub origin: Option<Origin>,
    pub scope: Option<Option<String>>,
    pub occurred_at: Option<Option<DateTime<Utc>>>,
    pub source_session: Option<Option<String>>,
    pub host: Option<Option<String>>,
    /// The last writer (`Memory::last_writer`), set together by the claim
    /// stamp (`ops::memory::claim`) when a session writes.
    pub writer: Option<LastWriter>,
    pub vector: Option<Option<Vec<f32>>>,
    /// The ids the new `content` names (`ops::memory::links::derive`). A
    /// content change without them leaves the row's links underived (NULL)
    /// for the next open to derive, never the old text's.
    pub links: Option<Vec<String>>,
}

impl MemoryPatch {
    /// Apply this patch in place to a fact. Used internally by
    /// [`MemoryStore::update`]; exposed for tests.
    pub fn apply(&self, f: &mut Memory) {
        if let Some(v) = &self.content {
            f.reword(v.clone());
        }
        if let Some(v) = &self.links {
            f.links = Some(v.clone());
        }
        if let Some(v) = &self.summary {
            f.summary = v.clone();
        }
        if let Some(v) = &self.r#type {
            f.r#type = *v;
        }
        if let Some(v) = &self.tier {
            f.tier = *v;
        }
        if let Some(v) = self.status {
            f.status = v;
        }
        if let Some(v) = &self.origin {
            f.origin = *v;
        }
        if let Some(v) = &self.scope {
            f.scope = v.clone();
        }
        if let Some(v) = &self.occurred_at {
            f.occurred_at = *v;
        }
        if let Some(v) = &self.source_session {
            f.source_session = v.clone();
        }
        if let Some(v) = &self.host {
            f.host = v.clone();
        }
        if let Some(w) = &self.writer {
            f.writer_host = w.host.clone();
            f.writer_session = Some(w.session.clone());
        }
        if let Some(v) = &self.vector {
            f.vector = v.clone();
        }
    }
}

/// Auto-add columns added after the initial schema (e.g. `host`, 2026-05-20)
/// when an existing on-disk table predates them. Idempotent — skips when
/// the column is already present. Uses LanceDB's `add_columns(AllNulls)`
/// so existing rows get `host=NULL` rather than being wiped.
///
/// Limited to nullable additions; non-nullable / type-changing migrations
/// still fall back to the wipe-and-restart policy (`memory_recall_redesign`,
/// 2026-05-15). A single safe column add stays well under the complexity
/// bar that rejected the broader migration scheme.
async fn ensure_late_schema_additions(table: &lancedb::Table) -> Result<()> {
    use arrow_schema::{DataType, Field, Schema as ArrowSchema, TimeUnit};
    let current = table
        .schema()
        .await
        .context("reading existing memory table schema")?;
    // Every column added after the initial schema, in add order:
    // `host` (2026-05-20), the archive pair (2026-08-17), the account pair
    // (2026-09-08), the scope pair (2026-10-04), the heat pair (2026-11-25),
    // the status (2026-12-04), the links (2026-12-11), the last writer
    // (2026-12-16). The columns v3
    // dropped (`schema::V2_COLUMNS`) are not added back, and the ones v4
    // added (`schema::cue_columns`) come with its step (`ops::store_v4`).
    let late: &[(&str, DataType)] = &[
        ("host", DataType::Utf8),
        (
            "expired_at",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
        ),
        ("superseded_by", DataType::Utf8),
        ("account_id", DataType::Utf8),
        ("account_name", DataType::Utf8),
        ("summary", DataType::Utf8),
        ("recalled", DataType::UInt32),
        ("status", DataType::Utf8),
        ("links", super::schema::links_type()),
        ("writer_host", DataType::Utf8),
        ("writer_session", DataType::Utf8),
    ];
    // A v1 table may carry a renamed column under its v1 name (`hook` for
    // `summary`); the 1→2 step renames it, so it is not added twice.
    let present = |name: &str| {
        current.field_with_name(name).is_ok()
            || super::schema::LEGACY_RENAMES
                .iter()
                .any(|(old, new)| *new == name && current.field_with_name(old).is_ok())
    };
    let missing: Vec<Field> = late
        .iter()
        .filter(|(name, _)| !present(name))
        .map(|(name, dt)| Field::new(*name, dt.clone(), true))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = missing.iter().map(|f| f.name().as_str()).collect();
    let add_schema = Arc::new(ArrowSchema::new(missing.clone()));
    table
        .add_columns()
        .transform(NewColumnTransform::AllNulls(add_schema))
        .execute()
        .await
        .with_context(|| format!("adding {names:?} column(s) to existing memory table"))?;
    tracing::info!("memory table: added {names:?} column(s) (NULL for pre-existing rows)");
    Ok(())
}

/// Verify the existing table's `vector` column dimension matches the dim
/// the current build expects ([`super::schema::VECTOR_DIM`]). When a user
/// upgrades from a release indexed with a different embedding model
/// (e.g. v0.4.x's MiniLM-L6-v2 = 384-dim → v0.5+'s Qwen3-Embedding-0.6B
/// = 1024-dim), the data is incompatible and continuing would surface as
/// cryptic LanceDB errors on insert / search. Bail with a clear message
/// instead.
async fn check_schema_dim(table: &lancedb::Table, lancedb_dir: &Path) -> Result<()> {
    use arrow_schema::DataType;

    let schema = table
        .schema()
        .await
        .context("reading existing memory table schema")?;
    let vector_field = schema
        .field_with_name("vector")
        .context("existing memory table is missing the `vector` column")?;

    let actual_dim = match vector_field.data_type() {
        DataType::FixedSizeList(_, dim) => *dim,
        other => {
            return Err(anyhow!(
                "memory table `vector` column has unexpected type {other:?}; expected FixedSizeList<Float32>"
            ));
        }
    };

    let expected = super::schema::VECTOR_DIM;
    if actual_dim != expected {
        return Err(anyhow!(
            "ling-mem schema mismatch: existing data at `{}` was indexed with {actual_dim}-dim embeddings, but this build uses {expected}-dim Qwen3-Embedding-0.6B. \
             The two are incompatible and there is no forward migration — start fresh by removing the data dir:\n\n  rm -rf {}",
            lancedb_dir.display(),
            lancedb_dir.display()
        ));
    }
    Ok(())
}

/// What of the v1 layout a table still carries. The 1→2 step clears it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Layout {
    /// The `contexts`/`tags` list columns.
    lists: bool,
    /// The scope column under its v1 name, `cwd`.
    cwd: bool,
    /// The summary column under its v1 name, `hook`.
    hook: bool,
    /// Any column under its v1 name (`cwd`, `hook`).
    renamed: bool,
    /// A column v3 dropped (`schema::V2_COLUMNS`).
    v2: bool,
    /// Without a column v4 added (`schema::cue_columns`).
    v3: bool,
}

impl Layout {
    fn is_v1(&self) -> bool {
        self.lists || self.renamed
    }

    /// The store version this table's columns are of.
    fn version(&self) -> u32 {
        if self.is_v1() {
            super::schema_version::LEGACY_LAYOUT
        } else if self.v2 {
            2
        } else if self.v3 {
            3
        } else {
            super::schema_version::STORE_SCHEMA_VERSION
        }
    }
}

async fn read_layout(table: &lancedb::Table) -> Result<Layout> {
    let schema = table.schema().await.context("reading table schema")?;
    let has = |c: &str| schema.field_with_name(c).is_ok();
    Ok(Layout {
        lists: super::schema::LEGACY_LIST_COLUMNS.iter().any(|c| has(c)),
        cwd: has("cwd"),
        hook: has("hook") && !has("summary"),
        renamed: super::schema::LEGACY_RENAMES
            .iter()
            .any(|(old, _)| has(old)),
        v2: super::schema::V2_COLUMNS.iter().any(|c| has(c)),
        v3: super::schema::cue_columns().iter().any(|f| !has(f.name())),
    })
}

/// The oldest store version the *other* tables' columns are of: the
/// sidecar describes the whole store.
async fn other_tables_version(conn: &Connection, names: &[String], skip: &str) -> Result<u32> {
    let mut version = super::schema_version::STORE_SCHEMA_VERSION;
    for name in names.iter().filter(|n| n.as_str() != skip) {
        let t = conn
            .open_table(name)
            .execute()
            .await
            .with_context(|| format!("opening `{name}` table"))?;
        version = version.min(read_layout(&t).await?.version());
    }
    Ok(version)
}

/// Rows whose status is (`is`) or is not one of `set`, spelled by
/// [`Status::stored`]: an ordinary row's column is empty.
fn status_sql(set: &[Status], is: bool) -> String {
    let named: Vec<String> = set
        .iter()
        .filter_map(|s| s.stored())
        .map(|s| format!("'{s}'"))
        .collect();
    let none = set.iter().any(Status::is_none);
    let list = named.join(", ");
    match (is, none, named.is_empty()) {
        (true, true, true) => "status IS NULL".to_string(),
        (true, true, false) => format!("(status IS NULL OR status IN ({list}))"),
        (true, false, _) => format!("status IN ({list})"),
        (false, true, true) => "status IS NOT NULL".to_string(),
        (false, true, false) => format!("(status IS NOT NULL AND status NOT IN ({list}))"),
        (false, false, _) => format!("(status IS NULL OR status NOT IN ({list}))"),
    }
}

/// When a row's thing happened against the start of `day`. A date given
/// without a time is kept as midnight UTC and means that date wherever the
/// person is; any other time is compared with the local day.
fn happened_sql(than: &str, day: NaiveDate) -> String {
    const AT: &str = "COALESCE(occurred_at, created_at)";
    let local = crate::ops::days::local_day_bounds(day).0.format("%Y-%m-%d %H:%M:%S%.6f");
    let whole = "date_trunc('day', occurred_at)";
    format!(
        "((occurred_at = {whole} AND occurred_at {than} TIMESTAMP '{day} 00:00:00') \
         OR ((occurred_at IS NULL OR occurred_at <> {whole}) AND {AT} {than} TIMESTAMP '{local}'))"
    )
}

fn escape_sql(s: &str) -> String {
    s.replace('\'', "''")
}

/// Empirical cosine-distribution reference from the Qwen3-Embedding-0.6B
/// retune (`embed::tests::dedup_threshold_probe`, 2026-05-15): reworded
/// restatements scored 0.78–0.97, related-but-distinct facts 0.53–0.65.
///
/// **No longer an automatic dedup/merge gate.** Cosine cannot separate a
/// restatement from a single-token *contradiction* ("cat is male" vs
/// "cat is female" both score ~0.9) — using it to merge silently
/// corrupts a user fact. Mechanical dedup is now **exact-content** only
/// (see [`MemoryStore::insert_with_dedup`]); fuzzy "same fact?" is LLM
/// judgment (the Reconcile contract, `linggen/doc/memory-spec.md` § Dream).
/// Retained as a relevance reference and for the tuning probe.
pub const DEDUP_SIMILARITY_THRESHOLD: f32 = 0.75;

/// Outcome of [`MemoryStore::insert_with_dedup`]. Either the candidate was
/// inserted as a new row, or it collapsed into an existing one.
#[derive(Debug, Clone)]
pub enum InsertOutcome {
    /// No existing row had the same exact content; inserted fresh.
    Added(Memory),
    /// An existing row (same type) had byte-identical content; the
    /// candidate's missing-on-existing fields filled it and its id kept.
    Merged {
        /// The post-merge fact (same id as the existing row).
        fact: Memory,
        /// Always `1.0` — an exact-content match. Kept for telemetry/CLI
        /// shape compat; cosine is no longer the merge criterion.
        similarity: f32,
        /// Id of the existing row that absorbed the candidate (same as
        /// `fact.id`; surfaced separately for clarity in telemetry).
        previous_id: String,
    },
}

/// Dot-product cosine similarity for two equal-length vectors. Guards
/// against zero-length or mismatched-dim inputs by returning 0.0.
pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na * nb)
}

/// Merge a near-duplicate `candidate` into an `existing` row. Keeps the
/// existing id, created_at, and origin (original authorship); prefers the
/// longer content (more signal). Scalar
/// optional fields on the candidate overwrite the existing value only
/// when the candidate actually carries a value — a `None` never clears.
///
/// `scope` is the exception: it only fills an empty one, never overwrites.
/// It records where the memory ORIGINATED, and origin stays with the
/// existing row like `created_at` does — a fact re-said from another repo
/// must not leave the first repo's scope, or the project that wrote it
/// can no longer find it.
fn merge_fact(existing: &Memory, candidate: &Memory) -> Memory {
    let mut merged = merge_but_scope(existing, candidate);
    if merged.scope.is_none() {
        merged.scope = candidate.scope.clone();
    }
    merged
}

/// [`merge_fact`] but for the scope, which is left as `existing` has it: the
/// one rule for what a second telling of a row adds to it.
pub(crate) fn merge_but_scope(existing: &Memory, candidate: &Memory) -> Memory {
    let mut merged = existing.clone();
    crate::ops::memory::settle::merge_status(&mut merged, candidate);

    if candidate.content.len() > existing.content.len() {
        merged.reword(candidate.content.clone());
        merged.vector = candidate.vector.clone();
        merged.links = candidate.links.clone();
    }

    super::index::merge(&mut merged, candidate);
    if candidate.occurred_at.is_some() {
        merged.occurred_at = candidate.occurred_at;
    }
    if candidate.source_session.is_some() {
        merged.source_session = candidate.source_session.clone();
    }
    if candidate.host.is_some() {
        merged.host = candidate.host.clone();
    }
    if candidate.writer_session.is_some() {
        merged.writer_host = candidate.writer_host.clone();
        merged.writer_session = candidate.writer_session.clone();
    }

    merged
}

/// The LanceDB-backed memory store.
pub struct MemoryStore {
    _conn: Connection,
    table: Table,
    /// Serializes read-modify-write mutations (dedup merge, update) against
    /// this table. The daemon shares one `MemoryStore` per table across a
    /// multi-thread Tokio runtime, so without this two concurrent
    /// `insert_with_dedup` calls on the same (content, type) could both
    /// observe "no existing row" (TOCTOU) and write duplicates, or a
    /// concurrent update+update on one id could lose a patch. Per-table:
    /// the semantic and episodic stores hold independent locks, so a
    /// cross-tier write touching both never self-deadlocks.
    write_lock: tokio::sync::Mutex<()>,
    /// Where every write records the ids it touched — what a replica pulls.
    /// Attached by the daemon after open; absent in tests and offline CLI use.
    changes: std::sync::OnceLock<Arc<super::changes::ChangeLog>>,
    /// What of the v1 layout the table still carries — the 1→2 step has not
    /// run. Writes fill the old columns (keeping a row's `contexts`/`tags`,
    /// naming `summary`/`scope` by their v1 names); app/skill scopes also
    /// match the old `contexts` namespace.
    layout: std::sync::RwLock<Layout>,
}

impl MemoryStore {
    /// Open (or auto-create) the curated long-term (semantic) store
    /// rooted at `data_dir`.
    ///
    /// The actual LanceDB directory is `data_dir/memory/memory.lancedb/` —
    /// appending `memory/memory.lancedb/` to the Linggen-per-user data dir.
    /// If the dir doesn't exist, both the directories and an empty
    /// `semantic` table are created.
    pub async fn open_semantic(data_dir: &Path) -> Result<Self> {
        Self::open_named(data_dir, SEMANTIC_TABLE_NAME).await
    }

    /// Open (or auto-create) the short-term (episodic) store rooted at
    /// `data_dir`.
    ///
    /// Lives in the same `data_dir/memory/memory.lancedb/` connection as
    /// [`Self::open_semantic`] but is a separate LanceDB table reusing the
    /// identical Memory schema. Separate tables give per-table ANN-index
    /// isolation, so staged episodic rows never pollute the curated
    /// semantic index.
    pub async fn open_episodic(data_dir: &Path) -> Result<Self> {
        Self::open_named(data_dir, EPISODIC_TABLE_NAME).await
    }

    /// Shared open-or-create body for [`Self::open_semantic`] /
    /// [`Self::open_episodic`]. Connects to the single
    /// `data_dir/memory/memory.lancedb/` directory and opens-or-creates
    /// `table_name` against [`build_schema`].
    async fn open_named(data_dir: &Path, table_name: &str) -> Result<Self> {
        let lancedb_dir = data_dir.join("memory").join("memory.lancedb");
        tokio::fs::create_dir_all(&lancedb_dir)
            .await
            .with_context(|| format!("creating memory dir at {}", lancedb_dir.display()))?;

        // Store schema-version gate (see schema_version + doc/schema-versioning.md).
        // Refuse a store written by a newer release, or one too old to migrate,
        // before touching it. Openable cases fall through and are stamped below.
        let compat = super::schema_version::classify(data_dir);
        if let Some(msg) = super::schema_version::refuse_message(compat, &lancedb_dir) {
            return Err(anyhow!(msg));
        }

        let uri = lancedb_dir
            .to_str()
            .ok_or_else(|| anyhow!("memory path is not valid UTF-8: {}", lancedb_dir.display()))?;

        // Strong read consistency: the store is shared across processes — the
        // daemon holds its table handles for its whole lifetime while CLI
        // invocations (`add --episodic`, scan staging) commit new versions
        // directly. Without this, a long-lived handle stays pinned at its
        // open-time version and daemon reads (`list`, `get`, `days`) miss
        // every external commit until restart. Zero = check the manifest on
        // every read; local-disk cost is negligible at this store's scale.
        // A table this store creates is written in Lance file format 2.1,
        // what lancedb 0.31 (memory 2.3.0) wrote: lancedb 0.41 would default
        // to 2.2, and a new store must stay readable by the release before.
        let conn = connect(uri)
            .read_consistency_interval(std::time::Duration::ZERO)
            .storage_option(NEW_TABLE_FILE_FORMAT.0, NEW_TABLE_FILE_FORMAT.1)
            .execute()
            .await
            .with_context(|| format!("opening LanceDB at {uri}"))?;

        let names = conn
            .table_names()
            .execute()
            .await
            .context("listing LanceDB tables")?;

        let table = if names.iter().any(|n| n == table_name) {
            let t = conn
                .open_table(table_name)
                .execute()
                .await
                .with_context(|| format!("opening `{table_name}` table"))?;
            check_schema_dim(&t, &lancedb_dir).await?;
            ensure_late_schema_additions(&t).await?;
            t
        } else {
            let schema = build_schema();
            // lancedb 0.29's create_table takes data implementing
            // Scannable, which covers a boxed RecordBatchReader but not
            // bare iterators — so box it.
            let empty: Box<dyn RecordBatchReader + Send> = Box::new(RecordBatchIterator::new(
                std::iter::empty::<arrow::error::Result<RecordBatch>>(),
                schema,
            ));
            conn.create_table(table_name, empty)
                .execute()
                .await
                .with_context(|| format!("creating `{table_name}` table"))?
        };

        // A store from an older (still-readable) schema generation runs its
        // registered migrations. The v1→v2 step (dropping `contexts`/`tags`)
        // is gated on the owner's accept, so it does not run here.
        if let super::schema_version::Compat::Migrate { from } = compat {
            super::schema_version::run_migrations(from)?;
        }

        // Record the layout this store actually has: the oldest of its
        // tables' (`schema_version::stamp_layout`, which never takes back
        // the version a step of the store wrote). Idempotent.
        let layout = read_layout(&table).await?;
        let version = layout.version().min(other_tables_version(&conn, &names, table_name).await?);
        super::schema_version::stamp_layout(data_dir, version)?;

        Ok(Self {
            _conn: conn,
            table,
            write_lock: tokio::sync::Mutex::new(()),
            changes: std::sync::OnceLock::new(),
            layout: std::sync::RwLock::new(layout),
        })
    }

    fn layout(&self) -> Layout {
        *self.layout.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Does this table still carry the v1 `contexts`/`tags` columns?
    pub fn is_legacy(&self) -> bool {
        self.layout().lists
    }

    /// Does this table still carry anything of the v1 layout?
    pub fn is_v1_layout(&self) -> bool {
        self.layout().is_v1()
    }

    /// The gated v1→v2 step (`ling-mem apply-schema`, after a backup): drop
    /// `contexts` and `tags`, rename `hook` → `summary` and `cwd` → `scope`
    /// with their values. Idempotent.
    pub async fn apply_v2_layout(&self) -> Result<()> {
        use lancedb::table::ColumnAlteration;
        let _guard = self.write_lock.lock().await;
        let schema = self.table.schema().await.context("reading table schema")?;
        let has = |c: &str| schema.field_with_name(c).is_ok();
        let lists: Vec<&str> = super::schema::LEGACY_LIST_COLUMNS
            .iter()
            .copied()
            .filter(|c| has(c))
            .collect();
        if !lists.is_empty() {
            self.table
                .drop_columns(&lists)
                .await
                .with_context(|| format!("dropping {lists:?}"))?;
        }
        for (old, new) in super::schema::LEGACY_RENAMES {
            if !has(old) {
                continue;
            }
            if has(new) {
                // Both names present: carry the old values into rows the new
                // column leaves empty, then drop the old one.
                self.table
                    .update()
                    .only_if(format!("{new} IS NULL AND {old} IS NOT NULL"))
                    .column(new, old)
                    .execute()
                    .await
                    .with_context(|| format!("copying {old} into {new}"))?;
                self.table
                    .drop_columns(&[old])
                    .await
                    .with_context(|| format!("dropping {old}"))?;
            } else {
                self.table
                    .alter_columns(
                        &[ColumnAlteration::new(old.to_string()).rename(new.to_string())],
                    )
                    .await
                    .with_context(|| format!("renaming {old} to {new}"))?;
            }
        }
        let layout = read_layout(&self.table).await?;
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
        Ok(())
    }

    /// The filter's SQL for this table — knows whether the v1 `contexts`
    /// column still exists and what the scope column is called.
    fn sql(&self, filters: &Filters) -> Option<String> {
        let layout = self.layout();
        let mut f = filters.clone();
        f.short_term = self.table.name() == EPISODIC_TABLE_NAME;
        f.legacy_contexts = layout.lists;
        f.legacy_cwd = layout.cwd;
        f.legacy_hook = layout.hook;
        f.to_sql()
    }

    /// A batch shaped to this table's on-disk schema (see
    /// [`super::schema::conform_keeping`]). On a v1 table, rows that already
    /// exist keep their `contexts`/`tags` — the scope migration reads them.
    async fn batch_for_table(&self, facts: &[Memory]) -> Result<RecordBatch> {
        let batch = memories_to_record_batch(facts)?;
        let schema = self.table.schema().await.context("reading table schema")?;
        let keep = if self.is_legacy() {
            self.legacy_lists_of(facts).await?
        } else {
            std::collections::HashMap::new()
        };
        super::schema::conform_keeping(batch, &schema, &keep)
    }

    /// `column → id → values` of the legacy list columns for these rows'
    /// ids, where any are stored.
    async fn legacy_lists_of(
        &self,
        facts: &[Memory],
    ) -> Result<std::collections::HashMap<String, std::collections::HashMap<String, Vec<String>>>>
    {
        let mut out = std::collections::HashMap::new();
        if facts.is_empty() {
            return Ok(out);
        }
        let ids = facts
            .iter()
            .map(|f| format!("'{}'", escape_sql(&f.id)))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stream = self
            .table
            .query()
            .only_if(format!("id IN ({ids})"))
            .execute()
            .await
            .context("reading legacy lists")?;
        while let Some(batch) = stream.try_next().await.context("reading batch")? {
            for column in super::schema::LEGACY_LIST_COLUMNS {
                let entry: &mut std::collections::HashMap<String, Vec<String>> =
                    out.entry(column.to_string()).or_default();
                for (id, values) in super::schema::legacy_list(&batch, column)? {
                    entry.insert(id, values);
                }
            }
        }
        Ok(out)
    }

    /// Atomic upsert keyed on `id`: replace the row with a matching id if one
    /// exists, insert otherwise — in a single LanceDB `merge_insert`
    /// transaction. Replaces the old delete-then-insert round-trip, which
    /// left a window where a crash/cancel between the two ops destroyed the
    /// row with no replacement (the one true data-loss class in this layer).
    /// All three RMW callers (`insert_with_dedup` merge, `update`,
    /// `update_full_public`) preserve the existing id, so the id-keyed merge
    /// updates the row in place rather than duplicating it.
    async fn upsert(&self, fact: &Memory) -> Result<()> {
        self.upsert_all(std::slice::from_ref(fact)).await
    }

    /// [`Self::upsert`] for several rows, in one transaction.
    async fn upsert_all(&self, facts: &[Memory]) -> Result<()> {
        if facts.is_empty() {
            return Ok(());
        }
        let batch = self.batch_for_table(facts).await?;
        let schema = batch.schema();
        let batches: Box<dyn RecordBatchReader + Send> =
            Box::new(RecordBatchIterator::new(std::iter::once(Ok(batch)), schema));

        let mut builder = self.table.merge_insert(&["id"]);
        builder.when_matched_update_all(None);
        builder.when_not_matched_insert_all();
        builder
            .execute(batches)
            .await
            .context("upserting memory rows (merge_insert on id)")?;
        let ids: Vec<String> = facts.iter().map(|f| f.id.clone()).collect();
        self.record(super::changes::Op::Upsert, &ids);
        Ok(())
    }

    /// Send every later write's ids to `log` (see `changes.rs`).
    pub fn attach_changes(&self, log: Arc<super::changes::ChangeLog>) {
        let _ = self.changes.set(log);
    }

    /// The change log this store writes to, once the daemon attached one.
    pub fn changes(&self) -> Option<Arc<super::changes::ChangeLog>> {
        self.changes.get().cloned()
    }

    fn record(&self, op: super::changes::Op, ids: &[String]) {
        if let Some(log) = self.changes.get() {
            log.record(self.table.name(), op, ids);
        }
    }

    /// Ids of the rows matching `predicate` (every row when `None`).
    pub async fn ids_where(&self, predicate: Option<&str>) -> Result<Vec<String>> {
        let mut q = self
            .table
            .query()
            .select(lancedb::query::Select::columns(&["id"]));
        if let Some(p) = predicate {
            q = q.only_if(p.to_string());
        }
        let mut stream = q.execute().await.context("listing row ids")?;
        let mut out = Vec::new();
        while let Some(batch) = stream.try_next().await.context("reading id batch")? {
            let Some(col) = batch.column_by_name("id") else {
                continue;
            };
            let Some(ids) = col.as_any().downcast_ref::<arrow_array::StringArray>() else {
                continue;
            };
            out.extend(ids.iter().flatten().map(str::to_string));
        }
        Ok(out)
    }

    /// Write a row exactly as given (vector included) — a replica applying
    /// what its primary sent. Insert or replace by id.
    pub async fn put_synced(&self, fact: &Memory) -> Result<()> {
        let _guard = self.write_lock.lock().await;
        self.upsert(fact).await
    }

    /// Insert one or more facts. Returns the number of rows written.
    ///
    /// Treats the store as append-only — existing IDs are not detected or
    /// deduplicated here. Callers who need upsert semantics should use
    /// `update()` (next commit) or check with `get()` first.
    pub async fn insert(&self, facts: &[Memory]) -> Result<usize> {
        if facts.is_empty() {
            return Ok(0);
        }

        let batch = self.batch_for_table(facts).await?;
        let schema = batch.schema();
        let batches: Box<dyn RecordBatchReader + Send> =
            Box::new(RecordBatchIterator::new(std::iter::once(Ok(batch)), schema));

        self.table
            .add(batches)
            .execute()
            .await
            .context("adding batch to memory table")?;
        let ids: Vec<String> = facts.iter().map(|f| f.id.clone()).collect();
        self.record(super::changes::Op::Upsert, &ids);

        Ok(facts.len())
    }

    /// Insert a single fact with **exact-content** dedup protection.
    ///
    /// If a row of the same `type` already has byte-identical content, the
    /// candidate's contexts/tags are unioned into it (see [`merge_fact`])
    /// and the existing id is preserved. Otherwise it is inserted fresh.
    ///
    /// Cosine similarity is deliberately **not** the merge criterion: it
    /// cannot tell a restatement from a single-token contradiction
    /// ("cat is male" vs "cat is female" both score ~0.9), so a cosine
    /// merge silently corrupts a user fact. Fuzzy "is this the same
    /// fact?" is LLM judgment — the Reconcile contract
    /// (`linggen/doc/memory-spec.md` § Dream), not this mechanical path.
    ///
    /// Vector-less candidates take the same path: the exact-content lookup
    /// is pure SQL, and an exact match has equal-length content, so
    /// [`merge_fact`] never replaces the existing row's vector with `None`.
    /// Only rows of `whose` — the writer's own account — are a match.
    pub async fn insert_with_dedup(
        &self,
        fact: Memory,
        whose: &AccountScope,
    ) -> Result<InsertOutcome> {
        self.insert_with_dedup_except(fact, &[], whose).await
    }

    /// [`Self::insert_with_dedup`], never merging into a row in `except` —
    /// the rows a replacement retires. Merging into one of them handed the
    /// new content to a row the same call then archived, so the add left
    /// nothing live behind it.
    pub async fn insert_with_dedup_except(
        &self,
        fact: Memory,
        except: &[String],
        whose: &AccountScope,
    ) -> Result<InsertOutcome> {
        // Serialize the find→merge→write sequence. Without the lock, two
        // concurrent adds of the same (content, type) could both miss the
        // existing row and each insert a fresh copy.
        let _guard = self.write_lock.lock().await;

        if let Some(existing) = self
            .find_exact_content(&fact.content, fact.r#type, except, whose)
            .await?
        {
            let previous_id = existing.id.clone();
            let merged = merge_fact(&existing, &fact);
            // `merged` keeps `existing.id`, so the id-keyed upsert replaces the
            // row in place — atomic, no delete-then-insert window.
            self.upsert(&merged).await?;
            return Ok(InsertOutcome::Merged {
                fact: merged,
                similarity: 1.0,
                previous_id,
            });
        }

        self.insert(std::slice::from_ref(&fact)).await?;
        Ok(InsertOutcome::Added(fact))
    }

    /// Public wrapper for [`Self::find_exact_content`] so the HTTP
    /// layer can run cross-store dedup against the sibling table
    /// (semantic ↔ episodic) before calling `insert_with_dedup`.
    pub async fn find_exact_content_public(
        &self,
        content: &str,
        ty: MemoryType,
        except: &[String],
        whose: &AccountScope,
    ) -> Result<Option<Memory>> {
        self.find_exact_content(content, ty, except, whose).await
    }

    /// Move every row stamped `from` (live or archived) to `to` — `None`
    /// hands them to the owner. The once-only re-stamp when a phone that
    /// wrote under its device id signs in. Returns how many rows moved.
    pub async fn restamp_account(
        &self,
        from: &str,
        to: Option<&str>,
        name: Option<&str>,
    ) -> Result<usize> {
        let filters = Filters {
            include_expired: true,
            ..Filters::of(AccountScope::Id(from.to_string()))
        };
        let mut q = self.table.query();
        if let Some(sql) = self.sql(&filters) {
            q = q.only_if(sql);
        }
        let rows = self.collect_query(q).await?;
        let _guard = self.write_lock.lock().await;
        let mut moved = 0usize;
        for mut row in rows {
            row.account_id = to.map(str::to_string);
            row.account_name = if to.is_some() {
                name.map(str::to_string)
            } else {
                None
            };
            self.upsert(&row).await?;
            moved += 1;
        }
        Ok(moved)
    }

    /// Every non-owner account with rows here, with a name if any row
    /// carries one and how many rows (live only).
    pub async fn distinct_accounts(&self) -> Result<Vec<(String, Option<String>, usize)>> {
        let q = self
            .table
            .query()
            .only_if("account_id IS NOT NULL AND expired_at IS NULL");
        let rows = self.collect_query(q).await?;
        let mut seen: std::collections::BTreeMap<String, (Option<String>, usize)> =
            std::collections::BTreeMap::new();
        for r in rows {
            let Some(id) = r.account_id else { continue };
            let e = seen.entry(id).or_insert((None, 0));
            if e.0.is_none() {
                e.0 = r.account_name;
            }
            e.1 += 1;
        }
        Ok(seen.into_iter().map(|(id, (n, c))| (id, n, c)).collect())
    }

    /// Public wrapper for replacing a row by id — used by the cross-tier
    /// dedup path to merge contexts/tags into the existing higher-tier
    /// row when a lower-tier write hit the same (content, type).
    pub async fn update_full_public(&self, id: &str, replacement: &Memory) -> Result<()> {
        let _guard = self.write_lock.lock().await;
        // Every current caller passes `replacement.id == id` (the merge
        // helpers clone the existing row), so the id-keyed upsert replaces
        // the right row in place — atomic, no delete window.
        self.upsert(replacement).await?;
        // Defensive: if a future caller ever changes the id, the upsert keyed
        // on the *new* id won't touch the old row — delete it so a stale
        // duplicate can't leak. Insert-then-delete here means the worst case
        // is a transient duplicate, never a lost row.
        if replacement.id != id {
            self.delete_one(id).await?;
        }
        Ok(())
    }

    /// Find one existing row of the same `type` whose content is
    /// byte-identical to `content`. Exact match only — see
    /// [`Self::insert_with_dedup`] for why cosine is never a sameness
    /// decision. `content` is a normal column (not a SQL keyword); `type`
    /// equality mirrors [`Filters::to_sql`].
    ///
    /// Live rows only: an archived (superseded) row is history, and merging
    /// a new write into it left the write invisible. Rows in `except` are
    /// never a match, nor rows outside `whose`.
    async fn find_exact_content(
        &self,
        content: &str,
        ty: MemoryType,
        except: &[String],
        whose: &AccountScope,
    ) -> Result<Option<Memory>> {
        let mut filter = format!(
            "content = '{}' AND type = '{}' AND expired_at IS NULL",
            escape_sql(content),
            ty.as_str()
        );
        if let Some(clause) = whose.sql() {
            filter.push_str(&format!(" AND {clause}"));
        }
        if !except.is_empty() {
            let ids: Vec<String> = except
                .iter()
                .map(|id| format!("'{}'", escape_sql(id)))
                .collect();
            filter.push_str(&format!(" AND id NOT IN ({})", ids.join(", ")));
        }
        let q = self.table.query().only_if(filter).limit(1);
        let mut hits = self.collect_query(q).await?;
        Ok(hits.pop())
    }

    /// Fetch one fact by id. Returns `None` if the id is not present.
    pub async fn get(&self, id: &str) -> Result<Option<Memory>> {
        // LanceDB SQL filter — id is Utf8, so we compare against a literal.
        // Escape single quotes for safety even though base62 ids never carry
        // one (defensive — keeps the path robust if id format ever changes).
        let filter = format!("id = '{}'", escape_sql(id));

        let mut stream = self
            .table
            .query()
            .only_if(filter)
            .limit(1)
            .execute()
            .await
            .context("querying facts by id")?;

        while let Some(batch) = stream
            .try_next()
            .await
            .context("reading next batch from facts query")?
        {
            if batch.num_rows() == 0 {
                continue;
            }
            let facts = record_batch_to_memories(&batch)?;
            if let Some(fact) = facts.into_iter().next() {
                return Ok(Some(fact));
            }
        }
        Ok(None)
    }

    /// Total row count in the memory table. Useful for tests and dashboards.
    pub async fn count(&self) -> Result<usize> {
        self.table
            .count_rows(None)
            .await
            .context("counting rows in memory table")
    }

    /// Row count constrained by `filters`. Pushes filter SQL into LanceDB
    /// so the count is a metadata-only operation (no row materialization).
    /// Empty filters → same as [`count`]. `origin` is ignored at the SQL
    /// layer (see [`Filters::to_sql`] on the `from` keyword bug); pre-existing
    /// callers that need an exact origin-scoped count still have to fall
    /// back to `list` + post-filter.
    pub async fn count_filtered(&self, filters: &Filters) -> Result<usize> {
        let predicate = self.sql(filters);
        self.table
            .count_rows(predicate)
            .await
            .context("counting filtered rows in memory table")
    }

    /// Nearest-neighbor search over `vector`, constrained by `filters`.
    ///
    /// Returns up to `limit` facts sorted by vector similarity (closest
    /// first). Rows with null vectors are never returned — they wouldn't
    /// have a similarity score.
    ///
    /// Thin wrapper around [`Self::search_scored`] that drops the per-row
    /// score. Callers that want to gate on similarity should use
    /// `search_scored` directly.
    pub async fn search(
        &self,
        query_vec: &[f32],
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Memory>> {
        let scored = self.search_scored(query_vec, filters, limit, None).await?;
        Ok(scored.into_iter().map(|(f, _)| f).collect())
    }

    /// Nearest-neighbor search that also returns the cosine similarity of
    /// each row against the query, with an optional `min_score` floor that
    /// drops rows below the threshold.
    ///
    /// Score range is `[-1.0, 1.0]` (cosine of unit-normalized embeddings,
    /// effectively `[0.0, 1.0]` in practice for Qwen3-Embedding-0.6B outputs). A
    /// `min_score` of `Some(0.5)` keeps moderately-relevant hits and drops
    /// noise; `None` disables filtering. Computed post-fetch from the
    /// stored vectors — same arithmetic as the dedup path.
    pub async fn search_scored(
        &self,
        query_vec: &[f32],
        filters: &Filters,
        limit: usize,
        min_score: Option<f32>,
    ) -> Result<Vec<(Memory, f32)>> {
        if query_vec.len() != super::schema::VECTOR_DIM as usize {
            return Err(anyhow!(
                "query vector has len {} but schema dim is {}",
                query_vec.len(),
                super::schema::VECTOR_DIM
            ));
        }

        // Pin lancedb's metric to Cosine so its top-K selection and
        // ordering match the `cosine_similarity` we recompute post-fetch
        // (and the dedup threshold). lancedb defaults to L2; for the
        // unit-normalized Qwen3 embeddings L2 and Cosine rank identically,
        // so this is a no-op behaviorally — but it makes the absence of a
        // post-fetch re-sort correct by construction rather than by the
        // normalization coincidence. Safe here because no ANN index is
        // trained (flat search), so there is no index metric to mismatch;
        // revisit if an IVF/PQ index is added.
        let mut q = self
            .table
            .vector_search(query_vec.to_vec())
            .context("starting vector search")?
            // Of the row's two vectors, the text's.
            .column("vector")
            .distance_type(DistanceType::Cosine)
            .limit(limit);

        if let Some(sql) = self.sql(&filters) {
            q = q.only_if(sql);
        }

        let mut facts = self.collect_query(q).await?;
        apply_origin_filter(&mut facts, filters.origin);

        let mut scored: Vec<(Memory, f32)> = facts
            .into_iter()
            .map(|f| {
                let score = f
                    .vector
                    .as_ref()
                    .map(|v| cosine_similarity(query_vec, v))
                    .unwrap_or(0.0);
                (f, score)
            })
            .collect();

        if let Some(threshold) = min_score {
            scored.retain(|(_, score)| *score >= threshold);
        }
        Ok(scored)
    }

    /// Fetch the full filtered row set and pair each with its cosine
    /// similarity to `query_vec` — the candidate pool for hybrid retrieval.
    ///
    /// Unlike [`Self::search_scored`] this does **not** push a top-K limit
    /// into LanceDB: BM25 (the lexical half of hybrid search, computed by the
    /// caller) needs the whole corpus for its document-frequency / average-
    /// length statistics, and a keyword-only match must remain a candidate
    /// even when its cosine would rank it well outside the vector top-K.
    /// Rows with a null vector get cosine `0.0` (they can still be lexical
    /// hits). Same flat-scan posture as [`Self::list`]; revisit past ~100k
    /// rows.
    pub async fn scored_candidates(
        &self,
        query_vec: &[f32],
        filters: &Filters,
    ) -> Result<Vec<super::Candidate>> {
        if query_vec.len() != super::schema::VECTOR_DIM as usize {
            return Err(anyhow!(
                "query vector has len {} but schema dim is {}",
                query_vec.len(),
                super::schema::VECTOR_DIM
            ));
        }

        // Outside a skill, scope weighs rather than filters, so the pool is
        // every live non-app row — the same flat scan an unscoped search
        // always ran (no ANN index at this size; revisit near 100k rows).
        let (filters, weigher) = filters.for_search();
        let home = super::scope::home();
        let mut q = self.table.query();
        if let Some(sql) = self.sql(&filters) {
            q = q.only_if(sql);
        }
        let mut facts = self.collect_query(q).await?;
        apply_origin_filter(&mut facts, filters.origin);

        Ok(facts
            .into_iter()
            .map(|f| {
                let cosine = f
                    .vector
                    .as_ref()
                    .map(|v| cosine_similarity(query_vec, v))
                    .unwrap_or(0.0);
                let keywords = f
                    .keywords_vector
                    .as_ref()
                    .map(|v| cosine_similarity(query_vec, v));
                let weight = weigher
                    .as_ref()
                    .map_or(1.0, |w| w.weight(f.scope.as_deref(), &home));
                super::Candidate {
                    memory: f,
                    cosine,
                    keywords,
                    weight,
                }
            })
            .collect())
    }

    /// Hybrid (dense + lexical) search over this one table. Fetches the
    /// candidate pool ([`Self::scored_candidates`]) and scores each row as
    /// (cosine + an IDF-weighted keyword boost) × its scope weight (see
    /// [`super::hybrid::fuse`]). Returns up to `ask.limit` hits ordered by
    /// that score; `ask.bar` gates it.
    pub async fn hybrid_scored(
        &self,
        ask: &super::Ask<'_>,
        filters: &Filters,
    ) -> Result<Vec<super::Hit>> {
        let candidates = self.scored_candidates(ask.vector, filters).await?;
        Ok(super::hybrid::fuse(candidates, ask))
    }

    /// Non-semantic browse. Returns up to `limit` facts matching `filters`,
    /// skipping the first `offset` in sort order.
    ///
    /// Sorting is done in-process after the batch returns — LanceDB's query
    /// builder doesn't expose an ORDER BY equivalent for list-style queries
    /// without a vector, and our sort key is `activity_timestamp`
    /// (`COALESCE(updated_at, created_at)`), not a plain column. Because the
    /// sort happens after the fetch, a DB-side `limit` would cap the scan to
    /// an ARBITRARY set of rows before ordering — `list(Newest, 1)` would
    /// return a random row, and page 1 of a store larger than the page size
    /// would be a random page sorted among itself, not the global newest.
    /// So we fetch the FULL filtered set, sort, then slice the
    /// `[offset .. offset+limit]` window. For v0.1 row counts this is fine
    /// (same posture as `core_facts`); revisit with a DB-side sort if files
    /// grow past ~100k rows.
    pub async fn list(
        &self,
        filters: &Filters,
        order: SortOrder,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Memory>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        // No LanceDB-side `limit`: the in-process sort below must see every
        // matching row, or pagination returns an arbitrary page (see the
        // doc comment). Filtering is pushed into SQL where possible; the
        // origin filter is applied post-fetch (`apply_origin_filter`) due to
        // a LanceDB keyword bug.
        let mut q = self.table.query();
        if let Some(sql) = self.sql(&filters) {
            q = q.only_if(sql);
        }

        let mut facts = self.collect_query(q).await?;
        apply_origin_filter(&mut facts, filters.origin);

        // List = "what was written recently" — sort by activity_timestamp
        // (updated_at ?? created_at), the SAME key the UI shows as the
        // "N ago" age, so sort position and badge agree. NOT
        // effective_timestamp: that falls back to occurred_at, which the
        // LLM/consolidator routinely back-dates to the source session
        // ("today midnight UTC" for same-day facts), collapsing many
        // newest rows to one key and burying freshly-written rows.
        facts.sort_by(|a, b| match order {
            SortOrder::Newest => b.activity_timestamp().cmp(&a.activity_timestamp()),
            SortOrder::Oldest => a.activity_timestamp().cmp(&b.activity_timestamp()),
        });

        if offset >= facts.len() {
            return Ok(Vec::new());
        }
        facts.drain(..offset);
        facts.truncate(limit);
        Ok(facts)
    }

    /// Update a single fact by id. Applies `patch` on top of the existing
    /// row, then writes the result back. Returns the post-patch fact, or
    /// `None` if the id doesn't exist.
    ///
    /// v0.1 uses read-modify-write (delete + insert). LanceDB supports
    /// column-level updates for simple types, but our nested schema (lists,
    /// FixedSizeList vectors, timezone-tagged timestamps) is cleaner to
    /// round-trip through [`Memory`] than to express as SQL column setters.
    pub async fn update(&self, id: &str, patch: &MemoryPatch) -> Result<Option<Memory>> {
        // Serialize the read-modify-write so a concurrent update on the same
        // id can't clobber this patch (last-writer-wins data loss).
        let _guard = self.write_lock.lock().await;
        let Some(mut existing) = self.get(id).await? else {
            return Ok(None);
        };
        patch.apply(&mut existing);
        // Touch the decay/TTL clock. Microsecond-truncated to match the
        // `created_at` precision (see `Memory::new`) so the value round-trips
        // through LanceDB's `Timestamp(Microsecond)` column intact.
        existing.updated_at = Some(Utc::now().trunc_subsecs(6));
        // `existing.id == id`, so the id-keyed upsert replaces in place —
        // atomic, no delete-then-insert window.
        self.upsert(&existing).await?;
        Ok(Some(existing))
    }

    /// Add to the `recalled` of these rows (id → how often), as many as this
    /// table holds, in one version of the table. A count is no edit:
    /// `updated_at` stays, so a row keeps its age and its place.
    pub async fn add_recalled(&self, counts: &HashMap<String, u32>) -> Result<()> {
        if counts.is_empty() {
            return Ok(());
        }
        let _guard = self.write_lock.lock().await;
        let ids: Vec<String> = counts.keys().map(|id| format!("'{}'", escape_sql(id))).collect();
        let mut rows = self
            .collect_query(self.table.query().only_if(format!("id IN ({})", ids.join(", "))))
            .await?;
        for row in &mut rows {
            row.recalled = row.recalled.saturating_add(counts[&row.id]);
        }
        self.upsert_all(&rows).await
    }

    // ── links (`ops::memory::links`), and nothing else ───────────────────

    /// Of `ids`, the live rows this table holds: one query, for a link's
    /// check when it is written and for what a task's links are now.
    pub(crate) async fn live_of(&self, ids: &[String]) -> Result<Vec<Memory>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let quoted: Vec<String> = ids.iter().map(|id| format!("'{}'", escape_sql(id))).collect();
        self.collect_query(
            self.table
                .query()
                .only_if(format!("id IN ({}) AND expired_at IS NULL", quoted.join(", "))),
        )
        .await
    }

    /// Every row, live or archived, whose links are not derived yet.
    pub(crate) async fn underived(&self) -> Result<Vec<Memory>> {
        let rows = self.collect_query(self.table.query()).await?;
        Ok(rows.into_iter().filter(|r| r.links.is_none()).collect())
    }

    /// Write derived links, `(id, the content they were derived from,
    /// links)`, in one version of the table. A row whose content changed
    /// since, or whose links were written meanwhile, is left as it is. No
    /// edit: `updated_at` stays, as for [`Self::add_recalled`].
    pub(crate) async fn put_links(&self, derived: &[(String, String, Vec<String>)]) -> Result<usize> {
        if derived.is_empty() {
            return Ok(0);
        }
        let _guard = self.write_lock.lock().await;
        let by_id: HashMap<&str, (&str, &Vec<String>)> = derived
            .iter()
            .map(|(id, content, links)| (id.as_str(), (content.as_str(), links)))
            .collect();
        let quoted: Vec<String> = by_id.keys().map(|id| format!("'{}'", escape_sql(id))).collect();
        let mut rows = self
            .collect_query(self.table.query().only_if(format!("id IN ({})", quoted.join(", "))))
            .await?;
        rows.retain_mut(|row| {
            let (content, links) = by_id[row.id.as_str()];
            let still = row.links.is_none() && row.content == content;
            if still {
                row.links = Some(links.clone());
            }
            still
        });
        self.upsert_all(&rows).await?;
        Ok(rows.len())
    }

    // ── cues (`ops::cues`), and nothing else ─────────────────────────────

    /// Write what the dream said rows are for, in one version of the table.
    /// A row whose words changed since it was read (`Cue::content`) is left as
    /// it is. No edit: `updated_at` stays, as for [`Self::add_recalled`].
    /// Answers the ids written.
    pub(crate) async fn put_cues(&self, cues: &[Cue], now: DateTime<Utc>) -> Result<Vec<String>> {
        if cues.is_empty() {
            return Ok(Vec::new());
        }
        let _guard = self.write_lock.lock().await;
        let by_id: HashMap<&str, &Cue> = cues.iter().map(|c| (c.id.as_str(), c)).collect();
        let quoted: Vec<String> = by_id.keys().map(|id| format!("'{}'", escape_sql(id))).collect();
        let mut rows = self
            .collect_query(self.table.query().only_if(format!("id IN ({})", quoted.join(", "))))
            .await?;
        rows.retain(|row| by_id[row.id.as_str()].content == row.content);
        for row in &mut rows {
            let cue = by_id[row.id.as_str()];
            row.keywords = cue.keywords.clone();
            row.uses = cue.uses.clone();
            row.keywords_vector = cue.vector.clone();
            row.cued_at = Some(now.trunc_subsecs(6));
        }
        self.upsert_all(&rows).await?;
        Ok(rows.into_iter().map(|r| r.id).collect())
    }

    // ── the store's step to v4 (`ops::store_v4`), and nothing else ───────

    /// Is this table without a column v4 added?
    pub(crate) async fn lacks_cue_columns(&self) -> Result<bool> {
        Ok(read_layout(&self.table).await?.v3)
    }

    /// Add the columns v4 added, those this table lacks. Idempotent.
    pub(crate) async fn add_cue_columns(&self) -> Result<()> {
        let _guard = self.write_lock.lock().await;
        let schema = self.table.schema().await.context("reading table schema")?;
        let missing: Vec<arrow_schema::Field> = super::schema::cue_columns()
            .into_iter()
            .filter(|f| schema.field_with_name(f.name()).is_err())
            .collect();
        if !missing.is_empty() {
            let add = Arc::new(arrow_schema::Schema::new(missing));
            self.table
                .add_columns()
                .transform(NewColumnTransform::AllNulls(add))
                .execute()
                .await
                .context("adding the cue columns")?;
        }
        let layout = read_layout(&self.table).await?;
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
        Ok(())
    }

    /// Take the columns v4 added off the table, as a v3 build left it.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn as_a_v3_table(&self) {
        let cues = super::schema::cue_columns();
        let names: Vec<&str> = cues.iter().map(|f| f.name().as_str()).collect();
        self.table.drop_columns(&names).await.unwrap();
        *self.layout.write().unwrap() = read_layout(&self.table).await.unwrap();
    }

    // ── the store's step to v3 (`ops::store_v3`), and nothing else ───────

    /// Does this table still have a column v3 dropped?
    pub(crate) async fn has_v2_columns(&self) -> Result<bool> {
        Ok(read_layout(&self.table).await?.v2)
    }

    /// Rows, live or archived, that match a raw SQL predicate.
    pub(crate) async fn count_raw(&self, predicate: &str) -> Result<usize> {
        self.table
            .count_rows(Some(predicate.to_string()))
            .await
            .with_context(|| format!("counting rows where {predicate}"))
    }

    /// `(tier, status)` of every live row, read from the raw columns: what
    /// the step counts before and after, whatever words the column holds.
    pub(crate) async fn tier_status_pairs(&self) -> Result<Vec<(String, Option<String>)>> {
        let mut stream = self
            .table
            .query()
            .only_if("expired_at IS NULL")
            .select(lancedb::query::Select::columns(&["tier", "status"]))
            .execute()
            .await
            .context("reading tier and status")?;
        let mut out = Vec::new();
        while let Some(batch) = stream.try_next().await.context("reading a batch")? {
            let col = |name: &str| {
                batch
                    .column_by_name(name)
                    .and_then(|c| c.as_any().downcast_ref::<arrow_array::StringArray>().cloned())
            };
            let (Some(tiers), Some(statuses)) = (col("tier"), col("status")) else {
                continue;
            };
            for i in 0..batch.num_rows() {
                let status = (!statuses.is_null(i)).then(|| statuses.value(i).to_string());
                out.push((tiers.value(i).to_string(), status));
            }
        }
        Ok(out)
    }

    /// Every summary made to say what the retired `indexed` flag said: a
    /// summary of a row that is not in the index goes, and a row in it that
    /// has none gets the line the index showed for it. Statements on the
    /// one column, so no other value of a row (its status, its age) is
    /// read or written. Then checked: the rows with a summary are the rows
    /// the flag named, or an error. Answers how many of each there were.
    pub(crate) async fn settle_summaries_by_flag(&self) -> Result<(usize, usize)> {
        if self.table.schema().await?.field_with_name("indexed").is_err() {
            return Ok((0, 0));
        }
        let column = if self.layout().hook { "hook" } else { "summary" };
        let (stale, bare) = super::index::unsettled_sql(column);
        let _guard = self.write_lock.lock().await;
        let mut flagged = self.ids_where(Some(super::index::FLAGGED_SQL)).await?;
        let cleared = self.count_raw(&stale).await?;
        if cleared > 0 {
            self.table
                .update()
                .only_if(stale)
                .column(column, "CAST(NULL AS STRING)")
                .execute()
                .await
                .context("clearing the summaries of rows that are not in the index")?;
        }
        let mut stream = self
            .table
            .query()
            .only_if(bare)
            .select(lancedb::query::Select::columns(&["id", "content"]))
            .execute()
            .await
            .context("reading the rows in the index without a summary")?;
        let mut named = Vec::new();
        while let Some(batch) = stream.try_next().await.context("reading a batch")? {
            let col = |name: &str| {
                batch
                    .column_by_name(name)
                    .and_then(|c| c.as_any().downcast_ref::<arrow_array::StringArray>().cloned())
            };
            let (Some(ids), Some(contents)) = (col("id"), col("content")) else {
                continue;
            };
            for i in 0..ids.len() {
                let line = super::index::opening(contents.value(i));
                named.push((ids.value(i).to_string(), line));
            }
        }
        for (id, line) in &named {
            let value = line
                .as_deref()
                .map_or("CAST(NULL AS STRING)".to_string(), |l| format!("'{}'", escape_sql(l)));
            self.table
                .update()
                .only_if(format!("id = '{}'", escape_sql(id)))
                .column(column, value)
                .execute()
                .await
                .context("giving a row in the index its line")?;
        }
        let mut summed = self.ids_where(Some(&super::index::sql(true, column))).await?;
        flagged.sort();
        summed.sort();
        if flagged != summed {
            return Err(anyhow!(
                "`{}`: {} rows are in the index by the flag but {} have a summary; nothing else was changed",
                self.table.name(),
                flagged.len(),
                summed.len()
            ));
        }
        Ok((cleared, named.len()))
    }

    /// Every row whose status is `old` given `now` (`None`: empty). The
    /// status column alone is written: `updated_at` stays.
    pub(crate) async fn rewrite_status(&self, old: &str, now: Option<&str>) -> Result<usize> {
        let _guard = self.write_lock.lock().await;
        let predicate = format!("status = '{}'", escape_sql(old));
        let n = self.count_raw(&predicate).await?;
        if n == 0 {
            return Ok(0);
        }
        let value = now.map_or("CAST(NULL AS STRING)".to_string(), |v| format!("'{}'", escape_sql(v)));
        self.table
            .update()
            .only_if(predicate)
            .column("status", value)
            .execute()
            .await
            .with_context(|| format!("rewriting status {old}"))?;
        Ok(n)
    }

    /// Drop the columns v3 dropped, those this table has. Idempotent.
    pub(crate) async fn drop_v2_columns(&self) -> Result<()> {
        let _guard = self.write_lock.lock().await;
        let schema = self.table.schema().await.context("reading table schema")?;
        let present: Vec<&str> = super::schema::V2_COLUMNS
            .iter()
            .copied()
            .filter(|c| schema.field_with_name(c).is_ok())
            .collect();
        if !present.is_empty() {
            self.table
                .drop_columns(&present)
                .await
                .with_context(|| format!("dropping {present:?}"))?;
        }
        let layout = read_layout(&self.table).await?;
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
        Ok(())
    }

    /// Put on a row what a build before v3 could: a summary and the flag
    /// beside it, each as it likes (the flag's column added first).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn as_an_older_build(&self, id: &str, summary: Option<&str>, flag: bool) {
        if self.table.schema().await.unwrap().field_with_name("indexed").is_err() {
            let add = Arc::new(arrow_schema::Schema::new(vec![arrow_schema::Field::new(
                "indexed",
                arrow_schema::DataType::Boolean,
                true,
            )]));
            self.table.add_columns().transform(NewColumnTransform::AllNulls(add)).execute().await.unwrap();
        }
        let column = if self.layout().hook { "hook" } else { "summary" };
        let summary = summary.map_or("CAST(NULL AS STRING)".to_string(), |s| format!("'{}'", escape_sql(s)));
        self.table
            .update()
            .only_if(format!("id = '{id}'"))
            .column(column, summary)
            .column("indexed", flag.to_string())
            .execute()
            .await
            .unwrap();
    }

    /// Give the table the columns v3 dropped, as a v2 build left it.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn as_a_v2_table(&self) {
        use arrow_schema::{DataType, Field, Schema, TimeUnit};
        let add = Arc::new(Schema::new(vec![
            Field::new("outcome", DataType::Utf8, true),
            Field::new("indexed", DataType::Boolean, true),
            Field::new("used", DataType::UInt32, true),
            Field::new("review_at", DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())), true),
        ]));
        self.table.add_columns().transform(NewColumnTransform::AllNulls(add)).execute().await.unwrap();
        *self.layout.write().unwrap() = read_layout(&self.table).await.unwrap();
    }

    /// Put a word in a row's status column as it is, as an older build did.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn set_status_raw(&self, id: &str, word: &str) {
        self.table
            .update()
            .only_if(format!("id = '{id}'"))
            .column("status", format!("'{word}'"))
            .execute()
            .await
            .unwrap();
    }

    /// The table's columns, by name and type: what a test holds to
    /// `build_schema`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn column_types(&self) -> Vec<(String, arrow_schema::DataType)> {
        let schema = self.table.schema().await.unwrap();
        let mut out: Vec<_> = schema.fields().iter().map(|f| (f.name().clone(), f.data_type().clone())).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The second chance (`memory::expiry`): `recalled` back to 0, life
    /// restarts at `now`. `None` when the id is not in this table.
    pub async fn renew(&self, id: &str, now: DateTime<Utc>) -> Result<Option<Memory>> {
        let _guard = self.write_lock.lock().await;
        let Some(mut row) = self.get(id).await? else {
            return Ok(None);
        };
        row.recalled = 0;
        row.updated_at = Some(now.trunc_subsecs(6));
        self.upsert(&row).await?;
        Ok(Some(row))
    }

    /// [`Self::update`] without touching `updated_at` — for bookkeeping
    /// that changes where a row belongs, not what it says (the scope
    /// migration's accepts). The row keeps its place in newest-first lists.
    pub async fn update_quiet(&self, id: &str, patch: &MemoryPatch) -> Result<Option<Memory>> {
        let _guard = self.write_lock.lock().await;
        let Some(mut existing) = self.get(id).await? else {
            return Ok(None);
        };
        patch.apply(&mut existing);
        self.upsert(&existing).await?;
        Ok(Some(existing))
    }

    /// Hard-delete a single fact by id. Returns `true` if a row was
    /// removed, `false` if the id wasn't present.
    pub async fn delete(&self, id: &str) -> Result<bool> {
        let removed = self.delete_one(id).await?;
        Ok(removed > 0)
    }

    /// Archive a fact out of live memory: stamp `expired_at = now` and
    /// record the `successor` id that replaced it. The row leaves every
    /// default-filtered read (search / list / scans / counts) but stays on
    /// disk — which is what makes a `replace_ids` merge or a subject
    /// digest reversible (`Filters::superseded_by` is the unpack query).
    /// Deliberately does NOT touch `updated_at`: expiring is bookkeeping,
    /// not activity, and the archived row should keep its original clock.
    /// Returns `false` if the id wasn't present; expiring an already-
    /// expired row just restamps it (idempotent in effect).
    pub async fn expire(&self, id: &str, successor: &str) -> Result<bool> {
        let _guard = self.write_lock.lock().await;
        let Some(mut existing) = self.get(id).await? else {
            return Ok(false);
        };
        existing.expired_at = Some(Utc::now().trunc_subsecs(6));
        existing.superseded_by = Some(successor.to_string());
        self.upsert(&existing).await?;
        Ok(true)
    }

    /// The live notes `ids` name are now said by the fact `fact`, or by none
    /// (`ops::notes`). Bookkeeping, as [`Self::expire`] is: the clock stays.
    /// Answers the ids found.
    pub(crate) async fn put_in_fact(&self, ids: &[String], fact: Option<&str>) -> Result<Vec<String>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let _guard = self.write_lock.lock().await;
        let quoted: Vec<String> = ids.iter().map(|id| format!("'{}'", escape_sql(id))).collect();
        let live = format!("expired_at IS NULL AND id IN ({})", quoted.join(", "));
        let mut rows = self.collect_query(self.table.query().only_if(live)).await?;
        for row in &mut rows {
            row.superseded_by = fact.map(str::to_string);
        }
        self.upsert_all(&rows).await?;
        Ok(rows.into_iter().map(|r| r.id).collect())
    }

    /// Archived-row count (`expired_at IS NOT NULL`) — surfaced in stats
    /// so the archive is visible state, never hidden state.
    pub async fn count_expired(&self, whose: &AccountScope) -> Result<usize> {
        let predicate = match whose.sql() {
            Some(account) => format!("expired_at IS NOT NULL AND {account}"),
            None => "expired_at IS NOT NULL".to_string(),
        };
        self.table
            .count_rows(Some(predicate))
            .await
            .context("counting expired rows in memory table")
    }

    /// Bulk-delete by filter. Returns the number of rows removed.
    ///
    /// Safety: refuses to run with an empty filter — use `Filters::default()`
    /// would match every row, which is almost always a bug. Callers who
    /// genuinely want "forget everything" should iterate over all rows and
    /// delete by id, or drop the table directory externally.
    ///
    /// When `origin` is set, we can't push it as a SQL clause (LanceDB
    /// reserved-word bug — see `apply_origin_filter`), so we fall back to
    /// list-then-delete-by-id. The per-row delete cost is fine at our scale.
    pub async fn forget(&self, filters: &Filters) -> Result<usize> {
        // Safety: an `origin`-only filter would render `to_sql()` as `None`
        // (since origin isn't pushed into SQL anymore). Treat that as
        // non-empty to avoid the "refusing to forget with empty filter"
        // guard accidentally rejecting a perfectly valid origin-only request.
        // Structural check, not SQL-shaped: the archive gate makes to_sql()
        // non-None even for an empty filter, which would wave through a
        // store-wide delete.
        if filters.is_empty() {
            return Err(anyhow!(
                "refusing to forget with empty filter — provide at least one criterion"
            ));
        }
        let predicate = self.sql(filters);

        if filters.origin.is_some() {
            // Origin filter active → list rows that match, delete each by id.
            // Use a generous limit to cover the whole store; pagination here
            // would just complicate the count math.
            let mut victims = self.list(filters, SortOrder::Newest, usize::MAX, 0).await?;
            apply_origin_filter(&mut victims, filters.origin);
            let mut removed = 0;
            for v in victims {
                removed += self.delete_one(&v.id).await? as usize;
            }
            return Ok(removed);
        }

        let predicate =
            predicate.expect("predicate exists when origin is None and filter non-empty");
        self.delete_where(&predicate)
            .await
            .context("deleting memories by filter")
    }

    /// This table's LanceDB name (`semantic` / `episodic`) — what the
    /// maintenance walk needs to find the table's directory on disk.
    pub fn table_name(&self) -> &str {
        self.table.name()
    }

    /// `(fragments, uncompacted fragments)` for the *current* version.
    ///
    /// Deliberately not a count of files in `data/`: compaction unlinks the
    /// fragments it merged, but their files stay on disk until a later
    /// prune can verify no reader holds them (Lance keeps anything younger
    /// than 7 days unless `delete_unverified` is forced). Counting files
    /// therefore keeps reporting the pre-compaction number for days, which
    /// would make the maintenance trigger fire forever against an
    /// already-clean table.
    ///
    /// The second number is Lance's own `num_small_fragments` — its
    /// verdict on what still wants compacting. Preferring it to a
    /// homegrown rows-per-fragment ratio means the threshold tracks
    /// whatever Lance considers small, across version bumps.
    pub async fn fragment_stats(&self) -> Result<(usize, usize)> {
        let stats = self.table.stats().await.context("reading table stats")?;
        Ok((
            stats.fragment_stats.num_fragments,
            stats.fragment_stats.num_small_fragments,
        ))
    }

    /// Physical maintenance: merge fragments, then drop version metadata
    /// older than `prune_older_than`. See `memory::maintenance` for why
    /// this is necessary and how the schedule decides to call it.
    ///
    /// **This must never change what the table says.** Compaction rewrites
    /// rows into fewer files and materializes tombstones; pruning removes
    /// manifests. Live row content and row count are invariant, and a test
    /// asserts exactly that.
    ///
    /// Order matters: compact first, prune second. Compaction *adds* files
    /// (the merged fragments land before the versions referencing the old
    /// ones are removable), so pruning afterwards is what actually returns
    /// the disk — a compact-only pass legitimately grows the table.
    ///
    /// `delete_unverified` is deliberately left unset. Lance only skips
    /// files newer than 7 days when it cannot verify no transaction is
    /// mid-flight, and overriding that requires guaranteeing single-process
    /// ownership of the dataset — which this crate cannot claim while the
    /// CLI's `--episodic` path bypasses the daemon and writes the store
    /// directly.
    ///
    /// Takes the write lock so a compaction can never interleave with a
    /// read-modify-write mutation on the same table.
    pub async fn optimize_storage(&self, prune_older_than: chrono::Duration) -> Result<()> {
        use lancedb::table::{CompactionOptions, OptimizeAction};

        let _guard = self.write_lock.lock().await;

        self.table
            .optimize(OptimizeAction::Compact {
                options: CompactionOptions::default(),
                remap_options: None,
            })
            .await
            .context("compacting fragments")?;

        self.table
            .optimize(OptimizeAction::Prune {
                older_than: Some(prune_older_than),
                delete_unverified: None,
                error_if_tagged_old_versions: None,
            })
            .await
            .context("pruning old versions")?;

        Ok(())
    }

    /// All `tier='core'` facts — the always-load identity/preference set.
    ///
    /// No vector, no similarity gate, no pagination cap: core is the small
    /// durable set surfaced eagerly on every turn, so it's read whole rather
    /// than retrieved. Filters by `tier = 'core'` in SQL (no LanceDB row
    /// limit — `list`'s over-fetch math can't express "unbounded"), then
    /// sorts newest-first in process to match `list`'s default order.
    pub async fn core_facts(&self, account: AccountScope) -> Result<Vec<Memory>> {
        let filters = Filters {
            tier: Some(Tier::Core),
            ..Filters::of(account)
        };
        let mut q = self.table.query();
        if let Some(sql) = self.sql(&filters) {
            q = q.only_if(sql);
        }
        let mut facts = self.collect_query(q).await?;
        facts.sort_by(|a, b| b.activity_timestamp().cmp(&a.activity_timestamp()));
        Ok(facts)
    }

    /// Count the rows matching `predicate`, delete them, and return that
    /// pre-delete count as the number removed.
    ///
    /// lancedb 0.29's `Table::delete` yields only a `DeleteResult` (table
    /// version, no deleted-row count), so an exact single-call number
    /// isn't available. Counting the *predicate* — not the whole table —
    /// before the delete replaces two full-table `count_rows(None)` scans
    /// with one scoped scan and narrows the count→delete race window:
    /// under the shared-`MemoryStore` daemon (`Arc<handle::Memory>`), the old
    /// `count()-before − count()-after` could be skewed by any concurrent
    /// insert/delete on an unrelated row, whereas now only a concurrent
    /// change to rows matching `predicate` can affect the reported count.
    /// The delete itself is always complete regardless; only the returned
    /// tally is best-effort.
    async fn delete_where(&self, predicate: &str) -> Result<usize> {
        let removed = self
            .table
            .count_rows(Some(predicate.to_string()))
            .await
            .context("counting rows matching delete predicate")?;
        // The ids first, so the change log can name what is about to go.
        let doomed = if self.changes.get().is_some() && removed > 0 {
            self.ids_where(Some(predicate)).await?
        } else {
            Vec::new()
        };
        self.table
            .delete(predicate)
            .await
            .context("executing delete")?;
        self.record(super::changes::Op::Delete, &doomed);
        Ok(removed)
    }

    /// Delete the single row with the given id. Returns the number removed
    /// (0 or 1 in practice). Private — public API uses `delete` / `update`.
    async fn delete_one(&self, id: &str) -> Result<usize> {
        self.delete_where(&format!("id = '{}'", escape_sql(id)))
            .await
            .with_context(|| format!("deleting memory {id}"))
    }

    async fn collect_query<Q: ExecutableQuery>(&self, q: Q) -> Result<Vec<Memory>> {
        let mut stream = q.execute().await.context("executing facts query")?;
        let mut out: Vec<Memory> = Vec::new();
        while let Some(batch) = stream
            .try_next()
            .await
            .context("reading next batch from facts query")?
        {
            if batch.num_rows() == 0 {
                continue;
            }
            out.extend(record_batch_to_memories(&batch)?);
        }
        Ok(out)
    }
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::types::{MemoryType, Origin};
    use tempfile::TempDir;

    async fn fresh_store() -> (MemoryStore, TempDir) {
        let dir = TempDir::new().unwrap();
        let store = MemoryStore::open_semantic(dir.path()).await.unwrap();
        (store, dir)
    }

    fn make_fact(content: &str, t: MemoryType) -> Memory {
        Memory::new(content, t, Origin::User)
    }

    #[tokio::test]
    async fn opens_and_creates_empty_table() {
        let (store, _dir) = fresh_store().await;
        assert_eq!(store.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn open_is_idempotent() {
        let dir = TempDir::new().unwrap();
        {
            let store = MemoryStore::open_semantic(dir.path()).await.unwrap();
            store
                .insert(&[make_fact("first", MemoryType::Fact)])
                .await
                .unwrap();
        }
        // Re-opening finds the table and sees the existing row.
        let store = MemoryStore::open_semantic(dir.path()).await.unwrap();
        assert_eq!(store.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn episodic_table_is_separate_from_facts() {
        let dir = TempDir::new().unwrap();
        // Same lancedb dir, two tables in one connection.
        let facts = MemoryStore::open_semantic(dir.path()).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir.path()).await.unwrap();

        let fact = make_fact("curated fact", MemoryType::Fact);
        let fact_id = fact.id.clone();
        facts.insert(&[fact]).await.unwrap();
        episodic
            .insert(&[make_fact("staged experience", MemoryType::Learned)])
            .await
            .unwrap();

        // Each table holds exactly its own row.
        assert_eq!(facts.count().await.unwrap(), 1);
        assert_eq!(episodic.count().await.unwrap(), 1);

        // True isolation: the semantic row is invisible to the episodic store
        // even though they share one LanceDB connection.
        assert!(episodic.get(&fact_id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn external_commits_visible_without_reopen() {
        let dir = TempDir::new().unwrap();
        // Long-lived handle first (the daemon), then a second independent
        // open of the same table (a CLI invocation) that commits a row.
        let daemon = MemoryStore::open_episodic(dir.path()).await.unwrap();
        let cli = MemoryStore::open_episodic(dir.path()).await.unwrap();

        let staged = make_fact("staged from a second process", MemoryType::Learned);
        let staged_id = staged.id.clone();
        cli.insert(&[staged]).await.unwrap();

        // The pre-existing handle must see the external commit on its next
        // read — no reopen, no restart.
        assert_eq!(daemon.count().await.unwrap(), 1);
        assert!(daemon.get(&staged_id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn open_episodic_is_idempotent() {
        let dir = TempDir::new().unwrap();
        {
            let store = MemoryStore::open_episodic(dir.path()).await.unwrap();
            store
                .insert(&[make_fact("staged", MemoryType::Learned)])
                .await
                .unwrap();
        }
        // Re-opening finds the episodic table and sees the existing row.
        let store = MemoryStore::open_episodic(dir.path()).await.unwrap();
        assert_eq!(store.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn insert_returns_row_count() {
        let (store, _dir) = fresh_store().await;
        let facts = vec![
            make_fact("a", MemoryType::Fact),
            make_fact("b", MemoryType::Preference),
        ];
        assert_eq!(store.insert(&facts).await.unwrap(), 2);
        assert_eq!(store.count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn insert_empty_slice_is_a_noop() {
        let (store, _dir) = fresh_store().await;
        assert_eq!(store.insert(&[]).await.unwrap(), 0);
        assert_eq!(store.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn get_finds_inserted_fact() {
        let (store, _dir) = fresh_store().await;
        let mut f = make_fact("find me", MemoryType::Learned);
        f.summary = Some("dates on macos".into());
        f.scope = Some("/w/p".into());
        let id = f.id.clone();
        store.insert(&[f.clone()]).await.unwrap();

        let got = store.get(&id).await.unwrap().expect("fact missing");
        assert_eq!(got, f);
    }

    #[tokio::test]
    async fn get_returns_none_for_missing_id() {
        let (store, _dir) = fresh_store().await;
        store
            .insert(&[make_fact("x", MemoryType::Fact)])
            .await
            .unwrap();
        let missing = crate::memory::types::short_id();
        assert!(store.get(&missing).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn insert_many_then_count() {
        let (store, _dir) = fresh_store().await;
        let facts: Vec<Memory> = (0..50)
            .map(|i| make_fact(&format!("f{i}"), MemoryType::Fact))
            .collect();
        store.insert(&facts).await.unwrap();
        assert_eq!(store.count().await.unwrap(), 50);
    }

    // ── search + list tests ────────────────────────────────────────────────

    use super::super::schema::VECTOR_DIM;
    use chrono::Duration;

    fn with_vector(mut f: Memory, value: f32) -> Memory {
        f.vector = Some(vec![value; VECTOR_DIM as usize]);
        f
    }

    #[tokio::test]
    async fn default_filter_renders_only_the_two_gates() {
        // The default filter is structurally empty (forget refuses it) but
        // still renders the two always-on gates: the owner's rows, live only.
        assert!(Filters::default().is_empty());
        assert_eq!(
            Filters::default().to_sql().as_deref(),
            Some("account_id IS NULL AND expired_at IS NULL")
        );
        // Opting into the archive and every account removes both gates —
        // nothing left to render.
        let all = Filters {
            include_expired: true,
            account: AccountScope::Any,
            ..Filters::default()
        };
        assert!(all.to_sql().is_none());
        // The unpack query targets one survivor's archived members.
        let unpack = Filters {
            superseded_by: Some("abc123".into()),
            account: AccountScope::Any,
            ..Filters::default()
        };
        assert!(!unpack.is_empty());
        assert_eq!(unpack.to_sql().as_deref(), Some("superseded_by = 'abc123'"));
    }

    #[tokio::test]
    async fn account_scope_renders_and_admits() {
        let mine = Filters {
            account: AccountScope::Id("u1".into()),
            ..Filters::default()
        };
        assert_eq!(
            mine.to_sql().as_deref(),
            Some("account_id = 'u1' AND expired_at IS NULL")
        );
        // Scope alone is not a filter: forget must not take a person by scope.
        assert!(mine.is_empty());
        let any = Filters {
            apps: vec!["dj".into(), "cfo".into()],
            ..Filters::default()
        };
        assert!(!any.is_empty());
        let sql = any.to_sql().unwrap();
        assert!(sql.contains("/.linggen/skills/dj'"), "{sql}");
        assert!(sql.contains("/.linggen/skills/cfo/%'"), "{sql}");
        assert!(!sql.contains("array_has"), "{sql}");
        // While the v1 column survives, the old namespace still answers.
        let legacy = Filters {
            legacy_contexts: true,
            ..any.clone()
        };
        assert!(legacy
            .to_sql()
            .unwrap()
            .contains("array_has(contexts, 'dj')"));

        let mut unstamped = Memory::new("x", MemoryType::Fact, Origin::User);
        let mut theirs = unstamped.clone();
        theirs.account_id = Some("u1".into());
        let mut homes = unstamped.clone();
        homes.account_id = Some("u-home".into());
        let home = AccountScope::Home(Some("u-home".into()));
        assert!(home.admits(&unstamped) && home.admits(&homes));
        assert!(!home.admits(&theirs));
        assert!(AccountScope::Home(None).admits(&unstamped));
        assert!(!AccountScope::Home(None).admits(&homes));
        assert!(AccountScope::Id("u1".into()).admits(&theirs));
        assert!(!AccountScope::Id("u1".into()).admits(&unstamped));
        assert!(!AccountScope::Id("u1".into()).admits(&homes));
        assert!(AccountScope::Any.admits(&theirs));
        unstamped.account_id = Some("device:abc".into());
        assert!(!home.admits(&unstamped));
        let home_sql = Filters::of(home.clone()).to_sql().unwrap();
        assert_eq!(
            home_sql,
            "(account_id IS NULL OR account_id = 'u-home') AND expired_at IS NULL"
        );
        assert_eq!(
            AccountScope::from_args(Some("  ".into()), false, false),
            AccountScope::Home(None)
        );
        assert_eq!(
            AccountScope::from_args(Some("u-home".into()), true, false),
            home
        );
        assert_eq!(
            AccountScope::from_args(Some("u1".into()), false, false),
            AccountScope::Id("u1".into())
        );
        assert_eq!(
            AccountScope::from_args(Some("u1".into()), true, true),
            AccountScope::Any
        );
    }

    /// The look-up an adviser makes: every row that can be for one use, in
    /// one year, whichever clock wrote its date.
    #[tokio::test]
    async fn rows_are_read_by_use_and_by_when_it_happened() {
        use chrono::{Local, TimeZone};
        let dir = TempDir::new().unwrap();
        let store = MemoryStore::open_episodic(dir.path()).await.unwrap();
        let local = |y, m, d, h| Local.with_ymd_and_hms(y, m, d, h, 30, 0).unwrap().with_timezone(&Utc);
        let date = |y, m, d| Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap();
        let fact = |content: &str, at, uses: &[&str]| {
            let mut m = Memory::new(content, MemoryType::Fact, Origin::User);
            m.tier = Tier::Episodic;
            m.occurred_at = Some(at);
            m.uses = uses.iter().map(|u| u.to_string()).collect();
            m
        };
        let mut rows = vec![
            fact("late on New Year's Eve", local(2026, 12, 31, 23), &["taxes"]),
            fact("early on New Year's Day", local(2026, 1, 1, 0), &["moving", "taxes"]),
            fact("a date, the first of the year", date(2026, 1, 1), &["taxes"]),
            fact("the year after, a date", date(2027, 1, 1), &["taxes"]),
            fact("the year before", local(2025, 12, 31, 23), &["taxes"]),
            fact("for something else", local(2026, 6, 1, 9), &["pets"]),
            fact("for nothing yet", local(2026, 6, 1, 9), &[]),
        ];
        // Written later: `since` would go by that, this look-up does not.
        rows[0].updated_at = Some(local(2027, 3, 1, 9));
        store.insert(&rows).await.unwrap();
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d);
        let year = Filters { happened_from: day(2026, 1, 1), happened_to: day(2026, 12, 31), ..Default::default() };
        assert!(!year.is_empty());
        let read = |f: Filters| {
            let store = &store;
            async move {
                let mut got: Vec<String> =
                    store.list(&f, SortOrder::Oldest, 20, 0).await.unwrap().into_iter().map(|m| m.content).collect();
                got.sort();
                got
            }
        };
        let taxes = read(Filters { uses: vec!["taxes".into(), "insurance".into()], ..year.clone() }).await;
        assert_eq!(taxes, ["a date, the first of the year", "early on New Year's Day", "late on New Year's Eve"]);
        assert_eq!(read(year).await.len(), 5);
    }

    #[tokio::test]
    async fn filters_sql_builds_single_clauses() {
        let f = Filters {
            apps: Vec::new(),
            in_index: Some(true),
            scope_in: vec!["/w/a".into()],
            scope_under: Vec::new(),
            no_skills: true,
            legacy_contexts: false,
            legacy_cwd: false,
            legacy_hook: false,
            short_term: false,
            types: vec![MemoryType::Fixed],
            exclude_types: Vec::new(),
            origin: Some(Origin::User),
            tier: Some(Tier::Core),
            status: Vec::new(),
            status_not: Vec::new(),
            since: None,
            until: None,
            happened_from: None,
            happened_to: None,
            uses: Vec::new(),
            written_before: None,
            written_since: None,
            source_session: None,
            scope_root: None,
            whole_memory: false,
            include_expired: false,
            superseded_by: None,
            account: AccountScope::Home(None),
        };
        let sql = f.to_sql().unwrap();
        assert!(sql.contains("summary IS NOT NULL"), "{sql}");
        assert!(sql.contains("scope IN ('/w/a')"), "{sql}");
        assert!(sql.contains("(scope IS NULL OR ") && sql.contains(" OR NOT (scope = '"), "{sql}");
        // A v1 table not yet renamed: the same filter says `cwd`.
        let v1 = Filters {
            legacy_cwd: true,
            ..f.clone()
        }
        .to_sql()
        .unwrap();
        assert!(
            v1.contains("cwd IN ('/w/a')") && !v1.contains("scope "),
            "{v1}"
        );
        assert!(sql.contains("type = 'fixed'"));
        // origin/from is intentionally NOT in the SQL — applied post-fetch
        // because LanceDB returns 0 rows for `"from" = 'user'` even though
        // the column has matching values.
        assert!(!sql.contains("\"from\""));
        // tier IS pushed down — not a SQL keyword, so the plain clause works.
        assert!(sql.contains("tier = 'core'"));
        assert!(sql.contains(" AND "));
    }

    #[tokio::test]
    async fn scope_root_keeps_the_nested_and_the_unscoped() {
        let f = Filters {
            scope_root: Some("/Users/l/work/linggen".into()),
            ..Default::default()
        };
        let sql = f.to_sql().unwrap();
        // The project itself, and anything inside it.
        assert!(sql.contains("scope = '/Users/l/work/linggen'"), "{sql}");
        assert!(
            sql.contains("scope LIKE '/Users/l/work/linggen/%'"),
            "{sql}"
        );
        // And the rows that belong to no project — who the user is, not what
        // they were working on. Scoping those away is worse than not scoping.
        assert!(sql.contains("scope IS NULL"), "{sql}");
        // A sibling sharing the prefix is a DIFFERENT project: the trailing
        // separator is what keeps `linggen-mobile` out of `linggen`.
        assert!(!sql.contains("LIKE '/Users/l/work/linggen%'"), "{sql}");
    }

    #[tokio::test]
    async fn recall_scope_is_root_subtree_parents_and_person_rows() {
        let home = crate::memory::scope::home();
        let root = home.join("w/linggen/skills");
        let f = Filters {
            scope_root: Some(root.to_string_lossy().to_string()),
            ..Default::default()
        };
        let sql = f.to_sql().unwrap();
        let w = home.join("w").to_string_lossy().to_string();
        assert!(sql.contains(&format!("'{w}'")), "a parent of root: {sql}");
        assert!(sql.contains("scope IS NULL"), "{sql}");
        assert!(
            !sql.contains(&format!("'{}'", home.to_string_lossy())),
            "home is never a scope: {sql}"
        );

        // A skill's own session: its dir only, no person rows.
        let skill = Filters {
            scope_root: Some(
                home.join(".linggen/skills/cfo")
                    .to_string_lossy()
                    .to_string(),
            ),
            ..Default::default()
        };
        let sql = skill.to_sql().unwrap();
        assert!(!sql.contains("scope IS NULL"), "{sql}");
        assert!(sql.contains("/.linggen/skills/cfo/%'"), "{sql}");

        // No root: person rows only, their own talk told on the phone too.
        for nowhere in [home.clone(), home.join(".linggen")] {
            let f = Filters {
                scope_root: Some(nowhere.to_string_lossy().to_string()),
                ..Default::default()
            };
            let sql = f.to_sql().unwrap();
            assert!(
                sql.contains("scope IS NULL") && !sql.contains("NOT (") && !sql.contains("/skills/%"),
                "{sql}"
            );
        }
    }

    #[tokio::test]
    async fn recall_scope_on_the_table() {
        let (store, _dir) = fresh_store().await;
        let home = crate::memory::scope::home();
        let at = |p: &str| Some(home.join(p).to_string_lossy().to_string());
        let mut lingjing = make_fact("lingjing rule", MemoryType::Preference);
        lingjing.scope = at("w/linggen/skills/lingjing");
        let mut sanji = make_fact("sanji rule", MemoryType::Preference);
        sanji.scope = at("w/rust/sanji");
        let mut workspace = make_fact("commit on main", MemoryType::Preference);
        workspace.scope = at("w");
        let person = make_fact("likes tea", MemoryType::Preference);
        let mut cfo = make_fact("budget in CAD", MemoryType::Preference);
        cfo.scope = at(".linggen/skills/cfo");
        store
            .insert(&[lingjing, sanji, workspace, person, cfo])
            .await
            .unwrap();
        let seen = |scope: &str| {
            let f = Filters {
                scope_root: Some(scope.to_string()),
                ..Default::default()
            };
            let store = &store;
            async move {
                let mut v: Vec<String> = store
                    .list(&f, SortOrder::Newest, 50, 0)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|m| m.content)
                    .collect();
                v.sort();
                v
            }
        };
        assert_eq!(
            seen(&at("w/linggen/skills").unwrap()).await,
            ["commit on main", "likes tea", "lingjing rule"]
        );
        assert_eq!(
            seen(&at(".linggen/skills/cfo").unwrap()).await,
            ["budget in CAD"]
        );
        assert_eq!(seen(&home.to_string_lossy()).await, ["likes tea"]);
    }

    /// One row per distance band, all with the same vector, so a search's
    /// score is exactly cosine (0.8) × the row's weight.
    async fn banded_store() -> (MemoryStore, TempDir, PathBuf) {
        let (store, dir) = fresh_store().await;
        let home = crate::memory::scope::home();
        let at = |p: &str| Some(home.join(p).to_string_lossy().to_string());
        let mut v = vec![0.0_f32; VECTOR_DIM as usize];
        v[0] = 0.8;
        v[1] = 0.6;
        let row = |content: &str, scope: Option<String>| {
            let mut m = make_fact(content, MemoryType::Fact);
            m.scope = scope;
            m.vector = Some(v.clone());
            m
        };
        store
            .insert(&[
                row("same", at("w/linggen")),
                row("child", at("w/linggen/linggen")),
                row("grandchild", at("w/linggen/skills/lingjing")),
                row("parent", at("w")),
                row("sibling", at("w/linggen-old")),
                row("far", at("w/rust/sanji")),
                row("person", None),
                row("app", at(".linggen/skills/cfo")),
                row("app deep", at(".linggen/skills/cfo/data")),
            ])
            .await
            .unwrap();
        (store, dir, home)
    }

    fn query_vec() -> Vec<f32> {
        let mut q = vec![0.0_f32; VECTOR_DIM as usize];
        q[0] = 1.0;
        q
    }

    /// Rows as `(content, score)`, best first; equal scores by content, so
    /// the order never rides on the table's scan order.
    async fn weighed(
        store: &MemoryStore,
        root: Option<String>,
        floor: Option<f32>,
    ) -> Vec<(String, f32)> {
        let f = Filters {
            scope_root: root,
            ..Default::default()
        };
        let mut got = store
            .hybrid_scored(&crate::memory::Ask::new(&query_vec(), "", 50, crate::memory::Bar::asked(floor)), &f)
            .await
            .unwrap()
            .into_iter()
            .map(|h| (h.memory.content, (h.score * 1000.0).round() / 1000.0))
            .collect::<Vec<_>>();
        got.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        got
    }

    #[tokio::test]
    async fn search_weighs_each_distance_band() {
        let (store, _dir, home) = banded_store().await;
        let root = home.join("w/linggen").to_string_lossy().to_string();
        let got = weighed(&store, Some(root), None).await;
        assert_eq!(
            got,
            [
                ("same".to_string(), 0.88),
                ("child".to_string(), 0.8),
                ("person".to_string(), 0.8),
                ("parent".to_string(), 0.72),
                ("grandchild".to_string(), 0.68),
                ("sibling".to_string(), 0.68),
                ("far".to_string(), 0.64),
            ],
            "no app row, every other row weighed by its distance"
        );
    }

    #[tokio::test]
    async fn weighted_min_score_gates_search() {
        let (store, _dir, home) = banded_store().await;
        let root = home.join("w/linggen").to_string_lossy().to_string();
        let names: Vec<String> = weighed(&store, Some(root), Some(0.7))
            .await
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, ["same", "child", "person", "parent"]);
    }

    #[tokio::test]
    async fn a_skill_session_still_sees_only_its_own_rows() {
        let (store, _dir, home) = banded_store().await;
        let skill = home
            .join(".linggen/skills/cfo")
            .to_string_lossy()
            .to_string();
        let mut got = weighed(&store, Some(skill), None).await;
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            [("app".to_string(), 0.8), ("app deep".to_string(), 0.8)],
            "its own rows only, unweighed"
        );
    }

    #[tokio::test]
    async fn no_root_sessions_weigh_and_never_see_app_rows() {
        let (store, _dir, home) = banded_store().await;
        let ws = home
            .join(".linggen/workspace")
            .to_string_lossy()
            .to_string();
        let got = weighed(&store, Some(ws), None).await;
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names[0], "person");
        assert!(!names.iter().any(|n| n.starts_with("app")), "{names:?}");
        assert!(got[1..].iter().all(|(_, s)| *s == 0.64), "{got:?}");
        // No root at all: unweighed and unfiltered, as before.
        let all = weighed(&store, None, None).await;
        assert_eq!(all.len(), 9);
        assert!(all.iter().all(|(_, s)| *s == 0.8));
    }

    #[tokio::test]
    async fn search_filter_split() {
        let home = crate::memory::scope::home();
        let skill = Filters {
            scope_root: Some(
                home.join(".linggen/skills/dj")
                    .to_string_lossy()
                    .to_string(),
            ),
            ..Default::default()
        };
        let (f, w) = skill.for_search();
        assert!(w.is_none() && f.scope_root == skill.scope_root && !f.no_skills);
        let owner = Filters {
            scope_root: Some("/Users/l/work/linggen/".into()),
            ..Default::default()
        };
        let (f, w) = owner.for_search();
        assert!(f.scope_root.is_none() && f.no_skills);
        assert_eq!(
            w.unwrap().root,
            Some(PathBuf::from("/Users/l/work/linggen"))
        );
        let sql = f.to_sql().unwrap();
        assert!(
            sql.contains("(scope IS NULL OR ") && sql.contains(" OR NOT (scope = '") && sql.contains("/.linggen/skills/%'"),
            "{sql}"
        );
        let (f, w) = Filters::default().for_search();
        assert!(w.is_none() && !f.no_skills);
    }

    /// What the person tells on the phone is filed in the companion's folder:
    /// every read from home and from a project takes it in, as it takes a row
    /// filed nowhere. An app's rows stay out, and at another app its own
    /// askers see neither.
    #[tokio::test]
    async fn what_is_told_on_the_phone_is_found_from_home_and_an_apps_rows_are_not() {
        let (store, _dir) = fresh_store().await;
        let home = crate::memory::scope::home();
        let mut v = vec![0.0_f32; VECTOR_DIM as usize];
        v[0] = 1.0;
        let row = |content: &str, dir: &str| {
            let mut m = make_fact(content, MemoryType::Fact);
            m.scope = Some(home.join(dir).to_string_lossy().to_string());
            m.vector = Some(v.clone());
            m
        };
        store
            .insert(&[
                row("told on the phone", ".linggen/skills/yinyue"),
                row("cfo's", ".linggen/skills/cfo"),
                row("a game's", ".linggen/skills/lingjing"),
            ])
            .await
            .unwrap();
        for (root, want) in [
            (home.clone(), vec!["told on the phone"]),
            (home.join("w/linggen"), vec!["told on the phone"]),
            (home.join(".linggen/skills/cfo"), vec!["cfo's"]),
        ] {
            let f = Filters { scope_root: Some(root.to_string_lossy().to_string()), ..Default::default() };
            let listed = store.list(&f, SortOrder::Newest, 10, 0).await.unwrap();
            let listed: Vec<String> = listed.into_iter().map(|r| r.content).collect();
            assert_eq!(listed, want, "list at {root:?}");
            let ask = crate::memory::Ask::new(&v, "", 10, crate::memory::Bar::Unasked);
            let found = store.hybrid_scored(&ask, &f).await.unwrap();
            let found: Vec<(String, f32)> = found.into_iter().map(|h| (h.memory.content, h.weight)).collect();
            assert_eq!(found, [(want[0].to_string(), 1.0)], "search at {root:?}");
        }
    }

    /// The owner's own agent at an app finds what it finds at home, and the
    /// app's rows, never another app's; the app's other askers its rows alone.
    #[tokio::test]
    async fn the_owners_agent_at_an_app_has_its_whole_memory() {
        let (store, _dir) = fresh_store().await;
        let skills = crate::memory::scope::home().join(".linggen/skills");
        let at = |name: &str, scope: Option<String>| {
            let mut m = make_fact(name, MemoryType::Fact);
            m.scope = scope;
            m
        };
        let app = |name: &str| Some(skills.join(name).to_string_lossy().to_string());
        store
            .insert(&[at("person", None), at("work", Some("/w/x".into())), at("dj's", app("dj")), at("cfo's", app("cfo"))])
            .await
            .unwrap();
        let seen = |whole_memory| {
            let f = Filters { scope_root: app("dj"), whole_memory, ..Default::default() };
            let store = &store;
            async move {
                let rows = store.list(&f, SortOrder::Newest, 10, 0).await.unwrap();
                let mut names: Vec<String> = rows.into_iter().map(|r| r.content).collect();
                names.sort();
                (names, f.for_search().1.is_some())
            }
        };
        assert_eq!(seen(true).await, (vec!["dj's".into(), "person".into(), "work".into()], true));
        assert_eq!(seen(false).await, (vec!["dj's".to_string()], false));
    }

    #[tokio::test]
    async fn scope_root_ignores_a_trailing_slash() {
        let f = Filters {
            scope_root: Some("/Users/l/work/linggen/".into()),
            ..Default::default()
        };
        let sql = f.to_sql().unwrap();
        assert!(sql.contains("scope = '/Users/l/work/linggen'"), "{sql}");
        assert!(
            sql.contains("scope LIKE '/Users/l/work/linggen/%'"),
            "{sql}"
        );
    }

    #[tokio::test]
    async fn types_and_exclude_types_filter_on_the_table() {
        let (store, _dir) = fresh_store().await;
        store
            .insert(&[
                make_fact("p", MemoryType::Preference),
                make_fact("f", MemoryType::Fact),
                make_fact("d", MemoryType::Decision),
            ])
            .await
            .unwrap();
        let names = |rows: Vec<Memory>| {
            let mut v: Vec<String> = rows.into_iter().map(|r| r.content).collect();
            v.sort();
            v
        };
        let without_prefs = Filters {
            exclude_types: vec![MemoryType::Preference],
            ..Default::default()
        };
        let rows = store
            .list(&without_prefs, SortOrder::Newest, 50, 0)
            .await
            .unwrap();
        assert_eq!(names(rows), ["d", "f"]);

        let two = Filters {
            types: vec![MemoryType::Preference, MemoryType::Decision],
            ..Default::default()
        };
        let rows = store.list(&two, SortOrder::Newest, 50, 0).await.unwrap();
        assert_eq!(names(rows), ["d", "p"]);
    }

    #[tokio::test]
    async fn list_with_empty_filters_returns_all_newest_first() {
        let (store, _dir) = fresh_store().await;

        // list() orders by activity_timestamp (updated_at ?? created_at), so the
        // fixtures have to differ THERE. Stamping only occurred_at leaves all
        // three tied on the real key — successive Utc::now() calls share one
        // microsecond ~86% of the time — and a tied stable sort just returns
        // scan order, which is the store's to choose, not ours to assert.
        let mut old = make_fact("old", MemoryType::Fact);
        old.created_at = Utc::now() - Duration::days(3);
        let mut mid = make_fact("mid", MemoryType::Fact);
        mid.created_at = Utc::now() - Duration::days(1);
        let mut new = make_fact("new", MemoryType::Fact);
        // Back-dated occurred_at on the NEWEST row: list must not reorder on it.
        // That is effective_timestamp's key, deliberately not this one.
        new.occurred_at = Some(Utc::now() - Duration::days(10));

        store.insert(&[old, mid, new]).await.unwrap();

        let results = store
            .list(&Filters::default(), SortOrder::Newest, 10, 0)
            .await
            .unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].content, "new");
        assert_eq!(results[1].content, "mid");
        assert_eq!(results[2].content, "old");

        let oldest_first = store
            .list(&Filters::default(), SortOrder::Oldest, 10, 0)
            .await
            .unwrap();
        assert_eq!(oldest_first[0].content, "old");
        assert_eq!(oldest_first[2].content, "new");
    }

    #[tokio::test]
    async fn list_returns_global_newest_when_limit_below_total() {
        // Regression: `list` must sort the FULL filtered set before slicing
        // the page window. A DB-side limit-then-sort returns an arbitrary
        // `limit` rows — the bug that made list(Newest, 1) (and the dashboard
        // "latest" badge) pick a random row, and would corrupt page 1 once a
        // store exceeds the page size.
        let (store, _dir) = fresh_store().await;

        // Six rows one hour apart, inserted OLDEST-first so the newest rows
        // are written last — a fetch of the first N would miss them.
        let base = Utc::now() - Duration::days(1);
        let mut facts = Vec::new();
        for i in 0..6 {
            let mut f = make_fact(&format!("row{i}"), MemoryType::Fact);
            f.created_at = base + Duration::hours(i);
            facts.push(f);
        }
        store.insert(&facts).await.unwrap();

        // limit 2 of 6 → the two GLOBAL newest, in order.
        let top2 = store
            .list(&Filters::default(), SortOrder::Newest, 2, 0)
            .await
            .unwrap();
        assert_eq!(top2.len(), 2);
        assert_eq!(top2[0].content, "row5");
        assert_eq!(top2[1].content, "row4");

        // limit 1 → the single global newest (the count endpoint relies on this).
        let top1 = store
            .list(&Filters::default(), SortOrder::Newest, 1, 0)
            .await
            .unwrap();
        assert_eq!(top1.len(), 1);
        assert_eq!(top1[0].content, "row5");
    }

    #[tokio::test]
    async fn list_offset_pages_through_results() {
        let (store, _dir) = fresh_store().await;

        let mut a = make_fact("a", MemoryType::Fact);
        a.occurred_at = Some(Utc::now() - Duration::days(5));
        let mut b = make_fact("b", MemoryType::Fact);
        b.occurred_at = Some(Utc::now() - Duration::days(4));
        let mut c = make_fact("c", MemoryType::Fact);
        c.occurred_at = Some(Utc::now() - Duration::days(3));
        let mut d = make_fact("d", MemoryType::Fact);
        d.occurred_at = Some(Utc::now() - Duration::days(2));
        let mut e = make_fact("e", MemoryType::Fact);
        e.occurred_at = Some(Utc::now() - Duration::days(1));

        store.insert(&[a, b, c, d, e]).await.unwrap();

        let page1 = store
            .list(&Filters::default(), SortOrder::Oldest, 2, 0)
            .await
            .unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].content, "a");
        assert_eq!(page1[1].content, "b");

        let page2 = store
            .list(&Filters::default(), SortOrder::Oldest, 2, 2)
            .await
            .unwrap();
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].content, "c");
        assert_eq!(page2[1].content, "d");

        let page3 = store
            .list(&Filters::default(), SortOrder::Oldest, 2, 4)
            .await
            .unwrap();
        assert_eq!(page3.len(), 1);
        assert_eq!(page3[0].content, "e");

        let past_end = store
            .list(&Filters::default(), SortOrder::Oldest, 2, 10)
            .await
            .unwrap();
        assert!(past_end.is_empty());
    }

    #[tokio::test]
    async fn list_filters_by_type_and_index() {
        let (store, _dir) = fresh_store().await;

        let a = make_fact("a", MemoryType::Preference);
        let mut b = make_fact("b", MemoryType::Fixed);
        b.summary = Some("b".into());
        b.scope = Some("/w/linggen".into());
        let mut c = make_fact("c", MemoryType::Fixed);
        c.scope = Some("/w/linggen".into());

        store.insert(&[a, b, c]).await.unwrap();

        let only_fixed_in_linggen = store
            .list(
                &Filters {
                    in_index: Some(true),
                    scope_in: vec!["/w/linggen".into()],
                    types: vec![MemoryType::Fixed],
                    ..Default::default()
                },
                SortOrder::Newest,
                10,
                0,
            )
            .await
            .unwrap();

        assert_eq!(only_fixed_in_linggen.len(), 1);
        assert_eq!(only_fixed_in_linggen[0].content, "b");
    }

    #[tokio::test]
    async fn list_types_are_or_combined() {
        let (store, _dir) = fresh_store().await;
        let a = make_fact("pref", MemoryType::Preference);
        let b = make_fact("fix", MemoryType::Fixed);
        let c = make_fact("tried", MemoryType::Tried);
        store.insert(&[a, b, c]).await.unwrap();

        let prefs_or_fixes = store
            .list(
                &Filters {
                    types: vec![MemoryType::Preference, MemoryType::Fixed],
                    ..Default::default()
                },
                SortOrder::Newest,
                10,
                0,
            )
            .await
            .unwrap();
        assert_eq!(prefs_or_fixes.len(), 2);
    }

    #[tokio::test]
    async fn list_filters_by_time_range() {
        let (store, _dir) = fresh_store().await;
        let now = Utc::now();

        let mut old = make_fact("old", MemoryType::Fact);
        old.occurred_at = Some(now - Duration::days(10));
        let mut recent = make_fact("recent", MemoryType::Fact);
        recent.occurred_at = Some(now - Duration::hours(2));

        store.insert(&[old, recent]).await.unwrap();

        let since_yesterday = store
            .list(
                &Filters {
                    since: Some(now - Duration::days(1)),
                    ..Default::default()
                },
                SortOrder::Newest,
                10,
                0,
            )
            .await
            .unwrap();
        assert_eq!(since_yesterday.len(), 1);
        assert_eq!(since_yesterday[0].content, "recent");
    }

    #[tokio::test]
    async fn written_since_ignores_the_back_dated_occurred_at() {
        // A late row about an old day — the shape that reopens a judged day.
        let (store, _dir) = fresh_store().await;
        let now = Utc::now();
        let stamp = now - Duration::hours(1);

        let mut judged = make_fact("judged", MemoryType::Fact);
        judged.created_at = now - Duration::days(2);
        judged.occurred_at = Some(now - Duration::days(2));
        let mut late = make_fact("late", MemoryType::Fact);
        late.occurred_at = Some(now - Duration::days(2));

        store.insert(&[judged, late]).await.unwrap();

        let unjudged = store
            .list(
                &Filters {
                    written_since: Some(stamp),
                    ..Default::default()
                },
                SortOrder::Oldest,
                10,
                0,
            )
            .await
            .unwrap();
        assert_eq!(unjudged.len(), 1);
        assert_eq!(unjudged[0].content, "late");
    }

    #[tokio::test]
    async fn search_returns_nearest_first() {
        let (store, _dir) = fresh_store().await;

        // Three facts in distinct directions (unit basis vectors) — the
        // production shape: unit-normalized, non-collinear embeddings.
        // Collinear constant vectors would all tie at cosine 1.0 and the
        // ordering assertion would be meaningless.
        let mut a = make_fact("a", MemoryType::Fact);
        a.vector = Some(unit_vec_at(0));
        let mut b = make_fact("b", MemoryType::Fact);
        b.vector = Some(unit_vec_at(1));
        let mut c = make_fact("c", MemoryType::Fact);
        c.vector = Some(unit_vec_at(2));
        store
            .insert(&[a.clone(), b.clone(), c.clone()])
            .await
            .unwrap();

        // Query pointing along `a`'s direction → cosine 1.0 with `a`,
        // 0.0 with `b`/`c` → `a` ranks first.
        let query = unit_vec_at(0);
        let results = store.search(&query, &Filters::default(), 3).await.unwrap();

        assert_eq!(results.len(), 3);
        assert_eq!(results[0].content, "a");
    }

    #[tokio::test]
    async fn search_respects_limit() {
        let (store, _dir) = fresh_store().await;
        // Distinct unit directions — non-zero so cosine is defined for
        // every row (a zero vector has no direction and would be dropped
        // under the Cosine metric).
        let facts: Vec<Memory> = (0..10)
            .map(|i| {
                let mut f = make_fact(&format!("f{i}"), MemoryType::Fact);
                f.vector = Some(unit_vec_at(i));
                f
            })
            .collect();
        store.insert(&facts).await.unwrap();

        let query = unit_vec_at(0);
        let results = store.search(&query, &Filters::default(), 3).await.unwrap();
        assert_eq!(results.len(), 3);
    }

    #[tokio::test]
    async fn search_with_app_filter() {
        let (store, _dir) = fresh_store().await;
        let home = crate::memory::scope::home();
        let mut in_ctx = with_vector(make_fact("in-ctx", MemoryType::Fact), 0.3);
        in_ctx.scope = Some(
            home.join(".linggen/skills/dj")
                .to_string_lossy()
                .to_string(),
        );
        let mut other = with_vector(make_fact("other", MemoryType::Fact), 0.3);
        other.scope = Some("/w/linggen".into());
        store.insert(&[in_ctx, other]).await.unwrap();

        let query = vec![0.3; VECTOR_DIM as usize];
        let results = store
            .search(
                &query,
                &Filters {
                    apps: vec!["dj".into()],
                    ..Default::default()
                },
                10,
            )
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].content, "in-ctx");
    }

    #[tokio::test]
    async fn search_rejects_wrong_dim() {
        let (store, _dir) = fresh_store().await;
        let err = store
            .search(&[0.0; 100], &Filters::default(), 1)
            .await
            .unwrap_err();
        assert!(err.to_string().contains(&format!("dim is {VECTOR_DIM}")));
    }

    /// Every write primitive names its ids in the change log: inserts and
    /// in-place writes as upserts, deletes (even by filter) as deletes.
    #[tokio::test]
    async fn writes_and_deletes_land_in_the_change_log() {
        use crate::memory::changes::{ChangeLog, Op};
        let (store, dir) = fresh_store().await;
        let log = Arc::new(ChangeLog::open(dir.path().join("c.jsonl")).unwrap());
        store.attach_changes(Arc::clone(&log));

        let f = make_fact("x", MemoryType::Fact);
        let id = f.id.clone();
        store.insert(&[f.clone()]).await.unwrap();
        store.put_synced(&f).await.unwrap();
        let g = make_fact("y", MemoryType::Fact);
        let gid = g.id.clone();
        store.insert(&[g]).await.unwrap();
        assert!(store.delete(&id).await.unwrap());

        let (page, next, _) = log.since(0, 100);
        assert_eq!(next, log.head());
        let op_of = |i: &str| page.iter().find(|e| e.id == i).map(|e| e.op);
        assert_eq!(op_of(&id), Some(Op::Delete));
        assert_eq!(op_of(&gid), Some(Op::Upsert));
        assert_eq!(store.ids_where(None).await.unwrap(), vec![gid]);
    }

    // ── update + delete + forget tests ─────────────────────────────────────

    #[tokio::test]
    async fn delete_removes_row() {
        let (store, _dir) = fresh_store().await;
        let f = make_fact("x", MemoryType::Fact);
        let id = f.id.clone();
        store.insert(&[f]).await.unwrap();
        assert_eq!(store.count().await.unwrap(), 1);

        assert!(store.delete(&id).await.unwrap());
        assert_eq!(store.count().await.unwrap(), 0);

        // Second delete is a no-op but not an error.
        assert!(!store.delete(&id).await.unwrap());
    }

    #[tokio::test]
    async fn expire_archives_instead_of_deleting() {
        let (store, _dir) = fresh_store().await;
        let loser = make_fact("old claim, superseded", MemoryType::Built);
        let survivor = make_fact("current truth", MemoryType::Built);
        let (loser_id, survivor_id) = (loser.id.clone(), survivor.id.clone());
        store.insert(&[loser, survivor]).await.unwrap();

        assert!(store.expire(&loser_id, &survivor_id).await.unwrap());

        // Default reads see live memory only.
        let live = store
            .list(&Filters::default(), SortOrder::Newest, 100, 0)
            .await
            .unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, survivor_id);
        assert_eq!(store.count_filtered(&Filters::default()).await.unwrap(), 1);
        assert_eq!(
            store
                .count_expired(&AccountScope::Home(None))
                .await
                .unwrap(),
            1
        );

        // Direct get still returns the archived row, fields stamped,
        // original activity clock untouched.
        let archived = store.get(&loser_id).await.unwrap().unwrap();
        assert!(archived.expired_at.is_some());
        assert_eq!(
            archived.superseded_by.as_deref(),
            Some(survivor_id.as_str())
        );
        assert!(archived.updated_at.is_none());

        // The unpack query finds exactly the survivor's members.
        let members = store
            .list(
                &Filters {
                    superseded_by: Some(survivor_id.clone()),
                    ..Filters::default()
                },
                SortOrder::Newest,
                100,
                0,
            )
            .await
            .unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].id, loser_id);

        // include_expired widens a plain list back to both rows.
        let all = store
            .list(
                &Filters {
                    include_expired: true,
                    ..Filters::default()
                },
                SortOrder::Newest,
                100,
                0,
            )
            .await
            .unwrap();
        assert_eq!(all.len(), 2);

        // Expiring a missing id reports false.
        assert!(!store.expire("nope-nope-1", &survivor_id).await.unwrap());
    }

    #[tokio::test]
    async fn update_applies_patch() {
        let (store, _dir) = fresh_store().await;
        let f = make_fact("original", MemoryType::Fact);
        let id = f.id.clone();
        store.insert(&[f]).await.unwrap();

        let patch = MemoryPatch {
            content: Some("edited".into()),
            summary: Some(Some("what it is for".into())),
            ..Default::default()
        };

        let updated = store.update(&id, &patch).await.unwrap().unwrap();
        assert_eq!(updated.content, "edited");
        assert_eq!(updated.summary.as_deref(), Some("what it is for"));

        // Persisted.
        let got = store.get(&id).await.unwrap().unwrap();
        assert_eq!(got, updated);
        assert_eq!(store.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn update_can_clear_optional_field() {
        let (store, _dir) = fresh_store().await;
        let mut f = make_fact("x", MemoryType::Tried);
        f.summary = Some("a rule".into());
        let id = f.id.clone();
        store.insert(&[f]).await.unwrap();

        // Some(None) clears to null.
        let patch = MemoryPatch {
            summary: Some(None),
            ..Default::default()
        };
        let updated = store.update(&id, &patch).await.unwrap().unwrap();
        assert_eq!(updated.summary, None);
    }

    #[tokio::test]
    async fn update_missing_id_returns_none() {
        let (store, _dir) = fresh_store().await;
        let result = store
            .update(&crate::memory::types::short_id(), &MemoryPatch::default())
            .await
            .unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn update_stamps_updated_at() {
        let (store, _dir) = fresh_store().await;
        let f = make_fact("before", MemoryType::Fact);
        let id = f.id.clone();
        let created_at = f.created_at;
        assert!(f.updated_at.is_none());
        store.insert(&[f]).await.unwrap();

        let patch = MemoryPatch {
            content: Some("after".into()),
            ..Default::default()
        };
        let updated = store.update(&id, &patch).await.unwrap().unwrap();
        let stamped = updated.updated_at.expect("update must stamp updated_at");
        assert!(stamped >= created_at);

        // Persisted through the store roundtrip, not just the return value.
        let got = store.get(&id).await.unwrap().unwrap();
        assert_eq!(got.updated_at, Some(stamped));
    }

    #[tokio::test]
    async fn forget_bulk_deletes_matching() {
        let (store, _dir) = fresh_store().await;
        let s1 = make_fact("s1", MemoryType::Fact);
        let s2 = make_fact("s2", MemoryType::Fact);
        let ling = make_fact("l1", MemoryType::Learned);
        store.insert(&[s1, s2, ling]).await.unwrap();

        let removed = store
            .forget(&Filters {
                types: vec![MemoryType::Fact],
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(removed, 2);
        assert_eq!(store.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn forget_refuses_empty_filter() {
        let (store, _dir) = fresh_store().await;
        store
            .insert(&[make_fact("x", MemoryType::Fact)])
            .await
            .unwrap();

        let err = store.forget(&Filters::default()).await.unwrap_err();
        assert!(err.to_string().contains("empty filter"));
        assert_eq!(store.count().await.unwrap(), 1);
    }

    // ── v1 layout (contexts/tags) awaiting the gated drop ─────────────────

    /// Build a v1 store on disk: `contexts`/`tags`, the scope column under
    /// its v1 name `cwd`, and — `with_hook` — the additive scope pair as
    /// `hook` + `indexed` (the live store between bfea7a6 and its v2 step);
    /// without it, no scope pair at all (an older v1 store). One row, tagged
    /// `dj`, filed under `/w/dj`, with a summary when the layout can hold one.
    async fn v1_store(dir: &Path, with_hook: bool) -> Memory {
        use arrow_schema::{DataType, Field, Schema};
        let lancedb_dir = dir.join("memory").join("memory.lancedb");
        std::fs::create_dir_all(&lancedb_dir).unwrap();
        crate::memory::schema_version::write_version(dir, 1).unwrap();
        let mut row = make_fact("dj likes city pop", MemoryType::Preference);
        row.vector = Some(unit_vec_at(1));
        row.scope = Some("/w/dj".into());
        if with_hook {
            row.summary = Some("city pop".into());
        }
        let batch = memories_to_record_batch(std::slice::from_ref(&row)).unwrap();
        let utf8_item = Arc::new(Field::new("item", DataType::Utf8, true));
        let mut fields: Vec<Field> = batch
            .schema()
            .fields()
            .iter()
            .filter(|f| with_hook || !matches!(f.name().as_str(), "summary" | "indexed"))
            .map(|f| match f.name().as_str() {
                "scope" => Field::new("cwd", DataType::Utf8, true),
                "summary" => Field::new("hook", DataType::Utf8, true),
                _ => f.as_ref().clone(),
            })
            .collect();
        fields.insert(
            3,
            Field::new("contexts", DataType::List(utf8_item.clone()), false),
        );
        fields.insert(4, Field::new("tags", DataType::List(utf8_item), false));
        let v1 = Schema::new(fields);
        let mut shaped = crate::memory::schema::conform_to(batch, &v1).unwrap();
        // Tag the row `dj` in the legacy column.
        let mut b =
            arrow_array::builder::ListBuilder::new(arrow_array::builder::StringBuilder::new());
        b.values().append_value("dj");
        b.append(true);
        let ctx_idx = v1.index_of("contexts").unwrap();
        let mut cols: Vec<Arc<dyn arrow_array::Array>> = shaped.columns().to_vec();
        cols[ctx_idx] = Arc::new(b.finish());
        shaped = RecordBatch::try_new(Arc::new(v1.clone()), cols).unwrap();
        let conn = connect(lancedb_dir.to_str().unwrap())
            .execute()
            .await
            .unwrap();
        for name in [SEMANTIC_TABLE_NAME, EPISODIC_TABLE_NAME] {
            let reader: Box<dyn RecordBatchReader + Send> = Box::new(RecordBatchIterator::new(
                std::iter::once(Ok(shaped.clone())),
                Arc::new(v1.clone()),
            ));
            conn.create_table(name, reader).execute().await.unwrap();
        }
        row
    }

    async fn column_names(store: &MemoryStore) -> Vec<String> {
        store
            .table
            .schema()
            .await
            .unwrap()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    }

    async fn contexts_of(store: &MemoryStore, row: &Memory) -> Option<Vec<String>> {
        store
            .legacy_lists_of(std::slice::from_ref(row))
            .await
            .unwrap()
            .get("contexts")
            .and_then(|m| m.get(&row.id))
            .cloned()
    }

    /// Both v1 shapes work until `apply-schema`, then reach the v2 layout
    /// with every value carried.
    async fn v1_to_v2(with_hook: bool) {
        let dir = TempDir::new().unwrap();
        let tagged = v1_store(dir.path(), with_hook).await;
        let store = MemoryStore::open_semantic(dir.path()).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir.path()).await.unwrap();
        assert!(store.is_legacy() && store.is_v1_layout());
        let cols = column_names(&store).await;
        // The open adds what is missing under the right name — never a
        // second summary column beside `hook`.
        assert!(cols.contains(&"cwd".to_string()) && !cols.contains(&"scope".to_string()));
        if with_hook {
            assert!(cols.contains(&"hook".to_string()));
            assert!(!cols.contains(&"summary".to_string()), "{cols:?}");
        } else {
            assert!(cols.contains(&"summary".to_string()));
        }
        // The sidecar stays v1: an older binary still opens this store.
        assert_eq!(
            crate::memory::schema_version::read_version(dir.path()),
            Some(1)
        );
        // Reads decode the v1 names.
        let got = store.get(&tagged.id).await.unwrap().unwrap();
        assert_eq!(got.scope.as_deref(), Some("/w/dj"));
        assert_eq!(got.summary, tagged.summary);
        assert_eq!(contexts_of(&store, &tagged).await, Some(vec!["dj".into()]));
        // Scope SQL speaks the table's own column name.
        let under = Filters {
            scope_in: vec!["/w/dj".into()],
            ..Default::default()
        };
        assert_eq!(
            store
                .list(&under, SortOrder::Newest, 10, 0)
                .await
                .unwrap()
                .len(),
            1
        );
        // The app scope still answers through the old namespace.
        let apps = Filters {
            apps: vec!["dj".into()],
            ..Default::default()
        };
        assert_eq!(
            store
                .list(&apps, SortOrder::Newest, 10, 0)
                .await
                .unwrap()
                .len(),
            1
        );
        // Writes fit the v1 layout: plain insert and the id-keyed upsert.
        let mut fresh = make_fact("new row", MemoryType::Fact);
        fresh.summary = Some("a summary".into());
        fresh.scope = Some("/w/new".into());
        store.insert(std::slice::from_ref(&fresh)).await.unwrap();
        let patch = MemoryPatch {
            summary: Some(Some("edited summary".into())),
            ..Default::default()
        };
        let got = store.update(&fresh.id, &patch).await.unwrap().unwrap();
        assert_eq!(got.summary.as_deref(), Some("edited summary"));
        assert_eq!(got.scope.as_deref(), Some("/w/new"));
        // A tag survives an update of its row.
        store
            .update_quiet(
                &tagged.id,
                &MemoryPatch {
                    status: Some(Status::Close),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            contexts_of(&store, &tagged).await,
            Some(vec!["dj".into()]),
            "an update keeps the row's old namespace"
        );

        // The gated step, on both tables (what `/api/schema/apply` runs).
        store.apply_v2_layout().await.unwrap();
        episodic.apply_v2_layout().await.unwrap();
        assert!(!store.is_legacy() && !store.is_v1_layout());
        crate::memory::schema_version::stamp_layout(dir.path(), crate::memory::schema_version::STORE_SCHEMA_VERSION).unwrap();
        drop(store);
        drop(episodic);

        let reopened = MemoryStore::open_semantic(dir.path()).await.unwrap();
        assert!(!reopened.is_v1_layout());
        assert_eq!(
            crate::memory::schema_version::read_version(dir.path()),
            Some(crate::memory::schema_version::STORE_SCHEMA_VERSION)
        );
        let cols = column_names(&reopened).await;
        for gone in ["contexts", "tags", "cwd", "hook"] {
            assert!(!cols.contains(&gone.to_string()), "{gone} in {cols:?}");
        }
        for kept in ["scope", "summary"] {
            assert!(cols.contains(&kept.to_string()), "{kept} missing: {cols:?}");
        }
        assert_eq!(reopened.count().await.unwrap(), 2);
        // Values carried across the renames.
        let got = reopened.get(&tagged.id).await.unwrap().unwrap();
        assert_eq!(got.scope.as_deref(), Some("/w/dj"));
        assert_eq!(got.summary, tagged.summary);
        let got = reopened.get(&fresh.id).await.unwrap().unwrap();
        assert_eq!(got.scope.as_deref(), Some("/w/new"));
        assert_eq!(got.summary.as_deref(), Some("edited summary"));
        assert_eq!(
            reopened
                .list(&under, SortOrder::Newest, 10, 0)
                .await
                .unwrap()
                .len(),
            1
        );
        // The step is idempotent.
        reopened.apply_v2_layout().await.unwrap();
        assert_eq!(reopened.count().await.unwrap(), 2);
        let ep = MemoryStore::open_episodic(dir.path()).await.unwrap();
        assert!(!ep.is_v1_layout());
        assert_eq!(
            ep.get(&tagged.id).await.unwrap().unwrap().scope.as_deref(),
            Some("/w/dj")
        );
    }

    #[tokio::test]
    async fn a_v1_store_with_hook_reaches_v2() {
        v1_to_v2(true).await;
    }

    #[tokio::test]
    async fn a_v1_store_without_hook_reaches_v2() {
        v1_to_v2(false).await;
    }

    /// Every column added after the first schema, in the order
    /// `ensure_late_schema_additions` adds them.
    const LATE_COLUMNS: [&str; 11] = [
        "host",
        "expired_at",
        "superseded_by",
        "account_id",
        "account_name",
        "summary",
        "recalled",
        "status",
        "links",
        "writer_host",
        "writer_session",
    ];

    /// A table from before every late column (the first schema, v2 names):
    /// opening it adds them all through lancedb's `add_columns`, the old
    /// rows read back as they were written, and the table takes writes that
    /// fill the new columns — on both tables, and again after a reopen.
    #[tokio::test]
    async fn an_early_table_gains_every_late_column_and_keeps_its_rows() {
        let dir = TempDir::new().unwrap();
        let lancedb_dir = dir.path().join("memory").join("memory.lancedb");
        std::fs::create_dir_all(&lancedb_dir).unwrap();
        crate::memory::schema_version::write_version(
            dir.path(),
            crate::memory::schema_version::STORE_SCHEMA_VERSION,
        )
        .unwrap();
        let old: Vec<Memory> = (0..3)
            .map(|i| {
                let mut m = make_fact(&format!("early row {i}"), MemoryType::Decision);
                m.vector = Some(unit_vec_at(i));
                m.scope = Some(format!("/w/{i}"));
                m.source_session = Some("s-early".into());
                m.occurred_at = Some(m.created_at - chrono::Duration::days(i as i64));
                m
            })
            .collect();
        let full = memories_to_record_batch(&old).unwrap();
        let keep: Vec<usize> = full
            .schema()
            .fields()
            .iter()
            .enumerate()
            .filter(|(_, f)| !LATE_COLUMNS.contains(&f.name().as_str()))
            .map(|(i, _)| i)
            .collect();
        let early = full.project(&keep).unwrap();
        let conn = connect(lancedb_dir.to_str().unwrap())
            .execute()
            .await
            .unwrap();
        for name in [SEMANTIC_TABLE_NAME, EPISODIC_TABLE_NAME] {
            let reader: Box<dyn RecordBatchReader + Send> = Box::new(RecordBatchIterator::new(
                std::iter::once(Ok(early.clone())),
                early.schema(),
            ));
            conn.create_table(name, reader).execute().await.unwrap();
            let t = conn.open_table(name).execute().await.unwrap();
            let before: Vec<String> = t
                .schema()
                .await
                .unwrap()
                .fields()
                .iter()
                .map(|f| f.name().clone())
                .collect();
            for late in LATE_COLUMNS {
                assert!(!before.contains(&late.to_string()), "{late} in {before:?}");
            }
        }
        drop(conn);

        let semantic = MemoryStore::open_semantic(dir.path()).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir.path()).await.unwrap();
        for store in [&semantic, &episodic] {
            let cols = column_names(store).await;
            for late in LATE_COLUMNS {
                assert!(cols.contains(&late.to_string()), "{late} missing: {cols:?}");
            }
            assert_eq!(store.count().await.unwrap(), old.len());
            for row in &old {
                let got = store.get(&row.id).await.unwrap().expect("old row");
                assert_eq!(&got, row, "an old row reads back as written");
            }
            // With no status at all they are `new`: every scan reads them.
            let scanned = crate::ops::memory::settle::scanned(AccountScope::Any);
            assert_eq!(store.count_filtered(&scanned).await.unwrap(), old.len());
        }

        // The new columns take values, and keep them across a reopen.
        let mut fresh = make_fact("late row", MemoryType::Fact);
        fresh.vector = Some(unit_vec_at(9));
        fresh.host = Some("host-a".into());
        fresh.expired_at = Some(fresh.created_at);
        fresh.superseded_by = Some(old[0].id.clone());
        fresh.account_id = Some("acct-1".into());
        fresh.account_name = Some("Alex".into());
        fresh.summary = Some("a summary".into());
        semantic.insert(std::slice::from_ref(&fresh)).await.unwrap();
        drop(semantic);
        drop(episodic);
        let reopened = MemoryStore::open_semantic(dir.path()).await.unwrap();
        assert_eq!(reopened.count().await.unwrap(), old.len() + 1);
        assert_eq!(reopened.get(&fresh.id).await.unwrap().unwrap(), fresh);
        for row in &old {
            assert_eq!(&reopened.get(&row.id).await.unwrap().unwrap(), row);
        }
    }

    /// A build older than this one, opening a store a later build has added
    /// a column to: its rows read, list and take inserts and updates; the
    /// column it does not know stays null for what it writes (the field is
    /// lost on that row, never the row).
    #[tokio::test]
    async fn a_column_from_a_later_build_does_not_stop_reads_or_writes() {
        use arrow_schema::{DataType, Field, Schema as ArrowSchema};
        let (store, _dir) = fresh_store().await;
        let before = with_vector(make_fact("before the column", MemoryType::Fact), 1.0);
        store.insert(std::slice::from_ref(&before)).await.unwrap();
        let ahead = Arc::new(ArrowSchema::new(vec![Field::new(
            "from_a_later_build",
            DataType::Utf8,
            true,
        )]));
        store
            .table
            .add_columns()
            .transform(NewColumnTransform::AllNulls(ahead))
            .execute()
            .await
            .unwrap();
        assert!(column_names(&store)
            .await
            .contains(&"from_a_later_build".to_string()));

        let got = store
            .get(&before.id)
            .await
            .unwrap()
            .expect("row still reads");
        assert_eq!(got, before);
        let after = with_vector(make_fact("after the column", MemoryType::Fact), 2.0);
        store.insert(std::slice::from_ref(&after)).await.unwrap();
        let patch = MemoryPatch {
            content: Some("edited".into()),
            ..Default::default()
        };
        store
            .update(&before.id, &patch)
            .await
            .unwrap()
            .expect("updates");
        assert_eq!(store.count().await.unwrap(), 2);
        assert_eq!(store.get(&after.id).await.unwrap().unwrap(), after);
    }

    // ── The index, and a store an older build wrote ────────────────────────

    /// What a v2 build left: rows with a summary that are not in the index,
    /// rows in it without one, and both at once. The step to v3 makes the
    /// summary say what the flag said, by statements on the one column
    /// (each row's status and age untouched); done again it finds nothing.
    #[tokio::test]
    async fn a_v2_tables_summaries_are_settled_by_their_flag() {
        let (store, _dir) = fresh_store().await;
        let mut rows = Vec::new();
        for (content, summary, flag) in [
            ("a note", Some("what it is for"), false),
            ("a rule\nin two lines", None, true),
            ("a named rule", Some("the rule"), true),
            ("plain", None, false),
        ] {
            let mut row = make_fact(content, MemoryType::Fact);
            row.vector = Some(unit_vec_at(rows.len()));
            row.status = Status::Todo;
            store.insert(std::slice::from_ref(&row)).await.unwrap();
            store.as_an_older_build(&row.id, summary, flag).await;
            rows.push(row);
        }
        assert_eq!(store.settle_summaries_by_flag().await.unwrap(), (1, 1));
        let mut lines = Vec::new();
        for row in &rows {
            let now = store.get(&row.id).await.unwrap().unwrap();
            assert_eq!((&now.vector, now.updated_at, now.status), (&row.vector, None, Status::Todo), "no edit");
            lines.push(now.summary);
        }
        assert_eq!(lines, [None, Some("a rule in two lines".to_string()), Some("the rule".to_string()), None]);
        let version = store.table.version().await.unwrap();
        assert_eq!(store.settle_summaries_by_flag().await.unwrap(), (0, 0));
        assert_eq!(store.table.version().await.unwrap(), version, "done: nothing is written");
        store.drop_v2_columns().await.unwrap();
        assert!(!store.has_v2_columns().await.unwrap());
        assert_eq!(store.settle_summaries_by_flag().await.unwrap(), (0, 0));
    }

    /// The same on a table that still calls the summary `hook`.
    #[tokio::test]
    async fn a_v1_tables_summaries_are_settled_under_their_old_name() {
        let dir = TempDir::new().unwrap();
        let kept = v1_store(dir.path(), true).await;
        let store = MemoryStore::open_semantic(dir.path()).await.unwrap();
        store.as_an_older_build(&kept.id, kept.summary.as_deref(), true).await;
        let note = make_fact("a note", MemoryType::Fact);
        store.insert(std::slice::from_ref(&note)).await.unwrap();
        store.as_an_older_build(&note.id, Some("a note's line"), false).await;
        assert_eq!(store.settle_summaries_by_flag().await.unwrap(), (1, 0));
        assert_eq!(store.get(&note.id).await.unwrap().unwrap().summary, None);
        assert_eq!(store.get(&kept.id).await.unwrap().unwrap().summary, kept.summary);
    }

    /// A count is added in one version of the table, to the rows it holds,
    /// and is no edit.
    #[tokio::test]
    async fn recalls_are_added_in_one_version_and_keep_the_rows_age() {
        let (store, _dir) = fresh_store().await;
        let (a, b) = (make_fact("a", MemoryType::Fact), make_fact("b", MemoryType::Fact));
        store.insert(&[a.clone(), b.clone()]).await.unwrap();
        let version = store.table.version().await.unwrap();
        let counts = HashMap::from([(a.id.clone(), 2), (b.id.clone(), 1), ("elsewhere".to_string(), 5)]);
        store.add_recalled(&counts).await.unwrap();
        assert_eq!(store.table.version().await.unwrap(), version + 1);
        let got = store.get(&a.id).await.unwrap().unwrap();
        assert_eq!((got.recalled, got.updated_at), (2, None));
        assert_eq!(store.get(&b.id).await.unwrap().unwrap().recalled, 1);
        assert_eq!(store.count().await.unwrap(), 2);
        let renewed = store.renew(&a.id, Utc::now()).await.unwrap().unwrap();
        assert_eq!(renewed.recalled, 0);
        assert!(renewed.updated_at.is_some());
    }

    // ── core_facts tests ───────────────────────────────────────────────────

    #[tokio::test]
    async fn core_facts_returns_only_core_tier() {
        let (store, _dir) = fresh_store().await;

        let mut core1 = make_fact("identity bit", MemoryType::Fact);
        core1.tier = Tier::Core;
        let mut core2 = make_fact("preference bit", MemoryType::Preference);
        core2.tier = Tier::Core;
        let semantic = make_fact("retrieval pool bit", MemoryType::Learned); // default Semantic

        store.insert(&[core1, core2, semantic]).await.unwrap();

        let core = store.core_facts(AccountScope::Home(None)).await.unwrap();
        assert_eq!(core.len(), 2);
        assert!(core.iter().all(|f| f.tier == Tier::Core));
    }

    // ── insert_with_dedup tests ────────────────────────────────────────────

    /// Unit vector with a single 1.0 at `idx`; cosine similarity with its
    /// twin is 1.0, with a disjoint-index vector is 0.0. Sidesteps flaky
    /// float comparisons against the real embedding distribution.
    fn unit_vec_at(idx: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; VECTOR_DIM as usize];
        v[idx] = 1.0;
        v
    }

    #[tokio::test]
    async fn dedup_adds_when_store_is_empty() {
        let (store, _dir) = fresh_store().await;
        let f = with_vector(make_fact("first", MemoryType::Fact), 1.0);
        let outcome = store
            .insert_with_dedup(f.clone(), &AccountScope::Home(None))
            .await
            .unwrap();
        match outcome {
            InsertOutcome::Added(got) => assert_eq!(got.id, f.id),
            InsertOutcome::Merged { .. } => panic!("empty store should never merge"),
        }
        assert_eq!(store.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn dedup_merges_exact_content_and_keeps_existing_id() {
        let (store, _dir) = fresh_store().await;

        let mut existing = make_fact("original phrasing", MemoryType::Fact);
        existing.vector = Some(unit_vec_at(0));
        existing.scope = Some("/w/linggen".into());
        let existing_id = existing.id.clone();
        store.insert(&[existing.clone()]).await.unwrap();

        // Candidate: byte-identical content (same type), a summary.
        let mut candidate = make_fact("original phrasing", MemoryType::Fact);
        candidate.vector = Some(unit_vec_at(0));
        candidate.scope = Some("/w/other".into());
        candidate.summary = Some("setup".into());

        let outcome = store
            .insert_with_dedup(candidate, &AccountScope::Home(None))
            .await
            .unwrap();
        let (merged, similarity, previous_id) = match outcome {
            InsertOutcome::Merged {
                fact,
                similarity,
                previous_id,
            } => (fact, similarity, previous_id),
            InsertOutcome::Added(_) => panic!("exact-content match should merge"),
        };

        assert_eq!(previous_id, existing_id);
        assert_eq!(merged.id, existing_id);
        assert_eq!(
            similarity, 1.0,
            "exact-content match reports similarity 1.0"
        );
        assert_eq!(merged.content, "original phrasing");
        assert_eq!(merged.scope.as_deref(), Some("/w/linggen"), "scope stays");
        assert_eq!(
            merged.summary.as_deref(),
            Some("setup"),
            "an empty summary fills"
        );
        assert_eq!(store.count().await.unwrap(), 1);
    }

    /// A dedup merge must not move a row between projects: `scope` records
    /// where the memory originated, and a re-say from another repo taking
    /// it over would hide the row from the project that wrote it. Empty
    /// stays fillable — a scoped re-say upgrades an unscoped row.
    #[test]
    fn merge_keeps_the_existing_scope_and_fills_an_empty_one() {
        let mut existing = make_fact("same words", MemoryType::Fact);
        existing.scope = Some("/home/u/first-repo".into());
        let mut candidate = make_fact("same words", MemoryType::Fact);
        candidate.scope = Some("/home/u/other-repo".into());
        let merged = merge_fact(&existing, &candidate);
        assert_eq!(merged.scope.as_deref(), Some("/home/u/first-repo"));

        let mut unscoped = make_fact("same words", MemoryType::Fact);
        unscoped.scope = None;
        let merged = merge_fact(&unscoped, &candidate);
        assert_eq!(merged.scope.as_deref(), Some("/home/u/other-repo"));
    }

    #[tokio::test]
    async fn dedup_does_not_merge_contradiction_despite_high_cosine() {
        let (store, _dir) = fresh_store().await;

        let mut existing = make_fact("the cat is male", MemoryType::Fact);
        existing.vector = Some(unit_vec_at(0));
        store.insert(&[existing]).await.unwrap();

        // Same vector index (cosine 1.0) but CONTRADICTORY content. The old
        // cosine gate would have silently merged these and corrupted the
        // fact. Exact-content dedup must keep both rows.
        let mut candidate = make_fact("the cat is female", MemoryType::Fact);
        candidate.vector = Some(unit_vec_at(0));

        let outcome = store
            .insert_with_dedup(candidate.clone(), &AccountScope::Home(None))
            .await
            .unwrap();
        match outcome {
            InsertOutcome::Added(got) => assert_eq!(got.id, candidate.id),
            InsertOutcome::Merged { .. } => {
                panic!("a contradiction must NOT merge, regardless of cosine")
            }
        }
        assert_eq!(store.count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn dedup_does_not_merge_across_types() {
        let (store, _dir) = fresh_store().await;

        let mut existing = make_fact("shared meaning", MemoryType::Fact);
        existing.vector = Some(unit_vec_at(0));
        store.insert(&[existing]).await.unwrap();

        // Same content, different type — must insert, not merge
        // (dedup is type-scoped).
        let mut candidate = make_fact("shared meaning", MemoryType::Preference);
        candidate.vector = Some(unit_vec_at(0));

        let outcome = store
            .insert_with_dedup(candidate, &AccountScope::Home(None))
            .await
            .unwrap();
        assert!(matches!(outcome, InsertOutcome::Added(_)));
        assert_eq!(store.count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn dedup_without_vector_merges_into_existing_row() {
        let (store, _dir) = fresh_store().await;

        let mut existing = make_fact("anything", MemoryType::Fact);
        existing.vector = Some(unit_vec_at(0));
        let existing_id = existing.id.clone();
        store.insert(&[existing]).await.unwrap();

        // A no-vector candidate dedups like any other (the exact-content
        // lookup is pure SQL) — and the merge keeps the existing row's
        // vector, since equal-length content never replaces it.
        let candidate = make_fact("anything", MemoryType::Fact);
        let outcome = store
            .insert_with_dedup(candidate, &AccountScope::Home(None))
            .await
            .unwrap();
        let InsertOutcome::Merged { fact, .. } = outcome else {
            panic!("expected Merged, got {outcome:?}");
        };
        assert_eq!(fact.id, existing_id);
        assert!(fact.vector.is_some());
        assert_eq!(store.count().await.unwrap(), 1);
    }

    /// The 2026-10-05 loss: a replacement whose content equals the row it
    /// replaces must not merge into that row (the same call then archives
    /// it). It lands as its own row.
    #[tokio::test]
    async fn dedup_never_merges_into_an_excepted_row() {
        let (store, _dir) = fresh_store().await;
        let mut loser = make_fact("same words", MemoryType::Fact);
        loser.vector = Some(unit_vec_at(0));
        let loser_id = loser.id.clone();
        store.insert(&[loser]).await.unwrap();

        let mut candidate = make_fact("same words", MemoryType::Fact);
        candidate.vector = Some(unit_vec_at(0));
        let outcome = store
            .insert_with_dedup_except(
                candidate.clone(),
                &[loser_id.clone()],
                &AccountScope::Home(None),
            )
            .await
            .unwrap();
        let InsertOutcome::Added(got) = outcome else {
            panic!("expected Added, got {outcome:?}");
        };
        assert_eq!(got.id, candidate.id);
        assert_ne!(got.id, loser_id);
        assert_eq!(store.count().await.unwrap(), 2);
    }

    /// A write is merged only into a row of the writer's own account: one
    /// account's words never land in another's row, the home account's
    /// write meets the unstamped rows and its own, and another account's
    /// write never meets the unstamped rows.
    #[tokio::test]
    async fn dedup_stays_inside_the_writers_account() {
        let (store, _dir) = fresh_store().await;
        let mut alex = make_fact("same words", MemoryType::Fact);
        alex.account_id = Some("u-alex".into());
        let alex_id = alex.id.clone();
        store.insert(&[alex]).await.unwrap();

        let mut other = make_fact("same words", MemoryType::Fact);
        other.account_id = Some("u-other".into());
        let outcome = store
            .insert_with_dedup(other.clone(), &AccountScope::Id("u-other".into()))
            .await
            .unwrap();
        assert!(matches!(&outcome, InsertOutcome::Added(f) if f.id == other.id));

        let mut again = make_fact("same words", MemoryType::Fact);
        again.account_id = Some("u-alex".into());
        let outcome = store
            .insert_with_dedup(again, &AccountScope::Id("u-alex".into()))
            .await
            .unwrap();
        assert!(
            matches!(&outcome, InsertOutcome::Merged { previous_id, .. } if *previous_id == alex_id)
        );

        // Home (u-home) meets neither u-alex's nor u-other's row.
        let mut home = make_fact("same words", MemoryType::Fact);
        home.account_id = Some("u-home".into());
        let home_scope = AccountScope::Home(Some("u-home".into()));
        let outcome = store
            .insert_with_dedup(home.clone(), &home_scope)
            .await
            .unwrap();
        assert!(matches!(&outcome, InsertOutcome::Added(f) if f.id == home.id));
        // An unstamped home row is met by home's stamped write…
        let old = make_fact("older words", MemoryType::Fact);
        let old_id = old.id.clone();
        store.insert(&[old]).await.unwrap();
        let mut restated = make_fact("older words", MemoryType::Fact);
        restated.account_id = Some("u-home".into());
        let outcome = store
            .insert_with_dedup(restated, &home_scope)
            .await
            .unwrap();
        assert!(
            matches!(&outcome, InsertOutcome::Merged { previous_id, .. } if *previous_id == old_id)
        );
        // …and never by another account's.
        let mut guest = make_fact("older words", MemoryType::Fact);
        guest.account_id = Some("u-other".into());
        let outcome = store
            .insert_with_dedup(guest, &AccountScope::Id("u-other".into()))
            .await
            .unwrap();
        assert!(matches!(outcome, InsertOutcome::Added(_)));
        assert_eq!(store.count().await.unwrap(), 5);
    }

    /// An archived row is history: a re-add of its words is a new live row,
    /// never a merge into the archive (which left the add invisible).
    #[tokio::test]
    async fn dedup_skips_archived_rows() {
        let (store, _dir) = fresh_store().await;
        let mut old = make_fact("archived words", MemoryType::Fact);
        old.vector = Some(unit_vec_at(0));
        let old_id = old.id.clone();
        store.insert(&[old]).await.unwrap();
        assert!(store.expire(&old_id, "someone").await.unwrap());

        let mut candidate = make_fact("archived words", MemoryType::Fact);
        candidate.vector = Some(unit_vec_at(0));
        let outcome = store
            .insert_with_dedup(candidate.clone(), &AccountScope::Home(None))
            .await
            .unwrap();
        assert!(matches!(outcome, InsertOutcome::Added(_)), "{outcome:?}");
        let live = store.get(&candidate.id).await.unwrap().unwrap();
        assert!(live.expired_at.is_none());
    }

    // ── physical maintenance ───────────────────────────────────────────────

    #[tokio::test]
    async fn table_name_reports_the_lancedb_table() {
        let dir = TempDir::new().unwrap();
        let semantic = MemoryStore::open_semantic(dir.path()).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir.path()).await.unwrap();
        assert_eq!(semantic.table_name(), "semantic");
        assert_eq!(episodic.table_name(), "episodic");
    }

    /// THE invariant of the physical lane: it may move bytes around on
    /// disk, but it may never change what the store says. If this test
    /// ever fails, maintenance has crossed into the semantic lane and is
    /// no longer safe to run unattended.
    #[tokio::test]
    async fn optimize_storage_preserves_every_row() {
        let (store, _dir) = fresh_store().await;

        // Write each row in its own call, which is exactly what produces
        // the one-fragment-per-row shape this pass exists to collapse.
        for i in 0..12 {
            store
                .insert(&[make_fact(&format!("row {i}"), MemoryType::Fact)])
                .await
                .unwrap();
        }
        // Delete one, so compaction has a tombstone to materialize.
        let doomed = store
            .list(&Filters::default(), SortOrder::Newest, 1, 0)
            .await
            .unwrap()[0]
            .id
            .clone();
        assert!(store.delete(&doomed).await.unwrap());

        let before = store
            .list(&Filters::default(), SortOrder::Newest, 100, 0)
            .await
            .unwrap();
        let before_count = store.count().await.unwrap();
        assert_eq!(before_count, 11);

        store
            .optimize_storage(chrono::Duration::days(2))
            .await
            .unwrap();

        // Same rows, same ids, same content — nothing invented, nothing lost.
        let after = store
            .list(&Filters::default(), SortOrder::Newest, 100, 0)
            .await
            .unwrap();
        assert_eq!(store.count().await.unwrap(), before_count);
        assert_eq!(after.len(), before.len());

        let mut before_rows: Vec<_> = before.iter().map(|m| (&m.id, &m.content)).collect();
        let mut after_rows: Vec<_> = after.iter().map(|m| (&m.id, &m.content)).collect();
        before_rows.sort();
        after_rows.sort();
        assert_eq!(before_rows, after_rows);

        // And the deleted row stays deleted — compaction must not
        // resurrect a tombstoned row when it rewrites the fragment.
        assert!(store.get(&doomed).await.unwrap().is_none());
    }

    /// Maintenance on an empty table is a no-op, not an error — a fresh
    /// install runs this loop too.
    #[tokio::test]
    async fn optimize_storage_is_safe_on_an_empty_table() {
        let (store, _dir) = fresh_store().await;
        store
            .optimize_storage(chrono::Duration::days(2))
            .await
            .unwrap();
        assert_eq!(store.count().await.unwrap(), 0);
    }

    /// Rows must still be findable by vector search afterwards — a
    /// compaction that rewrote fragments but broke retrieval would pass a
    /// naive count check and still have destroyed the store's purpose.
    #[tokio::test]
    async fn optimize_storage_keeps_rows_searchable() {
        let (store, _dir) = fresh_store().await;
        for i in 0..8 {
            let mut fact = make_fact(&format!("row {i}"), MemoryType::Fact);
            fact.vector = Some(unit_vec_at(i));
            store.insert(&[fact]).await.unwrap();
        }

        let probe = unit_vec_at(3);
        let before = store.search(&probe, &Filters::default(), 1).await.unwrap();

        store
            .optimize_storage(chrono::Duration::days(2))
            .await
            .unwrap();

        let after = store.search(&probe, &Filters::default(), 1).await.unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, before[0].id);
    }

    /// A new table's data files are Lance format 2.1 (`NEW_TABLE_FILE_FORMAT`),
    /// so a store made by this build opens in the release before it. The
    /// footer of a Lance file ends with major (u16), minor (u16), `LANC`.
    #[tokio::test]
    async fn a_new_table_is_written_in_file_format_2_1() {
        let (store, dir) = fresh_store().await;
        store
            .insert(&[make_fact("one row", MemoryType::Fact)])
            .await
            .unwrap();
        let data = dir.path().join("memory/memory.lancedb/semantic.lance/data");
        let file = std::fs::read_dir(&data)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|x| x == "lance"))
            .expect("a data file");
        let bytes = std::fs::read(file).unwrap();
        let tail = &bytes[bytes.len() - 8..];
        assert_eq!(tail, [2, 0, 1, 0, b'L', b'A', b'N', b'C']);
    }
}
