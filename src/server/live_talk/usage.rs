//! What a talk's sockets used, as its page sums it, forwarded to linggen.dev
//! when Linggen Cloud paid for them (design-chat-voice § 2.7).
//!
//! The page sends its sums beside `next` (about once a minute) and with
//! `end`: per role (`talk`, `hear`, `speak`), the site's fields (talk:
//! `text_in`, `audio_in`, `text_out`, `audio_out` tokens; hear: `seconds`;
//! speak: `characters`) and `sequence`, the page's count of its reports for
//! that role in this talk — the site takes a (talk, role, sequence) once, so
//! a report sent again is not paid twice. Here they are checked, the
//! model is the engine's own for that role (never the page's word), and
//! they go on through `account::cloud_voice::report_usage` — the one engine
//! caller — only for a role whose newest grant Linggen Cloud paid
//! (`live::cloud_paid`). A person's own key costs Linggen nothing and is
//! not reported. Sent in the background: a page at `next` never waits.

use super::{Refusal, Talk};
use crate::live::{self, Role};
use serde::Deserialize;
use serde_json::Value;

/// The most sums one request carries: one per role, and a few more.
const MAX_SUMS: usize = 6;

/// One socket's sums.
#[derive(Debug, Deserialize)]
pub(crate) struct Used {
    role: String,
    /// The page's count of its reports for this role in this talk (0, 1, …).
    sequence: u64,
    usage: Value,
}

/// Forward what `talk`'s page says its sockets used. A sum that is not an
/// object of a known role, or is too large, refuses the request: the page
/// keeps it and sends it again.
pub(super) fn report(talk: &Talk, sums: Vec<Used>) -> Result<(), Refusal> {
    let checked = checked(sums)?;
    for (role, sequence, usage) in checked
        .into_iter()
        .filter(|(role, _, _)| live::cloud_paid(*role))
    {
        let Some(model) = live::offered_for(role).map(|p| p.model) else {
            continue;
        };
        let talk = talk.id.clone();
        tokio::spawn(async move {
            let sent = crate::account::cloud_voice::report_usage(
                &talk,
                role.word(),
                model,
                sequence,
                &usage,
            )
            .await;
            if let Err(why) = sent {
                tracing::info!(
                    "[live] {talk}'s {} usage not taken: {}",
                    role.word(),
                    why.word()
                );
            }
        });
    }
    Ok(())
}

/// The sums as roles and objects, or the request is refused.
fn checked(sums: Vec<Used>) -> Result<Vec<(Role, u64, Value)>, Refusal> {
    if sums.len() > MAX_SUMS {
        return Err(Refusal::BadRequest);
    }
    sums.into_iter()
        .map(
            |Used {
                 role,
                 sequence,
                 usage,
             }| {
                let role = live::Role::named(Some(&role)).filter(|_| !role.trim().is_empty());
                let small = serde_json::to_string(&usage)
                    .is_ok_and(|text| text.len() <= crate::account::cloud_voice::MAX_USAGE_BYTES);
                match (role, usage.is_object() && small) {
                    (Some(role), true) => Ok((role, sequence, usage)),
                    _ => Err(Refusal::BadRequest),
                }
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn used(role: &str, usage: Value) -> Used {
        Used {
            role: role.into(),
            sequence: 0,
            usage,
        }
    }

    #[test]
    fn sums_are_objects_of_a_known_role_and_small() {
        let Ok(ok) = checked(vec![
            used("hear", json!({"seconds": 12})),
            used("speak", json!({"characters": 300})),
        ]) else {
            panic!("good sums refused");
        };
        assert_eq!(
            ok.iter().map(|(r, _, _)| *r).collect::<Vec<_>>(),
            [Role::Hear, Role::Speak]
        );
        assert!(checked(Vec::new()).is_ok_and(|none| none.is_empty()));
        for bad in [
            vec![used("", json!({}))],
            vec![used("sing", json!({}))],
            vec![used("talk", json!(3))],
            vec![used("talk", json!({"t": "x".repeat(5000)}))],
            (0..7).map(|_| used("talk", json!({}))).collect(),
        ] {
            assert!(matches!(checked(bad), Err(Refusal::BadRequest)));
        }
    }

    /// The one engine road to linggen.dev's usage route: its address is
    /// named in `cloud_voice` alone, and only this file calls it.
    #[test]
    fn usage_reaches_the_site_by_one_road() {
        let files = |needle: &str| -> Vec<String> {
            let mut found: Vec<String> =
                crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"])
                    .into_iter()
                    .filter(|(_, code)| code.contains(needle))
                    .map(|(rel, _)| rel)
                    .collect();
            found.sort();
            found
        };
        assert_eq!(
            files("/api/live/usage\""),
            ["crates/linggen-engine/src/account/cloud_voice.rs"]
        );
        assert_eq!(
            files("report_usage("),
            [
                "crates/linggen-engine/src/account/cloud_voice.rs",
                "src/server/live_talk/usage.rs"
            ]
        );
        // Who paid is the engine's own record of its grants, read here alone.
        assert_eq!(
            files("cloud_paid("),
            [
                "crates/linggen-engine/src/live.rs",
                "src/server/live_talk/usage.rs"
            ]
        );
    }
}
