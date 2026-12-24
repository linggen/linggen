//! What a compaction decides, for both paths that compact
//! (`doc/session.md` § Compaction): the day's before a typed turn
//! (`chat::compact_rows`) and a long run's before its next model call
//! (`engine::context`).
//!
//! - **When:** [`trigger_tokens`] — the window less a headroom, or the
//!   fraction a person set. Both paths ask it; the numbers are private here.
//! - **How much stays verbatim:** [`tail_budget`].
//! - **Where the summary goes:** [`summary_cut`], with a last resort when
//!   the tail budget opens no cut.
//! - **When to stop:** [`RefillWatch`] — compactions that refill at once.
//! - **What the summarizer is asked:** [`summary_prompt`], the one prompt,
//!   with the standing `agent.compact_instructions` and a focus added; its
//!   [`SummaryPrompt`] is the only thing `engine::summarize_text` sends.
//!
//! The summary is written under a pseudo-sender ([`COMPACTION_SENDER`]) that
//! every member reads as a system note. It goes where the verbatim tail
//! begins; the rows before it stay in the file for the person to scroll back
//! to, but no member's thread reaches past the newest summary. Each path
//! builds its own transcript (rows or messages) from [`transcript_line`].

use crate::engine::AgentEngine;
use crate::message::ChatMessage;
use crate::state_fs::sessions::ChatMsg;

/// A context window assumed for a model that names none.
const UNKNOWN_WINDOW: usize = 128_000;
/// Room kept free at the top of the window: for the reply, and for a small
/// drift of the estimate (`estimate_tokens_for_text`, characters / 4). A
/// large undercount (Chinese text runs near one token a character) is caught
/// when the provider refuses the request (`make_room_after_overflow`).
/// Claude Code's documented triggers (about 367K of 400K, 967K of 1M) leave
/// about this much.
const HEADROOM_TOKENS: usize = 33_000;
/// The headroom never takes more than this share of a small window.
const MAX_HEADROOM_SHARE: f64 = 0.2;
/// The share of the window the verbatim tail keeps.
const TAIL_SHARE: f64 = 0.15;

/// The window counted for a model: its own, or [`UNKNOWN_WINDOW`] when it
/// names none.
pub fn assumed_window(window: Option<usize>) -> usize {
    window.unwrap_or(UNKNOWN_WINDOW)
}

/// The context size, in tokens, past which a thread is compacted. A
/// fraction set by the session or `agent.compact_threshold` is the person's
/// and is kept (clamped to 0.1..0.99); without one, the window less a
/// headroom of [`HEADROOM_TOKENS`], at most [`MAX_HEADROOM_SHARE`] of it.
pub fn trigger_tokens(window: Option<usize>, threshold: Option<f32>) -> usize {
    let window = assumed_window(window);
    match threshold {
        Some(t) => (window as f64 * t.clamp(0.1, 0.99) as f64) as usize,
        None => {
            let headroom = HEADROOM_TOKENS.min((window as f64 * MAX_HEADROOM_SHARE) as usize);
            window - headroom
        }
    }
}

/// How many tokens of the newest thread a summary leaves verbatim.
pub fn tail_budget(window: Option<usize>) -> usize {
    (assumed_window(window) as f64 * TAIL_SHARE) as usize
}

/// Compactions in a row, each within [`REFILL_CALLS`] answered model calls of
/// the one before, after which a turn stops compacting: the context refills
/// at once (a tool result or file too big for the window), and each further
/// summary is a paid call that frees nothing lasting. Claude Code stops the
/// same way ("thrashing").
pub const MAX_REFILLS_IN_A_ROW: usize = 3;
/// A compaction this soon after the one before refilled.
const REFILL_CALLS: usize = 3;

/// Watches one turn's compactions for refilling at once. Kept on the engine
/// and started again with each turn (`begin_turn`): every compaction of the
/// turn — the day's before it, a long run's inside it, one after a
/// too-long refusal — is noted here, and every answered model call.
#[derive(Debug, Default, Clone)]
pub struct RefillWatch {
    calls_since: Option<usize>,
    in_a_row: usize,
}

impl RefillWatch {
    /// A model call answered.
    pub fn answered(&mut self) {
        if let Some(n) = self.calls_since.as_mut() {
            *n += 1;
        }
    }

    /// A compaction was written.
    pub fn compacted(&mut self) {
        self.in_a_row = match self.calls_since {
            Some(n) if n <= REFILL_CALLS => self.in_a_row + 1,
            _ => 1,
        };
        self.calls_since = Some(0);
    }

    /// Whether another compaction may run this turn.
    pub fn may_compact(&self) -> bool {
        self.in_a_row < MAX_REFILLS_IN_A_ROW
    }
}

/// Words a turn stopped by [`RefillWatch`] ends on (the user-facing line).
pub const REFILLING_WORDS: &str =
    "Context refilled right after each compaction; stopped so it does not loop. A tool result may be too large.";

/// A line's text in the transcript the summarizer reads, cut to this.
const LINE_CHARS: usize = 2000;

/// The system line of every summary request. Test fakes answer a summary
/// request by this phrase ("context compaction assistant").
const SUMMARIZER_ROLE: &str = "You are a context compaction assistant. Produce a concise summary.";

/// What the summarizer is told, whichever path compacts: written for a
/// person and Ling (and other members) across a day's apps, and still
/// keeping what a coding run needs to go on.
const SUMMARY_ASK: &str = "\
You are writing the summary that stands in for the older part of a thread, so the thread \
can go on in less context. The thread is between a person and Ling, sometimes with other \
members such as Yinyue, and can span several apps and tasks. Each line opens with its \
speaker in brackets: [user] is the person, a name is a member, and tool calls and tool \
results are marked as such. [earlier summary] is the summary of what came before: carry \
forward what in it still holds. [system] lines are notes the thread was handed, not \
anyone's words; a [user] line that opens with a member's tag (\"[Ling]: ...\") is that \
member's. The entries below are folded into this summary; the newest \
entries stay verbatim after it.

Write what whoever reads this thread next needs to carry on, under these headings, \
leaving out a heading with nothing under it:
- Asked: what the person asked for, of whom, in which app or place, and where each request stands.
- Said and doing: what each member said or did that still matters, under its name \
— above all what it promised or is still doing.
- Decided: decisions made, and why.
- Work: files and paths touched (as paths), commands run, tools used and what they \
returned, errors and how they were resolved.
- Pending: what is still open, and the next step.
- The person: how they seemed to feel (pleased, tired, in a hurry, upset), when the thread shows it.

Rules:
- Keep who said what: name each member; never fold members into one \"assistant\".
- When the thread is coding work, keep exact file paths, function names, commands and \
error messages: the next step depends on them.
- Do not restate lasting facts about the person (who they are, their family, their \
preferences): memory holds those. Write only what this thread adds. You do not write \
memory; this summary is only the thread's working state.
- Write in the language the thread is mostly in.
- Be concise but complete. Use bullet points.";

/// A summary request, made only by [`summary_prompt`]: the field is private,
/// so no caller sends a summarizer a prompt of its own.
pub struct SummaryPrompt(String);

impl SummaryPrompt {
    /// The request's messages: the summarizer's system line, then the ask.
    pub(crate) fn into_messages(self) -> Vec<ChatMessage> {
        vec![
            ChatMessage::new("system", SUMMARIZER_ROLE),
            ChatMessage::new("user", self.0),
        ]
    }
}

/// The one summary prompt, for the day's compaction and a run's alike.
/// `standing` is `agent.compact_instructions`, added to every compaction;
/// `focus` is this one's (`/compact <focus>`, or a session's
/// `compact_focus`), added beside it, never instead of it.
pub fn summary_prompt(
    count: usize,
    transcript: &str,
    standing: Option<&str>,
    focus: Option<&str>,
) -> SummaryPrompt {
    fn said(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    let mut steer = String::new();
    if let Some(s) = said(standing) {
        steer.push_str(&format!("\n\nStanding instructions for every summary: {s}"));
    }
    if let Some(f) = said(focus) {
        steer.push_str(&format!("\n\nFor this summary, focus especially on: {f}"));
    }
    SummaryPrompt(format!(
        "{SUMMARY_ASK}{steer}\n\n--- {count} ENTRIES TO SUMMARIZE ---\n{transcript}"
    ))
}

/// One transcript line: its speaker, then its text cut to [`LINE_CHARS`].
pub fn transcript_line(who: &str, text: &str) -> String {
    if text.chars().count() <= LINE_CHARS {
        return format!("[{who}] {text}");
    }
    let head: String = text.chars().take(LINE_CHARS).collect();
    format!("[{who}] {head}...[truncated]")
}

/// The opening of every summary row's header.
const SUMMARY_HEADER: &str = "[Context compacted — ";

/// A summary row's text: the header the chat shows as the divider
/// (`CompactionMessage.tsx` reads its first line), then the summary.
pub fn summary_row_text(count: usize, summary: &str) -> String {
    format!("{SUMMARY_HEADER}{count} messages summarized]\n\n{summary}")
}

/// Whether a message is an earlier summary ([`summary_row_text`]'s), which a
/// transcript names `EARLIER_SUMMARY`.
pub fn is_summary_text(text: &str) -> bool {
    text.starts_with(SUMMARY_HEADER)
}

/// The speaker a transcript gives an earlier summary; the prompt says what
/// it is.
pub const EARLIER_SUMMARY: &str = "earlier summary";

/// The pseudo-sender a compaction summary is kept under (the store's, which
/// reads the summary as no place's row).
pub use crate::state_fs::sessions::COMPACTION_SENDER;

/// The rows from the newest compaction summary on (all of them when none).
pub fn since_compaction(rows: &[ChatMsg]) -> &[ChatMsg] {
    let start = rows
        .iter()
        .rposition(|r| !r.is_observation && r.author() == crate::state_fs::RowAuthor::Compaction)
        .unwrap_or(0);
    &rows[start..]
}

fn row_tokens(r: &ChatMsg) -> usize {
    AgentEngine::estimate_tokens_for_text(&r.content)
}

/// Where the verbatim tail begins: the newest rows within `tail_budget`
/// tokens, moved forward to the user's line that opens an exchange so no
/// turn is cut in half. `None` when nothing before it is left to summarize
/// beyond the newest summary itself. Private: every compaction cuts by
/// [`summary_cut`], which falls back when this opens none.
fn tail_cut(rows: &[ChatMsg], tail_budget: usize) -> Option<usize> {
    let base = rows.len() - since_compaction(rows).len();
    let mut cut = rows.len();
    let mut kept = 0;
    while cut > base {
        let t = row_tokens(&rows[cut - 1]);
        if kept + t > tail_budget {
            break;
        }
        kept += t;
        cut -= 1;
    }
    let opens = |r: &ChatMsg| !r.is_observation && r.author().is_person();
    while cut < rows.len() && !opens(&rows[cut]) {
        cut += 1;
    }
    let summarized = rows[base..cut.min(rows.len())]
        .iter()
        .filter(|r| r.author() != crate::state_fs::RowAuthor::Compaction)
        .count();
    (cut < rows.len() && summarized > 0).then_some(cut)
}

/// The file with the summary row put in at `cut` — the rows before it stay
/// for the person; every member's thread starts at the summary.
pub fn with_summary(mut rows: Vec<ChatMsg>, cut: usize, summary: ChatMsg) -> Vec<ChatMsg> {
    let at = cut.min(rows.len());
    rows.insert(at, summary);
    rows
}

/// Where a summary goes: where [`tail_cut`] opens the verbatim tail; when the
/// tail budget opens none (the newest exchange alone is over it — a long
/// run of tool calls since the person last spoke), the last resort: everything
/// before the latest user line, so that line and what followed it stay and a
/// trailing tool result bigger than the budget can be shortened. `None` when
/// nothing before that line is left to summarize.
pub fn summary_cut(rows: &[ChatMsg], tail_budget: usize) -> Option<usize> {
    if let Some(cut) = tail_cut(rows, tail_budget) {
        return Some(cut);
    }
    let base = rows.len() - since_compaction(rows).len();
    let last_user = rows
        .iter()
        .rposition(|r| !r.is_observation && r.author().is_person())?;
    if last_user <= base {
        return None;
    }
    let summarized = rows[base..last_user]
        .iter()
        .filter(|r| r.author() != crate::state_fs::RowAuthor::Compaction)
        .count();
    (summarized > 0).then_some(last_user)
}

fn live_tokens(rows: &[ChatMsg], from: usize) -> usize {
    rows.iter().skip(from).map(row_tokens).sum()
}

/// Shorten tool rows in the live tail until that tail fits in `budget`.
/// Spoken lines are left as written. Returns whether a body changed.
fn shrink_live_observations(rows: &mut [ChatMsg], from: usize, budget: usize) -> bool {
    let floor = 32usize;
    let mut changed = false;
    loop {
        let total = live_tokens(rows, from);
        if total <= budget {
            break;
        }
        let Some((idx, this)) = rows
            .iter()
            .enumerate()
            .skip(from)
            .filter(|(_, r)| r.is_observation)
            .map(|(i, r)| (i, row_tokens(r)))
            .filter(|(_, t)| *t > floor)
            .max_by_key(|(_, t)| *t)
        else {
            break;
        };
        let keep = this.saturating_sub(total - budget).max(floor);
        let next = AgentEngine::truncate_to_tokens(&rows[idx].content, keep);
        if next == rows[idx].content {
            break;
        }
        rows[idx].content = next;
        changed = true;
    }
    changed
}

/// The session file after this compaction pass. `summary` is inserted where
/// the verbatim tail begins; rows before it stay. Tool rows still in the
/// live tail are shortened until that tail fits in `live_budget`. No summary
/// and an already-fitting tail leaves the rows untouched.
pub(crate) fn commit_compaction(
    mut rows: Vec<ChatMsg>,
    summary: Option<String>,
    agent_id: &str,
    tail_budget: usize,
    live_budget: usize,
) -> Vec<ChatMsg> {
    let Some(summary) = summary.filter(|s| !s.is_empty()) else {
        return rows;
    };
    let Some(cut) = summary_cut(&rows, tail_budget) else {
        return rows;
    };
    let timestamp = rows.get(cut).map(|r| r.timestamp).unwrap_or(0);
    let row = ChatMsg {
        run_id: None,
        via: None,
        via_note: None,
        agent_id: agent_id.to_string(),
        from_id: COMPACTION_SENDER.to_string(),
        to_id: "user".to_string(),
        content: summary,
        timestamp,
        is_observation: false,
        client_id: None,
        failed: false,
        images: Vec::new(),
        place: None,
        heard: false,
        side: None,
        offers: Vec::new(),
        card: None,
    };
    rows = with_summary(rows, cut, row);
    // The summary sits at `cut`. Only the tail after it is shortened; the
    // rows before it stay whole for scrollback.
    shrink_live_observations(&mut rows, cut, live_budget);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(from: &str, content: &str) -> ChatMsg {
        ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "ling".into(),
            from_id: from.into(),
            to_id: "user".into(),
            content: content.into(),
            timestamp: 0,
            is_observation: false,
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

    /// The tail keeps the newest rows within its budget, starting at a user
    /// line; nothing to summarize past the newest summary leaves it alone.
    #[test]
    fn the_tail_starts_at_an_exchange_and_never_reaches_past_the_summary() {
        let long = "x".repeat(400); // ~100 tokens
        let rows = vec![
            row("user", &long),
            row("ling", &long),
            row("user", &long),
            row("yinyue", &long),
            row("user", "now"),
        ];
        assert_eq!(
            tail_cut(&rows, 150),
            Some(4),
            "her reply fits but never opens the tail"
        );
        assert_eq!(tail_cut(&rows, 250), Some(2), "the user's line opens it");
        assert_eq!(
            tail_cut(&rows, 10_000),
            None,
            "everything fits: nothing to do"
        );
        let summarized = vec![
            row("user", &long),
            row(COMPACTION_SENDER, "S"),
            row("user", "now"),
        ];
        assert_eq!(
            tail_cut(&summarized, 0),
            None,
            "only the summary before the tail"
        );
    }

    /// The summary goes in where the tail begins; the rows before it stay
    /// in the file, and every member's thread starts at it.
    #[test]
    fn the_summary_goes_in_at_the_cut_and_the_thread_starts_there() {
        let rows = vec![
            row("user", "去临淄"),
            row("ling", "临淄到了。"),
            row("yinyue", "小心。"),
            row("user", "去碣石"),
        ];
        let out = with_summary(rows, 3, row(COMPACTION_SENDER, "S"));
        let froms: Vec<&str> = out.iter().map(|r| r.from_id.as_str()).collect();
        assert_eq!(froms, ["user", "ling", "yinyue", "compaction", "user"]);
        let thread: Vec<&str> = since_compaction(&out)
            .iter()
            .map(|r| r.content.as_str())
            .collect();
        assert_eq!(thread, ["S", "去碣石"]);
    }

    /// A trailing tool result bigger than the budget stays after the summary
    /// and is shortened until the live tail fits. The rows before the summary
    /// stay intact.
    #[test]
    fn a_summary_is_inserted_and_a_trailing_tool_result_is_shortened() {
        let long = "x".repeat(4000);
        let mut huge = row("system", &"y".repeat(80_000));
        huge.is_observation = true;
        let rows = vec![
            row("user", &long),
            row("ling", &long),
            row("user", "now"),
            huge,
        ];
        let out = commit_compaction(rows, Some("S".into()), "ling", 100, 500);
        let summary_at = out
            .iter()
            .position(|r| r.author() == crate::state_fs::RowAuthor::Compaction)
            .expect("summary row");
        assert_eq!(out[0].content, long, "scrollback before the summary stays");
        assert!(out[summary_at].content.contains('S'));
        let obs = out.iter().find(|r| r.is_observation).expect("tool row");
        assert!(obs.content.contains("truncated to fit context"));
        assert!(obs.content.chars().count() < 80_000);
        let live: usize = out.iter().skip(summary_at).map(row_tokens).sum();
        assert!(live <= 500, "live tail {live} over budget");
    }

    /// Without a fraction set, the trigger leaves a fixed headroom at the top
    /// of the window — a share of it for a small window; a fraction the
    /// person set is kept; an unknown window counts as 128K.
    #[test]
    fn the_trigger_leaves_headroom_unless_a_fraction_is_set() {
        assert_eq!(trigger_tokens(Some(200_000), None), 167_000);
        assert_eq!(trigger_tokens(Some(1_000_000), None), 967_000);
        assert_eq!(
            trigger_tokens(Some(128_000), None),
            102_400,
            "a fifth of 128K is under 33K"
        );
        assert_eq!(trigger_tokens(Some(32_000), None), 25_600);
        assert_eq!(trigger_tokens(None, None), 102_400);
        assert_eq!(trigger_tokens(Some(200_000), Some(0.5)), 100_000);
        assert_eq!(
            trigger_tokens(Some(200_000), Some(5.0)),
            198_000,
            "clamped to 0.99"
        );
        assert_eq!(tail_budget(Some(200_000)), 30_000);
        assert_eq!(tail_budget(None), 19_200);
    }

    /// Three compactions in a row, each within three answered calls of the
    /// one before, stop the turn's compacting; a compaction after a longer
    /// stretch starts the count again.
    #[test]
    fn compactions_that_refill_at_once_stop_after_three() {
        let mut w = RefillWatch::default();
        for _ in 0..MAX_REFILLS_IN_A_ROW {
            assert!(w.may_compact());
            w.compacted();
            w.answered();
        }
        assert!(!w.may_compact(), "three refilled at once");

        let mut w = RefillWatch::default();
        w.compacted();
        w.answered();
        w.compacted();
        for _ in 0..=REFILL_CALLS {
            w.answered();
        }
        w.compacted();
        w.answered();
        w.compacted();
        assert!(
            w.may_compact(),
            "a long stretch between starts the row again"
        );
    }

    /// When the newest exchange alone is over the tail budget, the tail
    /// cannot open: the last resort summarizes everything before the
    /// latest user line and keeps that line and what followed it.
    #[test]
    fn the_last_resort_cut_keeps_the_latest_user_line() {
        let long = "x".repeat(4000); // ~1000 tokens
        let mut tool = row("system", &long);
        tool.is_observation = true;
        let rows = vec![
            row("user", "a"),
            row("ling", "b"),
            row("user", "now"),
            tool.clone(),
            tool,
            row("ling", &long),
        ];
        assert_eq!(tail_cut(&rows, 500), None, "no user line within the budget");
        assert_eq!(
            summary_cut(&rows, 500),
            Some(2),
            "cut at the latest user line"
        );
        let only_one = vec![row("user", "now"), row("ling", &long)];
        assert_eq!(
            summary_cut(&only_one, 10),
            None,
            "nothing before it to summarize"
        );
    }

    /// Nothing to write and a tail that already fits does not rewrite the file.
    #[test]
    fn a_fitting_thread_is_left_unchanged() {
        let rows = vec![row("user", "hi"), row("ling", "hello")];
        let out = commit_compaction(rows.clone(), None, "ling", 1000, 1000);
        assert_eq!(out, rows);
    }

    fn ask(standing: Option<&str>, focus: Option<&str>) -> String {
        let messages = summary_prompt(3, "[user] hi", standing, focus).into_messages();
        assert_eq!(messages[0].content, SUMMARIZER_ROLE);
        messages[1].content.clone()
    }

    /// The one prompt is a person's and Ling's thread, and still keeps what a
    /// coding run goes on with.
    #[test]
    fn the_summary_prompt_keeps_the_person_ling_and_the_work() {
        let text = ask(None, None);
        for kept in [
            // who asked what, where, what was promised, how they felt
            "what the person asked for, of whom, in which app",
            "what it promised or is still doing",
            "how they seemed to feel",
            // a coding run's working state
            "files and paths touched (as paths)",
            "commands run",
            "errors and how they were resolved",
            "exact file paths, function names, commands and error messages",
            "the next step",
            // members and memory
            "never fold members into one",
            // an earlier summary carried forward; notes and tagged lines
            "[earlier summary] is the summary of what came before",
            "[system] lines are notes",
            "a [user] line that opens with a member's tag",
            "memory holds those",
            "You do not write memory",
        ] {
            assert!(text.contains(kept), "the prompt lost {kept:?}");
        }
        assert!(
            text.ends_with("--- 3 ENTRIES TO SUMMARIZE ---\n[user] hi"),
            "{text}"
        );
    }

    /// The standing instruction goes into every summary; a focus is added
    /// beside it, never instead; blank ones add nothing.
    #[test]
    fn the_standing_instruction_and_a_focus_are_both_added() {
        let both = ask(Some(" Keep every dice roll. "), Some("the trip"));
        assert!(both.contains("Standing instructions for every summary: Keep every dice roll."));
        assert!(both.contains("For this summary, focus especially on: the trip"));
        assert_eq!(ask(Some("  "), Some("")), ask(None, None));
    }

    #[test]
    fn a_long_line_is_cut() {
        let line = transcript_line("ling", &"字".repeat(LINE_CHARS + 5));
        assert!(line.starts_with("[ling] 字") && line.ends_with("...[truncated]"));
        assert_eq!(line.chars().filter(|c| *c == '字').count(), LINE_CHARS);
        assert_eq!(transcript_line("user", "hi"), "[user] hi");
    }

    #[test]
    fn an_earlier_summary_is_known_by_its_header() {
        assert!(is_summary_text(&summary_row_text(3, "S")));
        assert!(!is_summary_text("[Ling]: hi"));
    }
}
