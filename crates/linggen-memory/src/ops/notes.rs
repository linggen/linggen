//! By night, a day's notes become facts (`doc/memory-spec.md` § "By night:
//! notes become facts"): what the store does for the dream, and holds it to.
//!
//! - **Its subject's fact is handed out with a note** ([`page`]): a page of a
//!   day carries which rows are of the person's life ([`is_life_note`]) and the
//!   facts already standing near them, so that a subject has one row.
//! - **A note stays, under its fact** ([`gather`]): `superseded_by` on a live
//!   note names the fact that says it; when that fact is replaced by a newer one
//!   the note follows ([`follow`]), and when it is forgotten the note goes too
//!   ([`forget`]).
//! - **Nothing vanishes silently** ([`Settled`]): a page is closed only when
//!   each of its life notes is in a fact or was dropped with a reason, which the
//!   day's record keeps. A run that will not say is asked [`ASKED`] times; then
//!   the page closes and the record says so, or one stubborn day would hold up
//!   every later one. The note itself lives its year either way.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::bars::about_the_person;
use crate::memory::store::cosine_similarity;
use crate::memory::{AccountScope, Filters, Memory as Row, Origin, SortOrder, Tier};
use crate::ops::memory::dto::fact_public;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// How near a fact stands to a note to be handed out with it, and how many
/// for one note. Low on purpose: the dream reads them and judges.
const NEAR: f32 = 0.45;
const FACTS_A_NOTE: usize = 2;
/// The refusals of one page before it closes without an answer.
const ASKED: u32 = 2;
/// What the record says of a note no run accounted for.
const NO_REASON: &str = "the run gave no reason";
/// A reason is one line.
const MAX_WHY: usize = 160;

/// A note the dream owes an answer for: short-term, about the person's life.
pub(crate) fn is_life_note(row: &Row) -> bool {
    row.tier == Tier::Episodic && about_the_person(row)
}

/// One note left out of every fact, and why.
#[derive(Debug, Clone, Deserialize)]
pub struct Dropped {
    pub id: String,
    #[serde(default)]
    pub why: String,
}

/// What a page's `done` came to.
pub(crate) enum Settled {
    /// These notes are in no fact and have no reason yet.
    Owed(Vec<String>),
    /// Every note is accounted for; the reasons, by id.
    All(BTreeMap<String, String>),
}

/// Hold a page's life notes against what the dream said of them. `asked` is
/// how often this page was refused before.
pub(crate) fn settle<'a>(notes: impl Iterator<Item = &'a Row>, dropped: &[Dropped], asked: u32) -> Settled {
    let why: BTreeMap<&str, &str> = dropped
        .iter()
        .map(|d| (d.id.trim(), d.why.trim()))
        .filter(|(_, why)| !why.is_empty())
        .collect();
    let mut reasons = BTreeMap::new();
    let mut owed = Vec::new();
    for note in notes.filter(|n| is_life_note(n) && n.superseded_by.is_none()) {
        match why.get(note.id.as_str()) {
            Some(why) => {
                reasons.insert(note.id.clone(), why.chars().take(MAX_WHY).collect());
            }
            None => owed.push(note.id.clone()),
        }
    }
    if !owed.is_empty() && asked < ASKED {
        return Settled::Owed(owed);
    }
    reasons.extend(owed.into_iter().map(|id| (id, NO_REASON.to_string())));
    Settled::All(reasons)
}

/// The rows of an open page as the dream reads them, and the facts of the
/// person that stand near its life notes: its own (`from=agent`) alone, since
/// a row in the person's words is not replaced while a day is judged.
pub(crate) async fn page(state: &Memory, rows: &[&Row], whose: &AccountScope) -> Result<(Vec<Value>, Vec<Value>), MemError> {
    let shown = rows
        .iter()
        .map(|row| {
            let mut v = fact_public(row);
            if is_life_note(row) {
                v["life"] = json!(true);
            }
            v
        })
        .collect();
    let notes: Vec<&Vec<f32>> = rows.iter().filter(|r| is_life_note(r)).filter_map(|r| r.vector.as_ref()).collect();
    if notes.is_empty() {
        return Ok((shown, Vec::new()));
    }
    let mut facts = state.store.list(&Filters::of(whose.clone()), SortOrder::Newest, usize::MAX, 0).await?;
    facts.retain(|f| f.origin == Origin::Agent && about_the_person(f));
    let mut near = BTreeSet::new();
    for note in notes {
        let mut by: Vec<(f32, usize)> = facts
            .iter()
            .enumerate()
            .filter_map(|(at, f)| Some((cosine_similarity(note, f.vector.as_ref()?), at)))
            .filter(|(score, _)| *score >= NEAR)
            .collect();
        by.sort_by(|a, b| b.0.total_cmp(&a.0));
        near.extend(by.iter().take(FACTS_A_NOTE).map(|(_, at)| *at));
    }
    let said = near
        .into_iter()
        .map(|at| json!({"id": facts[at].id, "content": facts[at].content}))
        .collect();
    Ok((shown, said))
}

/// The notes a fact was written from, now under it. Only the writer's own.
pub(crate) async fn gather(state: &Memory, notes: &[String], fact: &str, whose: &AccountScope) -> Result<Vec<String>, MemError> {
    let mut own = Vec::new();
    for id in notes {
        if state.episodic.get(id).await?.is_some_and(|n| whose.admits(&n) && is_life_note(&n)) {
            own.push(id.clone());
        }
    }
    Ok(state.episodic.put_in_fact(&own, fact).await?)
}

/// The live notes under a fact.
async fn under(state: &Memory, fact: &str) -> Result<Vec<String>, MemError> {
    let filters = Filters { superseded_by: Some(fact.to_string()), ..Filters::of(AccountScope::Any) };
    let rows = state.episodic.list(&filters, SortOrder::Oldest, usize::MAX, 0).await?;
    Ok(rows.into_iter().filter(|r| r.expired_at.is_none()).map(|r| r.id).collect())
}

/// `old` was replaced by `new`: its notes go with it.
pub(crate) async fn follow(state: &Memory, old: &str, new: &str) -> Result<(), MemError> {
    let notes = under(state, old).await?;
    state.episodic.put_in_fact(&notes, new).await?;
    Ok(())
}

/// The fact was forgotten: so are the notes it was made of.
pub(crate) async fn forget(state: &Memory, fact: &str) -> Result<usize, MemError> {
    let notes = under(state, fact).await?;
    for id in &notes {
        state.episodic.delete(id).await?;
    }
    Ok(notes.len())
}
