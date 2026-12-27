//! A native session's background tasks (doc/background-tasks-spec.md): shells
//! started with `Bash run_in_background` and subagents with `Task
//! run_in_background`, and work an app's tool started (`app_work`). They run
//! beside the chat. Every change goes out as
//! `AgentEvent::BackgroundTask`; the server lists it and, when a task ends,
//! gives the agent that started it a turn saying so.
use crate::account::data::DataAccount;
use crate::engine::agent::{AgentEvent, AgentManager};
use crate::engine::app_work::{still_going, Asked, WorkEnd, APP_WORK};
use crate::engine::events::BackgroundTask;
use crate::util::kill_group;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// Lines of a shell's output the ending turn quotes.
const NOTICE_TAIL: usize = 20;
/// How often a running shell's latest output line is refreshed in the list.
const ACTIVITY_EVERY: Duration = Duration::from_secs(2);

struct Entry {
    session: String,
    owner: Option<String>,
    child_owner: bool,
    task: BackgroundTask,
    result: Option<String>,
    /// A running shell's stop.
    stop: Option<oneshot::Sender<()>>,
    /// Its session is ending (Clear, delete): its end is told to no one.
    silent: bool,
    /// Once ended: the agent to tell and what, until the server takes it.
    end_notice: Option<(String, String)>,
    /// App work: whose data it is of.
    account: Option<DataAccount>,
}

/// App work whose end can still be reported, under its handle.
struct Work {
    asked: Asked,
    /// The id of its task, once the call that started it has ended.
    listed: Option<String>,
    /// An end reported before that.
    early: Option<WorkEnd>,
}

#[derive(Default)]
pub struct Background {
    entries: Mutex<HashMap<String, Entry>>,
    /// By handle. A handle is in here from the call until its end is
    /// reported, its session ends or nothing is heard: once, then never.
    works: Mutex<HashMap<String, Work>>,
    /// Woken when a task ends, a run's notice is queued or a run is
    /// cancelled: a delegated run waiting on its own work wakes here.
    pub(crate) changed: tokio::sync::Notify,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Background {
    /// A task of this session (never another session's).
    pub fn get(&self, session: &str, id: &str) -> Option<BackgroundTask> {
        locked(&self.entries)
            .get(id)
            .filter(|e| e.session == session)
            .map(|e| e.task.clone())
    }

    /// Every task of this session, whoever started it.
    pub fn list_session(&self, session: &str) -> Vec<BackgroundTask> {
        locked(&self.entries)
            .values()
            .filter(|e| e.session == session)
            .map(|e| e.task.clone())
            .collect()
    }

    /// The titles of the app work `asked`'s agent still waits for, but `but`.
    fn works_going(&self, asked: &Asked, but: &str) -> Vec<String> {
        self.list_owned(&asked.session, asked.owner.as_deref())
            .into_iter()
            .filter(|t| t.kind == APP_WORK && t.is_running() && t.id != but)
            .map(|t| t.title)
            .collect()
    }

    /// Agent tools see only work they started, even within the same session.
    pub fn list_owned(&self, session: &str, owner: Option<&str>) -> Vec<BackgroundTask> {
        let mut tasks: Vec<_> = locked(&self.entries)
            .values()
            .filter(|e| e.session == session && e.owner.as_deref() == owner)
            .map(|e| e.task.clone())
            .collect();
        tasks.sort_by(|a, b| a.id.cmp(&b.id));
        tasks
    }

    pub fn get_owned(
        &self,
        session: &str,
        owner: Option<&str>,
        id: &str,
    ) -> Option<(BackgroundTask, Option<String>)> {
        locked(&self.entries)
            .get(id)
            .filter(|e| e.session == session && e.owner.as_deref() == owner)
            .map(|e| (e.task.clone(), e.result.clone()))
    }

    pub fn stop_owned(&self, session: &str, owner: Option<&str>, id: &str) -> Result<()> {
        let mut entries = locked(&self.entries);
        let entry = entries
            .get_mut(id)
            .filter(|e| e.session == session && e.owner.as_deref() == owner)
            .context("No such task in your scope")?;
        stop_entry(entry, id)
    }

    pub fn stop(&self, session: &str, id: &str) -> Result<()> {
        let mut entries = locked(&self.entries);
        let entry = entries
            .get_mut(id)
            .filter(|e| e.session == session)
            .context("No such background task in this session")?;
        stop_entry(entry, id)
    }

    /// Stop every running task of `session`, silently: their ends are told
    /// to no agent. Returns the stopped tasks' ids.
    fn stop_session(&self, session: &str) -> Vec<String> {
        let mut entries = locked(&self.entries);
        let mut ids = Vec::new();
        for entry in entries
            .values_mut()
            .filter(|e| e.session == session && e.task.is_running())
        {
            entry.silent = true;
            ids.push(entry.task.id.clone());
            if let Some(stop) = entry.stop.take() {
                let _ = stop.send(());
            }
        }
        ids
    }

    /// This engine still follows the task: its tracker has not ended it.
    /// A run's row says how the run went, not whether its end is told yet —
    /// that comes after, from the tracker.
    pub fn tracks_running(&self, id: &str) -> bool {
        locked(&self.entries).get(id).is_some_and(|e| e.task.is_running())
    }

    /// A delegated run still has work of its own running (its background
    /// shells and subagents), so it does not end yet.
    pub(crate) fn owns_running(&self, run: &str) -> bool {
        locked(&self.entries)
            .values()
            .any(|e| e.child_owner && e.owner.as_deref() == Some(run) && e.task.is_running())
    }

    /// Stop every task a delegated run still runs. Returns their ids.
    fn stop_owner(&self, run: &str) -> Vec<String> {
        let mut entries = locked(&self.entries);
        let mut ids = Vec::new();
        for entry in entries.values_mut().filter(|e| {
            e.child_owner && e.owner.as_deref() == Some(run) && e.task.is_running()
        }) {
            ids.push(entry.task.id.clone());
            if let Some(stop) = entry.stop.take() {
                let _ = stop.send(());
            }
        }
        ids
    }

    fn running(&self, ids: &[String]) -> bool {
        let entries = locked(&self.entries);
        ids.iter()
            .any(|id| entries.get(id).is_some_and(|e| e.task.is_running()))
    }

    /// Route child-owned notices only to that live run, never to a session turn.
    /// The entries lock is let go before the run's mailbox is taken: a run
    /// deciding whether to end reads its tasks first, then its mailbox.
    fn notice(&self, manager: &AgentManager, id: &str, notice: String) -> Option<String> {
        let owner = {
            let entries = locked(&self.entries);
            let entry = entries.get(id)?;
            if entry.silent {
                return None;
            }
            if !entry.child_owner {
                return Some(notice);
            }
            entry.owner.clone()
        };
        if let Some(owner) = owner {
            manager.queue_run_notice(&owner, notice);
        }
        None
    }

    fn put(
        &self,
        session: &str,
        owner: Option<&str>,
        child_owner: bool,
        task: BackgroundTask,
        stop: Option<oneshot::Sender<()>>,
    ) {
        locked(&self.entries).insert(
            task.id.clone(),
            Entry {
                session: session.into(),
                owner: owner.map(str::to_owned),
                child_owner,
                task,
                result: None,
                stop,
                silent: false,
                end_notice: None,
                account: None,
            },
        );
    }

    /// A new handle for work `asked` is starting: not to be guessed, and in
    /// no list or log.
    pub(crate) fn give_handle(&self, asked: Asked) -> String {
        let handle = uuid::Uuid::new_v4().simple().to_string();
        locked(&self.works).insert(handle.clone(), Work { asked, listed: None, early: None });
        handle
    }

    /// The call left nothing going on: its handle reports nothing.
    pub(crate) fn take_back(&self, handle: &str) {
        locked(&self.works).remove(handle);
    }

    /// Whose data an app's work is of; `None` for any other task.
    pub fn work_account(&self, session: &str, id: &str) -> Option<DataAccount> {
        locked(&self.entries).get(id).filter(|e| e.session == session)?.account.clone()
    }

    /// Follow no more the app work `whose` picks: its worker cannot be
    /// stopped from here, so its end is told to no one. The ended tasks, with
    /// the session and agent of each.
    fn drop_works(&self, whose: impl Fn(&Asked) -> bool) -> Vec<(Asked, BackgroundTask)> {
        let mut dropped = Vec::new();
        locked(&self.works).retain(|_, work| {
            let goes = whose(&work.asked);
            if goes {
                dropped.push((work.asked.clone(), work.listed.clone()));
            }
            !goes
        });
        dropped
            .into_iter()
            .filter_map(|(asked, id)| {
                let task = self.finish(&id?, None, |t| {
                    t.end("interrupted");
                    t.summary = Some("no longer followed".into());
                })?;
                Some((asked, task))
            })
            .collect()
    }

    /// End task `id` by `f`, keeping `told` — the agent to tell and what —
    /// for the server to take, once ([`Self::take_end_notice`]).
    fn finish(
        &self,
        id: &str,
        told: Option<(String, String)>,
        f: impl FnOnce(&mut BackgroundTask),
    ) -> Option<BackgroundTask> {
        if let Some(entry) = locked(&self.entries).get_mut(id) {
            entry.end_notice = told;
        }
        self.update(id, f)
    }

    /// The end notice of a task of this session, once: whoever takes it
    /// tells the agent; a second take gets nothing.
    pub fn take_end_notice(&self, session: &str, id: &str) -> Option<(String, String)> {
        locked(&self.entries)
            .get_mut(id)
            .filter(|e| e.session == session)
            .and_then(|e| e.end_notice.take())
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut BackgroundTask)) -> Option<BackgroundTask> {
        let mut entries = locked(&self.entries);
        let entry = entries.get_mut(id)?;
        let was_running = entry.task.is_running();
        f(&mut entry.task);
        let task = entry.task.clone();
        drop(entries);
        if was_running && !task.is_running() {
            self.changed.notify_waiters();
        }
        Some(task)
    }
}

fn stop_entry(entry: &mut Entry, id: &str) -> Result<()> {
    if !entry.task.is_running() {
        bail!("Task {id} already ended ({})", entry.task.status);
    }
    if entry.task.kind == APP_WORK {
        bail!("Task {id} is an app's own work and cannot be stopped from here: stop it in the app");
    }
    let stop = entry.stop.take().context("Task cannot be stopped")?;
    let _ = stop.send(());
    Ok(())
}

async fn emit(
    manager: &AgentManager,
    session: &str,
    agent: &str,
    task: BackgroundTask,
    notice: Option<String>,
) {
    manager
        .send_event(
            AgentEvent::BackgroundTask {
                agent_id: agent.into(),
                task,
                notice,
            },
            Some(session.into()),
        )
        .await;
}

pub(crate) fn short_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

/// The last `lines` lines of a task's output file (its last 64 KB at most).
pub fn tail(path: &Path, lines: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)));
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// A new shell task's id and the file its output goes to, in the session's
/// directory.
pub fn new_shell_output(manager: &AgentManager, session: &str) -> Result<(String, PathBuf)> {
    let id = short_id("sh");
    let dir = manager.global_sessions.session_dir(session).join("tasks");
    std::fs::create_dir_all(&dir)?;
    let output = dir.join(format!("{id}.log"));
    Ok((id, output))
}

/// Who a shell task belongs to and what it runs.
pub struct Shell<'a> {
    pub session: &'a str,
    pub agent: &'a str,
    pub owner: Option<&'a str>,
    pub child_owner: bool,
    /// The run whose call started it.
    pub run: Option<&'a str>,
    pub id: String,
    /// The command as the agent gave it (shown, quoted in the end notice).
    pub cmd: &'a str,
    /// What `sh -c` was given, which a later engine matches to end it.
    pub started: String,
    pub output: PathBuf,
    pub pid: Option<u32>,
}

/// Start `cmd` as a background shell of this session, in `cwd`. Returns at
/// once; the shell's output goes to a file in the session's directory.
pub async fn spawn_shell(
    manager: &Arc<AgentManager>,
    session: &str,
    agent: &str,
    owner: Option<&str>,
    child_owner: bool,
    run: Option<&str>,
    cmd: &str,
    cwd: &Path,
) -> Result<BackgroundTask> {
    let (id, output) = new_shell_output(manager, session)?;
    let mut child = start_shell(cmd, cwd, session, &output)?;
    let shell = Shell {
        session,
        agent,
        owner,
        child_owner,
        run,
        id,
        cmd,
        started: cmd.to_owned(),
        output,
        pid: child.id(),
    };
    let exit = async move { child.wait().await.ok() };
    Ok(watch_shell(manager, shell, exit).await)
}

/// Start: `sh -c cmd` in its own process group, its output to `output`.
fn start_shell(
    cmd: &str,
    cwd: &Path,
    session: &str,
    output: &Path,
) -> Result<tokio::process::Child> {
    let file = std::fs::File::create(output)?;
    let mut command = tokio::process::Command::new("sh");
    command
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
        // The same PATH a foreground Bash gets (cargo, brew, the user's own
        // bin folders); the engine's own is a launchd one without them.
        .env("PATH", crate::util::shell_path())
        .env(crate::paths::SESSION_ENV, session)
        .stdin(std::process::Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file);
    // Its own process group, so a stop ends whatever it started.
    #[cfg(unix)]
    command.process_group(0);
    command
        .spawn()
        .context("Could not start the background shell")
}

/// Watch: list a running shell as a task of its session and follow it —
/// its latest output line, a stop, and its end, told as a turn. `exit`
/// resolves when the shell has ended. A foreground Bash moved by Steer or
/// its time limit is handed here the same way (doc/background-tasks-spec.md).
pub async fn watch_shell(
    manager: &Arc<AgentManager>,
    shell: Shell<'_>,
    exit: impl std::future::Future<Output = Option<std::process::ExitStatus>> + Send + 'static,
) -> BackgroundTask {
    let Shell {
        session,
        agent,
        owner,
        child_owner,
        run,
        id,
        cmd,
        started,
        output,
        pid,
    } = shell;
    if let Some(pid) = pid {
        ledger_edit(|rows| rows.push((pid, started)));
    }
    let mut task = BackgroundTask::running(&id, "shell", cmd);
    task.owner_agent = if child_owner { None } else { owner.or(Some(agent)).map(str::to_owned) };
    task.place = started_in(manager, session);
    task.run = run.map(str::to_owned);
    task.child_owner = child_owner;
    task.output_file = Some(output.to_string_lossy().into_owned());
    let (stop_tx, mut stop_rx) = oneshot::channel();
    manager
        .background
        .put(session, owner, child_owner, task.clone(), Some(stop_tx));
    emit(manager, session, agent, task.clone(), None).await;

    let (manager, session, agent, cmd) = (
        manager.clone(),
        session.to_owned(),
        agent.to_owned(),
        cmd.to_owned(),
    );
    tokio::spawn(async move {
        tokio::pin!(exit);
        let mut stopped = false;
        let mut seen = String::new();
        let mut tick = tokio::time::interval(ACTIVITY_EVERY);
        let status = loop {
            tokio::select! {
                status = &mut exit => break status,
                _ = &mut stop_rx, if !stopped => {
                    stopped = true;
                    kill_group(pid, libc::SIGTERM);
                    let ended = tokio::time::timeout(Duration::from_secs(3), &mut exit).await;
                    match ended {
                        Ok(status) => break status,
                        Err(_) => kill_group(pid, libc::SIGKILL),
                    }
                    break exit.await;
                }
                _ = tick.tick() => {
                    let last = tail(&output, 1);
                    if !last.is_empty() && last != seen {
                        seen = last.clone();
                        if let Some(task) = manager.background.update(&id, |t| t.activity = Some(last)) {
                            emit(&manager, &session, &agent, task, None).await;
                        }
                    }
                }
            }
        };
        if let Some(pid) = pid {
            ledger_edit(|rows| rows.retain(|(p, _)| *p != pid));
        }
        let code = status.and_then(|s| s.code());
        let (state, summary) = match (stopped, code) {
            (true, _) => ("stopped", "stopped".to_string()),
            (false, Some(0)) => ("completed", "exit code 0".to_string()),
            (false, Some(code)) => ("failed", format!("exit code {code}")),
            (false, None) => ("failed", "ended by a signal".to_string()),
        };
        let quoted = tail(&output, NOTICE_TAIL);
        let notice = format!(
            "Background task {id} ended: {state} ({summary}).\nCommand: {cmd}\nLast output:\n{}\nFull output: {}",
            if quoted.is_empty() { "(none)" } else { &quoted },
            output.display()
        );
        let notice = manager.background.notice(&manager, &id, notice);
        let told = notice.clone().map(|n| (agent.clone(), n));
        if let Some(task) = manager.background.finish(&id, told, |t| {
            t.end(state);
            t.summary = Some(summary);
        }) {
            emit(&manager, &session, &agent, task, notice).await;
        }
    });
    task
}

/// List work an app's command left going on, once its call has ended: the
/// task `task` of who `asked`. An end reported meanwhile is told now.
pub(crate) async fn keep_work(manager: &Arc<AgentManager>, handle: &str, asked: Asked, task: BackgroundTask) {
    let background = &manager.background;
    let early = {
        let mut works = locked(&background.works);
        // Its session ended during the call: no one is left to tell.
        let Some(work) = works.get_mut(handle) else { return };
        background.put(&asked.session, asked.owner.as_deref(), asked.child_owner, task.clone(), None);
        if let Some(entry) = locked(&background.entries).get_mut(&task.id) {
            entry.account = Some(asked.account.clone());
        }
        work.listed = Some(task.id.clone());
        work.early.take()
    };
    emit(manager, &asked.session, &asked.agent, task, None).await;
    if let Some(end) = early {
        end_work(manager, handle, end).await;
    }
}

/// The work under `handle` has ended by `end`: its agent is told, once.
/// False for a handle that stands for nothing (any more).
pub async fn end_work(manager: &Arc<AgentManager>, handle: &str, end: WorkEnd) -> bool {
    let (asked, id) = {
        let mut works = locked(&manager.background.works);
        let Some(work) = works.get_mut(handle) else { return false };
        let Some(id) = work.listed.clone() else {
            let first = work.early.is_none();
            work.early.get_or_insert(end);
            return first;
        };
        let asked = work.asked.clone();
        works.remove(handle);
        (asked, id)
    };
    let Some(task) = manager.background.get(&asked.session, &id) else { return false };
    let still = manager.background.works_going(&asked, &id);
    let text = format!("{}{}", end.notice(&task), still_going(&still));
    if let Some(entry) = locked(&manager.background.entries).get_mut(&id) {
        entry.result = Some(text.clone());
    }
    let notice = manager.background.notice(manager, &id, text);
    let told = notice.clone().map(|n| (asked.agent.clone(), n));
    if let Some(task) = manager.background.finish(&id, told, |t| {
        t.end(end.status());
        t.summary = Some(end.summary());
    }) {
        emit(manager, &asked.session, &asked.agent, task, notice).await;
    }
    true
}

async fn emit_dropped(manager: &AgentManager, dropped: Vec<(Asked, BackgroundTask)>) {
    for (asked, task) in dropped {
        emit(manager, &asked.session, &asked.agent, task, None).await;
    }
}

/// The session is ending (Clear, delete) or its caller stopped it
/// (`agent_end`, `mcp_agent::stop`): stop every task it still runs and wait,
/// a few seconds at most, until they have ended. Their ends are told to no
/// agent.
pub async fn end_session(manager: &AgentManager, session: &str) {
    emit_dropped(manager, manager.background.drop_works(|asked| asked.session == session)).await;
    let ids = manager.background.stop_session(session);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while manager.background.running(&ids) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A delegated run is ending before its own work did (Stop, a failure, an
/// early exit): stop what it still runs and wait, a few seconds at most,
/// until those have ended — while its runtime, which a shell's watcher
/// runs on, is still up. Nothing to stop: returns at once.
pub async fn end_owned(manager: &AgentManager, run: &str) {
    let its = |asked: &Asked| asked.child_owner && asked.owner.as_deref() == Some(run);
    emit_dropped(manager, manager.background.drop_works(its)).await;
    let ids = manager.background.stop_owner(run);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let changed = manager.background.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if !manager.background.running(&ids) {
            return;
        }
        if tokio::time::timeout_at(deadline, changed).await.is_err() {
            return;
        }
    }
}

/// The place of the turn running in `session` as a task starts in it: the
/// task's end is told there (`server::tasks`).
pub(crate) fn started_in(manager: &AgentManager, session: &str) -> Option<String> {
    let place = manager.global_sessions.running_places.of(session, crate::engine::side::Side::Text)?;
    Some(place.key().to_string())
}

/// List a background subagent once its run exists. `run` resolves to its
/// outcome text; the subagent's own run id comes on `started`.
pub async fn track_subagent(
    manager: &Arc<AgentManager>,
    session: &str,
    agent: &str,
    target: &str,
    owner: Option<&str>,
    child_owner: bool,
    started_by: Option<&str>,
    task_text: &str,
    started: oneshot::Receiver<String>,
    run: impl std::future::Future<Output = Result<String>> + Send + 'static,
) -> BackgroundTask {
    let id = short_id("ag");
    let title: String = task_text.chars().take(200).collect();
    let mut task = BackgroundTask::running(&id, "subagent", &format!("{target}: {title}"));
    task.owner_agent = if child_owner { None } else { owner.or(Some(agent)).map(str::to_owned) };
    task.place = started_in(manager, session);
    task.run = started_by.map(str::to_owned);
    task.child_owner = child_owner;
    let (stop_tx, mut stop_rx) = oneshot::channel();
    manager
        .background
        .put(session, owner, child_owner, task.clone(), Some(stop_tx));
    let (manager, session, agent, target, id2) = (
        manager.clone(),
        session.to_owned(),
        agent.to_owned(),
        target.to_owned(),
        id.clone(),
    );
    let initial = task.clone();
    // A nested delegation runs on its parent's temporary runtime. Its tracker
    // must outlive that runtime when the parent finishes first.
    static TRACKERS: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    let runtime = TRACKERS.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("background-subagents")
            .build()
            .expect("background subagent runtime")
    });
    runtime.spawn(async move {
        // A tracker that dies before its end (a panic) leaves no running
        // entry behind, so the run sweep can end the listed row.
        let _guard = EndOnDrop(manager.clone(), id2.clone());
        emit(&manager, &session, &agent, initial, None).await;
        // The stop channel exists before the worker starts. A stop during startup
        // is remembered and applied as soon as its run id becomes available.
        let mut started = Some(started);
        let mut run_id: Option<String> = None;
        let mut stopping = false;
        let mut stop_open = true;
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                biased;
                signal = &mut stop_rx, if stop_open => {
                    stop_open = false;
                    if signal.is_ok() {
                        stopping = true;
                        if let Some(id) = &run_id {
                            let _ = manager.cancel_run_tree(id).await;
                        }
                    }
                }
                id = async { started.as_mut().unwrap().await }, if started.is_some() => {
                    started = None;
                    if let Ok(id) = id {
                        if let Some(task) = manager.background.update(&id2, |t| t.subagent_id = Some(id.clone())) {
                            emit(&manager, &session, &agent, task, None).await;
                        }
                        if stopping {
                            let _ = manager.cancel_run_tree(&id).await;
                        }
                        run_id = Some(id);
                    }
                }
                result = &mut run => break result,
            }
        };
        let (state, text) = match &result {
            Ok(text) => ("completed", text.clone()),
            Err(error) if error.is::<crate::engine::tools::DelegationCancelled>() => {
                ("stopped", error.to_string())
            }
            Err(error) => ("failed", error.to_string()),
        };
        if let Some(entry) = locked(&manager.background.entries).get_mut(&id2) {
            entry.result = Some(text.clone());
        }
        let clipped: String = text.chars().take(4000).collect();
        let notice = format!("Background subagent {target} ({id2}) ended: {state}.\n{clipped}");
        let notice = manager.background.notice(&manager, &id2, notice);
        let told = notice.clone().map(|n| (agent.clone(), n));
        if let Some(task) = manager.background.finish(&id2, told, |t| {
            t.end(state);
            t.summary = Some(clipped.chars().take(200).collect());
        }) {
            emit(&manager, &session, &agent, task, notice).await;
        }
    });
    task
}

/// Marks a still-running task interrupted when its tracker goes away
/// without ending it.
struct EndOnDrop(Arc<AgentManager>, String);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.background.update(&self.1, |t| {
            if t.is_running() {
                t.end("interrupted");
            }
        });
    }
}

/// The shells this engine started and that still run: their process groups
/// outlive the engine, so the next engine ends them (an engine restart ends
/// background tasks).
fn ledger() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("linggen-test-shells-{}.json", std::process::id()));
    #[cfg(not(test))]
    crate::paths::linggen_home().join("runtime/background-shells.json")
}

fn ledger_edit(f: impl FnOnce(&mut Vec<(u32, String)>)) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = locked(&LOCK);
    let path = ledger();
    let mut rows: Vec<(u32, String)> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    f(&mut rows);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, serde_json::to_vec(&rows).unwrap_or_default());
}

/// End the shells a previous engine left running. A pid is only signalled
/// when it still runs the same command line, never a reused pid.
pub fn end_leftovers() {
    ledger_edit(|rows| {
        for (pid, cmd) in rows.drain(..) {
            let running = std::process::Command::new("ps")
                .args(["-o", "command=", "-p", &pid.to_string()])
                .output()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .unwrap_or_default();
            if running == ps_form(&cmd) {
                tracing::info!(
                    "[tasks] ending background shell {pid} a previous engine left: {cmd}"
                );
                kill_group(Some(pid), libc::SIGKILL);
            }
        }
    });
}

/// How `ps -o command=` shows `sh -c cmd`: control characters are octal
/// escapes on macOS and spaces elsewhere (a moved foreground Bash's command
/// ends in a newline-joined cwd sentinel).
fn ps_form(cmd: &str) -> String {
    let mut shown = String::from("sh -c ");
    for c in cmd.chars() {
        if c.is_ascii_control() && cfg!(target_os = "macos") {
            shown.push_str(&format!("\\{:03o}", c as u32));
        } else if c.is_ascii_control() {
            shown.push(' ');
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Where a task's output is, when it has a file.
pub fn output_of(task: &BackgroundTask) -> Option<PathBuf> {
    task.output_file.as_ref().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> Arc<AgentManager> {
        AgentManager::new(
            crate::config::Config::default(),
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            crate::engine::InterfaceMode::Web,
        )
        .0
    }

    #[tokio::test]
    async fn stop_before_subagent_start_cancels_its_run() {
        let manager = manager();
        let (started_tx, started_rx) = oneshot::channel();
        let (end_tx, end_rx) = oneshot::channel::<()>();
        let task = track_subagent(
            &manager,
            "s",
            "ling",
            "worker",
            None,
            false,
            None,
            "test",
            started_rx,
            async move {
                let _ = end_rx.await;
                Err(crate::engine::tools::DelegationCancelled.into())
            },
        )
        .await;
        assert!(manager.background.stop("s", &task.id).is_ok());
        let run = manager
            .begin_delegated_run(
                Path::new("."),
                Some("s"),
                "worker",
                Some("parent".into()),
                None,
                true,
            )
            .await
            .unwrap();
        started_tx.send(run.clone()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !manager.is_run_cancelled(&run).await {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        end_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while manager.background.get("s", &task.id).unwrap().is_running() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            manager.background.get("s", &task.id).unwrap().status,
            "stopped"
        );
        manager
            .finish_agent_run(&run, crate::engine::agent::AgentRunStatus::Completed, None)
            .await
            .unwrap();
    }

    #[test]
    fn nested_tracker_outlives_parent_runtime() {
        let manager = manager();
        let (end_tx, end_rx) = oneshot::channel::<()>();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let task = runtime.block_on(async {
            let (started_tx, started_rx) = oneshot::channel();
            started_tx.send("child-run".to_string()).unwrap();
            track_subagent(&manager, "s", "parent", "child", Some("parent-run"), true, None,
                "work", started_rx, async move {
                    let _ = end_rx.await;
                    Ok("done".into())
                }).await
        });
        drop(runtime);
        end_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while manager.background.get("s", &task.id).unwrap().is_running() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(manager.background.get("s", &task.id).unwrap().status, "completed");
    }

    #[test]
    fn task_tools_are_scoped_to_session_and_creator() {
        let bg = Background::default();
        bg.put(
            "s",
            None,
            false,
            BackgroundTask::running("root", "shell", "x"),
            None,
        );
        bg.put(
            "s",
            Some("child"),
            true,
            BackgroundTask::running("child-task", "shell", "x"),
            None,
        );
        bg.put(
            "other",
            None,
            false,
            BackgroundTask::running("other", "shell", "x"),
            None,
        );
        assert_eq!(bg.list_owned("s", None).len(), 1);
        assert_eq!(bg.list_owned("s", Some("child"))[0].id, "child-task");
        assert!(bg.get_owned("s", None, "child-task").is_none());
        assert!(bg.stop_owned("s", None, "child-task").is_err());
        assert!(bg.get_owned("other", None, "root").is_none());
    }

    #[tokio::test]
    async fn child_notice_never_wakes_session_and_reaches_only_live_owner() {
        let manager = manager();
        let owner = manager
            .begin_delegated_run(Path::new("."), Some("s"), "child", None, None, true)
            .await
            .unwrap();
        let bg = Background::default();
        bg.put(
            "s",
            Some(&owner),
            true,
            BackgroundTask::running("child-task", "shell", "x"),
            None,
        );
        assert!(bg
            .notice(&manager, "child-task", "finished".into())
            .is_none());
        assert_eq!(manager.drain_run_messages(&owner), vec!["finished"]);
        manager
            .finish_agent_run(
                &owner,
                crate::engine::agent::AgentRunStatus::Completed,
                None,
            )
            .await
            .unwrap();
        assert!(bg.notice(&manager, "child-task", "late".into()).is_none());
    }

    /// A delegated run with a background subagent still running keeps its
    /// mailbox open and waits; the child's end is queued for it and wakes
    /// it; only then, with nothing of its own running, does it close.
    #[tokio::test]
    async fn a_run_waits_for_its_background_child_and_gets_its_end() {
        let manager = manager();
        let parent = manager
            .begin_delegated_run(Path::new("."), Some("s"), "ling", None, None, true)
            .await
            .unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        started_tx.send("child-run".to_string()).unwrap();
        let (end_tx, end_rx) = oneshot::channel::<()>();
        track_subagent(&manager, "s", "ling", "ling", Some(&parent), true, None, "dig",
            started_rx, async move {
                let _ = end_rx.await;
                Ok("the answer is 42".into())
            }).await;
        assert!(manager.background.owns_running(&parent));
        assert_eq!(manager.close_drain_or_wait(&parent), None, "it ended with its child running");
        let changed = manager.background.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        end_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), changed).await.expect("never woken");
        let mut mail = None;
        for _ in 0..200 {
            mail = manager.close_drain_or_wait(&parent);
            if mail.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mail = mail.expect("still waiting after its child ended");
        assert_eq!(mail.len(), 1, "{mail:?}");
        assert!(mail[0].contains("ended: completed") && mail[0].contains("the answer is 42"), "{mail:?}");
        // The child's notice is queued before its task reads as ended, so the
        // run may still be told to wait once; it waits for the change, as
        // `close_or_receive_run_messages` (engine/mod.rs) does, then closes.
        let closed = loop {
            let changed = manager.background.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(left) = manager.close_drain_or_wait(&parent) {
                break left;
            }
            tokio::time::timeout(Duration::from_secs(2), changed).await.expect("never closed");
        };
        assert_eq!(closed, Vec::<String>::new(), "nothing left: it closes");
        assert!(!manager.queue_run_notice(&parent, "late".into()));
    }

    /// A run that ends early (Stop) stops the shells it still runs, and
    /// their ends are recorded before it returns.
    #[tokio::test]
    async fn an_ending_run_stops_its_own_shells_first() {
        let manager = manager();
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out.log");
        let mut child = start_shell("sleep 60", dir.path(), "s", &output).unwrap();
        let pid = child.id();
        let shell = Shell {
            session: "s",
            agent: "ling",
            owner: Some("run-x"),
            child_owner: true,
            run: None,
            id: "sh-own".into(),
            cmd: "sleep 60",
            started: "sleep 60".into(),
            output,
            pid,
        };
        watch_shell(&manager, shell, async move { child.wait().await.ok() }).await;
        assert!(manager.background.owns_running("run-x"));
        let begun = std::time::Instant::now();
        end_owned(&manager, "run-x").await;
        assert!(begun.elapsed() < Duration::from_secs(4));
        assert!(!manager.background.owns_running("run-x"));
        assert_eq!(manager.background.get("s", "sh-own").unwrap().status, "stopped");
    }

    /// A later engine finds a moved shell by the command line `ps` shows,
    /// newline and all.
    #[test]
    fn a_multi_line_command_is_matched_as_ps_shows_it() {
        let wrapped = crate::util::wrap_with_cwd_sentinel("sleep 5");
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(&wrapped)
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let out = std::process::Command::new("ps")
            .args(["-o", "command=", "-p", &child.id().to_string()])
            .output()
            .unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            ps_form(&wrapped)
        );
        assert_eq!(ps_form("npm run dev"), "sh -c npm run dev");
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.log");
        std::fs::write(&path, "a\nb\nc\nd\n").unwrap();
        assert_eq!(tail(&path, 2), "c\nd");
        assert_eq!(tail(&path, 10), "a\nb\nc\nd");
        assert_eq!(tail(&dir.path().join("none"), 3), "");
    }

    #[test]
    fn a_task_belongs_to_its_session_and_stops_once() {
        let bg = Background::default();
        let (tx, mut rx) = oneshot::channel();
        bg.put(
            "s",
            None,
            false,
            BackgroundTask::running("sh-1", "shell", "sleep 9"),
            Some(tx),
        );
        assert!(bg.get("other", "sh-1").is_none());
        assert!(bg.stop("other", "sh-1").is_err());
        assert!(bg.stop("s", "sh-1").is_ok());
        assert!(rx.try_recv().is_ok());
        assert!(
            bg.stop("s", "sh-1").is_err(),
            "a sent stop is not sent twice"
        );
        bg.update("sh-1", |t| t.end("stopped"));
        assert!(
            bg.stop("s", "sh-1").is_err(),
            "an ended task cannot be stopped"
        );
    }

    #[test]
    fn an_ending_session_stops_all_its_tasks_silently_and_no_others() {
        let bg = Background::default();
        let (tx, mut rx) = oneshot::channel();
        let (other_tx, mut other_rx) = oneshot::channel();
        bg.put(
            "s",
            None,
            false,
            BackgroundTask::running("sh-1", "shell", "sleep 9"),
            Some(tx),
        );
        let (ag_tx, mut ag_rx) = oneshot::channel();
        bg.put(
            "s",
            None,
            false,
            BackgroundTask::running("ag-1", "subagent", "x"),
            Some(ag_tx),
        );
        bg.put(
            "t",
            None,
            false,
            BackgroundTask::running("sh-2", "shell", "sleep 9"),
            Some(other_tx),
        );
        let ids = bg.stop_session("s");
        assert_eq!(ids.len(), 2);
        assert!(rx.try_recv().is_ok());
        assert!(ag_rx.try_recv().is_ok());
        assert!(
            other_rx.try_recv().is_err(),
            "another session's task was stopped"
        );
        assert!(bg.running(&ids));
        assert!(bg.notice(&manager(), "sh-1", "end".into()).is_none());
        assert!(bg.notice(&manager(), "ag-1", "end".into()).is_none());
        assert!(bg.notice(&manager(), "sh-2", "end".into()).is_some());
        bg.update("sh-1", |t| t.end("stopped"));
        bg.update("ag-1", |t| t.end("stopped"));
        assert!(!bg.running(&ids));
    }

    #[test]
    fn a_tasks_end_notice_is_taken_once_and_only_by_its_session() {
        let bg = Background::default();
        let task = BackgroundTask::running("sh-1", "shell", "make");
        bg.put("s", None, false, task, None);
        let told = Some(("ling".to_string(), "ended".to_string()));
        let ended = bg.finish("sh-1", told, |t| t.end("completed")).unwrap();
        assert!(!ended.is_running());
        assert!(bg.take_end_notice("other", "sh-1").is_none());
        assert_eq!(
            bg.take_end_notice("s", "sh-1"),
            Some(("ling".to_string(), "ended".to_string()))
        );
        assert!(bg.take_end_notice("s", "sh-1").is_none(), "told once");
    }
}
