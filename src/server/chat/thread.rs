//! The session thread, as one member reads it.
//!
//! A session's `messages.jsonl` is its one thread: every member's words,
//! tool use, recall and compaction. Each turn, the speaking member's
//! context is built from it (`doc/session.md` § The thread):
//!
//! - its own lines are its assistant turns; the user's are the user's; a
//!   line of another member's is labeled dialogue (`[Yinyue]: …`), never
//!   words in the reader's mouth;
//! - its own tool calls come back as native call/result pairs (or the text
//!   form for a model without native tools — `restored_tools`); another
//!   member's come back as labeled text (`[Ling used Look → …]`), never as
//!   pairs — a provider rejects or mishandles calls it did not make. Of
//!   that result the reader gets what the tool declares for others
//!   (`others_read`), else the output's head;
//! - what the engine told the reader in a turn of its own (a task's end) is
//!   there before the answer it gave;
//! - recall and compaction rows are system notes, for every member; a
//!   session-start memory row is the person's to see, never a member's to read;
//! - another member's hidden kickoff (`[HIDDEN] …`) is that member's alone.
//!
//! The thread starts at the newest compaction row: what came before it is
//! what that summary stands for.

use crate::state_fs::RowAuthor;
use super::restored_tools::{self, ToolReplay, ToolRow};
use super::ChatRunCtx;
use crate::engine::compaction::since_compaction;
use crate::engine::side::Side;
use crate::engine::{shown_images, AgentEngine, ThreadMark};
use crate::message::ChatMessage;
use crate::state_fs::sessions::ChatMsg;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// Another member's tool calls a reader sees, newest last; older ones drop.
const OTHERS_KEEP_CALLS: usize = 8;
/// How much of another member's tool result a reader sees.
const OTHERS_RESULT_CHARS: usize = 1200;
/// How much of the fields a tool declares for others (`others_read`) a
/// reader sees: chosen facts, so more of them than of a raw head.
const OTHERS_DECLARED_CHARS: usize = 2000;
/// How much of another member's call arguments a reader sees.
const OTHERS_ARG_CHARS: usize = 160;

/// How much of what the engine told the reader in an earlier turn it reads again.
const TOLD_CHARS: usize = 1200;

/// Who reads the thread, and what it can tell about the rows.
pub(crate) struct Reader<'a> {
    /// The member whose turn this is.
    pub id: &'a str,
    /// Every sender in the rows that is an agent (the reader included).
    pub agents: &'a HashSet<String>,
    /// The reader's model calls tools natively.
    pub native: bool,
    /// The session skill's tools that declare what others read of their
    /// result (`others_read`), by name.
    pub others_read: &'a HashMap<String, Vec<String>>,
}

/// Bring the engine's thread up to the session's before a turn.
///
/// The cached thread stands, and the mark moves to where this read the file
/// (`ThreadMark`): rows since the mark of this engine's own side it holds
/// already (its turn added them); rows of Ling's other side (a live talk's
/// spoken lines and calls, `engine::side`) are appended after them, built as
/// a rebuild would build them, so nothing before them changes and the
/// prompt cache holds. An empty thread, one that another member, a summary
/// or a rewrite has moved past, or one the in-loop compactor flagged with
/// `reload_thread`, is rebuilt from the file — without the message this turn
/// answers, which the turn adds itself. Returns whether it was rebuilt.
///
/// The one place that decides what of the file a cached thread takes in.
pub(super) async fn sync(engine: &mut AgentEngine, ctx: &ChatRunCtx) -> bool {
    if engine.reload_thread || engine.chat_history.is_empty() {
        engine.reload_thread = false;
        return rebuild(engine, ctx).await;
    }
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    let store = &ctx.manager.global_sessions;
    let skip = engine.thread_mark.map_or(usize::MAX, |m| m.rows);
    let Ok((total, since)) = store.rows_since(sid, skip) else {
        return rebuild(engine, ctx).await;
    };
    let rewrites = store.rewrite_count(sid);
    let own = (ctx.agent_id.as_str(), engine.side());
    let Some(others) = other_sides_since(engine.thread_mark, (rewrites, total), &since, own) else {
        return rebuild(engine, ctx).await;
    };
    if !others.is_empty() {
        append(engine, ctx, &others).await;
    }
    engine.thread_mark = Some(ThreadMark { rows: total, rewrites });
    false
}

/// The rows since `mark` a cached thread takes in: those of its own agent
/// written by another side, in their order. `None` when the cache is stale:
/// the file was rewritten or cut, a summary was written, or another member
/// wrote. A thread never marked (seeded before its first turn) takes none.
fn other_sides_since(
    mark: Option<ThreadMark>,
    (rewrites, total): (u64, usize),
    since: &[ChatMsg],
    (own, side): (&str, Side),
) -> Option<Vec<ChatMsg>> {
    let Some(mark) = mark else {
        return Some(Vec::new());
    };
    let moved = mark.rewrites != rewrites || total < mark.rows;
    if moved || since.iter().any(|r| r.agent_id != own || r.author() == RowAuthor::Compaction) {
        return None;
    }
    let others: Vec<ChatMsg> = since.iter().filter(|r| r.side() != side).cloned().collect();
    // A result whose call was taken in before it (still running then) is
    // read with its call: by a rebuild, one cache miss.
    match result_after_its_call(&others, own) {
        true => None,
        false => Some(others),
    }
}

/// Whether `rows` hold a tool result whose call is not among them.
fn result_after_its_call(rows: &[ChatMsg], own: &str) -> bool {
    let mut open: Vec<String> = Vec::new();
    for row in rows {
        match restored_tools::tool_row(row, own) {
            Some(ToolRow::Call { name, .. }) => open.push(name),
            Some(ToolRow::Result { name, .. }) => match open.iter().position(|n| *n == name) {
                Some(at) => drop(open.remove(at)),
                None => return true,
            },
            None => {}
        }
    }
    false
}

/// Append `rows` (another side's, `other_sides_since`) to the cached thread,
/// built as a rebuild builds them; their replayed calls are numbered after
/// those the thread holds, so no id comes twice in one request. A call whose
/// result has not landed yet reads as having none, and its result, when it
/// comes, is not read until the next rebuild.
async fn append(engine: &mut AgentEngine, ctx: &ChatRunCtx, rows: &[ChatMsg]) {
    let agents = speaking_agents(ctx, rows).await;
    let others_read = declared_for_others(ctx).await;
    let reader = Reader {
        id: &ctx.agent_id,
        agents: &agents,
        native: engine.model_manager.supports_tools(&engine.model_id),
        others_read: &others_read,
    };
    let used = restored_tools::last_restored_id(&engine.chat_history);
    let more = build_after(rows, &reader, used);
    tracing::info!("{} reads {} rows of its other side, appended", ctx.agent_id, rows.len());
    engine.chat_history.extend(more);
}

/// Add what a turn puts in the thread itself, after its sync: its own
/// message, a recall note, a reminder, a fresh thread's last words before.
pub(crate) fn add(engine: &mut AgentEngine, message: ChatMessage) {
    engine.chat_history.push(message);
}

/// A held run's silences, kept nowhere by its caller (a look's SILENT,
/// `live_talk::watch`): out of the engine's thread too, so the thread reads
/// as a rebuild from the file would, and the next request's prefix is the same.
pub(crate) fn forget_silences(engine: &mut AgentEngine, agent: &str) {
    while engine.chat_history.last().is_some_and(|m| {
        m.role == "assistant" && crate::server::resident::is_silent_reply(agent, &m.content)
    }) {
        engine.chat_history.pop();
    }
}

/// A held run's last words its caller did not keep (a look's, while the talk
/// is open): out of the engine's thread too, as [`forget_silences`]. Whether
/// they stood there.
pub(crate) fn forget_unkept(engine: &mut AgentEngine, reply: &str) -> bool {
    let last = engine.chat_history.last();
    let there = last.is_some_and(|m| m.role == "assistant" && m.content.trim() == reply.trim());
    if there {
        engine.chat_history.pop();
    }
    there
}

/// Keep the engine's thread near `cap` messages, in chunks
/// ([`trim_live_history`]), never opening on a tool result whose
/// call was cut away. Kept world blocks are not messages and do not count.
pub(super) fn trim(engine: &mut AgentEngine, cap: usize) {
    trim_live_history(&mut engine.chat_history, cap, |m| {
        !crate::engine::prompt::world::is_world_note(m)
    });
    restored_tools::drop_leading_results(&mut engine.chat_history);
}

/// Keep a delegated run's task first in the engine's thread, before the
/// agent's replies (`agent_run`: the task is no row of the session's file).
pub(crate) fn seed_task(engine: &mut AgentEngine, task: &str) {
    seed_first_prompt(&mut engine.chat_history, task);
}

/// Put `prompt` first in `history`, as the person's.
pub(crate) fn seed_first_prompt(history: &mut Vec<ChatMessage>, prompt: &str) {
    history.insert(0, ChatMessage::new("user", prompt.to_string()));
}

/// Forget the engine's thread (a Clear, a `/compact`): its next turn reads
/// the session's file again.
pub(crate) fn forget(engine: &mut AgentEngine) {
    engine.chat_history.clear();
}

/// The session's file was rewritten under the engine (an app's rows
/// cleared): its next sync rebuilds the thread, even one marked caught up.
pub(crate) fn reload_next(engine: &mut AgentEngine) {
    engine.reload_thread = true;
}

/// Rebuild the engine's thread from the session's file, without the
/// message this turn answers. False when the file can't be read.
pub(super) async fn rebuild(engine: &mut AgentEngine, ctx: &ChatRunCtx) -> bool {
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    let store = &ctx.manager.global_sessions;
    // The mark is taken from the same read as the rows: a row written after
    // it is read by the next sync, never passed over.
    let rewrites = store.rewrite_count(sid);
    let Ok((total, mut rows)) = store.rows_since(sid, 0) else {
        return false;
    };
    engine.thread_mark = Some(ThreadMark { rows: total, rewrites });
    if rows.last().is_some_and(|m| {
        !m.is_observation && m.from_id == ctx.from_id() && m.content == ctx.clean_msg
    }) {
        rows.pop();
    }
    let agents = speaking_agents(ctx, &rows).await;
    let others_read = declared_for_others(ctx).await;
    let reader = Reader {
        id: &ctx.agent_id,
        agents: &agents,
        native: engine.model_manager.supports_tools(&engine.model_id),
        others_read: &others_read,
    };
    engine.chat_history = build(&rows, &reader);
    tracing::info!(
        "Rebuilt {}'s thread from the session: {} messages",
        ctx.agent_id,
        engine.chat_history.len()
    );
    true
}

/// The newest `keep` messages of the session's thread as `ctx`'s agent reads
/// it, words only: tool rows and kept world blocks are left out, so nothing
/// in it asks for a tool the turn doesn't offer. The engine's cached thread is not touched.
pub(in crate::server) async fn spoken_tail(ctx: &ChatRunCtx, keep: usize) -> Vec<ChatMessage> {
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    let Ok(rows) = ctx.manager.global_sessions.get_chat_history(sid) else {
        return Vec::new();
    };
    let words: Vec<ChatMsg> = since_compaction(&rows)
        .iter()
        .filter(|r| !r.is_observation && !crate::engine::prompt::world::is_world_row(r))
        .cloned()
        .collect();
    let agents = speaking_agents(ctx, &words).await;
    let reader = Reader {
        id: &ctx.agent_id,
        agents: &agents,
        native: false,
        others_read: &HashMap::new(),
    };
    let thread = build(&words, &reader);
    let from = thread.len().saturating_sub(keep);
    thread[from..].to_vec()
}

/// The senders and recipients in `rows` that are agents, the reader with
/// them. Asked once per id: `agent_exists` reads the agent files.
async fn speaking_agents(ctx: &ChatRunCtx, rows: &[ChatMsg]) -> HashSet<String> {
    let mut agents = HashSet::from([ctx.agent_id.clone()]);
    let mut asked = HashSet::new();
    for id in rows
        .iter()
        .flat_map(|r| [&r.from_id, &r.agent_id, &r.to_id])
    {
        if matches!(RowAuthor::of(id), RowAuthor::Person | RowAuthor::System) || !asked.insert(id.as_str()) {
            continue;
        }
        if ctx.manager.agent_exists(&ctx.root, id).await {
            agents.insert(id.clone());
        }
    }
    agents
}

/// The turn's place's skill's tools that declare `others_read`: name →
/// paths. Empty at home.
async fn declared_for_others(ctx: &ChatRunCtx) -> HashMap<String, Vec<String>> {
    let Some(skill) = (match ctx.place.skill.as_deref() {
        Some(name) => ctx.manager.skills.get_skill(name).await,
        None => None,
    }) else {
        return HashMap::new();
    };
    skill
        .tool_defs
        .into_iter()
        .filter(|t| !t.others_read.is_empty())
        .map(|t| (t.name, t.others_read))
        .collect()
}

/// `rows` as `reader`'s thread.
pub(crate) fn build(rows: &[ChatMsg], reader: &Reader) -> Vec<ChatMessage> {
    build_after(rows, reader, 0)
}

/// [`build`], its replayed calls numbered after the `used` first ones.
fn build_after(rows: &[ChatMsg], reader: &Reader, used: usize) -> Vec<ChatMessage> {
    let rows = with_results_beside_calls(since_compaction(rows));
    let rows = rows.as_ref();
    let own_first = restored_tools::first_kept_call(rows, reader.id, restored_tools::KEEP_CALLS);
    let others_first = first_kept_other_call(rows, reader);
    let mut out = Vec::new();
    let mut own = ToolReplay::after(reader.native, used);
    let mut others = OthersTools::default();
    // Pictures earlier turns carried, so far: each stands as a note, never
    // sent again (`shown_images`).
    let mut pictures = 0;
    for (i, m) in rows.iter().enumerate() {
        if m.is_observation {
            read_tool_row(
                m,
                i,
                reader,
                (own_first, others_first),
                &mut own,
                &mut others,
                &mut out,
            );
            continue;
        }
        own.flush(&mut out);
        others.flush(&mut out);
        if let Some(mut msg) = spoken(m, reader) {
            if !m.images.is_empty() {
                msg.content = shown_images::with_notes(&msg.content, pictures + 1, m.images.len());
                pictures += m.images.len();
            }
            out.push(msg);
        }
    }
    own.flush(&mut out);
    others.flush(&mut out);
    out
}

/// `rows` with every result beside its call. In a live talk people go on
/// speaking while a call runs, so their words stand between the two on file;
/// read in that order the call would close without its result. The words
/// keep their order and follow the result. Where nothing was said in
/// between, the rows are as they are.
fn with_results_beside_calls(rows: &[ChatMsg]) -> Cow<'_, [ChatMsg]> {
    let mut out = Cow::Borrowed(rows);
    // Calls without a result yet, oldest first, and where each is in `out`.
    let mut open: Vec<(&ChatMsg, String, usize)> = Vec::new();
    for (i, m) in rows.iter().enumerate().filter(|(_, m)| m.is_observation) {
        if let Some(ToolRow::Call { name, .. }) = restored_tools::tool_row(m, &m.from_id) {
            open.push((m, name, i));
            continue;
        }
        let Some(ToolRow::Result { name, .. }) = restored_tools::tool_row(m, &m.to_id) else {
            continue;
        };
        // The newest such call of the same run: an older one was cut off.
        let answers = |(call, called, _): &(&ChatMsg, String, usize)| {
            call.from_id == m.to_id && *called == name && call.run_id == m.run_id
        };
        let Some(at) = open.iter().rposition(answers) else {
            continue;
        };
        let (_, _, call) = open.remove(at);
        let beside = (call + 1..i).find(|&j| !out[j].is_observation);
        if let Some(beside) = beside {
            let result = out.to_mut().remove(i);
            out.to_mut().insert(beside, result);
            open.iter_mut().filter(|(_, _, j)| *j >= beside).for_each(|(_, _, j)| *j += 1);
        }
    }
    out
}

/// One observation row, into the reader's replay or the others' notes.
fn read_tool_row(
    m: &ChatMsg,
    i: usize,
    reader: &Reader,
    (own_first, others_first): (usize, usize),
    own: &mut ToolReplay,
    others: &mut OthersTools,
    out: &mut Vec<ChatMessage>,
) {
    match restored_tools::tool_row(m, reader.id) {
        Some(ToolRow::Call { name, args }) if i >= own_first => {
            return own.call(name, args, out);
        }
        Some(ToolRow::Result { name, text }) => return own.result(&name, &text),
        Some(ToolRow::Call { .. }) => return,
        None => {}
    }
    match other_tool_row(m, reader) {
        Some((agent, ToolRow::Call { name, args })) if i >= others_first => {
            others.call(agent, name, args)
        }
        Some((agent, ToolRow::Result { name, text })) => {
            let seen = for_others(&text, reader.others_read.get(&name));
            others.result(&agent, &name, seen)
        }
        _ => {}
    }
}

/// A spoken row as the reader reads it; `None` for a row that isn't part
/// of its thread.
fn spoken(m: &ChatMsg, reader: &Reader) -> Option<ChatMessage> {
    // The system prompt already carries what a session-start row shows.
    if m.author() == RowAuthor::MemoryStart {
        return None;
    }
    if m.author().is_system() {
        return told_by_the_engine(m, reader);
    }
    // Another member's hidden kickoff is that member's turn alone.
    if m.content.contains("[HIDDEN]") && m.agent_id != reader.id {
        return None;
    }
    if let (Some(device), RowAuthor::Person) = (m.via.as_deref(), m.author()) {
        return Some(ChatMessage::new(
            "user",
            super::via_line(device, &m.content),
        ));
    }
    if m.from_id == reader.id {
        return Some(ChatMessage::new("assistant", answer_words(&m.content)));
    }
    if m.author().is_person() {
        return Some(ChatMessage::new("user", user_line(m, reader)));
    }
    if reader.agents.contains(&m.from_id) {
        return Some(ChatMessage::new(
            "user",
            super::with_sender_label(&m.from_id, &answer_words(&m.content)),
        ));
    }
    // Recall, a compaction summary, any other pseudo-sender: context the
    // session was handed — a note for every member, never anyone's words.
    Some(ChatMessage::new("system", m.content.clone()))
}

/// What the engine told the reader in a turn of its own (work it started has
/// ended, a moment of its app's), as that turn read it. Without it the
/// reader's answer stands with nothing before it, unlike in the turn that
/// gave it. What was told to another
/// member is that member's, and a line shown to the person is no one's.
fn told_by_the_engine(m: &ChatMsg, reader: &Reader) -> Option<ChatMessage> {
    (m.to_id == reader.id).then(|| {
        let told = restored_tools::cut(&m.content, TOLD_CHARS);
        ChatMessage::new("user", super::with_sender_label(&m.from_id, &told))
    })
}

/// A saved answer as the model reads it again: its words, without the
/// `[turn2image1]` numbers it showed sources and pictures by. Those were for
/// the chat to draw; read back without the tool results they named, a model
/// takes them for numbers it made up.
fn answer_words(content: &str) -> String {
    crate::engine::answer_refs::strip_ids(content)
}

/// The user's line: plain when it was to the reader, labeled with whom it
/// was for when it was to another member (`@银月 …` addressed her).
fn user_line(m: &ChatMsg, reader: &Reader) -> String {
    let to = m.agent_id.as_str();
    if to == reader.id || !reader.agents.contains(to) {
        return m.content.clone();
    }
    format!("[User → {}]: {}", super::sender_label(to), m.content)
}

/// An observation row of another member's: its call, or a result handed to
/// it. `None` for the reader's own rows and for anything else.
fn other_tool_row(m: &ChatMsg, reader: &Reader) -> Option<(String, ToolRow)> {
    let agent = if m.author().is_system() {
        &m.to_id
    } else {
        &m.from_id
    };
    if agent == reader.id || !reader.agents.contains(agent) {
        return None;
    }
    restored_tools::tool_row(m, agent).map(|row| (agent.clone(), row))
}

/// Index of the first of another member's calls the reader still sees.
fn first_kept_other_call(rows: &[ChatMsg], reader: &Reader) -> usize {
    let calls: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, m)| matches!(other_tool_row(m, reader), Some((_, ToolRow::Call { .. }))))
        .map(|(i, _)| i)
        .collect();
    calls
        .len()
        .checked_sub(OTHERS_KEEP_CALLS)
        .map_or(0, |skip| calls[skip])
}

/// Another member's calls in flight, with their results as they come in;
/// written as one labeled note when the next spoken row (or the end) comes.
#[derive(Default)]
struct OthersTools {
    calls: Vec<OtherCall>,
}

struct OtherCall {
    agent: String,
    name: String,
    args: Value,
    result: Option<String>,
}

impl OthersTools {
    fn call(&mut self, agent: String, name: String, args: Value) {
        self.calls.push(OtherCall {
            agent,
            name,
            args,
            result: None,
        });
    }

    /// A result answers the first call of that member and name still waiting.
    fn result(&mut self, agent: &str, name: &str, seen: String) {
        if let Some(c) = self
            .calls
            .iter_mut()
            .find(|c| c.agent == agent && c.name == name && c.result.is_none())
        {
            c.result = Some(seen);
        }
    }

    fn flush(&mut self, out: &mut Vec<ChatMessage>) {
        if self.calls.is_empty() {
            return;
        }
        let lines: Vec<String> = std::mem::take(&mut self.calls)
            .into_iter()
            .map(|c| c.line())
            .collect();
        out.push(ChatMessage::new("user", lines.join("\n")));
    }
}

impl OtherCall {
    /// `[Ling used Look {"at":"well"} → …]`
    fn line(&self) -> String {
        let args = match &self.args {
            Value::Object(m) if !m.is_empty() => {
                format!(" {}", restored_tools::cut(&self.args.to_string(), OTHERS_ARG_CHARS))
            }
            _ => String::new(),
        };
        let result = self.result.as_deref().unwrap_or("(result not kept)");
        format!(
            "[{} used {}{args} → {result}]",
            super::sender_label(&self.agent),
            self.name
        )
    }
}

/// What another member reads of a tool result: the fields the tool
/// declares for others when its output is JSON that has any of them, else
/// the head of its output. A command's frame (`Bash output …/STDOUT:`) is
/// dropped when it succeeded — the reader wants what it said.
fn for_others(text: &str, declared: Option<&Vec<String>>) -> String {
    let body = command_stdout(text).unwrap_or(text);
    match declared.and_then(|paths| declared_fields(body, paths)) {
        Some(fields) => restored_tools::cut(&fields, OTHERS_DECLARED_CHARS),
        None => restored_tools::cut(body, OTHERS_RESULT_CHARS),
    }
}

/// A successful command's stdout, out of its rendered frame.
fn command_stdout(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("Bash output (exit_code: Some(0)):\nSTDOUT:\n")?;
    let (stdout, _) = rest.rsplit_once("\nSTDERR:\n")?;
    Some(stdout.trim_end())
}

/// `{"scene.place": …, …}` — the declared paths `body` has, in declared
/// order; `None` when it isn't a JSON object or has none of them.
fn declared_fields(body: &str, paths: &[String]) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    if !v.is_object() {
        return None;
    }
    let fields: Map<String, Value> = paths
        .iter()
        .filter_map(|p| {
            let keys: Vec<&str> = p.split('.').collect();
            pick(&v, &keys).map(|found| (p.clone(), found))
        })
        .collect();
    (!fields.is_empty()).then(|| Value::Object(fields).to_string())
}

/// The value at `keys` under `v`; through a list, each item's. Null and
/// empty values count as absent.
fn pick(v: &Value, keys: &[&str]) -> Option<Value> {
    let Some((key, rest)) = keys.split_first() else {
        return is_present(v).then(|| v.clone());
    };
    match v {
        Value::Object(m) => pick(m.get(*key)?, rest),
        Value::Array(items) => {
            let found: Vec<Value> = items.iter().filter_map(|i| pick(i, keys)).collect();
            (!found.is_empty()).then_some(Value::Array(found))
        }
        _ => None,
    }
}

fn is_present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => true,
    }
}

/// Keep a capped session's live history near `cap` of the entries `counts`
/// names, and whatever lies among them — in chunks. Trimming a message or
/// two from the front every turn would give each request a new beginning and
/// the provider's prompt cache nothing to match; letting it grow half a cap
/// past before cutting back to `cap` keeps the prefix the same for several
/// turns between cuts.
fn trim_live_history<T>(history: &mut Vec<T>, cap: usize, counts: impl Fn(&T) -> bool) {
    let counted: Vec<usize> = (0..history.len())
        .filter(|&i| counts(&history[i]))
        .collect();
    if counted.len() > cap + cap / 2 {
        let keep_from = counted[counted.len() - cap];
        history.drain(0..keep_from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::compaction::COMPACTION_SENDER;

    fn row(agent: &str, from: &str, to: &str, content: &str, obs: bool) -> ChatMsg {
        ChatMsg {
            timestamp: 0,
            is_observation: obs,
            ..ChatMsg::new(agent, from, to, content)
        }
    }

    fn row_for_test(
        m: &ChatMsg,
        id: &str,
        agents: &std::collections::HashSet<String>,
    ) -> ChatMessage {
        let others = HashMap::new();
        let reader = Reader {
            id,
            agents,
            native: true,
            others_read: &others,
        };
        spoken(m, &reader).unwrap()
    }

    /// A rebuilt thread never carries a picture: each earlier one stands as
    /// a numbered note in its message, for every reader, a guest's turn too.
    #[test]
    fn earlier_pictures_read_as_notes_when_the_thread_is_rebuilt() {
        let mut first = row("yinyue", "user", "yinyue", "@银月 what is it?", false);
        first.images = vec!["a.png".into()];
        let guess = row("yinyue", "yinyue", "user", "a fox", false);
        let mut second = row("yinyue", "user", "yinyue", "and this?", false);
        second.images = vec!["b.png".into(), "c.png".into()];
        let agents = agents();
        let others = HashMap::new();
        for id in ["yinyue", "ling"] {
            let reader = Reader {
                id,
                agents: &agents,
                native: true,
                others_read: &others,
            };
            let out = build(&[first.clone(), guess.clone(), second.clone()], &reader);
            assert!(out.iter().all(|m| m.images.is_empty()), "{id}");
            let text: Vec<&str> = out.iter().map(|m| m.content.as_str()).collect();
            assert!(
                text[0].ends_with("what is it? [image01, shown earlier]"),
                "{text:?}"
            );
            assert!(
                text[2].ends_with("and this? [image02, shown earlier] [image03, shown earlier]"),
                "{text:?}"
            );
        }
    }

    /// Rebuilt, an answer's numbers would stand without the tool results
    /// they named (those come back cut short): its words alone go back.
    #[test]
    fn a_rebuilt_answer_reads_without_its_picture_numbers() {
        let agents = agents();
        let m = row("ling", "ling", "user", "This one [turn1image1] from [turn1search2].", false);
        let own = row_for_test(&m, "ling", &agents);
        assert_eq!((own.role.as_str(), own.content.as_str()), ("assistant", "This one from."));
        let theirs = row_for_test(&m, "yinyue", &agents);
        assert!(!theirs.content.contains("[turn1"), "{}", theirs.content);
    }

    #[test]
    fn a_hand_off_row_reads_as_the_users_request_and_others_are_unaffected() {
        let mut m = row("ling", "user", "ling", "how many songs?", false);
        m.via = Some("iphone".into());
        let agents = std::collections::HashSet::from(["ling".to_string()]);
        let got = row_for_test(&m, "ling", &agents);
        assert_eq!(got.role, "user");
        assert!(got
            .content
            .contains("Continuing your own task from the phone"));
        assert!(got.content.ends_with("how many songs?"));
        // Same row without via, and an agent-to-agent sender == reader row.
        m.via = None;
        assert_eq!(row_for_test(&m, "ling", &agents).content, "how many songs?");
        let own = row("ling", "ling", "user", "hi", false);
        assert_eq!(row_for_test(&own, "ling", &agents).role, "assistant");
    }

    fn call(agent: &str, name: &str) -> ChatMsg {
        let json = format!(r#"{{"type":"tool","tool":"{name}","args":{{"said":"去临淄"}}}}"#);
        row(agent, agent, "user", &json, true)
    }

    fn result(agent: &str, name: &str, text: &str) -> ChatMsg {
        row(
            agent,
            "system",
            agent,
            &format!("Tool {name}: {text}"),
            true,
        )
    }

    fn agents() -> HashSet<String> {
        ["ling", "yinyue"].into_iter().map(String::from).collect()
    }

    /// A Lingjing table: the user's line to Ling, his Look, his narration,
    /// the user's line to her, her answer.
    fn table() -> Vec<ChatMsg> {
        vec![
            row("ling", "user", "ling", "去临淄", false),
            row(
                "ling",
                "memory-recall",
                "ling",
                "From memory (fact…): likes 临淄",
                false,
            ),
            row(
                "ling",
                "system",
                "ling",
                "Starting autonomous loop for task: 去临淄",
                true,
            ),
            call("ling", "Look"),
            result("ling", "Look", r#"{"scene":"临淄城门"}"#),
            row("ling", "ling", "user", "临淄到了。", false),
            row("yinyue", "user", "yinyue", "这是哪里?", false),
            row("yinyue", "yinyue", "user", "临淄，齐国的都城。", false),
        ]
    }

    fn shape(thread: &[ChatMessage]) -> Vec<(String, String)> {
        thread
            .iter()
            .map(|m| {
                let calls: Vec<&str> = m
                    .tool_calls
                    .iter()
                    .map(|c| c.function.name.as_str())
                    .collect();
                let text = if calls.is_empty() {
                    m.content.clone()
                } else {
                    format!("calls:{}", calls.join(","))
                };
                (m.role.clone(), text)
            })
            .collect()
    }

    /// A live talk goes on while a call runs: what was said meanwhile follows
    /// the result, for its own reader and for another member. A call that was
    /// cut off takes no later result, and a thread where nothing was said
    /// between the two is read as it stands.
    #[test]
    fn words_said_while_a_call_ran_do_not_part_it_from_its_result() {
        let said = |from: &str, text: &str| row("ling", from, "ling", text, false);
        let rows = vec![
            said("user", "去临淄"),
            call("ling", "Look"),
            said("user", "快一点"),
            row("ling", "ling", "user", "在看了", false),
            result("ling", "Look", "城门"),
            row("ling", "ling", "user", "到了", false),
        ];
        let agents = agents();
        let others = HashMap::new();
        let read = |rows: &[ChatMsg], id: &str| {
            let reader = Reader { id, agents: &agents, native: true, others_read: &others };
            shape(&build(rows, &reader)).into_iter().map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(read(&rows, "ling"), ["去临淄", "calls:Look", "城门", "快一点", "在看了", "到了"]);
        assert!(read(&rows, "yinyue")[1].ends_with("→ 城门]"), "{:?}", read(&rows, "yinyue"));

        let cut_off = vec![call("ling", "Look"), said("user", "算了"), call("ling", "Look"), result("ling", "Look", "城门")];
        assert_eq!(read(&cut_off, "ling"), ["calls:Look", "(result not kept)", "算了", "calls:Look", "城门"]);
        assert!(matches!(with_results_beside_calls(&table()), Cow::Borrowed(_)));
        assert!(matches!(with_results_beside_calls(&cut_off), Cow::Borrowed(_)));
    }

    /// Her thread: Ling's Look reaches her as a labeled note, never a pair;
    /// his words are labeled his; recall is a system note; her own words
    /// are hers.
    #[test]
    fn she_reads_his_tool_use_as_labeled_text_and_her_own_words_as_hers() {
        let agents = agents();
        let reader = Reader {
            id: "yinyue",
            agents: &agents,
            native: true,
            others_read: &HashMap::new(),
        };
        let got = shape(&build(&table(), &reader));
        let want: Vec<(String, String)> = [
            ("user", "[User → Ling]: 去临淄"),
            ("system", "From memory (fact…): likes 临淄"),
            (
                "user",
                r#"[Ling used Look {"said":"去临淄"} → {"scene":"临淄城门"}]"#,
            ),
            ("user", "[Ling]: 临淄到了。"),
            ("user", "这是哪里?"),
            ("assistant", "临淄，齐国的都城。"),
        ]
        .into_iter()
        .map(|(r, c)| (r.to_string(), c.to_string()))
        .collect();
        assert_eq!(got, want);
        assert!(build(&table(), &reader)
            .iter()
            .all(|m| m.tool_calls.is_empty() && m.role != "tool"));
    }

    /// His thread: his own Look comes back as a native pair; her line is
    /// labeled hers, and the user's line to her says so.
    #[test]
    fn he_reads_his_own_tool_use_as_pairs_and_her_words_as_hers() {
        let agents = agents();
        let reader = Reader {
            id: "ling",
            agents: &agents,
            native: true,
            others_read: &HashMap::new(),
        };
        let got = shape(&build(&table(), &reader));
        let want: Vec<(String, String)> = [
            ("user", "去临淄"),
            ("system", "From memory (fact…): likes 临淄"),
            ("assistant", "calls:Look"),
            ("tool", r#"{"scene":"临淄城门"}"#),
            ("assistant", "临淄到了。"),
            ("user", "[User → Yinyue]: 这是哪里?"),
            ("user", "[Yinyue]: 临淄，齐国的都城。"),
        ]
        .into_iter()
        .map(|(r, c)| (r.to_string(), c.to_string()))
        .collect();
        assert_eq!(got, want);
    }

    /// The end of work he started was told to him in a turn of its own: read
    /// again it stands before the answer it brought, for him alone. A line
    /// the engine showed the person is no part of the thread.
    #[test]
    fn what_the_engine_told_him_stands_before_his_answer() {
        let rows = vec![
            row("ling", "user", "ling", "放 Lydia", false),
            row("ling", "ling", "user", "在下载了。", false),
            row("ling", "system", "ling", "Work you started has ended: Lydia.mp3", false),
            row("ling", "ling", "user", "下好了。", false),
            row("ling", "system", "user", "The engine restarted.", false),
        ];
        let agents = agents();
        let read = |id| {
            let reader = Reader { id, agents: &agents, native: true, others_read: &HashMap::new() };
            shape(&build(&rows, &reader)).into_iter().map(|(_, text)| text).collect::<Vec<_>>()
        };
        let told = "[System]: Work you started has ended: Lydia.mp3";
        assert_eq!(read("ling"), ["放 Lydia", "在下载了。", told, "下好了。"]);
        assert!(!read("yinyue").iter().any(|line| line.contains("has ended")));
    }

    /// A compaction summary and recall are system notes for every member —
    /// never an assistant turn — and the thread starts at the newest
    /// summary.
    #[test]
    fn compaction_and_recall_are_system_notes_and_the_thread_starts_at_the_summary() {
        let rows = vec![
            row("ling", "user", "ling", "很久以前", false),
            row("ling", "ling", "user", "旧事", false),
            row("ling", COMPACTION_SENDER, "ling", "- went to 临淄", false),
            row("yinyue", "memory-recall", "yinyue", "From memory: x", false),
            row("ling", "user", "ling", "去碣石", false),
        ];
        let agents = agents();
        for id in ["ling", "yinyue"] {
            let reader = Reader {
                id,
                agents: &agents,
                native: true,
                others_read: &HashMap::new(),
            };
            let thread = build(&rows, &reader);
            assert_eq!(thread[0].role, "system", "{id}");
            assert_eq!(thread[0].content, "- went to 临淄");
            assert_eq!(thread[1].role, "system", "{id}");
            assert!(!thread.iter().any(|m| m.content == "旧事"));
        }
    }

    /// Another member's hidden kickoff (an app moment for her) is not his to
    /// read; his own hidden kickoff is.
    #[test]
    fn another_members_hidden_kickoff_is_hers_alone() {
        let rows = vec![
            row(
                "yinyue",
                "user",
                "yinyue",
                "[HIDDEN] a moment for her",
                false,
            ),
            row("yinyue", "yinyue", "user", "别怕。", false),
            row("ling", "user", "ling", "[HIDDEN] answer her once", false),
        ];
        let agents = agents();
        let ling = Reader {
            id: "ling",
            agents: &agents,
            native: true,
            others_read: &HashMap::new(),
        };
        let got: Vec<String> = build(&rows, &ling).into_iter().map(|m| m.content).collect();
        assert_eq!(got, ["[Yinyue]: 别怕。", "[HIDDEN] answer her once"]);
    }

    /// The cached thread stands while only Ling writes; another member's
    /// row, a summary, a rewrite or a cut after the mark makes it stale.
    #[test]
    fn a_cached_thread_is_stale_once_another_member_or_a_rewrite_moved_past_it() {
        let mark = Some(ThreadMark { rows: 4, rewrites: 1 });
        let since = |rows: &[ChatMsg], rewrites, total| other_sides_since(mark, (rewrites, total), rows, ("ling", Side::Text));
        let own = vec![row("ling", "user", "ling", "go", false)];
        assert_eq!(since(&own, 1, 5), Some(Vec::new()), "its own: held already");
        assert_eq!(other_sides_since(None, (9, 0), &[], ("ling", Side::Text)), Some(Vec::new()), "never marked: stands");
        let hers = vec![row("yinyue", "yinyue", "user", "别怕。", false)];
        assert_eq!(since(&hers, 1, 5), None);
        let to_her = vec![row("yinyue", "user", "yinyue", "@银月 hi", false)];
        assert_eq!(since(&to_her, 1, 5), None);
        let summary = vec![row("ling", COMPACTION_SENDER, "ling", "S", false)];
        assert_eq!(since(&summary, 1, 5), None);
        assert_eq!(since(&own, 2, 5), None, "rewritten");
        assert_eq!(since(&[], 1, 3), None, "cut");
    }

    /// A row of the voice side: what a live talk keeps.
    fn voice(mut row: ChatMsg) -> ChatMsg {
        row.side = Side::Voice.on_row();
        row
    }

    /// What one side wrote while the other's thread was cached: a typed turn
    /// before, then a talk beside the next one (its words, its call), and
    /// the typed turn's own reply among them.
    fn beside_a_talk() -> (Vec<ChatMsg>, Vec<ChatMsg>) {
        let before = vec![
            row("ling", "user", "ling", "Hi there.", false),
            call("ling", "Look"),
            result("ling", "Look", "an oak"),
            row("ling", "ling", "user", "Hello.", false),
        ];
        let after = vec![
            row("ling", "user", "ling", "TYPED", false),
            voice(row("ling", "user", "ling", "SPOKEN", false)),
            voice(call("ling", "Read")),
            row("ling", "ling", "user", "TYPED-ANSWER", false),
            voice(result("ling", "Read", "a fig")),
            voice(row("ling", "ling", "user", "SAID", false)),
        ];
        (before, after)
    }

    /// Lock (§7.2): a row written by one side appears in the other side's
    /// next thread, appended after what it held, and the bytes before it do
    /// not change; its replayed calls never reuse an id.
    #[test]
    fn a_row_of_the_other_side_is_appended_and_the_earlier_bytes_stay() {
        let (before, after) = beside_a_talk();
        let agents = agents();
        let declared = HashMap::new();
        let reader = Reader { id: "ling", agents: &agents, native: true, others_read: &declared };
        let held = build(&before, &reader);
        let mark = Some(ThreadMark { rows: before.len(), rewrites: 0 });
        let total = before.len() + after.len();
        let others = other_sides_since(mark, (0, total), &after, ("ling", Side::Text)).expect("not stale");
        let words: Vec<&str> = others.iter().filter(|r| !r.is_observation).map(|r| r.content.as_str()).collect();
        assert_eq!(words, ["SPOKEN", "SAID"], "the voice's rows alone, its own held already");

        let mut thread = held.clone();
        thread.extend(build_after(&others, &reader, restored_tools::last_restored_id(&thread)));
        let bytes = |t: &[ChatMessage]| serde_json::to_string(t).unwrap();
        assert_eq!(bytes(&thread[..held.len()]), bytes(&held), "the cached prefix is byte for byte the same");
        assert_eq!(
            shape(&thread[held.len()..]),
            [
                ("user".into(), "SPOKEN".into()),
                ("assistant".into(), "calls:Read".into()),
                ("tool".into(), "a fig".into()),
                ("assistant".into(), "SAID".into()),
            ]
        );
        let ids: Vec<&str> = thread.iter().flat_map(|m| &m.tool_calls).map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["restored_1", "restored_2"]);

        // The voice's own engine reads the text side's rows the same way.
        let text = other_sides_since(mark, (0, total), &after, ("ling", Side::Voice)).unwrap();
        let words: Vec<&str> = text.iter().map(|r| r.content.as_str()).collect();
        assert_eq!(words, ["TYPED", "TYPED-ANSWER"]);
    }

    /// A call of the other side whose result had not landed when it was
    /// appended reads as having none; its result, when it lands, has the
    /// next sync rebuild the thread, so the two are read together.
    #[test]
    fn a_call_appended_before_its_result_is_read_with_it_by_a_rebuild() {
        let agents = agents();
        let declared = HashMap::new();
        let reader = Reader { id: "ling", agents: &agents, native: true, others_read: &declared };
        let thread = build_after(&[voice(call("ling", "Read"))], &reader, 0);
        assert_eq!(thread[1].content, "(result not kept)");
        let mark = Some(ThreadMark { rows: 1, rewrites: 0 });
        let late = [voice(result("ling", "Read", "a fig"))];
        assert_eq!(other_sides_since(mark, (0, 2), &late, ("ling", Side::Text)), None, "stale: rebuilt");
        let whole = [voice(call("ling", "Read")), voice(result("ling", "Read", "a fig"))];
        assert_eq!(other_sides_since(mark, (0, 3), &whole, ("ling", Side::Text)).map(|r| r.len()), Some(2));
    }

    /// Only another member's newest calls come through, each result cut.
    #[test]
    fn another_members_old_calls_drop_and_long_results_are_cut() {
        let mut rows = vec![row("ling", "user", "ling", "go", false)];
        for i in 0..12 {
            rows.push(call("ling", "Look"));
            rows.push(result("ling", "Look", &format!("r{i}{}", "x".repeat(2000))));
        }
        rows.push(row("ling", "ling", "user", "done", false));
        let agents = agents();
        let reader = Reader {
            id: "yinyue",
            agents: &agents,
            native: false,
            others_read: &HashMap::new(),
        };
        let thread = build(&rows, &reader);
        let note = &thread[1].content;
        assert_eq!(note.lines().count(), OTHERS_KEEP_CALLS);
        assert!(note.lines().next().unwrap().contains("→ r4"));
        assert!(note
            .lines()
            .all(|l| l.chars().count() < OTHERS_RESULT_CHARS + 120));
    }

    /// A command result as the engine renders it.
    fn framed(stdout: &str) -> String {
        format!("Bash output (exit_code: Some(0)):\nSTDOUT:\n{stdout}\n\nSTDERR:\n")
    }

    /// A long Look: instructions to its caller first, the facts deep inside.
    fn long_look() -> String {
        serde_json::json!({
            "then": "Tell the scene first. ".repeat(80),
            "ask": null,
            "chapter": {"id": "h04", "title": "第三回"},
            "scene": {
                "place": "沉鼎观 · 山门 · 石壁",
                "setup": "一面石壁，刻着九个空格。",
                "people": [{"id": "qulao", "name": "瞿老"}, {"id": "a", "name": "阿禾"}],
                "lines": []
            },
            "guide": {"look": "x".repeat(9000)}
        })
        .to_string()
    }

    fn her_read_of(rows: &[ChatMsg], declared: &HashMap<String, Vec<String>>) -> String {
        let agents = agents();
        let reader = Reader {
            id: "yinyue",
            agents: &agents,
            native: true,
            others_read: declared,
        };
        build(rows, &reader)[1].content.clone()
    }

    fn look_rows(text: &str) -> Vec<ChatMsg> {
        vec![
            row("ling", "user", "ling", "go", false),
            call("ling", "Look"),
            result("ling", "Look", text),
            row("ling", "ling", "user", "到了山门。", false),
        ]
    }

    /// What a tool declares for others is what she reads of it — the
    /// place and scene, not its caller's instructions — in declared order,
    /// through lists, with absent and empty fields left out.
    #[test]
    fn she_reads_the_fields_a_tool_declares_for_others() {
        let paths = [
            "scene.place",
            "scene.setup",
            "scene.people.name",
            "scene.lines",
            "page_did",
        ];
        let declared = HashMap::from([(
            "Look".to_string(),
            paths.iter().map(|p| p.to_string()).collect(),
        )]);
        let note = her_read_of(&look_rows(&framed(&long_look())), &declared);
        assert_eq!(
            note,
            r#"[Ling used Look {"said":"去临淄"} → {"scene.place":"沉鼎观 · 山门 · 石壁","scene.setup":"一面石壁，刻着九个空格。","scene.people.name":["瞿老","阿禾"]}]"#
        );
    }

    /// Without a declaration she reads the head of what the command said,
    /// out of its frame; so too when the output has none of the fields (a
    /// refusal) or isn't JSON.
    #[test]
    fn undeclared_or_unmatched_results_read_as_the_outputs_head() {
        let none = HashMap::new();
        let note = her_read_of(&look_rows(&framed(&long_look())), &none);
        assert!(
            note.contains(r#"→ {"then":"Tell the scene first."#),
            "{note}"
        );
        assert!(!note.contains("Bash output"));
        assert!(!note.contains("沉鼎观"), "the head only");

        let declared = HashMap::from([("Look".to_string(), vec!["scene.place".to_string()])]);
        let refusal = framed(r#"{"ok":false,"why":"no-such-exit"}"#);
        let note = her_read_of(&look_rows(&refusal), &declared);
        assert!(
            note.ends_with(r#"→ {"ok":false,"why":"no-such-exit"}]"#),
            "{note}"
        );

        let failed = "Bash output (exit_code: Some(1)):\nSTDOUT:\n\nSTDERR:\nboom\n";
        let note = her_read_of(&look_rows(failed), &declared);
        assert!(
            note.contains("exit_code: Some(1)") && note.contains("boom"),
            "{note}"
        );
    }

    #[test]
    fn a_capped_history_is_trimmed_in_chunks_so_its_prefix_holds() {
        let mut h: Vec<u32> = (0..12).collect();
        trim_live_history(&mut h, 10, |_| true);
        assert_eq!(h.len(), 12, "within the slack: untouched, the prefix holds");
        h.extend(12..16);
        trim_live_history(&mut h, 10, |_| true);
        assert_eq!(
            h,
            (6..16).collect::<Vec<_>>(),
            "past it: cut back to the cap, newest kept"
        );
    }

    /// Kept world blocks are not messages: a capped thread (Yinyue's) keeps
    /// its count of messages whatever blocks lie among them.
    #[test]
    fn kept_world_blocks_do_not_count_toward_the_cap() {
        let mut h: Vec<(bool, u32)> = (0..16).flat_map(|i| [(false, i), (true, i)]).collect();
        trim_live_history(&mut h, 10, |(world, _)| !world);
        let messages: Vec<u32> = h.iter().filter(|(w, _)| !w).map(|(_, i)| *i).collect();
        assert_eq!(messages, (6..16).collect::<Vec<_>>(), "ten messages kept");
        assert_eq!(h.len(), 20, "with the blocks among them");
    }
}
