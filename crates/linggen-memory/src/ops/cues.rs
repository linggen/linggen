//! What a fact about the person is for, so that it comes back when it is
//! needed (`doc/memory-spec.md` § "It must come back"): the dream's `cues`
//! verb, and the uses' own vectors a search is compared with.
//!
//! The verb hands out the facts that wait and the list of uses, and takes the
//! dream's answer. A fact waits when nothing was read out of the words it has
//! now, or when the list has grown since. It is a night's few rows
//! ([`NIGHTLY`]), the newest first; the rest waits for the next night. Rows of
//! work are never handed out nor written (`memory::bars::about_the_person`).

use crate::embed::Embedder;
use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::bars::about_the_person;
use crate::memory::store::{cosine_similarity, Cue};
use crate::memory::{
    uses, AccountScope, Filters, Memory as Row, MemoryStore, MemoryType, SortOrder, Tier,
};
use crate::ops::memory::dto::AccountScopeDTO;
use chrono::Utc;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// The most facts one night fills, whatever is asked.
const NIGHTLY: usize = 20;
/// The most keywords a fact keeps, and the longest one kept, in characters.
const MAX_KEYWORDS: usize = 10;
const MAX_KEYWORD_CHARS: usize = 40;
/// Both tables are small enough to be read whole, as the other scans do.
const SCAN_LIMIT: usize = 100_000;

// ── the uses' vectors ───────────────────────────────────────────────────────

/// Each use's words, embedded; unset until the warm-up has done it.
pub(crate) type UseVectors = OnceLock<HashMap<&'static str, Vec<f32>>>;

/// Embed the list, one use at a time so that a turn's own question gets in
/// between. Runs once, in the background, after the model is warm. Until it is
/// done a search goes by text and keywords alone; it never waits.
pub(crate) async fn embed_uses(state: &Memory) {
    let Some(model) = state.embedder_if_ready().await else {
        return;
    };
    match use_vectors(&model).await {
        Ok(vectors) => {
            let _ = state.uses.set(vectors);
        }
        Err(e) => tracing::warn!("memory: the uses are not embedded: {e:?}"),
    }
}

async fn use_vectors(model: &Arc<Embedder>) -> anyhow::Result<HashMap<&'static str, Vec<f32>>> {
    let mut out = HashMap::new();
    for one in uses::all() {
        out.insert(
            one.id.as_str(),
            Arc::clone(model).embed_passage(one.words()).await?,
        );
    }
    Ok(out)
}

/// How near a question is to each use, by id: empty while they are not ready.
pub(crate) fn nearness(state: &Memory, question: &[f32]) -> HashMap<&'static str, f32> {
    let Some(vectors) = state.uses.get() else {
        return HashMap::new();
    };
    vectors
        .iter()
        .map(|(id, v)| (*id, cosine_similarity(question, v)))
        .collect()
}

// ── the verb ────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct CuesRequest {
    /// The dream's answer. Without it the call hands out what waits.
    #[serde(default)]
    rows: Vec<CueDTO>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(flatten)]
    scope: AccountScopeDTO,
}

#[derive(Debug, Deserialize)]
struct CueDTO {
    id: String,
    #[serde(default, deserialize_with = "words")]
    keywords: Vec<String>,
    #[serde(default, deserialize_with = "words")]
    uses: Vec<String>,
}

/// A list of words, or the one string with commas a small model sends for it.
fn words<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Sent {
        List(Vec<String>),
        Line(String),
    }
    Ok(match Option::<Sent>::deserialize(de)? {
        None => Vec::new(),
        Some(Sent::List(list)) => list,
        Some(Sent::Line(line)) => line.split([',', '，', '、']).map(str::to_string).collect(),
    })
}

pub(in crate::ops) async fn cues(state: &Memory, req: CuesRequest) -> Result<Value, MemError> {
    let whose = req.scope.scope();
    if req.rows.is_empty() {
        return hand_out(state, whose, req.limit.unwrap_or(NIGHTLY).min(NIGHTLY)).await;
    }
    take(state, whose, req.rows).await
}

/// The facts that wait, long-term before notes, never-filled ones before those
/// the list outgrew, the newest first; and the list to choose from.
async fn hand_out(state: &Memory, whose: AccountScope, limit: usize) -> Result<Value, MemError> {
    let facts = Filters {
        types: vec![MemoryType::Fact, MemoryType::Preference],
        ..Filters::of(whose)
    };
    let mut waiting = Vec::new();
    for store in [&state.store, &state.episodic] {
        waiting.extend(store.list(&facts, SortOrder::Newest, SCAN_LIMIT, 0).await?);
    }
    // A note under a fact is found by its fact.
    waiting.retain(|r| about_the_person(r) && waits(r) && (r.tier != Tier::Episodic || r.superseded_by.is_none()));
    waiting.sort_by_key(|r| (r.tier == Tier::Episodic, r.cued_at.is_some(), Reverse(r.activity_timestamp())));
    let rows: Vec<Value> = waiting
        .iter()
        .take(limit)
        .map(|r| {
            json!({
                "id": r.id,
                "happened": r.effective_timestamp().format("%Y-%m-%d").to_string(),
                "content": r.content,
            })
        })
        .collect();
    let mut out = json!({ "rows": rows, "waiting": waiting.len() });
    if !rows.is_empty() {
        out["uses"] = json!(uses::all().iter().map(uses::Use::line).collect::<Vec<_>>());
    }
    Ok(out)
}

fn waits(row: &Row) -> bool {
    row.cued_at.is_none_or(|at| at < uses::newest())
}

/// Keep what the dream said of each fact. What cannot be kept is named with
/// its reason, and the rest is kept.
async fn take(state: &Memory, whose: AccountScope, sent: Vec<CueDTO>) -> Result<Value, MemError> {
    let mut refused = Vec::new();
    let mut unknown = Vec::new();
    let mut kept: Vec<(Arc<MemoryStore>, Cue)> = Vec::new();
    for cue in sent {
        let Some((store, row)) = fact(state, &whose, &cue.id).await? else {
            refused.push(json!({ "id": cue.id, "why": "no such fact about the person" }));
            continue;
        };
        let mut ids = Vec::new();
        for named in cue.uses.iter().filter(|u| !u.trim().is_empty()) {
            match uses::find(named) {
                Some(found) if ids.contains(&found.id) => {}
                Some(found) => ids.push(found.id.clone()),
                None => unknown.push(named.clone()),
            }
        }
        let keywords = tidy(cue.keywords);
        if ids.is_empty() && keywords.is_empty() {
            refused.push(json!({ "id": cue.id, "why": "neither keywords nor uses of the list" }));
            continue;
        }
        kept.push((
            store,
            Cue {
                id: row.id,
                content: row.content,
                keywords,
                uses: ids,
                vector: None,
            },
        ));
    }
    embed(state, &mut kept).await?;
    let mut written = Vec::new();
    for store in [&state.store, &state.episodic] {
        let own: Vec<Cue> = kept
            .iter()
            .filter(|(s, _)| Arc::ptr_eq(s, store))
            .map(|(_, c)| c.clone())
            .collect();
        written.extend(store.put_cues(&own, Utc::now()).await?);
    }
    let mut out = json!({ "written": written });
    if !refused.is_empty() {
        out["refused"] = json!(refused);
    }
    if !unknown.is_empty() {
        out["not_in_the_list"] = json!(unknown);
    }
    Ok(out)
}

/// The keywords, as one passage for each row that has any.
async fn embed(state: &Memory, kept: &mut [(Arc<MemoryStore>, Cue)]) -> Result<(), MemError> {
    let mut with: Vec<&mut Cue> = kept
        .iter_mut()
        .map(|(_, c)| c)
        .filter(|c| !c.keywords.is_empty())
        .collect();
    if with.is_empty() {
        return Ok(());
    }
    let texts = with.iter().map(|c| c.keywords.join(", ")).collect();
    let vectors = state
        .embedder()
        .await?
        .embed_passages(texts)
        .await
        .map_err(MemError::internal)?;
    for (cue, vector) in with.iter_mut().zip(vectors) {
        cue.vector = Some(vector);
    }
    Ok(())
}

/// The live fact about the person `id` names, of `whose`, and its table.
async fn fact(
    state: &Memory,
    whose: &AccountScope,
    id: &str,
) -> Result<Option<(Arc<MemoryStore>, Row)>, MemError> {
    for store in [&state.store, &state.episodic] {
        let Some(row) = store.get(id).await? else {
            continue;
        };
        let ours = whose.admits(&row) && row.expired_at.is_none() && about_the_person(&row);
        return Ok(ours.then(|| (Arc::clone(store), row)));
    }
    Ok(None)
}

fn tidy(keywords: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in keywords {
        let word = word.trim();
        let fits = !word.is_empty() && word.chars().count() <= MAX_KEYWORD_CHARS;
        if fits && !out.iter().any(|w| w.eq_ignore_ascii_case(word)) {
            out.push(word.to_string());
        }
    }
    out.truncate(MAX_KEYWORDS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{Origin, Status, Tier};
    use crate::Who;

    async fn scratch() -> (tempfile::TempDir, Arc<Memory>) {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), "http://127.0.0.1:0".into())
            .await
            .unwrap();
        (dir, state)
    }

    async fn call(state: &Arc<Memory>, verb: &str, args: Value) -> Value {
        state
            .call(&Who::Owner, verb, args)
            .await
            .unwrap()
            .into_result()
            .unwrap()
    }

    fn fact_row(content: &str, tier: Tier) -> Row {
        let mut r = Row::new(content, MemoryType::Fact, Origin::User);
        r.tier = tier;
        r
    }

    fn ids(handed: &Value) -> Vec<&str> {
        handed["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn the_dream_is_handed_facts_about_the_person_and_no_work() {
        let (_dir, state) = scratch().await;
        let long = fact_row("Alex moved in June", Tier::Semantic);
        let short = fact_row("Alex was late for the car", Tier::Episodic);
        let mut filed = fact_row("the port is 9527", Tier::Semantic);
        filed.scope = Some("/w/a".into());
        let mut open = fact_row("call the bank", Tier::Episodic);
        open.status = Status::Todo;
        let mut other = fact_row("somebody else's", Tier::Semantic);
        other.account_id = Some("u2".into());
        state
            .store
            .insert(&[long.clone(), filed, other.clone()])
            .await
            .unwrap();
        state.episodic.insert(&[short.clone(), open]).await.unwrap();

        let handed = call(&state, "cues", json!({})).await;
        let mut got = ids(&handed);
        got.sort_unstable();
        let mut want = [long.id.as_str(), short.id.as_str()];
        want.sort_unstable();
        assert_eq!(got, want);
        assert_eq!(handed["uses"].as_array().unwrap().len(), uses::all().len());

        let said = call(&state, "cues", json!({"rows": [
            {"id": long.id, "keywords": ["relocation", "搬家", " Relocation "], "uses": ["taxes", "报税", "astrology"]},
            {"id": short.id, "keywords": "garage, 修车", "uses": "car"},
            {"id": other.id, "uses": ["taxes"]},
        ]})).await;
        assert_eq!(said["written"].as_array().unwrap().len(), 2, "{said}");
        assert_eq!(said["refused"][0]["id"], json!(other.id));
        assert_eq!(said["not_in_the_list"], json!(["astrology"]));

        let now = state.store.get(&long.id).await.unwrap().unwrap();
        assert_eq!(
            (now.keywords, now.uses),
            (
                vec!["relocation".to_string(), "搬家".into()],
                vec!["taxes".to_string()]
            )
        );
        assert!(now.keywords_vector.is_some());
        assert_eq!(now.updated_at, None, "its age and place stay");
        let now = state.episodic.get(&short.id).await.unwrap().unwrap();
        assert_eq!((now.keywords.len(), now.uses), (2, vec!["car".to_string()]));
        assert_eq!(
            call(&state, "cues", json!({})).await,
            json!({"rows": [], "waiting": 0})
        );
    }

    #[tokio::test]
    async fn new_words_or_a_longer_list_make_a_fact_wait_again() {
        let (_dir, state) = scratch().await;
        let row = fact_row("Alex moved in June", Tier::Semantic);
        state
            .store
            .insert(std::slice::from_ref(&row))
            .await
            .unwrap();
        call(
            &state,
            "cues",
            json!({"rows": [{"id": row.id, "keywords": ["relocation"], "uses": ["moving"]}]}),
        )
        .await;
        assert_eq!(call(&state, "cues", json!({})).await["waiting"], 0);

        // Another summary is no other words.
        call(
            &state,
            "update",
            json!({"id": row.id, "summary": "the move"}),
        )
        .await;
        assert_eq!(call(&state, "cues", json!({})).await["waiting"], 0);
        call(
            &state,
            "update",
            json!({"id": row.id, "content": "Alex moved in July", "user_directed": true}),
        )
        .await;
        assert_eq!(
            ids(&call(&state, "cues", json!({})).await),
            [row.id.as_str()]
        );
        let now = state.store.get(&row.id).await.unwrap().unwrap();
        assert_eq!(
            now.uses,
            ["moving"],
            "what it had serves until the dream comes"
        );

        let mut old = now;
        old.cued_at = Some(uses::newest() - chrono::Duration::days(1));
        assert!(waits(&old));
        old.cued_at = Some(Utc::now());
        assert!(!waits(&old));
    }

    #[tokio::test]
    async fn a_night_hands_out_its_few_the_newest_first() {
        let (_dir, state) = scratch().await;
        let rows: Vec<Row> = (0..NIGHTLY as i64 + 5)
            .map(|i| {
                let mut r = fact_row(&format!("fact {i}"), Tier::Semantic);
                r.created_at -= chrono::Duration::days(i);
                r
            })
            .collect();
        state.store.insert(&rows).await.unwrap();
        let handed = call(&state, "cues", json!({"limit": 500})).await;
        assert_eq!(ids(&handed).len(), NIGHTLY);
        assert_eq!(ids(&handed)[0], rows[0].id);
        assert_eq!(handed["waiting"], json!(rows.len()));
    }

    #[tokio::test]
    async fn the_uses_are_near_only_once_embedded() {
        let (_dir, state) = scratch().await;
        assert!(nearness(&state, &[1.0; 1024]).is_empty());
        state.embedder().await.unwrap();
        embed_uses(&state).await;
        assert_eq!(nearness(&state, &[1.0; 1024]).len(), uses::all().len());
    }
}
