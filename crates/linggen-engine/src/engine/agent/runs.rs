use crate::cannot_run::CannotRun;
use crate::util::LockExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub enum AgentRunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct AgentRunRecord {
    pub run_id: String,
    pub repo_path: String,
    pub session_id: String,
    pub agent_id: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub agent_kind: Option<String>,
    pub parent_run_id: Option<String>,
    pub status: AgentRunStatus,
    pub detail: Option<String>,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    /// The model that answered this run's latest model call (or the one that
    /// failed it) — after a fallback, not the model the run began on.
    #[serde(default)]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub model: Option<String>,
    /// The person listens to this run: a page holding a cascade talk reads
    /// its reply aloud (`TurnSettings::aloud`). Set as the run begins, or
    /// at the step a line said aloud joins it ([`RunStore::mark_aloud`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "test-support"), ts(as = "Option<bool>", optional))]
    pub aloud: bool,
}

/// How a session's latest top-level run ended. The run itself leaves the
/// store the moment it finishes; this is what a caller reading the session
/// afterwards (`agent_status`, the wait stream's last frame) is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    pub run_id: String,
    pub status: AgentRunStatus,
    /// Why a failed run failed — the error that ended it.
    pub error: Option<String>,
    /// The model that answered its last model call, or failed it.
    pub model: Option<String>,
    /// Why a failed run could not go on, when that is a reason a caller
    /// acts on (no model, a sign-in, a usage limit and its reset, …) —
    /// typed where the failure happened (`AgentEngine::stream_with_fallback`).
    pub cannot_run: Option<CannotRun>,
    /// The failed run's work is held in its session's engine
    /// (`AgentEngine::keep_unfinished_work`).
    pub work_kept: bool,
}

/// What a running run noted about how it ends.
#[derive(Debug, Clone, Default)]
struct Ending {
    why: Option<CannotRun>,
    work_kept: bool,
}

/// In-memory run store. No file persistence — runs are ephemeral process records
/// that exist only while the server is running.
pub struct RunStore {
    runs: Mutex<HashMap<String, AgentRunRecord>>,
    /// Parent run_id → foreground child run_ids, for cancel cascade.
    children: Mutex<HashMap<String, Vec<String>>>,
    /// Session id → how its latest top-level run ended.
    outcomes: Mutex<HashMap<String, RunOutcome>>,
    /// Run id → why the running run cannot go on, noted where it failed.
    reasons: Mutex<HashMap<String, Ending>>,
}

impl RunStore {
    pub fn new() -> Self {
        Self {
            runs: Mutex::new(HashMap::new()),
            children: Mutex::new(HashMap::new()),
            outcomes: Mutex::new(HashMap::new()),
            reasons: Mutex::new(HashMap::new()),
        }
    }

    /// Note why a running run cannot go on — where its model call failed,
    /// with the failure's type at hand. Its outcome carries it.
    pub fn set_cannot_run(&self, run_id: &str, why: CannotRun) {
        if self.runs.lock_ok().contains_key(run_id) {
            self.reasons
                .lock_ok()
                .entry(run_id.to_string())
                .or_default()
                .why = Some(why);
        }
    }

    /// Why the running run `run_id` cannot go on, if that was noted.
    pub fn cannot_run(&self, run_id: &str) -> Option<CannotRun> {
        self.reasons
            .lock_ok()
            .get(run_id)
            .and_then(|e| e.why.clone())
    }

    /// The running run's work is held in its session's engine for the turn
    /// that continues it.
    pub fn note_work_kept(&self, run_id: &str) {
        if self.runs.lock_ok().contains_key(run_id) {
            self.reasons
                .lock_ok()
                .entry(run_id.to_string())
                .or_default()
                .work_kept = true;
        }
    }

    /// A session's run that failed before it began (its agent could not be
    /// made): its outcome, as a finished run's would read.
    pub fn record_refusal(&self, session_id: &str, error: String, why: Option<CannotRun>) {
        self.outcomes.lock_ok().insert(
            session_id.to_string(),
            RunOutcome {
                run_id: String::new(),
                status: AgentRunStatus::Failed,
                error: Some(error),
                model: None,
                cannot_run: why,
                work_kept: false,
            },
        );
    }

    /// The running run `run_id` is listened to. True when it was not
    /// before, so the caller tells the pages once.
    pub fn mark_aloud(&self, run_id: &str) -> bool {
        let mut runs = self.runs.lock_ok();
        let Some(run) = runs.get_mut(run_id) else {
            return false;
        };
        !std::mem::replace(&mut run.aloud, true)
    }

    /// Note the model that answered (or failed) a run's latest model call.
    pub fn set_model(&self, run_id: &str, model: &str) {
        if let Some(run) = self.runs.lock_ok().get_mut(run_id) {
            if run.model.as_deref() != Some(model) {
                run.model = Some(model.to_string());
            }
        }
    }

    /// Forget how the session's last run ended: a new top-level run begins,
    /// and nothing of the one before may be read as its result.
    pub fn clear_outcome(&self, session_id: &str) {
        self.outcomes.lock_ok().remove(session_id);
    }

    /// Keep how a finished top-level run ended, as its session's latest.
    /// A subagent's run is part of its parent's and keeps nothing.
    pub fn record_outcome(&self, run: &AgentRunRecord) {
        let ending = self
            .reasons
            .lock_ok()
            .remove(&run.run_id)
            .unwrap_or_default();
        if run.parent_run_id.is_some() {
            return;
        }
        let failed = run.status == AgentRunStatus::Failed;
        let error = failed.then(|| run.detail.clone()).flatten();
        // A reason is the outcome's when the run failed on it, or ended at
        // its step limit (a completed run that a caller continues).
        let reason = ending.why.filter(|why| failed || why.is_step_limit());
        self.outcomes.lock_ok().insert(
            run.session_id.clone(),
            RunOutcome {
                run_id: run.run_id.clone(),
                status: run.status,
                error,
                model: run.model.clone(),
                work_kept: reason.is_some() && ending.work_kept,
                cannot_run: reason,
            },
        );
    }

    /// How the session's latest top-level run ended, if one has this process.
    pub fn outcome(&self, session_id: &str) -> Option<RunOutcome> {
        self.outcomes.lock_ok().get(session_id).cloned()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn add_run(&self, record: &AgentRunRecord) {
        self.add_run_with_cascade(record, true);
    }

    pub fn add_run_with_cascade(&self, record: &AgentRunRecord, cascade: bool) {
        let mut runs = self.runs.lock_ok();
        if let Some(parent_id) = record.parent_run_id.as_ref().filter(|_| cascade) {
            self.children
                .lock_ok()
                .entry(parent_id.clone())
                .or_default()
                .push(record.run_id.clone());
        }
        runs.insert(record.run_id.clone(), record.clone());
    }

    pub fn update_run(
        &self,
        run_id: &str,
        status: AgentRunStatus,
        detail: Option<String>,
        ended_at: Option<u64>,
    ) {
        let mut runs = self.runs.lock_ok();
        if let Some(run) = runs.get_mut(run_id) {
            run.status = status;
            if detail.is_some() {
                run.detail = detail;
            }
            if ended_at.is_some() {
                run.ended_at = ended_at;
            }
        }
    }

    pub fn get_run(&self, run_id: &str) -> Option<AgentRunRecord> {
        self.runs.lock_ok().get(run_id).cloned()
    }

    /// The run no longer ends with its parent: a foreground subagent Steer
    /// moved to the background outlives the turn that started it.
    pub fn detach(&self, run_id: &str) {
        let Some(parent_id) = self.get_run(run_id).and_then(|run| run.parent_run_id) else {
            return;
        };
        let mut children = self.children.lock_ok();
        if let Some(siblings) = children.get_mut(&parent_id) {
            siblings.retain(|id| id != run_id);
            if siblings.is_empty() {
                children.remove(&parent_id);
            }
        }
    }

    pub fn remove_run(&self, run_id: &str) {
        let mut runs = self.runs.lock_ok();
        self.reasons.lock_ok().remove(run_id);
        if let Some(run) = runs.remove(run_id) {
            // Also clean up the children index.
            if let Some(ref parent_id) = run.parent_run_id {
                let mut children = self.children.lock_ok();
                if let Some(siblings) = children.get_mut(parent_id) {
                    siblings.retain(|id| id != run_id);
                    if siblings.is_empty() {
                        children.remove(parent_id);
                    }
                }
            }
            // Remove any children entries for this run.
            self.children.lock_ok().remove(run_id);
        }
    }

    pub fn list_runs(&self, session_id: Option<&str>) -> Vec<AgentRunRecord> {
        let runs = self.runs.lock_ok();
        let mut result: Vec<AgentRunRecord> = runs
            .values()
            .filter(|r| {
                if let Some(sid) = session_id {
                    r.session_id == sid
                } else {
                    true
                }
            })
            .cloned()
            .collect();
        result.sort_by_key(|r| std::cmp::Reverse(r.started_at));
        result
    }

    /// Close `Running` rows the sweeper found nothing alive behind (a path
    /// that began a run and never finished it). Returns the ids it closed.
    pub fn reap(&self, ids: &[String], now_secs: u64) -> Vec<String> {
        let mut runs = self.runs.lock_ok();
        let mut reaped = Vec::new();
        for (run_id, run) in runs.iter_mut() {
            if run.status != AgentRunStatus::Running || !ids.contains(run_id) {
                continue;
            }
            run.status = AgentRunStatus::Failed;
            run.ended_at = Some(now_secs);
            run.detail = Some("sweeper: nothing was running it any more".into());
            reaped.push(run_id.clone());
        }
        // Remove reaped runs entirely so they stop showing in `agent_runs`
        // page_state — matches `finish_agent_run`'s normal cleanup path.
        for id in &reaped {
            if let Some(run) = runs.remove(id) {
                self.record_outcome(&run);
                if let Some(ref parent_id) = run.parent_run_id {
                    let mut children = self.children.lock_ok();
                    if let Some(siblings) = children.get_mut(parent_id) {
                        siblings.retain(|x| x != id);
                        if siblings.is_empty() {
                            children.remove(parent_id);
                        }
                    }
                }
                self.children.lock_ok().remove(id);
            }
        }
        reaped
    }

    pub fn list_children(&self, parent_run_id: &str) -> Vec<AgentRunRecord> {
        let child_ids = self
            .children
            .lock_ok()
            .get(parent_run_id)
            .cloned()
            .unwrap_or_default();
        let runs = self.runs.lock_ok();
        let mut result: Vec<AgentRunRecord> = child_ids
            .iter()
            .filter_map(|id| runs.get(id).cloned())
            .collect();
        result.sort_by_key(|a| a.started_at);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_run(
        run_id: &str,
        session_id: &str,
        parent: Option<&str>,
        started_at: u64,
    ) -> AgentRunRecord {
        AgentRunRecord {
            run_id: run_id.into(),
            repo_path: "/tmp/p".into(),
            session_id: session_id.into(),
            agent_id: "ling".into(),
            agent_kind: None,
            parent_run_id: parent.map(|s| s.into()),
            status: AgentRunStatus::Running,
            detail: None,
            started_at,
            ended_at: None,
            model: None,
            aloud: false,
        }
    }

    #[test]
    fn test_add_and_get_run() {
        let store = RunStore::new();
        let run = make_run("r1", "s1", None, 1000);
        store.add_run(&run);

        let fetched = store.get_run("r1").unwrap();
        assert_eq!(fetched.status, AgentRunStatus::Running);
        assert_eq!(fetched.run_id, "r1");
    }

    #[test]
    fn test_update_run() {
        let store = RunStore::new();
        let run = make_run("r1", "s1", None, 1000);
        store.add_run(&run);

        store.update_run(
            "r1",
            AgentRunStatus::Completed,
            Some("done".into()),
            Some(2000),
        );
        let fetched = store.get_run("r1").unwrap();
        assert_eq!(fetched.status, AgentRunStatus::Completed);
        assert_eq!(fetched.detail.as_deref(), Some("done"));
        assert_eq!(fetched.ended_at, Some(2000));
    }

    #[test]
    fn a_finished_runs_outcome_and_model_stay_with_its_session() {
        let store = RunStore::new();
        store.add_run(&make_run("r1", "s1", None, 1000));
        store.add_run(&make_run("sub", "s1", Some("r1"), 1001));
        store.set_model("r1", "model-a");
        store.set_model("r1", "model-b"); // a fallback answered the later call
        let kept = store.get_run("r1").unwrap().model;
        assert_eq!(kept.as_deref(), Some("model-b"));
        let mut done = store.get_run("r1").unwrap();
        done.status = AgentRunStatus::Failed;
        done.detail = Some("provider said no".into());
        store.record_outcome(&done);
        store.remove_run("r1");
        let outcome = store.outcome("s1").unwrap();
        assert_eq!(outcome.status, AgentRunStatus::Failed);
        assert_eq!(outcome.error.as_deref(), Some("provider said no"));
        assert_eq!(outcome.model.as_deref(), Some("model-b"));
        // A completed run keeps no error — its `detail` is only a label.
        let mut ok = make_run("r2", "s1", None, 2000);
        ok.status = AgentRunStatus::Completed;
        ok.detail = Some("agent_run".into());
        store.record_outcome(&ok);
        assert_eq!(store.outcome("s1").unwrap().error, None);
        assert!(store.outcome("other").is_none());
    }

    /// Why a run could not go on is its outcome's, only when it failed, and
    /// goes with the run.
    #[test]
    fn a_failed_runs_reason_is_its_outcomes() {
        let store = RunStore::new();
        store.set_cannot_run("ghost", CannotRun::NoModel);
        assert_eq!(store.cannot_run("ghost"), None, "no such run");
        store.add_run(&make_run("r1", "s1", None, 1000));
        store.set_cannot_run("r1", CannotRun::NoModel);
        store.note_work_kept("r1");
        assert_eq!(store.cannot_run("r1"), Some(CannotRun::NoModel));
        let mut done = store.get_run("r1").unwrap();
        done.status = AgentRunStatus::Failed;
        store.record_outcome(&done);
        store.remove_run("r1");
        assert_eq!(
            store.outcome("s1").unwrap().cannot_run,
            Some(CannotRun::NoModel)
        );
        assert!(store.outcome("s1").unwrap().work_kept);
        assert_eq!(store.cannot_run("r1"), None);

        store.add_run(&make_run("r2", "s1", None, 2000));
        store.set_cannot_run("r2", CannotRun::NoModel);
        let mut ok = store.get_run("r2").unwrap();
        ok.status = AgentRunStatus::Completed;
        store.record_outcome(&ok);
        assert_eq!(
            store.outcome("s1").unwrap().cannot_run,
            None,
            "a completed run has none"
        );

        store.record_refusal(
            "s2",
            "failed to create agent".into(),
            Some(CannotRun::NoModel),
        );
        let refused = store.outcome("s2").unwrap();
        assert_eq!(
            (refused.status, refused.cannot_run),
            (AgentRunStatus::Failed, Some(CannotRun::NoModel))
        );
        assert!(!refused.work_kept, "no run began, no work to keep");
    }

    /// A run that ends at its step limit completed nothing it must be told
    /// off for: its reason is still its outcome's, with its work kept.
    #[test]
    fn a_run_at_its_step_limit_keeps_its_reason_though_it_completed() {
        let store = RunStore::new();
        store.add_run(&make_run("r1", "s1", None, 1000));
        store.set_cannot_run("r1", CannotRun::StepLimit { steps: 200 });
        store.note_work_kept("r1");
        let mut done = store.get_run("r1").unwrap();
        done.status = AgentRunStatus::Completed;
        store.record_outcome(&done);
        let outcome = store.outcome("s1").unwrap();
        assert_eq!(outcome.status, AgentRunStatus::Completed);
        assert_eq!(
            outcome.cannot_run,
            Some(CannotRun::StepLimit { steps: 200 })
        );
        assert!(outcome.work_kept);
        let fact = outcome.cannot_run.unwrap().run_fact(true);
        assert_eq!(fact["reason"], "step_limit");
        assert_eq!(fact["steps"], 200);
        assert!(fact["line"].as_str().unwrap().contains("limit of 200"));
    }

    #[test]
    fn test_list_runs() {
        let store = RunStore::new();
        store.add_run(&make_run("r1", "s1", None, 1000));
        store.add_run(&make_run("r2", "s1", None, 2000));
        store.add_run(&make_run("r3", "s2", None, 3000));

        let all = store.list_runs(None);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].run_id, "r3");

        let s1_runs = store.list_runs(Some("s1"));
        assert_eq!(s1_runs.len(), 2);

        let s2_runs = store.list_runs(Some("s2"));
        assert_eq!(s2_runs.len(), 1);

        let empty = store.list_runs(Some("nonexistent"));
        assert_eq!(empty.len(), 0);
    }

    #[test]
    fn a_detached_child_no_longer_ends_with_its_parent() {
        let store = RunStore::new();
        store.add_run(&make_run("parent", "s1", None, 1));
        store.add_run(&make_run("child", "s1", Some("parent"), 2));
        store.add_run(&make_run("sibling", "s1", Some("parent"), 3));
        store.detach("child");
        let left: Vec<_> = store
            .list_children("parent")
            .into_iter()
            .map(|r| r.run_id)
            .collect();
        assert_eq!(left, ["sibling"]);
        assert!(store.get_run("child").is_some(), "it still runs");
    }

    #[test]
    fn test_list_children() {
        let store = RunStore::new();
        store.add_run(&make_run("parent", "s1", None, 1000));
        store.add_run(&make_run("child1", "s1", Some("parent"), 1001));
        store.add_run(&make_run("child2", "s1", Some("parent"), 1002));
        store.add_run(&make_run("other", "s1", None, 1003));

        let children = store.list_children("parent");
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].run_id, "child1");
        assert_eq!(children[1].run_id, "child2");
    }

    #[test]
    fn background_child_keeps_parent_without_joining_cancel_tree() {
        let store = RunStore::new();
        store.add_run(&make_run("parent", "s1", None, 1));
        store.add_run(&make_run("foreground", "s1", Some("parent"), 2));
        store.add_run_with_cascade(&make_run("background", "s1", Some("parent"), 3), false);
        assert_eq!(
            store
                .get_run("background")
                .unwrap()
                .parent_run_id
                .as_deref(),
            Some("parent")
        );
        let children = store.list_children("parent");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].run_id, "foreground");
    }

    #[test]
    fn test_get_nonexistent_run() {
        let store = RunStore::new();
        assert!(store.get_run("nonexistent").is_none());
    }

    #[test]
    fn test_remove_run() {
        let store = RunStore::new();
        store.add_run(&make_run("parent", "s1", None, 1000));
        store.add_run(&make_run("child1", "s1", Some("parent"), 1001));
        assert_eq!(store.list_children("parent").len(), 1);

        store.remove_run("child1");
        assert!(store.get_run("child1").is_none());
        assert_eq!(store.list_children("parent").len(), 0);
    }
}
