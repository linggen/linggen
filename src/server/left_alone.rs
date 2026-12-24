//! A phone's list of what its person wants left alone, met by this Mac's
//! (`leave_alone`; `doc/webrtc-spec.md` § What is left alone).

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
