//! The day's session, as the server resolves it (`doc/session.md`
//! § Linggen's daily session). With `agent.daily_session` on, the chats the
//! person is in — an app's chat, Yinyue's own and unprompted turns, a
//! hand-off from the phone — are the daily session; each turn stands in the
//! place of the page it came from. Missions, delegated runs (`agent_run`)
//! and sessions an app makes for a one-off job keep sessions of their own.
//!
//! The id is the day's (`state_fs::day_session`), so it is found again after
//! a restart; it is made on first use.

use crate::engine::agent::{AgentManager, COMPANION_AGENT_ID};
use crate::server::person::Person;
use crate::state_fs::day_session;
use crate::state_fs::sessions::{ChatMsg, SessionMeta};

/// The agent that leads the day's session and answers what is not
/// addressed to Yinyue.
const LEAD: &str = "ling";

/// Whether the setting is on.
pub(crate) async fn enabled(manager: &AgentManager) -> bool {
    manager.daily_session()
}

/// The day's session a chat from `app` (`None`: home — her own turns, the
/// main page, the Mac's own chat) of the person `user_id` names joins, made
/// if it is not there yet: their own day, the builder's when it names the
/// builder or no one. `None` while the setting is off, for an app that
/// keeps a session of its own ([`takes`]), and for a caller who is no one
/// yet. Every way into the day asks here; nothing else makes or names a
/// day's id (the lock test below).
pub(crate) async fn day_for(manager: &AgentManager, asker: &Person, app: Option<&str>) -> Option<String> {
    if !enabled(manager).await || !takes(manager, app).await {
        return None;
    }
    let person = asker.day_key()?;
    Some(current(manager, person.as_deref()))
}

/// Whether a chat from `app` may be the day's: home and app chats may join.
pub(crate) async fn takes(manager: &AgentManager, app: Option<&str>) -> bool {
    let _ = (manager, app);
    true
}

/// Whether `session_id` is a day's session that `app` joins: its page's
/// tools then run in it as in a session of the app's own. Whose day it is,
/// is `may_enter`'s.
pub(crate) async fn is_a_day_with(manager: &AgentManager, session_id: &str, app: &str) -> bool {
    is_day(session_id) && enabled(manager).await && takes(manager, Some(app)).await
}

/// Whether the person `user_id` names may read and write session
/// `session_id` — list it, chat into it, read its state or images, steer,
/// cancel or clear its runs, answer its questions, rename or delete it. A
/// day is its own person's alone, and the owner's day is the account this
/// Mac stands as now (`Person::day_key`). Any other session: this Mac's own
/// use (the owner) enters only the sessions of the account it stands as now
/// — a session made for it is the account this Mac stood as then (its
/// meta's `mac_account`; none, as on every session from before, is the home
/// account); anyone else enters the sessions made for them (its meta's
/// `user_id`, [`Person::from_wire`]). A session not kept yet is the asker's
/// to make; one named in a way no session is, or kept but unreadable, is
/// read as the home account's. No one (a peer that named no device) enters
/// no kept session. The one rule every check point and every list asks.
pub(crate) fn may_enter(session_id: &str, asker: &Person) -> bool {
    let store = crate::state_fs::SessionStore::global();
    may_enter_in(store, session_id, asker, crate::account::data::this_mac())
}

/// Whether the person `asker` may be sent session `session_id`'s events —
/// the rule every channel and page state asks. [`may_enter`], but a session
/// not kept yet is nobody's to follow: only the owner is sent its events
/// (this Mac's own runs start before they are kept). `None` says so, for a
/// caller that keeps answers for a while: it may be kept, and theirs, a
/// moment later.
pub(crate) fn may_be_sent(session_id: &str, asker: &Person) -> Option<bool> {
    let store = crate::state_fs::SessionStore::global();
    may_be_sent_in(store, session_id, asker, crate::account::data::this_mac())
}

/// [`may_be_sent`] against the sessions kept in `store`, with this Mac
/// standing as `mac`.
fn may_be_sent_in(
    store: &crate::state_fs::SessionStore,
    session_id: &str,
    asker: &Person,
    mac: crate::account::data::DataAccount,
) -> Option<bool> {
    let day = day_session::day_in(session_id).is_some();
    if !day && !asker.is_owner() && matches!(kept_for(store, session_id), Kept::No) {
        return None;
    }
    Some(may_enter_in(store, session_id, asker, mac))
}

/// [`may_enter`] for this Mac's own use standing as `account`, whatever is
/// signed in now: for a use that acts for an account of its own choosing
/// (memory's scan, for the account memory is kept for).
pub(crate) fn may_enter_as(session_id: &str, account: crate::account::data::DataAccount) -> bool {
    let store = crate::state_fs::SessionStore::global();
    may_enter_in(store, session_id, &crate::server::person::owner(), account)
}

/// [`may_enter`] for a session whose meta is at hand (a list).
pub(crate) fn may_enter_kept(meta: &SessionMeta, asker: &Person) -> bool {
    kept_may_enter(meta, asker, crate::account::data::this_mac())
}

/// [`may_enter_kept`] with this Mac standing as `mac`.
fn kept_may_enter(meta: &SessionMeta, asker: &Person, mac: crate::account::data::DataAccount) -> bool {
    match day_session::day_in(&meta.id) {
        Some(day) => is_their_day(day, &meta.id, asker, mac),
        None => asker.enters_kept_at((meta.user_id.as_deref(), meta.mac_account.as_ref()), mac),
    }
}

/// [`may_enter`] against the sessions kept in `store`, with this Mac
/// standing as `mac`.
fn may_enter_in(
    store: &crate::state_fs::SessionStore,
    session_id: &str,
    asker: &Person,
    mac: crate::account::data::DataAccount,
) -> bool {
    if let Some(day) = day_session::day_in(session_id) {
        return is_their_day(day, session_id, asker, mac);
    }
    match kept_for(store, session_id) {
        Kept::No => true,
        Kept::For(meta) => kept_may_enter(&meta, asker, mac),
        Kept::Unreadable => asker.enters_kept_at((None, None), mac),
    }
}

/// Whether day `day`'s session `session_id` is `asker`'s own day, with this
/// Mac standing as `mac`.
fn is_their_day(day: chrono::NaiveDate, session_id: &str, asker: &Person, mac: crate::account::data::DataAccount) -> bool {
    let Some(person) = asker.day_key_at(mac) else {
        return false;
    };
    day_session::id_for(day, person.as_deref()) == session_id
}

/// Whether a session is kept, and its meta.
enum Kept {
    No,
    For(Box<SessionMeta>),
    /// Named in a way no session is, or kept but not readable.
    Unreadable,
}

fn kept_for(store: &crate::state_fs::SessionStore, session_id: &str) -> Kept {
    let plain = !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain {
        return Kept::Unreadable;
    }
    match store.get_session_meta(session_id) {
        Ok(None) => Kept::No,
        Ok(Some(meta)) => Kept::For(Box::new(meta)),
        Err(_) => Kept::Unreadable,
    }
}

/// Whether `person` is the builder.
pub(crate) fn is_builder(person: &Person) -> bool {
    person.is_owner()
}

/// Whether the caller `user_id` names is given what is the builder's alone —
/// an agent's notes, her own thread: with the setting on, the builder only
/// (a phone signed out is its own person, as memory reads it); with it off,
/// anyone, as before days.
pub(crate) async fn shares_builders(manager: &AgentManager, asker: &Person) -> bool {
    !enabled(manager).await || is_builder(asker)
}

/// Whether session `session_id` is the builder's: their day, or — with the
/// setting on — any session this Mac's own use may enter now ([`may_enter`]:
/// not made for another person, nor for another account at this Mac). With
/// the setting off every session is, as before days.
pub(crate) async fn is_builders(manager: &AgentManager, session_id: Option<&str>) -> bool {
    let Some(sid) = session_id else {
        return true;
    };
    if day_session::day_in(sid).is_none() && !enabled(manager).await {
        return true;
    }
    may_enter(sid, &crate::server::person::owner())
}

/// Whose session `session_id` is, as its meta keeps it: a day its own
/// person's, any other session the person it was made for. `None` (her own
/// thread, what the engine starts itself) and a session not kept are the
/// builder's. A session made for this Mac's own use while it stood as
/// another account than it does now is no one's here ([`may_enter`]): its
/// run, still going, is told to no surface of the account here now.
pub(crate) fn whose_session(manager: &AgentManager, session_id: Option<&str>) -> Person {
    let meta = session_id.and_then(|sid| manager.global_sessions.get_session_meta(sid).ok().flatten());
    let Some(meta) = meta else {
        return crate::server::person::owner();
    };
    let person = Person::from_wire(meta.user_id.as_deref());
    match person.is_owner() && !may_enter_kept(&meta, &person) {
        true => crate::server::person::no_one(),
        false => person,
    }
}

/// Today's session id for `person` (`state_fs::day_session::today`), made
/// if missing. It is made once: a kept day is never written over, even when
/// it cannot be read now or another request made it a moment ago.
fn current(manager: &AgentManager, person: Option<&str>) -> String {
    let day = day_session::today();
    let sid = day_session::id_for(day, person);
    let cwd = crate::util::resolve_path(&crate::paths::ensure_default_workspace());
    let meta = day_session::new_meta(&sid, day, &cwd.to_string_lossy(), (LEAD, person));
    if let Err(e) = manager.global_sessions.add_session_if_new(&meta) {
        tracing::warn!("[day] could not make {sid}: {e}");
    }
    sid
}

/// Whether a request for a new session of `skill` is an app's chat, which
/// the day's session takes: not a session bound to its own values (a test
/// save), not one made with tools withheld (an app's one-off job — an NPC's
/// talk, a prefetch), not a consumer's or another runtime's.
pub(crate) fn takes_new_chat(
    skill: Option<&str>,
    bound: bool,
    withheld: bool,
    owner_linggen: bool,
) -> bool {
    skill.is_some() && !bound && !withheld && owner_linggen
}

/// Seat Yinyue in the day's session: she is seated when she first speaks
/// there.
pub(crate) async fn seat_her(manager: &AgentManager, session_id: &str) {
    if is_day(session_id) {
        crate::server::chat::members::seat(manager, session_id, COMPANION_AGENT_ID).await;
    }
}

/// The rows of session `session_id` a page may be shown, and — in a day's
/// session — its meta, for the page to show the place each row was written
/// in and fold other apps' talk. `asker`: the person the page's channel is
/// (`None`: the builder) — a day is shown only to its own person.
pub(crate) fn rows_for_page(
    manager: &AgentManager,
    session_id: &str,
    asker: &Person,
) -> (Vec<ChatMsg>, Option<SessionMeta>) {
    if !may_enter(session_id, asker) {
        return (Vec::new(), None);
    }
    let store = &manager.global_sessions;
    let rows = store.get_chat_history(session_id).unwrap_or_default();
    let Ok(Some(meta)) = store.get_session_meta(session_id) else {
        return (rows, None);
    };
    let shown = is_day(session_id).then_some(meta);
    (rows, shown)
}

/// A history row's meta with the place it was written in, for a day's
/// session (`meta` is that session's; `None` elsewhere: no place is shown).
/// The compaction summary is the day's and shows none.
pub(crate) fn with_place(
    mut row_meta: serde_json::Value,
    row: &ChatMsg,
    meta: Option<&SessionMeta>,
) -> serde_json::Value {
    if let Some(place) = meta.and_then(|meta| row.place_of(meta)) {
        row_meta["place"] = serde_json::Value::from(place);
    }
    row_meta
}

/// Whether `session_id` is a day's session.
pub(crate) fn is_day(session_id: &str) -> bool {
    day_session::is_day_session(session_id)
}

/// Who asks for a day by URL: the person on the page's channel
/// (`rtc::peer::control` sets it); none is the builder.
#[derive(serde::Deserialize)]
pub(crate) struct Asker {
    #[serde(default)]
    pub(crate) user_id: Option<String>,
    /// The app the hand-off is for: an app that keeps a session of its own
    /// is given no day.
    #[serde(default)]
    pub(crate) skill: Option<String>,
}

/// GET /api/sessions/day[?skill=] — the day's session for a surface that
/// joins it (the phone's hand-off): `{on, id, cwd}`; `id` is null while the
/// setting is off, and for an app that keeps a session of its own.
pub(crate) async fn day_session_api(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<crate::server::ServerState>>,
    axum::extract::Query(asker): axum::extract::Query<Asker>,
) -> axum::Json<serde_json::Value> {
    let on = enabled(&state.manager).await;
    let person = Person::from_wire(asker.user_id.as_deref());
    let Some(id) = day_for(&state.manager, &person, asker.skill.as_deref()).await else {
        return axum::Json(serde_json::json!({ "on": on, "id": null }));
    };
    let cwd = state
        .manager
        .global_sessions
        .get_session_meta(&id)
        .ok()
        .flatten()
        .map(|m| m.cwd);
    axum::Json(serde_json::json!({ "on": true, "id": id, "cwd": cwd }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apps_chat_joins_and_its_one_off_jobs_stay_apart() {
        assert!(takes_new_chat(Some("cfo"), false, false, true));
        assert!(
            !takes_new_chat(None, false, false, true),
            "a New chat stays apart"
        );
        assert!(
            !takes_new_chat(Some("lingjing"), true, false, true),
            "a test save"
        );
        assert!(
            !takes_new_chat(Some("lingjing"), false, true, true),
            "an NPC talk"
        );
        assert!(
            !takes_new_chat(Some("cfo"), false, false, false),
            "a consumer"
        );
    }

    /// A session is its person's: another person may not name it — nor no
    /// one, nor by an id no session has; a session not kept yet is theirs
    /// to make; the builder (this Mac, never signed in: it is home) enters
    /// every one made for this Mac's own use, and none made for another.
    #[test]
    fn a_session_is_its_persons() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(dir.path().into());
        let made_for = |id: &str, user: Option<&str>| {
            let mut meta = crate::state_fs::sessions::SessionMeta::default();
            meta.id = id.into();
            meta.user_id = user.map(str::to_string);
            store.add_session(&meta).unwrap();
        };
        made_for("sess-1-builder", None);
        made_for("sess-2-friend", Some("u-friend"));
        made_for("sess-3-local", Some("__local__"));
        let mac = crate::account::data::this_mac();
        let enters = |sid: &str, who: Option<&str>| may_enter_in(&store, sid, &Person::from_wire(who), mac.clone());
        assert!(!enters("sess-1-builder", Some("u-friend")));
        assert!(!enters("sess-3-local", Some("u-friend")));
        assert!(enters("sess-2-friend", Some("u-friend")));
        assert!(!enters("sess-2-friend", Some("u-other")));
        assert!(!may_enter_in(&store, "sess-2-friend", &Person::test_no_one(), mac.clone()));
        assert!(enters("sess-9-new", Some("u-friend")), "a session not kept yet");
        assert!(!enters("../sess-2-friend", Some("u-friend")));
        assert!(!enters("", Some("u-friend")), "no session named: a run of no session");
        for sid in ["sess-1-builder", "sess-3-local", ""] {
            assert!(enters(sid, None), "the builder: {sid}");
            assert!(enters(sid, Some("__local__")), "this machine: {sid}");
        }
        assert!(!enters("sess-2-friend", None), "another account's session is not the builder's");
    }

    /// What a person is sent is what they may enter, less a session not kept
    /// yet: that is the owner's alone until it is somebody's.
    #[test]
    fn a_person_is_sent_only_what_is_kept_for_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(dir.path().into());
        let mac = crate::account::data::this_mac();
        let sent = |sid: &str, who: &Person| may_be_sent_in(&store, sid, who, mac.clone());
        let friend = Person::from_wire(Some("u-friend"));
        assert_eq!(sent("sess-1-new", &friend), None, "nobody's yet");
        assert_eq!(sent("sess-1-new", &Person::test_no_one()), None);
        assert_eq!(sent("sess-1-new", &Person::test_owner()), Some(true));
        let mut meta = crate::state_fs::sessions::SessionMeta::default();
        meta.id = "sess-1-new".into();
        meta.user_id = Some("u-friend".into());
        store.add_session(&meta).unwrap();
        assert_eq!(sent("sess-1-new", &friend), Some(true), "kept for them");
        assert_eq!(sent("sess-1-new", &Person::from_wire(Some("u-other"))), Some(false));
        assert_eq!(sent("sess-1-new", &Person::test_no_one()), Some(false));
        assert_eq!(sent("sess-1-new", &Person::test_owner()), Some(false));
        assert_eq!(sent("../sess-1-new", &friend), Some(false));
        assert_eq!(sent("sess-day-2026-11-16", &friend), Some(false), "the owner's day");
    }

    /// Whose a session is, is not read again on the channel's side: nothing
    /// under `rtc/` reads a session's `user_id` (a `.user_id` there is the
    /// channel's own, or this Mac's `account`), and the rule is asked where these files ask it.
    #[test]
    fn the_channel_judges_no_session_by_itself() {
        let files = crate::server::lock_scan::production_code(&["src/server/rtc"]);
        assert!(files.len() > 10, "the scan reads rtc/");
        for (file, code) in files {
            for (at, _) in code.match_indices(".user_id") {
                let before = code[..at].trim_end();
                let of = before.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
                assert!(
                    matches!(of, "user_ctx" | "user" | "account"),
                    "{file}: reads `{of}.user_id`: whose a session is, is `day_session::may_be_sent`'s to say"
                );
            }
        }
    }

    #[test]
    fn a_session_bound_or_withholding_is_kept_apart() {
        use crate::engine::session_spec::is_kept_apart;
        let mut meta = SessionMeta::default();
        assert!(!is_kept_apart(&meta));
        meta.withheld_tools = vec!["mcp__memory".into()];
        assert!(is_kept_apart(&meta));
        let mut bound = SessionMeta::default();
        bound.params.insert("save".into(), "test".into());
        assert!(is_kept_apart(&bound));
    }

    /// Each file's count of `patterns`, against the list it must match.
    fn check(patterns: &[&str], listed: &[(&str, usize, &str)], what: &str) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for dir in ["src", "crates/linggen-engine/src"] {
            crate::server::lock_scan::rust_files(&root.join(dir), &mut files);
        }
        for file in files {
            let rel = file.strip_prefix(root).unwrap().to_string_lossy().to_string();
            if rel == "src/server/day_session.rs" || rel == "crates/linggen-engine/src/state_fs/sessions.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let found: usize = patterns.iter().map(|p| text.matches(p).count()).sum();
            let want = listed.iter().find(|(f, _, _)| *f == rel).map_or(0, |e| e.1);
            assert_eq!(found, want, "{rel} {what}: look at it, then list it");
        }
    }

    /// Every way into the day, each asking the one rule (`day_for`, which
    /// asks [`takes`]): a new way in fails here until it is looked at and
    /// listed, and nothing outside this module names or makes a day's id.
    const WAYS_IN: &[(&str, usize, &str)] = &[
        ("src/server/chat/handler.rs", 2, "a chat with no session yet, or naming another person's day"),
        ("src/server/api/sessions.rs", 2, "POST /api/sessions, and an app's list"),
        ("src/server/yinyue_moments.rs", 1, "her moments, in the app they came from"),
        ("src/server/resident/triggers.rs", 1, "a message delivered to an agent's chat"),
        ("src/server/resident/session_roll.rs", 1, "her own thread: home"),
        ("src/server/welcome.rs", 1, "Ling's first-open greeting, in the owner's day"),
    ];

    /// The only files outside this module that make a day's meta.
    const MAKES_A_DAY: &[(&str, usize, &str)] = &[
        (
            "crates/linggen-engine/src/engine/session_spec/tests.rs",
            3,
            "fixtures: the daily preset's row in the spec's table test, and a day in a project folder never codes",
        ),
        ("src/server/rtc/page_state.rs", 1, "fixture: the owner's day takes an approval mode"),
        (
            "crates/linggen-engine/src/engine/tools/builtin/past_talk.rs",
            3,
            "reads a person's own earlier days back, by their exact ids; makes none",
        ),
        ("crates/linggen-engine/src/engine/tools/builtin/past_talk_tests.rs", 2, "fixtures: kept days to read back"),
    ];

    /// Every list of the kept sessions outside the store, and whether it
    /// shows or hands on sessions (`true`: the file asks [`may_enter`] /
    /// [`may_enter_kept`], the one rule) or only reads something that is no
    /// session's content (`false`, with the reason). A new list fails here
    /// until it is looked at and listed.
    const LISTS: &[(&str, usize, bool, &str)] = &[
        ("src/server/rtc/page_state.rs", 2, true, "the page's sessions, its project's, and their runs and questions"),
        ("src/server/api/sessions.rs", 1, true, "an app's sessions"),
        ("src/server/resident/triggers.rs", 1, true, "where an agent's message to an app is delivered"),
        ("src/server/resident/session_roll.rs", 1, true, "her thread's last line, carried into the next"),
        ("src/server/api/workspace.rs", 1, false, "the folders the file browser may open; no session is shown"),
        ("crates/linggen-engine/src/engine/agent/met.rs", 1, false, "whether an agent has spoken yet; no session is shown"),
        ("src/server/welcome.rs", 1, true, "whether an account has used this Mac: its own sessions, as the rule admits; none is shown"),
        (
            "crates/linggen-engine/src/engine/tools/builtin/past_talk.rs",
            1,
            false,
            "the dates of one person's own days, by their exact id; whose they are is `session_policy::days_under`",
        ),
    ];

    #[test]
    fn every_list_of_sessions_asks_the_one_rule() {
        let listed: Vec<(&str, usize, &str)> = LISTS.iter().map(|(f, n, _, why)| (*f, *n, *why)).collect();
        check(&[concat!("list_", "sessions("), concat!("list_", "sessions_paginated(")], &listed, "lists the kept sessions");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for (file, _, asks, why) in LISTS {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            assert!(!asks || text.contains(concat!("may_", "enter")), "{file} ({why}) shows sessions: ask may_enter");
        }
    }

    #[test]
    fn every_way_into_the_day_asks_the_one_rule() {
        check(&[concat!("day_", "for(")], WAYS_IN, "comes into the day");
        let own_ids = [
            concat!("day_session::", "id_for("),
            concat!("day_session::", "new_meta("),
            concat!("day_session::", "today("),
        ];
        check(&own_ids, MAKES_A_DAY, "names or makes a day's id itself");
    }
}
