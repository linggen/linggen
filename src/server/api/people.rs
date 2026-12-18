//! The household, as this Mac's owner sees and sets it (`server::people`):
//!
//!   GET /api/people              the owner's side, roles, and each person with their role, settings and devices
//!   PUT /api/people/{person}     assign a role (`role_id`) or set legacy individual settings
//!   PUT /api/people/owner        set `mine_only`, create/update a role (`save_role`), or delete a role (`delete_role`)
//!
//! Admin class; a setting is made only by someone at this Mac
//! (`ling_mem_connect::is_at_this_mac`), never from a paired device or another
//! machine. The person is the string a person is kept as: an account's id, or
//! a signed-out phone's stamp (`GET` gives each one's).

use axum::{
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use crate::server::people::{People, Role};
use crate::server::person::{of_row, Person};

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

/// GET /api/people — each person of the household who is not the owner, with
/// their role, resolved settings, what they used today, and the devices that
/// are theirs; configured roles; and whether the asker is at this Mac, where
/// alone they are set.
pub(crate) async fn list(
    State(state): State<std::sync::Arc<crate::server::ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let people = crate::server::people::current();
    let mut persons: Vec<(
        Person,
        Vec<Value>,
        Option<crate::state_fs::devices::AccountRef>,
    )> = Vec::new();
    for device in crate::state_fs::devices::load_devices() {
        let person = of_row(&device);
        if !person.is_another() {
            continue;
        }
        let cap = match device.settings.get("approval_maximum") {
            None => "auto",
            Some(v) if v == "auto" => "auto",
            _ => "ask",
        };
        let row = json!({
            "id": device.id, "name": device.name, "kind": device.kind(),
            "approval_maximum": cap,
        });
        match persons.iter_mut().find(|(p, _, _)| *p == person) {
            Some((_, rows, _)) => rows.push(row),
            None => persons.push((person, vec![row], device.account.clone())),
        }
    }
    let mut out = Vec::new();
    for (person, devices, account) in persons {
        let used = state.token_usage.lock().await.used_by(&person.wire());
        out.push(json!({
            "id": person.wire(),
            "name": crate::state_fs::devices::person_label(&account),
            "role_id": people.role_id_of(&person),
            "settings": people.settings_of(&person),
            "level": people.level_of(&person),
            "used_today": used,
            "devices": devices,
        }));
    }
    // Said so the page offers controls only where a change is accepted
    // (`set_person` asks the same question and decides).
    let at_this_mac = crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers);
    let installed = crate::server::people::installed(&state.skills).await;
    Json(json!({
        "owner": people.owner,
        "roles": people.roles(),
        "people": out,
        "apps": installed,
        "at_this_mac": at_this_mac,
    }))
    .into_response()
}

/// PUT /api/people/{person} — assign a role (`role_id`), or set legacy
/// individual fields (`level`, `apps`, `models`, `daily_tokens`, `arrival`);
/// a bad body changes nothing.
pub(crate) async fn set_person(
    State(state): State<std::sync::Arc<crate::server::ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if !crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers) {
        return err(StatusCode::FORBIDDEN, "only at this Mac");
    }
    let Some(patch) = body.as_object() else {
        return err(StatusCode::BAD_REQUEST, "a JSON object of settings");
    };
    let person = Person::from_wire(Some(&id));
    match crate::server::people::modify(|people| people.set(&person, patch)) {
        Ok(Ok(())) => {}
        Ok(Err(why)) => return err(StatusCode::BAD_REQUEST, why),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("persist: {e}")),
    }
    if patch.contains_key("apps") || patch.contains_key("role_id") {
        state.mac_tools_refresh.notify_one();
    }
    tracing::info!("[people] settings of {id} changed");
    let current = crate::server::people::current();
    Json(json!({
        "status": "ok",
        "role_id": current.role_id_of(&person),
        "settings": current.settings_of(&person),
    }))
    .into_response()
}

/// Validate and apply one `PUT /api/people/owner` request body:
/// `{"mine_only": [...]}`, `{"save_role": {...}}`, or `{"delete_role": "..."}`.
fn apply_owner_body(people: &mut People, body: &Value) -> Result<Option<Role>, &'static str> {
    let Some(obj) = body.as_object() else {
        return Err("a JSON object with mine_only, save_role or delete_role");
    };
    if let Some(expected) = obj.get("expected_role") {
        let original: Role = serde_json::from_value(expected.clone()).map_err(|_| "invalid expected role")?;
        let id = obj.get("save_role").and_then(|role| role.get("id")).or_else(|| obj.get("delete_role"));
        if obj.len() != 2 || id.and_then(Value::as_str) != Some(original.id.as_str()) {
            return Err("expected_role must match the edited role");
        }
        if !people.roles().contains(&original) {
            return Err("This role changed. Reopen it before saving.");
        }
    } else if obj.len() != 1 {
        return Err("specify exactly one of mine_only, save_role or delete_role");
    }
    if let Some(val) = obj.get("mine_only") {
        let apps: Vec<String> =
            serde_json::from_value(val.clone()).map_err(|_| "mine_only is a list of apps")?;
        people.keep_for_owner(apps);
        return Ok(None);
    }
    if let Some(val) = obj.get("save_role") {
        let role: Role = serde_json::from_value(val.clone()).map_err(|_| "invalid role")?;
        return people.save_role(role).map(Some);
    }
    if let Some(val) = obj.get("delete_role") {
        let id = val.as_str().ok_or("delete_role must be a role id string")?;
        people.delete_role(id)?;
        return Ok(None);
    }
    Err("specify one of mine_only, save_role or delete_role")
}

/// PUT /api/people/owner — `{"mine_only": [apps]}`, `{"save_role": role}`, or
/// `{"delete_role": id}`.
pub(crate) async fn set_owner_side(
    State(state): State<std::sync::Arc<crate::server::ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers) {
        return err(StatusCode::FORBIDDEN, "only at this Mac");
    }
    let saved = match crate::server::people::modify(|people| apply_owner_body(people, &body)) {
        Ok(Ok(saved)) => saved,
        Ok(Err(why)) => return err(StatusCode::BAD_REQUEST, why),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("persist: {e}")),
    };
    state.mac_tools_refresh.notify_one();
    let current = crate::server::people::current();
    match saved {
        Some(role) => Json(json!({
            "status": "ok",
            "role": role,
            "roles": current.roles(),
            "owner": current.owner,
        }))
        .into_response(),
        None => Json(json!({
            "status": "ok",
            "roles": current.roles(),
            "owner": current.owner,
        }))
        .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::permission::PermissionMode;
    use crate::server::people::RoleMode;

    #[test]
    fn stale_role_edits_cannot_restore_revoked_grants() {
        let mut people = People::default();
        let original = people.roles()[0].clone();
        let mut reduced = original.clone();
        reduced.apps = Some(vec![]);
        apply_owner_body(&mut people, &json!({"save_role":reduced,"expected_role":original})).unwrap();
        assert!(apply_owner_body(&mut people, &json!({"save_role":original,"expected_role":original})).is_err());
        assert_eq!(people.roles()[0], reduced);
    }

    #[test]
    fn owner_body_handles_mine_only_and_role_crud_and_rejects_bad_inputs() {
        let mut people = People::default();

        // mine_only
        assert_eq!(
            apply_owner_body(&mut people, &json!({ "mine_only": ["cfo", "cfo", " "] })),
            Ok(None)
        );
        assert_eq!(people.owner.mine_only, vec!["cfo".to_string()]);

        let minimal: Role = serde_json::from_value(json!({"name":"Minimal","level":"chat"})).unwrap();
        assert_eq!(minimal.apps, Some(vec![]), "missing grants must not mean all apps");

        // save_role with id: "" creates
        let created = apply_owner_body(
            &mut people,
            &json!({
                "save_role": {
                    "id": "",
                    "name": "Kid",
                    "level": "chat",
                    "apps": ["lingjing"],
                    "models": ["deepseek-flash"],
                    "daily_tokens": 50000,
                    "default_mode": "ask",
                    "maximum_mode": "auto"
                }
            }),
        )
        .unwrap()
        .expect("created role");
        assert!(!created.id.is_empty());
        assert_eq!(created.name, "Kid");
        assert_eq!(created.level, PermissionMode::Chat);
        assert_eq!(created.default_mode, RoleMode::Ask);
        assert_eq!(created.maximum_mode, RoleMode::Auto);

        // save_role with non-empty id updates
        let updated = apply_owner_body(
            &mut people,
            &json!({
                "save_role": {
                    "id": created.id,
                    "name": "Teen",
                    "level": "read",
                    "apps": null,
                    "models": [],
                    "daily_tokens": null,
                    "default_mode": "auto",
                    "maximum_mode": "auto"
                }
            }),
        )
        .unwrap()
        .expect("updated role");
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.name, "Teen");
        assert_eq!(updated.level, PermissionMode::Read);
        assert_eq!(updated.apps, None);

        // Assign created role -> delete_role must reject
        let friend = Person::for_test(Some("u-friend"));
        people
            .set(&friend, json!({ "role_id": created.id }).as_object().unwrap())
            .unwrap();
        assert!(apply_owner_body(&mut people, &json!({ "delete_role": created.id })).is_err());

        // Reassign to family -> delete_role succeeds
        people
            .set(&friend, json!({ "role_id": "family" }).as_object().unwrap())
            .unwrap();
        assert_eq!(
            apply_owner_body(&mut people, &json!({ "delete_role": created.id })),
            Ok(None)
        );
        assert!(!people.roles().iter().any(|r| r.id == created.id));

        // Bad payloads leave state unchanged
        let before = people.clone();
        for bad in [
            json!(null),
            json!({}),
            json!({ "mine_only": ["a"], "delete_role": "guest" }),
            json!({ "unknown": true }),
            json!({ "mine_only": "not-a-list" }),
            json!({ "delete_role": 123 }),
            json!({ "save_role": { "id": "", "name": " gUEst ", "level": "chat" } }),
            json!({ "save_role": { "id": "", "name": "", "level": "chat" } }),
            json!({ "save_role": { "id": "", "name": "Bad", "level": "admin" } }),
            json!({ "save_role": { "id": "", "name": "Bad", "level": "chat", "default_mode": "auto", "maximum_mode": "ask" } }),
            json!({ "save_role": { "id": "missing", "name": "Ghost", "level": "chat" } }),
        ] {
            assert!(apply_owner_body(&mut people, &bad).is_err(), "{bad}");
            assert_eq!(people, before, "failed owner mutation changed state: {bad}");
        }
    }
}
