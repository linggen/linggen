//! A skill's declared save (`cloud.save`), for a paired device — the phone
//! that plays the same game on its own and keeps it in step with this Mac
//! over the WebRTC channel (the tunnel is the only way a phone reaches these
//! routes; its peer identity rides `x-linggen-actor-device`).
//!
//!   GET /api/skill-save/{skill}   the save as it is here: `{fingerprint, body, rest_s}`
//!   PUT /api/skill-save/{skill}   `{base, body, over_changes?}` → `{done: saved | stale | in_play, …}`
//!
//! Unlike `skill_sync` (read-only by design: a declaration there cannot say
//! what a device's write means), a `cloud.save` already defines it — the
//! files, the lock, the conflict copies a pull leaves (`account/cloud_save`).
//! Nothing here knows which skill it serves.
//!
//! Its own account's save only (`doc/product-spec.md` design principle 9):
//! the device must name an account the relay has vouched for
//! (`PairedDevice::verified_claim`), and it reaches that account's save as
//! that account reaches the app (`person::app_reach`, `cloud_save::target`)
//! — the home account's existing files, another account's own root, never
//! another's. An unidentified peer and a claim not vouched for are refused.
//! The account's copy on linggen.dev is not touched here: this Mac's own
//! sync edges carry a change on only for the account it is signed in to,
//! and a phone of any other account syncs its save itself.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use std::sync::Arc;

use crate::account::cloud_save::peer::{self, PeerWrite};
use crate::account::cloud_save::{target, SaveTarget};
use crate::server::{ServerEvent, ServerState};

/// Why a peer may not reach the save: the words every account refusal is
/// answered with (`person::AccountRefused`).
pub(crate) use crate::server::person::AccountRefused as Refused;

/// The account a device stands for here: its claim once the relay has
/// verified it. A claim not verified is refused; no claim is no account.
pub(crate) fn verified_account_of(
    device: Option<&crate::server::api::pair::PairedDevice>,
) -> Result<Option<&str>, Refused> {
    let Some(d) = device else {
        return Ok(None);
    };
    match (&d.account, d.verified_claim()) {
        (Some(_), None) => Err(Refused::Unverified),
        (_, verified) => Ok(verified),
    }
}

/// A device that names an account, vouched for; which account's save it
/// reaches is its reach's ([`save_of`]).
fn gate(headers: &HeaderMap) -> Result<(), Response> {
    let devices = crate::server::api::pair::load_devices();
    let device = crate::server::api::pair::actor_for_headers(headers)
        .and_then(|a| devices.iter().find(|d| d.id == a.device));
    identified(verified_account_of(device))
        .map(|_| ())
        .map_err(|r| r.response())
}

/// A device's vouched account, required: none is `not-identified`.
fn identified(account: Result<Option<&str>, Refused>) -> Result<&str, Refused> {
    account?
        .filter(|a| !a.is_empty())
        .ok_or(Refused::NotIdentified)
}

/// The save as the asking device's use reaches it (`person::app_reach`:
/// 403 `not_your_app` when its account does not): its own account's files.
async fn save_of(state: &Arc<ServerState>, name: &str, headers: &HeaderMap) -> Result<SaveTarget, Response> {
    let not_found = || (StatusCode::NOT_FOUND, "no save for that skill").into_response();
    let skill = state.skills.get_skill(name).await.ok_or_else(not_found)?;
    let asker = crate::server::person::of_headers(headers);
    let reach = crate::server::person::app_reach(&asker, name)?;
    target(&skill, &reach).ok_or_else(not_found)
}

pub async fn get_save(
    State(state): State<Arc<ServerState>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = gate(&headers) {
        return r;
    }
    let save = match save_of(&state, &name, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    match peer::read(&save).await {
        Ok(copy) => Json(copy).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
pub struct PutBody {
    /// The fingerprint the device last read here ("" for no save).
    base: String,
    body: serde_json::Value,
    /// The device is replacing changes made here: keep them as copies.
    #[serde(default)]
    over_changes: bool,
}

pub async fn put_save(
    State(state): State<Arc<ServerState>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(req): Json<PutBody>,
) -> Response {
    if let Err(r) = gate(&headers) {
        return r;
    }
    let save = match save_of(&state, &name, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let done = match peer::write(&save, &req.base, &req.body, req.over_changes).await {
        Ok(d) => d,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    if let PeerWrite::Saved { conflicts, .. } = &done {
        // The page open here reads again (and says a copy was kept, when one was).
        let _ = state.events_tx.send(ServerEvent::SkillSaveChanged {
            skill: save.skill.clone(),
            version: 0,
            conflicts: conflicts.iter().map(|p| p.display().to_string()).collect(),
        });
    }
    Json(done).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a device that names an account is answered; which account's
    /// save it reaches is decided by its reach, not by this Mac's sign-in.
    #[test]
    fn only_a_device_with_an_account_reaches_a_save() {
        assert_eq!(identified(Ok(Some("u1"))), Ok("u1"));
        assert_eq!(identified(Ok(Some(""))), Err(Refused::NotIdentified));
        assert_eq!(identified(Ok(None)), Err(Refused::NotIdentified));
        assert_eq!(identified(Err(Refused::Unverified)), Err(Refused::Unverified));
    }

    /// A device's claim of the Mac's account counts only once the relay has
    /// verified it; verified, it is the account.
    #[test]
    fn an_unverified_claim_does_not_reach_the_save() {
        use crate::server::api::pair::{AccountRef, PairedDevice};
        let claimed = PairedDevice {
            account: Some(AccountRef {
                id: "u1".into(),
                email: None,
                name: None,
                at: None,
            }),
            ..Default::default()
        };
        assert_eq!(
            verified_account_of(Some(&claimed)),
            Err(Refused::Unverified)
        );
        let verified = PairedDevice {
            verified_account: Some("u1".into()),
            ..claimed
        };
        assert_eq!(verified_account_of(Some(&verified)), Ok(Some("u1")));
        assert_eq!(verified_account_of(None), Ok(None));
        assert_eq!(
            verified_account_of(Some(&PairedDevice::default())),
            Ok(None)
        );
    }
}
