//! The world's memory: the one the engine under test hosts in its own
//! process, over the world's `LINGGEN_HOME` store, at `/mem` on the engine's
//! port (`memory_host`). No second process.
//!
//! Without the embedding model (the default) `session_start`, `list` and the
//! MCP door work; an add or a search fails fast (the model load is refused
//! offline). A test that needs rows asks for the model — cloned from the
//! person's own Hugging Face cache, never linked — and seeds them once the
//! engine is up; that costs a few seconds, so few tests do.

use super::home::{render, Home, Vars};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Memory {
    pub url: String,
}

/// The person's cached embedding model (`hub/models--…`), when it is there.
fn embedding_model_cache() -> Option<PathBuf> {
    let model = dirs::home_dir()?
        .join(".cache/huggingface/hub")
        .join(MODEL_DIR);
    model.is_dir().then_some(model)
}

/// The model's folder in a Hugging Face hub cache.
const MODEL_DIR: &str = "models--Qwen--Qwen3-Embedding-0.6B";

/// The address of the memory an engine on `port` hosts.
pub fn url_on(port: u16) -> String {
    format!("http://127.0.0.1:{port}/mem")
}

/// Whether this machine can run the tests that embed.
pub fn embedder_available() -> bool {
    embedding_model_cache().is_some()
}

impl Memory {
    /// Get the world's home ready for its memory (the model, when asked for)
    /// before the engine starts.
    pub fn prepare(home: &Home, with_embedder: bool) {
        if with_embedder {
            clone_model(home);
        }
    }

    /// The memory the engine on `port` hosts.
    pub fn hosted(port: u16) -> Self {
        Self { url: url_on(port) }
    }

    /// Wait until the memory has loaded its embedding model. Before that a
    /// search is refused and a write is kept for later, without an id: on a
    /// busy machine a test that seeds at once would find no row.
    pub async fn until_loaded(&self) {
        let http = reqwest::Client::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        loop {
            let answer = http
                .post(format!("{}/api/memory/search", self.url))
                .json(&json!({"query": "ready"}))
                .timeout(Duration::from_secs(60))
                .send()
                .await;
            let last = match answer {
                Ok(resp) => resp.json::<Value>().await.unwrap_or_default(),
                Err(e) => json!(e.to_string()),
            };
            if last["ok"] == json!(true) {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "memory never loaded its model: {last}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// POST one memory verb; the envelope's `data`, or a panic naming why.
    pub async fn call(&self, verb: &str, body: Value) -> Value {
        let resp: Value = reqwest::Client::new()
            .post(format!("{}/api/memory/{verb}", self.url))
            .json(&body)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .unwrap_or_else(|e| panic!("memory {verb}: {e}"))
            .json()
            .await
            .unwrap_or_else(|e| panic!("memory {verb} body: {e}"));
        if resp["ok"] != json!(true) {
            panic!("memory {verb} refused: {resp}");
        }
        resp["data"].clone()
    }

    /// Seed `tests/fixtures/memory/<file>` (placeholders rendered). Needs the
    /// embedding model.
    pub async fn seed(&self, file: &str, vars: &Vars) -> usize {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/memory")
            .join(file);
        let text = std::fs::read_to_string(&path).expect("read the memory fixture");
        let mut rows: Value =
            serde_json::from_str(&render(&text, vars)).expect("memory fixture JSON");
        let n = rows["facts"].as_array().map_or(0, Vec::len);
        // The store puts a row in core or semantic only for the person's own
        // "remember this" (or the dream), and takes a `summary` only from the
        // dream: a seeded fixture stands in for both.
        for fact in rows["facts"].as_array_mut().into_iter().flatten() {
            fact["user_directed"] = json!(true);
            fact["dream"] = json!(true);
        }
        self.call("add_batch", rows).await;
        n
    }
}

/// A model that never finishes loading: its `config.json` is a pipe the
/// engine's load waits on, as it waits for a first download. Call before the
/// engine starts. [`release_model`] ends the wait.
pub fn hold_model(home: &Home) {
    let snapshot = if embedder_available() {
        clone_model(home);
        held_snapshot(home)
    } else {
        let model = home.model_cache().join("hub").join(MODEL_DIR);
        std::fs::create_dir_all(model.join("refs")).expect("refs");
        std::fs::write(model.join("refs/main"), "held").expect("a ref");
        let snapshot = model.join("snapshots/held");
        std::fs::create_dir_all(&snapshot).expect("a snapshot");
        for name in ["tokenizer.json", "model.safetensors"] {
            pipe(&snapshot.join(name));
        }
        snapshot
    };
    let _ = std::fs::remove_file(snapshot.join("config.json"));
    pipe(&snapshot.join("config.json"));
}

/// Hand a held load the model's real config, so it goes on and ends. Only on
/// a machine that has the model ([`embedder_available`]).
pub fn release_model(home: &Home) {
    let config = std::fs::read_dir(embedding_model_cache().expect("the model").join("snapshots"))
        .expect("snapshots")
        .map(|e| e.expect("a snapshot").path().join("config.json"))
        .find(|p| p.exists())
        .expect("the model's config");
    std::fs::write(held_snapshot(home).join("config.json"), std::fs::read(config).expect("config")).expect("release");
}

/// The snapshot the home's model cache points at.
fn held_snapshot(home: &Home) -> PathBuf {
    let model = home.model_cache().join("hub").join(MODEL_DIR);
    let main = std::fs::read_to_string(model.join("refs/main")).expect("the model's ref");
    model.join("snapshots").join(main.trim())
}

fn pipe(at: &Path) {
    let made = std::process::Command::new("/usr/bin/mkfifo").arg(at).status().expect("mkfifo");
    assert!(made.success(), "no pipe at {}", at.display());
}

/// The person's cached model, cloned into `<home>/.cache/huggingface/hub`:
/// `refs/` and each snapshot file as a real file of its own (the snapshot's
/// blob resolved), so nothing memory writes there — a lock, a fetch, a
/// refreshed ref — can reach the person's cache. `fs::copy` clones on APFS
/// (copy-on-write: instant, no extra space); elsewhere it is a full copy.
fn clone_model(home: &Home) {
    let Some(real) = embedding_model_cache() else {
        panic!("no embedding model in ~/.cache/huggingface — check embedder_available() first");
    };
    let ours = home.model_cache().join("hub").join(MODEL_DIR);
    clone_files(&real.join("refs"), &ours.join("refs"));
    clone_files(&real.join("snapshots"), &ours.join("snapshots"));
}

/// Copy `from` into `to`, following links: every file arrives as a real file.
fn clone_files(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a model cache dir");
    for entry in std::fs::read_dir(from).expect("read the model cache") {
        let path = entry.expect("a model cache entry").path();
        let dest = to.join(path.file_name().expect("a file name"));
        if path.is_dir() {
            clone_files(&path, &dest);
        } else {
            let blob = path.canonicalize().expect("resolve a model file");
            std::fs::copy(&blob, &dest).expect("clone a model file");
        }
    }
}
