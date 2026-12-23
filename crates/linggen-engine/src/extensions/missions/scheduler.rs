use super::outcome::RunEnd;
use super::run_if::{self, Trigger};
use crate::engine::events::{AgentStatusKind, NotificationPayload, ServerEvent};
use crate::engine::mission::record::{Mission, MissionRunEntry, SkipKind};
use crate::util::LockExt;
use chrono::Local;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::time;
use tracing::{debug, info, warn};

/// What the scheduler needs from the daemon — and nothing else of it. The
/// daemon builds one per spawn (`ServerState::scheduler_host`).
pub struct SchedulerHost {
    pub manager: Arc<crate::engine::agent::AgentManager>,
    pub events_tx: crate::engine::event_bus::EventBus,
    pub skills: Arc<crate::extensions::skills::SkillLoader>,
    pub missions: Arc<super::MissionLoader>,
    pub pending_ask_user:
        Arc<tokio::sync::Mutex<HashMap<String, crate::engine::tools::PendingAskUser>>>,
    /// True when no one has spoken for `window_secs` and no top-level run is
    /// in flight — the only time background work may start.
    pub quiet: Box<dyn Fn(u64) -> bool + Send + Sync>,
    /// Publish an agent's status (agent id, status, detail, session id).
    #[allow(clippy::type_complexity)]
    pub status: Box<
        dyn Fn(
                String,
                AgentStatusKind,
                Option<String>,
                Option<String>,
            ) -> futures_util::future::BoxFuture<'static, ()>
            + Send
            + Sync,
    >,
}

impl SchedulerHost {
    fn quiet_for_background(&self, window_secs: u64) -> bool {
        (self.quiet)(window_secs)
    }

    async fn send_agent_status(
        &self,
        agent_id: String,
        status: AgentStatusKind,
        detail: Option<String>,
        _parent_agent_id: Option<String>,
        session_id: Option<String>,
    ) {
        (self.status)(agent_id, status, detail, session_id).await
    }
}

/// How often the scheduler checks missions (seconds).
const CHECK_INTERVAL_SECS: u64 = 10;

/// Maximum triggers per mission per day to prevent runaway cost.
const MAX_TRIGGERS_PER_DAY: u32 = 100;

/// Maximum catch-up attempts per mission per local day. A mission that
/// keeps *failing* must not burn the day's token budget by re-firing on
/// every turn seam — observed with the dream mission (a dozen ~50k-token
/// sessions in one evening ending in a provider 429). Cron fires and
/// manual triggers are not counted against this cap.
const CATCHUP_MAX_ATTEMPTS_PER_DAY: usize = 3;

/// Background mission work — the catch-up sweep, and cron fires of missions
/// that can catch up later — runs only after this much user-quiet: no chat
/// turn in the window and no top-level run in flight. The quiet clock is
/// seeded at boot, so a fresh daemon also waits this long before its first
/// catch-up (model prewarm and the user's first look at the UI win).
const QUIET_WINDOW_SECS: u64 = 600;

/// In-flight guard shared by **every** dispatch path — cron tick,
/// turn-seam catch-up, and the manual trigger API. The tick keeps its own
/// per-mission `running` flag, but catch-up and manual runs used to
/// bypass it entirely, so two dream runs could overlap and double-spend.
/// All paths funnel through `dispatch_mission_prompt`, so the guard
/// lives there.
static IN_FLIGHT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

/// RAII claim on a mission id in [`IN_FLIGHT`]. Dropping releases the
/// claim, including on early returns and panics inside the run.
struct InFlightGuard(String);

impl InFlightGuard {
    /// Claim `mission_id`; `None` when a run is already in flight.
    fn claim(mission_id: &str) -> Option<Self> {
        let mut set = IN_FLIGHT.lock_ok();
        set.insert(mission_id.to_string())
            .then(|| Self(mission_id.to_string()))
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = IN_FLIGHT.lock() {
            set.remove(&self.0);
        }
    }
}

/// True while a run of `mission_id` holds the in-flight claim. The
/// trigger API checks this before pre-creating a session, so a skipped
/// trigger doesn't leave an orphan empty session row behind.
pub fn mission_in_flight(mission_id: &str) -> bool {
    IN_FLIGHT
        .lock()
        .map(|set| set.contains(mission_id))
        .unwrap_or(false)
}

/// Per-mission tracking state.
struct MissionState {
    /// Last minute we fired this mission (to dedup within the same minute).
    last_fire_minute: Option<i64>,
    /// Daily trigger count + the date it applies to.
    daily_count: u32,
    daily_date: Option<chrono::NaiveDate>,
    /// True while a dispatched mission run is still executing.
    running: Arc<std::sync::atomic::AtomicBool>,
}

impl MissionState {
    fn new() -> Self {
        Self {
            last_fire_minute: None,
            daily_count: 0,
            daily_date: None,
            running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Reset daily count if the date has changed.
    fn maybe_reset_daily(&mut self, today: chrono::NaiveDate) {
        if self.daily_date != Some(today) {
            self.daily_count = 0;
            self.daily_date = Some(today);
        }
    }
}

/// Background loop that evaluates cron missions and triggers agent runs.
pub async fn mission_scheduler_loop(state: Arc<SchedulerHost>) {
    // A fresh process has no live runs — heal rows left `running` by a
    // dead daemon (hang, crash, restart) so history shows the truth and
    // catch-up sees the slot as unfilled.
    state.missions.mark_running_runs_interrupted();

    let mut interval = time::interval(Duration::from_secs(CHECK_INTERVAL_SECS));
    let mut mission_states: HashMap<String, MissionState> = HashMap::new();
    let mut last_catchup_minute: i64 = -1;

    loop {
        interval.tick().await;

        let now = Local::now();
        let today = now.date_naive();
        let current_minute = now.timestamp() / 60;

        // The catch-up sweep rides the tick, once a minute. It no-ops unless
        // a mission is overdue AND the machine is quiet (gate inside) — this
        // replaced the fire-right-after-a-chat-turn hook, which started
        // background mission runs exactly when they contend with the user.
        if current_minute != last_catchup_minute {
            last_catchup_minute = current_minute;
            maybe_fire_catchup_missions(state.clone());
        }

        let enabled_missions = match state.missions.list_enabled_missions() {
            Ok(m) => m,
            Err(e) => {
                debug!("Mission scheduler: failed to list missions: {}", e);
                continue;
            }
        };

        for mission in &enabled_missions {
            let mission_key = &mission.id;

            let ms = mission_states
                .entry(mission_key.clone())
                .or_insert_with(MissionState::new);
            ms.maybe_reset_daily(today);

            // Check daily trigger cap
            if ms.daily_count >= MAX_TRIGGERS_PER_DAY {
                debug!(
                    "Mission scheduler: mission '{}' hit daily cap ({}), skipping",
                    mission.id, MAX_TRIGGERS_PER_DAY
                );
                continue;
            }

            // Check dedup: don't fire twice in the same minute
            if ms.last_fire_minute == Some(current_minute) {
                continue;
            }

            // Check if cron matches current time
            if !cron_matches_now(&mission.schedule, &now) {
                continue;
            }

            // Working dir: `cwd` → legacy `project` → env cwd, with
            // `~`/`$VAR` expansion (so the agent's Bash tool can spawn in it).
            let (root, project_path) = mission_root(mission);

            // Busy-skip: if previous run is still executing, skip and log.
            if ms.running.load(std::sync::atomic::Ordering::Relaxed) {
                info!(
                    "Mission scheduler: mission '{}' still running, skipping trigger",
                    mission.id
                );
                record_skip(&state, mission, SkipKind::Busy);
                ms.last_fire_minute = Some(current_minute);
                continue;
            }

            // Contention guard: a cron-due mission that can catch up later
            // defers while the user is active — same model, the user's chat
            // wins; the catch-up sweep re-fires it in the next quiet window.
            // Missions without catchup_hours fire anyway: deferring those
            // would silently lose the day's run.
            if mission.catchup_hours.is_some() && !state.quiet_for_background(QUIET_WINDOW_SECS) {
                info!(
                    "Mission scheduler: '{}' due but user is active — deferring to catch-up",
                    mission.id
                );
                ms.last_fire_minute = Some(current_minute);
                continue;
            }

            // Fire!
            ms.last_fire_minute = Some(current_minute);
            ms.daily_count += 1;

            info!(
                "Mission scheduler: triggering mission '{}' (cwd: {:?})",
                mission.id, mission.cwd
            );

            // Agent dispatch. Entry-script pre-stage lands in Phase 2 — today
            // every mission runs the agent loop directly.
            ms.running.store(true, std::sync::atomic::Ordering::Relaxed);

            state
                .manager
                .update_agent_activity(&project_path, &mission.agent_id)
                .await;

            let state_clone = state.clone();
            let mission_owned = mission.clone();
            let project_path_owned = project_path.clone();
            let root_owned = root.clone();
            let running_flag = ms.running.clone();

            tokio::spawn(async move {
                dispatch_mission_prompt(
                    state_clone,
                    root_owned,
                    &project_path_owned,
                    &mission_owned,
                    None,
                    Trigger::Scheduled,
                )
                .await;
                running_flag.store(false, std::sync::atomic::Ordering::Relaxed);
            });
        }

        // Clean up state for missions that no longer exist
        let active_keys: std::collections::HashSet<String> =
            enabled_missions.iter().map(|m| m.id.clone()).collect();
        mission_states.retain(|k, _| active_keys.contains(k));
    }
}

/// Check if a cron expression matches the current time (within the current minute).
fn cron_matches_now(schedule: &str, now: &chrono::DateTime<Local>) -> bool {
    let cron_schedule = match super::parse_cron(schedule) {
        Ok(s) => s,
        Err(_) => return false,
    };

    let one_min_ago = *now - chrono::Duration::seconds(60);
    if let Some(next) = cron_schedule.after(&one_min_ago).next() {
        let next_minute = next.timestamp() / 60;
        let now_minute = now.timestamp() / 60;
        next_minute == now_minute
    } else {
        false
    }
}

/// Mission session title — `{name} session`, mirroring skill sessions.
/// Falls back to the mission id when no friendly name is set. The mission
/// badge in the UI already labels these as missions, and the list shows
/// relative time, so the title stays short.
fn mission_session_title(mission: &Mission) -> String {
    let label = mission.name.as_deref().unwrap_or(&mission.id);
    format!("{} session", label)
}

/// User-side "go" messages for a mission run. The first item lands in the
/// session immediately as the initial user turn; any remaining items are
/// drained one-per-assistant-final-reply via `AgentEngine.kickoff_queue`
/// so authors can stage multi-turn onboarding (e.g. greet, then start work)
/// without batching everything into one model reply.
///
/// Missions without an explicit `kickoff:` list fall back to a single
/// generic "run the X mission" line.
pub fn mission_kickoff_messages(
    mission: &Mission,
    day: Option<&str>,
    attended: bool,
) -> Vec<String> {
    if let Some(day) = day {
        // Attended day runs (calendar click — a user is watching) get
        // their own kickoff so review steps that need a reachable user
        // never leak into unattended runs.
        if attended && !mission.kickoff_attended.is_empty() {
            return mission
                .kickoff_attended
                .iter()
                .map(|item| item.replace("$DAY", day))
                .collect();
        }
        if !mission.kickoff_day.is_empty() {
            return mission
                .kickoff_day
                .iter()
                .map(|item| item.replace("$DAY", day))
                .collect();
        }
        let label = mission.name.as_deref().unwrap_or(&mission.id);
        return vec![format!(
            "Run the \"{label}\" mission scoped to the single day {day}, per your system prompt."
        )];
    }
    if !mission.kickoff.is_empty() {
        return mission.kickoff.clone();
    }
    let label = mission.name.as_deref().unwrap_or(&mission.id);
    vec![format!(
        "Run the \"{}\" mission per your system prompt.",
        label
    )]
}

/// A mission run's session: it works in the mission's `cwd:` (else its
/// project, else where a plain chat does), on the mission's agent and model.
pub(crate) fn mission_session_meta(
    mission: &Mission,
    session_id: &str,
) -> crate::state_fs::sessions::SessionMeta {
    let mission_cwd = mission.cwd.clone().or_else(|| mission.project.clone());
    // A mission with no `cwd:` works where a plain chat does.
    let cwd = mission_cwd.unwrap_or_else(|| crate::state_fs::sessions::fallback_cwd(None));
    let mut meta = crate::state_fs::sessions::SessionMeta {
        runtime: Default::default(),
        parent_session_id: None,
        id: session_id.to_string(),
        title: mission_session_title(mission),
        created_at: crate::util::now_ts_secs(),
        updated_at: 0,
        // Missions are a first-class subsystem; they don't bind a skill.
        // `creator: "mission"` alone distinguishes mission sessions.
        skill: None,
        creator: "mission".into(),
        cwd: String::new(),
        project: None,
        project_name: None,
        mission_id: Some(mission.id.clone()),
        // The mission's agent is the session's one member, on the mission's
        // model: the UI header shows it, and a follow-up chat turn runs on
        // it rather than the global default.
        agents: vec![crate::state_fs::sessions::SessionMember {
            id: mission.agent_id.clone(),
            model: mission.model.clone(),
        }],
        legacy: Default::default(),
        user_id: None,
        // Stamped by the store as the session is made.
        mac_account: None,
        compact_threshold: None,
        compact_focus: None,
        // Mission sessions carry the mission name as canonical title.
        title_locked: true,
        withheld_tools: Vec::new(),
        model_fallback: model_fallback_for(mission),
        effort: None,
        talk_mode: None,
        params: Default::default(),
    };
    meta.set_cwd(&cwd);
    meta
}

/// A mission that names its own `model:` runs on it and nothing else: a
/// failed call ends the run on that model, never on the global fallback
/// list (the owner keeps some models for his own use). One that names none
/// follows the global fallback switch.
fn model_fallback_for(mission: &Mission) -> Option<bool> {
    mission.model.is_some().then_some(false)
}

/// Create a new session for a mission run in the global session store.
pub fn create_mission_session(
    store: &crate::state_fs::SessionStore,
    mission: &Mission,
) -> Option<String> {
    let session_id = format!(
        "sess-{}-{}",
        crate::util::now_ts_secs(),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let meta = mission_session_meta(mission, &session_id);
    match store.add_session(&meta) {
        Ok(_) => Some(session_id),
        Err(e) => {
            warn!("Mission scheduler: failed to create session: {}", e);
            None
        }
    }
}

/// Public wrapper for triggering a mission manually (from API).
/// Accepts an optional pre-created `session_id` so the caller can return
/// it immediately, and an optional target `day` (YYYY-MM-DD) that swaps
/// in the mission's day-scoped kickoff (`kickoff-day` frontmatter).
pub async fn dispatch_mission_prompt_public(
    state: Arc<SchedulerHost>,
    root: std::path::PathBuf,
    project_path: &str,
    mission: &Mission,
    session_id: Option<String>,
    day: Option<String>,
    attended: bool,
) {
    let trigger = Trigger::Manual { day, attended };
    dispatch_mission_prompt(state, root, project_path, mission, session_id, trigger).await;
}

/// Resolve a mission's working dir the same way the scheduler loop does:
/// `cwd` → legacy `project` → current dir, with `~`/`$VAR` expansion.
fn mission_root(mission: &Mission) -> (std::path::PathBuf, String) {
    let raw_cwd = mission
        .cwd
        .clone()
        .or_else(|| mission.project.clone())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
    let root = crate::util::resolve_path(std::path::Path::new(&raw_cwd));
    let project_path = root.to_string_lossy().to_string();
    (root, project_path)
}

/// Catch-up sweep, called from the scheduler tick once a minute.
/// Scans all enabled missions whose `catchup_hours` is set, and fires any
/// with a missed slot (see [`missed_slot`]): a scheduled time inside the
/// last `catchup_hours` that no run started at or after. Used to recover
/// from missed cron fires when the machine was off/asleep — the scheduler
/// tick re-triggers the work in the next quiet window (see
/// `QUIET_WINDOW_SECS`): no user chat turn for the window, no top-level run
/// in flight. Background runs never race the user's chat for the model.
///
/// Per mission, opt in by setting `catchup_hours: <n>` in the mission's
/// frontmatter. Omit the field to leave the mission cron-only.
///
/// Cheap + non-blocking: spawns once per call, walks missions, calls
/// `dispatch_mission_prompt` (scheduled, so `run-if` gates it) for each
/// overdue one. Overlap with the regular cron fire is prevented by the
/// generic mission busy-skip in the scheduler tick.
pub(crate) fn maybe_fire_catchup_missions(state: Arc<SchedulerHost>) {
    if !state.quiet_for_background(QUIET_WINDOW_SECS) {
        return;
    }
    tokio::spawn(async move {
        let missions = match state.missions.list_enabled_missions() {
            Ok(m) => m,
            Err(e) => {
                debug!("catchup: list_enabled_missions failed: {e}");
                return;
            }
        };

        let now = Local::now();

        for mission in missions {
            let Some(catchup_hours) = mission.catchup_hours else {
                continue;
            };
            if catchup_hours == 0 {
                // 0 would re-fire every turn — treat as opt-out.
                continue;
            }

            let runs = match state.missions.list_mission_runs(&mission.id) {
                Ok(runs) => runs,
                Err(e) => {
                    debug!(
                        "catchup: list_mission_runs failed for '{}': {e}",
                        mission.id
                    );
                    continue;
                }
            };
            let Ok(schedule) = super::parse_cron(&mission.schedule) else {
                continue;
            };
            let Some(slot) = missed_slot(&schedule, catchup_hours, &runs, now) else {
                continue;
            };

            // Retry cap: a mission whose runs keep dying with the daemon
            // (an interrupted run leaves its slot missed) gets at most
            // CATCHUP_MAX_ATTEMPTS_PER_DAY attempts per local day before we
            // stop trying until tomorrow.
            let attempts_today = catchup_attempts_today(&runs, now);
            if attempts_today >= CATCHUP_MAX_ATTEMPTS_PER_DAY {
                info!(
                    "catchup: mission '{}' already attempted {}x today — capped until tomorrow",
                    mission.id, attempts_today
                );
                continue;
            }

            info!(
                "catchup: mission '{}' missed its {} slot (catch-up window {}h) — triggering",
                mission.id,
                slot.format("%Y-%m-%d %H:%M"),
                catchup_hours
            );
            let (root, project_path) = mission_root(&mission);
            dispatch_mission_prompt(
                state.clone(),
                root,
                &project_path,
                &mission,
                None,
                Trigger::CatchUp,
            )
            .await;
        }
    });
}

/// The catch-up runs started since local midnight — what the retry cap
/// counts. Cron fires and manual runs are not catch-ups.
fn catchup_attempts_today(runs: &[MissionRunEntry], now: chrono::DateTime<Local>) -> usize {
    let day_start_secs = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|n| n.and_local_timezone(Local).earliest())
        .map(|dt| dt.timestamp().max(0) as u64)
        .unwrap_or(0);
    runs.iter()
        .filter(|r| r.catchup && !r.skipped && r.triggered_at >= day_start_secs)
        .count()
}

/// The slot a catch-up fills: the latest scheduled time of `schedule` inside
/// the last `catchup_hours`, from a minute already past (the tick owns the
/// current one), that no run started at or after. Skipped runs and runs a
/// dead daemon left `interrupted` don't fill it. Neither does a run from
/// before the slot — an afternoon's manual run is not the night's. A `run-if`
/// skip does fill it: the check answered for that slot, and asking again
/// every minute would only log the same no.
fn missed_slot(
    schedule: &cron::Schedule,
    catchup_hours: u64,
    runs: &[MissionRunEntry],
    now: chrono::DateTime<Local>,
) -> Option<chrono::DateTime<Local>> {
    let window = chrono::TimeDelta::try_hours(i64::try_from(catchup_hours).ok()?)?;
    let this_minute = now.timestamp() / 60;
    let slot = schedule
        .after(&now.checked_sub_signed(window)?)
        .take_while(|t| t.timestamp() / 60 < this_minute)
        .last()?;
    let slot_secs = u64::try_from(slot.timestamp()).ok()?;
    let filled = runs
        .iter()
        .any(|r| r.fills_slot() && r.triggered_at >= slot_secs);
    (!filled).then_some(slot)
}

/// Dispatch a mission prompt to the mission agent. A scheduled trigger
/// passes the mission's `run-if` first; a manual one never asks it.
async fn dispatch_mission_prompt(
    state: Arc<SchedulerHost>,
    root: std::path::PathBuf,
    project_path: &str,
    mission: &Mission,
    pre_session_id: Option<String>,
    trigger: Trigger,
) {
    // Refresh from disk so in-flight `mission.md` edits land on the next
    // run without needing a daemon restart. Falls back to the cached
    // copy if the file is gone or unparseable — better to run stale than
    // to silently no-op a scheduled mission.
    let refreshed = state.missions.reload_one(&mission.id);
    let mission = refreshed.as_ref().unwrap_or(mission);
    let agent_id = mission.agent_id.as_str();

    // One run per mission at a time, across ALL trigger paths (cron,
    // catch-up, manual). Held for the whole run; released on drop.
    let Some(_in_flight) = InFlightGuard::claim(&mission.id) else {
        info!(
            "Mission '{}': a run is already in flight — skipping this trigger",
            mission.id
        );
        // A pre-created session (a manual trigger that raced another
        // start past the API's in-flight check) would linger as an
        // empty orphan row in the session list — remove it.
        if let Some(sid) = pre_session_id.as_deref() {
            let _ = state.manager.global_sessions.remove_session(sid);
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
        }
        record_skip(&state, mission, SkipKind::Busy);
        return;
    };

    // A mission runs as this Mac's own use: an app's mission only while the
    // account signed in reaches the app — before its run-if, its prepare
    // step or its session.
    if let Some(app) = mission.skill.as_deref() {
        if crate::engine::session_policy::reach_app_under(None, app).is_none() {
            info!(
                "Mission '{}': this account does not reach {app}; held",
                mission.id
            );
            if let Some(sid) = pre_session_id.as_deref() {
                let _ = state.manager.global_sessions.remove_session(sid);
                let _ = state.events_tx.send(ServerEvent::StateUpdated);
            }
            record_skip(&state, mission, SkipKind::OtherAccount);
            return;
        }
    }

    // Memory's upkeep (the `memory` agent's missions) is the home account's:
    // its day records are kept once, so it is held while
    // another account is signed in at this Mac (`memory_host::is_home_use`).
    if agent_id == crate::agent_ids::MEMORY_AGENT_ID && !crate::memory_host::is_home_use() {
        info!(
            "Mission '{}': memory upkeep runs for this Mac's home account only; held",
            mission.id
        );
        if let Some(sid) = pre_session_id.as_deref() {
            let _ = state.manager.global_sessions.remove_session(sid);
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
        }
        record_skip(&state, mission, SkipKind::OtherAccount);
        return;
    }

    // A fresh install catches up last night's slot before its first sign-in:
    // with no model to call, a scheduled run is held, not started to fail in
    // a session the person then opens. A run the person starts still runs,
    // so the page says what is missing.
    if !matches!(trigger, Trigger::Manual { .. })
        && !state.manager.models.read().await.any_credentialed()
    {
        info!(
            "Mission '{}': no model has a sign-in or a key; held",
            mission.id
        );
        record_skip(&state, mission, SkipKind::NoModel);
        return;
    }

    // The precondition, before any session or model call.
    if !passes_run_if(&state, mission, &root, &trigger).await {
        return;
    }
    let catchup = matches!(trigger, Trigger::CatchUp);
    let (day, attended) = match trigger {
        Trigger::Scheduled | Trigger::CatchUp => (None, false),
        Trigger::Manual { day, attended } => (day, attended),
    };

    // Mission-level run id. Keys MissionRunEntry.run_id and the
    // MissionTriggered event.
    let mission_run_id = new_run_id();

    // Use pre-created session or create a new one
    let has_pre_session = pre_session_id.is_some();
    let session_id =
        pre_session_id.or_else(|| create_mission_session(state.manager.global_sessions, mission));

    // Record the run as `running` up front, finalized at the end of this
    // function — a hang, crash, or daemon restart must leave a visible
    // row (healed to `interrupted` on the next start), never an
    // invisible zombie (2026-07-10 dream hang left no record at all).
    record_running(
        &state,
        mission,
        &mission_run_id,
        session_id.as_deref(),
        (attended, catchup),
    );

    // The mission's own step, run by the engine before any model call (the
    // memory scan's walk of the session logs). A failure ends the run here.
    match super::prepare::run(mission, day.as_deref(), &root).await {
        Ok(super::prepare::Prepared::Ready) => {}
        Ok(super::prepare::Prepared::NothingToDo(reason)) => {
            let end = RunEnd::nothing_to_prepare(&reason);
            end_mission_run(&state, mission, &mission_run_id, session_id, end);
            return;
        }
        Err(end) => {
            note_unprepared(&state, mission, session_id.as_deref(), &end);
            end_mission_run(&state, mission, &mission_run_id, session_id, *end);
            return;
        }
    }

    // Memory-agent runs end in the condense stage, whose replace_ids
    // merges retire long-term rows with no undo — snapshot the store
    // first (one export per day, 7 kept, best-effort).
    if mission.agent_id == "memory" {
        crate::engine::tools::memory_http::backup_store_best_effort().await;
    }

    let sid = session_id.as_deref().unwrap_or("default");
    let agent = match state
        .manager
        .get_or_create_session_agent(sid, &root, agent_id)
        .await
    {
        Ok(a) => a,
        Err(e) => {
            warn!("Mission scheduler: failed to get mission agent: {}", e);
            let end = RunEnd::not_made(&e);
            end_mission_run(&state, mission, &mission_run_id, session_id.clone(), end);
            return;
        }
    };

    let _turn = state.manager.session_turn(sid).lock_owned().await;
    let mut engine = agent.lock().await;

    let manager = state.manager.clone();
    let events_tx = state.events_tx.clone();

    // Emit session_created so the unified session list updates in real-time
    if !has_pre_session {
        if let Some(ref sid) = session_id {
            let made = manager.global_sessions.get_session_meta(sid).ok().flatten();
            let (project, project_name) = made
                .map(|m| (m.project, m.project_name))
                .unwrap_or_default();
            let _ = events_tx.send(ServerEvent::SessionCreated {
                session_id: sid.clone(),
                title: mission_session_title(mission),
                creator: "mission".into(),
                project,
                project_name,
                skill: None,
                mission_id: Some(mission.id.clone()),
            });
        }
    }
    // Begin a run record
    let run_id = match manager
        .begin_agent_run(
            &root,
            session_id.as_deref(),
            agent_id,
            None,
            Some(format!("mission:{}", mission.id)),
        )
        .await
    {
        Ok(id) => id,
        Err(e) => {
            warn!("Mission scheduler: failed to begin run: {}", e);
            let end = RunEnd::failed(e.to_string());
            end_mission_run(&state, mission, &mission_run_id, session_id.clone(), end);
            return;
        }
    };
    let _life = manager.run_life(&run_id);

    // The mission body is injected into the system prompt via active_mission
    // (below). The kickoff list seeds the user side of the conversation:
    // item 0 becomes the first user turn that drives the agent loop; the
    // remainder fire one-per-assistant-final-reply via the engine's
    // kickoff_queue (see AgentEngine.try_drain_kickoff).
    let kickoff_items = mission_kickoff_messages(mission, day.as_deref(), attended);
    let (first_message, queued) = kickoff_items
        .split_first()
        .map(|(first, rest)| (first.clone(), rest.to_vec()))
        .expect("mission_kickoff_messages always returns at least one item");

    // Persist the first kickoff item as a user message in the session.
    // Skip if the trigger API already persisted it (pre-created session).
    if !has_pre_session {
        let global_store = state.manager.global_sessions;
        if let Some(sid) = session_id.as_deref() {
            let _ = global_store.add_chat_message(
                sid,
                &crate::state_fs::sessions::ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: agent_id.to_string(),
                    from_id: "user".to_string(),
                    to_id: agent_id.to_string(),
                    content: first_message.clone(),
                    timestamp: crate::util::now_ts_secs(),
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                },
            );
        }
    }

    // Emit MissionTriggered — session_id is carried directly on the event.
    let _ = state.events_tx.send(ServerEvent::MissionTriggered {
        mission_id: mission.id.clone(),
        agent_id: agent_id.to_string(),
        project_root: project_path.to_string(),
        session_id: session_id.clone(),
    });

    state
        .send_agent_status(
            agent_id.to_string(),
            AgentStatusKind::Working,
            Some("Processing mission".to_string()),
            None,
            session_id.clone(),
        )
        .await;

    // The run is a turn of its own: its kickoff is set for it and taken
    // back when it ends, so none of it reaches a later turn in the session.
    // Its run is the engine's before the model is chosen: a replaced
    // model's notice is stamped with it.
    engine.set_parent_agent(None);
    engine.set_run_id(Some(run_id.clone()));
    // The mission's configured model (frontmatter `model:`), by the one
    // rule (`model_choice::resolve`): a retired id runs on its successor;
    // one this machine lacks falls back to the agent's default — or, in a
    // session that may not switch models, is kept so the run fails on it,
    // named. Its session is made for it, withholding nothing
    // (`a_mission_session_withholds_no_tool`), and is not bound on the tools.
    engine
        .open_session_turn(crate::engine::turn_place::entrance::SessionTurn {
            manager: &manager,
            session: session_id.as_deref(),
            settings: crate::engine::turn_place::TurnSettings {
                kickoff: crate::engine::turn_place::Kickoff {
                    queue: queued,
                    stop: mission.kickoff_stop.clone(),
                    fresh: mission.kickoff_fresh,
                    then: mission.kickoff_then.clone(),
                },
                ..Default::default()
            },
            session_on_tools: crate::engine::turn_place::entrance::SessionOnTools::NotBound,
            live_state: crate::engine::turn_place::entrance::LiveState::Read,
            model: crate::engine::turn_place::entrance::ModelStep::Chosen {
                asked: mission.model.as_deref(),
                asked_by: None,
                may_switch: crate::engine::turn_place::entrance::MaySwitch::SessionAllows,
                place: format!("mission '{}'", mission.id),
            },
            seat: crate::engine::turn_place::entrance::Seat::AMissionHasNone,
        })
        .await;

    // The mission body becomes the system prompt's runbook (not a user
    // turn), `allowed-tools` the tool scope, and a skill mission borrows
    // its own skill's tools.
    let owning_skill =
        super::enter::enter_mission(&mut engine, mission, &state.missions, &state.skills).await;
    info!(
        "mission '{}' entered (skill: {:?}, tool scope: {:?})",
        mission.id,
        mission.skill,
        engine.cfg.session_toolset.allowlist().map(|s| s.len())
    );
    // Apply session policy and path-mode grants.
    //
    // - Policy ("autonomy") decides what happens when the agent tries
    //   something outside its grants:
    //     strict  → silently deny (safe default for unattended runs)
    //     trusted → silently allow (legacy locked-mission behavior)
    //     interactive → prompt (rare for missions — nothing to click)
    // - Path-mode grants come from (a) the mission's permission.paths, and
    //   (b) for a skill mission, its skill's declared permission.paths.
    {
        // Missions never prompt — they pause/fail on permission-needed
        // (entering the mission made it unattended).

        // Per-path grants from the mission's permission block. No implicit
        // cwd grant — mission authors list cwd in `permission.paths` if they
        // want it granted (matches the skill permission semantics).
        //
        // A skill mission runs with its skill's declared grants — the ones
        // its tools were written against. Longest-path-match lets them
        // narrow a broader mission grant.
        engine.stamp_grants(&crate::engine::session_spec::PresetGrants::of_mission(
            mission.permission.as_ref(),
            owning_skill.as_ref().and_then(|s| s.permission.as_ref()),
        ));

        // Persist so the UI shows the correct mode if user opens the mission session.
        if let Some(ref sid) = session_id {
            let sdir = crate::paths::global_sessions_dir().join(sid);
            engine.session_permissions.save(&sdir);
        }
    }

    // Attended runs have a present user — AskUser joins the mission's
    // tool scope so review questions can be asked. The agent's own spec
    // must also list AskUser (tool scopes intersect); unattended runs
    // keep it out of scope regardless of the agent spec. The AskUser
    // bridge must also be wired by hand: chat sessions get it from
    // wire_engine_bridges, but mission engines never pass through the
    // chat runtime — without it the tool returns "not available"
    // immediately instead of blocking on the user's answer.
    if attended {
        engine.respec(|spec| spec.tools.permit_in_mission("AskUser"));
        engine.tools.set_ask_user_bridge(std::sync::Arc::new(
            crate::engine::tools::AskUserBridge {
                events_tx: state.events_tx.clone(),
                pending: state.pending_ask_user.clone(),
                session_id: session_id.clone(),
            },
        ));
        info!(
            "Mission '{}': attended run — AskUser in scope, bridge wired (session {:?})",
            mission.id, session_id
        );
    }

    // Wire up thinking channel so tokens are emitted as SSE events,
    // allowing the UI to stream mission output in real time.
    let (thinking_tx, mut thinking_rx) =
        tokio::sync::mpsc::unbounded_channel::<crate::engine::StreamedToken>();
    engine.begin_run(
        crate::engine::turn_place::RunSetup::task(first_message.clone())
            .thinking(Some(thinking_tx)),
    );

    let events_tx_stream = events_tx.clone();
    let agent_id_stream = agent_id.to_string();
    let session_id_stream = session_id.clone();
    tokio::spawn(async move {
        while let Some(token) = thinking_rx.recv().await {
            let event = token.into_event(&agent_id_stream, session_id_stream.clone());
            let done = matches!(
                &event,
                ServerEvent::Token {
                    done: true,
                    thinking: false,
                    ..
                }
            );
            let _ = events_tx_stream.send(event);
            // Emit StateUpdated on content done so the UI reloads persisted messages
            if done {
                let _ = events_tx_stream.send(ServerEvent::StateUpdated);
            }
        }
    });

    if mission.id == "dream" {
        engine.watch_dream(crate::engine::dream_progress::DreamProgress::start(day.clone()).await);
    }
    let result = engine.run_agent_loop(session_id.as_deref()).await;
    engine.set_run_id(None);
    let (usage, faults) = engine.take_spend();
    engine.end_turn();
    let mut error = None;
    let mut cannot_run = None;

    let pending_dream = if mission.id == "dream" {
        crate::engine::dream_progress::pending(day.as_deref())
            .await
            .map(|day| day.map(|d| d.line()))
            .unwrap_or_else(|_| Some("Could not verify whether the dream finished.".into()))
    } else {
        None
    };

    let status = match result {
        Ok(outcome) => {
            // The run record decides how the run ended: a Stop that landed
            // as the loop finished is recorded as stopped, and the mission
            // history says the same.
            use crate::engine::agent::AgentRunStatus;
            let desired = if pending_dream.is_some() {
                AgentRunStatus::Failed
            } else {
                AgentRunStatus::Completed
            };
            let ended = manager
                .finish_agent_run(&run_id, desired, pending_dream.clone())
                .await
                .unwrap_or(desired);
            if ended == AgentRunStatus::Cancelled {
                "cancelled"
            } else if let Some(line) = &pending_dream {
                error = Some(line.clone());
                "failed"
            } else {
                let _ = events_tx.send(ServerEvent::Outcome {
                    agent_id: agent_id.to_string(),
                    outcome,
                    session_id: session_id.clone(),
                    run_id: Some(run_id.clone()),
                });
                "completed"
            }
        }
        Err(err) => {
            let msg = err.to_string();
            let cancelled = msg.to_lowercase().contains("cancel");
            let run_status = if cancelled {
                crate::engine::agent::AgentRunStatus::Cancelled
            } else {
                warn!(
                    "Mission '{}' agent loop failed (run_id={}, session={}): {}",
                    mission.id,
                    mission_run_id,
                    session_id.as_deref().unwrap_or("-"),
                    msg
                );
                crate::engine::agent::AgentRunStatus::Failed
            };
            // Surface the engine error inside the session transcript so the
            // user sees *why* the mission failed — not just a red toast. The
            // "Error:" prefix triggers the UI's isError rendering path
            // (chatStore.ts detects it on both live and persisted messages).
            if !cancelled {
                if let Some(ref sid) = session_id {
                    let _ = state.manager.global_sessions.add_chat_message(
                        sid,
                        &crate::state_fs::sessions::ChatMsg {
                            run_id: None,
                            via: None,
                            via_note: None,
                            agent_id: agent_id.to_string(),
                            from_id: agent_id.to_string(),
                            to_id: "user".to_string(),
                            content: format!("Error: {}", msg),
                            timestamp: crate::util::now_ts_secs(),
                            is_observation: false,
                            client_id: None,
                            failed: false,
                            images: Vec::new(),
                            place: None,
                            heard: false,
                            side: None,
                            offers: Vec::new(),
                        },
                    );
                    // Ping the UI so it reloads persisted messages immediately
                    // instead of waiting for the next 5s poll.
                    let _ = state.events_tx.send(ServerEvent::StateUpdated);
                }
            }
            cannot_run = manager.run_store.cannot_run(&run_id);
            let _ = manager
                .finish_agent_run(&run_id, run_status, Some(msg.clone()))
                .await;
            if cancelled {
                "cancelled"
            } else {
                error = Some(msg);
                "failed"
            }
        }
    };

    // Engine-composed run report — mechanical truth from the run's
    // memory tool results, appended after the model's final reply so
    // the session always ends with what actually happened (the model's
    // own status lines are best-effort and have been observed wrong).
    if status == "completed" || pending_dream.is_some() {
        append_run_report(
            &state,
            agent_id,
            session_id.as_deref(),
            pending_dream.as_deref(),
        )
        .await;
    }

    state
        .send_agent_status(
            agent_id.to_string(),
            AgentStatusKind::Idle,
            Some("Idle".to_string()),
            None,
            session_id.clone(),
        )
        .await;

    manager.update_agent_activity(project_path, agent_id).await;

    let usage = (!usage.is_empty()).then_some(usage);
    let end = RunEnd {
        status,
        usage,
        faults,
        error,
        cannot_run,
        skip: None,
    };
    end_mission_run(&state, mission, &mission_run_id, session_id, end);
}

/// Append the engine-composed run report (see `super::report`) to the
/// run's session as an agent message, then ping the UI to reload.
async fn append_run_report(
    state: &Arc<SchedulerHost>,
    agent_id: &str,
    session_id: Option<&str>,
    pending_dream: Option<&str>,
) {
    let Some(sid) = session_id else { return };
    let Ok(messages) = state.manager.global_sessions.get_chat_history(sid) else {
        return;
    };
    let mut report = match (
        super::report::compose_memory_report(&messages),
        pending_dream,
    ) {
        (Some(report), _) => report,
        (None, Some(_)) => "Mission report:".into(),
        (None, None) => return,
    };
    if let Some(line) = pending_dream {
        report.push_str("\n- ");
        report.push_str(line);
    }

    // Close with where the store stands — one `stats` call to the
    // daemon; skipped silently if it's unreachable.
    if let Ok(stats) = crate::engine::tools::memory_http::call_memory(
        ling_mem::Who::Owner,
        "mission report",
        serde_json::json!({ "verb": "stats" }),
    )
    .await
    {
        if let Some(line) = super::report::store_state_line(&stats) {
            report.push_str("\n- ");
            report.push_str(&line);
        }
        if let Some(line) = super::report::review_line(&stats) {
            report.push_str("\n- ");
            report.push_str(&line);
        }
    }
    let _ = state.manager.global_sessions.add_chat_message(
        sid,
        &crate::state_fs::sessions::ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: agent_id.to_string(),
            from_id: agent_id.to_string(),
            to_id: "user".to_string(),
            content: report,
            timestamp: crate::util::now_ts_secs(),
            is_observation: false,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
        },
    );
    let _ = state.events_tx.send(ServerEvent::StateUpdated);
}

/// End a run: flip its up-front `running` entry to its terminal status,
/// with what the run spent and what went wrong in it (the entry keeps its
/// original `triggered_at`, the actual start time), leave one activity line
/// when something went wrong, and tell the UI and the heralds it finished.
/// Every path out of a run that was recorded as `running` ends here — and a
/// skipped end (`RunEnd::skip`) is where its pre-made session goes: a run
/// that did nothing leaves no empty session in the list.
fn end_mission_run(
    state: &Arc<SchedulerHost>,
    mission: &Mission,
    run_id: &str,
    session_id: Option<String>,
    end: RunEnd,
) {
    let skipped = end.skip.is_some();
    if skipped {
        if let Some(sid) = session_id.as_deref() {
            let _ = state.manager.global_sessions.remove_session(sid);
        }
        let _ = state.events_tx.send(ServerEvent::StateUpdated);
    }
    let status = end.status;
    let (failure_count, hit_limit) = (end.faults.count, end.faults.hit_limit);
    let mut finished = None;
    let written = state.missions.update_mission_run(&mission.id, run_id, |e| {
        end.apply(e);
        finished = Some(e.clone());
    });
    if let Err(e) = written {
        warn!(
            "Mission '{}': failed to finalize run {} as {}: {}",
            mission.id, run_id, status, e
        );
    }
    if let Some(entry) = finished {
        super::outcome::record_fault(mission, &entry);
    }
    // A skip is no completion: like a run-if skip, it raises no toast.
    if skipped {
        return;
    }
    let _ = state.events_tx.send(ServerEvent::Notification(
        NotificationPayload::MissionCompleted {
            mission_id: mission.id.clone(),
            mission_name: mission.name.clone().unwrap_or_else(|| mission.id.clone()),
            status: status.to_string(),
            failure_count,
            hit_limit,
            run_id: run_id.to_string(),
            session_id,
        },
    ));
}

/// Tell the run's session why it never started: the step that failed and
/// the tail of its error, the same words its record keeps.
fn note_unprepared(
    state: &Arc<SchedulerHost>,
    mission: &Mission,
    session_id: Option<&str>,
    end: &RunEnd,
) {
    let Some(sid) = session_id else { return };
    let why = end.faults.failures.first().map(|f| {
        let tail = f
            .tail
            .as_deref()
            .map(|t| format!(": {t}"))
            .unwrap_or_default();
        format!("{}{tail}", f.phrase())
    });
    let content = format!(
        "This run did not start — `ling {}`: {}.",
        mission.prepare.join(" "),
        why.unwrap_or_else(|| "it failed".to_string())
    );
    let _ = state.manager.global_sessions.add_chat_message(
        sid,
        &crate::state_fs::sessions::ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: mission.agent_id.clone(),
            from_id: mission.agent_id.clone(),
            to_id: "user".to_string(),
            content,
            timestamp: crate::util::now_ts_secs(),
            is_observation: false,
            client_id: None,
            failed: true,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
        },
    );
    let _ = state.events_tx.send(ServerEvent::StateUpdated);
}

/// A mission-level run id: `mission-run-<ts>-<uuid8>`.
pub(super) fn new_run_id() -> String {
    format!(
        "mission-run-{}-{}",
        crate::util::now_ts_secs(),
        &uuid::Uuid::new_v4().to_string()[..8]
    )
}

/// The `run-if` gate, with the owning skill looked up only when there is a
/// check to run.
async fn passes_run_if(
    state: &Arc<SchedulerHost>,
    mission: &Mission,
    root: &std::path::Path,
    trigger: &Trigger,
) -> bool {
    use crate::engine::skill::SkillRegistry;
    let needs_skill = trigger.is_scheduled() && mission.run_if.is_some();
    let skill = match mission.skill.as_deref() {
        Some(name) if needs_skill => state.skills.get_skill(name).await,
        _ => None,
    };
    run_if::admit(
        &state.missions,
        mission,
        root,
        skill.as_ref(),
        trigger,
        run_if::TIMEOUT_MS,
    )
    .await
}

fn record_running(
    state: &Arc<SchedulerHost>,
    mission: &Mission,
    run_id: &str,
    session_id: Option<&str>,
    (attended, catchup): (bool, bool),
) {
    let entry = MissionRunEntry {
        run_id: run_id.to_string(),
        session_id: session_id.map(|s| s.to_string()),
        triggered_at: crate::util::now_ts_secs(),
        status: "running".into(),
        attended,
        catchup,
        ..Default::default()
    };
    let _ = state.missions.append_mission_run(&mission.id, &entry);
}

/// A trigger that did not start a run, and why (`SkipKind`): a run already
/// in flight, an account that does not reach the mission, no model to call.
fn record_skip(state: &Arc<SchedulerHost>, mission: &Mission, skip: SkipKind) {
    let entry = MissionRunEntry {
        run_id: new_run_id(),
        triggered_at: crate::util::now_ts_secs(),
        status: "skipped".into(),
        skipped: true,
        skip: Some(skip),
        ..Default::default()
    };
    let _ = state.missions.append_mission_run(&mission.id, &entry);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(d: u32, h: u32, m: u32) -> chrono::DateTime<Local> {
        Local.with_ymd_and_hms(2026, 9, d, h, m, 0).unwrap()
    }

    fn run(started: chrono::DateTime<Local>, status: &str, skipped: bool) -> MissionRunEntry {
        MissionRunEntry {
            run_id: format!("run-{}", started.timestamp()),
            session_id: None,
            triggered_at: started.timestamp() as u64,
            status: status.into(),
            skipped,
            skip: skipped.then_some(SkipKind::Busy),
            ..Default::default()
        }
    }

    fn parsed(front: &str) -> Mission {
        let md = format!("---\nschedule: \"0 9 * * *\"\nenabled: true\n{front}---\nBody\n");
        super::super::parser::parse_mission_md("m", &md).unwrap()
    }

    /// A mission run's session works in the mission's `cwd:`; one that
    /// declares none works where a plain chat does — never nowhere.
    /// The cap counts catch-up runs only: a day's manual runs and cron fires
    /// leave a missed slot its catch-up.
    #[test]
    fn the_catchup_cap_counts_catchups_only() {
        let now = at(17, 20, 0);
        let mut runs: Vec<MissionRunEntry> = (0..3)
            .map(|h| run(at(17, 8 + h, 0), "completed", false))
            .collect();
        assert_eq!(
            catchup_attempts_today(&runs, now),
            0,
            "manual and cron runs are not catch-ups"
        );
        let mut catchup = run(at(17, 12, 0), "interrupted", false);
        catchup.catchup = true;
        runs.push(catchup);
        let mut yesterday = run(at(16, 12, 0), "interrupted", false);
        yesterday.catchup = true;
        runs.push(yesterday);
        assert_eq!(catchup_attempts_today(&runs, now), 1);
    }

    /// A mission that names its model gets no fallback; one that names none
    /// keeps the global default (`None`).
    #[test]
    fn a_mission_that_names_its_model_never_falls_back() {
        assert_eq!(
            model_fallback_for(&parsed("model: gpt-6.1-terra\n")),
            Some(false)
        );
        assert_eq!(model_fallback_for(&parsed("")), None);
    }

    #[test]
    fn a_prepare_skip_fills_its_slot() {
        let mut end = MissionRunEntry {
            status: "running".into(),
            session_id: Some("sess-1-m".into()),
            ..Default::default()
        };
        RunEnd::nothing_to_prepare("nothing to prepare").apply(&mut end);
        assert!(end.skipped && end.session_id.is_none());
        assert_eq!(end.skip, Some(SkipKind::Prepare));
        assert!(end.fills_slot());
    }

    #[test]
    fn a_mission_session_always_has_a_folder() {
        let with = mission_session_meta(&parsed("cwd: /tmp/proj\n"), "sess-1-m");
        assert_eq!(with.cwd, "/tmp/proj");
        let without = mission_session_meta(&parsed(""), "sess-1-m");
        assert_eq!(
            without.cwd,
            crate::state_fs::sessions::fallback_cwd(None),
            "a mission with no cwd: has no folder"
        );
        assert!(!without.cwd.is_empty());
    }

    /// R4 pin (c): a mission never runs in a session whose record withholds a
    /// tool — its session is made here (`create_mission_session`, the one
    /// maker, used by the scheduler and the trigger API), with none withheld,
    /// and nothing writes `withheld_tools` of a kept session afterwards. So a
    /// mission's skipping `withhold_session_tools` withholds nothing it
    /// would have.
    #[test]
    fn a_mission_session_withholds_no_tool() {
        let meta = mission_session_meta(&parsed(""), "sess-1-m");
        assert!(meta.withheld_tools.is_empty());
    }

    fn nightly() -> cron::Schedule {
        super::super::parse_cron("0 1 * * *").unwrap()
    }

    #[test]
    fn an_afternoon_run_does_not_fill_the_night_slot() {
        // The Watch, 2026-09-17: checked by hand at 16:12, Mac off at 01:00,
        // back at 09:07 — the 01:00 slot is missed, whatever ran before it.
        let runs = [run(at(16, 16, 12), "completed", false)];
        let slot = missed_slot(&nightly(), 20, &runs, at(17, 9, 12));
        assert_eq!(slot, Some(at(17, 1, 0)));
    }

    #[test]
    fn a_run_at_or_after_the_slot_fills_it() {
        let runs = [run(at(17, 1, 0), "completed", false)];
        assert_eq!(missed_slot(&nightly(), 20, &runs, at(17, 9, 12)), None);
        let failed = [run(at(17, 9, 20), "failed", false)];
        assert_eq!(missed_slot(&nightly(), 20, &failed, at(17, 9, 30)), None);
    }

    #[test]
    fn skipped_and_interrupted_runs_leave_the_slot_missed() {
        let runs = [
            run(at(17, 1, 0), "skipped", true),
            run(at(17, 1, 1), "interrupted", false),
        ];
        let slot = missed_slot(&nightly(), 20, &runs, at(17, 9, 12));
        assert_eq!(slot, Some(at(17, 1, 0)));
    }

    #[test]
    fn a_run_if_skip_fills_the_slot_and_a_busy_skip_does_not() {
        let busy = [run(at(17, 1, 0), "skipped", true)];
        assert_eq!(
            missed_slot(&nightly(), 20, &busy, at(17, 9, 12)),
            Some(at(17, 1, 0))
        );
        let mut said_no = run(at(17, 9, 5), "skipped", true);
        said_no.skip = Some(SkipKind::RunIf);
        said_no.reason = Some("no holdings".into());
        assert_eq!(missed_slot(&nightly(), 20, &[said_no], at(17, 9, 12)), None);
    }

    #[test]
    fn an_old_skipped_row_without_a_kind_still_leaves_the_slot_missed() {
        let line = r#"{"run_id":"r","triggered_at":1789693200,"status":"skipped","skipped":true}"#;
        let old: MissionRunEntry = serde_json::from_str(line).unwrap();
        assert_eq!(old.skip, None);
        assert!(!old.fills_slot());
    }

    #[test]
    fn a_never_run_mission_catches_up_its_slot() {
        assert_eq!(
            missed_slot(&nightly(), 20, &[], at(17, 9, 12)),
            Some(at(17, 1, 0))
        );
    }

    #[test]
    fn a_slot_older_than_the_window_is_let_go() {
        // 00:30: the last slot is yesterday's 01:00, 23.5 h back.
        assert_eq!(missed_slot(&nightly(), 20, &[], at(17, 0, 30)), None);
    }

    #[test]
    fn the_current_minute_belongs_to_the_cron_tick() {
        let now = at(17, 1, 0) + chrono::TimeDelta::seconds(30);
        assert_eq!(missed_slot(&nightly(), 20, &[], now), None);
        assert_eq!(
            missed_slot(&nightly(), 20, &[], at(17, 1, 1)),
            Some(at(17, 1, 0))
        );
    }

    #[test]
    fn weekday_slots_skip_the_weekend() {
        // Reports: 9:00 and 18:00 on weekdays, 12 h to catch up. Saturday
        // 10:00 — the last slot is Friday 18:00, 16 h back.
        let schedule = super::super::parse_cron("0 9,18 * * 1-5").unwrap();
        assert_eq!(missed_slot(&schedule, 12, &[], at(19, 10, 0)), None);
        assert_eq!(
            missed_slot(&schedule, 12, &[], at(18, 23, 0)),
            Some(at(18, 18, 0))
        );
    }
}
