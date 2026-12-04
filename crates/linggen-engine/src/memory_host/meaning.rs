//! How near a text is to others by meaning, asked of the model memory
//! already keeps loaded: what `find_tools` ranks by (`engine::catalogue`).
//!
//! It never loads the model and never makes a turn wait for it. A text's
//! vector is computed once per process, in the background ([`learn`]); until
//! every text has one, [`nearness`] says nothing and the caller goes by words.

use super::call::open_store;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

static VECTORS: LazyLock<Mutex<HashMap<String, Arc<Vec<f32>>>>> = LazyLock::new(Default::default);
static LEARNING: AtomicBool = AtomicBool::new(false);

/// Texts in one pass of the model. Memory's own search waits for its turn
/// behind a pass, so a pass is short.
const PASS: usize = 4;

fn unknown(texts: &[String]) -> Vec<String> {
    let known = VECTORS.lock().unwrap();
    texts.iter().filter(|t| !known.contains_key(*t)).cloned().collect()
}

/// Compute the vectors `texts` lack, in the background, one run at a time.
/// What is no longer among them is forgotten.
pub(crate) fn learn(texts: Vec<String>) {
    let new = unknown(&texts);
    if new.is_empty() {
        return;
    }
    let Some((store, runtime)) = open_store() else { return };
    if LEARNING.swap(true, Ordering::SeqCst) {
        return;
    }
    runtime.spawn(async move {
        let _done = Done;
        let Some(model) = store.embedder_if_ready().await else { return };
        for pass in new.chunks(PASS) {
            match model.clone().embed_passages(pass.to_vec()).await {
                Ok(vectors) => VECTORS
                    .lock()
                    .unwrap()
                    .extend(pass.iter().cloned().zip(vectors.into_iter().map(Arc::new))),
                Err(e) => {
                    tracing::warn!("finding tools by meaning: {e:#}");
                    break;
                }
            }
        }
        let wanted: HashSet<String> = texts.into_iter().collect();
        let mut known = VECTORS.lock().unwrap();
        if known.len() > 2 * wanted.len() {
            known.retain(|text, _| wanted.contains(text));
        }
    });
}

/// A run over, however it ended.
struct Done;
impl Drop for Done {
    fn drop(&mut self) {
        LEARNING.store(false, Ordering::SeqCst);
    }
}

/// The cosine of `query` to each of `texts`, in their order; `None` when the
/// model is not ready or a text is not learned yet (it is being learned now).
pub(crate) async fn nearness(query: &str, texts: &[String]) -> Option<Vec<f32>> {
    let known: Option<Vec<Arc<Vec<f32>>>> = {
        let vectors = VECTORS.lock().unwrap();
        texts.iter().map(|t| vectors.get(t).cloned()).collect()
    };
    let Some(known) = known else {
        learn(texts.to_vec());
        return None;
    };
    let (store, runtime) = open_store()?;
    let query = query.to_string();
    let ask = async move { store.embedder_if_ready().await?.embed_query_serialized(query).await.ok() };
    let asked = runtime.spawn(ask).await.ok()??;
    let dot = |v: &Arc<Vec<f32>>| asked.iter().zip(v.iter()).map(|(a, b)| a * b).sum();
    Some(known.iter().map(dot).collect())
}
