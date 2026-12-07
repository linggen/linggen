//! Managed Python runtime — a pinned, relocatable CPython plus named
//! virtualenvs under `~/.linggen/runtime/`, so skills and engine sidecars
//! never depend on whatever `python3` a machine happens to have (a stock
//! Mac without Xcode CLT has none at all).
//!
//! [`prewarm`] prepares Python and the tools venv at engine start. Local
//! model lanes are fetched when chosen, and one download runs at a time
//! ([`download_slot`]). Each
//! component is stamped on disk and re-verified on every boot; a stamp
//! mismatch (version bump, changed package pins) rebuilds just that
//! component. Downloads resume from a `.part` file and are SHA-256
//! verified against the pins below — the mirror is never trusted.
//!
//! The interpreter comes from python-build-standalone, re-hosted in
//! `linggen/linggen-releases` so the linggen.dev `/dl` mirror covers it.

use anyhow::{bail, Context, Result};
use sha2::Digest;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

/// Interpreter build: python-build-standalone `install_only` tarballs,
/// re-hosted under this tag in linggen/linggen-releases.
const PY_RELEASE_TAG: &str = "runtime-cpython-3.12.14";
const PY_BUILD: &str = "3.12.14+20260814";

/// (arch, asset file name, sha256) — the asset is chosen by the arch the
/// engine was built for, which is the arch its children will run as.
const PY_ASSETS: [(&str, &str, &str); 2] = [
    (
        "aarch64",
        "cpython-3.12.14+20260814-aarch64-apple-darwin-install_only.tar.gz",
        "4572133a5542f306b9bdb155da5800f9e38950cd0a98d469b832ce256fe299ea",
    ),
    (
        "x86_64",
        "cpython-3.12.14+20260814-x86_64-apple-darwin-install_only.tar.gz",
        "1a94c83264731e9603fbea78e57e7ca8f20e7d91eb866627ac2304621b0f6f1f",
    ),
];

/// Named venvs and their pinned package specs. A spec change rebuilds the
/// venv on the next boot (the stamp no longer matches). `tools` carries
/// yt-dlp as a thin script — the PyInstaller `yt-dlp_macos` binary pays a
/// ~10s unpack-and-validate tax on every exec, this pays it never.
/// `[default]` keeps mutagen so `--embed-thumbnail` still works;
/// `curl-cffi` gives browser impersonation. Installed `--pre`: YouTube
/// blocks rot faster than yt-dlp's stable cadence (2026-08-19: stable
/// 2026.7.4 403'd on every video, the nightly on PyPI downloaded fine).
const VENVS: [(&str, &[&str]); 3] = [
    ("tools", &["--pre", "yt-dlp[default,curl-cffi]"]),
    ("tts", &["mlx-audio==0.5.0"]),
    ("pictures", &["mflux==0.18.0"]),
];

/// The TTS voice model the `tts` venv serves; warmed into the shared HF
/// cache so first playback never downloads, then stamped. bf16, not the
/// 4-bit build:
/// on the same 35 takes (2026-10-22) the 4-bit voice drifted slow on 7,
/// bf16 on none, and misread up to 15% of a line vs 4.7%.
pub const TTS_MODEL: &str = "mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-bf16";

/// The hearing model, served by the same sidecar as [`TTS_MODEL`] (the `tts`
/// venv, `mlx-audio`): Whisper large-v3 turbo in MLX fp16, the Whisper repo
/// `mlx-audio` itself lists for speech-to-text. Whisper is multilingual (one
/// model hears Chinese, English and the two mixed in a sentence, language
/// picked per clip), MIT-licensed (openai/whisper-large-v3-turbo's card,
/// checked 2026-11-21; the MLX conversion states none); large-v3 turbo is the
/// large-v3 with its decoder cut from 32 layers to 4, 809M parameters, 1.61 GB
/// on disk, the fast large Whisper. Chosen over a smaller Whisper because a mis-heard
/// word is a wrong question to her; over Qwen3-ASR and the like because
/// Whisper is the one with years of use on Chinese-English speech.
/// Unlike the voice model it is fetched on first use, not at boot
/// ([`ensure_hearing_in_background`]). Never measured on this machine class
/// here: its card states the size, the speed is the model family's.
pub const STT_MODEL: &str = "mlx-community/whisper-large-v3-turbo-asr-fp16";

/// The picture model the `pictures` venv runs: FLUX.2 klein 4B, 4-bit,
/// in mflux's own weight layout (only that layout loads pre-quantized;
/// other MLX conversions fail in the text encoder). Chosen 2026-09-15
/// over Z-Image Turbo: half the time and memory at 512², and the look
/// suits the game. The upstream 4B weights are Apache-2.0; this
/// community quantization's card mislabels its license, so before a
/// public release the quantization is redone from the original.
pub const PICTURE_MODEL: &str = "ar9av/FLUX.2-klein-4B-mflux-4bit";

// ---------------------------------------------------------------------------
// Lanes — which local models this machine may carry
// ---------------------------------------------------------------------------

/// A local-model lane and the machine it needs. A lane is an engine
/// capability (voice, pictures), never an app. Both run on MLX, so both
/// are Apple-Silicon-only. The thresholds are measurements from 2026-09-15:
/// the voice sidecar peaks at 2.5 GB resident (2.6 GB on the bf16 voice,
/// 2026-10-22), a 512² picture at 6.9 GB;
/// beside the engine and a browser an 8 GB Mac carries neither, a 16 GB
/// Mac carries both. Disk is the download plus unpack headroom.
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Lane {
    pub name: &'static str,
    pub min_memory_gb: u64,
    pub disk_gb: u64,
    /// The model a person chooses this lane by (its `HUB_MODELS` row).
    pub model: &'static str,
}

pub const VOICE_LANE: Lane = Lane {
    name: "voice",
    min_memory_gb: 16,
    disk_gb: 6,
    model: TTS_MODEL,
};
pub const PICTURES_LANE: Lane = Lane {
    name: "pictures",
    min_memory_gb: 16,
    disk_gb: 8,
    model: PICTURE_MODEL,
};
pub const LANES: [Lane; 2] = [VOICE_LANE, PICTURES_LANE];

/// What the gate measures: this Mac's platform, memory and free disk.
/// Measured by [`Machine::now`], the one way every lane check reads this Mac.
#[derive(Clone, Copy, Debug)]
pub struct Machine {
    macos: bool,
    apple_silicon: bool,
    memory_gb: u64,
    disk_gb: u64,
}

/// How long one measure of this Mac is reused. Free disk changes under us,
/// but slowly; a measure spawns `osascript` and `sysctl`, and the Models page
/// reads the lanes every 2 s while one downloads.
const MEASURE_FOR: std::time::Duration = std::time::Duration::from_secs(30);

impl Machine {
    /// This Mac as last measured, measured again once that is older than
    /// [`MEASURE_FOR`]. Blocking (it spawns processes): an async caller runs it
    /// off the runtime, as `/api/uses` does before it takes the settings lock.
    pub fn now() -> Self {
        static LAST: std::sync::Mutex<Option<(std::time::Instant, Machine)>> = std::sync::Mutex::new(None);
        recent(&LAST, std::time::Instant::now(), Machine::measure)
    }

    fn measure() -> Self {
        Machine {
            macos: cfg!(target_os = "macos"),
            apple_silicon: cfg!(all(target_os = "macos", target_arch = "aarch64")),
            memory_gb: unified_memory_gb(),
            disk_gb: disk_free_gb(&runtime_dir()),
        }
    }
}

/// The measure in `last` while it is younger than [`MEASURE_FOR`], else a new
/// one from `measure`, kept. The lock is held while measuring, so two readers
/// at once measure once.
fn recent(
    last: &std::sync::Mutex<Option<(std::time::Instant, Machine)>>,
    now: std::time::Instant,
    measure: impl FnOnce() -> Machine,
) -> Machine {
    let mut last = last.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, machine)) = *last {
        if now.saturating_duration_since(at) < MEASURE_FOR {
            return machine;
        }
    }
    let machine = measure();
    *last = Some((now, machine));
    machine
}

/// May this machine carry `lane`? `Err` carries the reason in plain
/// words, shown to the user as-is.
pub fn lane_gate(lane: &Lane) -> Result<(), String> {
    gate(lane, &Machine::now())
}

fn gate(lane: &Lane, m: &Machine) -> Result<(), String> {
    if !m.macos {
        return Err("needs a Mac".into());
    }
    if !m.apple_silicon {
        return Err("needs an Apple Silicon Mac".into());
    }
    if m.memory_gb < lane.min_memory_gb {
        return Err(format!(
            "needs {} GB of memory, this Mac has {} GB",
            lane.min_memory_gb, m.memory_gb
        ));
    }
    if m.disk_gb < lane.disk_gb {
        return Err(format!(
            "needs {} GB free on disk, {} GB free now",
            lane.disk_gb, m.disk_gb
        ));
    }
    Ok(())
}

/// Whether this machine can ever carry `lane` — platform and memory only,
/// which do not change while the engine runs. Cached; used on the hot
/// path that decides which tools the model is offered, and `Err` is the
/// gate's own reason. Free disk is the install stage's concern, not this
/// one's.
pub fn lane_verdict(lane: &Lane) -> Result<(), String> {
    type Verdicts = std::collections::HashMap<&'static str, Result<(), String>>;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Verdicts>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(v) = cache.lock().ok().and_then(|m| m.get(lane.name).cloned()) {
        return v;
    }
    let m = Machine {
        macos: cfg!(target_os = "macos"),
        apple_silicon: cfg!(all(target_os = "macos", target_arch = "aarch64")),
        memory_gb: unified_memory_gb(),
        disk_gb: u64::MAX,
    };
    let verdict = gate(lane, &m);
    if let Ok(mut map) = cache.lock() {
        map.insert(lane.name, verdict.clone());
    }
    verdict
}

/// Every lane with its verdict — what Settings and the progress topic show.
pub fn lanes_status() -> serde_json::Value {
    let m = Machine::now();
    let lanes: Vec<serde_json::Value> = LANES
        .iter()
        .map(|lane| {
            let verdict = gate(lane, &m);
            serde_json::json!({
                "name": lane.name,
                "min_memory_gb": lane.min_memory_gb,
                "disk_gb": lane.disk_gb,
                "available": verdict.is_ok(),
                "reason": verdict.err(),
            })
        })
        .collect();
    serde_json::json!({
        "memory_gb": m.memory_gb,
        "disk_free_gb": m.disk_gb,
        "lanes": lanes,
    })
}

/// A local lane as the Models page shows it before and while it is fetched:
/// what it needs, what this Mac has (the gate's own measure), the gate's
/// reason when it refuses, and where its fetch stands. Decided here only; the
/// page draws it (`/api/uses`, `OptionRow::local`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct LaneView {
    pub needs_memory_gb: u64,
    pub needs_disk_gb: u64,
    pub memory_gb: u64,
    /// `None` when free disk could not be read (the gate then lets it pass).
    pub disk_free_gb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch: Option<LaneFetch>,
}

/// Where a chosen lane's fetch stands. No fetch, and none failed: `None`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LaneFetch {
    /// Another download holds the slot ([`download_slot`]).
    Waiting,
    /// Under way. Bytes only while the model itself comes in (a venv's
    /// packages have none); `note`: the fetch is trying again, and why.
    Downloading {
        #[serde(skip_serializing_if = "Option::is_none")]
        done_bytes: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total_bytes: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// The last fetch gave up; `reason` is one sentence for the person.
    Failed { reason: String },
}

/// What a failed lane fetch tells the person to do (the page's Retry button).
const LANE_AGAIN: &str = "Press Retry to try again.";

/// [`LaneView`] of the voice and the picture lanes, in [`LANES`] order, from
/// one measure of this Mac ([`Machine::now`]). Cheap: it measures nothing.
pub fn lane_views(m: &Machine) -> [LaneView; 2] {
    LANES.map(|lane| lane_view(&lane, m, lane_run(&lane).state()))
}

fn lane_view(lane: &Lane, m: &Machine, run: LaneRunState) -> LaneView {
    // While a fetch runs, free disk falls under it: the gate is not asked then.
    let refused = match run {
        LaneRunState::Running { .. } => None,
        _ => gate(lane, m).err(),
    };
    let fetch = match run {
        LaneRunState::Idle => None,
        LaneRunState::Running { waiting: true } => Some(LaneFetch::Waiting),
        LaneRunState::Running { waiting: false } => {
            let note = crate::hf_fetch::note_for(&[lane.model])
                .filter(|n| matches!(n, crate::hf_fetch::Note::Retrying { .. }))
                .map(|n| n.told(what_is_fetched(lane.model), LANE_AGAIN));
            Some(downloading(lane.model, crate::hf_fetch::landed(lane.model), note))
        }
        LaneRunState::Failed => Some(LaneFetch::Failed { reason: lane_failure(lane) }),
    };
    LaneView {
        needs_memory_gb: lane.min_memory_gb,
        needs_disk_gb: lane.disk_gb,
        memory_gb: m.memory_gb,
        disk_free_gb: (m.disk_gb != u64::MAX).then_some(m.disk_gb),
        refused,
        fetch,
    }
}

/// A running fetch as the page's bar reads it. The total is the Hub's own
/// listing; until that answers, the model's declared size ([`HubModel::size_gb`],
/// which is that listing's total), so the bar and the confirm panel name one figure.
fn downloading(model: &str, landed: Option<crate::hf_fetch::Landed>, note: Option<String>) -> LaneFetch {
    LaneFetch::Downloading {
        done_bytes: landed.map(|l| l.done_bytes),
        total_bytes: landed.map(|l| l.total_bytes.unwrap_or_else(|| declared_bytes(model))),
        note,
    }
}

/// A model's declared size in bytes (the page counts 1 GB as 10^9 bytes, as
/// the Hub does).
fn declared_bytes(model: &str) -> u64 {
    HUB_MODELS.iter().find(|m| m.repo == model).map_or(0, |m| (m.size_gb * 1e9).round() as u64)
}

/// Why a lane's last fetch gave up, in the fetch's own words.
fn lane_failure(lane: &Lane) -> String {
    let what = what_is_fetched(lane.model);
    match crate::hf_fetch::note_for(&[lane.model]) {
        Some(note @ crate::hf_fetch::Note::Failed(_)) => note.told(what, LANE_AGAIN),
        _ => format!("Couldn't fetch {what}. {LANE_AGAIN}"),
    }
}

/// Installed unified memory in whole GB; 0 when it cannot be read, which
/// fails the gate closed rather than open.
fn unified_memory_gb() -> u64 {
    // The memory the gate reads, set by a test world so the lane's verdict
    // does not depend on the machine the tests run on.
    if let Some(gb) = std::env::var("LINGGEN_MACHINE_MEMORY_GB")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        return gb;
    }
    if !cfg!(target_os = "macos") {
        return 0;
    }
    std::process::Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u64>()
                .ok()
        })
        .map(|b| b / GB)
        .unwrap_or(0)
}

const GB: u64 = 1024 * 1024 * 1024;

/// Free disk in whole GB for the volume holding `dir`. On macOS this is
/// the purgeable-aware figure Finder shows (APFS frees purgeable space on
/// demand); `df` excludes it and under-reports by tens of GB on a Mac with
/// big caches. Unreadable free space must not block a stage, so the
/// fallback is "plenty".
fn disk_free_gb(dir: &Path) -> u64 {
    std::fs::create_dir_all(dir).ok();
    foundation_free_bytes(dir)
        .or_else(|| df_free_bytes(dir))
        .map(|b| b / GB)
        .unwrap_or(u64::MAX)
}

fn foundation_free_bytes(dir: &Path) -> Option<u64> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let path = serde_json::to_string(&dir.to_string_lossy()).ok()?;
    let script = format!(
        "ObjC.import('Foundation'); \
         const u = $.NSURL.fileURLWithPath({path}); \
         const k = $.NSURLVolumeAvailableCapacityForImportantUsageKey; \
         const v = u.resourceValuesForKeysError($([k]), null); \
         v.objectForKey(k).longLongValue"
    );
    let out = std::process::Command::new("osascript")
        .args(["-l", "JavaScript", "-e", &script])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn df_free_bytes(dir: &Path) -> Option<u64> {
    let out = std::process::Command::new("df")
        .arg("-Pk")
        .arg(dir)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let avail_kb: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    Some(avail_kb * 1024)
}

pub fn runtime_dir() -> PathBuf {
    crate::paths::linggen_home().join("runtime")
}

pub fn python_dir() -> PathBuf {
    runtime_dir().join("py")
}

pub fn python_bin() -> PathBuf {
    python_dir().join("bin/python3")
}

pub fn env_dir(name: &str) -> PathBuf {
    runtime_dir().join("envs").join(name)
}

pub fn env_bin(name: &str, tool: &str) -> PathBuf {
    env_dir(name).join("bin").join(tool)
}

/// Bin dirs to append to the shell PATH — appended, never prepended, per
/// the [`crate::util::shell_path`] rule: they only resolve commands that
/// would otherwise fail (no system python3 at all).
pub fn path_dirs() -> Vec<PathBuf> {
    vec![env_dir("tools").join("bin"), python_dir().join("bin")]
}

pub fn python_ready() -> bool {
    stamp_matches(&python_dir().join(".linggen-stamp"), PY_BUILD)
}

fn env_ready(name: &str, spec: &[&str]) -> bool {
    stamp_matches(&env_dir(name).join(".linggen-stamp"), &spec.join(" "))
}

fn stamp_matches(path: &Path, want: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|s| s.trim() == want)
}

fn write_stamp(dir: &Path, value: &str) -> Result<()> {
    std::fs::write(dir.join(".linggen-stamp"), value).context("write stamp")
}

// ---------------------------------------------------------------------------
// Prewarm — the boot task
// ---------------------------------------------------------------------------

/// Fetch and repair every runtime component in the background. Spawned on
/// engine start; safe to run on every boot (completed stages are stamp
/// checks, nothing else). Progress rides the retained `tasks` topic so the
/// task widget on any surface can show it; telemetry must never break the
/// prewarm, so publish failures are swallowed inside [`publish_progress`].
pub type Progress = std::sync::Arc<dyn Fn(&serde_json::Value) + Send + Sync>;

/// The progress sink the server wires at boot, kept so an on-demand
/// install started from a tool call reports on the same topic.
static PROGRESS_SINK: std::sync::OnceLock<Progress> = std::sync::OnceLock::new();

pub fn set_progress_sink(progress: Progress) {
    let _ = PROGRESS_SINK.set(progress);
}

fn progress_sink() -> Progress {
    PROGRESS_SINK
        .get()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(|_| {}))
}

/// Is the machine quiet enough to start a download? The server answers
/// from its own facts (no top-level run, no chat turn for a few minutes);
/// an on-demand install passes [`always_quiet`].
pub type Quiet = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// How often a waiting stage asks [`Quiet`] again.
const QUIET_POLL: std::time::Duration = std::time::Duration::from_secs(30);

pub fn always_quiet() -> Quiet {
    std::sync::Arc::new(|| true)
}

/// Return once `quiet` says so, asking every `poll`. A download never
/// starts mid-run; one already started is not paused.
pub async fn wait_for_quiet(quiet: &Quiet, poll: std::time::Duration) {
    while !quiet() {
        tokio::time::sleep(poll).await;
    }
}

/// One large download at a time, engine-wide: every stage here and every
/// other managed download (a voice's weights) holds this while it runs.
/// Held per stage, not per prewarm, so an on-demand install can run
/// between boot stages that are waiting for quiet.
pub async fn download_slot() -> tokio::sync::MutexGuard<'static, ()> {
    static SLOT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    SLOT.lock().await
}

/// Boot prepares Python and the tools venv, needed by skills. Local model
/// lanes start on demand. Progress goes to the live topic bus and retained store.
pub async fn prewarm(progress: Progress, quiet: Quiet) {
    prewarm_lanes(BOOT, progress, quiet).await
}

/// Boot carries no local model lanes; hearing is fetched on first use.
const BOOT: Wanted = Wanted { voice: false, pictures: false, hearing: false };

/// Which lanes a prewarm is asked to carry. Hearing is part of the voice
/// lane (same venv, same machine gate) and needs the voice stages under it,
/// so `hearing` alone runs them too.
#[derive(Clone, Copy)]
struct Wanted {
    voice: bool,
    pictures: bool,
    hearing: bool,
}

async fn prewarm_lanes(wanted: Wanted, progress: Progress, quiet: Quiet) {
    if !cfg!(target_os = "macos") {
        tracing::info!("[runtime] prewarm skipped: unsupported platform");
        return;
    }
    export_python_env();

    for attempt in 0..3u32 {
        match prewarm_stages(wanted, &progress, &quiet, None).await {
            Ok(()) => return,
            Err(e) if e.downcast_ref::<crate::hf_fetch::Failure>().is_some_and(|f| !f.cause.transient()) => {
                // Not retryable on a timer — the disk won't free itself, a
                // refusal stands. Next boot re-checks; no 10/20/40-minute wedge.
                tracing::warn!("[runtime] prewarm stopped: {e:#}");
                return;
            }
            Err(e) => {
                tracing::warn!("[runtime] prewarm attempt {} failed: {e:#}", attempt + 1);
                tokio::time::sleep(std::time::Duration::from_secs(600 << attempt)).await;
            }
        }
    }
    tracing::warn!("[runtime] prewarm giving up until next boot");
}

/// Publish the managed interpreter to every child lane at once: skill
/// scripts on any spawn path read `${LINGGEN_PY:-python3}`. Only set when
/// the interpreter is actually there — a dangling value would defeat the
/// `:-python3` fallback on machines that still need it.
fn export_python_env() {
    if python_ready() {
        std::env::set_var("LINGGEN_PY", python_bin());
    }
}

/// Are the picture venv and model both on disk? Cheap; the tool asks on
/// every call.
pub fn pictures_ready() -> bool {
    env_bin("pictures", "python3").exists() && stamp_matches(&picture_model_stamp(), PICTURE_MODEL)
}

/// Are the voice venv and model both on disk? The sidecar spawns only then.
pub fn voice_ready() -> bool {
    env_bin("tts", "python3").exists() && stamp_matches(&tts_model_stamp(), TTS_MODEL)
}

/// Which recognizer hears this machine: Apple's own on-device recognition on
/// a Mac, with no choice and no download of a model of ours; Whisper in the
/// voice lane's sidecar anywhere else. The one answer behind
/// `stt::default_provider`, the Dictation row of Settings → Models and the
/// local lanes (`hearing_by_apple_is_the_one_switch` holds it so).
pub fn hearing_by_apple() -> bool {
    cfg!(target_os = "macos")
}

/// Can the sidecar hear: the voice lane's venv and voice model (the sidecar
/// starts with both) and the hearing model on disk.
pub fn hearing_ready() -> bool {
    voice_ready() && stamp_matches(&stt_model_stamp(), STT_MODEL)
}

fn stt_model_stamp() -> PathBuf {
    runtime_dir().join("stt-model.stamp")
}

fn picture_model_stamp() -> PathBuf {
    runtime_dir().join("pictures-model.stamp")
}

fn tts_model_stamp() -> PathBuf {
    runtime_dir().join("tts-model.stamp")
}

/// Fetch the voice lane after the person chooses this Mac's voice.
pub fn ensure_voice_in_background() {
    ensure_lane_in_background(&VOICE_LANE);
}

/// Fetch the picture lane when chosen or requested, off the caller's path.
pub fn ensure_pictures_in_background() {
    ensure_lane_in_background(&PICTURES_LANE);
}

/// Fetch a chosen lane, off the caller's path: one attempt that ends, ok or
/// not, as hearing's does ([`Attempt`]); the person's Retry starts the next.
/// The person asked, so it waits only for the download slot, never for
/// quiet. A second ask while one runs starts nothing.
fn ensure_lane_in_background(lane: &'static Lane) {
    let Some(run) = lane_run(lane).attempt.begin() else {
        return;
    };
    lane_run(lane).waiting.store(false, std::sync::atomic::Ordering::SeqCst);
    crate::hf_fetch::forget(&[lane.model]);
    tokio::spawn(run_attempt(run, fetch_lane(lane), || {}));
}

/// What a lane fetch does: its stages under the gate, then a check that the
/// lane is whole. A failure the model's fetch did not already note (a venv's
/// pip, the gate) is noted for it, so the page reads one reason.
async fn fetch_lane(lane: &'static Lane) -> Result<()> {
    let result = async {
        if !cfg!(target_os = "macos") {
            bail!("{} needs macOS", lane.name);
        }
        lane_gate(lane).map_err(|reason| anyhow::anyhow!("{} lane: {reason}", lane.name))?;
        export_python_env();
        let wanted = Wanted { voice: lane.name == VOICE_LANE.name, pictures: lane.name == PICTURES_LANE.name, hearing: false };
        prewarm_stages(wanted, &progress_sink(), &always_quiet(), Some(&lane_run(lane).waiting)).await?;
        anyhow::ensure!(lane_ready(lane), "the {} lane is still not ready after the fetch", lane.name);
        Ok(())
    }
    .await;
    if let Err(e) = &result {
        if e.downcast_ref::<crate::hf_fetch::Failure>().is_none() {
            crate::hf_fetch::failed(lane.model, crate::hf_fetch::Failure::classify(&format!("{e:#}"), false));
        }
    }
    result
}

fn lane_ready(lane: &Lane) -> bool {
    match lane.name {
        n if n == VOICE_LANE.name => voice_ready(),
        _ => pictures_ready(),
    }
}

/// A chosen lane's fetch: its one attempt, and whether it waits for the slot.
#[derive(Default)]
struct LaneRun {
    attempt: Attempt,
    waiting: std::sync::atomic::AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaneRunState {
    Idle,
    Running { waiting: bool },
    Failed,
}

impl LaneRun {
    fn state(&self) -> LaneRunState {
        match self.attempt.state() {
            AttemptState::Idle => LaneRunState::Idle,
            AttemptState::Failed => LaneRunState::Failed,
            AttemptState::Running { .. } => LaneRunState::Running {
                waiting: self.waiting.load(std::sync::atomic::Ordering::SeqCst),
            },
        }
    }
}

/// The one [`LaneRun`] of each lane, engine-wide.
fn lane_run(lane: &Lane) -> &'static LaneRun {
    static RUNS: std::sync::OnceLock<[LaneRun; 2]> = std::sync::OnceLock::new();
    let runs = RUNS.get_or_init(Default::default);
    let i = LANES.iter().position(|l| l.name == lane.name).expect("a declared lane");
    &runs[i]
}

/// Fetch the hearing model now, off the caller's path: the first time
/// someone speaks to her. One attempt, never the boot loop's 10/20/40-minute
/// retries: it ends, ok or not, and the next press tries again
/// ([`Attempt`]). Reports on the same `tasks` topic as the boot prewarm, so
/// the page shows it as it shows her voice. The person asked, so it does not
/// wait for quiet. One at a time: a second ask while it runs starts nothing.
/// `then` runs when the model is on disk — the caller's next step (loading it).
pub fn ensure_hearing_in_background(then: impl FnOnce() + Send + 'static) {
    let Some(run) = hearing_attempt().begin() else {
        return;
    };
    crate::hf_fetch::forget(&hearing_repos());
    tokio::spawn(run_attempt(run, fetch_hearing(), then));
}

/// What a hearing fetch does: the voice lane's venv and voice model if they
/// are missing too, then the hearing model.
async fn fetch_hearing() -> Result<()> {
    const WANTED: Wanted = Wanted { voice: false, pictures: false, hearing: true };
    if !cfg!(target_os = "macos") {
        bail!("hearing needs macOS");
    }
    export_python_env();
    prewarm_stages(WANTED, &progress_sink(), &always_quiet(), None).await?;
    anyhow::ensure!(hearing_ready(), "the hearing model is still not ready after the fetch");
    Ok(())
}

/// The hearing fetch's one state, engine-wide.
fn hearing_attempt() -> &'static Attempt {
    static FETCH: std::sync::OnceLock<Attempt> = std::sync::OnceLock::new();
    FETCH.get_or_init(Attempt::default)
}

/// The models a hearing fetch brings: the hearing model, and the voice model
/// under it on a Mac that has not built her voice yet.
fn hearing_repos() -> [&'static str; 2] {
    [STT_MODEL, TTS_MODEL]
}

/// What the hearing fetch last said about itself (retrying, or why it gave
/// up). Asking starts nothing.
pub fn hearing_note() -> Option<crate::hf_fetch::Note> {
    crate::hf_fetch::note_for(&hearing_repos())
}

/// What the picture model's fetch last said about itself. Asking starts nothing.
pub fn pictures_note() -> Option<crate::hf_fetch::Note> {
    crate::hf_fetch::note_for(&[PICTURE_MODEL])
}

/// What her voice model's fetch last said about itself. Asking starts nothing.
pub fn voice_note() -> Option<crate::hf_fetch::Note> {
    crate::hf_fetch::note_for(&[TTS_MODEL])
}

/// What the hearing model's fetch is doing now. Asking starts nothing.
pub fn hearing_fetch() -> AttemptState {
    hearing_attempt().state()
}

/// Where one thing that is tried one at a time and can fail stands: not
/// tried, running (`retry`: the last try failed), or failed last time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptState {
    Idle,
    Running { retry: bool },
    Failed,
}

/// One try at a time, and a try that cannot leave "running" behind: its
/// [`Run`] guard sets the state when it is dropped, however the try ended —
/// an error, a panic, or the task being dropped.
#[derive(Clone)]
pub struct Attempt(std::sync::Arc<std::sync::Mutex<AttemptState>>);

impl Default for Attempt {
    fn default() -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(AttemptState::Idle)))
    }
}

impl Attempt {
    pub fn state(&self) -> AttemptState {
        *self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Begin a try: `None` while one runs.
    pub fn begin(&self) -> Option<Run> {
        let mut state = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let retry = match *state {
            AttemptState::Running { .. } => return None,
            AttemptState::Failed => true,
            AttemptState::Idle => false,
        };
        *state = AttemptState::Running { retry };
        Some(Run { attempt: self.clone(), worked: false })
    }
}

/// A try under way. Dropped without [`Run::worked`] it leaves the state `Failed`.
pub struct Run {
    attempt: Attempt,
    worked: bool,
}

impl Run {
    fn worked(mut self) {
        self.worked = true;
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let mut state = self.attempt.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = if self.worked { AttemptState::Idle } else { AttemptState::Failed };
    }
}

/// `work` once, then `then` if it worked. The failure is logged; the state is
/// the run's guard's (see [`Run`]).
pub async fn run_attempt(run: Run, work: impl std::future::Future<Output = Result<()>>, then: impl FnOnce()) {
    match work.await {
        Ok(()) => {
            run.worked();
            then();
        }
        Err(e) => tracing::warn!("[runtime] attempt failed: {e:#}"),
    }
}

/// Which lanes a stage set may run: each goes through the gate and a
/// closed lane is logged with its reason.
fn lane_open(lane: &Lane, wanted: bool) -> bool {
    if !wanted {
        return false;
    }
    match lane_gate(lane) {
        Ok(()) => true,
        Err(reason) => {
            tracing::info!("[runtime] {} lane off: {reason}", lane.name);
            false
        }
    }
}

/// A lane stage is a large download and waits for quiet; python and the
/// tools venv are small and needed on a fresh install's first turn.
fn waits_for_quiet(stage: &str) -> bool {
    !matches!(stage, "python" | "tools")
}

/// Is this stage already done on disk? A done stage skips the quiet wait.
fn stage_ready(stage: &str) -> bool {
    match stage {
        "python" => python_ready(),
        "tts-model" => stamp_matches(&tts_model_stamp(), TTS_MODEL),
        "stt-model" => stamp_matches(&stt_model_stamp(), STT_MODEL),
        "pictures-model" => stamp_matches(&picture_model_stamp(), PICTURE_MODEL),
        venv => VENVS
            .iter()
            .any(|(name, spec)| *name == venv && env_ready(name, spec)),
    }
}

/// A model stage whose snapshot is already in the shared cache has nothing
/// to download — it only verifies and stamps — so it need not wait for
/// quiet. This is what an install from before the stamps looks like.
fn model_cached(stage: &str) -> bool {
    let repo = match stage {
        "tts-model" => TTS_MODEL,
        "stt-model" => STT_MODEL,
        "pictures-model" => PICTURE_MODEL,
        _ => return false,
    };
    hub_snapshot_present(&hf_home().join("hub"), repo)
}

fn hub_snapshot_present(hub: &Path, repo: &str) -> bool {
    let snapshots = hub
        .join(format!("models--{}", repo.replace('/', "--")))
        .join("snapshots");
    std::fs::read_dir(snapshots).is_ok_and(|mut d| d.next().is_some())
}

/// `waiting`: set while a stage waits for the download slot — a chosen
/// lane's, which the Models page shows ([`LaneRun`]).
async fn prewarm_stages(
    wanted: Wanted,
    progress: &Progress,
    quiet: &Quiet,
    waiting: Option<&std::sync::atomic::AtomicBool>,
) -> Result<()> {
    // Each lane goes through the lane gate (Apple Silicon, memory, disk);
    // a Mac that fails it keeps the runtime + tools and simply never grows
    // that lane. The reason is logged and rides on the progress payload so
    // Settings can say why.
    let tts_on = lane_open(&VOICE_LANE, wanted.voice || wanted.hearing);
    let hearing_on = tts_on && wanted.hearing;
    let pictures_on = lane_open(&PICTURES_LANE, wanted.pictures);
    let stages: &[(&str, bool)] = &[
        ("python", true),
        ("tools", true),
        ("tts", tts_on),
        ("tts-model", tts_on),
        ("stt-model", hearing_on),
        ("pictures", pictures_on),
        ("pictures-model", pictures_on),
    ];
    let total = stages.iter().filter(|(_, on)| *on).count();
    let mut done = 0;

    for (stage, enabled) in stages {
        if !enabled {
            continue;
        }
        if waits_for_quiet(stage) && !stage_ready(stage) && !model_cached(stage) {
            publish_progress(progress, done, total, stage, Phase::WaitingForQuiet);
            wait_for_quiet(quiet, QUIET_POLL).await;
        }
        publish_progress(progress, done, total, stage, Phase::Running);
        run_stage(stage, waiting).await?;
        done += 1;
        let phase = if done == total {
            Phase::Finished
        } else {
            Phase::Running
        };
        publish_progress(progress, done, total, stage, phase);
    }
    tracing::info!("[runtime] prewarm complete");
    Ok(())
}

/// Run one stage inside the download slot. Every `ensure_*` re-checks its
/// own stamp first, so a stage another prewarm finished meanwhile is free.
async fn run_stage(stage: &str, waiting: Option<&std::sync::atomic::AtomicBool>) -> Result<()> {
    let set = |on: bool| {
        if let Some(w) = waiting {
            w.store(on, std::sync::atomic::Ordering::SeqCst);
        }
    };
    set(true);
    let _slot = download_slot().await;
    set(false);
    match stage {
        "python" => {
            ensure_python().await?;
            export_python_env();
        }
        "tools" | "tts" | "pictures" => {
            ensure_venv(stage).await?;
        }
        model if HUB_MODELS.iter().any(|m| m.stage == model) => ensure_hub_model(model).await?,
        _ => unreachable!(),
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    WaitingForQuiet,
    Running,
    Finished,
}

fn publish_progress(progress: &Progress, done: usize, total: usize, current: &str, phase: Phase) {
    progress(&serde_json::json!({
            "app": "runtime",
            "task_id": "runtime-prewarm",
            "label": "Preparing runtime",
            "done": done, "total": total, "current": current,
            "finished": phase == Phase::Finished,
            // The next stage is queued for a quiet moment, not stuck.
            "waiting_for_quiet": phase == Phase::WaitingForQuiet,
            "machine": lanes_status(),
            "at": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
    }));
}

// ---------------------------------------------------------------------------
// Stages
// ---------------------------------------------------------------------------

/// Ensure the pinned interpreter is installed; returns its `python3` path.
pub async fn ensure_python() -> Result<PathBuf> {
    if python_ready() {
        return Ok(python_bin());
    }
    let (_, asset, sha) = PY_ASSETS
        .iter()
        .find(|(arch, _, _)| *arch == std::env::consts::ARCH)
        .with_context(|| format!("no python build for {}", std::env::consts::ARCH))?;

    check_disk_headroom(&runtime_dir(), 1)?;
    let tarball = runtime_dir().join(format!("{asset}.download"));
    download_verified(asset, sha, &tarball).await?;

    // Unpack beside the target then rename, so a crash never leaves a
    // half-written `py/` that stamps as broken-but-present.
    let unpack = runtime_dir().join("py.unpack");
    let _ = std::fs::remove_dir_all(&unpack);
    std::fs::create_dir_all(&unpack)?;
    run_ok(
        tokio::process::Command::new("tar")
            .arg("-xzf")
            .arg(&tarball)
            .arg("-C")
            .arg(&unpack),
        "unpack python",
    )
    .await?;
    let _ = std::fs::remove_dir_all(python_dir());
    // The tarball root is `python/`.
    std::fs::rename(unpack.join("python"), python_dir()).context("move python into place")?;
    let _ = std::fs::remove_dir_all(&unpack);
    let _ = std::fs::remove_file(&tarball);

    let out = run_ok(
        tokio::process::Command::new(python_bin()).arg("--version"),
        "verify python",
    )
    .await?;
    tracing::info!("[runtime] installed {}", out.trim());
    write_stamp(&python_dir(), PY_BUILD)?;
    Ok(python_bin())
}

/// Ensure a named venv exists with its pinned packages; returns its dir.
pub async fn ensure_venv(name: &str) -> Result<PathBuf> {
    let (_, spec) = VENVS
        .iter()
        .find(|(n, _)| *n == name)
        .with_context(|| format!("unknown venv {name}"))?;
    if env_ready(name, spec) {
        // yt-dlp rots as YouTube changes; a quick upgrade check each boot
        // keeps it alive the same way the old binary's self-update did.
        if name == "tools" {
            let _ = pip(
                name,
                &[
                    "install",
                    "-q",
                    "--upgrade",
                    "--pre",
                    "yt-dlp[default,curl-cffi]",
                ],
            )
            .await;
        }
        return Ok(env_dir(name));
    }
    let python = ensure_python().await?;
    check_disk_headroom(&runtime_dir(), 2)?;

    let dir = env_dir(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.parent().context("envs parent")?)?;
    run_ok(
        tokio::process::Command::new(&python)
            .arg("-m")
            .arg("venv")
            .arg(&dir),
        "create venv",
    )
    .await?;
    let mut args = vec!["install", "-q"];
    args.extend(spec.iter().copied());
    pip(name, &args).await?;
    write_stamp(&dir, &spec.join(" "))?;
    tracing::info!("[runtime] venv {name} ready");
    Ok(dir)
}

/// PyPI mirrors a failed install retries through, in order — for regions
/// where pypi.org is blocked or crawling (mainland China).
const PYPI_MIRRORS: &[&str] = &[
    "https://pypi.tuna.tsinghua.edu.cn/simple",
    "https://mirrors.aliyun.com/pypi/simple/",
];

/// The pip invocations to try: `args` unchanged first, then once per
/// mirror with `-i <mirror>` — only for installs, and never when the
/// caller already named an index.
fn pip_attempts(args: &[&str]) -> Vec<Vec<String>> {
    let first: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let install = args.first() == Some(&"install");
    let names_index = args
        .iter()
        .any(|a| *a == "-i" || a.starts_with("--index-url") || a.starts_with("--extra-index-url"));
    let mut out = vec![first.clone()];
    if install && !names_index {
        for m in PYPI_MIRRORS {
            let mut a = first.clone();
            a.insert(1, "-i".into());
            a.insert(2, m.to_string());
            out.push(a);
        }
    }
    out
}

async fn pip(env: &str, args: &[&str]) -> Result<String> {
    let mut last = None;
    for (i, attempt) in pip_attempts(args).iter().enumerate() {
        if i > 0 {
            tracing::warn!("[runtime] pip retrying through {}", attempt[2]);
        }
        match run_ok(
            tokio::process::Command::new(env_bin(env, "pip")).args(attempt),
            "pip",
        )
        .await
        {
            Ok(out) => return Ok(out),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("pip: nothing to run")))
}

/// A model fetched from the Hugging Face Hub into the shared cache: the one
/// shape the voice, hearing and picture models have. How such a model is
/// fetched is decided in [`crate::hf_fetch`] and started only by
/// [`ensure_hub_model`]; a model is added by adding a row here (and its
/// constant, stamp and stage name), never by writing another fetch.
pub struct HubModel {
    /// The stage name `prewarm_stages` runs it under.
    pub stage: &'static str,
    pub repo: &'static str,
    pub name: &'static str,
    /// The download, in GB of 10^9 bytes: the total of the model's files in the
    /// Hub's listing at [`crate::hf_fetch::REVISION`], rounded to 0.1 (read
    /// 2026-12-07). The one figure the confirm panel and the bar both name
    /// (`/api/uses`; the bar reads the listing itself once it answers). Not the
    /// venv's packages, and distinct from the free disk needed to install.
    pub size_gb: f64,
    /// The venv whose Python runs the library's fetch.
    pub venv: &'static str,
    /// Free disk it needs, whole GB.
    pub need_gb: u64,
    /// What a person is told is being fetched, with its size where it is the
    /// whole fetch. (The hearing page names its own, which counts the voice
    /// environment under it when that is missing too: `stt_mlx::download_of`.)
    pub what: &'static str,
    /// How the library is asked: see [`crate::hf_fetch::LibraryStep`].
    pub step: crate::hf_fetch::LibraryStep,
    /// The file that says the model is whole.
    pub stamp: fn() -> PathBuf,
}

/// Every model the engine fetches from the Hub. Exactly these three
/// (`hub_models_are_fetched_in_one_place` fails on a fourth fetch).
pub const HUB_MODELS: [HubModel; 3] = [
    HubModel {
        stage: "tts-model",
        repo: TTS_MODEL,
        name: "Qwen3-TTS 0.6B",
        size_gb: 2.5,
        venv: "tts",
        need_gb: 6,
        what: "her voice model",
        // Loads it too, as it always has: a voice that will not load is found
        // out here, not on the first spoken line.
        step: crate::hf_fetch::LibraryStep::LoadAudioModel,
        stamp: tts_model_stamp,
    },
    HubModel {
        stage: "stt-model",
        repo: STT_MODEL,
        name: "Whisper large-v3 turbo",
        size_gb: 1.6,
        venv: "tts",
        need_gb: 3,
        what: "the hearing model (1.6 GB)",
        // Downloaded, not loaded: the sidecar reads it from this cache by
        // local path (`local_files_only`), so hearing never reaches the hub.
        step: crate::hf_fetch::LibraryStep::Snapshot,
        stamp: stt_model_stamp,
    },
    HubModel {
        stage: "pictures-model",
        repo: PICTURE_MODEL,
        name: "FLUX.2 klein 4B",
        size_gb: 4.6,
        venv: "pictures",
        need_gb: PICTURES_LANE.disk_gb,
        what: "the picture model (about 5 GB)",
        step: crate::hf_fetch::LibraryStep::Snapshot,
        stamp: picture_model_stamp,
    },
];

/// What a person is told is being fetched for `repo` ([`HubModel::what`]).
pub fn what_is_fetched(repo: &str) -> &'static str {
    HUB_MODELS.iter().find(|m| m.repo == repo).map_or("a model", |m| m.what)
}

fn hub_model(stage: &str) -> &'static HubModel {
    HUB_MODELS.iter().find(|m| m.stage == stage).expect("a stage that fetches a hub model")
}

/// The library's fetch of one model, run in its venv ([`crate::hf_fetch::Steps`]).
struct LibraryRun {
    model: &'static HubModel,
}

#[async_trait::async_trait]
impl crate::hf_fetch::Steps for LibraryRun {
    async fn library(&self, offline: bool) -> std::result::Result<(), String> {
        let code = crate::hf_fetch::library_code(self.model.step, self.model.repo, offline);
        let mut cmd = tokio::process::Command::new(env_bin(self.model.venv, "python3"));
        cmd.arg("-c")
            .arg(&code)
            .env("HF_HOME", hf_home())
            // Asked each try: a VPN switched on between two is noticed.
            .env("HF_ENDPOINT", crate::hf_mirror::endpoint().await);
        if offline {
            cmd.env("HF_HUB_OFFLINE", "1");
        }
        run_ok(&mut cmd, self.model.stage)
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:#}"))
    }

    async fn hub(&self) -> crate::hf_fetch::Hub {
        crate::hf_fetch::Hub {
            bases: crate::hf_mirror::bases().await,
            users: crate::hf_mirror::endpoint_is_users().await,
        }
    }
}

/// Fetch one hub model into the shared HF cache and stamp it, so the model's
/// `*_ready` is a file test and a later boot skips both the fetch and the
/// quiet wait. A failure is a [`crate::hf_fetch::Failure`]: what was the
/// matter, and whether trying again can help, which the page, the picture
/// tool and the voice status tell the person. Every `ensure_*` of a model
/// goes through here.
async fn ensure_hub_model(stage: &str) -> Result<()> {
    let model = hub_model(stage);
    if stamp_matches(&(model.stamp)(), model.repo) {
        return Ok(());
    }
    if let Err(e) = check_disk_headroom(&runtime_dir(), model.need_gb) {
        let failure = crate::hf_fetch::Failure::classify(&format!("{e:#}"), false);
        return Err(crate::hf_fetch::failed(model.repo, failure).into());
    }
    let cache = hf_home().join("hub");
    crate::hf_fetch::fetch(model.repo, &cache, &LibraryRun { model }, &crate::hf_fetch::Pace::patient()).await?;
    std::fs::write((model.stamp)(), model.repo)?;
    tracing::info!("[runtime] {} ready", model.what);
    Ok(())
}

/// The one Hugging Face cache every managed model shares.
pub fn hf_home() -> PathBuf {
    crate::paths::linggen_home().join("models/hf-hub")
}

// ---------------------------------------------------------------------------
// Download + helpers
// ---------------------------------------------------------------------------

/// Download a release asset with `.part` resume and SHA-256 verification,
/// trying GitHub first and the linggen.dev `/dl` mirror second.
async fn download_verified(asset: &str, sha256: &str, dest: &Path) -> Result<()> {
    if dest.exists() && file_sha256(dest)? == sha256 {
        return Ok(());
    }
    std::fs::create_dir_all(dest.parent().context("dest parent")?)?;
    let urls = crate::mirror::sources(&format!(
        "https://github.com/linggen/linggen-releases/releases/download/{PY_RELEASE_TAG}/{asset}"
    ));
    let part = dest.with_extension("part");
    let mut last = None;
    for url in &urls {
        match download_resumable(url, &part).await {
            Ok(()) => {
                let got = file_sha256(&part)?;
                if got != sha256 {
                    // A corrupt body from one source is exactly what the
                    // other source is for — clear the .part and move on.
                    let _ = std::fs::remove_file(&part);
                    tracing::warn!("[runtime] sha256 mismatch for {asset} from {url}");
                    last = Some(anyhow::anyhow!("sha256 mismatch for {asset}: got {got}"));
                    continue;
                }
                std::fs::rename(&part, dest)?;
                return Ok(());
            }
            Err(e) => {
                tracing::warn!("[runtime] download failed from {url}: {e:#}");
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no download source for {asset}")))
}

pub(crate) async fn download_resumable(url: &str, part: &Path) -> Result<()> {
    let have = part.metadata().map(|m| m.len()).unwrap_or(0);
    let client = reqwest::Client::builder()
        .connect_timeout(crate::mirror::CONNECT_TIMEOUT)
        .build()?;
    let mut req = client.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let resp = req.send().await?.error_for_status()?;
    // A server that ignores the Range header restarts the body from zero.
    let append = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT && have > 0;
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(append)
        .write(true)
        .truncate(!append)
        .open(part)
        .await?;
    let mut stream = resp.bytes_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        file.write_all(&chunk?).await?;
    }
    file.flush().await?;
    Ok(())
}

pub fn file_sha256(path: &Path) -> Result<String> {
    let mut hasher = sha2::Sha256::new();
    let mut f = std::fs::File::open(path)?;
    std::io::copy(&mut f, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Refuse to start a stage without `need_gb` of free disk — a full disk
/// mid-unpack is worse than a missing runtime.
pub fn check_disk_headroom(dir: &Path, need_gb: u64) -> Result<()> {
    let free = disk_free_gb(dir);
    if free < need_gb {
        bail!("low disk: {free}GB free, need {need_gb}GB");
    }
    Ok(())
}

async fn run_ok(cmd: &mut tokio::process::Command, what: &str) -> Result<String> {
    let out = cmd.output().await.with_context(|| what.to_string())?;
    if !out.status.success() {
        bail!(
            "{what} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(memory_gb: u64, disk_gb: u64) -> Machine {
        Machine {
            macos: true,
            apple_silicon: true,
            memory_gb,
            disk_gb,
        }
    }

    #[test]
    fn lane_opens_on_a_capable_mac() {
        assert_eq!(gate(&VOICE_LANE, &mac(16, 50)), Ok(()));
        assert_eq!(gate(&PICTURES_LANE, &mac(16, 8)), Ok(()));
    }

    #[test]
    fn lane_closes_off_mac_and_off_apple_silicon() {
        let linux = Machine {
            macos: false,
            apple_silicon: false,
            memory_gb: 64,
            disk_gb: 500,
        };
        assert_eq!(gate(&PICTURES_LANE, &linux), Err("needs a Mac".into()));
        let intel = Machine {
            macos: true,
            apple_silicon: false,
            memory_gb: 64,
            disk_gb: 500,
        };
        assert_eq!(
            gate(&VOICE_LANE, &intel),
            Err("needs an Apple Silicon Mac".into())
        );
    }

    #[test]
    fn lane_closes_on_small_memory_then_disk() {
        assert_eq!(
            gate(&VOICE_LANE, &mac(8, 100)),
            Err("needs 16 GB of memory, this Mac has 8 GB".into())
        );
        assert_eq!(
            gate(&PICTURES_LANE, &mac(32, 7)),
            Err("needs 8 GB free on disk, 7 GB free now".into())
        );
    }

    #[test]
    fn unreadable_memory_fails_closed() {
        assert!(gate(&VOICE_LANE, &mac(0, 100)).is_err());
    }

    #[test]
    fn pip_install_retries_through_the_mirrors_after_the_plain_try() {
        let got = pip_attempts(&["install", "-q", "--upgrade", "--pre", "yt-dlp"]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], ["install", "-q", "--upgrade", "--pre", "yt-dlp"]);
        assert_eq!(
            got[1],
            [
                "install",
                "-i",
                "https://pypi.tuna.tsinghua.edu.cn/simple",
                "-q",
                "--upgrade",
                "--pre",
                "yt-dlp"
            ]
        );
        assert_eq!(got[2][2], "https://mirrors.aliyun.com/pypi/simple/");
    }

    #[test]
    fn pip_keeps_a_named_index_and_non_installs_alone() {
        assert_eq!(
            pip_attempts(&["install", "-i", "https://x/simple", "a"]).len(),
            1
        );
        assert_eq!(pip_attempts(&["list"]).len(), 1);
    }

    /// A predicate that says "busy" `busy` times, then "quiet", counting asks.
    fn quiet_after(busy: usize) -> (Quiet, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let asks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = asks.clone();
        let quiet: Quiet = std::sync::Arc::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= busy
        });
        (quiet, asks)
    }

    #[tokio::test]
    async fn a_download_waits_until_the_machine_is_quiet() {
        let (quiet, asks) = quiet_after(3);
        wait_for_quiet(&quiet, std::time::Duration::from_millis(1)).await;
        // Three busy answers, then the quiet one that let it through.
        assert_eq!(asks.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn a_quiet_machine_starts_at_once() {
        let (quiet, asks) = quiet_after(0);
        let started = std::time::Instant::now();
        wait_for_quiet(&quiet, std::time::Duration::from_secs(60)).await;
        assert_eq!(asks.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(always_quiet()());
    }

    #[tokio::test]
    async fn a_busy_machine_never_starts() {
        let (quiet, _) = quiet_after(usize::MAX);
        let wait = wait_for_quiet(&quiet, std::time::Duration::from_millis(1));
        let r = tokio::time::timeout(std::time::Duration::from_millis(50), wait).await;
        assert!(r.is_err(), "a download started while the machine was busy");
    }

    #[test]
    fn only_the_lane_stages_wait_for_quiet() {
        for stage in ["tts", "tts-model", "stt-model", "pictures", "pictures-model"] {
            assert!(waits_for_quiet(stage), "{stage} should wait");
        }
        for stage in ["python", "tools"] {
            assert!(!waits_for_quiet(stage), "{stage} should not wait");
        }
    }

    #[test]
    fn a_cached_snapshot_is_recognised_and_an_empty_one_is_not() {
        let hub = tempfile::tempdir().unwrap();
        let repo = "org/model-4bit";
        assert!(!hub_snapshot_present(hub.path(), repo));
        let snaps = hub.path().join("models--org--model-4bit/snapshots");
        std::fs::create_dir_all(&snaps).unwrap();
        assert!(!hub_snapshot_present(hub.path(), repo));
        std::fs::create_dir_all(snaps.join("abc123")).unwrap();
        assert!(hub_snapshot_present(hub.path(), repo));
        assert!(!model_cached("tts"), "a venv stage is never a cached model");
    }

    #[test]
    fn boot_does_not_want_local_voice_or_pictures() {
        assert!(!BOOT.voice, "boot must not download voice");
        assert!(!BOOT.pictures, "boot must not download pictures");
    }

    #[test]
    fn hearing_is_fetched_on_first_use_and_needs_what_her_voice_needs() {
        assert!(!BOOT.hearing, "boot must not download the hearing model");
        assert_ne!(STT_MODEL, TTS_MODEL);
        // Hearing is a stage of the voice lane: no lane of its own.
        assert!(LANES.iter().all(|l| l.name != "hearing"));
    }

    /// Rule 1: a fetch that fails does not stay "running" — the next press
    /// starts another and is told it is a retry; one that works clears it; and
    /// one that runs blocks a second. Instances are the test's own (the
    /// engine's one is a static the parallel tests share).
    #[tokio::test]
    async fn a_failed_fetch_is_failed_not_running_and_the_next_press_retries() {
        let attempt = Attempt::default();
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let then = |ran: &std::sync::Arc<std::sync::atomic::AtomicUsize>| {
            let ran = ran.clone();
            move || { ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
        };
        assert_eq!(attempt.state(), AttemptState::Idle);

        let run = attempt.begin().unwrap();
        assert_eq!(attempt.state(), AttemptState::Running { retry: false });
        assert!(attempt.begin().is_none(), "one at a time");
        run_attempt(run, async { anyhow::bail!("offline") }, then(&ran)).await;
        assert_eq!(attempt.state(), AttemptState::Failed, "a failure is not left as running");
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 0, "the next step waits on a fetch that worked");

        let run = attempt.begin().unwrap();
        assert_eq!(attempt.state(), AttemptState::Running { retry: true }, "the retry says it is one");
        run_attempt(run, async { Ok(()) }, then(&ran)).await;
        assert_eq!(attempt.state(), AttemptState::Idle);
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A task that panics, or is dropped, leaves "failed", never "running".
    #[tokio::test]
    async fn a_fetch_that_panics_or_is_dropped_leaves_failed() {
        let attempt = Attempt::default();
        let run = attempt.begin().unwrap();
        let task = tokio::spawn(run_attempt(run, async { panic!("boom") }, || ()));
        assert!(task.await.unwrap_err().is_panic());
        assert_eq!(attempt.state(), AttemptState::Failed);

        let run = attempt.begin().unwrap();
        let pending = run_attempt(run, std::future::pending(), || ());
        drop(pending);
        assert_eq!(attempt.state(), AttemptState::Failed);
    }

    #[tokio::test]
    async fn the_download_slot_admits_one_at_a_time() {
        let first = download_slot().await;
        let second = tokio::time::timeout(std::time::Duration::from_millis(20), download_slot());
        assert!(second.await.is_err(), "two downloads held the slot at once");
        drop(first);
        let _again = download_slot().await;
    }

    /// What the Models page draws for a local lane: the needs, this Mac, the
    /// gate's reason, and the fetch — decided here.
    #[test]
    fn a_lane_view_says_needs_machine_refusal_and_fetch() {
        let small = lane_view(&VOICE_LANE, &mac(8, 100), LaneRunState::Idle);
        assert_eq!((small.needs_memory_gb, small.needs_disk_gb), (16, 6));
        assert_eq!((small.memory_gb, small.disk_free_gb), (8, Some(100)));
        assert_eq!(small.refused.as_deref(), Some("needs 16 GB of memory, this Mac has 8 GB"));
        assert_eq!(small.fetch, None);

        let full = lane_view(&VOICE_LANE, &mac(32, 2), LaneRunState::Idle);
        assert_eq!(full.refused.as_deref(), Some("needs 6 GB free on disk, 2 GB free now"));
        let unread = lane_view(&VOICE_LANE, &mac(32, u64::MAX), LaneRunState::Idle);
        assert_eq!((unread.disk_free_gb, unread.refused), (None, None));

        // While it runs, the disk it is filling does not refuse it.
        let waiting = lane_view(&VOICE_LANE, &mac(32, 2), LaneRunState::Running { waiting: true });
        assert_eq!((waiting.refused, waiting.fetch), (None, Some(LaneFetch::Waiting)));
        let lane = Lane { name: "voice", min_memory_gb: 16, disk_gb: 6, model: "t/lane-view-running" };
        let running = lane_view(&lane, &mac(32, 50), LaneRunState::Running { waiting: false });
        assert_eq!(running.fetch, Some(LaneFetch::Downloading { done_bytes: None, total_bytes: None, note: None }));
    }

    #[test]
    fn a_failed_lane_says_why_in_the_fetchs_words() {
        let lane = Lane { name: "voice", min_memory_gb: 16, disk_gb: 6, model: "t/lane-view-failed" };
        let Some(LaneFetch::Failed { reason }) = lane_view(&lane, &mac(32, 50), LaneRunState::Failed).fetch else {
            panic!("a failed run is told as failed");
        };
        assert_eq!(reason, "Couldn't fetch a model. Press Retry to try again.");
        let said = "pip: Connection reset by peer";
        crate::hf_fetch::failed(lane.model, crate::hf_fetch::Failure::classify(said, false));
        let Some(LaneFetch::Failed { reason }) = lane_view(&lane, &mac(32, 50), LaneRunState::Failed).fetch else {
            panic!("a failed run is told as failed");
        };
        assert_eq!(reason, "Couldn't fetch a model: the connection dropped. Press Retry to try again.");
        assert!(reason.split_whitespace().count() <= 20);
        // The gate's disk refusal reads as a full disk.
        let gate_said = crate::hf_fetch::Failure::classify("voice lane: needs 6 GB free on disk, 2 GB free now", false);
        assert_eq!(gate_said.cause, crate::hf_fetch::Cause::Disk);
    }

    /// A second read of this Mac within the window measures nothing again;
    /// one after it measures anew.
    #[test]
    fn this_mac_is_measured_again_only_after_the_window() {
        let last = std::sync::Mutex::new(None);
        let measured = std::cell::Cell::new(0);
        let measure = || {
            measured.set(measured.get() + 1);
            mac(32, 100 + measured.get())
        };
        let start = std::time::Instant::now();
        assert_eq!(recent(&last, start, measure).disk_gb, 101);
        assert_eq!(recent(&last, start + std::time::Duration::from_secs(29), measure).disk_gb, 101);
        assert_eq!(measured.get(), 1, "a read within the window reuses the measure");
        assert_eq!(recent(&last, start + MEASURE_FOR, measure).disk_gb, 102);
        assert_eq!(measured.get(), 2);
    }

    /// The bar's total is the Hub's listing, else the declared size: the
    /// figure the confirm panel names.
    #[test]
    fn the_bars_total_is_the_figure_the_panel_names() {
        assert_eq!(declared_bytes(TTS_MODEL), 2_500_000_000);
        let landed = |total_bytes| Some(crate::hf_fetch::Landed { done_bytes: 7, total_bytes });
        let bar = |landed| match downloading(TTS_MODEL, landed, None) {
            LaneFetch::Downloading { done_bytes, total_bytes, .. } => (done_bytes, total_bytes),
            other => panic!("{other:?}"),
        };
        assert_eq!(bar(landed(None)), (Some(7), Some(2_500_000_000)));
        assert_eq!(bar(landed(Some(2_498_419_405))), (Some(7), Some(2_498_419_405)));
        assert_eq!(bar(None), (None, None), "no bytes yet (the venv): the bar only pulses");
    }

    #[test]
    fn each_lane_names_its_model_and_has_one_run() {
        assert_eq!(VOICE_LANE.model, TTS_MODEL);
        assert_eq!(PICTURES_LANE.model, PICTURE_MODEL);
        assert!(std::ptr::eq(lane_run(&VOICE_LANE), lane_run(&VOICE_LANE)));
        assert!(!std::ptr::eq(lane_run(&VOICE_LANE), lane_run(&PICTURES_LANE)));
    }

    #[test]
    fn lanes_status_names_every_lane() {
        let v = lanes_status();
        let names: Vec<&str> = v["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["voice", "pictures"]);
    }
}
