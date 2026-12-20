//! What a saved row shows a page beyond its words: the marks its meta carries
//! on the wire. The one mapping both history readers share
//! (`workspace::get_workspace_state`, `sessions::get_skill_session_state`),
//! so a mark is added here once, never reader by reader.

use crate::state_fs::sessions::ChatMsg;

/// A row's marks, read off the row before its fields are moved into the
/// meta: `heard` (said aloud and heard) and `offers` (her buttons).
pub(super) struct Marks {
    heard: bool,
    offers: Vec<crate::perception::offer::Shown>,
}

impl Marks {
    /// The one wire read of a row's offers (`ChatMsg::offers`, locked in
    /// `structure_lock_tests.rs`).
    pub(super) fn of(row: &ChatMsg) -> Self {
        Self {
            heard: row.heard,
            offers: row.offers.clone(),
        }
    }

    /// Onto the row's meta. Each is left out when it has nothing to say.
    pub(super) fn onto(self, meta: &mut serde_json::Value) {
        // Said aloud and heard: the page draws its small mark.
        if self.heard {
            meta["heard"] = true.into();
        }
        // Her offers on her line: the page draws them as buttons under it,
        // in the shape her bubble's cue carries them.
        if !self.offers.is_empty() {
            meta["offers"] = crate::server::ui_events::offer_buttons(self.offers);
        }
    }
}

/// A row's words as a page reads them. A line of hers kept before
/// 2026-12-20 holds her offer labels as `[offer N: label]` text: they are
/// taken out here, so no surface shows the marker (a 3.0 phone reads
/// `content` raw). Anyone else's words are as they are.
pub(super) fn words(from_id: &str, words: String) -> String {
    if from_id != crate::engine::agent::COMPANION_AGENT_ID || !words.contains("[offer ") {
        return words;
    }
    crate::server::resident::without_offer_markers(&words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perception::offer::{Offer, Shown};

    fn row(from: &str, content: &str) -> ChatMsg {
        let mut msg: ChatMsg = serde_json::from_value(serde_json::json!({
            "agent_id": from, "from_id": from, "to_id": "user",
            "content": content, "timestamp": 1, "is_observation": false,
        }))
        .unwrap();
        msg.offers = vec![Shown {
            label: "去灵田".into(),
            offer: Offer::Open {
                skill: "lingjing".into(),
                view: Some("lingtian".into()),
            },
        }];
        msg
    }

    #[test]
    fn her_buttons_ride_the_meta_in_the_cues_shape() {
        let mut meta = serde_json::json!({});
        Marks::of(&row("yinyue", "熟了。")).onto(&mut meta);
        assert_eq!(
            meta["offers"],
            serde_json::json!([{ "label": "去灵田", "kind": "open", "skill": "lingjing", "tool": null, "args": null, "tier": null, "view": "lingtian" }])
        );
        assert!(meta.get("heard").is_none());
        let mut bare = serde_json::json!({});
        let mut plain = row("yinyue", "x");
        plain.offers.clear();
        Marks::of(&plain).onto(&mut bare);
        assert_eq!(
            bare,
            serde_json::json!({}),
            "a row with nothing to mark carries nothing"
        );
    }

    #[test]
    fn an_old_row_of_hers_loses_its_markers_and_no_one_elses_words_change() {
        let old = "Your Mac is nearly full. [offer 1: Open Files]";
        assert_eq!(words("yinyue", old.to_string()), "Your Mac is nearly full.");
        assert_eq!(
            words("user", old.to_string()),
            old,
            "a person's words are theirs"
        );
        assert_eq!(words("yinyue", "Just a line.".to_string()), "Just a line.");
    }
}
