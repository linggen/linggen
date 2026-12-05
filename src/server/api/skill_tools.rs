//! A skill page's declared door to its own scripts:
//!
//!   POST /api/skills/{skill}/tools/{tool}[?session=<id>]
//!   body: the tool's args as JSON → { exit_code, stdout, stderr }
//!
//! `session` runs the tool as that session of the skill would: with the
//! values it is bound to (`{{session.<name>}}`). The day's session is one of
//! every app that joins the day; it is bound to nothing. A session of another
//! skill is refused.
//!
//! A caller from off this machine is judged by the lower of the skill's own
//! grant and the level it stands at (`devices::caller_level`, stamped by the
//! seam): a tool above that level is refused with
//! `403 {"error":"beyond_level","level":…,"needs":…}`.
//!
//! Instead of a page writing raw shell to `/api/bash`, it names a tool; the
//! engine knows what may run. The run itself — lock, grant, cloud gate, push —
//! is `engine::skill::tools`; this is its HTTP shape.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::Value;
use std::sync::Arc;

use crate::engine::skill::tools::{self, Refusal};
use crate::server::ServerState;

fn refuse(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, msg.into()).into_response()
}

fn status_of(refusal: &Refusal) -> StatusCode {
    match refusal {
        Refusal::NoSkill(_) | Refusal::NoTool(_) => StatusCode::NOT_FOUND,
        Refusal::NotRunnable(_) | Refusal::BadCall(_) => StatusCode::BAD_REQUEST,
        Refusal::SignedOut => StatusCode::UNAUTHORIZED,
        Refusal::BeyondGrant(_)
        | Refusal::NotForPet(_)
        | Refusal::NotForHost(_)
        | Refusal::NotYours(_)
        | Refusal::ByGate(_)
        | Refusal::NeedsPerson(_)
        | Refusal::BeyondLevel { .. } => StatusCode::FORBIDDEN,
        Refusal::Crashed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(serde::Deserialize)]
pub struct DoorQuery {
    #[serde(default)]
    session: Option<String>,
}

/// The values the named session is bound to, when it is a session of
/// `skill`; no session named, and the day's, none.
async fn bound_params(
    state: &ServerState,
    skill: &str,
    session: Option<&str>,
) -> Result<crate::engine::skill::params::SessionParams, String> {
    let Some(sid) = session.filter(|s| !s.is_empty()) else {
        return Ok(Default::default());
    };
    if let Some(params) = state.manager.global_sessions.params_for(sid, skill) {
        return Ok(params);
    }
    match crate::server::day_session::is_a_day_with(&state.manager, sid, skill).await {
        true => Ok(Default::default()),
        false => Err(format!("'{sid}' is not a session of '{skill}'")),
    }
}

/// A refusal as the door answers it: the level's fact as JSON, any other
/// refusal its words.
fn refused(refusal: &Refusal) -> Response {
    if let Refusal::BeyondLevel { level, needs } = refusal {
        let fact = serde_json::json!({
            "error": "beyond_level",
            "level": level.to_string(),
            "needs": needs.to_string(),
        });
        return (StatusCode::FORBIDDEN, Json(fact)).into_response();
    }
    refuse(status_of(refusal), refusal.to_string())
}

pub async fn run_tool(
    State(state): State<Arc<ServerState>>,
    Path((skill_name, tool_name)): Path<(String, String)>,
    Query(query): Query<DoorQuery>,
    headers: axum::http::HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let args = body
        .map(|Json(v)| v)
        .unwrap_or_else(|| Value::Object(Default::default()));
    if !args.is_object() {
        return refuse(
            StatusCode::BAD_REQUEST,
            "the body is the tool's args, as an object",
        );
    }
    let Some(skill) = state.skills.get_skill(&skill_name).await else {
        let refusal = Refusal::no_skill(&skill_name);
        return refuse(status_of(&refusal), refusal.to_string());
    };
    let params = match bound_params(&state, &skill_name, query.session.as_deref()).await {
        Ok(p) => p,
        Err(why) => return refuse(StatusCode::BAD_REQUEST, why),
    };
    let caller = crate::server::api::pair::caller_level(&headers);
    let asker = crate::server::person::of_headers(&headers);
    let reach = match crate::server::person::app_reach(&asker, &skill_name) {
        Ok(reach) => reach,
        Err(r) => return r,
    };
    // A session of this skill the caller may enter (the seam, and
    // `person::judge_at_this_mac`, judge every session a request names).
    let session = query.session.as_deref().filter(|s| !s.is_empty());
    match tools::run_at(
        &skill,
        &tool_name,
        &args,
        (&params, session),
        caller,
        &reach,
    )
    .await
    {
        Ok(result) => Json(tools::output(result)).into_response(),
        Err(refusal) => refused(&refusal),
    }
}
