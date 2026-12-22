//! Wireless media sync — Linggen Mobile's paired Photos backup.
//!
//! Contract: `linggen-mobile/doc/shifu.md`. The load-bearing ones are manifest
//! (what does the Mac need / already hold), reconcile (the phone's whole roll,
//! which prunes what it deleted), backup, and verify (which uploads are now
//! safe to delete on-phone). Bytes arrive on the media channel.
//!
//! A backup is its phone's account's (`account::data::store`): each
//! handler reads and writes only the asker's place. The home account's
//! files land in the Media pipeline's own staging + archive, so the Mac
//! review UI and the phone share one source of truth; another account's in
//! its own place, which no app's pipeline reads.
//! - staging rows append to `manifest.jsonl` with a `wireless/…` path (the
//!   USB pull's ghost-reconcile skips non-`/` paths);
//! - the backup step archives to the place's originals
//!   (`StoreRoot::originals`) with a re-hash, appending `archive.jsonl` — the
//!   same ledger the pipeline's `remove` leg trusts. `verified` == "this sha
//!   is in that ledger", so the phone's delete gate is exactly the USB flow's
//!   delete gate.

use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};

use crate::account::data::{Store, StoreRoot};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The one lock every write of the media files in this process holds while it
/// reads, changes and saves them: the manifest, the archive ledger and the
/// phone-delete queue. A sync lock, taken inside each writer, so a writer run
/// on a blocking thread holds it as well as a handler does.
static MEDIA_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn media_lock() -> std::sync::MutexGuard<'static, ()> {
    MEDIA_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bumped on every ingest; a scheduled scan only fires if it is still the
/// newest generation after the quiesce window (i.e. uploads went quiet).
static SCAN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// At most one pipeline scan at a time.
static SCAN_RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long uploads must go quiet before the post-sync scan fires.
const SCAN_QUIESCE: std::time::Duration = std::time::Duration::from_secs(20);

/// Manifest rows written by this module use this path prefix instead of an
/// AFC phone path; it both marks them for verify lookups and exempts them
/// from the USB pull's ghost-reconcile (which only prunes `/…` paths).
const WIRELESS_PREFIX: &str = "wireless/";

/// Where uploads wait in `media`, an account's Photos backup.
pub(crate) fn staging_dir(media: &StoreRoot) -> PathBuf {
    media.dir().join("staging")
}

fn manifest_path(media: &StoreRoot) -> PathBuf {
    media.dir().join("manifest.jsonl")
}

fn ledger_path(media: &StoreRoot) -> PathBuf {
    media.dir().join("archive.jsonl")
}

/// The shas this Mac has backed up, as far as it can tell now: the ledger's
/// rows, less the ones whose file is gone from where it was put. The ONE
/// reading of the ledger, because "backed up" lets a phone delete its copy, and
/// a person may empty the backup folder in Finder without the ledger hearing.
fn backed_up(media: &StoreRoot) -> HashSet<String> {
    let mut rows = load_jsonl(&ledger_path(media));
    rows.retain(|r| {
        r.get("dest")
            .and_then(Value::as_str)
            .is_some_and(|dest| !is_gone(Path::new(dest)))
    });
    sha_set(&rows)
}

/// Looked for and not there. A disk that is not plugged in still holds its
/// copies, and a folder this Mac may not read says nothing about them.
fn is_gone(dest: &Path) -> bool {
    let missing = |p: &Path| matches!(std::fs::metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    let disk = dest
        .strip_prefix("/Volumes")
        .ok()
        .and_then(|rest| rest.components().next())
        .map(|name| Path::new("/Volumes").join(name));
    missing(dest) && !disk.is_some_and(|d| missing(&d))
}

fn flags_path(media: &StoreRoot) -> PathBuf {
    media.dir().join("flags.json")
}

/// Mac-requested phone deletions the phone hasn't executed yet.
fn delete_queue_path(media: &StoreRoot) -> PathBuf {
    media.dir().join("phone-delete-queue.json")
}

// There were file watchers here announcing `media/delete-requested` and
// `media/verdicts-updated`. They are gone deliberately.
//
// A watcher earns its place when the directory is written by the outside world
// — `~/Music/DJ` gets files from Finder, a download, or the agent, and nothing
// else would notice. This directory is written only by our own API, so the
// watcher was machinery for discovering something we had just done ourselves.
//
// The phone gets the queue two ways that already cover every real path: it
// reads `deleteRequested` off every manifest reply, so tapping Sync delivers
// it, and it fetches once whenever a route to the Mac appears — app start,
// resume, reconnect. The watcher only added the case where the phone was
// foreground *and* connected at the instant of the click, and iOS suspends the
// app within seconds of backgrounding anyway.
//
// `verdicts-updated` was weaker still: the phone's handler only repainted, and
// verdicts arrive on the manifest reply, so it redrew data it did not yet have.

/// One queued deletion. `device` is the paired-device row the photo came from,
/// so a household with several phones asks the right one.
///
/// A localId is a PhotoKit identifier, which means something only on the phone
/// that minted it — a queue without `device` is ambiguous the moment a second
/// phone pairs. `None` means "we don't know which phone", which is how rows
/// queued before this existed, and USB-era rows, still behave: offered to
/// everyone, exactly as they were — until a reconcile finds the photo on some
/// phone's roll and adopts the entry for it (presence is proof of ownership).
#[derive(Clone, Debug)]
struct DeleteEntry {
    local_id: String,
    device: Option<String>,
}

impl DeleteEntry {
    /// Is this entry this phone's business?
    fn concerns(&self, own: &Ownership) -> bool {
        match own.owner(self.device.as_deref()) {
            None => true, // unclaimed, or claimed by a phone that is gone
            Some(owner) => Some(owner) == own.asking.as_deref(),
        }
    }
}

/// Who may speak for a row or a queue entry, resolved once per request.
///
/// Two things it fixes that "compare the `by.device` string" could not:
///
/// - An owner that is **no longer paired** is a phone that was unpaired or
///   reset. Its rows used to be unreachable forever — no live device matched
///   the id, so nothing could prune them and adoption skipped them because
///   they looked claimed. They read as unowned now, which puts them back in
///   reach of the same adopt-then-prune path everything else uses.
/// - `alone` is a property of the MANIFEST, not of the pairing list. That list
///   keeps every simulator and retired phone ever paired, so counting it
///   pinned "ambiguous" true forever on a Mac that has only ever had one real
///   phone — and an unclaimed row absent from the roll could then never be
///   pruned by anyone. What actually makes a row ambiguous is another LIVE
///   device owning wireless rows here.
struct Ownership {
    asking: Option<String>,
    live: HashSet<String>,
    alone: bool,
}

fn row_owner(row: &Value) -> Option<&str> {
    row.get("by")?.get("device")?.as_str()
}

fn is_wireless(row: &Value) -> bool {
    row.get("path")
        .and_then(Value::as_str)
        .is_some_and(|p| p.starts_with(WIRELESS_PREFIX))
}

impl Ownership {
    fn new(rows: &[Value], asking: Option<&str>) -> Self {
        Self::from_parts(rows, asking, paired_device_ids())
    }

    fn from_parts(rows: &[Value], asking: Option<&str>, live: HashSet<String>) -> Self {
        let alone = !rows.iter().any(|r| {
            let Some(owner) = row_owner(r) else {
                return false;
            };
            is_wireless(r) && live.contains(owner) && Some(owner) != asking
        });
        Self {
            asking: asking.map(str::to_string),
            live,
            alone,
        }
    }

    /// The owner as far as this Mac is concerned — `None` for a row nobody
    /// claimed AND for one claimed by a device that is no longer paired.
    fn owner<'a>(&self, raw: Option<&'a str>) -> Option<&'a str> {
        raw.filter(|id| self.live.contains(*id))
    }

    /// May the asking phone act on a row with this recorded owner?
    fn speaks_for(&self, raw: Option<&str>) -> bool {
        match (self.owner(raw), self.asking.as_deref()) {
            (Some(owner), Some(me)) => owner == me,
            (Some(_), None) => false,
            (None, _) => self.alone,
        }
    }
}

fn paired_device_ids() -> HashSet<String> {
    crate::server::api::pair::load_devices()
        .into_iter()
        .map(|d| d.id)
        .collect()
}

/// LocalIds whose bytes this Mac could put back: a `wireless/` manifest row
/// whose sha is in the archive ledger.
///
/// This is the same test `verified` already means everywhere else, and the
/// delete queue has to mean it too. A queued deletion is an instruction to
/// destroy the phone's copy; the Mac's copy of a synced-but-not-yet-archived
/// photo lives only in `staging/`, and reconcile removes exactly that the
/// moment the photo leaves the roll — so offering one spends both copies at
/// once. The daemon is the only place that knows the ledger, so the gate lives
/// here rather than in either UI.
fn restorable_local_ids<'a>(rows: &'a [Value], archived: &HashSet<String>) -> HashSet<&'a str> {
    rows.iter()
        .filter_map(|r| {
            let sha = r.get("sha256")?.as_str()?;
            let id = r.get("path")?.as_str()?.strip_prefix(WIRELESS_PREFIX)?;
            archived.contains(sha).then_some(id)
        })
        .collect()
}

/// The queue as one phone may see it: its own entries (plus unclaimed ones),
/// minus everything this Mac could not put back.
fn queue_for_device(media: &StoreRoot, asking: Option<&str>) -> Vec<String> {
    let rows = load_jsonl(&manifest_path(media));
    let archived = backed_up(media);
    let own = Ownership::new(&rows, asking);
    let restorable = restorable_local_ids(&rows, &archived);
    load_delete_queue(media)
        .into_iter()
        .filter(|e| e.concerns(&own) && restorable.contains(e.local_id.as_str()))
        .map(|e| e.local_id)
        .collect()
}

fn load_delete_queue(media: &StoreRoot) -> Vec<DeleteEntry> {
    let Some(v) = std::fs::read_to_string(delete_queue_path(media))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    else {
        return Vec::new();
    };
    // The old shape was a bare `{"localIds": [...]}` with no device. Read it as
    // unscoped entries so an upgrade never drops a pending deletion.
    if let Some(ids) = v.get("localIds").and_then(Value::as_array) {
        return ids
            .iter()
            .filter_map(Value::as_str)
            .map(|id| DeleteEntry {
                local_id: id.to_string(),
                device: None,
            })
            .collect();
    }
    v.get("queue")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|r| {
                    Some(DeleteEntry {
                        local_id: r.get("localId")?.as_str()?.to_string(),
                        device: r.get("device").and_then(Value::as_str).map(String::from),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn save_delete_queue(media: &StoreRoot, entries: &[DeleteEntry]) -> std::io::Result<()> {
    let rows: Vec<Value> = entries
        .iter()
        .map(|e| json!({ "localId": e.local_id, "device": e.device }))
        .collect();
    std::fs::write(
        delete_queue_path(media),
        json!({ "queue": rows }).to_string(),
    )
}

/// Stamp `by.device` on unclaimed wireless rows whose localId this roll
/// contains. Only the device is asserted — the account stays absent, which
/// every reader already treats as "unknown", never "nobody".
fn adopt_unclaimed_rows(
    rows: &mut [Value],
    on_phone: &HashSet<&str>,
    me: &str,
    own: &Ownership,
) -> bool {
    let mut adopted = false;
    for r in rows.iter_mut() {
        // A row whose owner is no longer a paired device counts as unclaimed:
        // that phone is gone, and the roll in front of us is proof of who holds
        // the photo now. Without this those rows are stranded — no live device
        // matches the id, so nothing can prune them and nothing can claim them.
        let unclaimed = own.owner(row_owner(r)).is_none();
        let mine = r
            .get("path")
            .and_then(Value::as_str)
            .and_then(|p| p.strip_prefix(WIRELESS_PREFIX))
            .is_some_and(|local_id| on_phone.contains(local_id));
        if !unclaimed || !mine {
            continue;
        }
        match r.get_mut("by") {
            Some(Value::Object(by)) => {
                by.insert("device".to_string(), json!(me));
            }
            _ => r["by"] = json!({ "device": me }),
        }
        adopted = true;
    }
    adopted
}

/// Which phone holds this photo, per the manifest row written when it arrived.
fn owner_of(rows: &[Value], local_id: &str) -> Option<String> {
    let wire_path = format!("{WIRELESS_PREFIX}{local_id}");
    rows.iter()
        .find(|r| r.get("path").and_then(Value::as_str) == Some(wire_path.as_str()))
        .and_then(|r| r.get("by")?.get("device")?.as_str().map(String::from))
}

/// Apple Shifu's scan verdicts (blurry/dark/…), keyed by content hash. The
/// phone borrows these instead of re-implementing image analysis in Dart —
/// standalone gets the cheap detectors, paired gets the Mac's brains.
fn load_verdicts(media: &StoreRoot) -> HashMap<String, Vec<String>> {
    let Ok(text) = std::fs::read_to_string(flags_path(media)) else {
        return HashMap::new();
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return HashMap::new();
    };
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for item in doc
        .get("items")
        .and_then(|i| i.as_array())
        .into_iter()
        .flatten()
    {
        let Some(sha) = item.get("sha256").and_then(|s| s.as_str()) else {
            continue;
        };
        let flags: Vec<String> = item
            .get("flags")
            .and_then(|f| f.as_array())
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect();
        if !flags.is_empty() {
            // Byte-identical copies share a sha — union their flags.
            out.entry(sha.to_string()).or_default().extend(flags);
        }
    }
    for flags in out.values_mut() {
        flags.sort();
        flags.dedup();
    }
    out
}

// ---------------------------------------------------------------------------
// Shared jsonl helpers
// ---------------------------------------------------------------------------

fn load_jsonl(path: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn sha_set(rows: &[Value]) -> HashSet<String> {
    rows.iter()
        .filter_map(|r| Some(r.get("sha256")?.as_str()?.to_string()))
        .collect()
}

fn rewrite_jsonl(path: &Path, rows: &[&Value]) -> std::io::Result<()> {
    let tmp = path.with_extension("jsonl.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    for r in rows {
        writeln!(f, "{r}")?;
    }
    std::fs::rename(&tmp, path)
}

fn append_jsonl(path: &Path, row: &Value) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{row}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher)?;
    Ok(hex(&hasher.finalize()))
}

fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({"error": msg.into()}))).into_response()
}

// ---------------------------------------------------------------------------
// POST /api/media/manifest
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct ManifestBody {
    assets: Vec<ManifestAsset>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManifestAsset {
    local_id: String,
    sha256: String,
}

/// needed = not staged, not archived → upload. verified = hash-present in the
/// archive ledger → safe to delete on the phone. In staging but not archived →
/// absent from both (a later verify catches it once the archive copy lands).
pub(crate) async fn manifest_handler(
    headers: HeaderMap,
    Json(body): Json<ManifestBody>,
) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let asking = crate::server::api::pair::caller_device(&headers);
    let place = media.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let media = &place;
        (
            sha_set(&load_jsonl(&manifest_path(media))),
            backed_up(media),
            load_verdicts(media),
        )
    })
    .await;
    let Ok((staged, archived, all_verdicts)) = loaded else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "manifest load failed");
    };
    let mut needed = Vec::new();
    let mut verified = Vec::new();
    let mut verdicts = serde_json::Map::new();
    for a in &body.assets {
        if archived.contains(&a.sha256) {
            verified.push(a.local_id.clone());
        } else if !staged.contains(&a.sha256) {
            needed.push(a.local_id.clone());
        }
        if let Some(flags) = all_verdicts.get(&a.sha256) {
            verdicts.insert(a.local_id.clone(), json!(flags));
        }
    }
    // Mac-requested deletions ride every manifest reply; the phone executes
    // them via PhotoKit (system confirm) and reconcile clears the queue. Only
    // this phone's entries — another phone's localIds mean nothing here.
    let delete_requested = queue_for_device(&media, asking.as_deref());
    Json(json!({
        "needed": needed,
        "verified": verified,
        "verdicts": verdicts,
        "deleteRequested": delete_requested,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// POST /api/media/request-delete · GET /api/media/pending-deletes
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestDeleteBody {
    local_ids: Vec<String>,
    /// true = remove these ids from the queue (the Unqueue undo).
    #[serde(default)]
    cancel: bool,
}

/// The Mac review queues photos for on-phone deletion. The queue is intent,
/// not action: nothing is touched until the phone's user confirms the
/// PhotoKit dialog; cache rows stay until reconcile sees the photo gone.
/// `cancel: true` withdraws ids — queued intent stays reversible.
pub(crate) async fn request_delete_handler(
    headers: HeaderMap,
    Json(body): Json<RequestDeleteBody>,
) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    match tokio::task::spawn_blocking(move || queue_deletes(&media, body)).await {
        Ok(Ok(answer)) => Json(answer).into_response(),
        Ok(Err(e)) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("queue write: {e}"),
        ),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("queue task: {e}"),
        ),
    }
}

/// Change the phone-delete queue as `body` asks; how many are queued and how
/// many of those wait for a backup.
fn queue_deletes(media: &StoreRoot, body: RequestDeleteBody) -> std::io::Result<Value> {
    let _one = media_lock();
    let mut queue = load_delete_queue(media);
    if body.cancel {
        queue.retain(|e| !body.local_ids.contains(&e.local_id));
    } else {
        // Which phone to ask is a property of the photo, not of whoever is
        // clicking on the Mac — read it off the row written when it arrived.
        let rows = load_jsonl(&manifest_path(media));
        for id in body.local_ids {
            if queue.iter().any(|e| e.local_id == id) {
                continue;
            }
            let device = owner_of(&rows, &id);
            queue.push(DeleteEntry {
                local_id: id,
                device,
            });
        }
    }
    let n = queue.len();
    save_delete_queue(media, &queue)?;
    // Queued is not offered. A photo the Mac holds only in staging cannot be
    // handed to a phone to delete — reconcile would then remove the staged copy
    // and both would be gone — so it waits here until a backup archives it.
    // Saying how many are waiting is the difference between "queued" and
    // "queued, and one of them will not happen until you back up".
    let rows = load_jsonl(&manifest_path(media));
    let archived = backed_up(media);
    let restorable = restorable_local_ids(&rows, &archived);
    let blocked = queue
        .iter()
        .filter(|e| !restorable.contains(e.local_id.as_str()))
        .count();
    tracing::info!("[media] phone-delete queue now {n} ids ({blocked} awaiting backup)");
    Ok(json!({"queued": n, "blocked": blocked}))
}

/// The queue as the caller may see it. A phone reads it whenever a route to
/// the Mac appears — app start, resume, reconnect — and gets its own entries
/// plus unclaimed ones. A caller with no device identity is the Mac's own
/// Media page (loopback, no tunnel stamp): it owns the queue and sees all of
/// it — scoping it like a phone made every queued badge vanish on reload.
pub(crate) async fn pending_deletes_handler(headers: HeaderMap) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let asking = crate::server::api::pair::caller_device(&headers);
    let ids: Vec<String> = match asking {
        Some(dev) => queue_for_device(&media, Some(&dev)),
        // No device identity is the Mac's own Media page (loopback, no tunnel
        // stamp): it owns the queue and sees all of it, including the entries
        // waiting on a backup — scoping it like a phone made every queued badge
        // vanish on reload, and hiding the blocked ones would hide the reason.
        None => load_delete_queue(&media)
            .into_iter()
            .map(|e| e.local_id)
            .collect(),
    };
    Json(json!({ "localIds": ids })).into_response()
}

// ---------------------------------------------------------------------------
// POST /api/media/verify
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerifyBody {
    local_ids: Vec<String>,
}

pub(crate) async fn verify_handler(headers: HeaderMap, Json(body): Json<VerifyBody>) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let loaded = tokio::task::spawn_blocking(move || {
        (load_jsonl(&manifest_path(&media)), backed_up(&media))
    })
    .await;
    let Ok((rows, archived)) = loaded else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "verify load failed");
    };
    // localId → sha via the wireless manifest rows (last row wins, like the
    // pipeline's own by-path compaction).
    let mut sha_by_local_id: HashMap<&str, &str> = HashMap::new();
    for r in &rows {
        let (Some(path), Some(sha)) = (
            r.get("path").and_then(Value::as_str),
            r.get("sha256").and_then(Value::as_str),
        ) else {
            continue;
        };
        if let Some(local_id) = path.strip_prefix(WIRELESS_PREFIX) {
            sha_by_local_id.insert(local_id, sha);
        }
    }
    let verified: Vec<&String> = body
        .local_ids
        .iter()
        .filter(|id| {
            sha_by_local_id
                .get(id.as_str())
                .is_some_and(|sha| archived.contains(*sha))
        })
        .collect();
    Json(json!({"verified": verified})).into_response()
}

// ---------------------------------------------------------------------------
// POST /api/media/reconcile
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReconcileBody {
    all_local_ids: Vec<String>,
}

/// The mirror's delete leg (phone → Mac): after a sync the phone posts its
/// complete roll; wireless rows whose asset no longer exists on the phone are
/// pruned, along with staged files no surviving row references. The archive
/// is never touched — backup copies outlive phone deletions.
pub(crate) async fn reconcile_handler(
    headers: HeaderMap,
    Json(body): Json<ReconcileBody>,
) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let asking = crate::server::api::pair::caller_device(&headers);
    // An empty roll is indistinguishable from a client that failed to index
    // (e.g. Photos permission revoked) — never treat it as "delete everything".
    if body.all_local_ids.is_empty() {
        return Json(json!({"pruned": 0})).into_response();
    }
    let place = media.clone();
    let pruned = tokio::task::spawn_blocking(move || {
        reconcile_wireless(&place, &body.all_local_ids, asking.as_deref())
    })
    .await;
    match pruned {
        Ok(Ok(n)) => {
            if n > 0 {
                tracing::info!("[media] reconcile pruned {n} wireless rows");
                schedule_wireless_scan(&media); // flags must drop the pruned items
            }
            Json(json!({"pruned": n})).into_response()
        }
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("reconcile task: {e}"),
        ),
    }
}

fn reconcile_wireless(
    media: &StoreRoot,
    all: &[String],
    asking: Option<&str>,
) -> anyhow::Result<usize> {
    let _one = media_lock();
    let on_phone: HashSet<&str> = all.iter().map(String::as_str).collect();
    let mut rows = load_jsonl(&manifest_path(media));
    // A roll speaks only for its own phone. What makes a row nobody claims
    // ambiguous is another LIVE device owning wireless rows here — see
    // [`Ownership`], which is also what lets a row left behind by an unpaired
    // phone be reached again.
    let own = Ownership::new(&rows, asking);
    let speaks_for = |owner: Option<&str>| own.speaks_for(owner);

    // ADOPTION, before any pruning: an unclaimed row whose localId appears in
    // this roll is this phone's — localIds are phone-minted, so presence is
    // proof of ownership where absence stays ambiguous.
    let mut queue = load_delete_queue(media);
    let mut adopted = false;
    if let Some(me) = asking {
        for e in queue.iter_mut() {
            if own.owner(e.device.as_deref()).is_none() && on_phone.contains(e.local_id.as_str()) {
                e.device = Some(me.to_string());
                adopted = true;
            }
        }
    }

    // Queue entries whose photo is no longer on the phone are done (executed,
    // or deleted by hand) — the roll report is the ack, no protocol needed.
    let live: Vec<DeleteEntry> = queue
        .iter()
        .filter(|e| !speaks_for(e.device.as_deref()) || on_phone.contains(e.local_id.as_str()))
        .cloned()
        .collect();
    if adopted || live.len() != queue.len() {
        let _ = save_delete_queue(media, &live);
    }
    let rows_adopted = match asking {
        Some(me) => adopt_unclaimed_rows(&mut rows, &on_phone, me, &own),
        None => false,
    };
    let gone = |r: &Value| {
        if !speaks_for(row_owner(r)) {
            return false;
        }
        r.get("path")
            .and_then(Value::as_str)
            .and_then(|p| p.strip_prefix(WIRELESS_PREFIX))
            .is_some_and(|local_id| !on_phone.contains(local_id))
    };
    let (pruned, kept): (Vec<&Value>, Vec<&Value>) = rows.iter().partition(|r| gone(r));
    if pruned.is_empty() {
        if rows_adopted {
            rewrite_jsonl(&manifest_path(media), &kept)?;
        }
        return Ok(0);
    }
    let referenced: HashSet<&str> = kept
        .iter()
        .filter_map(|r| r.get("staged").and_then(Value::as_str))
        .collect();
    for r in &pruned {
        if let Some(staged) = r.get("staged").and_then(Value::as_str) {
            if !referenced.contains(staged) {
                let _ = std::fs::remove_file(staging_dir(media).join(staged));
            }
        }
    }
    rewrite_jsonl(&manifest_path(media), &kept)?;
    Ok(pruned.len())
}

// ---------------------------------------------------------------------------
// POST /api/media/backup
// ---------------------------------------------------------------------------

/// The explicit backup step, phone-triggered: copy every staged wireless
/// original into the account's originals (`StoreRoot::originals`) with a
/// re-hash verify and append the ledger — the same gate the USB flow's Back
/// up all writes. Idempotent.
pub(crate) async fn backup_handler(headers: HeaderMap) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let done = tokio::task::spawn_blocking(move || backup_wireless(&media)).await;
    match done {
        Ok(Ok((archived, failed))) => {
            if archived > 0 {
                tracing::info!("[media] phone backup archived {archived} originals");
            }
            Json(json!({"archived": archived, "failed": failed})).into_response()
        }
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("backup task: {e}"),
        ),
    }
}

fn backup_wireless(media: &StoreRoot) -> anyhow::Result<(usize, usize)> {
    let _one = media_lock();
    let rows = load_jsonl(&manifest_path(media));
    let archived_shas = backed_up(media);
    // One stamp for the whole run. Reading the clock per file split a long
    // backup across two `<run>` directories when it crossed midnight — the same
    // run, filed under two dates, which is exactly what `<run>` is meant to
    // deny.
    let run = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut done = HashSet::new();
    let (mut archived, mut failed) = (0usize, 0usize);
    for r in &rows {
        let is_wireless = r
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| p.starts_with(WIRELESS_PREFIX));
        let (Some(sha), Some(staged)) = (
            r.get("sha256").and_then(Value::as_str),
            r.get("staged").and_then(Value::as_str),
        ) else {
            continue;
        };
        if !is_wireless || archived_shas.contains(sha) || !done.insert(sha.to_string()) {
            continue;
        }
        if !staging_dir(media).join(staged).exists() {
            continue;
        }
        // staged rel is `wireless/<sha12>-<original filename>`
        let filename = staged
            .strip_prefix(WIRELESS_PREFIX)
            .and_then(|n| n.get(13..))
            .unwrap_or(staged);
        let created_ms = r.get("mtime").and_then(Value::as_i64).map(|s| s * 1000);
        let size = r.get("size").and_then(Value::as_u64).unwrap_or(0);
        // Attribution rides from the manifest row written at upload time —
        // backup is a Mac-side action, so "who is connected now" is the wrong
        // answer and may be nobody.
        let by = r.get("by").cloned();
        match ensure_archived(
            media,
            sha,
            created_ms,
            filename,
            staged,
            size,
            by,
            &archived_shas,
            &run,
        ) {
            Ok(()) => archived += 1,
            Err(e) => {
                tracing::warn!("[media] backup failed for {staged}: {e}");
                failed += 1;
            }
        }
    }
    Ok((archived, failed))
}

/// Wireless syncs analyze themselves: once ingests go quiet for
/// [`SCAN_QUIESCE`], run the Media pipeline's `scan` (analyzers over staging —
/// no phone involved) so synced photos get dupe/blurry/dark verdicts without
/// a Media-tab visit, and the phone sees them on its next manifest call.
/// Only a backup a pipeline reads (`StoreRoot::media_scanner`: the home
/// account's) is scanned.
pub(crate) fn schedule_wireless_scan(media: &StoreRoot) {
    use std::sync::atomic::Ordering;
    let Some(scanner) = media.media_scanner() else {
        return;
    };
    let records = media.dir().to_path_buf();
    let gen = SCAN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    tokio::spawn(async move {
        tokio::time::sleep(SCAN_QUIESCE).await;
        if SCAN_GEN.load(Ordering::SeqCst) != gen {
            return; // a newer ingest re-armed the timer
        }
        let _running = SCAN_RUNNING.lock().await;
        if SCAN_GEN.load(Ordering::SeqCst) != gen {
            return; // more uploads landed while a previous scan ran
        }
        run_media_scan(&scanner, &records).await;
    });
}

/// Invoke the Media pipeline's `scan` of the app at `scanner` with its own
/// venv python, kept in the backup's `records`. Silently a no-op until the
/// user has run the Media tab's one-time setup — without the venv there are
/// no analyzers to run.
async fn run_media_scan(scanner: &Path, records: &Path) {
    let py = records.join("venv").join("bin").join("python");
    let pipeline = scanner
        .join("scripts")
        .join("media")
        .join("media_pipeline.py");
    if !py.exists() || !pipeline.exists() {
        return;
    }
    tracing::info!("[media] wireless sync quiesced — running pipeline scan");
    match tokio::process::Command::new(&py)
        .arg(&pipeline)
        .arg("scan")
        .output()
        .await
    {
        Ok(out) if out.status.success() => {
            tracing::info!("[media] post-sync scan done");
        }
        Ok(out) => tracing::warn!(
            "[media] post-sync scan failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(e) => tracing::warn!("[media] post-sync scan spawn failed: {e}"),
    }
}

pub(crate) fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "asset".to_string()
    } else {
        trimmed
    }
}

/// Stage + manifest row, under [`media_lock`]. Each step no-ops if a previous
/// (possibly partial) run already did it, keyed by content hash.
///
/// Sync is a MIRROR, not a backup: ingest deliberately does NOT archive.
/// The archive copy (+ ledger row, the phone's delete gate) happens only in
/// the explicit backup step (`backup_handler` / the Mac's Back up all).
#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_ingest(
    media: &StoreRoot,
    local_id: &str,
    sha: &str,
    created_ms: Option<i64>,
    filename: &str,
    tmp: &Path,
    size: u64,
    by: Option<crate::server::api::pair::Actor>,
) -> anyhow::Result<()> {
    let _one = media_lock();
    let rows = load_jsonl(&manifest_path(media));
    let staged_rel = ensure_staged(media, &rows, sha, filename, tmp)?;
    ensure_wireless_row(
        media,
        &rows,
        (local_id, sha, created_ms),
        &staged_rel,
        size,
        by,
    )?;
    Ok(())
}

/// Land the temp file in staging unless this content is already staged; either
/// way return a staged rel path holding the bytes (archive copies from it).
fn ensure_staged(
    media: &StoreRoot,
    rows: &[Value],
    sha: &str,
    filename: &str,
    tmp: &Path,
) -> anyhow::Result<String> {
    let existing = rows.iter().find_map(|r| {
        let staged = r.get("staged")?.as_str()?;
        (r.get("sha256")?.as_str()? == sha && staging_dir(media).join(staged).exists())
            .then(|| staged.to_string())
    });
    if let Some(rel) = existing {
        let _ = std::fs::remove_file(tmp);
        return Ok(rel);
    }
    let rel = format!("{WIRELESS_PREFIX}{}-{filename}", &sha[..12]);
    let dest = staging_dir(media).join(&rel);
    std::fs::create_dir_all(dest.parent().unwrap_or(&staging_dir(media)))?;
    std::fs::rename(tmp, &dest)?;
    Ok(rel)
}

/// Copy the staged file into the archive root with a re-hash verify, then
/// append the ledger row the Media pipeline's remove leg trusts.
/// Copy one staged original into the archive and record it.
///
/// `known` is the caller's already-loaded set of archived shas. It is required
/// rather than optional because rebuilding it here re-read and re-parsed the
/// whole ledger once per file: a 1,000-photo backup against a 3,000-row ledger
/// did three million redundant line parses.
#[allow(clippy::too_many_arguments)]
fn ensure_archived(
    media: &StoreRoot,
    sha: &str,
    created_ms: Option<i64>,
    filename: &str,
    staged_rel: &str,
    size: u64,
    by: Option<Value>,
    known: &HashSet<String>,
    run: &str,
) -> anyhow::Result<()> {
    let ledger = ledger_path(media);
    if known.contains(sha) {
        return Ok(());
    }
    let created = created_ms
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|dt| dt.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now);
    let originals = media
        .originals()
        .ok_or_else(|| anyhow::anyhow!("not a Photos backup"))?;
    let dest_dir = originals
        .join(run)
        .join(created.format("%Y").to_string())
        .join(created.format("%m").to_string());
    std::fs::create_dir_all(&dest_dir)?;
    let dest = unique_dest(&dest_dir, filename, sha)?;
    if !dest.exists() {
        std::fs::copy(staging_dir(media).join(staged_rel), &dest)?;
        if sha256_file(&dest)? != sha {
            let _ = std::fs::remove_file(&dest);
            anyhow::bail!("archive copy failed hash verify");
        }
    }
    let mut row =
        json!({"sha256": sha, "dest": dest.to_string_lossy(), "size": size, "at": now_iso()});
    // Content dedupes by sha, so the first phone to get a copy archived owns
    // the row. There is one file; it came from someone.
    if let Some(a) = by {
        stamp_xattr(&dest, &a);
        row["by"] = a;
    }
    append_jsonl(&ledger, &row)?;
    Ok(())
}

/// Mirror the ledger's `by` onto the file itself, so Finder and Spotlight can
/// answer "whose is this" without Linggen running.
///
/// An export, never the record: extended attributes do not survive a zip, a
/// non-native filesystem, or most upload paths, and the archive already writes
/// to external disks. The ledger stays the truth; this is a convenience that is
/// allowed to be missing. Deliberately does not touch the bytes — rewriting the
/// file would change its sha256, which is the delete gate.
#[cfg(unix)]
fn stamp_xattr(dest: &Path, by: &Value) {
    let out = std::process::Command::new("xattr")
        .args(["-w", "com.linggen.by", &by.to_string()])
        .arg(dest)
        .output();
    if let Ok(o) = out {
        if !o.status.success() {
            tracing::debug!("[media] xattr stamp skipped for {}", dest.display());
        }
    }
}

#[cfg(not(unix))]
fn stamp_xattr(_dest: &Path, _by: &Value) {}

/// First free name in the archive dir for this content: reuse an existing file
/// only when it already holds these exact bytes, else suffix -1, -2, …
fn unique_dest(dir: &Path, filename: &str, sha: &str) -> anyhow::Result<PathBuf> {
    let (stem, ext) = match filename.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (filename.to_string(), String::new()),
    };
    for n in 0..1000 {
        let name = if n == 0 {
            format!("{stem}{ext}")
        } else {
            format!("{stem}-{n}{ext}")
        };
        let candidate = dir.join(name);
        if !candidate.exists() || sha256_file(&candidate)? == sha {
            return Ok(candidate);
        }
    }
    anyhow::bail!("no free archive name for {filename}")
}

/// Verify maps localId → sha through a `wireless/…` manifest row; make sure
/// one exists for this asset (the staged bytes may sit under a USB row).
fn ensure_wireless_row(
    media: &StoreRoot,
    rows: &[Value],
    (local_id, sha, created_ms): (&str, &str, Option<i64>),
    staged_rel: &str,
    size: u64,
    by: Option<crate::server::api::pair::Actor>,
) -> anyhow::Result<()> {
    let wire_path = format!("{WIRELESS_PREFIX}{local_id}");
    let already = rows.iter().any(|r| {
        r.get("path").and_then(Value::as_str) == Some(wire_path.as_str())
            && r.get("sha256").and_then(Value::as_str) == Some(sha)
    });
    if already {
        return Ok(());
    }
    let mtime = created_ms
        .map(|ms| ms / 1000)
        .unwrap_or_else(|| chrono::Local::now().timestamp());
    let mut row = json!({"path": wire_path, "size": size, "mtime": mtime, "sha256": sha, "staged": staged_rel});
    // Whose phone sent it. Absent for an anonymous peer and for the USB pull —
    // a row with no `by` means "we don't know", never "nobody".
    if let Some(a) = by {
        row["by"] = serde_json::to_value(a).unwrap_or(Value::Null);
    }
    append_jsonl(&manifest_path(media), &row)?;
    Ok(())
}

// ---------------------------------------------------------------------------

/// The scoping rules — who may prune, adopt, or be asked to delete what.
///
/// These are the branches most likely to delete the wrong person's photos, and
/// they had no tests at all. Everything here is pure over parsed rows, so the
/// pairing list and the two ledgers are arguments rather than files.
#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "phone-a";
    const B: &str = "phone-b";
    const GONE: &str = "phone-unpaired";

    fn row(local_id: &str, sha: &str, owner: Option<&str>) -> Value {
        let mut r = json!({
            "path": format!("{WIRELESS_PREFIX}{local_id}"),
            "sha256": sha,
            "staged": format!("{WIRELESS_PREFIX}{}-x.heic", &sha[..12.min(sha.len())]),
        });
        if let Some(o) = owner {
            r["by"] = json!({"device": o});
        }
        r
    }

    fn live(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn own(rows: &[Value], asking: Option<&str>, paired: &[&str]) -> Ownership {
        Ownership::from_parts(rows, asking, live(paired))
    }

    #[test]
    fn a_phone_speaks_for_its_own_rows_and_no_others() {
        let rows = vec![row("a1", "aaa", Some(A)), row("b1", "bbb", Some(B))];
        let o = own(&rows, Some(A), &[A, B]);
        assert!(o.speaks_for(Some(A)));
        assert!(!o.speaks_for(Some(B)));
    }

    #[test]
    fn ambiguity_is_a_property_of_the_manifest_not_the_pairing_list() {
        // Four paired rows, three of them simulators that never uploaded. The
        // old count-the-list test read this as ambiguous forever, so an
        // unclaimed row could never be pruned by anyone.
        let rows = vec![row("a1", "aaa", Some(A)), row("u1", "uuu", None)];
        let o = own(&rows, Some(A), &[A, "sim-1", "sim-2", "sim-3"]);
        assert!(o.alone, "no other live device owns anything here");
        assert!(o.speaks_for(None), "so the unclaimed row is this phone's");
    }

    #[test]
    fn a_second_live_owner_makes_unclaimed_rows_untouchable() {
        let rows = vec![row("a1", "aaa", Some(A)), row("b1", "bbb", Some(B))];
        let o = own(&rows, Some(A), &[A, B]);
        assert!(!o.alone);
        assert!(
            !o.speaks_for(None),
            "guessing would delete someone's photos"
        );
    }

    #[test]
    fn a_row_left_by_an_unpaired_phone_is_reachable_again() {
        // It used to be stranded: no live device matched the id, so nothing
        // could prune it, and adoption skipped it because it looked claimed.
        let rows = vec![row("g1", "ggg", Some(GONE))];
        let o = own(&rows, Some(A), &[A]);
        assert!(o.owner(Some(GONE)).is_none(), "that phone is gone");
        assert!(o.alone, "a dead owner is not another live owner");
        assert!(o.speaks_for(Some(GONE)));
    }

    #[test]
    fn adoption_claims_unclaimed_and_orphaned_rows_that_are_on_the_roll() {
        let mut rows = vec![
            row("u1", "uuu", None),
            row("g1", "ggg", Some(GONE)),
            row("b1", "bbb", Some(B)),
            row("u2", "vvv", None),
        ];
        let o = own(&rows, Some(A), &[A, B]);
        let on_phone: HashSet<&str> = ["u1", "g1", "b1"].into_iter().collect();

        assert!(adopt_unclaimed_rows(&mut rows, &on_phone, A, &o));

        assert_eq!(
            row_owner(&rows[0]),
            Some(A),
            "presence is proof of ownership"
        );
        assert_eq!(row_owner(&rows[1]), Some(A), "the dead owner's row too");
        assert_eq!(row_owner(&rows[2]), Some(B), "never another live phone's");
        assert_eq!(row_owner(&rows[3]), None, "absence stays ambiguous");
    }

    #[test]
    fn only_archived_photos_may_be_offered_for_deletion() {
        // The whole point: a photo the Mac holds only in staging would have its
        // one Mac copy pruned by the very reconcile that reports the delete.
        let rows = vec![row("a1", "aaa", Some(A)), row("a2", "bbb", Some(A))];
        let archived: HashSet<String> = ["aaa".to_string()].into_iter().collect();
        let restorable = restorable_local_ids(&rows, &archived);
        assert!(restorable.contains("a1"));
        assert!(!restorable.contains("a2"), "staged is not backed up");
    }

    #[test]
    fn a_copy_removed_from_the_backup_folder_is_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().join("there.heic");
        std::fs::write(&there, b"x").unwrap();
        assert!(!is_gone(&there));
        assert!(is_gone(&dir.path().join("trashed.heic")));
        assert!(
            !is_gone(Path::new("/Volumes/No Such Disk 7f3a/a.heic")),
            "unplugged"
        );
    }

    #[test]
    fn the_ledger_is_read_as_a_backup_in_one_place() {
        let code = include_str!("media.rs").split("mod tests").next().unwrap();
        let reads = code.matches("load_jsonl(&ledger_path").count();
        assert_eq!(
            reads, 1,
            "ask backed_up(): a ledger row alone does not say the file is there"
        );
    }

    #[test]
    fn a_queue_entry_reaches_its_own_phone_and_unclaimed_ones_reach_everybody() {
        let rows = vec![row("a1", "aaa", Some(A)), row("b1", "bbb", Some(B))];
        let o = own(&rows, Some(A), &[A, B]);
        let mine = DeleteEntry {
            local_id: "a1".into(),
            device: Some(A.into()),
        };
        let theirs = DeleteEntry {
            local_id: "b1".into(),
            device: Some(B.into()),
        };
        let nobodys = DeleteEntry {
            local_id: "u1".into(),
            device: None,
        };
        let orphan = DeleteEntry {
            local_id: "g1".into(),
            device: Some(GONE.into()),
        };
        assert!(mine.concerns(&o));
        assert!(!theirs.concerns(&o));
        assert!(nobodys.concerns(&o));
        assert!(orphan.concerns(&o), "its phone is gone; anyone may answer");
    }

    #[test]
    fn a_caller_with_no_device_identity_gets_only_unclaimed_entries() {
        let rows = vec![row("a1", "aaa", Some(A))];
        let o = own(&rows, None, &[A]);
        let mine = DeleteEntry {
            local_id: "a1".into(),
            device: Some(A.into()),
        };
        let nobodys = DeleteEntry {
            local_id: "u1".into(),
            device: None,
        };
        assert!(!mine.concerns(&o));
        assert!(nobodys.concerns(&o));
    }
}

#[cfg(test)]
mod lock_tests {
    /// The media files (manifest, archive ledger, phone-delete queue) have one
    /// lock in this process, [`super::media_lock`]. A function that writes one
    /// of them holds it, or is a step called only by functions that hold it.
    /// A writer that does neither fails here.
    #[test]
    fn every_write_of_the_media_files_holds_the_one_lock() {
        let text = include_str!("media.rs");
        let code = text.split("#[cfg(test)]").next().unwrap_or("");
        let fns: Vec<(&str, &str)> = code
            .split("\nfn ")
            .flat_map(|chunk| chunk.split("\npub(crate) fn "))
            .flat_map(|chunk| chunk.split("\npub(crate) async fn "))
            .skip(1)
            .map(|body| (body.split(['(', '<']).next().unwrap_or(body), body))
            .collect();
        const WRITES: &[&str] = &[
            "rewrite_jsonl(&manifest_path(media)",
            "append_jsonl(&manifest_path(media)",
            "append_jsonl(&ledger",
            "save_delete_queue(media, &",
            "std::fs::rename(tmp",
            "remove_file(staging_dir(media)",
        ];
        let holds = |body: &str| body.contains("media_lock()");
        let writers: Vec<&(&str, &str)> = fns
            .iter()
            .filter(|(_, body)| WRITES.iter().any(|w| body.contains(w)))
            .collect();
        let names: Vec<&str> = writers.iter().map(|w| w.0).collect();
        assert_eq!(
            names,
            [
                "queue_deletes",
                "reconcile_wireless",
                "ensure_staged",
                "ensure_archived",
                "ensure_wireless_row"
            ],
            "the writers of the media files"
        );
        for (name, body) in &writers {
            if holds(body) {
                continue;
            }
            let call = format!("{name}(");
            let callers: Vec<&(&str, &str)> = fns
                .iter()
                .filter(|(n, b)| n != name && b.contains(&call))
                .collect();
            assert!(
                !callers.is_empty(),
                "{name} writes a media file and nothing calls it"
            );
            for (caller, body) in callers {
                assert!(
                    holds(body),
                    "{name} writes a media file without the lock, called by {caller} which does not hold it"
                );
            }
        }
    }
}
