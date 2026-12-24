//! A run's tool calls, for the chat's history. A turn's tool calls are
//! observation rows, which the history views leave out; this brings them back
//! on the rows the chat shows, each with the status it ended in — `done` or
//! `failed`, the words the live block's update uses — so a reload shows a
//! call as it looked live.
//!
//! - A run that spoke: each of its agent's spoken rows carries, in `tools`,
//!   the calls made since the agent's previous words. Live, those calls sat
//!   just above these words in the turn's bubble.
//! - A run that ended without a reply (an engine restart, a cancel): one row
//!   of its own (`"run": "interrupted"`, its calls in `tools`), placed after
//!   the run's last row, so the chat can show the work and say it stopped. A
//!   turn the user never saw open (a `[HIDDEN]` kickoff, which may end in
//!   silence) leaves no such row.
//! - A live talk's two sides write into one session at once (`ChatMsg::side`):
//!   each side's runs are read on their own, so the voice's rows never cut
//!   the text side's run, and a line said aloud answers only the voice's.
//! - A look beside a talk (`live_talk::watch`) has no kickoff row: its note
//!   is none, and its reply is held, so it may end in silence. Its calls
//!   with no words after them are its work, shown as done (`"run": "quiet"`),
//!   never as cut off. A text-side run is read as a look when what came
//!   since the text side's last opening row was the voice's ([`Kickoffs`]).
//! - The last run of a session still running is the live turn: its row says
//!   `"run": "running"`, a call not yet back is `running`, so a page loaded
//!   mid-run shows the work so far (a reload replays no live events).
//!
//! A call's status is its result row's: failed when the row says so
//! (`ChatMsg::failed`, saved since 2026-10-06) or, on an older row, when its
//! text is the engine's error or refusal form. A call whose result never came
//! back never ended: failed.

use super::restored_tools::{cut_args, tool_row, ToolRow};
use crate::engine::side::Side;
use crate::engine::tool_render::tool_call_status;
use crate::state_fs::sessions::ChatMsg;
use serde_json::{json, Value};
use std::collections::HashMap;

/// One call of a run: the tool, its (cut) arguments, and its result —
/// `Some(failed)` once its row came back.
#[derive(Debug, PartialEq)]
pub(crate) struct RunCall {
    pub tool: String,
    pub args: Value,
    pub result: Option<bool>,
    /// The card its result put beside the words (`ChatMsg::card`).
    pub card: Option<crate::engine::tool_card::ToolCard>,
}

impl RunCall {
    /// A call with no result never ended: failed.
    pub(crate) fn failed(&self) -> bool {
        self.result.unwrap_or(true)
    }

    /// The call as a history row carries it. In a run still going, a call
    /// whose result has not come back is running, not failed.
    fn json(&self, live: bool) -> Value {
        let status = match (self.result, live) {
            (None, true) => "running",
            _ => tool_call_status(self.failed()),
        };
        let mut call = json!({
            "tool": self.tool,
            "args": serde_json::to_string(&self.args).unwrap_or_default(),
            "status": status,
        });
        if let Some(card) = &self.card {
            call["card"] = json!(card);
        }
        call
    }
}

/// The calls, as a row's `tools`.
fn calls_json(calls: &[RunCall], live: bool) -> Value {
    Value::Array(calls.iter().map(|c| c.json(live)).collect())
}

/// A spoken row's header, with the run that wrote it (`run_id`, when the
/// row has one) and the calls made before it (`tools`) if any.
pub(crate) fn with_tools(mut meta: Value, run_id: Option<&str>, calls: &[RunCall]) -> Value {
    let Some(m) = meta.as_object_mut() else {
        return meta;
    };
    if let Some(run_id) = run_id {
        m.insert("run_id".into(), run_id.into());
    }
    if !calls.is_empty() {
        m.insert("tools".into(), calls_json(calls, false));
    }
    meta
}

/// How a result row saved before the `failed` flag (2026-10-06) opens when
/// the call failed or was refused: the engine's error forms, then each
/// refusal `refuse_saved` wrote (prompts/system-reminder.toml and the
/// restriction gates in engine/tool_exec.rs).
const LEGACY_FAILED_OPENINGS: &[&str] = &[
    "tool_error:",
    "tool_not_allowed:",
    "Tool execution failed for tool=",
    "Tool execution blocked for safety:",
    "Permission denied by user",
    "Permission prompt timed out.",
    "Bash command not allowed by this mission's permission tier.",
];

/// Refusals whose opening names the tool or skill: `Tool 'X' is not …`,
/// `Skill 'X' is not available to consumers.`
fn legacy_named_refusal(text: &str) -> bool {
    let named = |prefix: &str, rest: &[&str]| {
        text.strip_prefix(prefix)
            .and_then(|t| t.split_once("' "))
            .is_some_and(|(_, tail)| rest.iter().any(|r| tail.starts_with(r)))
    };
    named(
        "Tool '",
        &["is not allowed for this agent.", "is not available."],
    ) || named("Skill '", &["is not available to consumers."])
}

/// Did the call this result row answers fail? The row's flag; on a row saved
/// before the flag, its text in the engine's error or refusal form. A row of
/// a run (`run_id`, on every row since 2026-10-22) was written with the flag,
/// so its flag is the whole answer: an unset one means it succeeded.
fn result_failed(m: &ChatMsg, text: &str) -> bool {
    if m.failed || m.run_id.is_some() {
        return m.failed;
    }
    LEGACY_FAILED_OPENINGS.iter().any(|o| text.starts_with(o)) || legacy_named_refusal(text)
}

/// A run's calls with no reply after them.
#[derive(Debug, PartialEq)]
pub(crate) struct UnansweredRun {
    /// Index of the run's last row in the history; the run's row goes after it.
    pub after: usize,
    pub agent: String,
    pub to: String,
    /// Timestamp of the run's first call — where it sorts in the chat.
    pub started: u64,
    pub ended: u64,
    pub calls: Vec<RunCall>,
    /// The run, from its rows (`ChatMsg::run_id`); none on older rows.
    pub run_id: Option<String>,
    /// Still in flight: the live turn, as far as its rows go. A page loaded
    /// mid-run shows its calls so far; the run's live bubble takes over by
    /// `run_id` once its next event arrives.
    pub live: bool,
    /// The person's message joined the run here and it went on (`fold.rs`):
    /// these calls are its work so far, not a run cut off.
    pub continued: bool,
    /// A look beside a live talk: no row opened it, and with no words after
    /// its calls it ended in silence, not cut off ([`Kickoff::Beside`]).
    pub beside: bool,
}

impl UnansweredRun {
    /// The row's header, shaped like every other history row's, plus the run.
    pub(crate) fn meta(&self) -> Value {
        let mut meta = json!({
            "type": "message",
            "id": format!("run-{}", self.started),
            "from": self.agent,
            "to": self.to,
            "ts": self.started,
            "ended": self.ended,
            "task_id": null,
            "run": self.state(),
            "tools": calls_json(&self.calls, self.live),
        });
        if let Some(run_id) = &self.run_id {
            meta["run_id"] = run_id.as_str().into();
        }
        meta
    }
}

impl UnansweredRun {
    /// What the row says of the run: still going, gone on past a message,
    /// a look that ended in silence, or cut off.
    fn state(&self) -> &'static str {
        if self.live {
            "running"
        } else if self.continued {
            "continued"
        } else if self.beside {
            "quiet"
        } else {
            "interrupted"
        }
    }
}

/// Every run's calls in a history.
#[derive(Debug, Default)]
pub(crate) struct RunCalls {
    /// A spoken row's index → the calls its agent made since its last words.
    pub answered: HashMap<usize, Vec<RunCall>>,
    pub unanswered: Vec<UnansweredRun>,
}

/// What opened a run: a row the person saw, a hidden kickoff (`[HIDDEN]`,
/// which may end in silence and leaves no trace), or no row at all (a look
/// beside a live talk).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kickoff {
    Shown,
    Hidden,
    Beside,
}

/// What opens the text side's next run, read row by row: the kind of its
/// last opening row, and whether the voice spoke or called since that row
/// opened a run. A look's note is no row, and a person's spoken line (or
/// the voice's ask) is what starts it (`live_talk::watch`): a text-side run
/// that opens after the voice's rows, with no text-side row of its own, is
/// a look.
#[derive(Debug, Clone, Copy)]
struct Kickoffs {
    /// The last text-side opening row's kind; it holds for the runs of its
    /// turn (a kickoff's next item has no row of its own).
    last: Kickoff,
    /// That row has opened no run yet.
    unread: bool,
    /// The voice's rows came after it opened one.
    voice_since: bool,
}

impl Kickoffs {
    fn new() -> Self {
        Self {
            last: Kickoff::Shown,
            unread: false,
            voice_since: false,
        }
    }

    /// A row that opens a text-side turn: a person's, or one addressed to
    /// an agent by another.
    fn opened(&mut self, hidden: bool) {
        self.last = if hidden {
            Kickoff::Hidden
        } else {
            Kickoff::Shown
        };
        (self.unread, self.voice_since) = (true, false);
    }

    /// A row of the voice's.
    fn voice(&mut self) {
        if !self.unread {
            self.voice_since = true;
        }
    }

    /// A text-side run opens: what opened it.
    fn take(&mut self) -> Kickoff {
        let kickoff = if self.voice_since {
            Kickoff::Beside
        } else {
            self.last
        };
        (self.unread, self.voice_since) = (false, false);
        kickoff
    }
}

/// The run being read: its calls so far, and what opened it.
struct Open {
    run: UnansweredRun,
    kickoff: Kickoff,
}

impl Open {
    fn new(i: usize, m: &ChatMsg, kickoff: Kickoff) -> Self {
        Open {
            run: UnansweredRun {
                after: i,
                agent: m.from_id.clone(),
                to: m.to_id.clone(),
                started: m.timestamp,
                ended: m.timestamp,
                calls: Vec::new(),
                run_id: m.run_id.clone(),
                live: false,
                continued: false,
                beside: kickoff == Kickoff::Beside,
            },
            kickoff,
        }
    }

    /// A row of the run: it ends no earlier than this.
    fn reach(&mut self, i: usize, m: &ChatMsg) {
        self.run.after = i;
        self.run.ended = m.timestamp;
    }

    /// A result row: it answers the first call of that name still waiting.
    fn result(&mut self, i: usize, m: &ChatMsg) {
        let Some(ToolRow::Result { name, text }) = tool_row(m, &self.run.agent) else {
            return;
        };
        let waiting = self
            .run
            .calls
            .iter_mut()
            .find(|c| c.result.is_none() && c.tool == name);
        if let Some(c) = waiting {
            c.result = Some(result_failed(m, &text));
            c.card = m.card.clone();
        }
        self.reach(i, m);
    }
}

/// A call row continues the open run: the same agent, and — when both carry
/// one — the same run. Rows before `run_id` was saved go by agent alone.
fn same_run(run: &UnansweredRun, m: &ChatMsg) -> bool {
    if run.agent != m.from_id {
        return false;
    }
    match (&run.run_id, &m.run_id) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// A row that opens a turn of the text side: a person's (or the engine's
/// prompt in their place), or the engine's notice to an agent (a task's end).
fn opens_a_turn(m: &ChatMsg) -> bool {
    use crate::state_fs::RowAuthor;
    let to_an_agent = matches!(RowAuthor::of(&m.to_id), RowAuthor::Agent(_));
    m.author().is_person() || (m.author() == RowAuthor::System && to_an_agent)
}

/// The run `open` held is over with no words after it: its row, unless a
/// hidden kickoff opened it.
fn close(open: Option<Open>, out: &mut RunCalls) {
    if let Some(o) = open {
        if o.kickoff != Kickoff::Hidden {
            out.unanswered.push(o.run);
        }
    }
}

/// Every run's calls in `history`. `running`: the session has a run in
/// flight, so its last run on each side is still live, not cut off.
pub(crate) fn run_calls(history: &[ChatMsg], running: bool) -> RunCalls {
    let mut out = RunCalls::default();
    // Each side's open run: the text side's and the voice's, read apart.
    let mut open: HashMap<Side, Open> = HashMap::new();
    let mut kickoffs = Kickoffs::new();

    for (i, m) in history.iter().enumerate() {
        let side = m.side();
        let text = side == Side::Text;
        if !text {
            kickoffs.voice();
        }
        if m.is_observation {
            match tool_row(m, &m.from_id) {
                Some(ToolRow::Call { name, args }) => {
                    if open.get(&side).is_some_and(|o| !same_run(&o.run, m)) {
                        close(open.remove(&side), &mut out);
                    }
                    // The voice's runs open with its talk: only the text
                    // side's are told apart by what opened them.
                    let o = open.entry(side).or_insert_with(|| {
                        let kickoff = if text {
                            kickoffs.take()
                        } else {
                            Kickoff::Shown
                        };
                        Open::new(i, m, kickoff)
                    });
                    o.run.calls.push(RunCall {
                        tool: name,
                        args: cut_args(args),
                        result: None,
                        card: None,
                    });
                    o.reach(i, m);
                }
                _ => {
                    if let Some(o) = open.get_mut(&side) {
                        o.result(i, m);
                    }
                }
            }
            continue;
        }
        // A spoken row: its side's run's own words answer it (and carry its
        // calls); a new turn's opener on that side (the user, or another
        // agent addressing it) means it never did.
        if text && opens_a_turn(m) {
            let hidden = crate::server::resident::is_engine_prompt(&m.from_id, &m.content);
            kickoffs.opened(hidden);
        }
        let Some(agent) = open.get(&side).map(|o| o.run.agent.clone()) else {
            continue;
        };
        if m.from_id == agent {
            let calls = open.remove(&side).map(|o| o.run.calls).unwrap_or_default();
            out.answered.insert(i, calls);
        } else if m.author().is_person() || m.to_id == agent {
            // A message the run took in mid-turn: the same run has rows
            // after it, so it went on rather than stopping here.
            if let Some(o) = open.get_mut(&side) {
                o.run.continued = o.run.run_id.as_ref().is_some_and(|run| {
                    history[i + 1..]
                        .iter()
                        .any(|r| r.run_id.as_ref() == Some(run))
                });
            }
            close(open.remove(&side), &mut out);
        }
    }
    for (_, mut o) in open {
        o.run.live = running;
        close(Some(o), &mut out);
    }
    // Each side closes its runs in its own order: the rows go by where each run ends.
    out.unanswered.sort_by_key(|run| run.after);
    out
}

/// The history as a view maps it (`row`, given each row and the calls made
/// before it; it may drop a row), with each unanswered run's row (`run_row`)
/// placed after the run's last row.
pub(crate) fn with_run_calls<T>(
    history: Vec<ChatMsg>,
    running: bool,
    mut row: impl FnMut(ChatMsg, &[RunCall]) -> Option<T>,
    mut run_row: impl FnMut(&UnansweredRun) -> T,
) -> Vec<T> {
    let RunCalls {
        mut answered,
        unanswered,
    } = run_calls(&history, running);
    let mut runs = unanswered.iter().peekable();
    let mut out = Vec::with_capacity(history.len() + unanswered.len());
    for (i, m) in history.into_iter().enumerate() {
        let calls = answered.remove(&i).unwrap_or_default();
        out.extend(row(m, &calls));
        while let Some(run) = runs.next_if(|r| r.after == i) {
            out.push(run_row(run));
        }
    }
    out
}

/// Is a top-level run of this session in flight?
pub(crate) async fn session_running(
    manager: &crate::engine::agent::AgentManager,
    session_id: &str,
) -> bool {
    manager
        .list_agent_runs(&std::path::PathBuf::new(), Some(session_id))
        .await
        .map(|runs| {
            runs.iter().any(|r| {
                r.parent_run_id.is_none()
                    && r.status == crate::engine::agent::AgentRunStatus::Running
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(from: &str, to: &str, content: &str, obs: bool, ts: u64) -> ChatMsg {
        ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "ling".into(),
            from_id: from.into(),
            to_id: to.into(),
            content: content.into(),
            timestamp: ts,
            is_observation: obs,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        }
    }
    fn user(text: &str, ts: u64) -> ChatMsg {
        row("user", "ling", text, false, ts)
    }
    fn reply(text: &str, ts: u64) -> ChatMsg {
        row("ling", "user", text, false, ts)
    }
    fn call(name: &str, ts: u64) -> ChatMsg {
        let c = format!(r#"{{"type":"tool","tool":"{name}","args":{{"q":"x"}}}}"#);
        row("ling", "user", &c, true, ts)
    }
    fn result(name: &str, ts: u64) -> ChatMsg {
        row("system", "ling", &format!("Tool {name}: ok"), true, ts)
    }
    /// A failed call's result row, as saved since the row carries the flag.
    fn failed(name: &str, text: &str, ts: u64) -> ChatMsg {
        ChatMsg {
            run_id: None,
            failed: true,
            ..row("system", "ling", &format!("Tool {name}: {text}"), true, ts)
        }
    }
    fn of_run(m: ChatMsg, run: &str) -> ChatMsg {
        ChatMsg {
            run_id: Some(run.into()),
            ..m
        }
    }
    fn unanswered_runs(h: &[ChatMsg], running: bool) -> Vec<UnansweredRun> {
        run_calls(h, running).unanswered
    }
    /// Each call's tool and the status a row carries for it.
    fn statuses(tools: &Value) -> Vec<(String, String)> {
        tools
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| {
                (
                    t["tool"].as_str().unwrap_or_default().to_string(),
                    t["status"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    /// A card kept on the result's row rides the call it stood under.
    #[test]
    fn a_calls_card_comes_back_with_it() {
        let card: crate::engine::tool_card::ToolCard = serde_json::from_value(json!({
            "app": "ledger", "view": null, "title": "Dec",
            "body": { "kind": "figures", "groups": [{ "figures": [{ "label": "Spent", "amount": "$1" }] }] },
        }))
        .unwrap();
        let with_card = ChatMsg { card: Some(card.clone()), ..result("Month", 3) };
        let line = serde_json::to_string(&with_card).unwrap();
        let read: ChatMsg = serde_json::from_str(&line).unwrap();
        let h = vec![user("how much?", 1), call("Look", 2), call("Month", 2), result("Look", 3), read, reply("A dollar.", 4)];
        let meta = with_tools(json!({}), None, &run_calls(&h, false).answered[&5]);
        assert_eq!(meta["tools"][0].get("card"), None);
        assert_eq!(meta["tools"][1]["card"], json!(card));
    }

    #[test]
    fn a_run_cut_off_before_its_reply_comes_back_with_its_calls() {
        let h = vec![
            user("Write this week's report.", 1),
            row(
                "system",
                "ling",
                "Starting autonomous loop for task: x",
                true,
                1,
            ),
            call("WeeklyScan", 2),
            result("WeeklyScan", 3),
            call("WebSearch", 4),
            result("WebSearch", 5),
            call("SaveWeekly", 6),
        ];
        let runs = unanswered_runs(&h, false);
        assert_eq!(runs.len(), 1);
        let r = &runs[0];
        assert_eq!((r.after, r.started, r.ended), (6, 2, 6));
        assert_eq!(r.agent, "ling");
        let calls: Vec<(&str, bool)> = r
            .calls
            .iter()
            .map(|c| (c.tool.as_str(), c.failed()))
            .collect();
        assert_eq!(
            calls,
            [
                ("WeeklyScan", false),
                ("WebSearch", false),
                ("SaveWeekly", true)
            ]
        );
        assert_eq!(r.meta()["run"], "interrupted");
        assert_eq!(r.meta()["tools"][2]["status"], "failed", "it never ended");
        assert_eq!(r.meta()["tools"][0]["args"], r#"{"q":"x"}"#);
    }

    #[test]
    fn a_page_loaded_mid_run_sees_the_live_runs_calls_so_far() {
        let h = vec![
            user("Fix the build.", 1),
            of_run(call("Read", 2), "r1"),
            of_run(result("Read", 3), "r1"),
            of_run(call("Bash", 4), "r1"),
        ];
        let runs = unanswered_runs(&h, true);
        assert_eq!(runs.len(), 1);
        let meta = runs[0].meta();
        assert_eq!(meta["run"], "running");
        assert_eq!(meta["run_id"], "r1");
        assert_eq!(
            statuses(&meta["tools"]),
            [
                ("Read".into(), "done".into()),
                ("Bash".into(), "running".into())
            ]
        );
        // Once it is over, the same rows read as a run cut off.
        assert_eq!(unanswered_runs(&h, false)[0].meta()["run"], "interrupted");
    }

    #[test]
    fn an_answered_runs_calls_ride_on_its_words() {
        let h = vec![
            user("q", 1),
            call("Read", 2),
            result("Read", 3),
            reply("Reading on.", 4),
            call("Write", 5),
            failed("Write", "Permission denied by user: Write on 'a.txt'.", 6),
            reply("Left it.", 7),
        ];
        let rc = run_calls(&h, false);
        assert!(rc.unanswered.is_empty());
        assert_eq!(rc.answered.len(), 2);
        let tools = |i: usize| statuses(&with_tools(json!({}), None, &rc.answered[&i])["tools"]);
        assert_eq!(tools(3), [("Read".to_string(), "done".to_string())]);
        assert_eq!(tools(6), [("Write".to_string(), "failed".to_string())]);
        assert!(
            with_tools(json!({"from": "ling"}), None, &[])
                .get("tools")
                .is_none(),
            "a row with no calls before it carries none"
        );
    }

    #[test]
    fn a_stopped_call_is_failed() {
        // Cancelled mid-call: the result row says so; no reply follows.
        let h = vec![
            user("Wait a while.", 1),
            call("Bash", 2),
            failed("Bash", "tool_error: tool=Bash error=run cancelled", 3),
        ];
        let runs = unanswered_runs(&h, false);
        assert_eq!(
            statuses(&runs[0].meta()["tools"]),
            [("Bash".to_string(), "failed".to_string())]
        );
    }

    #[test]
    fn a_row_saved_before_the_flag_reads_its_text() {
        let old = |text: &str| row("system", "ling", &format!("Tool Bash: {text}"), true, 3);
        for (text, status) in [
            ("tool_error: tool=Bash error=run cancelled", "failed"),
            ("tool_not_allowed: tool=Bash reason=pet_scoped", "failed"),
            ("Tool execution failed for tool='Bash'. Error: boom.", "failed"),
            ("Tool execution blocked for safety: tool_error: tool=Bash error=precondition_failed", "failed"),
            ("Permission denied by user: Bash on 'rm -rf x'.\nThe user has denied this action.", "failed"),
            ("Permission denied by user for Bash 'ls'. User says: no", "failed"),
            ("Permission prompt timed out. Stopping.", "failed"),
            ("Bash command not allowed by this mission's permission tier. Allowed: git", "failed"),
            ("Tool 'Bash' is not allowed for this agent. Use one of [Read].", "failed"),
            ("Tool 'Bash' is not available. Allowed: Read", "failed"),
            ("Skill 'cfo' is not available to consumers.", "failed"),
            ("Bash output (exit_code: Some(0)):", "done"),
            ("Tool 'Bash' answered: fine", "done"),
        ] {
            let h = vec![user("q", 1), call("Bash", 2), old(text)];
            let runs = unanswered_runs(&h, false);
            assert_eq!(runs[0].meta()["tools"][0]["status"], status, "{text}");
        }
    }

    /// A row of a run (`run_id`, written since the flag) carries its own
    /// mark: a success whose text happens to open like an old refusal stays
    /// done; the text test is only for rows from before the flag.
    #[test]
    fn a_marked_row_is_read_by_its_mark_not_its_text() {
        let ok = |text: &str| {
            of_run(
                row("system", "ling", &format!("Tool Bash: {text}"), true, 3),
                "r1",
            )
        };
        for text in [
            "Permission denied by user",
            "tool_error: in the file it read",
        ] {
            let h = vec![user("q", 1), of_run(call("Bash", 2), "r1"), ok(text)];
            let runs = unanswered_runs(&h, false);
            assert_eq!(runs[0].meta()["tools"][0]["status"], "done", "{text}");
        }
        let refused = ChatMsg {
            failed: true,
            ..ok("Permission denied by user")
        };
        let h = vec![user("q", 1), of_run(call("Bash", 2), "r1"), refused];
        assert_eq!(
            unanswered_runs(&h, false)[0].meta()["tools"][0]["status"],
            "failed"
        );
    }

    #[test]
    fn calls_after_the_last_words_with_no_reply_are_unanswered() {
        let h = vec![
            user("q", 1),
            reply("Let me look.", 2),
            call("Read", 3),
            result("Read", 4),
        ];
        let runs = unanswered_runs(&h, false);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].after, 3);
    }

    #[test]
    fn a_live_run_is_not_cut_off_but_an_earlier_one_is() {
        let h = vec![user("a", 1), call("Read", 2), user("b", 3), call("Grep", 4)];
        let runs = unanswered_runs(&h, true);
        let kinds: Vec<(String, Value)> = runs
            .iter()
            .map(|r| (r.calls[0].tool.clone(), r.meta()["run"].clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("Read".into(), json!("interrupted")),
                ("Grep".into(), json!("running"))
            ],
            "the first run never replied; the second is live"
        );
        assert_eq!(unanswered_runs(&h, false).len(), 2);
    }

    #[test]
    fn a_hidden_kickoff_leaves_no_trace() {
        // It may end in SILENT: silence leaves nothing in the chat.
        let h = vec![
            user("[HIDDEN] a moment", 1),
            call("Read", 2),
            result("Read", 3),
        ];
        assert!(unanswered_runs(&h, false).is_empty());
    }

    #[test]
    fn the_run_row_lands_after_the_runs_last_row() {
        let h = vec![
            user("q", 1),
            call("Read", 2),
            result("Read", 3),
            user("again", 4),
        ];
        let rows = with_run_calls(
            h,
            false,
            |m, _| (!m.is_observation).then_some(m.content),
            |r| format!("run:{}", r.calls.len()),
        );
        assert_eq!(rows, ["q", "run:1", "again"]);
    }

    /// A message the person sent mid-turn joined the run, which went on:
    /// the calls before it are the run's work so far, not a run cut off.
    #[test]
    fn calls_before_a_message_the_run_took_in_are_continued() {
        let h = vec![
            user("Glob five patterns.", 1),
            of_run(call("Glob", 2), "r1"),
            of_run(result("Glob", 3), "r1"),
            user("Answer in Chinese.", 4),
            of_run(call("Glob", 5), "r1"),
            of_run(result("Glob", 6), "r1"),
            of_run(reply("五次都没有文件。", 7), "r1"),
        ];
        let rc = run_calls(&h, false);
        assert_eq!(rc.unanswered.len(), 1);
        assert_eq!(rc.unanswered[0].meta()["run"], "continued");
        assert_eq!(
            rc.answered[&6].len(),
            1,
            "the reply carries the calls after the message"
        );

        // The same run with nothing after the message did stop there.
        let cut = run_calls(&h[..4], false);
        assert_eq!(cut.unanswered[0].meta()["run"], "interrupted");
    }

    /// Two runs of one agent back to back, the first stopped with no reply
    /// and no message between (a kickoff's next item): each is its own run,
    /// told apart by its rows' `run_id`, and its row carries that id.
    #[test]
    fn runs_with_ids_are_told_apart_by_id() {
        let h = vec![
            user("Draw it.", 1),
            of_run(call("Bash", 2), "r1"),
            of_run(call("Bash", 5), "r2"),
            of_run(result("Bash", 6), "r2"),
            of_run(reply("Drawn.", 7), "r2"),
        ];
        let rc = run_calls(&h, false);
        let cut: Vec<_> = rc.unanswered.iter().map(|r| r.run_id.clone()).collect();
        assert_eq!(cut, vec![Some("r1".to_string())]);
        assert_eq!(rc.unanswered[0].meta()["run_id"], "r1");
        assert_eq!(
            rc.answered[&4].len(),
            1,
            "r2's reply carries r2's call alone"
        );
    }

    /// A row of the voice's side of a live talk.
    fn aloud(m: ChatMsg) -> ChatMsg {
        ChatMsg {
            side: Side::Voice.on_row(),
            ..m
        }
    }

    /// His Mac talk of 2026-12-11 (talk-0b6b88ba419a-2, rows 68-96): the
    /// voice's run and the text side's looks write into one session at once,
    /// and each look ends without words of its own (SILENT, or empty) after
    /// its `tell_voice`. Every look completed; none may read as cut off
    /// (已中断), the voice's words carry only the voice's calls, and a look's
    /// kept reply carries its own.
    #[test]
    fn looks_beside_a_talk_are_never_cut_off_by_the_voices_rows() {
        let v = |m: ChatMsg| aloud(of_run(m, "v"));
        let h = vec![
            aloud(user("能听见吗？", 1)),
            v(reply("听得见。", 2)),
            of_run(call("tell_voice", 3), "l5"),
            of_run(result("tell_voice", 3), "l5"),
            of_run(reply("能听见。", 4), "l5"),
            v(call("text_side", 5)),
            v(result("text_side", 5)),
            aloud(user("你可以去CF里查。", 6)),
            of_run(call("find_tools", 7), "l6"),
            of_run(result("find_tools", 7), "l6"),
            v(reply("好，我去 cfo 里查。", 8)),
            of_run(call("tell_voice", 9), "l6"),
            of_run(result("tell_voice", 9), "l6"),
            v(call("text_side", 10)),
            v(result("text_side", 10)),
            v(reply("查了。", 11)),
            aloud(user("看得到投资吗？", 12)),
            of_run(call("AppTool", 13), "l7"),
            of_run(result("AppTool", 13), "l7"),
            of_run(call("tell_voice", 14), "l7"),
            of_run(result("tell_voice", 14), "l7"),
            v(call("text_side", 15)),
            v(result("text_side", 15)),
            v(reply("看不到。", 16)),
            aloud(user("你确认一下再说。", 17)),
        ];
        let rc = run_calls(&h, false);
        let states: Vec<(Option<String>, Value)> = rc
            .unanswered
            .iter()
            .map(|r| (r.run_id.clone(), r.meta()["run"].clone()))
            .collect();
        assert!(
            states.iter().all(|(_, state)| state != "interrupted"),
            "nothing completed reads as 已中断: {states:?}"
        );
        let looks: Vec<_> = states
            .iter()
            .filter(|(run, _)| run.as_deref() != Some("v"))
            .cloned()
            .collect();
        assert_eq!(
            looks,
            [
                (Some("l6".into()), json!("quiet")),
                (Some("l7".into()), json!("quiet"))
            ],
            "a look that ended in silence shows its work, as done"
        );
        let tools = |i: usize| -> Vec<String> {
            rc.answered
                .get(&i)
                .into_iter()
                .flatten()
                .map(|c| c.tool.clone())
                .collect()
        };
        assert_eq!(
            tools(4),
            ["tell_voice"],
            "a look's reply carries its own calls"
        );
        assert!(
            tools(10).is_empty(),
            "her spoken words never take the look's calls"
        );
        assert_eq!(tools(15), ["text_side"]);
        let l6 = rc
            .unanswered
            .iter()
            .find(|r| r.run_id.as_deref() == Some("l6"))
            .unwrap();
        assert_eq!(
            l6.calls.len(),
            2,
            "one look is one row: find_tools and tell_voice"
        );
        let order: Vec<usize> = rc.unanswered.iter().map(|r| r.after).collect();
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "rows in the order they end"
        );
    }

    /// Beside a talk, a turn the person typed is still theirs: cut off
    /// before its reply, it reads as cut off.
    #[test]
    fn a_typed_turn_beside_a_talk_cut_off_is_still_cut_off() {
        let h = vec![
            aloud(user("Let's talk.", 1)),
            user("Fix the build.", 2),
            aloud(of_run(reply("Your text side is on it.", 3), "v")),
            of_run(call("Bash", 4), "t1"),
            of_run(result("Bash", 5), "t1"),
        ];
        let runs = unanswered_runs(&h, false);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].meta()["run"], "interrupted");
    }
}
