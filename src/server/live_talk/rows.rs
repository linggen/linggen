//! What was said in a live talk, kept as rows of its session: each line once,
//! by its id, with its speaker, in the place the talk stands in. The talk's
//! turn is running, so its place is the one a row saved now takes
//! (`SessionStore::running_places`). Writing never waits behind a call: it
//! does not need the engine.

use super::{Refusal, Talk};
use crate::server::chat::helpers::persist_spoken_line;
use crate::server::chat::{client_id_of, person_is_here};
use crate::server::ServerState;
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Who {
    Person,
    /// The voice: only as much as was heard.
    Ling,
}

/// One line of the talk.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Line {
    /// The page's id for it. Sent again, it is the same line.
    id: String,
    who: Who,
    text: String,
    /// Hers only: the card (`card-…`) this line asked aloud, heard at least
    /// in part (the page knows; the voice never says it). From here on the
    /// person's words may answer it (`text_side`).
    #[serde(default)]
    pub(super) asks: Option<String>,
}

impl Line {
    /// The card this line asked aloud: hers, marked by the page, and putting
    /// a question. THE ONE place that says a line asked a card, for every
    /// page (shared/live-talk.js, 灵语's live.js, the phone's live_talk.dart
    /// mark any reply to the card's note): "It's already done." or "Great,
    /// noted." asked nothing, and a "yes" after it must never answer a
    /// permission card (seen 2026-12-18). Not asked: her spoken answer is
    /// refused and the page asks again (`card_unasked`).
    pub(super) fn asked_card(&self) -> Option<&str> {
        let hers = self.her_question().is_some();
        self.asks.as_deref().map(str::trim).filter(|_| hers)
    }

    /// Hers, putting a question: her words, which may name a card she was
    /// shown (`Talk::she_asked`) whether or not the page marked them.
    pub(super) fn her_question(&self) -> Option<&str> {
        let puts_a_question = self.text.contains(['?', '？', '吗']);
        (self.who == Who::Ling && puts_a_question).then_some(self.text.as_str())
    }
}

/// The rows of a talk's session.
#[derive(Default)]
pub(super) struct Said {
    /// The ids of the lines kept, those of earlier talks with them.
    kept: HashSet<String>,
    closed: bool,
}

impl Said {
    /// The talk's turn is ending: nothing more of it is kept.
    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }
}

/// The longest one line may be.
pub(super) const MAX_LINE_CHARS: usize = 8_000;

/// Lines a page may send: each with an id a row can carry, and words of a
/// length a person or a voice says.
pub(super) fn checked(lines: &[Line]) -> Result<(), Refusal> {
    let fits = |line: &Line| client_id_of(&line.id).is_some() && line.text.chars().count() <= MAX_LINE_CHARS;
    lines.iter().all(fits).then_some(()).ok_or(Refusal::BadRequest)
}

impl Talk {
    /// Know the lines the session holds already: a page that came back sends
    /// again what it had no answer for.
    pub(super) async fn read_lines_kept(&self, state: &ServerState) {
        let rows = state.manager.global_sessions.get_chat_history(&self.session).unwrap_or_default();
        self.said.lock().await.kept.extend(rows.into_iter().filter_map(|row| row.client_id));
    }

    /// Keep `lines`, in their order; a line kept before stays as it is. The
    /// ids now kept, for the page to forget.
    /// No line kept here starts the text side, theirs or hers (Hanli
    /// 2026-12-21: the voice answers by herself; the text side works on what
    /// she hands it, `watch.rs`). Lock: the system test
    /// `live_talk::a_spoken_line_starts_no_look_and_silence_opens_no_turn`.
    pub(super) async fn say(self: &Arc<Self>, state: &Arc<ServerState>, lines: &[Line]) -> Result<Vec<String>, Refusal> {
        checked(lines)?;
        let mut said = self.said.lock().await;
        if said.closed {
            return Err(Refusal::Ended(self.ended()));
        }
        let mut kept = Ok(());
        for line in lines.iter().filter(|line| !line.text.trim().is_empty()) {
            if said.kept.contains(line.id.trim()) {
                continue;
            }
            if !self.keep(state, line).await {
                kept = Err(Refusal::NotSaved);
                break;
            }
            if let Some(question) = line.her_question() {
                // Unread, no mark: a mark at row 0 would let any earlier word answer.
                if let Ok((rows, _)) = state.manager.global_sessions.rows_since(&self.session, usize::MAX) {
                    if let Some(card) = line.asked_card() {
                        self.card_asked(card, rows);
                    }
                    self.she_asked(question, rows);
                }
            }
            said.kept.insert(line.id.trim().to_string());
        }
        drop(said);
        kept.map(|()| lines.iter().map(|line| line.id.clone()).collect())
    }

    /// One line as a row of the voice side: the person's is theirs, heard;
    /// hers holds the talk's run.
    async fn keep(&self, state: &ServerState, line: &Line) -> bool {
        let (store, events, agent) = (&state.manager.global_sessions, &state.events_tx, self.agent.as_str());
        let (id, text) = (line.id.trim(), line.text.trim());
        // Heard already; what stays in the thread is still checked.
        let talk = crate::crisis_numbers::Talk::here(std::iter::empty());
        let checked = crate::crisis_numbers::checked(text, &talk);
        let text = if line.who == Who::Ling { checked.as_str() } else { text };
        let from = match line.who {
            Who::Ling => agent,
            Who::Person => {
                person_is_here(state);
                self.asked_anew();
                let place = store.running_places.of(&self.session, crate::engine::side::Side::Voice);
                let skill = place.as_ref().and_then(|place| place.skill.as_deref());
                crate::server::left_alone::heard(state, self.account.clone(), skill, text).await;
                "user"
            }
        };
        let run = self.run();
        persist_spoken_line((store, events), (agent, from, text), &self.session, id, run.as_deref())
    }

    /// The turn is ending: what is said from here on is not of this talk, and
    /// its page sends it with the next one it opens.
    pub(super) async fn close_lines(&self) {
        self.said.lock().await.closed = true;
    }
}
