//! The pages the engine serves: the web UI's embedded bundle, each web
//! app skill's files, and the Memory_* capability a skill page may call.

use super::ServerState;
use crate::assets::Resolved;
use crate::engine::skill::AppConfig;
use axum::{
    extract::State,
    http::Uri,
    response::{IntoResponse, Response},
};
use rust_embed::RustEmbed;
use std::sync::Arc;

#[derive(RustEmbed)]
#[folder = "ui/dist/"]
struct Assets;

/// The web UI build this engine serves: its index.html's hash, which names
/// every chunk. A page left open across an update compares it with the one
/// it loaded and reloads when idle. None in dev mode, where Vite serves.
pub(crate) fn ui_build(dev_mode: bool) -> Option<String> {
    if dev_mode {
        return None;
    }
    let hash = Assets::get("index.html")?.metadata.sha256_hash();
    Some(hash[..6].iter().map(|b| format!("{b:02x}")).collect())
}

/// Dispatch a Memory_* tool on behalf of a skill's webpage.
/// Route: POST /apps/{skill_name}/capability/{tool_name}
///
/// Memory is engine-built-in (hosted in this process); this endpoint is a
/// thin wrapper around `tools::memory_http::call_memory` so skill
/// webpages can call Memory_* without knowing where memory lives. The
/// call also rides the existing WebRTC fetch proxy in remote mode
/// (control channel forwards `/apps/*` to the host's linggen server).
///
/// The pre-PR2 implementation gated this on the skill's frontmatter
/// `provides: [memory]`. With memory now engine-built-in there is no
/// `provides` list to consult — every installed skill can invoke
/// Memory_* via this endpoint. Skills the user doesn't trust shouldn't
/// be installed in the first place; the route name + skill_name still
/// shows up in audit logs.
///
/// Whose rows: the page's caller decides (`memory_host::caller`), as on
/// `/api/memory/<verb>` — a page open on a phone sees that phone's person.
pub(super) async fn capability_dispatch(
    State(state): State<Arc<ServerState>>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((skill_name, tool_name)): axum::extract::Path<(String, String)>,
    body: Option<axum::Json<serde_json::Value>>,
) -> Response {
    use axum::http::StatusCode;

    let args = body
        .map(|axum::Json(v)| v)
        .unwrap_or(serde_json::Value::Object(Default::default()));

    let writes_allowed = match tool_name.as_str() {
        "Memory_query" => false,
        "Memory_write" => true,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                format!(
                    "Unknown built-in tool '{}' on /apps/*/capability/*",
                    tool_name
                ),
            )
                .into_response();
        }
    };

    // The tool name is only half the request: dispatch is by the `verb` in the
    // body, so until this check the split above was decorative — a page could
    // POST Memory_query with `verb: "delete"` and delete. And the verb is
    // concatenated into a URL, so an unknown one must not be forwarded at all.
    let verb = args
        .get("verb")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let Some(mutates) = crate::server::api::memory::verb_mutates(&verb)
        .filter(|_| crate::server::api::memory::is_safe_verb(&verb))
    else {
        return (
            StatusCode::BAD_REQUEST,
            format!("Unknown memory verb '{verb}'"),
        )
            .into_response();
    };
    if mutates && !writes_allowed {
        return (
            StatusCode::FORBIDDEN,
            format!("'{verb}' changes the store — use Memory_write"),
        )
            .into_response();
    }

    if state.skills.get_skill(&skill_name).await.is_none() {
        return (
            StatusCode::NOT_FOUND,
            format!("Skill '{}' not found", skill_name),
        )
            .into_response();
    }

    // Attribute the row to this host. Used to be a default inside the ling-mem
    // client, which meant every caller of that function was silently named
    // `linggen` — including the `/mcp` front door, which is not. Each caller
    // says who it is now, and this one is a webpage running inside Linggen.
    let mut args = args;
    // Fitted to the caller here, before the memory client's clean-ups, so
    // they see the fitted body; memory then runs it as given.
    let caller = crate::memory_host::caller::resolve(peer.ip(), &headers);
    let who = match crate::server::api::memory::fit_for_caller(&caller, verb.as_str(), &mut args) {
        Ok(who) => who,
        Err(refused) => return refused,
    };
    if let Some(obj) = args.as_object_mut() {
        if tool_name == "Memory_write" && !obj.contains_key("host") {
            obj.insert("host".to_string(), serde_json::json!("linggen"));
        }
    }

    // The args are fitted to their caller above, so memory runs them as given.
    match crate::engine::tools::memory_http::call_memory(who, &tool_name, args).await {
        Ok(data) => axum::Json(data).into_response(),
        Err(e) => {
            let msg = format!("{:#}", e);
            (StatusCode::BAD_GATEWAY, msg).into_response()
        }
    }
}

fn build_err(status: u16, msg: &str) -> Response {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain")
        .body(axum::body::Body::from(msg.to_string()))
        .unwrap_or_else(|_| Response::new(axum::body::Body::from("internal server error")))
}

/// Serve static files from an app-enabled skill's directory.
/// Route: GET /apps/{skill_name}/{*file_path}
pub(super) async fn serve_app_file(
    State(state): State<Arc<ServerState>>,
    axum::extract::Path((skill_name, file_path)): axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> Response {
    // Look up the skill.
    let skill = state.skills.get_skill(&skill_name).await;
    let Some(skill) = skill else {
        return build_err(404, &format!("Skill '{}' not found", skill_name));
    };

    // Verify it has app config with web launcher.
    let Some(ref app) = skill.app else {
        return build_err(403, &format!("Skill '{}' is not an app", skill_name));
    };
    if app.launcher != "web" {
        return build_err(
            403,
            &format!(
                "Skill '{}' app launcher is '{}', not 'web'",
                skill_name, app.launcher
            ),
        );
    }

    // Resolve the file within the skill directory.
    let Some(ref skill_dir) = skill.skill_dir else {
        return build_err(500, "Skill directory not available");
    };

    // Sanitize: reject path traversal.
    let file_path_clean = file_path.trim_start_matches('/');
    if file_path_clean.contains("..") {
        return build_err(403, "Path traversal not allowed");
    }
    // A file of the app's data, not its page: served only as the asker's
    // use reaches the data (`person::app_reach`, 403 `not_your_app`). The
    // home account's data is in the app's folder, served as its other files
    // are; another account's from its own root (`AppReach::data_dir`).
    let asker = crate::server::person::of_headers(req.headers());
    if let Some(rest) = data_part(file_path_clean) {
        let reach = match crate::server::person::app_reach(&asker, &skill_name) {
            Ok(reach) => reach,
            Err(refused) => return refused,
        };
        if let crate::account::data::AppRoot::Own(_) = reach.root() {
            let own = reach.data_dir(skill_dir);
            return send_own_data(&skill_name, app, &own, file_path_clean, &rest, req).await;
        }
    }

    // The app's page being opened — the one place it is counted. Every way an
    // app comes up (its window, `/api/apps/launch`, `RunApp`) ends in this
    // request for its entry file; its other files are not opens. Pages are
    // this Mac's own; locked by `structure_lock_tests::an_app_opening_is_counted_in_one_place`.
    if file_path_clean == app.entry {
        crate::telemetry::global().used(
            crate::telemetry::app_label(&skill_name),
            "open",
            crate::telemetry::Surface::MacUi,
        );
        // An enrolled account's starter tip for this app is retired.
        crate::server::welcome::app_opened(&state, &skill_name).await;
    }

    let full_path = skill_dir.join(file_path_clean);

    // Canonicalize both paths to resolve symlinks and prevent escape.
    let canonical_dir = match tokio::fs::canonicalize(skill_dir).await {
        Ok(p) => p,
        Err(_) => return build_err(500, "Skill directory not accessible"),
    };
    let canonical_full = match tokio::fs::canonicalize(&full_path).await {
        Ok(p) => p,
        Err(_) => {
            // Not in the folder: a file the skill's manifest lists may be
            // fetched by now (doc/asset-pack-spec.md).
            let fetched = state.assets.resolve(&skill_name, file_path_clean);
            return match fetched {
                Resolved::Stored(stored) => {
                    send_file(&skill_name, app, file_path_clean, stored, req).await
                }
                _ => build_err(404, &format!("File not found: {}", file_path_clean)),
            };
        }
    };
    if !canonical_full.starts_with(&canonical_dir) {
        return build_err(403, "Path traversal not allowed");
    }
    // The home account's own files in the folder — its data named some other
    // way (a link to it), and every file an update keeps as the person's
    // (`marketplace::is_the_persons`): only a use whose they are reaches them.
    let home_data = crate::account::data::AppRoot::Existing.data_dir(skill_dir);
    let home_data = tokio::fs::canonicalize(&home_data).await;
    let in_folder = canonical_full
        .strip_prefix(&canonical_dir)
        .unwrap_or(&canonical_full);
    let homes_own = home_data.is_ok_and(|data| canonical_full.starts_with(data))
        || crate::extensions::marketplace::is_the_persons(&skill, in_folder);
    if homes_own {
        match crate::server::person::app_reach(&asker, &skill_name) {
            Ok(reach) if *reach.root() == crate::account::data::AppRoot::Existing => {}
            Ok(_) => return build_err(404, &format!("File not found: {}", file_path_clean)),
            Err(refused) => return refused,
        }
    }
    send_file(&skill_name, app, file_path_clean, canonical_full, req).await
}

/// The path inside the app's data folder that `file` names, when it names
/// one: `data/<rest>`, the folder's name in any letter case (a Mac's disk
/// does not tell them apart), a leading `./` skipped.
fn data_part(file: &str) -> Option<std::path::PathBuf> {
    use std::path::Component;
    let mut parts = std::path::Path::new(file)
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    match parts.next() {
        Some(Component::Normal(first)) if first.eq_ignore_ascii_case("data") => {
            Some(parts.collect())
        }
        _ => None,
    }
}

/// Answer with `rest` of another account's data of the app, in its own
/// data folder `dir`. A file that is not there is not found; nothing else
/// is looked in.
async fn send_own_data(
    skill_name: &str,
    app: &AppConfig,
    dir: &std::path::Path,
    file_path_clean: &str,
    rest: &std::path::Path,
    req: axum::extract::Request,
) -> Response {
    let not_found = || build_err(404, &format!("File not found: {}", file_path_clean));
    let (Ok(canonical_dir), Ok(canonical_full)) = (
        tokio::fs::canonicalize(&dir).await,
        tokio::fs::canonicalize(dir.join(rest)).await,
    ) else {
        return not_found();
    };
    if !canonical_full.starts_with(&canonical_dir) {
        return build_err(403, "Path traversal not allowed");
    }
    send_file(skill_name, app, file_path_clean, canonical_full, req).await
}

/// Answer with `file`, as the app's page `file_path_clean`.
async fn send_file(
    skill_name: &str,
    app: &AppConfig,
    file_path_clean: &str,
    canonical_full: std::path::PathBuf,
    req: axum::extract::Request,
) -> Response {
    // The setup quests the tick keeps are the home account's: a page
    // another account opens is not counted there (`Person::store`).
    let counts = crate::server::person::of_headers(req.headers())
        .store(crate::account::data::Store::Quests)
        .is_ok_and(|quests| quests.is_home());
    if counts {
        note_served(skill_name, file_path_clean, &app.entry);
    }

    // Delegate to tower-http's ServeFile: it speaks Range/206 (video seeking
    // in skill pages needs partial content), conditional requests, and HEAD.
    use tower::ServiceExt as _;
    let range_hdr = req
        .headers()
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    match tower_http::services::ServeFile::new(&canonical_full)
        .oneshot(req)
        .await
    {
        Ok(res) => {
            tracing::debug!(
                "serve_app_file {} range={:?} -> {}",
                file_path_clean,
                range_hdr,
                res.status()
            );
            let mut res = res.map(axum::body::Body::new);
            let headers = res.headers_mut();
            headers.insert(
                "Content-Security-Policy",
                FRAME_ANCESTORS.parse().expect("static header"),
            );
            // No-store on skill assets: skills are user-iterated, often
            // edited mid-session, and ES-module URL caching makes a stale
            // scan.js indistinguishable from a missing feature. Forcing
            // revalidation costs nothing on localhost and removes a sharp
            // edge from the development loop.
            headers.insert("Cache-Control", "no-store".parse().expect("static header"));
            // Device features (camera) only for apps that declared them in
            // `app.allow`; the launcher frame's `allow` attribute says the same.
            if let Ok(v) = app.permissions_policy().parse() {
                headers.insert("Permissions-Policy", v);
            }
            res
        }
        Err(_) => build_err(500, &format!("File not readable: {}", file_path_clean)),
    }
}

/// Who may frame the engine's pages: its own origin (the launcher, a skill
/// page framing its chat) and a VS Code webview. Through the linggen.dev
/// tunnel, pages run as blobs of the site's own origin and never meet this
/// header. Anything else — any site in the browser — may not.
const FRAME_ANCESTORS: &str = "frame-ancestors 'self' vscode-webview:";

pub(super) async fn static_handler(State(state): State<Arc<ServerState>>, uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');

    let build_response =
        |builder: axum::http::response::Builder, body: axum::body::Body| -> Response {
            builder
                .body(body)
                .unwrap_or_else(|_| Response::new(axum::body::Body::from("internal server error")))
        };

    if state.dev_mode {
        // In dev mode, static assets are served by the Vite dev server.
        // Return 404 so the user knows to use the Vite proxy.
        return build_response(
            Response::builder()
                .status(404)
                .header("Content-Type", "text/plain"),
            axum::body::Body::from(
                "Dev mode: static assets are served by Vite. Use the Vite dev server URL instead.",
            ),
        );
    }

    // All surface routes (/, /embed, /consumer) share a single index.html.
    // The JS entry inspects window.location to pick MainApp/EmbedApp/ConsumerApp.
    // This keeps the bundle as a single chunk — required for blob-URL loading
    // through the linggen.dev tunnel (shared chunks with relative imports fail).
    let path = if path.is_empty() { "index.html" } else { path };

    // Framed only by its own pages (skill iframes, the launcher) and a VS Code
    // webview — never by another site, which could drive the chat.
    let xfo = "Content-Security-Policy";
    let xfo_val = FRAME_ANCESTORS;

    match Assets::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            build_response(
                Response::builder()
                    .header("Content-Type", mime.as_ref())
                    .header(xfo, xfo_val),
                axum::body::Body::from(content.data),
            )
        }
        None if path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.contains('.')) =>
        {
            // A file that is not there is a 404, not the app: a page left open
            // across an update asks for chunks the new build renamed, and
            // answering with index.html makes the browser refuse it as a script.
            build_response(
                Response::builder()
                    .status(404)
                    .header("Content-Type", "text/plain"),
                axum::body::Body::from("Not found"),
            )
        }
        None => {
            // Fallback to index.html for SPA routing
            match Assets::get("index.html") {
                Some(index) => build_response(
                    Response::builder()
                        .header("Content-Type", "text/html")
                        .header(xfo, xfo_val),
                    axum::body::Body::from(index.data),
                ),
                None => build_response(
                    Response::builder().status(404),
                    axum::body::Body::from("Not found"),
                ),
            }
        }
    }
}

/// What serving an app file tells the setup milestones: its page opened
/// (the entry itself), or a page of it playing sound (an audio file).
fn note_served(app: &str, file: &str, entry: &str) {
    use super::milestones::{saw, Sighting};
    if file == entry.trim_start_matches('/') {
        saw(Sighting::AppPage { app });
    } else if is_audio(file) {
        saw(Sighting::AppAudio { app });
    }
}

fn is_audio(file: &str) -> bool {
    const AUDIO: &[&str] = &["mp3", "m4a", "aac", "ogg", "oga", "opus", "wav", "flac"];
    std::path::Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    /// A page names the app's data folder in any letter case and with a
    /// leading `./`; any other path is a page file.
    #[test]
    fn a_data_path_is_known_however_it_is_written() {
        for named in [
            "data/t.json",
            "Data/t.json",
            "DATA/t.json",
            "./data/t.json",
            "data//t.json",
        ] {
            assert_eq!(
                super::data_part(named),
                Some(PathBuf::from("t.json")),
                "{named}"
            );
        }
        assert_eq!(super::data_part("data"), Some(PathBuf::new()));
        for page in [
            "index.html",
            "scripts/data/t.json",
            "database.json",
            "datax/t.json",
        ] {
            assert_eq!(super::data_part(page), None, "{page}");
        }
    }
}
