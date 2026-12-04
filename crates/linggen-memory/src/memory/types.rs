//! Core types for the memory store.
//!
//! `Memory` is the in-memory representation of a row in a LanceDB memory table.
//! The enums (`MemoryType`, `Outcome`, `Origin`) are validated at the CLI
//! boundary and stored as plain Utf8 columns — Arrow does not have a true
//! enum type, so keeping validation in Rust gives us typo-safety without
//! migration cost.
//!
//! Schema matches `doc/tech-spec.md`. Any field change here must also update
//! `schema.rs` and bump the store's format version.

use chrono::{DateTime, SubsecRound, Utc};
use rand::Rng;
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

    /// Whether this memory needs settling. Ordinary rows omit this field.
    #[serde(default, skip_serializing_if = "Status::is_new")]
    pub status: Status,

    /// Only meaningful for action-flavored types (`tried`, `fixed`,
    /// `decision`). Nullable — a `preference` fact has no outcome.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub outcome: Option<Outcome>,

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

    /// One line (≤ 80 chars) saying what the row is for — what the index
    /// shows in place of an indexed row (without one it shows the content's
    /// opening). Written by the model. See `doc/scope-index-spec.md`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub summary: Option<String>,

    /// Puts the row in its directory's index: every session at `scope` or
    /// below loads its summary at start.
    #[serde(skip_serializing_if = "is_false", default)]
    pub indexed: bool,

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
    /// (which says whether the *content* came from `user`/`agent`/
    /// `derived`); this says **which host wrote the row**. Nullable —
    /// rows written before the field was introduced read back as `None`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub host: Option<String>,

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
    /// digest). Set together with `expired_at`. The unpack query —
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

    /// Heat (see [`super::heat`]): how often the automatic recall pushed this
    /// row into a turn. Counted only where `used` can be detected too.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub recalled: u32,

    /// Heat: how often a reply cited this row (its id or a "From memory"
    /// line). Rows recalled often and never used stop being pushed.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub used: u32,

    /// The date a row that is true only for a period (a plan, a price, a
    /// version, an event) is looked at again: the nightly dream reads the
    /// rows whose date has come (`ops::chains`, kind `due`). Null = no date.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub review_at: Option<DateTime<Utc>>,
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
            outcome: None,
            origin,
            scope: None,
            summary: None,
            indexed: false,
            created_at: Utc::now().trunc_subsecs(6),
            updated_at: None,
            occurred_at: None,
            source_session: None,
            host: None,
            expired_at: None,
            superseded_by: None,
            account_id: None,
            account_name: None,
            recalled: 0,
            used: 0,
            review_at: None,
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
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The settlement state of a memory row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    New,
    Solve,
    Solved,
}

impl Status {
    pub fn is_new(&self) -> bool {
        *self == Self::New
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Solve => "solve",
            Self::Solved => "solved",
        }
    }
}

impl FromStr for Status {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [Self::New, Self::Solve, Self::Solved]
            .into_iter()
            .find(|status| status.as_str().eq_ignore_ascii_case(s))
            .ok_or_else(|| ParseEnumError {
                field: "status",
                value: s.to_string(),
                allowed: vec!["new", "solve", "solved"],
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
    /// An attempt — pair with `outcome` to record whether it worked.
    Tried,
    /// A bug with symptoms + fix in `content`; pair with `outcome`.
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

// ── Outcome ─────────────────────────────────────────────────────────────────

/// Result of an action-flavored fact. Only meaningful when `type` is one of
/// `tried`, `fixed`, `decision`. Skipped for `preference`, `fact`, `built`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Positive,
    Negative,
    Neutral,
}

impl Outcome {
    pub const ALL: &'static [Outcome] = &[Outcome::Positive, Outcome::Negative, Outcome::Neutral];

    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Positive => "positive",
            Outcome::Negative => "negative",
            Outcome::Neutral => "neutral",
        }
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Outcome {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "positive" | "pos" | "+" | "worked" => Ok(Outcome::Positive),
            "negative" | "neg" | "-" | "failed" => Ok(Outcome::Negative),
            "neutral" | "mixed" => Ok(Outcome::Neutral),
            _ => Err(ParseEnumError {
                field: "outcome",
                value: s.to_string(),
                allowed: Outcome::ALL.iter().map(|o| o.as_str()).collect(),
            }),
        }
    }
}

// ── Origin (the `from` field) ───────────────────────────────────────────────

/// Who authored the fact. Named `Origin` in Rust to avoid clashing with the
/// `from` keyword; serialized as `"from"` for natural JSON output.
///
/// - `User`: user stated it (direct utterance).
/// - `Agent`: the agent did / decided / observed it.
/// - `Derived`: inferred from patterns across multiple sessions — not
///   attributable to a single utterance.
///
/// Default is `Derived` — the safest choice when the source is ambiguous.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    User,
    Agent,
    #[default]
    Derived,
}

impl Origin {
    pub const ALL: &'static [Origin] = &[Origin::User, Origin::Agent, Origin::Derived];

    pub fn as_str(&self) -> &'static str {
        match self {
            Origin::User => "user",
            Origin::Agent => "agent",
            Origin::Derived => "derived",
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
            "agent" | "assistant" | "model" => Ok(Origin::Agent),
            "derived" | "inferred" => Ok(Origin::Derived),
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
    fn outcome_accepts_aliases() {
        assert_eq!(Outcome::from_str("worked").unwrap(), Outcome::Positive);
        assert_eq!(Outcome::from_str("failed").unwrap(), Outcome::Negative);
        assert_eq!(Outcome::from_str("+").unwrap(), Outcome::Positive);
        assert_eq!(Outcome::from_str("mixed").unwrap(), Outcome::Neutral);
    }

    #[test]
    fn origin_aliases() {
        assert_eq!(Origin::from_str("assistant").unwrap(), Origin::Agent);
        assert_eq!(Origin::from_str("model").unwrap(), Origin::Agent);
        assert_eq!(Origin::from_str("inferred").unwrap(), Origin::Derived);
    }

    #[test]
    fn origin_default_is_derived() {
        assert_eq!(Origin::default(), Origin::Derived);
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
        assert!(!f.indexed);
        assert!(f.outcome.is_none());
        assert!(f.scope.is_none());
        assert!(f.updated_at.is_none());
        assert!(f.occurred_at.is_none());
        assert!(f.source_session.is_none());
        assert!(f.host.is_none());
    }

    #[test]
    fn effective_timestamp_falls_back_to_created_at() {
        let f = Memory::new("c", MemoryType::Fact, Origin::Derived);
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
        f.indexed = true;

        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"from\":\"user\""));
        assert!(!json.contains("\"origin\""));

        let parsed: Memory = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, f);
    }

    #[test]
    fn json_omits_null_optionals() {
        let f = Memory::new("x", MemoryType::Fact, Origin::Derived);
        let json = serde_json::to_string(&f).unwrap();
        assert!(!json.contains("\"vector\""));
        assert!(!json.contains("\"outcome\""));
        assert!(!json.contains("\"scope\""));
        assert!(!json.contains("\"updated_at\""));
        assert!(!json.contains("\"occurred_at\""));
        assert!(!json.contains("\"source_session\""));
        assert!(
            !json.contains("\"review_at\""),
            "a row with no date reads as before"
        );
    }

    /// A replica or the CLI on another build reads a row with a key it does
    /// not know (the sync page carries whole rows): the key is ignored, the
    /// row is kept.
    #[test]
    fn a_row_with_a_key_from_a_later_build_still_parses() {
        let mut f = Memory::new("x", MemoryType::Fact, Origin::User);
        f.review_at = Some(Utc::now().trunc_subsecs(6));
        let mut json = serde_json::to_value(&f).unwrap();
        assert!(json.get("review_at").is_some());
        json["from_a_later_build"] = serde_json::json!("y");
        assert_eq!(serde_json::from_value::<Memory>(json.clone()).unwrap(), f);
        // And the reverse: a row without the key (an older build's) parses.
        json.as_object_mut().unwrap().remove("review_at");
        assert_eq!(
            serde_json::from_value::<Memory>(json).unwrap().review_at,
            None
        );
    }
}
