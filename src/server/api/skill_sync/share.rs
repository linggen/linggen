//! An app's sync folder as its owner shares it with the household (`sync.share`
//! in the app's frontmatter; doc/skill-spec.md § Device sync, *Share*):
//!
//!   GET /api/skill-share/{skill}        `{on, at_this_mac}` — the owner's switch, and whether the asker may move it
//!   PUT /api/skill-share/{skill}        `{"on": bool}` — set only at this Mac
//!   GET /api/skill-share/{skill}/items  `{items, lists}` — what is shared, for another account that may use the app
//!   GET /api/skill-share/{skill}/file   `?name=…[&dir=…]` — one file of it
//!
//! Whether a person may read it is `People::shared_reach`'s answer, asked
//! anew by each request; refused 403 `not_your_app` or `not_shared`. What is
//! read is the owner's; nothing is written, no ledger names who fetched, and
//! only what `/items` lists is served.

use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use super::{build_items, listing, safe_skill_name, serve, FileQuery, Surface};
use crate::account::data::this_mac;
use crate::engine::skill::{ShareLists, SyncConfig};
use crate::server::api::ling_mem_connect::is_at_this_mac;
use crate::server::people::NotShared;
use crate::server::ServerState;

/// The lists' file is read whole, so no more than this of it.
const MOST_OF_A_LISTS_FILE: u64 = 32 * 1024 * 1024;

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

/// The sync an app declares, when its owner may share it.
async fn declared(
    state: &ServerState,
    app: &str,
) -> Result<(SyncConfig, Option<std::path::PathBuf>), Response> {
    let skill = match safe_skill_name(app) {
        true => state.skills.get_skill(app).await,
        false => None,
    };
    skill
        .and_then(|s| Some((s.sync.filter(|sync| sync.share.is_some())?, s.skill_dir)))
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "nothing to share"))
}

pub(crate) async fn get(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Path(app): Path<String>,
) -> Response {
    if let Err(refused) = declared(&state, &app).await {
        return refused;
    }
    let on = crate::server::people::current().is_shared(&app, &this_mac());
    Json(json!({ "on": on, "at_this_mac": is_at_this_mac(peer, &headers) })).into_response()
}

pub(crate) async fn set(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Path(app): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if !is_at_this_mac(peer, &headers) {
        return err(StatusCode::FORBIDDEN, "only at this Mac");
    }
    if let Err(refused) = declared(&state, &app).await {
        return refused;
    }
    let Some(on) = body.get("on").and_then(Value::as_bool) else {
        return err(StatusCode::BAD_REQUEST, "on is true or false");
    };
    if let Err(e) = crate::server::people::modify(|people| people.set_shared(&app, &this_mac(), on))
    {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("persist: {e}"));
    }
    tracing::info!(
        "[skill-share] {app} {}",
        if on { "shared" } else { "not shared" }
    );
    Json(json!({ "on": on })).into_response()
}

/// What the owner shares of `app`, as the asker of `headers` may read it:
/// the folder's surface, and the file its lists are kept in.
async fn shared(
    state: &ServerState,
    app: &str,
    headers: &HeaderMap,
) -> Result<(Surface, Option<(std::path::PathBuf, ShareLists)>), Response> {
    let (cfg, skill_dir) = declared(state, app).await?;
    let asker = crate::server::person::of_headers(headers);
    let reach = crate::server::people::current()
        .shared_reach(&asker, app, &this_mac())
        .map_err(|why| match why {
            NotShared::NotTheirApp => crate::server::person::not_your_app(app),
            NotShared::Off => (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "not_shared", "app": app })),
            )
                .into_response(),
        })?;
    let lists = cfg.share.as_ref().and_then(|s| s.lists.clone());
    let lists = lists.zip(skill_dir).and_then(|(lists, dir)| {
        let kept = [reach.data_dir(&dir), reach.folder(&dir)]
            .map(|at| at.join(&lists.file))
            .into_iter()
            .find(|file| file.is_file())?;
        Some((kept, lists))
    });
    let surface = Surface::of(app, cfg, &reach)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "nothing to share"))?;
    Ok((surface, lists))
}

pub(crate) async fn items(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(app): Path<String>,
) -> Response {
    let (surface, lists) = match shared(&state, &app, &headers).await {
        Ok(s) => s,
        Err(refused) => return refused,
    };
    let read = tokio::task::spawn_blocking(move || {
        let items = build_items(&surface, listing::list);
        let lists = lists.map_or_else(Vec::new, |(file, decl)| lists_in(&file, &decl, &items));
        json!({ "items": items, "lists": lists })
    });
    match read.await {
        Ok(body) => Json(body).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "could not list"),
    }
}

/// The lists kept in `file` as `decl` says: each one's name and, of its
/// items, those that are among `items`. Nothing else the file holds.
fn lists_in(file: &std::path::Path, decl: &ShareLists, items: &[Value]) -> Vec<Value> {
    let small = std::fs::metadata(file).is_ok_and(|m| m.len() <= MOST_OF_A_LISTS_FILE);
    let text = if small {
        std::fs::read_to_string(file).ok()
    } else {
        None
    };
    let kept: Value = text
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let there: std::collections::HashSet<&str> =
        items.iter().filter_map(|i| i["name"].as_str()).collect();
    let of = |list: &Value| {
        let name = list["name"].as_str()?;
        let files = list[&decl.items].as_array()?;
        let files: Vec<&str> = files
            .iter()
            .filter_map(Value::as_str)
            .filter(|f| there.contains(f))
            .collect();
        Some(json!({ "name": name, "items": files }))
    };
    kept[&decl.key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(of)
        .collect()
}

/// Whether `/items` names this file: an item, or an item's companion in the
/// folder it is declared in. Nothing else in the folder is shared.
fn listed(surface: &Surface, items: &[Value], q: &FileQuery) -> bool {
    let named = |key: &str| items.iter().any(|item| item[key] == q.name.as_str());
    let companion = |c: &crate::engine::skill::SyncCompanion| c.subdir == q.dir && named(&c.name);
    (q.dir.is_none() && named("name")) || surface.cfg.companions.iter().any(companion)
}

pub(crate) async fn file(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(app): Path<String>,
    Query(q): Query<FileQuery>,
) -> Response {
    let (surface, _) = match shared(&state, &app, &headers).await {
        Ok(s) => s,
        Err(refused) => return refused,
    };
    let found = tokio::task::spawn_blocking(move || {
        let there = listed(&surface, &build_items(&surface, listing::list), &q);
        let dir = surface.dir_for(q.dir.as_deref()).filter(|_| there)?;
        Some((dir.join(&q.name), q.name))
    });
    let served = match found.await {
        Ok(Some((file, name))) => serve(&file, &name, &headers).await,
        _ => None,
    };
    served.unwrap_or_else(|| err(StatusCode::NOT_FOUND, "no such file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(at: std::path::PathBuf, body: &str) {
        std::fs::write(at, body).unwrap();
    }

    /// The lists' names and the items that are there, and nothing else of the
    /// file they are kept in; the files served are those the listing names.
    #[test]
    fn a_share_shows_items_and_lists_and_serves_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        let base = d.path();
        std::fs::create_dir(base.join(".extra")).unwrap();
        for name in [
            "a.mp3",
            "a.lrc",
            "b.mp3",
            "loose.lrc",
            "notes.txt",
            ".hidden.json",
            ".extra/a (K).mp3",
            ".extra/z (K).mp3",
        ] {
            write(base.join(name), "x");
        }
        let cfg: SyncConfig = serde_json::from_value(json!({
            "dir": base.to_string_lossy(), "items": ["mp3"], "subdirs": {"extra": ".extra"},
            "companions": [{"name": "words", "exts": ["lrc"]}, {"name": "side", "exts": ["mp3"], "subdir": "extra", "suffix": " (K)"}],
            "share": {"lists": {"file": "library.json", "key": "playlists", "items": "files"}}
        }))
        .unwrap();
        let decl = cfg.share.clone().unwrap().lists.unwrap();
        let surface = Surface {
            skill: "s".into(),
            cfg,
            base: base.to_path_buf(),
        };
        let items = build_items(&surface, listing::list);

        let library = base.join("library.json");
        write(
            library.clone(),
            &json!({
                "tracks": [{"file": "a.mp3", "plays": 7, "last_played": "2026-01-01"}],
                "playlists": [{"name": "Morning", "files": ["b.mp3", "gone.mp3", "a.mp3"], "note": "mine"}],
                "phone": {"files": ["a.mp3"]}
            })
            .to_string(),
        );
        assert_eq!(
            lists_in(&library, &decl, &items),
            [json!({"name": "Morning", "items": ["b.mp3", "a.mp3"]})]
        );
        assert!(lists_in(&base.join("none.json"), &decl, &items).is_empty());

        let ask = |name: &str, dir: Option<&str>| {
            listed(
                &surface,
                &items,
                &FileQuery {
                    name: name.into(),
                    dir: dir.map(str::to_string),
                },
            )
        };
        for (name, dir) in [
            ("a.mp3", None),
            ("b.mp3", None),
            ("a.lrc", None),
            ("a (K).mp3", Some("extra")),
        ] {
            assert!(ask(name, dir), "{name}");
        }
        for (name, dir) in [
            ("library.json", None),
            ("loose.lrc", None),
            ("notes.txt", None),
            (".hidden.json", None),
            ("../a.mp3", None),
            ("a.mp3", Some("extra")),
            ("z (K).mp3", Some("extra")),
            ("a.mp3", Some("nowhere")),
        ] {
            assert!(!ask(name, dir), "{name} {dir:?}");
        }
    }
}
