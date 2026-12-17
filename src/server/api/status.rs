//! Status + models listing.

use crate::server::{model_list::Listed, ServerState};
use axum::{
    extract::{Json, Query, State},
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) async fn list_models_api(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    // A person is shown the models of this Mac they were given, and no others.
    let person = crate::server::person::of_headers(&headers);
    let people = crate::server::people::current();
    let rows = crate::server::model_list::for_person(
        &state, &person, crate::provider::kinds::Kind::Chat, &people, None,
    ).await;
    let catalog = crate::provider::models::chatgpt_catalog::current();
    // `auth_ok` rides beside the config rather than on ModelConfig itself:
    // it is a runtime reading (are this model's credentials present NOW),
    // and the config round-trip must never persist it.
    let models: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|Listed { config: m, auth_ok, effort, remembered_effort, name, peak }| {
            let mut v = shown(&m);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("auth_ok".into(), auth_ok.into());
                obj.insert("effort".into(), effort.into());
                obj.insert("remembered_effort".into(), remembered_effort.into());
                obj.insert("name".into(), name.into());
                if let Some(peak) = peak {
                    if let Ok(val) = serde_json::to_value(peak) {
                        obj.insert("peak".into(), val);
                    }
                }
                // A ChatGPT built-in whose family moved: to what, since when.
                if let Some(note) = catalog.moved_note(&m.id).filter(|_| m.is_builtin) {
                    obj.insert("moved".into(), note);
                }
            }
            v
        })
        .collect();
    Json(models).into_response()
}

#[derive(Deserialize)]
pub(crate) struct StatusQuery {
    project_root: String,
    session_id: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub(crate) struct StatusResponse {
    pub version: String,
    pub sessions: usize,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub cancelled_runs: usize,
    pub active_days: usize,
    pub first_run_at: Option<u64>,
    pub last_run_at: Option<u64>,
    pub model_usage: Vec<(String, usize)>,
    pub default_model: Option<String>,
    pub models: Vec<StatusModelInfo>,
    /// Accumulated prompt tokens this session (in-memory).
    pub session_prompt_tokens: usize,
    /// Accumulated completion tokens this session (in-memory).
    pub session_completion_tokens: usize,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub(crate) struct StatusModelInfo {
    pub id: String,
    pub provider: String,
    pub model: String,
}

pub(crate) async fn get_status_api(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<StatusQuery>,
) -> impl IntoResponse {
    let root = PathBuf::from(&query.project_root);

    let runs = state
        .manager
        .list_agent_runs(&root, None)
        .await
        .unwrap_or_default();

    let total_runs = runs.len();
    let mut completed = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    let mut day_set = std::collections::HashSet::new();
    let mut first_run_at: Option<u64> = None;
    let mut last_run_at: Option<u64> = None;
    let mut model_count: HashMap<String, usize> = HashMap::new();

    for r in &runs {
        match r.status {
            crate::engine::agent::AgentRunStatus::Completed => completed += 1,
            crate::engine::agent::AgentRunStatus::Failed => failed += 1,
            crate::engine::agent::AgentRunStatus::Cancelled => cancelled += 1,
            _ => {}
        }
        let secs = r.started_at;
        let day = secs / 86400;
        day_set.insert(day);
        if first_run_at.is_none() || secs < first_run_at.unwrap() {
            first_run_at = Some(secs);
        }
        if last_run_at.is_none() || secs > last_run_at.unwrap() {
            last_run_at = Some(secs);
        }
        if let Some(kind) = &r.agent_kind {
            *model_count.entry(kind.clone()).or_default() += 1;
        }
    }

    let mut model_usage: Vec<(String, usize)> = model_count.into_iter().collect();
    model_usage.sort_by_key(|u| std::cmp::Reverse(u.1));

    let sessions = state.manager.global_sessions.count_sessions();

    let config = state.manager.get_config_snapshot().await;
    let default_model = config.routing.default_models.first().cloned();

    let models_guard = state.manager.models.read().await;
    let models: Vec<StatusModelInfo> = models_guard
        .list_models()
        .iter()
        .map(|m| StatusModelInfo {
            id: m.id.clone(),
            provider: m.provider.clone(),
            model: m.model.clone(),
        })
        .collect();
    drop(models_guard);

    let (session_prompt_tokens, session_completion_tokens) = {
        let tokens = state.session_tokens.lock().await;
        if let Some(sid) = &query.session_id {
            tokens.get(sid).copied().unwrap_or((0, 0))
        } else {
            tokens
                .values()
                .fold((0, 0), |acc, v| (acc.0 + v.0, acc.1 + v.1))
        }
    };

    Json(StatusResponse {
        version: env!("CARGO_PKG_VERSION").to_string(),
        sessions,
        total_runs,
        completed_runs: completed,
        failed_runs: failed,
        cancelled_runs: cancelled,
        active_days: day_set.len(),
        first_run_at,
        last_run_at,
        model_usage,
        default_model,
        models,
        session_prompt_tokens,
        session_completion_tokens,
    })
    .into_response()
}

/// A model as the models list shows it: its settings, never its key. The
/// list is read by every device that may read at all; whether a key is
/// there is `auth_ok`, and the key itself is the credentials route's.
fn shown(model: &crate::config::ModelConfig) -> serde_json::Value {
    let mut v = serde_json::to_value(model).unwrap_or_default();
    if let Some(obj) = v.as_object_mut() {
        obj.insert("api_key".into(), serde_json::Value::Null);
    }
    v
}

#[cfg(test)]
mod shown_tests {
    use super::shown;

    #[test]
    fn a_listed_model_never_carries_its_key() {
        let mut model: crate::config::ModelConfig = serde_json::from_value(serde_json::json!({
            "id": "m", "provider": "openai", "url": "https://example.test/v1", "model": "m"
        }))
        .expect("a minimal model config");
        model.api_key = Some("sk-secret".into());
        let v = shown(&model);
        assert!(v["api_key"].is_null());
        assert!(!v.to_string().contains("sk-secret"));
        assert_eq!(v["id"], "m");
    }
}
