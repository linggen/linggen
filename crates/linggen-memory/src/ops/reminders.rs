//! Every sentence memory says to an agent outside a tool's own text: the tier
//! rule, the capture nudge said every turn, the recall's line format and its
//! notes, and the open-task words of a session's start. One wording for every
//! host — Claude Code, Codex, Antigravity and Linggen's own agents — kept
//! here and nowhere else (Hanli 2026-12-11: the wording lives in the engine,
//! not in files beside the hooks). The hooks print what an answer carries;
//! the engine's prompt takes these constants (`ling_mem::reminders`).
//!
//! The `recall` verb (`memory_upkeep op=recall`) is where a turn's recall is
//! rendered: the rows of a search, then the notes, then the next todo (at work
//! in a folder) or the tasks whose day is near (in Ling's own talk).

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::bars::says_enough;
use crate::memory::AccountScope;
use crate::memory::Memory as Row;
use crate::ops::memory::dto::SearchRequest;
use serde::Deserialize;
use serde_json::{json, Value};

/// What is noted by day (`doc/memory-spec.md` § "By day: what is noted";
/// Hanli 2026-12-23: 「小事儿也都记下来」 · 「安全的做法是多记, 但不记成流水账」). THE one
/// place that decides it. Said every turn ([`CAPTURE_REMINDER`]) and by
/// `memory_add`'s own description, for a host with no such reminder. The texts
/// that save by their own words (`agents/ling.md`, the scan in
/// `agents/memory.md`, the plugin's runbooks) carry it word for word, held by
/// the engine's repo check `the_note_rule_is_one_text`.
#[macro_export]
macro_rules! note_rule {
    () => {
        concat!(
            "Ask of each remark, half a sentence inside a work request too: where else could this be read in a year? Nowhere → note it, small things and unsure ones too: what they did, missed, plan, buy, like or not, the people around them, what was agreed with a client or pupil; a thing or trip they have you look up is one they want: note it too. With day, names, amounts (type=fact, from=user, global:true, no status: a task is a row of its own). In code, git, a document or an app → no note. Why it was decided, what failed and how they like to work stand in no code: note them. Asked not to bring a thing up → note it with tier=core: \"Do not bring up X unless they do\". ",
            $crate::life_event_rule!()
        )
    };
}

/// [`note_rule!`], the same words.
pub const NOTE_RULE: &str = crate::note_rule!();

/// An event that changes the person's year is no passing status: it is kept,
/// and what is needed about it later is when, where and why. THE one place
/// that says so. It is the large end of [`note_rule!`], so every surface that
/// says that rule says it. The texts that judge or save by their own words (the
/// dream's bar in `agents/memory.md`, `agents/ling.md`, the plugin's runbooks)
/// carry this sentence word for word, held by the engine's repo check
/// `the_life_event_rule_is_one_sentence`; the phone's (`memory_rows.dart`)
/// is held to its copy of `agents/ling.md` by a test there.
#[macro_export]
macro_rules! life_event_rule {
    () => {
        "A life event (a move, job, birth, marriage, illness) lasts too: its own row, with date, places and reason."
    };
}

/// [`life_event_rule!`], the same words.
pub const LIFE_EVENT_RULE: &str = crate::life_event_rule!();

/// The tier rule as a literal, for the texts built with `concat!` (memory's
/// server text, `memory_add`'s `tier`, the engine's door text). [`TIER_RULE`]
/// is the same words.
#[macro_export]
macro_rules! tier_rule {
    () => {
        concat!(
            "Save with no tier (episodic): the nightly dream decides what lasts. Plans, prices, go-aheads and progress stay episodic, even in the user's words. ",
            "Only \"remember this\" or a stated standing rule goes straight to semantic or core, with user_directed:true."
        )
    };
}

/// Where a row goes when it is saved: every surface that says it says these
/// words.
pub const TIER_RULE: &str = crate::tier_rule!();

/// Said after every turn's recall, rows or none: note what is to be noted.
pub const CAPTURE_REMINDER: &str = concat!(
    "Memory comes first: call memory_add for what this message tells of them, their day or their reasons, then answer or start the work. ",
    crate::note_rule!(),
    " ",
    crate::tier_rule!(),
    " Write dates, not \"yesterday\". Nothing to note? Say nothing of it."
);

/// What to do with a recalled row that is wrong: said under a turn's
/// recalled rows (one or more).
pub const RECONCILE_NOTE: &str = "Note: a recalled row is wrong if it disagrees with the user's turn, with what you see now (files, git, a tool result), or with another row. Handle it this turn; never silently. Own rows (from=agent): memory_add with replace_ids = current truth, no ask. User rows (from=user): ask one line \"memory says X, I now see Y\", then replace_ids + user_directed:true. Exact duplicates: memory_delete. If the user is steering memory, follow them.";

/// How an open task is moved on, said where the tasks are listed: a
/// session's start ([`OPEN_HEADER`]) and `task_get` ([`TASK_GET`]).
macro_rules! move_on_rule {
    () => {
        "When one moves on: memory_update THAT row by id: send `log_line` (what changed, one line; the store dates it), and in the same call the corrected top as `content` when what it says no longer holds; status=active while you work on it, close when done or given up."
    };
}

/// The words that open a session's open tasks, said once at its start (and
/// again after a compaction), with one example line.
pub const OPEN_HEADER: &str = concat!(
    "## Open tasks\nThese are your open tasks (active first) — check them before work, continue the related ones. ",
    move_on_rule!(),
    "\nExample line: [2026-12-02] moved to Wednesday, \"a few days later\""
);

/// `task_get`'s description: Hanli's words first (2026-12-11), then how a
/// task is read, then the same rule.
pub const TASK_GET: &str = concat!(
    "These are your open tasks — check them before work, continue the related ones, set status close when done. ",
    "Take only a todo task (set it active when you start); one another session has active is not yours (an active task untouched for 2 h goes back to todo by itself). ",
    "A task is a short-term memory row with status todo, active or waiting, active first; task_id reads one in full. ",
    "A todo with a line 「开始: <date> / 等 <task id>」 in its text starts only when that date has come and those tasks are closed: its item carries starts and ready=false until then, and it is not one to take. ",
    move_on_rule!()
);

/// Said when a session stops while it still holds `active` tasks (a host's
/// Stop hook asks `task_get` with `held_by`): each task, then what to do
/// with it. `held` is (id, title). Said once per task by the host.
pub fn held_tasks(held: &[(&str, String)]) -> String {
    let mut text = String::from("You still hold these tasks as active:\n");
    for (id, title) in held {
        text.push_str(&format!("- {id} {title}\n"));
    }
    text.push_str(
        "What you start you finish: for each, memory_update THAT row. Done: status=close. Not done: status=todo, or waiting if the person must answer, with a dated line saying why. If the work goes on this turn, leave it active and carry on.",
    );
    text
}

/// The first and last lines of the task rules block in a person's global
/// agent rules file. `plugins/linggen/scripts/rules-block.sh` finds the block
/// by these lines (a repo check holds its copy to these), and the engine's
/// reader of instruction files leaves the block out ([`without_rules_block`]).
pub const RULES_BEGIN: &str = "<!-- BEGIN linggen task rules: the Linggen plugin keeps this block; an edit here is replaced -->";
pub const RULES_END: &str = "<!-- END linggen task rules -->";

/// The task rules, one text for every agent (Hanli 2026-12-11, task row
/// Uzr6XzLnMr): the plugin writes it between [`RULES_BEGIN`] and
/// [`RULES_END`] into `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md` and its own
/// Antigravity rules file ([`RULES_BLOCK`], carried by `session_start`), and
/// Linggen's own agents read it in their prompt. At most 25 lines, markers
/// included (a test holds it).
macro_rules! rules_text {
    () => {
        "## Tasks (Linggen memory)
If `task_get` is not among your tools, ignore this block.
- Every open item is a task: a short-term memory row with status todo (not started), active (being worked on) or waiting (the person's turn). Check `task_get` before work; continue a related task instead of adding one. Open one when a talk ends undecided or work is left for later.
- Take only a todo task, and set it active when you start. A task another session has active is not yours: leave it (an active task untouched for 2 h goes back to todo by itself; if yours did, your next line takes it active again by itself). What you start you finish: close it, or set it back to todo or waiting with a dated line saying why.
- A task for work on files names its folder (`scope`, never filled in for you): do its work there — cd into it, or a worktree of it for code — not where the chat started. A person's own errand has none.
- A task with a day of its own (an appointment, a deadline) carries one line 「日子: 2026-12-30」.
- When the person must answer, try or do something, set status waiting with a dated line saying what; when they answer, set todo or active with a line saying what they said.
- A waiting task carries 「等你: …」 saying what the person must do; replace it when that changes.
- A todo that cannot start yet carries one line 「开始: 2026-12-20」 and/or 「开始: 等 <task id>」; until the date has come and those tasks are closed, do not take it.
- A task's text: first line the title; then what holds now and what is left; a line 「完成标准: …」 saying what done means; then one `[YYYY-MM-DD HH:MM] what changed` line per change, local time, 24 h.
- Split a job of several steps into one task per step, each naming its parent's id.
- At each change, memory_update THAT row: `log_line` says what changed (the store dates it and keeps the older lines); when the top no longer says what holds, send it corrected as `content` in the same call. Set status close (done or given up) in the same turn the work lands.
- A rule and the work to carry it out are two rows: the rule long-term, the work a short-term task naming the rule's id.
- Brief a subagent with the task id plus how to run it: the worktree, the model, the tests, and the report form (what changed / what was verified / what was not). One task, one agent at a time.
- A commit for a task carries the trailer line `Task: <id>`, or `Task: <id> close` when the commit finishes it."
    };
}

/// The task rules as Linggen's own agents read them in their prompt.
pub const RULES_TEXT: &str = rules_text!();

/// Said after [`RULES_TEXT`] to Linggen's own agents: a new chat of the same
/// person is no other agent (`ops::memory::claim`, [`crate::handle::Memory::goes_on`]).
pub const PERSON_GOES_ON: &str = "- The person asks to go on with work an earlier Linggen chat left active: it is theirs, so take it here and keep its row. It is another's only while that chat is still running.";

/// Said after [`RULES_TEXT`] in Ling's own talk, where most tasks are the
/// person's errands (`doc/memory-spec.md` § Decided 2026-12-23: which task is
/// brought up): the three moments one comes up, and silence at any other.
pub const TALK_TASKS: &str = "In this talk most tasks are the person's own errands, not work for you to take. Bring one up only when what they just said touches it (then do say it, also when your own search found it), when you are told its day is near, or when they ask what is left (`task_get`). At any other turn answer what was said and name no task: \"I am so tired today\" gets care, not an errand.";

/// The task rules as the plugin writes them into a rules file: the text
/// between the two marker lines, no newline after the last.
pub const RULES_BLOCK: &str = concat!(
    "<!-- BEGIN linggen task rules: the Linggen plugin keeps this block; an edit here is replaced -->\n",
    rules_text!(),
    "\n<!-- END linggen task rules -->"
);

/// `text` without the task rules block, the way `rules-block.sh remove`
/// takes it out: the block's lines, and the blank line the plugin put before
/// it when it was the end of the file. Linggen reads the person's rules files
/// through this, so its agents do not read the rules twice. A block with no
/// end line is left as it is.
pub fn without_rules_block(text: &str) -> std::borrow::Cow<'_, str> {
    let Some(begin) = line_at(text, RULES_BEGIN) else {
        return text.into();
    };
    let Some(end) = text[begin..].find(RULES_END).map(|at| begin + at + RULES_END.len()) else {
        return text.into();
    };
    let end = if text[end..].starts_with('\n') { end + 1 } else { end };
    let mut before = &text[..begin];
    if end == text.len() {
        before = before.strip_suffix('\n').unwrap_or(before);
    }
    format!("{before}{}", &text[end..]).into()
}

/// Where `marker` starts a line of `text`.
fn line_at(text: &str, marker: &str) -> Option<usize> {
    text.match_indices(marker)
        .map(|(at, _)| at)
        .find(|&at| at == 0 || text[..at].ends_with('\n'))
}

/// What opens the rows recalled for a task a host is handing to a helper
/// (the plugin's `recall-on-delegate.sh` prints the block).
pub const DELEGATED_HEADER: &str = "Recalled for the task you just delegated:";

/// A waiting task in the session's open list.
pub fn waiting_line(title: &str, what: Option<&str>, day: &str, id: &str) -> String {
    let asks = what.map(|what| format!(" — asks: {what}")).unwrap_or_default();
    format!("- Waiting for the person: {title}{asks} ({day}, id={id})")
}

/// The line under the open tasks when the start's budget left some out.
pub fn open_more(more: usize) -> String {
    format!("\n({more} more: task_get lists them)")
}

/// Said at a session's start when open tasks belong to other folders than the
/// session's: a count, so nobody believes the list is whole, and no name.
pub fn open_elsewhere(count: usize) -> String {
    format!("({count} open tasks are about other folders: leave them unless the person asks; task_get lists them)")
}

/// The next task to take (Hanli 2026-12-17: no count, only the first todo,
/// its id and summary or first words): ends every turn's recall while a todo
/// is open, and a host's Stop hook says it when the session holds nothing
/// ([`crate::ops::tasks`] `held_by`). `label` is [`crate::ops::tasks::todo_label`].
pub fn next_todo_line(id: &str, label: &str) -> String {
    format!("Next todo: {id} {label} — take it, or set it waiting if the person must act.")
}

/// The answer to a task written with no folder, from a session in `dir`: it
/// is the person's own, and how to file it when the work is there.
pub fn no_folder(dir: &str) -> String {
    format!("none: kept as the person's own task. If its work is on files in {dir}, memory_update it with scope={dir}")
}

/// Said at the day's first turn in Ling's own talk when tasks have their day
/// near `today` ([`crate::ops::tasks::near`]), `more` of them not listed. The
/// day is said in words too: from a date alone a model took tomorrow for today.
pub(crate) fn near_tasks(rows: &[Row], more: usize, today: chrono::NaiveDate) -> String {
    let mut text = String::from(
        "The day of these tasks is near or past. You are told once today, so if this reply leaves it out they miss it: answer what they said first, then end with a short reminder in your own words, also when they are tired or only say hello.",
    );
    for row in rows {
        let Some(day) = crate::ops::tasks::day_of(&row.content) else { continue };
        let when = match day.cmp(&today) {
            std::cmp::Ordering::Less => "past",
            std::cmp::Ordering::Equal => "today",
            std::cmp::Ordering::Greater => "tomorrow",
        };
        text.push_str(&format!("\n- {when} ({day}): {} (id={})", crate::ops::tasks::title(row), row.id));
    }
    if more > 0 {
        text.push_str(&open_more(more));
    }
    text
}

/// One recalled row as the model reads it (and the chat's recall chip parses
/// it: `ui/src/lib/recallLines.mts`, held to this by the fixture
/// `ui/tests/fixtures/recall-line.txt`). When it happened is said only when
/// that is another day than the row's own date.
pub fn recall_line(row: &Row, score: f32) -> String {
    let open = if row.status.is_open() {
        ", not settled"
    } else {
        ""
    };
    let local = |at: chrono::DateTime<chrono::Utc>| at.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string();
    // The person's day: a row written on Thursday evening is not Friday's.
    let date = local(row.created_at);
    // A day given alone is kept as midnight UTC (`dto`): it is that day anywhere.
    let happened_on = row.occurred_at.map(|at| match at.time() == chrono::NaiveTime::MIN {
        true => at.format("%Y-%m-%d").to_string(),
        false => local(at),
    });
    let happened = match happened_on {
        Some(on) if on != date => format!(", happened {on}"),
        _ => String::new(),
    };
    format!(
        "From memory ({}, from={}, {}, {date}{happened}{open}, score={score:.2}, id={}): {}",
        row.r#type.as_str(),
        row.origin.as_str(),
        row.host.as_deref().unwrap_or("unknown"),
        row.id,
        row.content.trim()
    )
}

/// A turn's recall: a search, rendered.
#[derive(Debug, Deserialize)]
pub struct RecallRequest {
    /// The search the rows come from; `query` is the person's prompt.
    #[serde(flatten)]
    pub search: SearchRequest,
    /// Say the next-todo line. An app's own recall says no: it is
    /// held to the app's own rows, and the person's tasks are not the app's.
    /// So does Ling's own talk (`near_day`): nobody there is sent to work.
    #[serde(default = "yes")]
    pub tasks: bool,
    /// The person's day, at a turn of theirs in Ling's own talk (which says
    /// no to `tasks`): the tasks whose day is near are said at its first.
    #[serde(default)]
    pub near_day: Option<chrono::NaiveDate>,
    /// Her reply to the turn that was told `near_day`'s tasks is out: the day
    /// is kept as told, and nothing is recalled.
    #[serde(default)]
    pub near_told: bool,
    /// The rows are for a task the host is about to hand to a helper: the
    /// block is [`DELEGATED_HEADER`] and the rows' lines alone.
    #[serde(default)]
    pub delegated: bool,
}

fn yes() -> bool {
    true
}

/// The `recall` verb: `{rows, block, capture, near}`. `rows` are the search's
/// answer as `memory_search` gives it; `block` is what the model is shown
/// (the rows' lines, the reconcile note, the next-todo line), empty when there is
/// nothing to say; `capture` the nudge said every turn; `near` whether the
/// block tells of a day near (the host then says `near_told` once answered). A prompt too short to
/// search recalls no rows and still says the next-todo line, which needs no
/// embedding; so does an embedder still warming (with `skip_if_warming`),
/// whose block says memory is getting ready (`call::getting_ready`).
pub(in crate::ops) async fn recall(state: &Memory, req: RecallRequest) -> Result<Value, MemError> {
    let scope_root = req.search.filters.scope_root.clone();
    let fitted = &req.search.filters.scope;
    let whose = AccountScope::from_args(fitted.account.clone(), fitted.home, fitted.all_accounts);
    if let Some(day) = req.near_day.filter(|_| req.near_told) {
        crate::ops::tasks::near_told(state, &whose, day).await?;
        return Ok(json!({ "rows": [], "block": "" }));
    }
    let mut getting_ready = false;
    let hits = if !says_enough(&req.search.query) {
        Vec::new()
    } else {
        match crate::ops::memory::read::recalled_hits(state, req.search).await {
            Ok(hits) => hits,
            Err(e) if matches!(e.code, crate::ErrorCode::WarmingUp) => {
                getting_ready = true;
                Vec::new()
            }
            Err(e) => return Err(e),
        }
    };
    let mut lines: Vec<String> = hits
        .iter()
        .map(|h| recall_line(&h.memory, h.shown()))
        .collect();
    if req.delegated {
        if !lines.is_empty() {
            lines.insert(0, DELEGATED_HEADER.to_string());
        }
        return Ok(json!({
            "rows": crate::ops::memory::dto::scored_facts_public(&hits),
            "block": lines.join("\n"),
        }));
    }
    if !lines.is_empty() {
        lines.push(String::new());
        lines.push(RECONCILE_NOTE.to_string());
    }
    if getting_ready {
        lines.push(crate::call::getting_ready::RECALL_LINE.to_string());
    }
    if req.tasks {
        let open = crate::ops::tasks::open_tasks(state, whose.clone(), scope_root.as_deref()).await?;
        if let Some(next) = crate::ops::tasks::next_todo(state, &whose, &open, scope_root.as_deref()).await? {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(next_todo_line(&next.id, &crate::ops::tasks::todo_label(next)));
        }
    }
    let mut near_said = false;
    if let Some(day) = req.near_day {
        let (near, more) = crate::ops::tasks::near(state, &whose, day).await?;
        if !near.is_empty() {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(near_tasks(&near, more, day));
            near_said = true;
        }
    }
    Ok(json!({
        "rows": crate::ops::memory::dto::scored_facts_public(&hits),
        "block": lines.join("\n"),
        "capture": CAPTURE_REMINDER,
        "near": near_said,
    }))
}

#[cfg(test)]
mod tests {
    use crate::hosted::scratch;
    use super::*;
    use crate::memory::{MemoryType, Origin, Status, Tier};
    use std::sync::Arc;

    /// The fixture the chat's recall chip parses (`ui/tests/recallLines.test.mts`)
    /// is this function's output: the line format is held in one place.
    #[test]
    fn the_recall_line_is_the_fixture_the_chip_parses() {
        let mut row = Row::new("move the vet visit", MemoryType::Decision, Origin::Agent);
        row.id = "o1VetVisit".into();
        row.host = Some("claude-code".into());
        row.status = Status::Todo;
        row.created_at = "2026-12-02T10:00:00Z".parse().unwrap();
        let mut plain = Row::new("Alex keeps bees", MemoryType::Fact, Origin::User);
        plain.id = "n2AlexBees".into();
        plain.created_at = "2026-11-01T10:00:00Z".parse().unwrap();
        plain.occurred_at = Some("2026-11-01T08:00:00Z".parse().unwrap());
        let mut past = Row::new("Alex moved to Oslo for a job", MemoryType::Fact, Origin::User);
        past.id = "p3AlexMove".into();
        past.created_at = "2026-11-01T10:00:00Z".parse().unwrap();
        past.occurred_at = Some("2026-06-01T00:00:00Z".parse().unwrap());
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ui/tests/fixtures/recall-line.txt");
        let want = std::fs::read_to_string(fixture).unwrap();
        let got = format!("{}\n{}\n{}\n", recall_line(&row, 0.9), recall_line(&plain, 0.8), recall_line(&past, 0.55));
        assert_eq!(got, want);
    }

    /// The block is one text, at most 25 lines, between its two markers,
    /// and says how to ignore itself.
    /// A row is dated by the person's day, whatever day it is in UTC.
    #[test]
    fn a_recalled_row_carries_the_local_day_it_was_written() {
        use chrono::TimeZone;
        for hour in [0, 12, 23] {
            let mut row = Row::new("The report is due Friday", MemoryType::Fact, Origin::User);
            row.created_at = chrono::Local.with_ymd_and_hms(2026, 12, 24, hour, 30, 0).unwrap().into();
            row.occurred_at = Some(row.created_at);
            let line = recall_line(&row, 0.9);
            assert!(line.contains(", 2026-12-24, score="), "{line}");
        }
    }

    #[test]
    fn the_rules_block_is_short_and_marked() {
        assert!(RULES_BLOCK.lines().count() <= 25, "{} lines", RULES_BLOCK.lines().count());
        assert_eq!(RULES_BLOCK, format!("{RULES_BEGIN}\n{RULES_TEXT}\n{RULES_END}"));
        assert!(RULES_TEXT.contains("If `task_get` is not among your tools, ignore this block."));
        for said in ["完成标准", "等你: …", "开始: 等 <task id>", "parent's id", "Task: <id>", "One task, one agent at a time", "two rows"] {
            assert!(RULES_TEXT.contains(said), "{said}");
        }
    }

    /// Taking the block out gives back the bytes the plugin found: the same
    /// rule as `rules-block.sh remove` (its hook test holds the script).
    #[test]
    fn a_file_without_its_block_is_the_file_before_it() {
        for before in ["", "abc", "abc\n", "# Mine\n\nkeep this\n"] {
            let with = format!("{before}\n{RULES_BLOCK}\n");
            assert_eq!(without_rules_block(&with), before, "{before:?}");
        }
        let middle = format!("x\n{RULES_BLOCK}\ny\n");
        assert_eq!(without_rules_block(&middle), "x\ny\n");
        let open = format!("x\n{RULES_BEGIN}\nno end\n");
        assert_eq!(without_rules_block(&open), open);
        let quoted = format!("say `{RULES_BEGIN}` here\n");
        assert_eq!(without_rules_block(&quoted), quoted);
    }

    async fn call(state: &Arc<Memory>, verb: &str, args: Value) -> Value {
        state
            .call(&crate::Who::Owner, verb, args)
            .await
            .unwrap()
            .into_result()
            .unwrap()
    }

    async fn recall_of(state: &Arc<Memory>, args: Value) -> Value {
        call(state, "recall", args).await
    }

    #[tokio::test]
    async fn a_short_prompt_still_names_the_next_todo_and_nothing_else() {
        let (_dir, state) = scratch().await;
        let mut held = Row::new("pick the router", MemoryType::Fact, Origin::Agent);
        held.tier = Tier::Episodic;
        held.status = Status::Active;
        let mut todo = Row::new(
            "renew the passport before the trip in March",
            MemoryType::Decision,
            Origin::Agent,
        );
        todo.tier = Tier::Episodic;
        todo.status = Status::Todo;
        state.episodic.insert(&[held, todo.clone()]).await.unwrap();
        let got = recall_of(&state, json!({ "query": "ok" })).await;
        // No count, only the first todo: its id and first 20 characters.
        assert_eq!(got["block"], next_todo_line(&todo.id, "renew the passport b…"));
        assert_eq!(got["rows"], json!([]));
        assert_eq!(got["capture"], CAPTURE_REMINDER);
        let app = recall_of(&state, json!({ "query": "ok", "tasks": false })).await;
        assert_eq!(app["block"], "");
    }

    #[tokio::test]
    async fn the_recall_ends_with_the_next_todo_and_says_nothing_with_none() {
        let (_dir, state) = scratch().await;
        call(&state, "add", json!({"content": "Alex keeps bees on the roof", "tier": "semantic", "user_directed": true, "from": "user"})).await;
        call(&state, "add", json!({"content": "move the hives\n[2026-12-11] started", "episodic": true, "status": "active"})).await;
        let ask = json!({ "query": "Alex keeps bees on the roof", "limit": 1 });
        let block = recall_of(&state, ask.clone()).await["block"].as_str().unwrap().to_string();
        assert!(block.starts_with("From memory (fact, from=user, "), "{block}");
        assert!(block.ends_with(RECONCILE_NOTE), "an active task alone names no todo: {block}");

        let todo = call(&state, "add", json!({"content": "renew the passport\n[2026-12-11] due in March", "episodic": true, "status": "todo", "type": "decision"})).await;
        let todo_id = todo["fact"]["id"].as_str().unwrap();
        let block = recall_of(&state, ask).await["block"].as_str().unwrap().to_string();
        assert!(
            block.ends_with(&format!("\n\n{}", next_todo_line(todo_id, "renew the passport"))),
            "{block}"
        );
        assert!(!block.contains("Open tasks"), "{block}");
    }

    /// Ling's own talk (`tasks` no, a `near_day`): no next-todo line at any
    /// turn; a task whose day is near is said at the day's first, with a short
    /// prompt too.
    #[tokio::test]
    async fn her_own_talk_names_no_next_todo_and_a_near_day_once() {
        let (_dir, state) = scratch().await;
        let add = |text: &str| json!({ "content": format!("{text}\n[2026-12-11 09:00] opened"), "status": "todo" });
        call(&state, "add", add("renew the passport")).await;
        let talk = |day: &str| json!({ "query": "ok", "tasks": false, "near_day": day });
        assert_eq!(recall_of(&state, talk("2026-12-22")).await["block"], "");
        let dentist = call(&state, "add", add("Dentist at nine\n日子: 2026-12-24")).await;
        let id = dentist["fact"]["id"].as_str().unwrap();
        let block = recall_of(&state, talk("2026-12-23")).await["block"].as_str().unwrap().to_string();
        assert!(block.ends_with(&format!("\n- tomorrow (2026-12-24): Dentist at nine (id={id})")), "{block}");
        assert!(!block.contains("Next todo") && !block.contains("passport"), "{block}");
        assert_eq!(recall_of(&state, talk("2026-12-23")).await["near"], true, "told until her reply is out");
        let mut out = talk("2026-12-23");
        out["near_told"] = json!(true);
        assert_eq!(recall_of(&state, out).await["block"], "");
        assert_eq!(recall_of(&state, talk("2026-12-23")).await["block"], "", "once a day");
        // Her talk's start names none of them either.
        let start = json!({ "cwd": "/w/proj", "root": "/w/proj" });
        assert_ne!(call(&state, "session_start", start.clone()).await["open_block"], "");
        let mut own = start;
        own["tasks"] = json!(false);
        assert_eq!(call(&state, "session_start", own).await["open_block"], "");
    }

    /// Rows recalled for a delegated task: the header and the rows' lines
    /// alone — no note, no next-todo line, no capture nudge; nothing when no row
    /// is found.
    #[tokio::test]
    async fn a_delegated_recall_is_the_header_and_the_rows() {
        let (_dir, state) = scratch().await;
        call(&state, "add", json!({"content": "Alex keeps bees on the roof", "tier": "semantic", "user_directed": true, "from": "user"})).await;
        call(&state, "add", json!({"content": "move the hives\n[2026-12-11] asked", "episodic": true, "status": "active"})).await;
        let got = recall_of(&state, json!({ "query": "Alex keeps bees on the roof", "limit": 1, "delegated": true })).await;
        let block = got["block"].as_str().unwrap();
        let mut lines = block.lines();
        assert_eq!(lines.next(), Some(DELEGATED_HEADER), "{block}");
        assert!(lines.next().unwrap().starts_with("From memory (fact, from=user, "), "{block}");
        assert_eq!(lines.next(), None, "{block}");
        assert!(got.get("capture").is_none(), "{got}");
        let none = recall_of(&state, json!({ "query": "ok", "delegated": true })).await;
        assert_eq!(none["block"], "");
    }
}
