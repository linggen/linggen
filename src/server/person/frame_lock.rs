//! The lock on where a device's request is judged as its own account
//! (`person::judge_frame_account`): one place reads and compares the account
//! a frame names, and every lane a peer sends requests on — control, media,
//! inference — is handed a frame only after it, from the one way a peer's
//! message comes in (`PeerLoop::on_channel_data`). A device's HTTP request
//! over the LAN (`person::lan_request_as`) is not a frame and names no
//! account.

use crate::server::lock_scan::production_code;

const PERSON: &str = "src/server/person.rs";
const PEER: &str = "src/server/rtc/peer/mod.rs";
const CONTROL: &str = "src/server/rtc/peer/control.rs";

/// Each file of production code holding `needle`, with its count; this file
/// names what it scans for and is left out.
fn sites(needle: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = production_code(&["src", "crates/linggen-engine/src"])
        .into_iter()
        .filter(|(rel, _)| rel != "src/server/person/frame_lock.rs")
        .map(|(rel, code)| (rel, code.matches(needle).count()))
        .filter(|(_, n)| *n > 0)
        .collect();
    out.sort();
    out
}

fn at(files: &[(&str, usize)]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = files.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    out.sort();
    out
}

/// The code of `PeerLoop::on_channel_data`, to the function after it.
fn entrance() -> String {
    let code = production_code(&["src/server/rtc/peer"])
        .into_iter()
        .find(|(rel, _)| rel == PEER)
        .map(|(_, code)| code)
        .unwrap();
    let body = code.split_once("async fn on_channel_data(").unwrap().1;
    body.split_once("    fn incoming_of(").unwrap().0.to_string()
}

/// A frame's account is read and compared in `person::judge_frame_account`
/// alone (`identify`'s own record aside, which states the claim); a second
/// reader fails here.
#[test]
fn a_frames_account_is_read_in_one_place() {
    assert_eq!(
        sites(concat!(".get(", "\"account\")")),
        at(&[(CONTROL, 1), (PERSON, 1)]),
        "a frame's account is read by person::judge_frame_account alone; identify reads its record"
    );
    // The engine's own kept value under its account (`account::kept`).
    assert_eq!(
        sites(concat!("[\"", "account\"]")),
        at(&[("crates/linggen-engine/src/account/mod.rs", 1)])
    );
    assert_eq!(
        sites(concat!("judge_frame", "_account(")),
        at(&[(PEER, 1), (PERSON, 1)]),
        "judged once, at the one way a peer's message comes in"
    );
}

/// Every lane is handed a frame only after the judge: one way a peer's
/// message comes in on the server (the other is this Mac dialing a room as
/// its consumer), each lane's handler called once, from there, after the
/// judge — a lane dispatched from anywhere else, or before it, fails here.
#[test]
fn every_lane_is_handed_a_frame_only_after_the_judge() {
    assert_eq!(
        sites(concat!("Event::Channel", "Data(")),
        at(&[(PEER, 1), ("src/server/rtc/proxy_client.rs", 1)])
    );
    let code = entrance();
    let judged = code
        .find(concat!("judge_frame", "_account("))
        .expect("the entrance judges");
    for lane in [
        "self.on_control_data(",
        "self.on_media_data(",
        "self.on_inference_data(",
    ] {
        assert_eq!(
            sites(lane),
            at(&[(PEER, 1)]),
            "{lane} is called from the entrance alone"
        );
        let called = code
            .find(lane)
            .unwrap_or_else(|| panic!("{lane} is dispatched by the entrance"));
        assert!(judged < called, "{lane} follows the judge");
    }
    // An upload's bytes, before the judge: the `put_begin` that began it was judged.
    let bytes = code.find("self.on_media_bytes(").expect("a media chunk");
    assert!(bytes < judged);
    for handler in [
        "handle_control_message(",
        "media_channel::spawn_get(",
        "media_channel::handle_text(",
        "media_channel::handle_binary(",
    ] {
        let calls: usize = sites(handler)
            .iter()
            .filter(|(f, _)| f == PEER)
            .map(|(_, n)| n)
            .sum();
        assert_eq!(calls, 1, "{handler} is called once, from its lane");
    }
}
