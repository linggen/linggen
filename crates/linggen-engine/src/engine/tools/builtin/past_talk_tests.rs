//! What a row says, whose days are read. The rule itself is told in cases
//! (`src/server/chat/session_cases.json`, `past_talk`).

use super::*;

fn row(from: &str, content: &str) -> ChatMsg {
    serde_json::from_value(json!({
        "agent_id": "ling", "from_id": from, "to_id": "ling",
        "content": content, "timestamp": 1, "is_observation": false,
    }))
    .unwrap()
}

fn day(iso: &str) -> NaiveDate {
    iso.parse().unwrap()
}

fn keep(store: &SessionStore, iso: &str, person: Option<&str>, rows: &[ChatMsg]) {
    let id = day_session::id_for(day(iso), person);
    let meta = day_session::new_meta(&id, day(iso), "/w", ("ling", person));
    store.add_session_if_new(&meta).unwrap();
    for r in rows {
        store.add_chat_message(&id, r).unwrap();
    }
}

#[test]
fn only_what_someone_said_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::with_sessions_dir(dir.path().into());
    let mut tool = row("system", "a file's text");
    tool.is_observation = true;
    let mut call = row("ling", r#"{"type":"tool"}"#);
    call.is_observation = true;
    let mut paid = row("user", "what did lunch cost?");
    paid.place = Some("cfo".into());
    let rows = [
        row("user", "My flight lands at 6:40."),
        call,
        tool,
        row("ling", "Noted."),
        row("user", "[HIDDEN] Something happened: tell them."),
        row(
            "user",
            &format!("old kickoff. {}", crate::state_fs::row_author::SAY_CONTRACT),
        ),
        row("yinyue", "SILENT"),
        row("world", "it is evening"),
        row("compaction", "a summary"),
        row("memory", "a note"),
        paid,
    ];
    keep(&store, "2026-12-21", None, &rows);
    let line = |who: &str, said: &str, at: Option<&str>| Line {
        who: who.into(),
        said: said.into(),
        at: at.map(Into::into),
    };
    assert_eq!(
        lines_of(&store, day("2026-12-21"), None),
        [
            line("them", "My flight lands at 6:40.", None),
            line("ling", "Noted.", None),
            line("them", "what did lunch cost?", Some("cfo")),
        ]
    );
}

/// Data follows the account: one person's days are never another's.
#[test]
fn the_days_read_are_one_persons() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::with_sessions_dir(dir.path().into());
    keep(&store, "2026-12-20", None, &[row("user", "mine")]);
    keep(&store, "2026-12-21", None, &[row("user", "mine too")]);
    keep(&store, "2026-12-21", Some("u-2"), &[row("user", "theirs")]);
    assert_eq!(
        days_kept(&store, None),
        [day("2026-12-21"), day("2026-12-20")]
    );
    assert_eq!(days_kept(&store, Some("u-2")), [day("2026-12-21")]);
    assert_eq!(days_kept(&store, Some("u-3")), []);
    assert_eq!(
        lines_of(&store, day("2026-12-21"), Some("u-2"))[0].said,
        "theirs"
    );
    assert_eq!(lines_of(&store, day("2026-12-21"), Some("u-3")), []);
}

/// Closed by default: a guest of the owner's room and someone who named no
/// account read no day.
#[test]
fn who_reads_whose_days() {
    use crate::account::data::DataAccount;
    use crate::engine::session_policy::{days_under, ConsumerCeiling, SessionPolicy, Whose};
    let with = |whose| SessionPolicy {
        whose,
        ..SessionPolicy::owner()
    };
    assert_eq!(
        days_under(Some(&SessionPolicy::consumer(ConsumerCeiling::default()))),
        None
    );
    assert_eq!(days_under(Some(&with(Whose::NoAccount))), None);
    assert_eq!(
        days_under(Some(&with(Whose::Account(DataAccount::Local)))),
        None
    );
    assert_eq!(
        days_under(Some(&with(Whose::Account(DataAccount::Account(
            "u-2".into()
        ))))),
        Some(Some("u-2".into()))
    );
    assert!(days_under(Some(&SessionPolicy::owner())).is_some());
    // This Mac's own: the home account's plain day, any other's its own.
    let id = |s: &str| DataAccount::Account(s.into());
    let key = |mac: &DataAccount, home: &DataAccount| day_session::owner_key(mac, Some(home));
    assert_eq!(key(&id("u-1"), &id("u-1")), None);
    assert_eq!(key(&id("u-9"), &id("u-1")), Some("u-9".into()));
    assert_eq!(
        key(&DataAccount::Local, &id("u-1")),
        Some(day_session::LOCAL_OWNER.into())
    );
}

/// Work another agent handed over reads no day of the person's, unless the
/// person spoke in it; a `Task` child reads none.
#[test]
fn a_brief_reads_no_day() {
    let mut tools = Tools::new(std::env::temp_dir()).unwrap();
    assert!(tools.days_of().is_some());
    tools.delegated_session = true;
    assert_eq!(tools.days_of(), None);
    tools.person_spoke = true;
    assert!(tools.days_of().is_some());
    tools.set_delegation_depth(1);
    assert_eq!(tools.days_of(), None);
}
