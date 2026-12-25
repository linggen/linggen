//! Agents that appear only once met.
//!
//! An agent may declare `met_when` in its frontmatter: a state a skill keeps
//! (`skill`, `file`, `path` — the same flag a skill's `absent_until` reads).
//! Until that state has been seen, the agent is absent from every surface the
//! engine controls — the agent list and `@` picker, chats, heralds, its own
//! turns. Once seen it is met **for good**: a one-way latch under
//! `~/.linggen/met/<agent>.json`, written once and never cleared, whatever the
//! skill's state later reads (a save forgotten, a game restarted).
//!
//! The latch is also set at startup, before the server binds, when the agent
//! already has chat history with this person ("history") — an upgrade never
//! makes someone's companion vanish. The engine names no agent and no skill:
//! it reads what the agent declares.
//!
//! An agent one meets is a companion, and a companion belongs to an account
//! (`doc/product-spec.md` principle 9): with no linggen.dev account signed in
//! here it is absent as well, met or not, and the latch stays for when
//! someone signs in. Both halves are decided in [`MetGate::standing`] alone;
//! an engine for a turn is refused there too (`AgentManager::engine_of`), so
//! no way a turn starts goes around it.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::engine::agent::AgentManager;
use crate::engine::skill::record::StateFlag;
use crate::engine::skill::SkillRegistry;
use crate::state_fs::SessionStore;
use crate::util::LockExt;

/// What an agent's `met_when` names: the skill, and the state in its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetWhen {
    pub skill: String,
    #[serde(flatten)]
    pub flag: StateFlag,
}

/// Why the latch was set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetReason {
    /// The declared state was seen set.
    Trigger,
    /// The agent already had chat history with this person.
    History,
}

/// The latch file's content: when, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Met {
    pub at: String,
    pub reason: MetReason,
}

/// One declaring agent as the surfaces report it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentMet {
    pub id: String,
    pub present: bool,
    pub met: Option<Met>,
}

/// Where an agent stands on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Here,
    /// It appears only once met, and has not been.
    Unmet,
    /// It appears only once met, so it belongs to an account, and none is
    /// signed in here. No app's own presence rule brings it back.
    SignedOut,
}

#[derive(Default)]
struct Book {
    /// The agents that declare `met_when`.
    declared: HashMap<String, MetWhen>,
    /// The latches seen so far; never removed.
    latched: HashMap<String, Met>,
    /// What a person may call each of them (`AgentSpecFile::mention_names`).
    names: HashMap<String, Vec<String>>,
}

impl Book {
    fn standing(&self, agent: &str, signed_in: impl Fn() -> bool) -> Standing {
        if !self.declared.contains_key(agent) {
            return Standing::Here;
        }
        match (signed_in(), self.latched.contains_key(agent)) {
            (false, _) => Standing::SignedOut,
            (true, true) => Standing::Here,
            (true, false) => Standing::Unmet,
        }
    }
}

/// The gate. Cheap to ask, synchronous: a declared agent is present once
/// its latch is in the book, while an account is signed in.
pub struct MetGate {
    dir: PathBuf,
    /// Whether a linggen.dev account is signed in on this machine now.
    signed_in: fn() -> bool,
    book: Mutex<Book>,
}

impl MetGate {
    pub fn new(dir: PathBuf, signed_in: fn() -> bool) -> Self {
        Self {
            dir,
            signed_in,
            book: Mutex::new(Book::default()),
        }
    }

    /// Where `agent` stands: the one place that decides it.
    pub fn standing(&self, agent: &str) -> Standing {
        self.book.lock_ok().standing(agent, self.signed_in)
    }

    /// Whether `agent` is there at all: it declares no `met_when`, or it has
    /// been met and an account is signed in. What every surface asks.
    pub fn present(&self, agent: &str) -> bool {
        self.standing(agent) == Standing::Here
    }

    /// Take the agents' declarations as they stand now, and pick up the latch
    /// each one already has on disk. A latch is never dropped: an agent that
    /// stops declaring is simply always present.
    pub fn declare(&self, declared: HashMap<String, MetWhen>) {
        let mut book = self.book.lock_ok();
        for id in declared.keys() {
            if !book.latched.contains_key(id) {
                if let Some(met) = read_latch(&self.dir, id) {
                    book.latched.insert(id.clone(), met);
                }
            }
        }
        book.declared = declared;
    }

    /// Take what a person may call the declaring agents.
    pub fn called(&self, names: HashMap<String, Vec<String>>) {
        self.book.lock_ok().names = names;
    }

    /// The agent `said` names, as said there, that is not here: a person hears of a companion before they meet one.
    pub fn absent_named_in(&self, said: &str) -> Option<String> {
        let said = said.to_lowercase();
        let book = self.book.lock_ok();
        let away = |id: &str| book.declared.contains_key(id) && book.standing(id, self.signed_in) != Standing::Here;
        let mut names = book.names.iter().filter(|(id, _)| away(id)).flat_map(|(_, names)| names);
        names.find(|name| says(&said, &name.to_lowercase())).cloned()
    }

    /// Test seam: `ids` declare a trigger and are unmet, whatever this
    /// machine has latched on disk.
    #[cfg(test)]
    pub(crate) fn declare_unmet(&self, ids: &[&str]) {
        let mut book = self.book.lock_ok();
        for id in ids {
            book.latched.remove(*id);
            book.declared.insert(id.to_string(), test_when());
        }
    }

    /// The declaring agents not yet met, with what they wait for.
    pub fn waiting(&self) -> Vec<(String, MetWhen)> {
        let book = self.book.lock_ok();
        let mut out: Vec<(String, MetWhen)> = book
            .declared
            .iter()
            .filter(|(id, _)| !book.latched.contains_key(*id))
            .map(|(id, w)| (id.clone(), w.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Latch `agent` as met. True when this call set it; false when it was
    /// already met (the first date and reason stand).
    pub fn latch(&self, agent: &str, reason: MetReason) -> bool {
        let mut book = self.book.lock_ok();
        if book.latched.contains_key(agent) {
            return false;
        }
        let (met, fresh) = write_latch(&self.dir, agent, reason);
        book.latched.insert(agent.to_string(), met);
        fresh
    }

    /// Every declaring agent, whether it is here and whether it is met (one
    /// that is met is still not here while no account is signed in). Sorted
    /// by id.
    pub fn status(&self) -> Vec<AgentMet> {
        let book = self.book.lock_ok();
        let mut out: Vec<AgentMet> = book
            .declared
            .keys()
            .map(|id| AgentMet {
                id: id.clone(),
                present: book.standing(id, self.signed_in) == Standing::Here,
                met: book.latched.get(id).cloned(),
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
}

/// Whether `said` has `name` in it, not as a piece of a longer Latin word ("her" in "where"). Chinese has no spaces to go by.
fn says(said: &str, name: &str) -> bool {
    let part_of_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    said.match_indices(name).any(|(at, _)| {
        let (before, after) = (&said[..at], &said[at + name.len()..]);
        !(part_of_word(before.chars().next_back()) || part_of_word(after.chars().next()))
    })
}

fn latch_file(dir: &Path, agent: &str) -> PathBuf {
    dir.join(format!("{agent}.json"))
}

/// The latch on disk, if the agent has one.
fn read_latch(dir: &Path, agent: &str) -> Option<Met> {
    let text = std::fs::read_to_string(latch_file(dir, agent)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write the latch unless one is already there. Returns what the file now
/// holds and whether this call wrote it. A write that fails still latches in
/// memory for this run — the next start sees the trigger or the history again.
fn write_latch(dir: &Path, agent: &str, reason: MetReason) -> (Met, bool) {
    if let Some(existing) = read_latch(dir, agent) {
        return (existing, false);
    }
    let met = Met {
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        reason,
    };
    let bytes = serde_json::to_vec_pretty(&met).unwrap_or_default();
    let written = std::fs::create_dir_all(dir)
        .and_then(|_| crate::state_fs::devices::write_atomic(&latch_file(dir, agent), &bytes));
    match written {
        Ok(()) => tracing::info!("[met] {agent} is met ({reason:?})"),
        Err(e) => tracing::warn!("[met] could not keep the latch for {agent}: {e}"),
    }
    (met, true)
}

/// Whether `agent` already has chat history with this person: a row it
/// spoke itself, in its own rolling sessions (`sess-<agent>-…`) or in any
/// session that seats it. Streams the candidates and stops at the first hit.
pub fn has_history(store: &SessionStore, agent: &str) -> bool {
    let Ok(mut sessions) = store.list_sessions() else {
        return false;
    };
    let own = format!("sess-{agent}-");
    let seats = |m: &crate::state_fs::sessions::SessionMeta| m.agents.iter().any(|a| a.id == agent);
    sessions.retain(|m| m.id.starts_with(&own) || seats(m));
    // Its own threads first: the likeliest hit, and the cheapest.
    sessions.sort_by_key(|m| !m.id.starts_with(&own));
    sessions.iter().any(|m| spoke_in(store, &m.id, agent))
}

fn spoke_in(store: &SessionStore, session_id: &str, agent: &str) -> bool {
    store.get_chat_history(session_id).is_ok_and(|rows| {
        rows.iter()
            .any(|r| r.from_id == agent && r.agent_id == agent && !r.is_observation)
    })
}

/// Whether the skill's declared state reads set. A skill that isn't
/// installed (yet) or keeps no folder reads unset.
async fn trigger_seen(skills: &dyn SkillRegistry, when: &MetWhen) -> bool {
    let Some(skill) = skills.get_skill(&when.skill).await else {
        return false;
    };
    skill
        .skill_dir
        .as_deref()
        .is_some_and(|dir| when.flag.is_set(dir))
}

impl AgentManager {
    /// Whether `agent` is there at all, as last seen. Synchronous.
    pub fn agent_present(&self, agent: &str) -> bool {
        self.met.present(agent)
    }

    /// Whether `agent` is there at all, reading its trigger now when it is
    /// still waiting — so a state a skill has just set counts at once.
    pub async fn agent_present_now(&self, agent: &str) -> bool {
        self.agent_standing_now(agent).await == Standing::Here
    }

    /// [`Self::agent_present_now`], saying why when it is not.
    pub async fn agent_standing_now(&self, agent: &str) -> Standing {
        let standing = self.met.standing(agent);
        if standing != Standing::Unmet {
            return standing;
        }
        let waiting = self.met.waiting();
        if let Some((_, when)) = waiting.iter().find(|(id, _)| id == agent) {
            if !trigger_seen(self.skills.as_ref(), when).await {
                return Standing::Unmet;
            }
            self.met.latch(agent, MetReason::Trigger);
        }
        self.met.standing(agent)
    }

    /// No turn of `agent` while no account is signed in here, by whatever
    /// door it came: asked where a turn gets its engine.
    pub(super) fn refuse_signed_out(&self, agent: &str) -> anyhow::Result<()> {
        if self.met.standing(agent) == Standing::SignedOut {
            anyhow::bail!("{agent} is not here: no linggen.dev account is signed in");
        }
        Ok(())
    }

    /// Read every agent's `met_when` from the specs installed now.
    pub async fn load_met_declarations(&self) {
        let Ok(specs) = self.agents.list(crate::paths::linggen_home()).await else {
            return;
        };
        let declaring = specs.iter().filter(|s| s.spec.met_when.is_some());
        let names = declaring.map(|s| (s.agent_id.clone(), s.mention_names().into_iter().map(String::from).collect()));
        self.met.called(names.collect());
        let declared = specs
            .into_iter()
            .filter_map(|s| s.spec.met_when.map(|w| (s.agent_id, w)))
            .collect();
        self.met.declare(declared);
    }

    /// Latch each waiting agent whose trigger now reads set. Returns the ids
    /// newly met.
    pub async fn check_met_triggers(&self) -> Vec<String> {
        let mut now_met = Vec::new();
        for (id, when) in self.met.waiting() {
            if trigger_seen(self.skills.as_ref(), &when).await
                && self.met.latch(&id, MetReason::Trigger)
            {
                now_met.push(id);
            }
        }
        now_met
    }

    /// Startup, before the server binds: read the declarations, then latch
    /// every waiting agent that already has history with this person (so an
    /// upgrade keeps her), then whatever the triggers already read set.
    pub async fn settle_met(&self) {
        self.load_met_declarations().await;
        for (id, _) in self.met.waiting() {
            if has_history(&self.global_sessions, &id) {
                self.met.latch(&id, MetReason::History);
            }
        }
        self.check_met_triggers().await;
    }
}

#[cfg(test)]
fn test_when() -> MetWhen {
    serde_norway::from_str("skill: game\nfile: data/state.json\npath: companion.joined\n").unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_fs::sessions::{ChatMsg, SessionMember, SessionMeta};

    fn when() -> MetWhen {
        serde_norway::from_str("skill: game\nfile: data/state.json\npath: companion.joined\n")
            .unwrap()
    }

    fn gate(dir: &Path, declares: &[&str]) -> MetGate {
        gate_of(dir, declares, || true)
    }

    fn gate_of(dir: &Path, declares: &[&str], signed_in: fn() -> bool) -> MetGate {
        let gate = MetGate::new(dir.to_path_buf(), signed_in);
        gate.declare(declares.iter().map(|id| (id.to_string(), when())).collect());
        gate
    }

    #[test]
    fn met_when_reads_as_one_map() {
        let w = when();
        assert_eq!(w.skill, "game");
        assert_eq!(w.flag.file, "data/state.json");
        assert_eq!(w.flag.path, "companion.joined");
        let spec: crate::engine::agent::record::AgentSpec = serde_norway::from_str(
            "name: her\ndescription: d\ntools: []\nmet_when: {skill: game, file: s.json, path: a.b}\n",
        )
        .unwrap();
        assert_eq!(spec.met_when.unwrap().flag.path, "a.b");
    }

    /// Declares nothing: always there. Declares it: there once met.
    #[test]
    fn an_agent_is_present_only_once_met_when_it_declares_so() {
        let dir = tempfile::tempdir().unwrap();
        let g = gate(dir.path(), &["her"]);
        assert!(g.present("ling"), "declares nothing: always there");
        assert!(!g.present("her"));
        assert!(g.latch("her", MetReason::Trigger));
        assert!(g.present("her"));
    }

    /// No account signed in: met or not, she is not here, and every reading
    /// of the gate says so. Signing in brings her back as she was; an agent
    /// that declares nothing never asks for an account.
    #[test]
    fn a_met_agent_is_here_only_while_an_account_is_signed_in() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static SIGNED_IN: AtomicBool = AtomicBool::new(true);
        let dir = tempfile::tempdir().unwrap();
        let g = gate_of(dir.path(), &["her", "stranger"], || {
            SIGNED_IN.load(Ordering::Relaxed)
        });
        g.latch("her", MetReason::Trigger);
        assert_eq!(g.standing("her"), Standing::Here);
        assert_eq!(g.standing("stranger"), Standing::Unmet);

        SIGNED_IN.store(false, Ordering::Relaxed);
        assert_eq!(g.standing("her"), Standing::SignedOut);
        assert_eq!(g.standing("stranger"), Standing::SignedOut);
        assert!(!g.present("her"));
        assert!(g.present("ling"));
        let her = g.status().remove(0);
        assert!(!her.present, "what the pages and the phone are told");
        assert!(her.met.is_some(), "still met: only away");
        assert!(read_latch(dir.path(), "her").is_some());

        SIGNED_IN.store(true, Ordering::Relaxed);
        assert!(g.present("her"));
    }

    /// Named by any of its names while it is not here, and never once it is.
    #[test]
    fn an_agent_not_here_is_known_by_the_names_a_person_says() {
        let dir = tempfile::tempdir().unwrap();
        let g = gate(dir.path(), &["her"]);
        let called = |id: &str, names: &[&str]| (id.to_string(), names.iter().map(|n| n.to_string()).collect());
        g.called([called("her", &["her", "银月", "Luna"]), called("ling", &["ling"])].into());
        assert_eq!(g.absent_named_in("银月在哪里？").as_deref(), Some("银月"));
        assert_eq!(g.absent_named_in("where is luna?").as_deref(), Some("Luna"));
        assert_eq!(g.absent_named_in("where is ling?"), None, "declares nothing: here");
        assert_eq!(g.absent_named_in("where is my phone?"), None, "\"her\" is not in \"where\"");
        g.latch("her", MetReason::Trigger);
        assert_eq!(g.absent_named_in("银月在哪里？"), None);
    }

    /// Set once: the first date and reason stand, on disk and in memory, and
    /// nothing the declaration or the files do afterwards clears it.
    #[test]
    fn the_latch_is_set_once_and_never_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let g = gate(dir.path(), &["her"]);
        assert!(g.latch("her", MetReason::Trigger));
        let first = read_latch(dir.path(), "her").unwrap();
        assert_eq!(first.reason, MetReason::Trigger);
        assert!(!g.latch("her", MetReason::History), "already met");
        assert_eq!(read_latch(dir.path(), "her").unwrap(), first);

        // Declared again, or no longer declared, or a new start: still met.
        g.declare([("her".to_string(), when())].into());
        assert!(g.present("her"));
        g.declare(HashMap::new());
        g.declare([("her".to_string(), when())].into());
        assert!(g.present("her"));
        let restarted = gate(dir.path(), &["her"]);
        assert!(restarted.present("her"), "the latch outlives the process");
        assert!(!restarted.latch("her", MetReason::History));
        assert!(restarted.waiting().is_empty());
        assert_eq!(restarted.status()[0].met.as_ref(), Some(&first));
    }

    #[test]
    fn a_waiting_agent_is_listed_with_what_it_waits_for() {
        let dir = tempfile::tempdir().unwrap();
        let g = gate(dir.path(), &["her"]);
        assert_eq!(g.waiting(), vec![("her".to_string(), when())]);
        let s = g.status();
        assert_eq!((s[0].id.as_str(), s[0].present), ("her", false));
        assert!(s[0].met.is_none());
    }

    fn state_json(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("data/state.json"), body).unwrap();
    }

    struct Skills(Option<crate::engine::skill::Skill>);
    #[async_trait::async_trait]
    impl crate::engine::skill::SkillRegistry for Skills {
        async fn get_skill(&self, name: &str) -> Option<crate::engine::skill::Skill> {
            self.0.clone().filter(|s| s.name == name)
        }
        async fn reload_one(&self, name: &str) -> Option<crate::engine::skill::Skill> {
            self.get_skill(name).await
        }
        async fn list_skills(&self) -> Vec<crate::engine::skill::Skill> {
            self.0.iter().cloned().collect()
        }
        async fn match_trigger(&self, _: &str) -> Option<(String, String)> {
            None
        }
        async fn list_metadata(&self) -> Vec<(String, String, bool)> {
            Vec::new()
        }
    }

    fn game(dir: &Path) -> crate::engine::skill::Skill {
        let mut skill = crate::extensions::skills::parse_skill_text(
            "---\nname: game\ndescription: d\n---\nBody.",
            crate::engine::skill::SkillSource::Global,
        )
        .unwrap();
        skill.skill_dir = Some(dir.to_path_buf());
        skill
    }

    async fn seen(skills: Skills) -> bool {
        trigger_seen(&skills, &when()).await
    }

    /// The trigger is the skill's own state read through its folder: unset
    /// until the value is set, unset when the skill isn't installed.
    #[tokio::test]
    async fn the_trigger_reads_the_skills_state() {
        let skill_dir = tempfile::tempdir().unwrap();
        assert!(!seen(Skills(None)).await, "no such skill: unset");
        assert!(!seen(Skills(Some(game(skill_dir.path())))).await, "no file");
        state_json(skill_dir.path(), r#"{"companion":{"joined":null}}"#);
        assert!(!seen(Skills(Some(game(skill_dir.path())))).await);
        state_json(skill_dir.path(), r#"{"companion":{"joined":"2026-10-09"}}"#);
        assert!(seen(Skills(Some(game(skill_dir.path())))).await);
    }

    fn row(from: &str, to: &str, observation: bool) -> ChatMsg {
        ChatMsg {
            run_id: None,
            agent_id: "her".into(),
            from_id: from.into(),
            to_id: to.into(),
            content: "hi".into(),
            timestamp: 1,
            is_observation: observation,
            client_id: None,
            failed: false,
            via: None,
            via_note: None,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        }
    }

    fn session(store: &SessionStore, id: &str, seated: &[&str], rows: &[ChatMsg]) {
        let mut meta = SessionMeta {
            runtime: Default::default(),
            parent_session_id: None,
            id: id.into(),
            title: id.into(),
            created_at: 1,
            updated_at: 1,
            skill: None,
            creator: "user".into(),
            agents: seated.iter().map(|a| SessionMember::new(a)).collect(),
            legacy: Default::default(),
            cwd: "/tmp".into(),
            project: None,
            project_name: None,
            mission_id: None,
            user_id: None,
            mac_account: None,
            compact_threshold: None,
            compact_focus: None,
            title_locked: false,
            withheld_tools: Vec::new(),
            model_fallback: None,
            effort: None,
            talk_mode: None,
            params: Default::default(),
        };
        meta.legacy = Default::default();
        store.add_session(&meta).unwrap();
        for r in rows {
            store.add_chat_message(id, r).unwrap();
        }
    }

    /// A line she spoke is history; what was only said to her, or her tool
    /// results, is not. Her own threads and any session that seats her count.
    #[test]
    fn history_is_a_line_the_agent_spoke() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_sessions_dir(dir.path().to_path_buf());
        assert!(!has_history(&store, "her"), "a fresh install: none");

        session(
            &store,
            "sess-her-2026-10-01",
            &[],
            &[row("user", "her", false), row("her", "user", true)],
        );
        session(
            &store,
            "sess-other",
            &["ling"],
            &[row("her", "user", false)],
        );
        assert!(
            !has_history(&store, "her"),
            "only said to her, or a tool result, or a thread she is not in"
        );

        session(
            &store,
            "sess-seated",
            &["ling", "her"],
            &[row("her", "user", false)],
        );
        assert!(
            has_history(&store, "her"),
            "spoke at a table that seats her"
        );
    }

    #[test]
    fn history_in_her_own_thread_counts() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_sessions_dir(dir.path().to_path_buf());
        session(
            &store,
            "sess-her-2026-10-02",
            &[],
            &[row("user", "her", false), row("her", "user", false)],
        );
        assert!(has_history(&store, "her"));
        assert!(!has_history(&store, "someone-else"));
    }
}
