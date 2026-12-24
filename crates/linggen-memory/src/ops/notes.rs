//! By night, a day's notes become facts (`doc/memory-spec.md` § "By night:
//! notes become facts"): what the store does for the dream, and holds it to.
//!
//! - **Its subject's fact is handed out with a note** ([`page`]): a page of a
//!   day carries which rows are of the person's life ([`is_life_note`]) and the
//!   facts already standing near them, so that a subject has one row.
//! - **A note stays, under its fact** ([`taken`]): `superseded_by` on a live
//!   note names the fact that says it; when that fact is replaced by a newer one
//!   the note follows ([`follow`]), and when the person forgets it the note goes too
//!   ([`deleted`]). Recalled unasked, the two are one row ([`folded`]).
//! - **No fact without its notes**: a fact written from a note that does not
//!   exist is refused ([`taken`]). A local model had skipped the page and told of
//!   a phone and a sore back nobody had mentioned, ids and all.
//! - **Nothing vanishes silently** ([`Settled`]): a page is closed only when
//!   each of its life notes is in a fact or was dropped with a reason, which the
//!   day's record keeps. A run that will not say is asked [`ASKED`] times; then
//!   the page closes and the record says so, or one stubborn day would hold up
//!   every later one. The note itself lives its year either way.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::bars::about_the_person;
use crate::memory::hybrid::Hit;
use crate::memory::store::cosine_similarity;
use crate::memory::{AccountScope, Filters, Memory as Row, Origin, SortOrder, Tier};
use crate::ops::memory::dto::{fact_public, AddRequest};
use crate::ops::memory::write::locate_row;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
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
/// Said when an agent deleted a fact whose notes still say it.
const NOTES_LEFT: &str = "The notes this fact was written from are still there. If the person asked to forget it, delete them too; if not, the fact was no copy of them: write it again.";
/// Said when the dream names a note that is not there.
const UNREAD: &str = "Nothing was written. Open the day's page (remember_day, page=open) and write only what its rows say, with their ids.";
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

/// A list the dream sends (`notes`, `dropped`), as a list or, as a small local
/// model writes it, as text.
pub(crate) fn list_or_text<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    de: D,
) -> Result<Vec<T>, D::Error> {
    let mut sent = Value::deserialize(de)?;
    while let Value::String(text) = &sent {
        sent = match serde_json::from_str(text.trim()) {
            Ok(read) => read,
            Err(_) if text.trim().is_empty() => Value::Null,
            Err(_) => json!([text.trim()]),
        };
    }
    match sent {
        Value::Null => Ok(Vec::new()),
        one @ Value::Object(_) => serde_json::from_value(json!([one])),
        list => serde_json::from_value(list),
    }
    .map_err(D::Error::custom)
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
pub(crate) fn settle<'a>(
    notes: impl Iterator<Item = &'a Row>,
    dropped: &[Dropped],
    asked: u32,
) -> Settled {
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
pub(crate) async fn page(
    state: &Memory,
    rows: &[&Row],
    whose: &AccountScope,
) -> Result<(Vec<Value>, Vec<Value>), MemError> {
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
    let notes: Vec<&Vec<f32>> = rows
        .iter()
        .filter(|r| is_life_note(r))
        .filter_map(|r| r.vector.as_ref())
        .collect();
    if notes.is_empty() {
        return Ok((shown, Vec::new()));
    }
    let mut facts = state
        .store
        .list(
            &Filters::of(whose.clone()),
            SortOrder::Newest,
            usize::MAX,
            0,
        )
        .await?;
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

/// The notes the dream writes this long-term fact from, taken out of its
/// call: those it names in `notes`, and any it names in `replace_ids`, since a
/// note is never replaced by its fact. Only the writer's own. An id that names
/// no row refuses the write: the fact was made from a note nobody wrote. It is
/// in the dream's words, so that a later night may write it anew, unless it is
/// one note word for word.
pub(crate) async fn taken(
    state: &Memory,
    req: &mut AddRequest,
    losers: &mut Vec<Row>,
    whose: &AccountScope,
) -> Result<Vec<String>, MemError> {
    let named = std::mem::take(&mut req.notes);
    if !req.dream || !matches!(req.tier, Some(Tier::Semantic | Tier::Core)) {
        return Ok(Vec::new());
    }
    let mut ids: Vec<String> = losers
        .iter()
        .filter(|r| is_life_note(r))
        .map(|r| r.id.clone())
        .collect();
    losers.retain(|r| !is_life_note(r));
    req.replace_ids.retain(|id| !ids.contains(id));
    let mut verbatim = false;
    for id in named {
        let Some(note) = locate_row(state, &id).await?.filter(|n| whose.admits(n)) else {
            return Err(MemError::bad_request(format!(
                "NO SUCH NOTE: {id}. {UNREAD}"
            )));
        };
        if !is_life_note(&note) {
            continue;
        }
        verbatim |= note.content.trim() == req.content.trim();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if !ids.is_empty() && !verbatim {
        req.from = Some(Origin::Agent);
    }
    Ok(ids)
}

/// The live notes under a fact.
async fn under(state: &Memory, fact: &str) -> Result<Vec<Row>, MemError> {
    let filters = Filters {
        superseded_by: Some(fact.to_string()),
        ..Filters::of(AccountScope::Any)
    };
    let mut rows = state
        .episodic
        .list(&filters, SortOrder::Oldest, usize::MAX, 0)
        .await?;
    rows.retain(|r| r.expired_at.is_none());
    Ok(rows)
}

fn ids(notes: &[Row]) -> Vec<String> {
    notes.iter().map(|n| n.id.clone()).collect()
}

/// `old` was replaced by `new`: its notes go with it.
pub(crate) async fn follow(state: &Memory, old: &str, new: &str) -> Result<(), MemError> {
    let notes = ids(&under(state, old).await?);
    state.episodic.put_in_fact(&notes, Some(new)).await?;
    Ok(())
}

/// The fact was deleted. By the person's own hand its notes go with it: they
/// want it forgotten. An agent may only have taken it for a copy of its notes,
/// so there they stay, free again, and its answer names them for the case that
/// the person asked. What the answer says of it.
pub(crate) async fn deleted(
    state: &Memory,
    fact: &str,
    by_the_person: bool,
    done: &mut Value,
) -> Result<(), MemError> {
    let notes = under(state, fact).await?;
    if notes.is_empty() {
        return Ok(());
    }
    if by_the_person {
        for note in &notes {
            state.episodic.delete(&note.id).await?;
        }
        done["notes_removed"] = json!(notes.len());
        return Ok(());
    }
    state.episodic.put_in_fact(&ids(&notes), None).await?;
    done["notes_left"] = notes
        .iter()
        .map(|n| json!({"id": n.id, "content": n.content}))
        .collect();
    done["note"] = json!(NOTES_LEFT);
    Ok(())
}

/// Rows a recall brings unasked, `limit` of them: a note beside the fact that
/// says it is the same thing twice, so the fact stands once, where the nearer
/// of the two stood.
pub(crate) fn folded(hits: Vec<Hit>, limit: usize) -> Vec<Hit> {
    let place = |h: &Hit| {
        let fact = h
            .memory
            .superseded_by
            .as_deref()
            .filter(|_| h.memory.tier == Tier::Episodic);
        fact.and_then(|fact| hits.iter().position(|f| f.memory.id == fact))
    };
    let mut order: Vec<usize> = Vec::new();
    for (at, hit) in hits.iter().enumerate() {
        let at = place(hit).unwrap_or(at);
        if order.len() < limit && !order.contains(&at) {
            order.push(at);
        }
    }
    let mut hits: Vec<Option<Hit>> = hits.into_iter().map(Some).collect();
    order.into_iter().filter_map(|at| hits[at].take()).collect()
}
