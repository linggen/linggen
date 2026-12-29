//! Core types for the memory store.
//!
//! `Memory` is the in-memory representation of a row in a LanceDB memory table.
//! The enums (`MemoryType`, `Origin`, …) are validated at the CLI
//! boundary and stored as plain Utf8 columns — Arrow does not have a true
//! enum type, so keeping validation in Rust gives us typo-safety without
//! migration cost.
//!
//! Each column is described in `doc/memory-spec.md` § Fields. Any field change
//! here must also update `schema.rs`, that table, and the store's format version.

use chrono::{DateTime, SubsecRound, Utc};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Base62 alphabet — digits, uppercase, lowercase. 62 symbols give ~5.95
/// bits/char → 10 chars ≈ 59.5 bits of entropy, plenty for collision-safe
/// memory ids at the scale this store holds.
const BASE62_ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Generate a fresh 10-character base62 id for a [`Memory`] row.
///
/// Replaced UUIDv4 (the v0.1 default) — base62 is shorter, easier to copy
/// from logs/UIs, and the schema column has always been Utf8 so any string
/// id is forward-compatible with rows already on disk.
pub fn short_id() -> String {
    let mut rng = rand::rng();
    (0..10)
        .map(|_| BASE62_ALPHABET[rng.random_range(0..BASE62_ALPHABET.len())] as char)
        .collect()
}

/// A single memory — one row in a LanceDB memory table.
///
/// Fields mapping to nullable columns are `Option<T>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Memory {
    pub id: String,
    pub content: String,

    /// Embedding of `content`. May briefly be `None` between insert and embed
    /// passes in batch pipelines; search filters ignore rows without a vector.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub vector: Option<Vec<f32>>,

    pub r#type: MemoryType,

    /// Storage tier. `core` facts are the small, durable identity/preference
    /// set surfaced eagerly; `semantic` facts are the broader RAG-retrieved
    /// pool. Older JSON without this field defaults to `semantic`.
    #[serde(default)]
    pub tier: Tier,

    /// The task state (`settle`). Ordinary rows omit this field.
    #[serde(default, skip_serializing_if = "Status::is_none")]
    pub status: Status,

    /// Who authored the fact — distinguishes user utterances from agent
    /// actions from inferred patterns. Serialized as `"from"` for natural
    /// JSON output; the Rust field is `origin` to avoid the keyword clash.
    #[serde(rename = "from")]
    pub origin: Origin,

    /// The row's **scope**: the directory it is about (the model picks one of
    /// the host's candidates; default = the session cwd). Null = about the
    /// person, visible everywhere. Core rows never carry one. Read as `cwd`
    /// too, the v1 name, so an older export still imports.
    #[serde(skip_serializing_if = "Option::is_none", default, alias = "cwd")]
    pub scope: Option<String>,

    /// One line (≤ 80 chars) saying what the row is for. A row that has one
    /// is in its directory's index: every session in that project (`scope`'s
    /// root or below) or below `scope` loads this line at start
    /// ([`super::index`]). See `doc/memory-spec.md` § Scope & index.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub summary: Option<String>,

    /// When the fact entered memory.
    pub created_at: DateTime<Utc>,

    /// When the fact's stored content was last mutated by an `update`.
    /// Null until the first edit; bumped to `now` on every `update`.
    /// Together with `created_at` it forms the decay/TTL clock:
    /// `COALESCE(updated_at, created_at)` — touching a fact resets its age.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub updated_at: Option<DateTime<Utc>>,

    /// When the described thing happened. Falls back to `created_at` in
    /// queries when absent. Differs from `created_at` when extraction runs
    /// later than the events it captures (e.g. nightly extraction of day's
    /// sessions).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub occurred_at: Option<DateTime<Utc>>,

    /// Session id the fact was extracted from. Nullable — manual adds have
    /// none. Serves as the escape hatch: if a fact is ambiguous later, the
    /// original session can be re-read.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source_session: Option<String>,

    /// Writing host — which tool runtime committed this row. Values:
    /// `linggen` (Linggen engine: live agent + encoder subagent + dream
    /// mission), `claude-code`, `codex`, etc. Distinct from `origin`
    /// (which says whether the *content* is the `user`'s or the
    /// `agent`'s); this says **which host wrote the row**. Nullable —
    /// rows written before the field was introduced read back as `None`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub host: Option<String>,

    /// The program of the row's last writer (the session's host:
    /// `claude-code`, `codex`, `linggen`). Written by the store alone, from
    /// the caller's host-filled identity, never from a model's words, and
    /// only by a write that has a session (`ops::memory::claim`); read
    /// through [`Memory::last_writer`], which falls back to `host` for a
    /// row written before the field.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub writer_host: Option<String>,

    /// The session of the row's last writer: who holds an `active` task.
    /// Same rules as `writer_host`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub writer_session: Option<String>,

    /// When this row left live memory — a `replace_ids` merge or a
    /// subject digest archived it. NULL = live. Expired rows are
    /// invisible to search / list / scans / counts by default (they are
    /// the archive, not the store), stay on disk for provenance, and
    /// name their successor in `superseded_by` — which is what makes a
    /// merge or digest reversible. Direct `get` by id still returns
    /// them; explicit `delete` still removes them for good.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub expired_at: Option<DateTime<Utc>>,

    /// Id of the row that replaced this one (the merge survivor or the
    /// digest). Set together with `expired_at`. On a live short-term note
    /// (no `expired_at`): the long-term fact the dream wrote it into
    /// (`ops::notes`); the note stays, under its fact. The unpack query —
    /// "show me what this digest condensed" — is a list filtered on
    /// this field with expired rows included.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub superseded_by: Option<String>,

    /// Whose memory this is. NULL = the store owner's — every row written
    /// from this machine, and every row from before the field existed.
    /// Set only on rows that arrive from another person's device: the
    /// engine stamps the paired phone's account (Mac-minted, never
    /// phone-asserted), or `device:<id>` while that phone is signed out.
    /// Recall, list, delete and the dream see one account at a time
    /// (`Filters::account`), so two phones on one Mac never share a person.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub account_id: Option<String>,

    /// Display name for `account_id` — a label, never a key.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub account_name: Option<String>,

    /// How often the row was handed to a model: by the automatic recall of a
    /// turn, or by an agent's own search (`ops::recalls`). What a short-term
    /// row's second period is given for ([`super::expiry`]), nothing else.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub recalled: u32,

    /// The row ids `content` names that exist, written by the store alone
    /// (`ops::memory::links`), never taken from a caller. `None` = not
    /// derived yet: the store's open derives it (`links::backfill`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub links: Option<Vec<String>>,

    /// Six to ten short words that are not in `content` but that a later
    /// question may use, in the person's languages and English. Written by
    /// the dream (`ops::cues`), for facts about the person.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub keywords: Vec<String>,

    /// What the fact could matter for some day: ids from the one list
    /// ([`super::uses`]). Written with `keywords`.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub uses: Vec<String>,

    /// Embedding of `keywords`, apart from the text's `vector`: a row ranks
    /// by its nearest (`memory::hybrid`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub keywords_vector: Option<Vec<f32>>,

    /// When the dream filled `keywords` and `uses` from the words the row has
    /// now. `None` = never, or the words changed since: the row waits for the
    /// dream, and what it was given before still serves.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cued_at: Option<DateTime<Utc>>,
}

impl Memory {
    /// Minimal constructor for a fresh fact. Generates a new id and stamps
    /// `created_at` to `now`, truncated to microsecond precision so the
    /// value round-trips through LanceDB (which stores `Timestamp(Microsecond)`).
    /// Without the truncation, Linux platforms where `Utc::now()` returns
    /// nanosecond precision would fail equality checks after store roundtrip.
    /// All optional fields default to `None` / empty.
    pub fn new(content: impl Into<String>, r#type: MemoryType, origin: Origin) -> Self {
        Self {
            id: short_id(),
            content: content.into(),
            vector: None,
            r#type,
            tier: Tier::default(),
            status: Status::default(),
            origin,
            scope: None,
            summary: None,
            created_at: Utc::now().trunc_subsecs(6),
            updated_at: None,
            occurred_at: None,
            source_session: None,
            host: None,
            writer_host: None,
            writer_session: None,
            expired_at: None,
            superseded_by: None,
            account_id: None,
            account_name: None,
            recalled: 0,
            links: None,
            keywords: Vec::new(),
            uses: Vec::new(),
            keywords_vector: None,
            cued_at: None,
        }
    }

    /// The row as an export keeps it: without its embeddings, which an import
    /// makes again — the text's at once, the keywords' when the dream next
    /// comes to the row.
    pub fn without_vectors(&mut self) {
        self.vector = None;
        self.keywords_vector = None;
        self.cued_at = None;
    }

    /// Give the row other words. What was read out of the old ones is due
    /// again: `links` (the store derives them) and the dream's cues. The one
    /// way a stored row's `content` changes.
    pub fn reword(&mut self, content: String) {
        if content == self.content {
            return;
        }
        self.content = content;
        self.links = None;
        self.cued_at = None;
        // A note that says something new is not yet in any fact.
        if self.expired_at.is_none() {
            self.superseded_by = None;
        }
    }

    /// `occurred_at` if set, otherwise `created_at`. Used as the effective
    /// timestamp for age-based queries.
    pub fn effective_timestamp(&self) -> DateTime<Utc> {
        self.occurred_at.unwrap_or(self.created_at)
    }

    /// `updated_at` if set, otherwise `created_at` — the row's *activity*
    /// time (when it was last written or touched). This is the single key
    /// for newest-first ordering AND the displayed "N ago" age, so the sort
    /// position and the badge always agree. An edit resurfaces a row and
    /// ages it from the edit. Distinct from `effective_timestamp`, which
    /// prefers `occurred_at` for fact-age / staleness reasoning (the
    /// consolidator back-dates `occurred_at` to the source session, so it
    /// must NOT drive "newest").
    pub fn activity_timestamp(&self) -> DateTime<Utc> {
        self.updated_at.unwrap_or(self.created_at)
    }

    /// The last session that wrote the row, as `(its host, its session)`:
    /// the stored writer, or for a row written before that field, the
    /// session that created it. `None` = no session ever wrote it (the
    /// person's page, a bare CLI), so nobody holds it.
    pub fn last_writer(&self) -> Option<(Option<&str>, &str)> {
        match (&self.writer_session, &self.source_session) {
            (Some(session), _) => Some((self.writer_host.as_deref(), session)),
            (None, Some(session)) => Some((self.host.as_deref(), session)),
            (None, None) => None,
        }
    }
}

/// A session that wrote a row: what the store keeps as the row's last
/// writer, and what a write's host-filled identity says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastWriter {
    pub host: Option<String>,
    pub session: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A row's status: the task state (`doc/memory-spec.md` § Fields). Empty
/// is an ordinary row. What each value means is decided in
/// `ops::memory::settle` alone; this type only names and spells them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// An ordinary row; stored as empty, never sent.
    #[default]
    None,
    Todo,
    Active,
    Waiting,
    /// Done or given up (a long-term one: checked).
    Close,
}

impl Status {
    /// Is this an open status (a task being worked on, or a row to check)?
    /// `ops::memory::settle` decides; this is its answer for code outside
    /// the crate, and for the repo lock that holds the hooks and the page to it.
    pub fn is_open(self) -> bool {
        crate::ops::memory::settle::open(self)
    }

    /// The values a caller names, in board order: what the tool schemas and
    /// the CLI offer.
    pub const NAMED: [Status; 4] = [Status::Todo, Status::Active, Status::Waiting, Status::Close];

    /// [`Self::NAMED`] spelled, for a schema's `enum` or a CLI parser.
    pub const NAMES: [&'static str; 4] = ["todo", "active", "waiting", "close"];

    pub fn is_none(&self) -> bool {
        *self == Self::None
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Todo => "todo",
            Self::Active => "active",
            Self::Waiting => "waiting",
            Self::Close => "close",
        }
    }

    /// The value in the table's column: empty for an ordinary row.
    pub fn stored(&self) -> Option<&'static str> {
        (!self.is_none()).then(|| self.as_str())
    }
}

impl FromStr for Status {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::NAMED
            .into_iter()
            .find(|status| status.as_str().eq_ignore_ascii_case(s))
            .ok_or_else(|| ParseEnumError {
                field: "status",
                value: s.to_string(),
                allowed: Self::NAMES.to_vec(),
            })
    }
}

// ── MemoryType ────────────────────────────────────────────────────────────────

/// Canonical categories of a memory. Seven values; `activity` is
/// intentionally excluded — it was the catch-all that caused drift in v1.
///
/// The CLI validates user input against these values. Ingested facts with
/// unrecognized types fall back to `Fact` with a stderr warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryType {
    /// Stable truth about the user / world (identity, hobbies, domain facts).
    Fact,
    /// How the user wants the agent to work — cross-project behavioral rules.
    Preference,
    /// A choice plus its reasoning.
    Decision,
    /// An attempt, and in its text whether it worked.
    Tried,
    /// A bug with symptoms + fix in `content`.
    Fixed,
    /// A cross-project env / tool gotcha.
    Learned,
    /// A specific thing shipped — narrow, not an activity catch-all.
    Built,
}

impl MemoryType {
    pub const ALL: &'static [MemoryType] = &[
        MemoryType::Fact,
        MemoryType::Preference,
        MemoryType::Decision,
        MemoryType::Tried,
        MemoryType::Fixed,
        MemoryType::Learned,
        MemoryType::Built,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryType::Fact => "fact",
            MemoryType::Preference => "preference",
            MemoryType::Decision => "decision",
            MemoryType::Tried => "tried",
            MemoryType::Fixed => "fixed",
            MemoryType::Learned => "learned",
            MemoryType::Built => "built",
        }
    }
}

impl fmt::Display for MemoryType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryType {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "fact" => Ok(MemoryType::Fact),
            "preference" => Ok(MemoryType::Preference),
            "decision" => Ok(MemoryType::Decision),
            "tried" => Ok(MemoryType::Tried),
            "fixed" => Ok(MemoryType::Fixed),
            "learned" => Ok(MemoryType::Learned),
            "built" => Ok(MemoryType::Built),
            _ => Err(ParseEnumError {
                field: "type",
                value: s.to_string(),
                allowed: MemoryType::ALL.iter().map(|t| t.as_str()).collect(),
            }),
        }
    }
}

// ── Origin (the `from` field) ───────────────────────────────────────────────

/// Who authored the fact. Named `Origin` in Rust to avoid clashing with the
/// `from` keyword; serialized as `"from"` for natural JSON output.
///
/// - `User`: the person said or decided it.
/// - `Agent`: everything else. The default.
///
/// Until 2026-12 there was a third, `derived` (inferred, and the default):
/// on disk and from older callers it reads as `Agent`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    User,
    #[default]
    #[serde(alias = "derived")]
    Agent,
}

impl Origin {
    pub const ALL: &'static [Origin] = &[Origin::User, Origin::Agent];

    pub fn as_str(&self) -> &'static str {
        match self {
            Origin::User => "user",
            Origin::Agent => "agent",
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Origin {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "user" => Ok(Origin::User),
            "agent" | "assistant" | "model" | "derived" | "inferred" => Ok(Origin::Agent),
            _ => Err(ParseEnumError {
                field: "from",
                value: s.to_string(),
                allowed: Origin::ALL.iter().map(|o| o.as_str()).collect(),
            }),
        }
    }
}

// ── Tier ────────────────────────────────────────────────────────────────────

/// Storage tier of a fact. Mirrors the row's physical table; setting
/// `tier` and routing to the matching table together keeps the field
/// honest so callers can filter on it without consulting the table.
///
/// - `Core`: tier=core rows inside the **semantic** table — small,
///   durable identity / preference set surfaced eagerly.
/// - `Semantic`: tier=semantic rows inside the **semantic** table — the
///   broader pool retrieved by semantic search.
/// - `Episodic`: rows in the **episodic** staging table. The daemon
///   clamps `tier` to this on every episodic insert; episodic writes
///   never carry `Core` or `Semantic` as `tier`.
///
/// The serde default is `Semantic`, for JSON written before the field
/// existed (those rows came from the semantic table). A *write* with no
/// tier is episodic — see `ops::memory::place::resolve_tier`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Core,
    #[default]
    Semantic,
    Episodic,
}

impl Tier {
    pub const ALL: &'static [Tier] = &[Tier::Core, Tier::Semantic, Tier::Episodic];

    pub fn as_str(&self) -> &'static str {
        match self {
            Tier::Core => "core",
            Tier::Semantic => "semantic",
            Tier::Episodic => "episodic",
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Tier {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "core" => Ok(Tier::Core),
            "semantic" => Ok(Tier::Semantic),
            "episodic" => Ok(Tier::Episodic),
            _ => Err(ParseEnumError {
                field: "tier",
                value: s.to_string(),
                allowed: Tier::ALL.iter().map(|t| t.as_str()).collect(),
            }),
        }
    }
}

// ── Parse errors ────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
#[error("invalid {field} `{value}` — allowed: {}", allowed.join(", "))]
pub struct ParseEnumError {
    pub field: &'static str,
    pub value: String,
    pub allowed: Vec<&'static str>,
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_type_roundtrip() {
        for t in MemoryType::ALL {
            let s = t.as_str();
            assert_eq!(MemoryType::from_str(s).unwrap(), *t);
            assert_eq!(s.to_ascii_uppercase().parse::<MemoryType>().unwrap(), *t);
        }
    }

    #[test]
    fn memory_type_rejects_unknown() {
        let err = MemoryType::from_str("activity").unwrap_err();
        assert_eq!(err.field, "type");
        assert_eq!(err.value, "activity");
        assert!(err.allowed.contains(&"fact"));
    }

    #[test]
    fn origin_aliases() {
        assert_eq!(Origin::from_str("assistant").unwrap(), Origin::Agent);
        assert_eq!(Origin::from_str("model").unwrap(), Origin::Agent);
        assert_eq!(Origin::from_str("inferred").unwrap(), Origin::Agent);
    }

    /// The third value there was until 2026-12 reads as the agent's, from a
    /// table and from a caller; it is never written again.
    #[test]
    fn derived_reads_as_agent() {
        assert_eq!(Origin::from_str("derived").unwrap(), Origin::Agent);
        assert_eq!(serde_json::from_str::<Origin>("\"derived\"").unwrap(), Origin::Agent);
        assert_eq!(serde_json::to_string(&Origin::default()).unwrap(), "\"agent\"");
    }

    #[test]
    fn tier_default_is_semantic() {
        assert_eq!(Tier::default(), Tier::Semantic);
    }

    #[test]
    fn memory_new_sets_sensible_defaults() {
        let f = Memory::new("user likes jazz", MemoryType::Preference, Origin::User);
        assert_eq!(f.content, "user likes jazz");
        assert_eq!(f.r#type, MemoryType::Preference);
        assert_eq!(f.origin, Origin::User);
        assert_eq!(f.tier, Tier::Semantic);
        assert!(f.vector.is_none());
        assert!(f.summary.is_none());
        assert!(f.scope.is_none());
        assert!(f.updated_at.is_none());
        assert!(f.occurred_at.is_none());
        assert!(f.source_session.is_none());
        assert!(f.host.is_none());
    }

    #[test]
    fn effective_timestamp_falls_back_to_created_at() {
        let f = Memory::new("c", MemoryType::Fact, Origin::Agent);
        assert_eq!(f.effective_timestamp(), f.created_at);

        let occurred = Utc::now() - chrono::Duration::hours(6);
        let mut f2 = f.clone();
        f2.occurred_at = Some(occurred);
        assert_eq!(f2.effective_timestamp(), occurred);
    }

    #[test]
    fn json_roundtrip_preserves_from_rename() {
        let mut f = Memory::new("x", MemoryType::Fact, Origin::User);
        f.summary = Some("why linggen".into());

        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"from\":\"user\""));
        assert!(!json.contains("\"origin\""));
        assert!(!json.contains("indexed"), "{json}");

        let parsed: Memory = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, f);
    }

    #[test]
    fn json_omits_null_optionals() {
        let f = Memory::new("x", MemoryType::Fact, Origin::Agent);
        let json = serde_json::to_value(&f).unwrap();
        let mut names: Vec<&String> = json.as_object().unwrap().keys().collect();
        names.sort();
        assert_eq!(names, ["content", "created_at", "from", "id", "tier", "type"]);
    }

    /// A replica or the CLI on another build reads a row with a key it does
    /// not know (the sync page carries whole rows): the key is ignored, the
    /// row is kept.
    #[test]
    fn a_row_with_a_key_from_a_later_build_still_parses() {
        let mut f = Memory::new("x", MemoryType::Fact, Origin::User);
        f.vector = Some(vec![0.1, 0.25]);
        let mut json = serde_json::to_value(&f).unwrap();
        json["from_a_later_build"] = serde_json::json!("y");
        assert_eq!(serde_json::from_value::<Memory>(json).unwrap(), f);
    }
}
