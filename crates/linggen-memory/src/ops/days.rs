//! The day-state sidecar, `<data_dir>/memory/.days.json`, and local-day
//! attribution: a row belongs to the local calendar day of its
//! `effective_timestamp()`. The `days` verbs (`days`, `remember_day`,
//! `harvest_day`, `sweep`) are here too; `http::days` only adapts them.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::expiry::{self, Verdict};
use crate::memory::{AccountScope, Filters, Memory as Row, SortOrder};
use crate::ops::memory::dto::AccountScopeDTO;
use crate::ops::notes;
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The maximum number of episodic rows handed to one dream turn.
const DREAM_PAGE_SIZE: usize = 25;

/// One day's dream record. Counts accumulate across re-remembers of the
/// same day (late-arriving rows re-pend a day; a follow-up pass adds to
/// the totals rather than overwriting them).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DayRecord {
    /// When a harvest (session backfill) pass last covered this day.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub harvested_at: Option<DateTime<Utc>>,
    /// When a remember pass last judged this day's rows. The judged set
    /// is exactly the rows with `created_at < remembered_at`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub remembered_at: Option<DateTime<Utc>>,
    /// Total rows judged across all remember passes.
    #[serde(default)]
    pub judged: u32,
    /// Total rows evicted by the forget sweep.
    #[serde(default)]
    pub forgotten: u32,
    /// Checkpointed ids since the last complete pass. Do not advance the
    /// sweep boundary until the whole day is covered.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) judged_ids: BTreeSet<String>,
    /// The ids handed out on the open page, durable across retries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    page_ids: Vec<String>,
    /// A page is open (its rows may all have been promoted away since).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    opened: bool,
    /// The number of the open (or last) page; `done` names it to close it.
    #[serde(default, skip_serializing_if = "is_zero")]
    page_no: u32,
    /// Rows whose last write was upkeep's own: judged, whatever their clock
    /// says (see [`mark_kept`]). Which day a mark lies under means nothing —
    /// a row's day moves with its edits — so it is read over all days
    /// ([`DaysState::kept`]). On disk under its first name.
    #[serde(default, rename = "moved_ids", skip_serializing_if = "BTreeSet::is_empty")]
    kept_ids: BTreeSet<String>,
    /// Life notes the dream left out of every fact, each with its reason
    /// (`ops::notes`). A note's goes with the note.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dropped: BTreeMap<String, String>,
    /// How often the open page was refused for notes nothing was said of.
    #[serde(default, skip_serializing_if = "is_zero")]
    asked: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl DayRecord {
    /// Asked of the record of the row's own day ([`day_of`]), with the marks
    /// of all days ([`DaysState::kept`]).
    pub(crate) fn has_judged(&self, row: &Row, kept: &BTreeSet<String>) -> bool {
        self.is_sweepable(row, kept) || self.judged_ids.contains(&row.id)
    }

    /// Judged and past the day's pass: what the forget sweep may look at.
    /// A row checkpointed in a page of a day not yet stamped is judged but
    /// not sweepable — nothing of a day goes while its pass is open — except
    /// a row upkeep itself wrote last, which is sweepable by its own say.
    fn is_sweepable(&self, row: &Row, kept: &BTreeSet<String>) -> bool {
        self.remembered_at.is_some_and(|at| row.activity_timestamp() < at) || kept.contains(&row.id)
    }

    /// The record as a reply shows it, with the day's promoted count.
    fn view(&self, promoted: u32) -> Value {
        let mut v = json!(self);
        v["promoted"] = json!(promoted);
        v
    }
}

/// The day a short-term row belongs to, for the dream, the sweep and the
/// calendar alike: the day of its [`expiry::day_clock`], so an edited row is today's
/// and is judged with today's rows. (The `day` filter's SQL says the same:
/// `Filters::since`.)
fn day_of(row: &Row) -> String {
    local_day(expiry::day_clock(row))
}

/// The one rule for what a dream promoted: a long-term row about a day
/// (its `occurred_at`, carried from the staged row) written on a later
/// day — only a promotion is written about a day after it ended. Returns
/// that day. Counted from the store, never from what a caller says.
fn promoted_for(row: &Row) -> Option<String> {
    let day = local_day(row.effective_timestamp());
    (local_day(row.created_at) > day).then_some(day)
}

/// How many rows the store holds that were promoted for `day`.
async fn promoted_on(state: &Memory, day: &str, whose: &AccountScope) -> Result<u32, MemError> {
    let rows = state
        .store
        .list(
            &Filters::of(whose.clone()),
            SortOrder::Oldest,
            usize::MAX,
            0,
        )
        .await?;
    Ok(rows
        .iter()
        .filter(|row| promoted_for(row).as_deref() == Some(day))
        .count() as u32)
}

/// Upkeep wrote this short-term row: the dream moved it down from long-term
/// or edited it, or the sweep gave it one more period. The write moved its
/// clock to now, so without a mark its new day is pending and the dream is
/// handed the row again, every night. Marked, it is judged and sweepable
/// until someone else edits it ([`unmark_kept`]) or the sweep removes it.
pub(crate) async fn mark_kept(data_dir: &Path, rows: &[&Row]) -> Result<(), MemError> {
    if rows.is_empty() {
        return Ok(());
    }
    modify(data_dir, |days_state| {
        for row in rows {
            let rec = days_state.days.entry(day_of(row)).or_default();
            rec.kept_ids.insert(row.id.clone());
        }
    })
    .await
}

/// Someone changed what the row says or whether it is settled: it is to be
/// judged once more.
pub(crate) async fn unmark_kept(data_dir: &Path, id: &str) -> Result<(), MemError> {
    if !load(data_dir).await.kept().contains(id) {
        return Ok(());
    }
    modify(data_dir, |days_state| days_state.drop_kept(id)).await
}

/// The `.days.json` sidecar — `{"days": {"YYYY-MM-DD": record}}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaysState {
    #[serde(default)]
    pub days: BTreeMap<String, DayRecord>,
}

impl DaysState {
    /// The rows marked by [`mark_kept`], over all days.
    pub(crate) fn kept(&self) -> BTreeSet<String> {
        self.days.values().flat_map(|rec| rec.kept_ids.iter().cloned()).collect()
    }

    fn drop_kept(&mut self, id: &str) {
        for rec in self.days.values_mut() {
            rec.kept_ids.remove(id);
            rec.dropped.remove(id);
        }
    }
}

pub(crate) fn days_path(data_dir: &Path) -> PathBuf {
    data_dir.join("memory").join(".days.json")
}

/// Read-or-default, mirroring `config::load` — a missing/corrupt file
/// never blocks the store.
pub(crate) async fn load(data_dir: &Path) -> DaysState {
    let Ok(bytes) = tokio::fs::read(days_path(data_dir)).await else {
        return DaysState::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// The one lock around every change to `.days.json`. Its writers:
/// `remember_day`, `harvest_day` and the sweep's forgotten counts, each a
/// read-change-save through [`modify`]; and a replica's pull, which
/// replaces the file with the primary's copy under [`lock`].
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn lock() -> tokio::sync::MutexGuard<'static, ()> {
    LOCK.lock().await
}

/// Read, change and save `.days.json` under [`lock`].
async fn modify<R>(data_dir: &Path, f: impl FnOnce(&mut DaysState) -> R) -> Result<R, MemError> {
    let _guard = lock().await;
    let mut state = load(data_dir).await;
    let out = f(&mut state);
    save(data_dir, &state)
        .await
        .map_err(|e| MemError::internal(anyhow::anyhow!(e)))?;
    Ok(out)
}

async fn save(data_dir: &Path, state: &DaysState) -> Result<(), std::io::Error> {
    let path = days_path(data_dir);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(state).expect("DaysState serializes");
    tokio::fs::write(&tmp, bytes).await?;
    tokio::fs::rename(tmp, path).await?;
    Ok(())
}

/// Local calendar day of a UTC instant, as the canonical `YYYY-MM-DD` key.
pub(crate) fn local_day(ts: DateTime<Utc>) -> String {
    ts.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

pub(crate) fn today_local() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// Parse a `YYYY-MM-DD` day key, rejecting anything else.
pub(crate) fn parse_day(s: &str) -> Result<NaiveDate, MemError> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map_err(|_| MemError::bad_request(format!("invalid day {s:?}: expected YYYY-MM-DD")))
}

/// A day as the one spelling every sidecar keys on (`2026-1-5` →
/// `2026-01-05`); a string that is not a date is refused. Every verb that
/// takes a day and looks it up or stores it goes through here.
pub(crate) fn day_key(s: &str) -> Result<String, MemError> {
    Ok(parse_day(s)?.format("%Y-%m-%d").to_string())
}

/// UTC bounds `[start, end)` of a local calendar day. DST folds/gaps
/// resolve to the earliest valid instant.
pub(crate) fn local_day_bounds(day: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    let start_naive = day.and_hms_opt(0, 0, 0).expect("midnight exists");
    let end_naive = (day + chrono::Days::new(1))
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists");
    let to_utc = |naive| {
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|dt| dt.with_timezone(&Utc))
            // A DST gap at midnight (rare, but real in some zones):
            // fall back to interpreting the naive time as UTC.
            .unwrap_or_else(|| DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
    };
    (to_utc(start_naive), to_utc(end_naive))
}

/// Pull every episodic row of `whose`. Episodic is bounded by design
/// (per-turn staging drained by the pipeline), so a full scan per
/// rollup/sweep is cheap — same pattern `forget` uses for origin-filtered
/// deletes.
async fn all_episodic(state: &Memory, whose: &AccountScope) -> Result<Vec<Row>, MemError> {
    Ok(state
        .episodic
        .list(
            &Filters::of(whose.clone()),
            SortOrder::Oldest,
            usize::MAX,
            0,
        )
        .await?)
}

// ── days (rollup) ───────────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
pub struct DaysRequest {
    /// Only days that need a dream pass (past day, unjudged rows),
    /// oldest first — the dream mission's worklist shape.
    /// `pending_only` is the pre-flags spelling, kept as an alias.
    #[serde(default, alias = "pending_only")]
    pub undreamed_only: bool,
    /// Inclusive `YYYY-MM-DD` bounds on the returned days. Omit for all
    /// days that carry any data.
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    /// The day records are the home account's upkeep: the fitted scope
    /// is the home account's rows.
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
}

#[derive(Debug, Default)]
struct DayLive {
    rows: usize,
    unjudged: usize,
    past_ttl: usize,
}

/// Per-day pipeline flags, aligned 1:1 with the user-facing verbs:
/// `scanned` — a scan (session backfill) walked this day's logs;
/// `dreamed` — a remember pass judged the day and nothing new arrived
/// since (late rows clear the flag and the day rejoins the worklist).
/// Sweep is invisible mechanics: a forgotten day stays `dreamed`.
fn day_flags(live: &DayLive, rec: Option<&DayRecord>) -> (bool, bool) {
    let scanned = rec.and_then(|r| r.harvested_at).is_some();
    let dreamed = rec.and_then(|r| r.remembered_at).is_some() && live.unjudged == 0;
    (scanned, dreamed)
}

/// A past day with rows awaiting judgment — the dream worklist test.
fn undreamed(date: &str, today: &str, live: &DayLive) -> bool {
    date < today && live.unjudged > 0
}

pub(in crate::ops) async fn days(state: &Memory, req: DaysRequest) -> Result<Value, MemError> {
    let whose = req.scope.scope();
    let from = req.from.as_deref().map(parse_day).transpose()?;
    let to = req.to.as_deref().map(parse_day).transpose()?;

    let days_state = load(&state.data_dir).await;
    let cfg = crate::ops::config::load(&state.data_dir).await;
    let now = Utc::now();

    // Rows per local day across BOTH tables — which days hold rows at
    // all. Feeds the console calendar's "rows ▸" jump; kept OUT of the
    // dream-pipeline `days` union below so a semantic row from May never
    // creates a phantom scan/dream worklist day. Counted on the clock the
    // `day` list filter matches (long-term: occurred_at ?? created_at;
    // short-term: `day_of`), so the jump lands on exactly this many rows.
    let mut row_days: BTreeMap<String, u32> = BTreeMap::new();
    let mut promoted: BTreeMap<String, u32> = BTreeMap::new();
    for row in state
        .store
        .list(
            &Filters::of(whose.clone()),
            SortOrder::Oldest,
            usize::MAX,
            0,
        )
        .await?
    {
        *row_days
            .entry(local_day(row.effective_timestamp()))
            .or_default() += 1;
        if let Some(day) = promoted_for(&row) {
            *promoted.entry(day).or_default() += 1;
        }
    }

    // Bucket live episodic rows per local day.
    let kept = days_state.kept();
    let unrecorded = DayRecord::default();
    let mut live: BTreeMap<String, DayLive> = BTreeMap::new();
    for row in all_episodic(state, &whose).await? {
        let day = day_of(&row);
        *row_days.entry(day.clone()).or_default() += 1;
        let judged = days_state.days.get(&day).unwrap_or(&unrecorded).has_judged(&row, &kept);
        let bucket = live.entry(day).or_default();
        bucket.rows += 1;
        if !judged && !crate::ops::memory::settle::unsettled(&row) {
            bucket.unjudged += 1;
        }
        if expiry::expired(&row, now, cfg.episodic_ttl_days) {
            bucket.past_ttl += 1;
        }
    }

    // Union of days with live rows and days with stored records.
    let mut dates: Vec<String> = live.keys().chain(days_state.days.keys()).cloned().collect();
    dates.sort();
    dates.dedup();

    let today = today_local();
    let mut out = Vec::new();
    // "First day the user's next verb applies to" plus summary counts —
    // computed over ALL past days (today can't be scanned/dreamed yet),
    // deliberately ignoring the from/to window and the worklist filter,
    // so status surfaces get the global truth.
    let mut first_unscanned: Option<String> = None;
    let mut first_undreamed: Option<String> = None;
    let mut total_days = 0u32;
    let mut scanned_days = 0u32;
    let mut dreamed_days = 0u32;
    for date in dates {
        let empty = DayLive::default();
        let l = live.get(&date).unwrap_or(&empty);
        let rec = days_state.days.get(&date);
        let (scanned, dreamed) = day_flags(l, rec);
        if date.as_str() < today.as_str() {
            total_days += 1;
            if scanned {
                scanned_days += 1;
            } else if first_unscanned.is_none() {
                first_unscanned = Some(date.clone());
            }
            if dreamed {
                dreamed_days += 1;
            }
            if undreamed(&date, &today, l) && first_undreamed.is_none() {
                first_undreamed = Some(date.clone());
            }
        }
        if let Some(f) = from {
            if parse_day(&date).map(|d| d < f).unwrap_or(false) {
                continue;
            }
        }
        if let Some(t) = to {
            if parse_day(&date).map(|d| d > t).unwrap_or(false) {
                continue;
            }
        }
        if req.undreamed_only && !undreamed(&date, &today, l) {
            continue;
        }
        out.push(json!({
            "date": date,
            "scanned": scanned,
            "dreamed": dreamed,
            "rows": l.rows,
            "unjudged": l.unjudged,
            "past_ttl": l.past_ttl,
            "harvested_at": rec.and_then(|r| r.harvested_at),
            "remembered_at": rec.and_then(|r| r.remembered_at),
            "judged": rec.map(|r| r.judged).unwrap_or(0),
            "promoted": promoted.get(&date).copied().unwrap_or(0),
            "forgotten": rec.map(|r| r.forgotten).unwrap_or(0),
        }));
    }

    // The old rows to check ride along so one `days` call feeds every
    // "is memory upkeep due?" surface (recall footer, dream status).
    let open_issues = crate::ops::chains::to_check(state, whose).await?;

    Ok(json!({
        "today": today,
        "ttl_days": cfg.episodic_ttl_days,
        "open_issues": open_issues,
        "first_unscanned": first_unscanned,
        "first_undreamed": first_undreamed,
        "total_days": total_days,
        "scanned_days": scanned_days,
        "dreamed_days": dreamed_days,
        "row_days": row_days,
        "days": out,
    }))
}

// ── remember_day (stamp) ────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
pub struct RememberDayRequest {
    /// Local calendar day, `YYYY-MM-DD`.
    pub date: String,
    /// Rows judged in this pass. Accumulates onto the day's total.
    #[serde(default)]
    pub judged: u32,
    /// Also stamp `harvested_at` — set by a harvest (session backfill)
    /// pass that covered this day.
    #[serde(default)]
    pub harvested: bool,
    /// One bounded page of the day instead of a whole-day stamp.
    #[serde(default)]
    pub page: Option<PageStep>,
    /// With `page: done`, the `page_no` its `open` handed out: only that
    /// page is closed. Older callers send none and close the open page.
    #[serde(default)]
    pub page_no: Option<u32>,
    /// With `page: done`: the life notes left out of every fact, and why.
    #[serde(default, deserialize_with = "notes::list_or_text")]
    pub dropped: Vec<notes::Dropped>,
    // `promoted` and `holder` from older callers are read by no one: the
    // promoted count is the store's (`promoted_for`), and there is no lease.
    /// The rows the pass judges: the fitted scope (the home account's).
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
}

pub(in crate::ops) async fn remember_day(
    state: &Memory,
    req: RememberDayRequest,
) -> Result<Value, MemError> {
    let whose = req.scope.scope();
    let key = day_key(&req.date)?;
    let today = today_local();
    if key >= today {
        return Err(MemError::bad_request(format!(
            "day {key} is not over yet — only past local days can be remembered"
        )));
    }

    if let Some(step) = req.page {
        return remember_page(state, &key, step, req.page_no, &req.dropped, &whose).await;
    }
    // A whole-day stamp (a hand stamp that skips a day) does not know what
    // its caller read: it covers every row filed before this call. The
    // dream itself goes by pages, whose stamp covers only rows it read.
    let boundary = Utc::now();
    let promoted = promoted_on(state, &key, &whose).await?;
    modify(&state.data_dir, |days_state| {
        let rec = days_state.days.entry(key.clone()).or_default();
        // It supersedes any unfinished pages. It never moves back.
        rec.opened = false;
        rec.page_ids.clear();
        rec.judged_ids.clear();
        rec.remembered_at = Some(
            rec.remembered_at
                .map_or(boundary, |prev| prev.max(boundary)),
        );
        rec.judged = rec.judged.saturating_add(req.judged);
        if req.harvested {
            rec.harvested_at = Some(Utc::now());
        }
        json!({ "date": key, "record": rec.view(promoted) })
    })
    .await
}

/// The two steps of a dream page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageStep {
    /// Hand out the open page, or the next one if none is open.
    Open,
    /// Every row of the open page was judged.
    Done,
}

/// The open page's ids are kept in the day's record until it is done, so a
/// run that stops mid-page resumes on the same rows and a count alone never
/// claims coverage. The page size is `DREAM_PAGE_SIZE`, decided here only.
///
/// THE judged boundary: `done` marks judged only the ids its page handed
/// out, and the day is stamped only by a call whose own read of the day
/// found every row judged, at an instant taken before that read. So a row
/// filed after a page was handed out is never marked judged by it — whoever
/// calls, and however many executors page the day at once (no lease).
async fn remember_page(
    state: &Memory,
    key: &str,
    step: PageStep,
    page_no: Option<u32>,
    dropped: &[notes::Dropped],
    whose: &AccountScope,
) -> Result<Value, MemError> {
    let _guard = lock().await;
    // Taken before the rows are read: a row filed after it is not among
    // them, so the stamp below never covers it.
    let boundary = Utc::now();
    let mut days = load(&state.data_dir).await;
    let kept = days.kept();
    let rec = days.days.entry(key.to_owned()).or_default();
    let rows: Vec<_> = all_episodic(state, whose)
        .await?
        .into_iter()
        .filter(|row| day_of(row) == key && !crate::ops::memory::settle::unsettled(row))
        .collect();
    let live = |id: &String| rows.iter().any(|row| &row.id == id);
    // A row promoted (or removed) since its page opened is gone; it is
    // neither owed in the acknowledgement nor handed out again.
    rec.page_ids.retain(|id| live(id));

    // `done` closes the page its caller was handed and nothing else: a page
    // another executor already closed, or one opened since, is left alone.
    let mut closes = step == PageStep::Done && rec.opened && page_no.is_none_or(|n| n == rec.page_no);
    let on_page = |rec: &DayRecord| rows.iter().filter(|row| rec.page_ids.contains(&row.id)).collect::<Vec<_>>();
    let mut owed = Vec::new();
    let mut left_out = BTreeMap::new();
    if closes {
        match notes::settle(on_page(rec).into_iter(), dropped, rec.asked) {
            notes::Settled::All(reasons) => left_out = reasons,
            notes::Settled::Owed(ids) => (closes, owed) = (false, ids),
        }
        rec.asked = if closes { 0 } else { rec.asked + 1 };
        rec.dropped.extend(left_out.clone());
    }
    if closes {
        rec.judged = rec.judged.saturating_add(rec.page_ids.len() as u32);
        rec.judged_ids.extend(rec.page_ids.drain(..));
        rec.opened = false;
    }

    let remaining = rows.iter().filter(|row| !rec.has_judged(row, &kept)).count();
    let done = remaining == 0 && !rec.opened;
    if done && (rec.remembered_at.is_none() || !rec.judged_ids.is_empty()) {
        // Stamped once: every row read here was written before `boundary`.
        rec.remembered_at = Some(
            rec.remembered_at
                .map_or(boundary, |prev| prev.max(boundary)),
        );
        rec.judged_ids.clear();
    } else if step == PageStep::Open && !rec.opened && remaining > 0 {
        rec.opened = true;
        rec.page_no += 1;
        rec.page_ids = rows
            .iter()
            .filter(|row| !rec.has_judged(row, &kept))
            .take(DREAM_PAGE_SIZE)
            .map(|row| row.id.clone())
            .collect();
    }
    let (page, facts) = match step {
        PageStep::Open => notes::page(state, &on_page(rec), whose).await?,
        PageStep::Done => Default::default(),
    };
    let mut out = json!({
        "date": key, "done": done, "remaining": remaining, "judged": rec.judged,
        "promoted": promoted_on(state, key, whose).await?, "rows": page,
    });
    if step == PageStep::Open && rec.opened {
        out["page_no"] = json!(rec.page_no);
    }
    if step == PageStep::Done {
        out["closed"] = json!(closes);
    }
    if !facts.is_empty() {
        out["facts"] = json!(facts);
    }
    if !owed.is_empty() {
        out["owed"] = json!(owed);
        out["why"] = json!("Not closed: these life notes are in no fact. Write each into its subject's fact (memory_add with notes), or name it in dropped with a reason; then send done again.");
    }
    if !left_out.is_empty() {
        out["dropped"] = rows
            .iter()
            .filter_map(|row| Some(json!({"note": row.content, "why": left_out.get(&row.id)?})))
            .collect();
    }
    save(&state.data_dir, &days)
        .await
        .map_err(|e| MemError::internal(e.into()))?;
    Ok(out)
}

// ── harvest_day (scan stamp) ────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct HarvestDayRequest {
    /// Local calendar day, `YYYY-MM-DD`.
    pub date: String,
    /// The promoted count it answers with is the fitted scope's.
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
}

/// Stamp `harvested_at` only — a scan (session backfill) covered this
/// day. Deliberately does NOT touch `remembered_at`: scanning stages
/// rows; the day then goes pending and a dream pass judges it.
pub(in crate::ops) async fn harvest_day(
    state: &Memory,
    req: HarvestDayRequest,
) -> Result<Value, MemError> {
    let key = day_key(&req.date)?;
    let today = today_local();
    if key >= today {
        return Err(MemError::bad_request(format!(
            "day {key} is not over yet — only past local days can be scanned"
        )));
    }

    // Both stamps answer with the day's whole record, the store's promoted
    // count included (`missions::report` reads either).
    let promoted = promoted_on(state, &key, &req.scope.scope()).await?;
    modify(&state.data_dir, |days_state| {
        let rec = days_state.days.entry(key.clone()).or_default();
        rec.harvested_at = Some(Utc::now());
        json!({ "date": key, "record": rec.view(promoted) })
    })
    .await
}

// ── sweep (forget) ──────────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
pub struct SweepRequest {
    /// Report what would be evicted without deleting anything.
    #[serde(default)]
    pub dry_run: bool,
    /// The rows looked at: the fitted scope (the home account's).
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
}

pub(in crate::ops) async fn sweep(state: &Memory, req: SweepRequest) -> Result<Value, MemError> {
    // What the verdict goes by, up to this moment.
    crate::ops::recalls::flush_here(state).await?;
    let days_state = load(&state.data_dir).await;
    let cfg = crate::ops::config::load(&state.data_dir).await;
    let now = Utc::now();

    let kept = days_state.kept();
    let unrecorded = DayRecord::default();
    // Only rows of a day a remember pass judged (day remembered AND the row
    // written before the stamp), or rows upkeep wrote last, are looked
    // at; nothing is ever touched un-judged. What happens to a judged row is
    // `memory::expiry::verdict`.
    let mut victims: Vec<(String, String)> = Vec::new(); // (id, day)
    let mut renewed: Vec<String> = Vec::new();
    for row in all_episodic(state, &req.scope.scope()).await? {
        let day = day_of(&row);
        let rec = days_state.days.get(&day).unwrap_or(&unrecorded);
        if crate::ops::memory::settle::unsettled(&row) || !rec.is_sweepable(&row, &kept) {
            continue;
        }
        match expiry::verdict(&row, now, cfg.episodic_ttl_days) {
            Verdict::Keep => {}
            Verdict::Delete => victims.push((row.id.clone(), day)),
            Verdict::Renew => renewed.push(row.id.clone()),
        }
    }
    if !req.dry_run {
        let mut rows = Vec::new();
        for id in &renewed {
            rows.extend(state.episodic.renew(id, now).await?);
        }
        mark_kept(&state.data_dir, &rows.iter().collect::<Vec<_>>()).await?;
    }

    let mut per_day: BTreeMap<String, u32> = BTreeMap::new();
    let mut removed = 0usize;
    for (id, day) in &victims {
        if !req.dry_run && !state.episodic.delete(id).await? {
            continue; // already gone (concurrent delete) — not an error
        }
        removed += 1;
        *per_day.entry(day.clone()).or_default() += 1;
    }

    // The counts go onto the file as it is now, not the snapshot read
    // before the deletes: a mark stamped meanwhile stays.
    if !req.dry_run && removed > 0 {
        modify(&state.data_dir, |now| {
            for (day, n) in &per_day {
                let rec = now.days.entry(day.clone()).or_default();
                rec.forgotten = rec.forgotten.saturating_add(*n);
            }
            // A swept row needs no mark any more.
            for (id, _) in &victims {
                now.drop_kept(id);
            }
        })
        .await?;
    }

    Ok(json!({
        "removed": removed,
        "renewed": renewed,
        "dry_run": req.dry_run,
        "days": per_day,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_file_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut s = DaysState::default();
            s.days.insert(
                "2026-07-01".into(),
                DayRecord {
                    remembered_at: Some(Utc::now()),
                    judged: 12,
                    ..Default::default()
                },
            );
            save(dir.path(), &s).await.unwrap();
            let loaded = load(dir.path()).await;
            let r = loaded.days.get("2026-07-01").unwrap();
            assert_eq!(r.judged, 12);
            assert!(r.remembered_at.is_some());
            assert!(r.harvested_at.is_none());
        });
    }

    /// Concurrent stamps of different days all land: no save carries a
    /// snapshot that misses another's mark.
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrent_stamps_keep_every_mark() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::handle::scratch_state(
            dir.path(),
            std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        )
        .await;
        let days: Vec<String> = (2..42)
            .map(|n| {
                (Local::now() - chrono::Duration::days(n))
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .collect();
        let calls = days.iter().enumerate().map(|(i, day)| {
            let state = std::sync::Arc::clone(&state);
            let date = day.clone();
            tokio::spawn(async move {
                if i % 2 == 0 {
                    let req = RememberDayRequest {
                        date,
                        judged: 1,
                        ..Default::default()
                    };
                    remember_day(&state, req).await.map(drop)
                } else {
                    harvest_day(
                        &state,
                        HarvestDayRequest {
                            date,
                            scope: Default::default(),
                        },
                    )
                    .await
                    .map(drop)
                }
            })
        });
        for call in calls.collect::<Vec<_>>() {
            call.await.unwrap().unwrap();
        }
        let saved = load(dir.path()).await;
        let missing: Vec<&String> = days
            .iter()
            .filter(|d| !saved.days.contains_key(*d))
            .collect();
        assert!(missing.is_empty(), "lost marks: {missing:?}");
    }

    #[test]
    fn missing_file_loads_default() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let loaded = load(dir.path()).await;
            assert!(loaded.days.is_empty());
        });
    }

    #[test]
    fn local_day_bounds_cover_exactly_one_day() {
        let d = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
        let (start, end) = local_day_bounds(d);
        assert_eq!(end - start, chrono::Duration::days(1));
        // The local rendering of the start instant is the day itself.
        assert_eq!(local_day(start), "2026-07-01");
    }

    #[test]
    fn parse_day_rejects_garbage() {
        assert!(parse_day("2026-07-01").is_ok());
        // chrono's %m/%d tolerate missing zero-padding — fine leniency.
        assert!(parse_day("2026-7-1").is_ok());
        assert!(parse_day("yesterday").is_err());
        assert!(parse_day("2026-13-40").is_err());
        assert!(parse_day("").is_err());
    }

    fn rec(remembered: bool) -> DayRecord {
        DayRecord {
            remembered_at: remembered.then(Utc::now),
            ..Default::default()
        }
    }

    #[test]
    fn today_and_future_days_are_never_undreamed() {
        let live = DayLive {
            rows: 5,
            unjudged: 5,
            past_ttl: 0,
        };
        assert!(!undreamed("2026-07-03", "2026-07-03", &live));
        assert!(!undreamed("2026-07-09", "2026-07-03", &live));
    }

    #[test]
    fn past_day_with_unjudged_rows_is_undreamed() {
        let live = DayLive {
            rows: 3,
            unjudged: 3,
            past_ttl: 0,
        };
        assert!(undreamed("2026-07-01", "2026-07-03", &live));
        assert_eq!(day_flags(&live, None), (false, false));
    }

    #[test]
    fn late_rows_clear_the_dreamed_flag() {
        let live = DayLive {
            rows: 4,
            unjudged: 1,
            past_ttl: 0,
        };
        let r = rec(true);
        assert_eq!(day_flags(&live, Some(&r)), (false, false));
        assert!(undreamed("2026-07-01", "2026-07-03", &live));
    }

    #[test]
    fn dreamed_survives_the_forget_sweep() {
        let r = rec(true);
        let with_rows = DayLive {
            rows: 4,
            unjudged: 0,
            past_ttl: 2,
        };
        assert_eq!(day_flags(&with_rows, Some(&r)), (false, true));
        // Sweep drained the rows — the day stays dreamed.
        let drained = DayLive::default();
        assert_eq!(day_flags(&drained, Some(&r)), (false, true));
    }

    #[test]
    fn scanned_only_record_is_not_dreamed_and_not_worklisted() {
        let r = DayRecord {
            harvested_at: Some(Utc::now()),
            ..Default::default()
        };
        let drained = DayLive::default();
        assert_eq!(day_flags(&drained, Some(&r)), (true, false));
        assert!(!undreamed("2026-06-20", "2026-07-03", &drained));
    }

    // ── sweep: the second-chance rule (`memory::expiry`) ────────────────────

    async fn staged_aged(state: &Memory, age_days: i64, recalled: u32) -> Row {
        let mut row = Row::new(
            format!("row {age_days} {recalled}"),
            crate::memory::MemoryType::Learned,
            crate::memory::Origin::Agent,
        );
        row.tier = crate::memory::Tier::Episodic;
        row.created_at = Utc::now() - chrono::Duration::days(age_days);
        row.recalled = recalled;
        state
            .episodic
            .insert(std::slice::from_ref(&row))
            .await
            .unwrap();
        row
    }

    async fn judge(state: &Memory, row: &Row) {
        let date = local_day(row.effective_timestamp());
        remember_day(
            state,
            RememberDayRequest {
                date,
                judged: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn unsettled_rows_never_reach_the_dream_or_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let mut row = staged_aged(&state, 90, 0).await;
        row.status = crate::memory::Status::Todo;
        state.episodic.update_full_public(&row.id, &row).await.unwrap();
        let date = local_day(row.effective_timestamp());
        let open = page(&state, &date, PageStep::Open).await;
        assert!(ids(&open).is_empty());
        assert_eq!(open["remaining"], 0);
        let pending = days(&state, DaysRequest { undreamed_only: true, ..Default::default() }).await.unwrap();
        assert!(pending["days"].as_array().unwrap().is_empty());
        judge(&state, &row).await;
        let out = sweep(&state, SweepRequest::default()).await.unwrap();
        assert_eq!(out["removed"], 0);
        assert!(state.episodic.get(&row.id).await.unwrap().is_some());
    }

    /// The sweep, run as the home account, looks only at the home account's
    /// rows: another account's aged row on a judged day stays.
    #[tokio::test]
    async fn the_sweep_never_reaches_another_accounts_rows() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let homes = staged_aged(&state, 40, 0).await;
        let mut theirs = Row::new(
            "their row",
            crate::memory::MemoryType::Learned,
            crate::memory::Origin::Agent,
        );
        theirs.tier = crate::memory::Tier::Episodic;
        theirs.created_at = homes.created_at;
        theirs.account_id = Some("u-b".into());
        state
            .episodic
            .insert(std::slice::from_ref(&theirs))
            .await
            .unwrap();
        judge(&state, &homes).await;
        let home = AccountScopeDTO {
            account: Some("u-home".into()),
            home: true,
            all_accounts: false,
        };
        let out = sweep(
            &state,
            SweepRequest {
                dry_run: false,
                scope: home,
            },
        )
        .await
        .unwrap();
        assert_eq!(out["removed"], 1, "{out}");
        assert!(state.episodic.get(&homes.id).await.unwrap().is_none());
        assert!(state.episodic.get(&theirs.id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn the_sweep_gives_a_recalled_row_one_more_period_then_deletes_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let cold = staged_aged(&state, 40, 0).await;
        let warm = staged_aged(&state, 41, 2).await;
        let fresh = staged_aged(&state, 5, 0).await;
        for r in [&cold, &warm, &fresh] {
            judge(&state, r).await;
        }
        // Unjudged: a row of a day no remember pass has seen.
        let unjudged = staged_aged(&state, 60, 0).await;

        let out = sweep(
            &state,
            SweepRequest {
                dry_run: false,
                scope: Default::default(),
            },
        )
        .await
        .unwrap();
        assert_eq!(out["removed"], 1);
        assert!(
            state.episodic.get(&cold.id).await.unwrap().is_none(),
            "cold expired: deleted"
        );
        let renewed = state
            .episodic
            .get(&warm.id)
            .await
            .unwrap()
            .expect("warm survives");
        assert_eq!(renewed.recalled, 0);
        assert!(Utc::now() - renewed.updated_at.unwrap() < chrono::Duration::minutes(1));
        assert!(
            state.episodic.get(&fresh.id).await.unwrap().is_some(),
            "unexpired untouched"
        );
        assert!(
            state.episodic.get(&unjudged.id).await.unwrap().is_some(),
            "unjudged day untouched"
        );

        // One period later, not recalled again: gone.
        let mut later = renewed.clone();
        later.updated_at = Some(Utc::now() - chrono::Duration::days(31));
        state.episodic.delete(&warm.id).await.unwrap();
        state
            .episodic
            .insert(std::slice::from_ref(&later))
            .await
            .unwrap();
        sweep(
            &state,
            SweepRequest {
                dry_run: false,
                scope: Default::default(),
            },
        )
        .await
        .unwrap();
        assert!(state.episodic.get(&warm.id).await.unwrap().is_none());
    }

    /// A long-term row moved back down by the dream (its day was never
    /// stamped — the person wrote it long-term): it is judged, so its day is
    /// not pending again; the sweep ages it out like any judged row once its
    /// one more period has passed, and not before.
    #[tokio::test]
    async fn a_row_moved_down_is_judged_and_the_sweep_ages_it_out() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let mut row = Row::new(
            "the 3.0 plan ships Friday",
            crate::memory::MemoryType::Learned,
            crate::memory::Origin::Agent,
        );
        row.created_at = Utc::now() - chrono::Duration::days(60);
        state
            .store
            .insert(std::slice::from_ref(&row))
            .await
            .unwrap();

        let moved = crate::ops::memory::update::update(
            &state,
            serde_json::from_value(json!({"id": row.id, "tier": "episodic", "dream": true}))
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(moved["tier"], "episodic");
        let listed = days(
            &state,
            DaysRequest {
                undreamed_only: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(listed["days"].as_array().unwrap().is_empty(), "{listed}");
        assert!(load(dir.path()).await.kept().contains(&row.id));

        // Its one more period has not passed: kept. Then it has: gone.
        sweep(
            &state,
            SweepRequest {
                dry_run: false,
                scope: Default::default(),
            },
        )
        .await
        .unwrap();
        assert!(state.episodic.get(&row.id).await.unwrap().is_some());
        let mut aged = state.episodic.get(&row.id).await.unwrap().unwrap();
        aged.updated_at = Some(Utc::now() - chrono::Duration::days(60));
        state.episodic.delete(&row.id).await.unwrap();
        state
            .episodic
            .insert(std::slice::from_ref(&aged))
            .await
            .unwrap();
        let out = sweep(
            &state,
            SweepRequest {
                dry_run: false,
                scope: Default::default(),
            },
        )
        .await
        .unwrap();
        assert_eq!(out["removed"], 1, "{out}");
        assert!(state.episodic.get(&row.id).await.unwrap().is_none());
        assert!(load(dir.path()).await.kept().is_empty());
    }

    // ── the clock ───────────────────────────────────────────────────────────

    async fn store_of(dir: &tempfile::TempDir) -> std::sync::Arc<Memory> {
        crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap()
    }

    async fn edit(state: &Memory, mut patch: Value, id: &str) -> Row {
        patch["id"] = json!(id);
        crate::ops::memory::update::update(state, serde_json::from_value(patch).unwrap()).await.unwrap();
        state.episodic.get(id).await.unwrap().unwrap()
    }

    /// As if the row had been written last `days` ago.
    async fn written_ago(state: &Memory, id: &str, days: i64) -> Row {
        let mut row = state.episodic.get(id).await.unwrap().unwrap();
        row.updated_at = Some(Utc::now() - chrono::Duration::days(days));
        state.episodic.update_full_public(id, &row).await.unwrap();
        row
    }

    /// The days that owe the dream a pass, and the rows each owes.
    async fn worklist(state: &Memory) -> Vec<(String, u64)> {
        let req = DaysRequest { undreamed_only: true, ..Default::default() };
        let out = days(state, req).await.unwrap();
        let listed = out["days"].as_array().unwrap().iter();
        listed.map(|d| (d["date"].as_str().unwrap().to_owned(), d["unjudged"].as_u64().unwrap())).collect()
    }

    async fn swept(state: &Memory) -> i64 {
        sweep(state, SweepRequest::default()).await.unwrap()["removed"].as_i64().unwrap()
    }

    /// Opened 90 days ago, settled 10 days ago: it is judged with the day it
    /// was settled, and lives its period from there.
    #[tokio::test]
    async fn a_settled_row_is_judged_on_the_day_it_was_settled() {
        let dir = tempfile::tempdir().unwrap();
        let state = store_of(&dir).await;
        let row = staged_aged(&state, 90, 0).await;
        edit(&state, json!({"status": "todo", "log_line": "why it is open"}), &row.id).await;
        written_ago(&state, &row.id, 80).await;
        assert!(worklist(&state).await.is_empty(), "open: not the dream's");
        assert_eq!(swept(&state).await, 0);

        edit(&state, json!({"status": "close"}), &row.id).await;
        let settled = written_ago(&state, &row.id, 10).await;
        assert_eq!(worklist(&state).await, [(day_of(&settled), 1)]);
        let opened = page(&state, &day_of(&settled), PageStep::Open).await;
        assert_eq!(ids(&opened), [row.id.clone()]);
        page_call(&state, &day_of(&settled), PageStep::Done, page_no(&opened)).await;
        assert!(worklist(&state).await.is_empty());
        assert_eq!(swept(&state).await, 0, "its period runs from the settling");

        // The same, its period over: not before the dream judged that day.
        let aged = written_ago(&state, &row.id, 40).await;
        assert_eq!(swept(&state).await, 0);
        let opened = page(&state, &day_of(&aged), PageStep::Open).await;
        page_call(&state, &day_of(&aged), PageStep::Done, page_no(&opened)).await;
        assert_eq!(swept(&state).await, 1);
    }

    /// What upkeep wrote itself is not handed to the dream again; what
    /// anyone else then changes is, once.
    #[tokio::test]
    async fn upkeeps_own_write_stays_judged_until_someone_edits_the_row() {
        for how in ["the dream edits it", "the sweep renews it"] {
            let dir = tempfile::tempdir().unwrap();
            let state = store_of(&dir).await;
            let row = staged_aged(&state, 60, u32::from(how.contains("sweep"))).await;
            let first = page(&state, &day_of(&row), PageStep::Open).await;
            if how.contains("dream") {
                edit(&state, json!({"global": true, "content": "shorter", "dream": true}), &row.id).await;
            }
            page_call(&state, &day_of(&row), PageStep::Done, page_no(&first)).await;
            assert_eq!(swept(&state).await, 0, "{how}");
            assert!(load(dir.path()).await.kept().contains(&row.id), "{how}");
            written_ago(&state, &row.id, 2).await;
            assert!(worklist(&state).await.is_empty(), "{how}");

            // A change of where it belongs only is no reason to judge it.
            edit(&state, json!({"host": "mac"}), &row.id).await;
            written_ago(&state, &row.id, 2).await;
            assert!(worklist(&state).await.is_empty(), "{how}");

            edit(&state, json!({"content": "what was said since"}), &row.id).await;
            let edited = written_ago(&state, &row.id, 1).await;
            assert_eq!(worklist(&state).await, [(day_of(&edited), 1)], "{how}");
            let opened = page(&state, &day_of(&edited), PageStep::Open).await;
            page_call(&state, &day_of(&edited), PageStep::Done, page_no(&opened)).await;
            assert!(worklist(&state).await.is_empty(), "{how}");
        }
    }

    /// The same text written again with a new status is an edit too.
    #[tokio::test]
    async fn a_status_written_onto_the_same_text_dates_the_row_anew() {
        let dir = tempfile::tempdir().unwrap();
        let state = store_of(&dir).await;
        let row = staged_aged(&state, 60, 0).await;
        mark_kept(dir.path(), &[&row]).await.unwrap();
        let add = |status: &str| serde_json::from_value(json!({"type": "learned", "content": row.content, "status": status})).unwrap();
        crate::ops::memory::write::add(&state, add("active")).await.unwrap();
        let now = state.episodic.get(&row.id).await.unwrap().unwrap();
        assert_eq!((now.status, day_of(&now)), (crate::memory::Status::Active, today_local()));
        assert!(load(dir.path()).await.kept().is_empty());
    }

    /// A row edited while its page is open is today's; page and day close.
    #[tokio::test]
    async fn a_row_edited_while_its_page_is_open_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = store_of(&dir).await;
        let row = staged_aged(&state, 3, 0).await;
        let opened = page(&state, &day_of(&row), PageStep::Open).await;
        let edited = edit(&state, json!({"content": "changed meanwhile"}), &row.id).await;
        let out = page_call(&state, &day_of(&row), PageStep::Done, page_no(&opened)).await;
        assert_eq!((out["done"].as_bool(), out["judged"].as_u64()), (Some(true), Some(0)));
        let file = load(dir.path()).await;
        assert!(!file.days.get(&day_of(&edited)).is_some_and(|r| r.has_judged(&edited, &file.kept())));
    }

    /// `.days.json` of an older build: its marks lie under `moved_ids`, on
    /// the day the row had then.
    #[tokio::test]
    async fn a_mark_under_an_older_day_holds() {
        let dir = tempfile::tempdir().unwrap();
        let state = store_of(&dir).await;
        let row = staged_aged(&state, 40, 0).await;
        written_ago(&state, &row.id, 5).await;
        let old = json!({"days": {"2026-01-02": {"moved_ids": [row.id]}}});
        save(dir.path(), &serde_json::from_value(old).unwrap()).await.unwrap();
        assert!(worklist(&state).await.is_empty());
        let on_disk = serde_json::to_value(load(dir.path()).await).unwrap();
        assert_eq!(on_disk["days"]["2026-01-02"]["moved_ids"][0], row.id);
    }

    /// The calendar's count of a day is what the `day` filter lists, and the
    /// unjudged list is what the day owes.
    #[tokio::test]
    async fn the_calendar_counts_what_the_day_filter_lists() {
        let dir = tempfile::tempdir().unwrap();
        let state = store_of(&dir).await;
        staged_aged(&state, 5, 0).await;
        let moved = staged_aged(&state, 9, 1).await;
        let moved = written_ago(&state, &moved.id, 5).await;
        let open = staged_aged(&state, 8, 2).await;
        edit(&state, json!({"status": "todo", "log_line": "why it is open"}), &open.id).await;
        written_ago(&state, &open.id, 5).await;
        let mut long = Row::new("long-term", crate::memory::MemoryType::Fact, Default::default());
        long.created_at = Utc::now() - chrono::Duration::days(5);
        long.updated_at = Some(Utc::now());
        state.store.insert(std::slice::from_ref(&long)).await.unwrap();

        let date = day_of(&moved);
        let list = |req: Value| crate::ops::memory::read::list(&state, serde_json::from_value(req).unwrap());
        let all = list(json!({"day": date})).await.unwrap();
        let calendar = days(&state, DaysRequest::default()).await.unwrap();
        assert_eq!(calendar["row_days"][&date], 4);
        assert_eq!(all.as_array().unwrap().len(), 4);
        let owed = list(json!({"day": date, "unjudged": true, "episodic": true})).await.unwrap();
        assert_eq!(owed.as_array().unwrap().len(), 2);
        assert_eq!(worklist(&state).await, [(date, 2)]);
    }

    // ── remember_day pages ──────────────────────────────────────────────────

    async fn page_call(state: &Memory, date: &str, step: PageStep, page_no: Option<u32>) -> Value {
        let req = RememberDayRequest {
            date: date.into(),
            page: Some(step),
            page_no,
            ..Default::default()
        };
        remember_day(state, req).await.unwrap()
    }

    async fn page(state: &Memory, date: &str, step: PageStep) -> Value {
        page_call(state, date, step, None).await
    }

    fn ids(out: &Value) -> Vec<String> {
        out["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn page_no(out: &Value) -> Option<u32> {
        out["page_no"].as_u64().map(|n| n as u32)
    }

    /// A day over one page is judged across pages: an unfinished page is
    /// handed out again, a row promoted away mid-page is not owed, and the
    /// day is stamped only with its last page. No lease is taken.
    #[tokio::test]
    async fn a_big_day_is_judged_page_by_page() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let mut rows = Vec::new();
        for _ in 0..DREAM_PAGE_SIZE + 2 {
            rows.push(staged_aged(&state, 3, 0).await);
        }
        let date = local_day(rows[0].effective_timestamp());

        let first = page(&state, &date, PageStep::Open).await;
        assert_eq!(
            ids(&first).len(),
            DREAM_PAGE_SIZE,
            "the page size is decided by DREAM_PAGE_SIZE"
        );
        // The run stopped before `done`: the same rows come back.
        let again = page(&state, &date, PageStep::Open).await;
        assert_eq!(
            (ids(&again), page_no(&again)),
            (ids(&first), page_no(&first))
        );
        state.episodic.delete(&ids(&first)[0]).await.unwrap();
        let out = page(&state, &date, PageStep::Done).await;
        assert_eq!(
            (out["done"].as_bool(), out["remaining"].as_u64()),
            (Some(false), Some(2))
        );
        assert!(
            load(dir.path()).await.days[&date].remembered_at.is_none(),
            "no stamp mid-day"
        );

        let second = page(&state, &date, PageStep::Open).await;
        assert_eq!(ids(&second).len(), 2);
        assert!(ids(&second).iter().all(|id| !ids(&first).contains(id)));
        let out = page(&state, &date, PageStep::Done).await;
        assert_eq!(out["done"], true);
        let rec = &load(dir.path()).await.days[&date];
        assert!(rec.remembered_at.is_some() && rec.judged_ids.is_empty() && !rec.opened);
        assert_eq!(rec.judged as usize, DREAM_PAGE_SIZE - 1 + 2);
    }

    /// A page judged for any length of time closes: no lease, no clock,
    /// nothing about an open page runs out. (The 2026-11 failure: a page
    /// judged for 33 minutes outlived a 30-minute lease and never closed.)
    #[tokio::test]
    async fn a_page_closes_however_long_it_was_judged() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let row = staged_aged(&state, 3, 0).await;
        let date = local_day(row.effective_timestamp());
        let opened = page(&state, &date, PageStep::Open).await;
        // As if it had been opened a day ago: the record holds no time for it.
        let mut days_file = load(dir.path()).await;
        let rec = days_file.days.get_mut(&date).unwrap();
        assert!(rec.opened && rec.remembered_at.is_none());
        save(dir.path(), &days_file).await.unwrap();
        let out = page_call(&state, &date, PageStep::Done, page_no(&opened)).await;
        assert_eq!(
            (out["closed"].as_bool(), out["done"].as_bool()),
            (Some(true), Some(true))
        );
    }

    /// A row filed after its page was handed out is not marked judged by
    /// that page, and the day is not stamped over it.
    #[tokio::test]
    async fn a_row_filed_after_its_page_was_handed_out_is_not_judged_by_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let row = staged_aged(&state, 90, 0).await;
        let date = local_day(row.effective_timestamp());
        let opened = page(&state, &date, PageStep::Open).await;
        assert_eq!(ids(&opened), [row.id.clone()]);
        let late = late_row(&state, &row).await;
        let out = page_call(&state, &date, PageStep::Done, page_no(&opened)).await;
        assert_eq!(
            (out["done"].as_bool(), out["remaining"].as_u64()),
            (Some(false), Some(1))
        );
        let rec = &load(dir.path()).await.days[&date];
        assert!(!rec.has_judged(&late, &Default::default()), "the late row is unjudged");
        assert!(rec.remembered_at.is_none(), "no stamp over an unjudged row");
        // The sweep leaves it, however old it looks.
        sweep(
            &state,
            SweepRequest {
                dry_run: false,
                scope: Default::default(),
            },
        )
        .await
        .unwrap();
        assert!(state.episodic.get(&late.id).await.unwrap().is_some());
    }

    /// A row of `like`'s day, filed now.
    async fn late_row(state: &Memory, like: &Row) -> Row {
        let mut late = Row::new(
            "filed late",
            crate::memory::MemoryType::Learned,
            crate::memory::Origin::Agent,
        );
        late.tier = crate::memory::Tier::Episodic;
        late.occurred_at = Some(like.created_at);
        state
            .episodic
            .insert(std::slice::from_ref(&late))
            .await
            .unwrap();
        late
    }

    /// Two executors page one day at once: neither gets an error, a page is
    /// closed only by a caller it was handed to, a row filed after a page
    /// was handed out is never marked judged by it, and the day is stamped
    /// once.
    #[tokio::test]
    async fn two_executors_paging_one_day_interleaved() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let row = staged_aged(&state, 3, 0).await;
        let date = local_day(row.effective_timestamp());

        let a1 = page(&state, &date, PageStep::Open).await;
        let b1 = page(&state, &date, PageStep::Open).await;
        assert_eq!(
            (ids(&b1), page_no(&b1)),
            (ids(&a1), page_no(&a1)),
            "both hold the open page"
        );
        let late = late_row(&state, &row).await;
        // A closes page 1; the late row is still owed.
        let out = page_call(&state, &date, PageStep::Done, page_no(&a1)).await;
        assert_eq!(
            (out["closed"].as_bool(), out["remaining"].as_u64()),
            (Some(true), Some(1))
        );
        // A takes page 2 (the late row); B's done for page 1 changes nothing.
        let a2 = page(&state, &date, PageStep::Open).await;
        assert_eq!(ids(&a2), [late.id.clone()]);
        let out = page_call(&state, &date, PageStep::Done, page_no(&b1)).await;
        assert_eq!(
            (out["closed"].as_bool(), out["remaining"].as_u64()),
            (Some(false), Some(1))
        );
        assert!(
            !load(dir.path()).await.days[&date].has_judged(&late, &Default::default()),
            "B never saw it"
        );
        // A closes page 2: the day is stamped.
        let out = page_call(&state, &date, PageStep::Done, page_no(&a2)).await;
        assert_eq!(out["done"], true);
        let stamped = load(dir.path()).await.days[&date].remembered_at.unwrap();
        // B, late, again: no error, no second stamp, no new page.
        for step in [PageStep::Done, PageStep::Open, PageStep::Done] {
            let out = page_call(&state, &date, step, page_no(&b1)).await;
            assert_eq!(out["done"], true, "{out}");
        }
        let rec = &load(dir.path()).await.days[&date];
        assert_eq!(
            (rec.remembered_at, rec.judged, rec.opened),
            (Some(stamped), 2, false)
        );
    }

    /// A row filed after the day's stamp puts the day back on the worklist;
    /// its own page judges it and moves the stamp.
    #[tokio::test]
    async fn a_late_row_re_pends_a_stamped_day() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let row = staged_aged(&state, 3, 0).await;
        let date = local_day(row.effective_timestamp());
        let opened = page(&state, &date, PageStep::Open).await;
        assert_eq!(
            page_call(&state, &date, PageStep::Done, page_no(&opened)).await["done"],
            true
        );
        let late = late_row(&state, &row).await;
        let pending = days(
            &state,
            DaysRequest {
                undreamed_only: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(pending["days"][0]["date"], date);
        assert_eq!(pending["days"][0]["unjudged"], 1);
        let opened = page(&state, &date, PageStep::Open).await;
        assert_eq!(ids(&opened), [late.id.clone()]);
        assert_eq!(
            page_call(&state, &date, PageStep::Done, page_no(&opened)).await["done"],
            true
        );
        assert!(load(dir.path()).await.days[&date].has_judged(&late, &Default::default()));
    }

    /// An older client's calls: `holder` and `promoted` on `remember_day`
    /// are accepted and read by no one.
    #[tokio::test]
    async fn an_older_clients_holder_is_accepted_and_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let row = staged_aged(&state, 3, 0).await;
        let date = local_day(row.effective_timestamp());
        let call = |verb: &'static str, args: Value| {
            let state = std::sync::Arc::clone(&state);
            async move {
                state
                    .call(&crate::Who::Owner, verb, args)
                    .await
                    .unwrap()
                    .into_result()
                    .unwrap()
            }
        };
        let open = call(
            "remember_day",
            json!({"date": date, "holder": "old@mac", "page": "open"}),
        )
        .await;
        assert_eq!(ids(&open), [row.id.clone()]);
        // Another holder's done closes it as before: there is no owner.
        let done = call(
            "remember_day",
            json!({"date": date, "holder": "other@mac", "page": "done", "promoted": 7}),
        )
        .await;
        assert_eq!(
            (done["done"].as_bool(), done["promoted"].as_u64()),
            (Some(true), Some(0))
        );
    }

    /// The promoted count is what the store holds: long-term rows about the
    /// day written after it, a shortened promotion included, whatever the
    /// caller says. A row written live that day, or about another day, is
    /// not one.
    #[tokio::test]
    async fn the_promoted_count_is_the_stores() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let staged = staged_aged(&state, 3, 0).await;
        staged_aged(&state, 3, 0).await;
        let date = local_day(staged.effective_timestamp());
        let add = |args: Value| {
            let state = std::sync::Arc::clone(&state);
            async move {
                state
                    .call(&crate::Who::Owner, "add", args)
                    .await
                    .unwrap()
                    .into_result()
                    .unwrap()
            }
        };
        let when = staged.created_at.to_rfc3339();
        // The staged words verbatim, and a shortened rewrite of a long row.
        add(json!({"content": &staged.content, "tier": "semantic", "occurred_at": when, "dream": true})).await;
        add(json!({"content": "a shortened conclusion — see doc/x.md", "tier": "semantic", "occurred_at": when, "dream": true})).await;
        // Not promotions: a long-term row about today, and one written live
        // on the day itself.
        add(json!({"content": "about today", "tier": "semantic", "dream": true})).await;
        let mut live = Row::new(
            "written that day",
            crate::memory::MemoryType::Fact,
            crate::memory::Origin::Agent,
        );
        live.tier = crate::memory::Tier::Semantic;
        live.created_at = staged.created_at;
        state
            .store
            .insert(std::slice::from_ref(&live))
            .await
            .unwrap();

        let opened = page(&state, &date, PageStep::Open).await;
        let done =
            json!({"date": date, "page": "done", "page_no": page_no(&opened), "promoted": 99});
        let out = state
            .call(&crate::Who::Owner, "remember_day", done)
            .await
            .unwrap()
            .into_result()
            .unwrap();
        assert_eq!(out["promoted"], 2, "{out}");
        let listed = days(&state, DaysRequest::default()).await.unwrap();
        let day = listed["days"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["date"] == date)
            .unwrap()
            .clone();
        assert_eq!(day["promoted"], 2);
        let stamp = remember_day(
            &state,
            RememberDayRequest {
                date,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(stamp["record"]["promoted"], 2);
    }

    /// A hand stamp of the whole day ends its unfinished pages.
    #[tokio::test]
    async fn a_whole_day_stamp_supersedes_open_pages() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let row = staged_aged(&state, 3, 0).await;
        let date = local_day(row.effective_timestamp());
        page(&state, &date, PageStep::Open).await;
        let stamp = RememberDayRequest {
            date: date.clone(),
            ..Default::default()
        };
        remember_day(&state, stamp).await.unwrap();
        let rec = &load(dir.path()).await.days[&date];
        assert!(rec.remembered_at.is_some() && !rec.opened && rec.page_ids.is_empty());
        assert_eq!(page(&state, &date, PageStep::Open).await["done"], true);
    }
}
