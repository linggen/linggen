//! Binary media channel — bulk bytes over WebRTC, off the control channel.
//!
//! The `http_request` RPC on the control channel is a JSON envelope: bodies are
//! decoded as UTF-8, gzipped and base64'd. That is fine for text and hopeless
//! for photos — measured at ~0.4 MB/s, and binary arrives corrupted because the
//! UTF-8 decode is lossy. This channel carries the bytes themselves.
//!
//! One transfer at a time per channel, framed by text messages around the
//! binary chunks:
//!
//! ```text
//! → {"type":"put_begin","id","local_id","name","size","sha256","created_ms"[,"role"][,"account"]}
//! → <binary chunk> …                      (raw file bytes, in order)
//! → {"type":"put_end","id"}
//! ← {"type":"put_ok","id","bytes"} | {"type":"put_err","id","error"}
//! ```
//!
//! Downloads run the same way in reverse — the phone asks for an API path and
//! the daemon streams the response body as binary chunks:
//!
//! ```text
//! → {"type":"get","id","url"[,"from","tag"][,"account"]}
//! ← {"type":"get_begin","id","status","size"[,"from"][,"tag"]}
//! ← <binary chunk> …
//! ← {"type":"get_end","id"} | {"type":"get_err","id","error"}
//! → {"type":"get_stop","id"}              (the phone gave it up)
//! ```
//!
//! A download that broke off goes on: `from` is how many bytes the phone
//! holds, `tag` what `get_begin` called the file they are of. They go to the
//! route as `Range` and `If-Range`, so the route that serves the file decides
//! (`api::skill_sync::serve`): when `get_begin` answers with `from`, the
//! chunks are the rest and `size` is the rest's; without it they are the whole
//! file — it changed, or its route has no ranges. A Mac from before 3.3 knows
//! none of the three fields and sends the whole file, which is the same answer.
//!
//! A `get_stop` drops what still waits to be written and is answered with the
//! download's own `get_end` or `get_err`; the phone asks for the next file
//! after it, since the chunks carry no id. How much of a download is in the
//! pipe at once is `pacing`'s.
//!
//! A frame that names the account its phone is signed in to (`account`,
//! contract 2) is judged before it reaches this file
//! (`person::judge_frame_account`, doc/webrtc-spec.md § Identify).
//!
//! Completed uploads land through the same `finalize_ingest` the HTTP upload
//! uses, so archiving, the ledger, and the scan trigger behave identically no
//! matter which path carried the file.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// A transfer in flight on one peer's media channel.
pub(super) struct MediaTransfer {
    id: String,
    local_id: String,
    /// Which part of the photo this is (`api::media::photo`).
    role: String,
    name: String,
    declared_sha: String,
    declared_size: u64,
    created_ms: Option<i64>,
    /// Who sent it — captured at `put_begin` so a peer that identifies late,
    /// or drops mid-transfer, can't change the answer after the fact.
    by: Option<crate::server::api::pair::Actor>,
    /// The Photos backup it lands in — its sender's account's, fixed at
    /// `put_begin` for the same reason.
    media: crate::account::data::StoreRoot,
    tmp: PathBuf,
    file: tokio::fs::File,
    hasher: Sha256,
    received: u64,
}

impl MediaTransfer {}

/// Handle a text control frame. Returns a reply to send back, and possibly a
/// new in-flight transfer to hold.
pub(super) async fn handle_text(
    text: &str,
    current: &mut Option<MediaTransfer>,
    by: Option<crate::server::api::pair::Actor>,
    put_place: Option<crate::account::data::StoreRoot>,
) -> Option<String> {
    let msg: Value = serde_json::from_str(text).ok()?;
    match (msg.get("type").and_then(Value::as_str)?, put_place) {
        ("put_begin", None) => Some(
            json!({
                "type": "put_err",
                "id": msg.get("id").cloned().unwrap_or(Value::Null),
                "error": "not allowed",
            })
            .to_string(),
        ),
        ("put_begin", Some(media)) => {
            // A new transfer supersedes anything half-received: the phone only
            // starts one after the previous ack, so this means it gave up.
            if let Some(prev) = current.take() {
                let _ = tokio::fs::remove_file(&prev.tmp).await;
            }
            match begin(&msg, by, media).await {
                Ok(t) => {
                    *current = Some(t);
                    None
                }
                Err(e) => Some(
                    json!({
                        "type": "put_err",
                        "id": msg.get("id").cloned().unwrap_or(Value::Null),
                        "error": e.to_string(),
                    })
                    .to_string(),
                ),
            }
        }
        ("put_end", _) => {
            let t = current.take()?;
            Some(finish(t).await)
        }
        _ => None,
    }
}

/// Chunk size for downloads — 16 KiB, the message size every SCTP
/// implementation accepts.
const DOWNLOAD_CHUNK: usize = 16 * 1024;

/// The download a peer asked for last, so that it can be given up.
pub(super) struct MediaGet {
    id: String,
    given_up: Arc<AtomicBool>,
}

impl MediaGet {
    /// Stop it, when `text` is a `get_stop` of it; true when it is a
    /// `get_stop` at all.
    pub(super) fn stop(current: &Option<Self>, text: &str) -> bool {
        let Ok(msg) = serde_json::from_str::<Value>(text) else {
            return false;
        };
        if msg.get("type").and_then(Value::as_str) != Some("get_stop") {
            return false;
        }
        let id = msg.get("id").and_then(Value::as_str);
        if let Some(get) = current.as_ref().filter(|get| Some(get.id.as_str()) == id) {
            get.given_up.store(true, Ordering::Relaxed);
        }
        true
    }
}

/// Serve a `get`: fetch the path from our own API and stream the bytes back.
/// Runs off the str0m loop; chunks are handed to the writer as they're ready.
/// `None` when the message wasn't a `get`; inside, the download begun, if any.
pub(super) fn spawn_get(
    text: &str,
    port: u16,
    channel: str0m::channel::ChannelId,
    out: tokio::sync::mpsc::Sender<super::response::DcWrite>,
    (tunnel_mark, device): (&'static str, Option<String>),
    may_get: impl Fn(&str) -> Option<(String, crate::engine::permission::PermissionMode)>,
) -> Option<Option<MediaGet>> {
    let msg = serde_json::from_str::<Value>(text).ok()?;
    if msg.get("type").and_then(Value::as_str) != Some("get") {
        return None;
    }
    let (Some(id), Some(url)) = (
        msg.get("id").and_then(Value::as_str).map(String::from),
        msg.get("url").and_then(Value::as_str).map(String::from),
    ) else {
        return None;
    };
    if !get_allowed(&url) {
        let _ = out.try_send(super::response::DcWrite::text(
            channel,
            json!({"type": "get_err", "id": id, "error": "invalid url"}).to_string(),
        ));
        return Some(None);
    }
    // The same gate the control channel applies: a get is re-issued to
    // loopback, which the LAN gate trusts, so the peer's own standing decides
    // — and the URL is the one it was judged and sent as its person by.
    let Some((url, level)) = may_get(&url) else {
        let _ = out.try_send(super::response::DcWrite::text(
            channel,
            json!({"type": "get_err", "id": id, "error": "not allowed"}).to_string(),
        ));
        return Some(None);
    };

    let rest = rest_asked(&msg);
    tracing::info!("[media] get {url}{}", rest.as_ref().map(|r| format!(" from {}", r.0)).unwrap_or_default());
    let given_up = Arc::new(AtomicBool::new(false));
    let get = MediaGet {
        id: id.clone(),
        given_up: given_up.clone(),
    };
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let url = format!("http://127.0.0.1:{port}{url}");
        let mut req = super::control::loopback_request(&client, ("GET", &url, &Value::Null), tunnel_mark, device.as_deref(), level);
        if let Some((from, tag)) = rest {
            req = req
                .header(reqwest::header::RANGE, format!("bytes={from}-"))
                .header(reqwest::header::IF_RANGE, tag);
        }
        let result = match req.send().await {
            Ok(r) => relay_response(r, &id, channel, &out, &given_up).await,
            Err(e) => Err(format!("fetch: {e}")),
        };
        let done = match result {
            Ok(Some(n)) => {
                tracing::info!("[media] get done: {n} bytes");
                json!({"type": "get_end", "id": id})
            }
            Ok(None) => return, // peer gone
            Err(e) => json!({"type": "get_err", "id": id, "error": e}),
        };
        let _ = out
            .send(super::response::DcWrite::text(channel, done.to_string()))
            .await;
    });
    Some(Some(get))
}

/// The rest a `get` asks for: from which byte, and of which file.
fn rest_asked(msg: &Value) -> Option<(u64, reqwest::header::HeaderValue)> {
    let from = msg.get("from").and_then(Value::as_u64).filter(|n| *n > 0)?;
    let tag = msg.get("tag").and_then(Value::as_str)?;
    Some((from, reqwest::header::HeaderValue::from_str(tag).ok()?))
}

/// `get_begin` for `r`, its size not said yet: which part of the file it is
/// and what the file is called, when the route says so.
fn get_begin(r: &reqwest::Response, id: &str) -> Value {
    use reqwest::header::{CONTENT_RANGE, ETAG};
    let header = |name| r.headers().get(name).and_then(|v| v.to_str().ok());
    let mut begin = json!({"type": "get_begin", "id": id, "status": r.status().as_u16()});
    if r.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        let from = header(CONTENT_RANGE)
            .and_then(|v| v.strip_prefix("bytes ")?.split_once('-')?.0.parse::<u64>().ok());
        begin["from"] = json!(from);
    }
    if let Some(tag) = header(ETAG) {
        begin["tag"] = tag.into();
    }
    begin
}

/// Send `get_begin`, then the body as ≤16 KiB binary chunks. A body with a
/// declared length is streamed — a large file never sits whole in memory —
/// otherwise it is read first to learn its size. `Ok(None)` = peer gone; an
/// error once `given_up` is set.
async fn relay_response(
    r: reqwest::Response,
    id: &str,
    channel: str0m::channel::ChannelId,
    out: &tokio::sync::mpsc::Sender<super::response::DcWrite>,
    given_up: &Arc<AtomicBool>,
) -> Result<Option<u64>, String> {
    use super::response::DcWrite;
    use futures_util::StreamExt;
    let mut begin = get_begin(&r, id);
    let mut begin = |size: u64| {
        begin["size"] = size.into();
        DcWrite::text(channel, begin.to_string())
    };
    let chunk = |bytes: Vec<u8>| DcWrite::binary(channel, bytes).unless(given_up);
    let Some(size) = r.content_length() else {
        let bytes = r.bytes().await.map_err(|e| format!("read: {e}"))?;
        if out.send(begin(bytes.len() as u64)).await.is_err() {
            return Ok(None);
        }
        for piece in bytes.chunks(DOWNLOAD_CHUNK) {
            if out.send(chunk(piece.to_vec())).await.is_err() {
                return Ok(None);
            }
        }
        return Ok(Some(bytes.len() as u64));
    };
    if out.send(begin(size)).await.is_err() {
        return Ok(None);
    }
    let mut sent = 0u64;
    let mut buf = Vec::with_capacity(DOWNLOAD_CHUNK);
    let mut stream = r.bytes_stream();
    while let Some(piece) = stream.next().await {
        if given_up.load(Ordering::Relaxed) {
            return Err("given up".into());
        }
        let piece = piece.map_err(|e| format!("read: {e}"))?;
        let mut rest = &piece[..];
        while !rest.is_empty() {
            let take = (DOWNLOAD_CHUNK - buf.len()).min(rest.len());
            buf.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if buf.len() == DOWNLOAD_CHUNK {
                sent += buf.len() as u64;
                let full = std::mem::replace(&mut buf, Vec::with_capacity(DOWNLOAD_CHUNK));
                if out.send(chunk(full)).await.is_err() {
                    return Ok(None);
                }
            }
        }
    }
    if !buf.is_empty() {
        sent += buf.len() as u64;
        if out.send(chunk(buf)).await.is_err() {
            return Ok(None);
        }
    }
    if sent != size {
        return Err(format!("short body: {sent} of {size} bytes"));
    }
    Ok(Some(sent))
}

/// What a media `get` may fetch: our own API, plus the skill-app and
/// shared-helper files a remotely opened app loads as bytes (images, audio,
/// fonts) — the control channel's text RPC would mangle them.
fn get_allowed(url: &str) -> bool {
    let served =
        url.starts_with("/api/") || url.starts_with("/apps/") || url.starts_with("/shared/");
    served
        && !url.contains("..")
        && !url.contains("://")
        && !url.to_ascii_lowercase().contains("%2e")
}

/// Handle one binary chunk. Returns an error reply if the transfer must abort.
pub(super) async fn handle_binary(
    bytes: &[u8],
    current: &mut Option<MediaTransfer>,
) -> Option<String> {
    let t = current.as_mut()?;
    if t.received + bytes.len() as u64 > t.declared_size {
        let failed = current.take()?;
        let _ = tokio::fs::remove_file(&failed.tmp).await;
        return Some(
            json!({ "type": "put_err", "id": failed.id, "error": "more bytes than declared" })
                .to_string(),
        );
    }
    if let Err(e) = t.file.write_all(bytes).await {
        let failed = current.take()?;
        let _ = tokio::fs::remove_file(&failed.tmp).await;
        return Some(
            json!({ "type": "put_err", "id": failed.id, "error": format!("write: {e}") })
                .to_string(),
        );
    }
    t.hasher.update(bytes);
    t.received += bytes.len() as u64;
    None
}

/// Drop a half-received transfer when the peer goes away.
pub(super) async fn abandon(current: &mut Option<MediaTransfer>) {
    if let Some(t) = current.take() {
        let _ = tokio::fs::remove_file(&t.tmp).await;
    }
}

async fn begin(
    msg: &Value,
    by: Option<crate::server::api::pair::Actor>,
    media: crate::account::data::StoreRoot,
) -> anyhow::Result<MediaTransfer> {
    let field = |k: &str| -> anyhow::Result<String> {
        msg.get(k)
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .ok_or_else(|| anyhow::anyhow!("missing {k}"))
    };
    let id = field("id")?;
    let local_id = field("local_id")?;
    let declared_sha = field("sha256")?.to_lowercase();
    let declared_size = msg
        .get("size")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow::anyhow!("missing size"))?;
    let name = msg
        .get("name")
        .and_then(Value::as_str)
        .map(crate::server::api::media::sanitize_filename)
        .unwrap_or_else(|| format!("{}.bin", &declared_sha[..12.min(declared_sha.len())]));

    let staging = crate::server::api::media::staging_dir(&media);
    tokio::fs::create_dir_all(&staging).await?;
    let tmp = staging.join(format!(".rtc-{id}-{}.part", std::process::id()));
    let file = tokio::fs::File::create(&tmp).await?;

    Ok(MediaTransfer {
        id,
        local_id,
        role: msg
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or(crate::server::api::media::photo::CURRENT)
            .to_string(),
        name,
        declared_sha,
        declared_size,
        created_ms: msg.get("created_ms").and_then(Value::as_i64),
        by,
        media,
        tmp,
        file,
        hasher: Sha256::new(),
        received: 0,
    })
}

async fn finish(mut t: MediaTransfer) -> String {
    let reply_err =
        |id: &str, e: String| json!({"type": "put_err", "id": id, "error": e}).to_string();

    if let Err(e) = t.file.flush().await {
        let _ = tokio::fs::remove_file(&t.tmp).await;
        return reply_err(&t.id, format!("flush: {e}"));
    }
    drop(t.file);

    if t.received != t.declared_size {
        let _ = tokio::fs::remove_file(&t.tmp).await;
        return reply_err(
            &t.id,
            format!(
                "size mismatch: declared {}, got {}",
                t.declared_size, t.received
            ),
        );
    }
    let computed = linggen_engine::util::hex(t.hasher.finalize());
    if computed != t.declared_sha {
        let _ = tokio::fs::remove_file(&t.tmp).await;
        return reply_err(&t.id, "sha256 mismatch".to_string());
    }

    // Same landing as the HTTP upload — one definition of "ingested".
    let (local_id, role, name, tmp, size, created_ms) = (
        t.local_id.clone(),
        t.role.clone(),
        t.name.clone(),
        t.tmp.clone(),
        t.received,
        t.created_ms,
    );
    let sha = computed.clone();
    let by = t.by.clone();
    let media = t.media.clone();
    let placed = tokio::task::spawn_blocking(move || {
        crate::server::api::media::finalize_ingest(
            &media, (&local_id, &role), &sha, created_ms, &name, &tmp, size, by,
        )
    })
    .await;

    match placed {
        Ok(Ok(())) => {
            crate::server::api::media::schedule_wireless_scan(&t.media);
            json!({ "type": "put_ok", "id": t.id, "bytes": t.received }).to_string()
        }
        Ok(Err(e)) => reply_err(&t.id, e.to_string()),
        Err(e) => reply_err(&t.id, format!("ingest task: {e}")),
    }
}

#[cfg(test)]
mod get_allowlist_tests {
    use super::get_allowed;

    #[test]
    fn app_and_shared_files_ride_as_bytes() {
        assert!(get_allowed("/api/media/thumb?id=1"));
        assert!(get_allowed("/apps/dj/scripts/.thumbs/a%20b.jpg"));
        assert!(get_allowed("/shared/chat-bridge.js"));
    }

    #[tokio::test]
    async fn a_peer_without_rights_cannot_start_an_upload() {
        let mut current = None;
        let begin =
            r#"{"type":"put_begin","id":"x","local_id":"l","name":"a.jpg","size":3,"sha256":"00"}"#;
        let reply = super::handle_text(begin, &mut current, None, None)
            .await
            .unwrap();
        assert!(reply.contains("put_err") && reply.contains("not allowed"));
        assert!(current.is_none());
    }

    #[test]
    fn nothing_else_and_no_escapes() {
        assert!(!get_allowed("/etc/passwd"));
        assert!(!get_allowed("/apps/../config.toml"));
        assert!(!get_allowed("/apps/%2E%2E/config.toml"));
        assert!(!get_allowed("/api/x?u=http://evil"));
        assert!(!get_allowed("/embed"));
    }
}
