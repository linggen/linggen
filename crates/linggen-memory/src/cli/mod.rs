//! `ling-mem` CLI — clap-parsed subcommands, dispatched to [`MemoryStore`].
//!
//! The contract is documented in `doc/tech-spec.md`:
//! - **Default output**: NDJSON on stdout, one fact per line for list-like
//!   results; single JSON object for single-row results.
//! - **Errors**: JSON on stderr, non-zero exit (`{"error": "...", "code": ""}`).
//! - **Human format**: `--format text` for friendly text, `--format json`
//!   (default) for NDJSON.
//! - **Data dir**: `--data-dir`, then `$LINGGEN_DATA_DIR`, then `~/.linggen/`.
//! - **Search**: takes a plain text query; the query is embedded on the fly
//!   via [`crate::embed::Embedder`] (Qwen3-Embedding-0.6B) and filtered against the
//!   LanceDB vector column.
//! - **Add**: auto-embeds content for any inserted fact that doesn't already
//!   carry a vector, so the row is immediately searchable.

use crate::call::{Machine, Person};
use crate::memory::{
    AccountScope, Filters, MemoryPatch, MemoryStore, MemoryType, Origin, Outcome, Recall,
    SortOrder, Tier,
};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

mod client;
pub mod scan;

/// Top-level CLI. All subcommands share the flags declared here (data dir,
/// output format, quiet).
#[derive(Debug, Parser)]
#[command(name = "ling-mem", version, about = "Semantic memory store")]
pub struct Cli {
    /// Override the data directory. Falls back to `$LINGGEN_DATA_DIR`, then
    /// `~/.linggen/`. LanceDB lives under `<data-dir>/memory/memory.lancedb/`.
    #[arg(long, global = true, env = "LINGGEN_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    #[arg(long, value_enum, global = true, default_value_t = OutputFormat::Json)]
    pub format: OutputFormat,

    /// Suppress non-essential progress output.
    #[arg(long, global = true)]
    pub quiet: bool,

    /// Target the episodic store (the staging table) instead of the
    /// curated `semantic` table. Episodic rows are the raw, undeduped pool the
    /// consolidation pass later promotes or evicts. Opens the store
    /// itself, whether or not the engine is running.
    #[arg(long, global = true)]
    pub episodic: bool,

    #[command(subcommand)]
    pub cmd: Command,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OutputFormat {
    Json,
    Text,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Insert one or many facts. Positional text becomes one fact; supply
    /// `--stdin` to read newline-delimited JSON facts instead.
    Add(AddArgs),

    /// Fetch one fact by id.
    Get { id: String },

    /// Semantic search — vector query + metadata filters.
    Search(SearchArgs),

    /// Non-semantic browse — metadata filters only.
    List(ListArgs),

    /// What a session loads at start: the core rows, plus — given `--cwd` —
    /// the scope candidates and the index for that directory. Text prints
    /// the block a host injects; `--format json` prints the whole payload.
    SessionStart(SessionStartArgs),

    /// Modify fields of an existing fact. Aliased as `update` for back-
    /// compat with pre-rename scripts; new callers should prefer `edit`,
    /// which doesn't collide with the more conventional binary-update sense
    /// of the word.
    #[command(alias = "update")]
    Edit(UpdateArgs),

    /// Hard-delete a fact by id.
    Delete {
        id: String,
        /// Skip confirmation (required for scripted use).
        #[arg(long)]
        yes: bool,
    },

    /// Bulk-delete by filter. Refuses empty filters. Accepts the same
    /// filter args as `list`/`search`, including `--older-than 30d` and
    /// the global `--episodic` flag, so `ling mem --episodic forget
    /// --older-than 30d --yes` covers the past-TTL decay sweep that
    /// used to be a separate `evict` verb.
    Forget(ForgetArgs),

    /// Per-day dream-state rollup: each day's episodic row counts +
    /// per-verb flags (`scanned`, `dreamed`), plus `first_unscanned` /
    /// `first_undreamed` and past-day summary counts (`total_days`,
    /// `scanned_days`, `dreamed_days`). `--undreamed` narrows to days
    /// awaiting a dream pass, oldest first — the dream worklist.
    Days(DaysArgs),

    /// Stamp a day as remembered after a remember pass judged its rows.
    /// Called by the agent that ran the pass (Linggen mission / skill
    /// page / CC host agent).
    RememberDay(RememberDayArgs),

    /// Walk one day's local session logs (Claude Code, Codex, OpenClaw,
    /// Linggen) into the scan candidates file,
    /// `~/.linggen/memory/.scan-output.jsonl`. Reads session files and
    /// writes that one file — no store, no engine, no network.
    Scan(scan::ScanArgs),

    /// Stamp a day scanned (`harvested_at` only): a scan pass covered
    /// this day's session logs. Does not touch `remembered_at` — the
    /// staged rows go pending and a dream pass judges them.
    HarvestDay {
        /// Local calendar day, `YYYY-MM-DD`.
        date: String,
    },

    /// Forget sweep — the dream pipeline's mechanical third stage: evict
    /// episodic rows that are past TTL, belong to a remembered day, and
    /// were judged (created before the day's `remembered_at`). Never
    /// touches un-judged rows.
    Sweep {
        /// Report what would be evicted without deleting anything.
        #[arg(long)]
        dry_run: bool,
    },

    /// Store-state summary: per-tier row counts, disk footprint, last
    /// dream, TTL, schema + embedding model. The same numbers the
    /// console and the memory app render.
    Stats,

    /// Condense scan — mechanical, read-only detection of stale
    /// same-subject chains in long-term memory. `--kind cited` (default)
    /// groups rows that cite another row's id verbatim; `--kind marker`
    /// lists rows with provisional-state language plus their nearest
    /// neighbors for LLM confirmation. Judgment and merges belong to the
    /// caller (the condense mission / host agent).
    Chains(ChainsArgs),

    /// Review queue — the leftovers the dream could not settle itself (a
    /// user-voice row that would change, a pick between rows, evidence it
    /// could not read); `--status all` also lists what it settled, with
    /// its why. Listing is read-only; solving happens in a host agent
    /// (`/linggen:solve`).
    Issues(IssuesArgs),

    /// Queue one review item — only what needs the user; a ruling the
    /// audit settled itself is queued and closed at once as its record.
    /// Idempotent per (kind, row_ids) while open — re-queueing returns the
    /// existing item.
    IssueAdd(IssueAddArgs),

    /// Close one review-queue item by id after solving (or dismissing)
    /// it.
    IssueResolve(IssueResolveArgs),

    /// Run the store's gated schema step (v1 → v2, `doc/schema-versioning.md`):
    /// back the store up, then drop `contexts`/`tags` and rename `hook` →
    /// `summary`, `cwd` → `scope`. Pass `--yes`.
    ApplySchema(ApplySchemaArgs),

    // Session-scanning utilities (`collect` + `extract`) used to live here.
    // They moved to `skills/memory/scripts/` as bash helpers — the daemon is
    // a pure data service; reading session files isn't its concern.
    /// Dump every fact as newline-delimited JSON (one object per line),
    /// schema-agnostic, embeddings omitted. Pass `-` for stdout. With the
    /// global `--episodic` flag, exports the staging table. The escape hatch
    /// for a major store-schema break: export → reset → import.
    Export {
        /// Output file path, or `-` for stdout.
        #[arg(default_value = "-")]
        file: String,
    },

    /// Load facts from a newline-delimited JSON file produced by `export`
    /// (or any NDJSON of fact objects). Re-embeds `content` and inserts
    /// without dedup. Pass `-` for stdin. Honors the global `--episodic` flag.
    Import {
        /// Input file path, or `-` for stdin.
        #[arg(default_value = "-")]
        file: String,
    },
}

// ── Argument structs ────────────────────────────────────────────────────────

#[derive(Debug, Args)]
pub struct ApplySchemaArgs {
    /// Confirm the step (it drops the contexts and tags columns).
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Args, Default)]
pub struct SessionStartArgs {
    /// The session's working directory.
    #[arg(long)]
    pub cwd: Option<String>,
    /// The session's root (git root by default).
    #[arg(long)]
    pub root: Option<String>,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The fact text. Omit when using `--stdin`.
    pub content: Option<String>,

    #[arg(long, value_enum, default_value_t = CliMemoryType::Fact)]
    pub r#type: CliMemoryType,

    /// Storage tier. `core` is the small always-loaded identity set;
    /// `semantic` the long-term pool; `episodic` the staging tier. Omitted:
    /// the daemon decides — episodic, unless `--replace` (the losers' tier).
    /// The daemon puts a row in `core` or `semantic` only for `--user-directed`
    /// (the person's own "remember this").
    #[arg(long, value_enum)]
    pub tier: Option<CliTier>,

    #[arg(long, value_parser = ["new", "solve", "solved"])]
    pub status: Option<String>,

    /// The directory the row is about — a candidate the session showed
    /// (`skills/lingjing`, `~/workspace`) or an absolute path. Must be an
    /// existing dir inside the session root or a parent of it; otherwise
    /// the row takes `--cwd`.
    #[arg(long)]
    pub scope: Option<String>,

    /// The session root `--scope` resolves against (git root by default).
    #[arg(long)]
    pub root: Option<String>,

    /// One line (≤ 80 chars) saying what the row is for — what the index
    /// shows for an indexed row.
    #[arg(long)]
    pub summary: Option<String>,

    /// Put the row in its directory's index.
    #[arg(long)]
    pub indexed: bool,

    /// Store the row with no scope: it is about the person.
    #[arg(long)]
    pub global: bool,

    #[arg(long, value_enum, default_value_t = CliOrigin::Derived)]
    pub from: CliOrigin,

    #[arg(long, value_enum)]
    pub outcome: Option<CliOutcome>,

    #[arg(long)]
    pub cwd: Option<String>,

    /// RFC-3339 timestamp for when the described thing occurred.
    #[arg(long)]
    pub occurred_at: Option<DateTime<Utc>>,

    #[arg(long)]
    pub source_session: Option<String>,

    /// Read newline-delimited JSON facts from stdin, one per line.
    #[arg(long)]
    pub stdin: bool,

    /// Insert as a new row even if a near-duplicate exists. Bulk stdin
    /// imports always skip dedup regardless of this flag.
    #[arg(long)]
    pub skip_dedup: bool,

    /// Writing host identifier (`claude-code`, `codex`, `openclaw`,
    /// `linggen`). When omitted, auto-detected from common host env vars
    /// (`CLAUDECODE`, `CODEX_HOME`, `OPENCLAW_HOME`, `LINGGEN_AGENT_SESSION`);
    /// `$LING_MEM_HOST` overrides detection. Stored on the row for
    /// cross-host provenance in the dashboard.
    #[arg(long, env = "LING_MEM_HOST")]
    pub host: Option<String>,

    /// Row ids this new row replaces — the merge/digest verb. Atomic on
    /// the daemon: the survivor is inserted and every listed semantic
    /// loser is ARCHIVED (`expired_at` + `superseded_by`, recoverable via
    /// `list --superseded-by`); episodic losers are deleted. Replaces the
    /// old two-step add-then-delete, which hard-deleted what should have
    /// been archived. User-voice losers additionally need
    /// `--user-directed`.
    #[arg(long = "replace", value_name = "ID")]
    pub replace_ids: Vec<String>,

    /// Assert the user directed this change: their own "remember this"
    /// (the only way a row is put in `core` or `semantic` directly), and
    /// required when --replace targets rows in the user's voice (the merge
    /// law). With --stdin it marks every row of the import.
    #[arg(long)]
    pub user_directed: bool,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Text query — embedded on the fly via Qwen3-Embedding-0.6B (1024-dim).
    /// First-run downloads the model weights (~1.2 GB BF16); subsequent
    /// calls load from cache.
    pub query: String,

    #[command(flatten)]
    pub filters: FilterArgs,

    #[arg(long, default_value_t = 10)]
    pub limit: usize,

    /// Drop rows whose cosine similarity to the query falls below this
    /// threshold. Range `[-1.0, 1.0]`; in practice Qwen3-Embedding-0.6B
    /// scores land in `[0.0, 1.0]`. Try 0.3 to drop noise; omit to disable.
    #[arg(long)]
    pub min_score: Option<f32>,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub filters: FilterArgs,

    #[arg(long, value_enum, default_value_t = CliSort::Newest)]
    pub sort: CliSort,

    #[arg(long, default_value_t = 50)]
    pub limit: usize,

    /// Skip this many rows in sort order. Pairs with `--limit` to page
    /// through results larger than one batch.
    #[arg(long, default_value_t = 0)]
    pub offset: usize,

    /// With `--day`: only the rows no remember pass has judged — a
    /// re-opened day's new rows, not the whole day.
    #[arg(long, requires = "day")]
    pub unjudged: bool,
}

/// Parse a human duration ("30d", "12h") into a `DateTime<Utc>` cutoff —
/// i.e. `now - duration`. The result is the absolute timestamp callers
/// pass to `--until` / `filters.until`. Returning a timestamp (not a
/// `Duration`) keeps `cmd_list` / `client::list` purely a "set the
/// filter" path, no further math.
fn parse_duration_to_cutoff(s: &str) -> Result<DateTime<Utc>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("duration must not be empty (e.g. 30d, 12h, 1w)".to_string());
    }
    // Split before the last character, not the last byte: a multi-byte unit
    // is then an unknown unit instead of a panic.
    let unit_at = s.char_indices().last().map_or(0, |(i, _)| i);
    let (num_str, unit) = s.split_at(unit_at);
    let n: i64 = num_str
        .parse()
        .map_err(|_| format!("could not parse number from '{s}' (expected like '30d')"))?;
    if n < 0 {
        return Err(format!("duration must be non-negative ('{s}')"));
    }
    let seconds = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 60 * 60,
        "d" => n * 24 * 60 * 60,
        "w" => n * 7 * 24 * 60 * 60,
        _ => {
            return Err(format!(
                "unknown duration unit '{unit}' in '{s}' (use s|m|h|d|w)"
            ))
        }
    };
    let cutoff = Utc::now() - chrono::Duration::seconds(seconds);
    Ok(cutoff)
}

#[derive(Debug, Args, Default, Clone)]
pub struct FilterArgs {
    /// Rows of this skill (`~/.linggen/skills/<name>` and below). Repeat
    /// for several (OR).
    #[arg(long = "app", value_name = "NAME")]
    pub apps: Vec<String>,

    /// Only indexed rows (`--indexed true`) or only the rest (`false`).
    #[arg(long, value_name = "BOOL")]
    pub indexed: Option<bool>,

    /// Only rows written by this session.
    #[arg(long = "source-session", value_name = "ID")]
    pub source_session: Option<String>,

    #[arg(long = "type", value_enum, value_name = "TYPE")]
    pub types: Vec<CliMemoryType>,

    #[arg(long, value_enum)]
    pub tier: Option<CliTier>,

    #[arg(long, value_parser = ["new", "solve", "solved"])]
    pub status: Option<String>,

    #[arg(long, value_enum)]
    pub from: Option<CliOrigin>,

    #[arg(long, value_enum)]
    pub outcome: Option<CliOutcome>,

    /// RFC-3339 lower bound on `COALESCE(occurred_at, created_at)`.
    #[arg(long)]
    pub since: Option<DateTime<Utc>>,

    /// RFC-3339 upper bound on `COALESCE(occurred_at, created_at)`.
    #[arg(long)]
    pub until: Option<DateTime<Utc>>,

    /// Sugar over `--until`: select rows older than this duration from
    /// now. Accepts `<n><unit>` where unit is one of s/m/h/d/w
    /// (seconds/minutes/hours/days/weeks). Examples: `30d`, `12h`,
    /// `1w`. Available on `list`, `search`, and `forget` — the dream
    /// worklist + past-TTL eviction both use it instead of computing
    /// dates in shell. When both `--until` and `--older-than` are
    /// passed, the stricter (older) cutoff wins.
    #[arg(long, value_name = "DURATION", value_parser = parse_duration_to_cutoff)]
    pub older_than: Option<DateTime<Utc>>,

    /// One local calendar day, `YYYY-MM-DD` — sugar over
    /// `--since`/`--until` covering exactly that day. The remember stage
    /// lists a single day's worklist with this. Explicit bounds win.
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub day: Option<String>,

    /// Recall scope, given as the session root. `list`: rows under it, rows
    /// at its parents, and rows with no scope (`$HOME` only rows with no
    /// scope). `search`: every non-app row, its score weighed by its
    /// directory's distance from the root. A skill's dir
    /// (`~/.linggen/skills/<name>`) sees only its own rows on both. `forget` ignores this on its own — it matches
    /// unscoped rows by design and would take most of the store.
    /// `--cwd-scope` is the pre-v2 name, accepted for one release.
    #[arg(
        long = "scope-root",
        visible_alias = "project",
        alias = "cwd-scope",
        value_name = "PATH"
    )]
    pub scope_root: Option<String>,

    /// Include archived rows — losers a `replace_ids` merge or digest
    /// expired out of live memory. Off by default: the archive is for
    /// provenance and unpack, not recall.
    #[arg(long = "include-expired")]
    pub include_expired: bool,

    /// Unpack a merge/digest: only the archived rows this survivor id
    /// replaced. Implies --include-expired.
    #[arg(long = "superseded-by", value_name = "ID")]
    pub superseded_by: Option<String>,
}

#[derive(Debug, Args)]
pub struct DaysArgs {
    /// Only days awaiting a dream pass, oldest first (the worklist).
    /// `--pending` is the pre-flags spelling, kept as an alias.
    #[arg(long, alias = "pending")]
    pub undreamed: bool,

    /// Inclusive lower bound, `YYYY-MM-DD`.
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub from: Option<String>,

    /// Inclusive upper bound, `YYYY-MM-DD`.
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub to: Option<String>,
}

#[derive(clap::Args, Debug)]
pub struct ChainsArgs {
    /// `cited` = id-citation chains (auto-accept quality); `marker` =
    /// provisional-state candidates needing confirmation; `subject` =
    /// same-subject vector clusters for the v2 digest pass; `due` = rows
    /// whose review date has come (at most 10).
    #[arg(long, default_value = "cited", value_parser = ["cited", "marker", "subject", "due"])]
    pub kind: String,

    /// Clusters per page.
    #[arg(long, default_value_t = 10)]
    pub limit: usize,

    /// Pagination offset over the cluster list.
    #[arg(long, default_value_t = 0)]
    pub offset: usize,

    /// Only clusters mergeable unattended — every row an agent note
    /// (`from=derived`, `tier=semantic`). What the condense mission uses.
    #[arg(long)]
    pub derived_only: bool,
}

#[derive(Debug, Args)]
pub struct IssuesArgs {
    /// Which items to list.
    #[arg(long, default_value = "open", value_parser = ["open", "resolved", "dismissed", "all"])]
    pub status: String,

    /// Max items.
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
}

#[derive(Debug, Args)]
pub struct IssueAddArgs {
    /// What the audit saw: `chain` (uncertain merge candidate),
    /// `stale-status` (claim likely overtaken by the world),
    /// `contradiction` (conflicting rows needing the user's pick), or
    /// `subject` (digest cluster of doubtful subject coherence), or
    /// `review` (a dated row the dream could not rule on).
    #[arg(long, value_parser = ["chain", "stale-status", "contradiction", "subject", "review"])]
    pub kind: String,

    /// Memory row id(s) the item is about (repeatable).
    #[arg(long = "row", value_name = "ROW_ID")]
    pub row_ids: Vec<String>,

    /// What a solver should check — the item's whole context, in plain words.
    pub note: String,
}

#[derive(Debug, Args)]
pub struct IssueResolveArgs {
    /// The issue id (from `ling-mem issues`).
    pub id: String,

    /// `resolved` (fixed in the store) or `dismissed` (not worth fixing).
    #[arg(long, default_value = "resolved", value_parser = ["resolved", "dismissed"])]
    pub outcome: String,

    /// One-line record of what was done.
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Args)]
pub struct RememberDayArgs {
    /// Local calendar day that was judged, `YYYY-MM-DD`.
    pub date: String,

    /// Rows judged in this pass (accumulates onto the day's total).
    #[arg(long, default_value_t = 0)]
    pub judged: u32,

    /// Accepted from older runbooks and ignored: the store counts the
    /// day's promotions itself.
    #[arg(long = "promoted", hide = true)]
    pub _promoted: Option<u32>,

    /// Also stamp `harvested_at` (a harvest pass covered this day).
    #[arg(long)]
    pub harvested: bool,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    pub id: String,

    #[arg(long)]
    pub content: Option<String>,

    /// New one-line summary (≤ 80 chars).
    #[arg(long)]
    pub summary: Option<String>,

    /// Remove the summary.
    #[arg(long)]
    pub clear_summary: bool,

    /// Put the row in (`true`) or take it out of (`false`) its dir's index.
    #[arg(long, value_name = "BOOL")]
    pub indexed: Option<bool>,

    #[arg(long, value_enum)]
    pub r#type: Option<CliMemoryType>,

    /// Repair the row's `tier` field — useful when the value drifted
    /// from the row's table identity (e.g. an episodic-table row
    /// stuck on `tier=semantic`). Does NOT move the row across
    /// tables; use `add --episodic` (or `delete` + `add`) for that.
    #[arg(long, value_enum)]
    pub tier: Option<CliTier>,

    #[arg(long, value_parser = ["new", "solve", "solved"])]
    pub status: Option<String>,

    #[arg(long, value_enum)]
    pub from: Option<CliOrigin>,

    #[arg(long, value_enum)]
    pub outcome: Option<CliOutcome>,

    /// Clear the outcome (set to null). Ignored if `--outcome` is also given.
    #[arg(long)]
    pub clear_outcome: bool,

    /// The stored scope: the absolute directory the row is about.
    /// `--cwd` is its pre-v2 name, accepted for one release.
    #[arg(long, alias = "cwd")]
    pub scope: Option<String>,

    /// Clear the scope: the row is about the person.
    #[arg(long, alias = "clear-cwd")]
    pub clear_scope: bool,

    /// Assert the user directed this change (their current message
    /// states it as settled, or they just answered an ask). Required
    /// when rewriting `--content` on a `from=user` row — the daemon
    /// refuses such edits otherwise (the merge law's floor) — and to
    /// raise a row to a higher tier (`--tier`).
    #[arg(long)]
    pub user_directed: bool,
}

#[derive(Debug, Args)]
pub struct ForgetArgs {
    #[command(flatten)]
    pub filters: FilterArgs,

    /// Confirm the bulk delete. Required — enforces a think-twice step.
    #[arg(long)]
    pub yes: bool,
}

// ── CLI ↔ domain-type glue ──────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliMemoryType {
    Fact,
    Preference,
    Decision,
    Tried,
    Fixed,
    Learned,
    Built,
}

impl From<CliMemoryType> for MemoryType {
    fn from(v: CliMemoryType) -> MemoryType {
        match v {
            CliMemoryType::Fact => MemoryType::Fact,
            CliMemoryType::Preference => MemoryType::Preference,
            CliMemoryType::Decision => MemoryType::Decision,
            CliMemoryType::Tried => MemoryType::Tried,
            CliMemoryType::Fixed => MemoryType::Fixed,
            CliMemoryType::Learned => MemoryType::Learned,
            CliMemoryType::Built => MemoryType::Built,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOrigin {
    User,
    Agent,
    Derived,
}

impl From<CliOrigin> for Origin {
    fn from(v: CliOrigin) -> Origin {
        match v {
            CliOrigin::User => Origin::User,
            CliOrigin::Agent => Origin::Agent,
            CliOrigin::Derived => Origin::Derived,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOutcome {
    Positive,
    Negative,
    Neutral,
}

impl From<CliOutcome> for Outcome {
    fn from(v: CliOutcome) -> Outcome {
        match v {
            CliOutcome::Positive => Outcome::Positive,
            CliOutcome::Negative => Outcome::Negative,
            CliOutcome::Neutral => Outcome::Neutral,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTier {
    Core,
    Semantic,
    /// Episodic is normally selected via the global `--episodic` flag
    /// (the row lives in a separate table). Exposed on `--tier` so
    /// `edit --tier episodic` can repair rows whose `tier` field
    /// drifted from their table identity. Don't pass it to `add` —
    /// use `--episodic` instead so the row lands in the right table.
    Episodic,
}

impl From<CliTier> for Tier {
    fn from(v: CliTier) -> Tier {
        match v {
            CliTier::Core => Tier::Core,
            CliTier::Semantic => Tier::Semantic,
            CliTier::Episodic => Tier::Episodic,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliSort {
    Newest,
    Oldest,
}

impl From<CliSort> for SortOrder {
    fn from(v: CliSort) -> SortOrder {
        match v {
            CliSort::Newest => SortOrder::Newest,
            CliSort::Oldest => SortOrder::Oldest,
        }
    }
}

impl FilterArgs {
    fn into_filters(self, account: &AccountScope) -> Result<Filters> {
        // `--older-than 30d` is sugar for `--until <now-30d>`. If both
        // are passed, pick the stricter (older) cutoff so the result
        // is the intersection of both predicates.
        let mut until = match (self.until, self.older_than) {
            (Some(a), Some(b)) => Some(if a < b { a } else { b }),
            (a, b) => a.or(b),
        };
        let mut since = self.since;
        // `--day` is sugar over since/until covering one local calendar
        // day. Explicit bounds win; day only fills what's unset.
        if let Some(day) = &self.day {
            let date = chrono::NaiveDate::parse_from_str(day.trim(), "%Y-%m-%d")
                .map_err(|_| anyhow!("invalid --day {day:?}: expected YYYY-MM-DD"))?;
            let (start, end) = crate::ops::days::local_day_bounds(date);
            since = since.or(Some(start));
            until = until.or(Some(end));
        }
        Ok(Filters {
            apps: self.apps,
            indexed: self.indexed,
            types: self.types.into_iter().map(Into::into).collect(),
            origin: self.from.map(Into::into),
            outcome: self.outcome.map(Into::into),
            since,
            until,
            tier: self.tier.map(Into::into),
            status: self.status.map(|s| s.parse()).transpose()?,
            source_session: self.source_session,
            scope_root: self.scope_root,
            include_expired: self.include_expired,
            superseded_by: self.superseded_by,
            ..Filters::of(account.clone())
        })
    }
}

// ── Entry point ─────────────────────────────────────────────────────────────

/// Resolve the effective data directory from CLI flag / env / home default.
fn resolve_data_dir(cli_override: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = cli_override {
        return Ok(p);
    }
    let home = dirs::home_dir().context("no HOME directory available")?;
    Ok(home.join(".linggen"))
}

/// Open the curated `semantic` store or the `episodic` staging store,
/// depending on `episodic`. The single direct-store open site for data
/// ops — keeps the table-routing decision in one place.
async fn open_store(data_dir: &std::path::Path, episodic: bool) -> Result<MemoryStore> {
    if episodic {
        MemoryStore::open_episodic(data_dir).await
    } else {
        MemoryStore::open_semantic(data_dir).await
    }
}

/// Memory's data verbs — everything but the daemon's lifecycle — against
/// `base` (a memory HTTP surface such as `http://127.0.0.1:9527/mem`) when
/// given, else on the store under the data dir, opened directly. For a host
/// that runs memory itself (the Linggen engine's `ling mem`): it finds memory
/// its own way and holds the store's lock, so this never looks for or starts
/// a daemon. `machine` is whose this machine's own use is, as the host
/// says; the store opened here reads and writes as it.
pub async fn run_data(cli: Cli, base: Option<String>, machine: Machine) -> Result<()> {
    let format = cli.format;
    let data_dir = resolve_data_dir(cli.data_dir)?;
    run_data_at(cli.cmd, cli.episodic, format, &data_dir, base, machine).await
}

/// This machine's own use on the store opened directly: the home
/// account's rows and the account a row is stamped with
/// (`call::home_use`). Another account signed in here reaches memory
/// through its host alone.
struct Own {
    rows: AccountScope,
    stamp: Option<Person>,
}

impl Own {
    fn of(machine: &Machine) -> Result<Self> {
        let (rows, stamp) = crate::call::home_use(machine).ok_or_else(|| {
            anyhow!(
                "this machine is signed in to an account that is not its home account: \
                 start Linggen to reach its memory"
            )
        })?;
        Ok(Self { rows, stamp })
    }

    /// Stamp a row this machine writes.
    fn mark(&self, fact: &mut crate::memory::Memory) {
        fact.account_id = self.stamp.as_ref().map(|p| p.id.clone());
        fact.account_name = self.stamp.as_ref().and_then(|p| p.name.clone());
    }

    /// The row `id` when it is this machine's to read.
    async fn row(&self, store: &MemoryStore, id: &str) -> Result<Option<crate::memory::Memory>> {
        Ok(store.get(id).await?.filter(|f| self.rows.admits(f)))
    }
}

/// Does a direct write belong in the staging table without `--episodic`?
/// The same answer the engine gives (`ops::memory::place::resolve_tier`): one add
/// that names no tier, or names episodic, is staged — unless it replaces
/// rows (their tier). A `--stdin` batch carries its own tiers and stays as
/// it was.
fn lands_staged(cmd: &Command) -> bool {
    let Command::Add(a) = cmd else {
        return false;
    };
    let unpinned = matches!(a.tier, None | Some(CliTier::Episodic));
    unpinned && !a.stdin && a.replace_ids.is_empty()
}

/// Verbs the HTTP handlers implement and the direct store path does not
/// (they own sidecars like `.days.json`).
fn only_over_http(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::Days(_)
            | Command::SessionStart(_)
            | Command::RememberDay(_)
            | Command::HarvestDay { .. }
            | Command::Sweep { .. }
            | Command::Stats
            | Command::Chains(_)
            | Command::Issues(_)
            | Command::IssueAdd(_)
            | Command::IssueResolve(_)
            | Command::ApplySchema(_)
    ) || matches!(cmd, Command::List(args) if args.unjudged)
}

async fn run_data_at(
    cmd: Command,
    episodic: bool,
    format: OutputFormat,
    data_dir: &std::path::Path,
    base: Option<String>,
    machine: Machine,
) -> Result<()> {
    // Scan is dispatched by the host, which supplies the local owner identity.
    if matches!(&cmd, Command::Scan(_)) {
        return Err(anyhow!("memory scan requires the host's owner identity"));
    }
    // Export/import are direct-store maintenance ops — never routed through the
    // daemon (bulk local I/O; export must read every row, import bulk-inserts).
    // Handled here so they bypass both the daemon branch and the store match.
    match &cmd {
        Command::Export { .. } | Command::Import { .. } => {
            let own = Own::of(&machine)?;
            let store = open_store(data_dir, episodic)
                .await
                .with_context(|| format!("opening store at {}", data_dir.display()))?;
            return match cmd {
                Command::Export { file } => cmd_export(&store, &file, format, &own).await,
                Command::Import { file } => cmd_import(&store, &file, format, episodic).await,
                _ => unreachable!("matched Export/Import above"),
            };
        }
        _ => {}
    }

    // The verbs only the HTTP handlers implement run on them here, against
    // the store this process opened, when no engine was given.
    let base = match base {
        None if !episodic && only_over_http(&cmd) => {
            Some(crate::hosted::serve_here(data_dir, machine.clone()).await?)
        }
        base => base,
    };
    if !episodic {
        if let Some(base_url) = base {
            return match cmd {
                Command::Add(args) => client::add(&base_url, args, format).await,
                Command::Get { id } => client::get(&base_url, &id, format).await,
                Command::Search(args) => client::search(&base_url, args, format).await,
                Command::List(args) => client::list(&base_url, args, format).await,
                Command::SessionStart(args) => client::session_start(&base_url, args, format).await,
                Command::Edit(args) => client::update(&base_url, args, format).await,
                Command::Delete { id, yes } => client::delete(&base_url, &id, yes, format).await,
                Command::Forget(args) => client::forget(&base_url, args, format).await,
                Command::Days(args) => client::days(&base_url, args, format).await,
                Command::RememberDay(args) => client::remember_day(&base_url, args, format).await,
                Command::Sweep { dry_run } => client::sweep(&base_url, dry_run, format).await,
                Command::HarvestDay { date } => client::harvest_day(&base_url, &date, format).await,
                Command::Stats => client::stats(&base_url, format).await,
                Command::Chains(args) => client::chains(&base_url, args, format).await,
                Command::Issues(args) => client::issues(&base_url, args, format).await,
                Command::IssueAdd(args) => client::issue_add(&base_url, args, format).await,
                Command::IssueResolve(args) => client::issue_resolve(&base_url, args, format).await,
                Command::ApplySchema(args) => client::apply_schema(&base_url, args, format).await,
                Command::Export { .. } | Command::Import { .. } | Command::Scan(_) => {
                    unreachable!("handled above")
                }
            };
        }
    }

    let own = Own::of(&machine)?;
    let episodic = episodic || lands_staged(&cmd);
    let store = open_store(data_dir, episodic)
        .await
        .with_context(|| format!("opening store at {}", data_dir.display()))?;

    match cmd {
        Command::Add(args) => cmd_add(&store, args, format, episodic, &own).await,
        Command::Get { id } => cmd_get(&store, &id, format, &own).await,
        // Default search spans both tables (recall). `store` is the semantic
        // handle here (`!episodic`); reuse it and open episodic alongside.
        Command::Search(args) if !episodic => {
            let episodic = MemoryStore::open_episodic(data_dir)
                .await
                .with_context(|| format!("opening episodic store at {}", data_dir.display()))?;
            let recall = Recall::new(Arc::new(store), Arc::new(episodic));
            cmd_search_recall(&recall, args, format, &own).await
        }
        // `--episodic`: single-table escape hatch (consolidator / debugging).
        Command::Search(args) => cmd_search(&store, args, format, &own).await,
        Command::List(args) => cmd_list(&store, args, format, &own).await,
        Command::Edit(args) => cmd_update(&store, args, format, &own).await,
        Command::Delete { id, yes } => cmd_delete(&store, &id, yes, format, &own).await,
        Command::Forget(args) => cmd_forget(&store, args, format, &own).await,
        // Over HTTP above; `--episodic` has no form of these.
        Command::Days(_)
        | Command::SessionStart(_)
        | Command::RememberDay(_)
        | Command::HarvestDay { .. }
        | Command::Sweep { .. }
        | Command::Stats
        | Command::Chains(_)
        | Command::Issues(_)
        | Command::IssueAdd(_)
        | Command::IssueResolve(_)
        | Command::ApplySchema(_) => Err(anyhow!("this verb has no --episodic form")),
        Command::Export { .. } | Command::Import { .. } | Command::Scan(_) => {
            unreachable!("handled above")
        }
    }
}

// ── Subcommand handlers ─────────────────────────────────────────────────────

/// Heuristic host detection from process env vars. Each host sets a
/// distinctive variable when it launches a shell command, so a tool
/// invoked via `Bash` (`ling-mem add ...`) can infer who is asking.
/// Returns `None` when nothing matches — the row stays host=null
/// rather than getting a misleading label.
pub(crate) fn detect_host() -> Option<String> {
    use std::env;
    if env::var_os("CLAUDECODE").is_some() {
        return Some("claude-code".into());
    }
    if env::var_os("CODEX_HOME").is_some() {
        return Some("codex".into());
    }
    if env::var_os("OPENCLAW_HOME").is_some() {
        return Some("openclaw".into());
    }
    if env::var_os("LINGGEN_AGENT_SESSION").is_some() {
        return Some("linggen".into());
    }
    None
}

async fn cmd_add(
    store: &MemoryStore,
    args: AddArgs,
    format: OutputFormat,
    episodic: bool,
    own: &Own,
) -> Result<()> {
    // Bulk stdin path: always plain insert. Dedup against hundreds of incoming
    // rows would be O(N) searches per call; callers who want dedup for bulk
    // imports should run `analyze-clean` afterwards.
    if args.stdin {
        // A stdin row that carries its own `tier` keeps it; rows without one
        // inherit the `--tier` flag (default `semantic`). `read_stdin_facts`
        // reports which rows omitted the key so we only override those.
        // Episodic-store writes force `tier=Episodic` regardless — the row's
        // table is the source of truth and `tier` must agree.
        let (mut facts, tier_absent) = read_stdin_facts()?;
        // Direct mode writes one table: a row's tier must match it.
        let default_tier: Tier = if episodic {
            Tier::Episodic
        } else {
            args.tier.map(Into::into).unwrap_or(Tier::Semantic)
        };
        for (i, f) in facts.iter_mut().enumerate() {
            if tier_absent[i] || episodic {
                f.tier = default_tier;
            }
            own.mark(f);
        }
        embed_missing(&mut facts)?;
        store.insert(&facts).await?;
        return emit_added(&facts, format);
    }

    let content = args
        .content
        .clone()
        .ok_or_else(|| anyhow!("add: provide content or use --stdin"))?;

    let mut fact = crate::memory::Memory::new(content, args.r#type.into(), args.from.into());
    // Direct mode (no daemon) writes the one table it opened, so the row's
    // tier follows it: `--episodic` pins episodic, else the semantic table's
    // `--tier` (semantic when omitted). The daemon path resolves an omitted
    // tier to episodic.
    fact.tier = if episodic {
        Tier::Episodic
    } else {
        args.tier.map(Into::into).unwrap_or(Tier::Semantic)
    };
    fact.status = args
        .status
        .as_deref()
        .map(str::parse)
        .transpose()?
        .unwrap_or_default();
    fact.outcome = args.outcome.map(Into::into);
    fact.scope = if args.global || fact.tier == Tier::Core {
        None
    } else {
        args.scope.clone().or(args.cwd)
    };
    fact.summary = args.summary;
    fact.indexed = args.indexed;
    fact.occurred_at = args.occurred_at;
    fact.source_session = args.source_session;
    fact.host = args.host.or_else(detect_host);
    own.mark(&mut fact);

    let mut batch = [fact];
    embed_missing(&mut batch)?;
    let [fact] = batch;

    if args.skip_dedup {
        store.insert(std::slice::from_ref(&fact)).await?;
        return emit_added(std::slice::from_ref(&fact), format);
    }

    let outcome = store.insert_with_dedup(fact, &own.rows).await?;
    emit_outcome(&outcome, format)
}

fn emit_added(facts: &[crate::memory::Memory], format: OutputFormat) -> Result<()> {
    match format {
        OutputFormat::Json => {
            for f in facts {
                writeln_ndjson(f)?;
            }
        }
        OutputFormat::Text => {
            for f in facts {
                println!("added {} — {}", f.id, truncate(&f.content, 80));
            }
        }
    }
    Ok(())
}

fn emit_outcome(outcome: &crate::memory::InsertOutcome, format: OutputFormat) -> Result<()> {
    use crate::memory::InsertOutcome;
    match (format, outcome) {
        (OutputFormat::Json, InsertOutcome::Added(f)) => writeln_ndjson(f),
        (OutputFormat::Json, InsertOutcome::Merged { fact, .. }) => writeln_ndjson(fact),
        (OutputFormat::Text, InsertOutcome::Added(f)) => {
            println!("added {} — {}", f.id, truncate(&f.content, 80));
            Ok(())
        }
        (
            OutputFormat::Text,
            InsertOutcome::Merged {
                fact,
                similarity,
                previous_id,
            },
        ) => {
            println!(
                "merged into {} (similarity {:.2}, previous_id {}) — {}",
                fact.id,
                similarity,
                previous_id,
                truncate(&fact.content, 80),
            );
            Ok(())
        }
    }
}

async fn cmd_get(store: &MemoryStore, id: &str, format: OutputFormat, own: &Own) -> Result<()> {
    match own.row(store, id).await? {
        Some(f) => emit_fact(&f, format),
        None => Err(not_found("no fact with that id")),
    }
}

async fn cmd_search(
    store: &MemoryStore,
    args: SearchArgs,
    format: OutputFormat,
    own: &Own,
) -> Result<()> {
    let embedder =
        crate::embed::Embedder::new().context("initializing embedder for search query")?;
    let vec = embedder.embed_query(&args.query)?;
    let results = store
        .hybrid_scored(
            &vec,
            &args.query,
            &args.filters.into_filters(&own.rows)?,
            args.limit,
            args.min_score,
        )
        .await?;
    emit_scored_facts(&results, format)
}

/// Default search: dual-table recall (semantic + episodic). Mirrors
/// [`cmd_search`] but routes through [`Recall`] instead of one store.
async fn cmd_search_recall(
    recall: &Recall,
    args: SearchArgs,
    format: OutputFormat,
    own: &Own,
) -> Result<()> {
    let embedder =
        crate::embed::Embedder::new().context("initializing embedder for search query")?;
    let vec = embedder.embed_query(&args.query)?;
    let results = recall
        .query(
            &vec,
            &args.query,
            &args.filters.into_filters(&own.rows)?,
            args.limit,
            args.min_score,
        )
        .await?;
    emit_scored_facts(&results, format)
}

/// Emit scored search hits, attaching the cosine similarity to each row.
/// JSON output adds a `score` field; text output prefixes the score so
/// users can eyeball relevance without parsing JSON.
fn emit_scored_facts(scored: &[crate::memory::Hit], format: OutputFormat) -> Result<()> {
    // JSON exposes `score` (cosine), `hybrid_score` (the shown, weighted
    // [0,1] relevance the rows are ordered by), `raw_hybrid` and
    // `scope_weight`; text leads with the raw cosine for at-a-glance
    // similarity.
    match format {
        OutputFormat::Json => {
            for h in scored {
                let mut v = serde_json::to_value(&h.memory)
                    .context("serializing fact to JSON for scored search output")?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("score".into(), serde_json::json!(h.cosine));
                    obj.insert("hybrid_score".into(), serde_json::json!(h.shown()));
                    obj.insert("raw_hybrid".into(), serde_json::json!(h.hybrid));
                    obj.insert("scope_weight".into(), serde_json::json!(h.weight));
                }
                let line = serde_json::to_string(&v).context("encoding scored fact JSON")?;
                println!("{line}");
            }
        }
        OutputFormat::Text => {
            for h in scored {
                println!(
                    "{:.2} {} [{}] {}",
                    h.cosine,
                    h.memory.id,
                    h.memory.r#type,
                    truncate(&h.memory.content, 120)
                );
            }
        }
    }
    Ok(())
}

/// Embed `content` into `vector` for every fact missing a vector but
/// carrying content. Zero cost when every fact already has a vector
/// (e.g. stdin NDJSON from a prior embedding pipeline). Batches all
/// missing-vector facts into a single model call.
fn embed_missing(facts: &mut [crate::memory::Memory]) -> Result<()> {
    let idxs: Vec<usize> = facts
        .iter()
        .enumerate()
        .filter(|(_, f)| f.vector.is_none() && !f.content.trim().is_empty())
        .map(|(i, _)| i)
        .collect();

    if idxs.is_empty() {
        return Ok(());
    }

    let embedder = crate::embed::Embedder::new()
        .context("initializing embedder to populate missing vectors")?;
    let texts: Vec<String> = idxs.iter().map(|&i| facts[i].content.clone()).collect();
    let vectors = embedder.embed_many(&texts)?;

    for (idx, vec) in idxs.into_iter().zip(vectors) {
        facts[idx].vector = Some(vec);
    }
    Ok(())
}

async fn cmd_list(
    store: &MemoryStore,
    args: ListArgs,
    format: OutputFormat,
    own: &Own,
) -> Result<()> {
    if args.unjudged {
        return Err(anyhow!(
            "--unjudged has no --episodic form: it reads the day records"
        ));
    }
    let filters = args.filters.into_filters(&own.rows)?;
    let results = store
        .list(&filters, args.sort.into(), args.limit, args.offset)
        .await?;
    emit_facts(&results, format)
}

async fn cmd_update(
    store: &MemoryStore,
    args: UpdateArgs,
    format: OutputFormat,
    own: &Own,
) -> Result<()> {
    if own.row(store, &args.id).await?.is_none() {
        return Err(not_found("no fact with that id"));
    }
    let outcome_patch = match (args.outcome, args.clear_outcome) {
        (Some(o), _) => Some(Some(o.into())),
        (None, true) => Some(None),
        (None, false) => None,
    };
    let scope_patch = match (args.scope, args.clear_scope) {
        (Some(v), _) => Some(Some(v)),
        (None, true) => Some(None),
        (None, false) => None,
    };

    let summary_patch = match (args.summary, args.clear_summary) {
        (Some(h), _) => Some(Some(h)),
        (None, true) => Some(None),
        (None, false) => None,
    };
    let patch = MemoryPatch {
        content: args.content,
        summary: summary_patch,
        indexed: args.indexed,
        r#type: args.r#type.map(Into::into),
        tier: args.tier.map(Into::into),
        status: args.status.as_deref().map(str::parse).transpose()?,
        origin: args.from.map(Into::into),
        outcome: outcome_patch,
        scope: scope_patch,
        ..Default::default()
    };

    match store.update(&args.id, &patch).await? {
        Some(f) => emit_fact(&f, format),
        None => Err(not_found("no fact with that id")),
    }
}

async fn cmd_delete(
    store: &MemoryStore,
    id: &str,
    yes: bool,
    format: OutputFormat,
    own: &Own,
) -> Result<()> {
    if !yes {
        return Err(anyhow!(
            "refusing to delete without --yes (scripted calls must pass the flag)"
        ));
    }
    let removed = own.row(store, id).await?.is_some() && store.delete(id).await?;
    match format {
        OutputFormat::Json => writeln_ndjson(&serde_json::json!({
            "id": id,
            "removed": removed,
        })),
        OutputFormat::Text => {
            println!("{} {}", if removed { "deleted" } else { "not found" }, id);
            Ok(())
        }
    }
}

async fn cmd_forget(
    store: &MemoryStore,
    args: ForgetArgs,
    format: OutputFormat,
    own: &Own,
) -> Result<()> {
    if !args.yes {
        return Err(anyhow!(
            "refusing to forget without --yes (bulk delete requires explicit confirmation)"
        ));
    }
    let filters = args.filters.into_filters(&own.rows)?;
    let removed = store.forget(&filters).await?;
    match format {
        OutputFormat::Json => writeln_ndjson(&serde_json::json!({ "removed": removed })),
        OutputFormat::Text => {
            println!("forgot {removed} fact(s)");
            Ok(())
        }
    }
}

// `cmd_evict` and `cmd_init` were removed in v0.7.1:
//   * `evict --before <ts>` — replaced by `forget --older-than <dur>
//     --episodic --yes`, which subsumes the past-TTL decay sweep into
//     the existing bulk-delete verb.
//   * `init` — the engine no longer reads `identity.md` / `style.md`
//     since the 2026-05-20 core-tier cutover (rows live in LanceDB
//     with `tier=core`). The data directory is auto-created on the
//     first write, so a stand-alone seed step is dead weight.
// Session-scanning utilities (`collect` / `extract`) live in the host
// plugin's scan scripts; the daemon stays focused on the memory store.

// ── I/O helpers ─────────────────────────────────────────────────────────────

/// Parse NDJSON memories from stdin. Returns the memories plus a parallel
/// `tier_absent` mask: `true` where the source JSON object had no `tier`
/// key, so the caller can apply the `--tier` default only to those rows
/// (a row that names its own tier wins over the flag).
fn read_stdin_facts() -> Result<(Vec<crate::memory::Memory>, Vec<bool>)> {
    read_facts(std::io::stdin().lock(), "stdin")
}

/// Parse newline-delimited JSON facts from any reader. Returns the parsed
/// facts plus a parallel `tier_absent` mask (rows that omitted the `tier`
/// key, so callers can default only those). `src` names the source for
/// error context ("stdin" or a file path).
fn read_facts<R: BufRead>(reader: R, src: &str) -> Result<(Vec<crate::memory::Memory>, Vec<bool>)> {
    let mut out = Vec::new();
    let mut tier_absent = Vec::new();
    for (i, line) in reader.lines().enumerate() {
        let line = line.with_context(|| format!("reading {src} line {}", i + 1))?;
        if line.trim().is_empty() {
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(&line)
            .with_context(|| format!("parsing JSON on {src} line {}", i + 1))?;
        let has_tier = value.get("tier").is_some();
        let fact: crate::memory::Memory = serde_json::from_value(value)
            .with_context(|| format!("parsing JSON on {src} line {}", i + 1))?;
        out.push(fact);
        tier_absent.push(!has_tier);
    }
    Ok((out, tier_absent))
}

async fn cmd_export(
    store: &MemoryStore,
    file: &str,
    _format: OutputFormat,
    own: &Own,
) -> Result<()> {
    // No filter, no limit cap: dump every row of this machine's home
    // account. `list` fetches all matching rows before sorting, so
    // usize::MAX returns them all.
    let mut facts = store
        .list(
            &Filters::of(own.rows.clone()),
            SortOrder::Newest,
            usize::MAX,
            0,
        )
        .await?;
    // Strip embeddings — they bloat the dump ~1024 floats/row and are
    // re-derived from `content` on import.
    for f in &mut facts {
        f.vector = None;
    }

    let mut out: Box<dyn Write> = if file == "-" {
        Box::new(std::io::stdout().lock())
    } else {
        Box::new(std::io::BufWriter::new(
            std::fs::File::create(file).with_context(|| format!("creating export file {file}"))?,
        ))
    };
    for f in &facts {
        serde_json::to_writer(&mut out, f).context("serializing fact to JSON")?;
        out.write_all(b"\n").context("writing newline")?;
    }
    out.flush().context("flushing export output")?;

    // Summary to stderr so stdout stays clean NDJSON when file == "-".
    let dest = if file == "-" {
        String::new()
    } else {
        format!(" to {file}")
    };
    eprintln!("exported {} facts{dest}", facts.len());
    Ok(())
}

async fn cmd_import(
    store: &MemoryStore,
    file: &str,
    format: OutputFormat,
    episodic: bool,
) -> Result<()> {
    let (mut facts, tier_absent) = if file == "-" {
        read_facts(std::io::stdin().lock(), "stdin")?
    } else {
        let f = std::fs::File::open(file).with_context(|| format!("opening import file {file}"))?;
        read_facts(std::io::BufReader::new(f), file)?
    };

    // Rows that omitted `tier` inherit the target table's default; an
    // episodic-store import pins `tier=Episodic` (the table is the source of
    // truth). Mirrors the `add --stdin` path.
    let default_tier: Tier = if episodic {
        Tier::Episodic
    } else {
        Tier::Semantic
    };
    for (i, f) in facts.iter_mut().enumerate() {
        if tier_absent[i] || episodic {
            f.tier = default_tier;
        }
    }

    embed_missing(&mut facts)?;
    let n = store.insert(&facts).await?;
    match format {
        OutputFormat::Json => {
            for f in &facts {
                writeln_ndjson(f)?;
            }
        }
        OutputFormat::Text => eprintln!("imported {n} facts"),
    }
    Ok(())
}

fn emit_facts(facts: &[crate::memory::Memory], format: OutputFormat) -> Result<()> {
    match format {
        OutputFormat::Json => {
            for f in facts {
                writeln_ndjson(f)?;
            }
        }
        OutputFormat::Text => {
            for f in facts {
                println!("{} [{}] {}", f.id, f.r#type, truncate(&f.content, 120));
            }
        }
    }
    Ok(())
}

fn emit_fact(fact: &crate::memory::Memory, format: OutputFormat) -> Result<()> {
    match format {
        OutputFormat::Json => writeln_ndjson(fact),
        OutputFormat::Text => {
            println!("id:         {}", fact.id);
            println!("type:       {}", fact.r#type);
            println!("from:       {}", fact.origin);
            println!("tier:       {}", fact.tier);
            if let Some(o) = fact.outcome {
                println!("outcome:    {o}");
            }
            if let Some(scope) = &fact.scope {
                println!("scope:      {scope}");
            }
            if let Some(summary) = &fact.summary {
                println!("summary:    {summary}");
            }
            if fact.indexed {
                println!("indexed:    yes");
            }
            println!("created_at: {}", fact.created_at.to_rfc3339());
            if let Some(t) = fact.occurred_at {
                println!("occurred:   {}", t.to_rfc3339());
            }
            if let Some(s) = &fact.source_session {
                println!("session:    {s}");
            }
            println!();
            println!("{}", fact.content);
            Ok(())
        }
    }
}

fn writeln_ndjson<T: serde::Serialize>(value: &T) -> Result<()> {
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    serde_json::to_writer(&mut lock, value).context("writing JSON to stdout")?;
    lock.write_all(b"\n").context("writing newline to stdout")?;
    Ok(())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

fn not_found(msg: &str) -> anyhow::Error {
    // Tagged error so main() can render a useful JSON code on stderr.
    NotFound(msg.to_string()).into()
}

/// Sentinel error type that `main` inspects to decide the exit code /
/// `code` field for JSON error output.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct NotFound(String);

/// Classify an error for structured CLI output.
pub fn error_code(err: &anyhow::Error) -> &'static str {
    if err.downcast_ref::<NotFound>().is_some() {
        "NOT_FOUND"
    } else {
        "ERROR"
    }
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// An older runbook's `remember-day --promoted K` still parses; the
    /// number is read by no one (the store counts promotions).
    #[test]
    fn an_older_remember_day_promoted_flag_is_accepted() {
        let cli = Cli::try_parse_from([
            "ling mem",
            "remember-day",
            "2026-11-01",
            "--judged",
            "4",
            "--promoted",
            "3",
        ]);
        assert!(matches!(
            cli.map(|c| c.cmd),
            Ok(Command::RememberDay(RememberDayArgs { judged: 4, .. }))
        ));
    }

    /// With the engine down an add lands where the engine would put it.
    #[test]
    fn a_direct_add_is_staged_as_the_engine_would_stage_it() {
        let staged = |args: &[&str]| {
            let argv = ["ling mem"].iter().chain(args.iter());
            lands_staged(&Cli::parse_from(argv).cmd)
        };
        assert!(staged(&["add", "a note"]));
        assert!(staged(&["add", "a note", "--tier", "episodic"]));
        assert!(!staged(&["add", "a rule", "--tier", "semantic"]));
        assert!(!staged(&["add", "who they are", "--tier", "core"]));
        assert!(staged(&["add", "a standing rule", "--indexed"]));
        assert!(!staged(&["add", "a merge", "--replace", "abc"]));
        assert!(!staged(&["add", "--stdin"]));
        assert!(!staged(&["list"]));
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("abcdefghij", 5), "abcd…");
    }

    #[test]
    fn filter_args_into_filters_preserves_fields() {
        let fa = FilterArgs {
            apps: vec!["dj".into()],
            indexed: Some(true),
            source_session: Some("sess-1".into()),
            types: vec![CliMemoryType::Fixed, CliMemoryType::Tried],
            tier: Some(CliTier::Core),
            status: None,
            from: Some(CliOrigin::User),
            outcome: Some(CliOutcome::Positive),
            since: None,
            until: None,
            older_than: None,
            day: None,
            scope_root: None,
            include_expired: false,
            superseded_by: None,
        };
        let filters = fa.into_filters(&AccountScope::Home(None)).unwrap();
        assert_eq!(filters.apps, vec!["dj".to_string()]);
        assert_eq!(filters.indexed, Some(true));
        assert_eq!(filters.source_session.as_deref(), Some("sess-1"));
        assert_eq!(filters.types.len(), 2);
        assert_eq!(filters.tier, Some(Tier::Core));
        assert_eq!(filters.origin, Some(Origin::User));
        assert_eq!(filters.outcome, Some(Outcome::Positive));
    }

    /// A duration ending in a multi-byte character is refused, not a panic.
    #[test]
    fn a_duration_with_a_multibyte_unit_is_refused() {
        assert!(parse_duration_to_cutoff("30天").is_err());
        assert!(parse_duration_to_cutoff("é").is_err());
        assert!(parse_duration_to_cutoff("30d").is_ok());
    }

    #[test]
    fn filter_args_default_tier_is_none() {
        // Omitting `--tier` leaves the filter unconstrained — `into_filters`
        // must not coerce a default tier (that would hide semantic rows).
        let filters = FilterArgs::default()
            .into_filters(&AccountScope::Home(None))
            .unwrap();
        assert_eq!(filters.tier, None);
    }

    /// With no engine to talk to, a verb only the HTTP handlers implement
    /// still runs: on those handlers, served by this process over the store
    /// it opened.
    #[tokio::test]
    async fn a_handler_only_verb_runs_without_an_engine() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_string_lossy().to_string();
        for verb in ["stats", "days", "issues"] {
            let cli = Cli::parse_from(["ling mem", "--data-dir", &data_dir, verb]);
            run_data(cli, None, Machine::default())
                .await
                .unwrap_or_else(|e| panic!("{verb}: {e:#}"));
        }
    }
}
