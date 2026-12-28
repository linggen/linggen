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
//!   same ledger the pipeline's `remove` leg trusts;
//! - `photos.jsonl` says what each photo on a phone is made of, and
//!   [`photo::whole`] alone says whether the ledger holds all of it: the
//!   phone's delete gate, asked by the manifest, verify and the delete queue.

pub(crate) mod photo;

use photo::{Archive, Part, Photo, CURRENT};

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

fn photos_path(media: &StoreRoot) -> PathBuf {
    media.dir().join("photos.jsonl")
}

/// Every photo the phones have said the parts of.
fn declared(media: &StoreRoot) -> HashMap<String, Photo> {
    photo::declared(load_jsonl(&photos_path(media)))
}

/// The copies this Mac holds, as far as it can tell now: the ledger's rows,
/// less the ones whose file is gone from where it was put. The ONE reading of
/// the ledger, because "backed up" lets a phone delete its copy, and a person
/// may empty the backup folder in Finder without the ledger hearing.
fn ledger(media: &StoreRoot) -> Vec<(String, PathBuf)> {
    load_jsonl(&ledger_path(media))
        .iter()
        .filter_map(|r| {
            let dest = PathBuf::from(r.get("dest")?.as_str()?);
            Some((r.get("sha256")?.as_str()?.to_string(), dest))
        })
        .filter(|(_, dest)| !is_gone(dest))
        .collect()
}

/// Sha → its copy, the first one filed. What [`photo::whole`] is asked with;
/// a sha here says nothing about the rest of a photo.
fn backed_up(media: &StoreRoot) -> Archive {
    let mut copies = Archive::new();
    for (sha, dest) in ledger(media) {
        copies.entry(sha).or_insert(dest);
    }
    copies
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
/// Two things that comparing the `by.device` string alone would miss:
///
/// - An owner that is **no longer paired** is a phone that was unpaired or
///   reset. Its rows read as unowned, which keeps them in reach of the same
///   adopt-then-prune path everything else uses.
/// - `alone` is a property of the MANIFEST, not of the pairing list. That list
///   keeps every simulator and retired phone ever paired: by it, a Mac with
///   one real phone would stay "ambiguous", and an unclaimed row absent from
///   the roll could never be pruned. What actually makes a row ambiguous is another LIVE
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

/// The queue as one phone may see it: its own entries (plus unclaimed ones),
/// minus every photo this Mac does not hold all of. A queued deletion is an
/// instruction to destroy the phone's copy; what the Mac holds only in
/// `staging/` goes the moment the photo leaves the roll, and what it never got
/// goes with the photo. The daemon is the only place that knows the ledger,
/// so the gate lives here rather than in either UI.
fn queue_for_device(media: &StoreRoot, asking: Option<&str>) -> Vec<String> {
    let own = Ownership::new(&load_jsonl(&manifest_path(media)), asking);
    let archive = backed_up(media);
    let photos = declared(media);
    load_delete_queue(media)
        .into_iter()
        .filter(|e| e.concerns(&own) && photo::whole(photos.get(&e.local_id), &archive))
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
        let mine = photo::of_row(r).is_some_and(|(local_id, _)| on_phone.contains(local_id));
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
    rows.iter()
        .filter(|r| photo::of_row(r).is_some_and(|(id, _)| id == local_id))
        .find_map(|r| row_owner(r).map(String::from))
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
    append_all_jsonl(path, std::slice::from_ref(row))
}

/// Makes the file, even for no rows.
fn append_all_jsonl(path: &Path, rows: &[Value]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let lines: String = rows.iter().map(|r| format!("{r}\n")).collect();
    f.write_all(lines.as_bytes())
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
    #[serde(default)]
    filename: String,
    /// What the photo is made of. Absent from a phone app older than this:
    /// its photos sync, and none is called backed up.
    #[serde(default)]
    parts: Vec<Part>,
}

/// What this Mac needs of the photos asked about, and which it holds whole.
///
/// `whole` (and `verified`, the name older phones read) = safe to delete on
/// the phone. `missing` = by photo, the parts not in the archive yet.
/// `neededParts` = the ones not on this Mac at all → upload; `needed` = the
/// photos whose picture itself is. In staging but not archived → absent from
/// both (the manifest is asked again once the archive copy lands).
///
/// An empty question is how a phone learns whether this Mac takes parts: the
/// answer has `whole`.
pub(crate) async fn manifest_handler(
    headers: HeaderMap,
    Json(body): Json<ManifestBody>,
) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let asking = crate::server::api::pair::caller_device(&headers);
    let answered = tokio::task::spawn_blocking(move || {
        answer_manifest(&media, body.assets, asking.as_deref())
    })
    .await;
    match answered {
        Ok(Ok(answer)) => Json(answer).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("manifest: {e}")),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("manifest task: {e}"),
        ),
    }
}

fn answer_manifest(
    media: &StoreRoot,
    assets: Vec<ManifestAsset>,
    asking: Option<&str>,
) -> anyhow::Result<Value> {
    let photos: Vec<Photo> = assets
        .iter()
        .filter(|a| !a.parts.is_empty())
        .map(|a| Photo {
            local_id: a.local_id.clone(),
            filename: a.filename.clone(),
            parts: a.parts.clone(),
            by: asking.map(|d| json!({ "device": d })),
        })
        .collect();
    // An older phone names no parts: it leaves the once-only step to the first phone that does.
    let asks_by_parts = assets.is_empty() || !photos.is_empty();
    if asks_by_parts && !photos_path(media).exists() {
        record_cable_movies(media)?;
    }
    declare(media, &photos)?;

    let staged = sha_set(&load_jsonl(&manifest_path(media)));
    let archive = backed_up(media);
    let on_mac = |sha: &str| archive.contains_key(sha) || staged.contains(sha);
    let all_verdicts = load_verdicts(media);
    let needed: Vec<&str> = assets
        .iter()
        .filter(|a| !on_mac(&a.sha256))
        .map(|a| a.local_id.as_str())
        .collect();
    let verdicts: serde_json::Map<String, Value> = assets
        .iter()
        .filter_map(|a| Some((a.local_id.clone(), json!(all_verdicts.get(&a.sha256)?))))
        .collect();
    let needed_parts: Vec<Value> = photos
        .iter()
        .flat_map(|p| p.parts.iter().map(move |part| (p, part)))
        .filter(|(_, part)| part.sha256.as_ref().is_some_and(|sha| !on_mac(sha)))
        .map(|(p, part)| json!({"localId": p.local_id, "role": part.role}))
        .collect();
    let (whole, short): (Vec<&Photo>, Vec<&Photo>) =
        photos.iter().partition(|p| photo::whole(Some(p), &archive));
    let whole: Vec<&str> = whole.iter().map(|p| p.local_id.as_str()).collect();
    let missing: serde_json::Map<String, Value> = short
        .iter()
        .filter_map(|p| {
            Some((
                p.local_id.clone(),
                json!(photo::missing(Some(p), &archive)?),
            ))
        })
        .collect();
    Ok(json!({
        "needed": needed,
        "verified": whole,
        "whole": whole,
        "missing": missing,
        "neededParts": needed_parts,
        "verdicts": verdicts,
        // Mac-requested deletions ride every manifest reply; the phone executes
        // them via PhotoKit (system confirm) and reconcile clears the queue. Only
        // this phone's entries — another phone's localIds mean nothing here.
        "deleteRequested": queue_for_device(media, asking),
    }))
}

/// Keep what a phone says its photos are made of. Only what changed is
/// written, so asking again about ten thousand photos writes nothing.
fn declare(media: &StoreRoot, photos: &[Photo]) -> anyhow::Result<()> {
    let _one = media_lock();
    let known = declared(media);
    let news: Vec<Value> = photos
        .iter()
        .filter(|p| known.get(&p.local_id) != Some(*p))
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()?;
    // Nothing to keep makes no file: `photos.jsonl` says record_cable_movies is done.
    if !news.is_empty() {
        append_all_jsonl(&photos_path(media), &news)?;
    }
    Ok(())
}

/// Once, before the first photo is judged by its parts: earlier cable backups
/// copied Live Photos' movies without a ledger row. They are backed up, so
/// they are recorded, not sent again. Done when `photos.jsonl` exists; cut
/// off, it goes on where it stopped.
fn record_cable_movies(media: &StoreRoot) -> anyhow::Result<()> {
    std::fs::create_dir_all(media.dir())?;
    let recorded: HashSet<PathBuf> = ledger(media).into_iter().map(|(_, dest)| dest).collect();
    for movie in photo::unrecorded_movies(&recorded) {
        // One that cannot be read stays unrecorded: the phone sends it again.
        let (Ok(sha), Ok(meta)) = (sha256_file(&movie), std::fs::metadata(&movie)) else {
            continue;
        };
        let row = json!({"sha256": sha, "dest": movie.to_string_lossy(),
            "size": meta.len(), "at": now_iso()});
        let _one = media_lock();
        append_jsonl(&ledger_path(media), &row)?;
    }
    let _one = media_lock();
    append_all_jsonl(&photos_path(media), &[])?;
    Ok(())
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
    // Queued is not offered: a photo the Mac does not hold whole waits here
    // until a backup archives all of it.
    // Saying how many are waiting is the difference between "queued" and
    // "queued, and one of them will not happen until you back up".
    let archive = backed_up(media);
    let photos = declared(media);
    let blocked = queue
        .iter()
        .filter(|e| !photo::whole(photos.get(&e.local_id), &archive))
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

/// Older phone apps ask this after a backup. They never say what a photo is
/// made of, so for them nothing is whole.
pub(crate) async fn verify_handler(headers: HeaderMap, Json(body): Json<VerifyBody>) -> Response {
    let media = match crate::server::person::store_of(&headers, Store::Media) {
        Ok(place) => place,
        Err(refused) => return refused,
    };
    let loaded = tokio::task::spawn_blocking(move || (declared(&media), backed_up(&media))).await;
    let Ok((photos, archive)) = loaded else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "verify load failed");
    };
    let verified: Vec<&String> = body
        .local_ids
        .iter()
        .filter(|id| photo::whole(photos.get(*id), &archive))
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
        photo::of_row(r).is_some_and(|(local_id, _)| !on_phone.contains(local_id))
    };
    // What this roll no longer holds is not declared any more; superseded
    // lines go with it.
    let lines = load_jsonl(&photos_path(media));
    let before = lines.len();
    let mut photos = photo::declared(lines);
    photos.retain(|id, p| on_phone.contains(id.as_str()) || !speaks_for(p.owner()));
    if photos.len() != before {
        let kept: Vec<Value> = photos.values().map(|p| json!(p)).collect();
        rewrite_jsonl(&photos_path(media), &kept.iter().collect::<Vec<_>>())?;
    }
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

/// One staged file on its way into the archive.
struct Waiting<'a> {
    row: &'a Value,
    sha: &'a str,
    staged: &'a str,
}

fn backup_wireless(media: &StoreRoot) -> anyhow::Result<(usize, usize)> {
    let _one = media_lock();
    let rows = load_jsonl(&manifest_path(media));
    let archive = backed_up(media);
    let photos = declared(media);
    // One stamp for the whole run. Reading the clock per file split a long
    // backup across two `<run>` directories when it crossed midnight — the same
    // run, filed under two dates, which is exactly what `<run>` is meant to
    // deny.
    let run = crate::days::calendar_today();
    let mut seen = HashSet::new();
    // Files of one photo are named together. One that is no part of the photo
    // as declared (an older edit; a phone that declares nothing) goes alone.
    let mut groups: Vec<(Option<&Photo>, Vec<Waiting>)> = Vec::new();
    let mut group_of: HashMap<&str, usize> = HashMap::new();
    for row in &rows {
        let text = |k: &str| row.get(k).and_then(Value::as_str);
        let (Some((local_id, _)), Some(sha), Some(staged)) =
            (photo::of_row(row), text("sha256"), text("staged"))
        else {
            continue;
        };
        if archive.contains_key(sha)
            || !staging_dir(media).join(staged).exists()
            || !seen.insert(sha)
        {
            continue;
        }
        let file = Waiting { row, sha, staged };
        let Some(photo) = photos.get(local_id).filter(|p| p.part_of(sha).is_some()) else {
            groups.push((None, vec![file]));
            continue;
        };
        let at = *group_of.entry(local_id).or_insert_with(|| {
            groups.push((Some(photo), Vec::new()));
            groups.len() - 1
        });
        groups[at].1.push(file);
    }
    let (mut archived, mut failed) = (0usize, 0usize);
    for (photo, files) in &groups {
        let dests = match destinations(media, *photo, files, &archive, &run) {
            Ok(dests) => dests,
            Err(e) => {
                tracing::warn!("[media] backup has no place for {}: {e}", files[0].staged);
                failed += files.len();
                continue;
            }
        };
        for (file, dest) in files.iter().zip(&dests) {
            match ensure_archived(media, *photo, file, dest) {
                Ok(()) => archived += 1,
                Err(e) => {
                    tracing::warn!("[media] backup failed for {}: {e}", file.staged);
                    failed += 1;
                }
            }
        }
    }
    Ok((archived, failed))
}

/// Where the files of one photo go: beside the part of it already in this
/// folder, under that file's stem; else `<run>/<year>/<month>/` under the name
/// it was taken with.
fn destinations(
    media: &StoreRoot,
    photo: Option<&Photo>,
    files: &[Waiting],
    archive: &Archive,
    run: &str,
) -> anyhow::Result<Vec<PathBuf>> {
    let originals = media
        .originals()
        .ok_or_else(|| anyhow::anyhow!("not a Photos backup"))?;
    let filed = photo.and_then(|p| {
        let there = |part: &Part| {
            let dest = archive.get(part.sha256.as_ref()?)?;
            let dir = dest
                .parent()
                .filter(|d| d.starts_with(&originals) && d.is_dir())?;
            Some((dir.to_path_buf(), photo::stem_of(dest, &part.role)?))
        };
        p.parts
            .iter()
            .filter(|part| part.role == CURRENT)
            .find_map(there)
            .or_else(|| p.parts.iter().find_map(there))
    });
    // A staged name is `wireless/<sha12>-<the name it came with>`.
    let came_as = files[0]
        .staged
        .strip_prefix(WIRELESS_PREFIX)
        .and_then(|n| n.get(13..))
        .unwrap_or(files[0].staged);
    let (dir, stem) = filed.unwrap_or_else(|| {
        let taken = files[0]
            .row
            .get("mtime")
            .and_then(Value::as_i64)
            .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
            .map(|t| t.with_timezone(&chrono::Local))
            .unwrap_or_else(chrono::Local::now);
        let dir = originals.join(run).join(taken.format("%Y/%m").to_string());
        (
            dir,
            photo.map_or_else(|| photo::split_name(came_as).0, Photo::stem),
        )
    });
    std::fs::create_dir_all(&dir)?;
    let wanted: Vec<(String, &str)> = files
        .iter()
        .map(|f| {
            let tail = photo.and_then(|p| p.part_of(f.sha)).map(photo::tail);
            (tail.unwrap_or_else(|| photo::split_name(came_as).1), f.sha)
        })
        .collect();
    free_names(&dir, &stem, &wanted)
}

/// The first number under which every file has a free name (none, `-1`, `-2`,
/// …), so the parts of one photo keep one stem. A name is free too when its
/// file already holds these very bytes.
fn free_names(dir: &Path, stem: &str, files: &[(String, &str)]) -> anyhow::Result<Vec<PathBuf>> {
    for n in 0..1000 {
        let numbered = if n == 0 {
            stem.to_string()
        } else {
            format!("{stem}-{n}")
        };
        let dests: Vec<PathBuf> = files
            .iter()
            .map(|(tail, _)| dir.join(format!("{numbered}{tail}")))
            .collect();
        let mut free = true;
        for (dest, (_, sha)) in dests.iter().zip(files) {
            free = free && (!dest.exists() || sha256_file(dest)? == *sha);
        }
        if free {
            return Ok(dests);
        }
    }
    anyhow::bail!("no free archive name for {stem}")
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
    (local_id, role): (&str, &str),
    sha: &str,
    created_ms: Option<i64>,
    filename: &str,
    tmp: &Path,
    size: u64,
    by: Option<crate::server::api::pair::Actor>,
) -> anyhow::Result<()> {
    let _one = media_lock();
    let rows = load_jsonl(&manifest_path(media));
    // The name the archive copy will bear, when the phone said what this is
    // part of; the Media page's own Back up reads it off the staged file.
    let photo = declared(media).remove(local_id);
    let named = photo.as_ref().and_then(|p| {
        let part = p.part_of(sha).filter(|part| part.role == role)?;
        Some(format!("{}{}", p.stem(), photo::tail(part)))
    });
    let filename = named.as_deref().unwrap_or(filename);
    let staged_rel = ensure_staged(media, &rows, sha, filename, tmp)?;
    ensure_wireless_row(
        media,
        &rows,
        (&photo::wire_path(local_id, role), sha, created_ms),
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

/// Copy one staged file to `dest` with a re-hash verify, then append the
/// ledger row the Media pipeline's remove leg trusts.
fn ensure_archived(
    media: &StoreRoot,
    photo: Option<&Photo>,
    file: &Waiting,
    dest: &Path,
) -> anyhow::Result<()> {
    // The row says these bytes are there, and a phone deletes its photo on it:
    // a file already under this name is read too, never taken for them.
    let copied = !dest.exists();
    if copied {
        std::fs::copy(staging_dir(media).join(file.staged), dest)?;
    }
    if sha256_file(dest)? != file.sha {
        if copied {
            let _ = std::fs::remove_file(dest);
        }
        anyhow::bail!("archive copy failed hash verify");
    }
    let size = file.row.get("size").and_then(Value::as_u64).unwrap_or(0);
    let mut row =
        json!({"sha256": file.sha, "dest": dest.to_string_lossy(), "size": size, "at": now_iso()});
    if let Some((photo, part)) = photo.and_then(|p| Some((p, p.part_of(file.sha)?))) {
        row["photo"] = json!(photo.local_id);
        row["role"] = json!(part.role);
    }
    // Attribution rides from the manifest row written at upload time — backup
    // is a Mac-side action, so "who is connected now" is the wrong answer and
    // may be nobody. Content dedupes by sha, so the first phone to get a copy
    // archived owns the row. There is one file; it came from someone.
    if let Some(by) = file.row.get("by") {
        stamp_xattr(dest, by);
        row["by"] = by.clone();
    }
    append_jsonl(&ledger_path(media), &row)?;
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

/// Make sure this part has a `wireless/…` manifest row of its own (the staged
/// bytes may sit under a USB row).
fn ensure_wireless_row(
    media: &StoreRoot,
    rows: &[Value],
    (wire_path, sha, created_ms): (&str, &str, Option<i64>),
    staged_rel: &str,
    size: u64,
    by: Option<crate::server::api::pair::Actor>,
) -> anyhow::Result<()> {
    let already = rows.iter().any(|r| {
        r.get("path").and_then(Value::as_str) == Some(wire_path)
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

    /// A Photos backup of its own, and a phone that sends to it.
    struct Mac {
        _dir: tempfile::TempDir,
        media: StoreRoot,
    }

    fn sha(bytes: &str) -> String {
        hex(&Sha256::digest(bytes.as_bytes()))
    }

    /// Role, the bytes (`None`: the phone could not read them), iOS's name.
    type Made<'a> = (&'a str, Option<&'a str>, &'a str);

    impl Mac {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let media = StoreRoot::for_test(Store::Media, dir.path().join("media"));
            std::fs::create_dir_all(staging_dir(&media)).unwrap();
            Self { _dir: dir, media }
        }

        fn ask(&self, assets: Value) -> Value {
            let body: ManifestBody = serde_json::from_value(json!({ "assets": assets })).unwrap();
            answer_manifest(&self.media, body.assets, Some(A)).unwrap()
        }

        fn asset(id: &str, taken: &str, parts: &[Made]) -> Value {
            let parts: Vec<Value> = parts
                .iter()
                .map(|(role, bytes, name)| json!({"role": role, "sha256": bytes.map(sha), "byteSize": 1, "filename": name}))
                .collect();
            json!({"localId": id, "sha256": parts[0]["sha256"], "filename": taken, "parts": parts})
        }

        fn send(&self, id: &str, role: &str, bytes: &str, name: &str) {
            let tmp = staging_dir(&self.media).join(".part");
            std::fs::write(&tmp, bytes).unwrap();
            let by = crate::server::api::pair::Actor {
                device: A.into(),
                account: None,
            };
            // 2026-06-15, noon UTC.
            finalize_ingest(
                &self.media,
                (id, role),
                &sha(bytes),
                Some(1_781_524_800_000),
                name,
                &tmp,
                bytes.len() as u64,
                Some(by),
            )
            .unwrap();
        }

        /// Declares a photo and sends what the Mac says it needs of it.
        fn sync(&self, id: &str, taken: &str, parts: &[Made]) -> Vec<String> {
            let answer = self.ask(json!([Self::asset(id, taken, parts)]));
            let needed: Vec<String> = answer["neededParts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["role"].as_str().unwrap().to_string())
                .collect();
            for (role, bytes, name) in parts {
                if needed.iter().any(|n| n == role) {
                    self.send(id, role, bytes.unwrap(), name);
                }
            }
            needed
        }

        fn whole(&self, id: &str, taken: &str, parts: &[Made]) -> bool {
            self.ask(json!([Self::asset(id, taken, parts)]))["whole"] == json!([id])
        }

        fn back_up(&self) {
            assert_eq!(backup_wireless(&self.media).unwrap().1, 0);
        }

        /// The archive's files under their month: `name = bytes`, sorted.
        fn archive(&self) -> Vec<String> {
            fn walk(dir: &Path, out: &mut Vec<String>) {
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    match e.path() {
                        d if d.is_dir() => walk(&d, out),
                        f => out.push(format!(
                            "{} = {}",
                            e.file_name().to_string_lossy(),
                            std::fs::read_to_string(f).unwrap()
                        )),
                    }
                }
            }
            let mut out = Vec::new();
            walk(&self.media.originals().unwrap(), &mut out);
            out.sort();
            out
        }

        /// A file an older version archived, and its ledger row.
        fn archived_before(&self, name: &str, bytes: &str, recorded: bool) {
            let dir = self.media.originals().unwrap().join("2026-01-01/2026/06");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), bytes).unwrap();
            if recorded {
                append_jsonl(&ledger_path(&self.media), &json!({"sha256": sha(bytes), "dest": dir.join(name).to_string_lossy(), "size": 1})).unwrap();
            }
        }
    }

    const LIVE: &[Made] = &[
        (CURRENT, Some("still"), "IMG_1.HEIC"),
        ("movie", Some("moves"), "IMG_1.MOV"),
    ];
    const EDITED: &[Made] = &[
        (CURRENT, Some("after"), "FullSizeRender.jpg"),
        ("original", Some("before"), "IMG_2.HEIC"),
        ("recipe", Some("crop"), "Adjustments.plist"),
    ];
    const PAIR: &[Made] = &[
        (CURRENT, Some("jpg"), "IMG_3.JPG"),
        ("2", Some("raw"), "IMG_3.DNG"),
    ];

    /// iPhone 3.2 and older name no parts.
    fn from_an_older_phone(id: &str, bytes: &str) -> Value {
        json!({"localId": id, "sha256": sha(bytes), "filename": "IMG_1.HEIC"})
    }

    #[test]
    fn an_older_phone_syncs_to_a_place_that_is_not_made_yet() {
        let mac = Mac::new();
        std::fs::remove_dir_all(mac.media.dir()).unwrap();
        let answer = mac.ask(json!([from_an_older_phone("old", "still")]));
        assert_eq!(answer["needed"], json!(["old"]));
        assert_eq!(answer["whole"], json!([]));
    }

    #[test]
    fn an_older_phone_leaves_the_cable_movies_to_be_recorded() {
        let mac = Mac::new();
        mac.archived_before("IMG_1.HEIC", "still", true);
        mac.archived_before("IMG_1.MOV", "moves", false);
        mac.ask(json!([from_an_older_phone("live", "still")]));
        assert!(mac.sync("live", "IMG_1.HEIC", LIVE).is_empty());
        assert!(mac.whole("live", "IMG_1.HEIC", LIVE));
    }

    #[test]
    fn a_backup_holds_every_part_under_the_name_they_know() {
        let mac = Mac::new();
        for (id, taken, parts) in [
            ("live", "IMG_1.HEIC", LIVE),
            ("edited", "IMG_2.HEIC", EDITED),
            ("pair", "IMG_3.JPG", PAIR),
        ] {
            assert_eq!(mac.sync(id, taken, parts).len(), parts.len());
            assert!(!mac.whole(id, taken, parts), "staged is not backed up");
        }
        mac.back_up();
        assert_eq!(
            mac.archive(),
            [
                "IMG_1.HEIC = still",
                "IMG_1.MOV = moves",
                "IMG_2-original.HEIC = before",
                "IMG_2.AAE = crop",
                "IMG_2.jpg = after",
                "IMG_3-2.DNG = raw",
                "IMG_3.JPG = jpg",
            ]
        );
        for (id, taken, parts) in [
            ("live", "IMG_1.HEIC", LIVE),
            ("edited", "IMG_2.HEIC", EDITED),
            ("pair", "IMG_3.JPG", PAIR),
        ] {
            assert!(mac.whole(id, taken, parts), "{id}");
            assert!(mac.sync(id, taken, parts).is_empty(), "nothing goes twice");
        }
        mac.back_up();
        assert_eq!(mac.archive().len(), 7, "again changes nothing");
    }

    #[test]
    fn the_parts_of_one_photo_take_one_free_number() {
        let mac = Mac::new();
        mac.sync(
            "clip",
            "IMG_1.MOV",
            &[(CURRENT, Some("another day"), "IMG_1.MOV")],
        );
        mac.back_up();
        mac.sync("live", "IMG_1.HEIC", LIVE);
        mac.back_up();
        assert_eq!(
            mac.archive(),
            [
                "IMG_1-1.HEIC = still",
                "IMG_1-1.MOV = moves",
                "IMG_1.MOV = another day"
            ]
        );
    }

    /// Two parts that would bear one name: the second is not backed up, and
    /// the photo is not called so on the first one's bytes.
    #[test]
    fn a_name_already_holding_other_bytes_is_no_backup() {
        let mac = Mac::new();
        let parts: &[Made] = &[
            (CURRENT, Some("shown"), "IMG_5.MOV"),
            ("movie", Some("other"), "IMG_5.MOV"),
        ];
        mac.sync("odd", "IMG_5.MOV", parts);
        assert_eq!(backup_wireless(&mac.media).unwrap(), (1, 1));
        assert_eq!(mac.archive(), ["IMG_5.MOV = shown"]);
        assert!(!mac.whole("odd", "IMG_5.MOV", parts));
    }

    #[test]
    fn an_archive_of_the_old_version_is_completed_beside_what_is_there() {
        let mac = Mac::new();
        mac.archived_before("live_L0_001_7.0_o_IMG_1.HEIC", "still", true);
        mac.archived_before("edited_L0_001_7.0_o_FullSizeRender.jpg", "after", true);
        mac.archived_before("IMG_9.HEIC", "cable", true);
        mac.archived_before("IMG_9.MOV", "cable movie", false);
        let empty = mac.ask(json!([]));
        assert_eq!(
            empty["whole"],
            json!([]),
            "how a phone learns that parts are taken"
        );
        assert!(mac
            .sync(
                "cable",
                "IMG_9.HEIC",
                &[
                    (CURRENT, Some("cable"), "IMG_9.HEIC"),
                    ("movie", Some("cable movie"), "IMG_9.MOV")
                ]
            )
            .is_empty());

        let answer = mac.ask(json!([Mac::asset("live", "IMG_1.HEIC", LIVE)]));
        assert_eq!(answer["missing"], json!({"live": ["movie"]}));
        assert_eq!(
            mac.sync("live", "IMG_1.HEIC", LIVE),
            ["movie"],
            "the picture is not sent again"
        );
        assert_eq!(
            mac.sync("edited", "IMG_2.HEIC", EDITED),
            ["original", "recipe"]
        );
        mac.back_up();
        assert_eq!(
            mac.archive(),
            [
                "IMG_9.HEIC = cable",
                "IMG_9.MOV = cable movie",
                "edited_L0_001_7.0_o_FullSizeRender-original.HEIC = before",
                "edited_L0_001_7.0_o_FullSizeRender.AAE = crop",
                "edited_L0_001_7.0_o_FullSizeRender.jpg = after",
                "live_L0_001_7.0_o_IMG_1.HEIC = still",
                "live_L0_001_7.0_o_IMG_1.MOV = moves",
            ],
            "nothing old is renamed"
        );
        assert!(mac.whole("live", "IMG_1.HEIC", LIVE) && mac.whole("edited", "IMG_2.HEIC", EDITED));
    }

    #[test]
    fn an_edit_after_the_backup_is_filed_beside_the_original() {
        let mac = Mac::new();
        mac.sync(
            "p",
            "IMG_2.HEIC",
            &[(CURRENT, Some("before"), "IMG_2.HEIC")],
        );
        mac.back_up();
        assert_eq!(mac.sync("p", "IMG_2.HEIC", EDITED), [CURRENT, "recipe"]);
        assert!(!mac.whole("p", "IMG_2.HEIC", EDITED));
        mac.back_up();
        assert!(mac.whole("p", "IMG_2.HEIC", EDITED));
        assert_eq!(
            mac.archive(),
            [
                "IMG_2.AAE = crop",
                "IMG_2.HEIC = before",
                "IMG_2.jpg = after"
            ]
        );
    }

    #[test]
    fn only_a_whole_photo_may_be_offered_for_deletion() {
        let mac = Mac::new();
        let unread: &[Made] = &[(CURRENT, Some("s2"), "IMG_4.HEIC"), ("movie", None, "")];
        mac.sync("live", "IMG_1.HEIC", LIVE);
        assert!(mac.sync("unread", "IMG_4.HEIC", unread).len() == 1);
        // A phone app from before parts: its photo syncs, and is not judged.
        let old = mac.ask(json!([{"localId": "old", "sha256": sha("old")}]));
        assert_eq!(
            (&old["needed"], &old["verified"]),
            (&json!(["old"]), &json!([]))
        );
        mac.send("old", CURRENT, "old", "old_L0_001_7.0_o_IMG_5.HEIC");
        let ids = ["live", "unread", "old"].map(String::from).to_vec();
        let queued = |n| json!({"queued": 3, "blocked": n});
        assert_eq!(
            queue_deletes(
                &mac.media,
                RequestDeleteBody {
                    local_ids: ids,
                    cancel: false
                }
            )
            .unwrap(),
            queued(3)
        );
        mac.back_up();
        assert!(mac
            .archive()
            .contains(&"old_L0_001_7.0_o_IMG_5.HEIC = old".to_string()));
        assert_eq!(queue_for_device(&mac.media, Some(A)), ["live"]);
        assert_eq!(
            mac.ask(json!([{"localId": "old", "sha256": sha("old")}]))["verified"],
            json!([])
        );

        // The movie's copy goes to the Trash: the photo is not backed up any more.
        let movie = backed_up(&mac.media)[&sha("moves")].clone();
        std::fs::remove_file(movie).unwrap();
        assert!(queue_for_device(&mac.media, Some(A)).is_empty());
        assert!(!mac.whole("live", "IMG_1.HEIC", LIVE));
    }

    #[test]
    fn a_photo_gone_from_the_phone_takes_its_parts_and_its_line() {
        let mac = Mac::new();
        mac.sync("live", "IMG_1.HEIC", LIVE);
        mac.sync("pair", "IMG_3.JPG", PAIR);
        reconcile_wireless(&mac.media, &["pair".into()], Some(A)).unwrap();
        let staged = std::fs::read_dir(staging_dir(&mac.media).join("wireless"))
            .unwrap()
            .count();
        assert_eq!(
            staged, 2,
            "both files of the pair, none of the Live Photo's"
        );
        assert_eq!(
            declared(&mac.media).into_keys().collect::<Vec<_>>(),
            ["pair"]
        );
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
        assert_eq!(
            code.matches("load_jsonl(&ledger_path").count(),
            1,
            "ask ledger(): a row alone does not say the file is there"
        );
    }

    /// The ways a phone hears "safe to delete" ask [`photo::whole`]; a sha
    /// looked up in the archive answers only "need it be sent, or copied".
    #[test]
    fn backed_up_is_said_only_by_whole() {
        let code = include_str!("media.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for f in [
            "fn answer_manifest(",
            "fn verify_handler(",
            "fn queue_for_device(",
            "fn queue_deletes(",
        ] {
            let body = code
                .split(f)
                .nth(1)
                .and_then(|b| b.split("\n}\n").next())
                .unwrap();
            assert!(body.contains("photo::whole("), "{f}");
        }
        assert_eq!(
            code.matches("archive.contains_key(").count(),
            2,
            "needed, and already copied"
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
            "append_all_jsonl(&photos_path(media)",
            "rewrite_jsonl(&photos_path(media)",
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
                "declare",
                "record_cable_movies",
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
