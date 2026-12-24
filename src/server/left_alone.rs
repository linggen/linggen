//! What the person wants left alone (`leave_alone`), on this Mac's side: a
//! phone's list met by this Mac's (`doc/webrtc-spec.md` § What is left
//! alone), and what their own lines here open again.

use super::person::{AccountRefused, Standing};
use super::ServerState;
use crate::account::data::DataAccount;
use crate::engine::events::ServerEvent;
use serde_json::{json, Value};

/// The answer to a `leave_alone` frame from a peer of `standing`, which
/// `person::judge_frame_account` judged: the list both now hold. Taken from
/// the owner's own devices alone, on a Mac signed in to their account.
pub(crate) fn met(state: &ServerState, standing: &Standing, frame: &Value) -> Value {
    let who = match standing.person().data_account() {
        Some(who @ DataAccount::Account(_)) if standing.is_owner() => who,
        _ => return AccountRefused::OtherAccount.body(),
    };
    let have = frame.get("have").unwrap_or(&Value::Null);
    let joined = match crate::leave_alone::join(&who, have) {
        Ok(joined) => joined,
        Err(why) => {
            tracing::warn!("[leave-alone] a phone's list was not joined: {why}");
            return json!({ "error": "not joined" });
        }
    };
    if joined.changed {
        let _ = state
            .events_tx
            .send(ServerEvent::LeaveAloneChanged { account: who });
    }
    json!({ "data": joined.document })
}

/// A line of the person `who`'s own, typed or spoken here, before the turn
/// that answers it: what it raises, or says may be talked about again, is
/// open. Only this Mac's own account's, whose list this is; not what they
/// say as an exercise, at a place whose skill is `practice`. The one way in
/// for every door their words come through (`leave_alone_lock_tests`).
pub(crate) async fn heard(state: &ServerState, who: Option<DataAccount>, skill: Option<&str>, line: &str) {
    let Some(who) = who.filter(|who| *who == crate::account::data::this_mac()) else {
        return;
    };
    if let Some(name) = skill {
        if state.manager.skills.get_skill(name).await.is_some_and(|s| s.practice) {
            return;
        }
    }
    match crate::leave_alone::heard(&who, line) {
        Ok(false) => {}
        Ok(true) => {
            let _ = state.events_tx.send(ServerEvent::LeaveAloneChanged { account: who });
        }
        Err(why) => tracing::warn!("[leave-alone] what a line opened was not written: {why}"),
    }
}
