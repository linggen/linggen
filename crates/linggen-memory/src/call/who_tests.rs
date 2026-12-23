use super::*;

fn person(id: &str, name: &str) -> Person {
    Person {
        id: id.into(),
        name: Some(name.into()),
    }
}

fn mei() -> Who {
    Who::Person(person("u-2", "Mei"))
}

/// This machine signed in to `signed_in` (none: signed out), with `home`.
fn machine(signed_in: Option<&str>, home: Home) -> Machine {
    Machine {
        signed_in: signed_in.map(|id| person(id, &format!("name of {id}"))),
        home,
    }
}

fn home_h() -> Home {
    Home::Account("u-home".into())
}

/// The usual machine: signed in to its home account.
fn at_home() -> Machine {
    machine(Some("u-home"), home_h())
}

fn refusal(e: MemError) -> (u16, &'static str, String) {
    (e.code.http_status(), e.code.code(), e.message)
}

/// The verbs an account other than home may run, written out — the table
/// must say the same.
const ONE_ACCOUNT: [&str; 15] = [
    "search",
    "list",
    "count",
    "get",
    "add",
    "add_batch",
    "update",
    "delete",
    "forget",
    "session_start",
    "stats",
    "tasks",
    "recall",
    "task_commit",
    "task_brief",
];

#[test]
fn the_table_keeps_exactly_these_verbs_per_account() {
    for v in verbs::VERBS {
        assert_eq!(
            v.reach == RunnableBy::Person,
            ONE_ACCOUNT.contains(&v.name),
            "{}",
            v.name
        );
    }
    let machine: Vec<&str> = verbs::VERBS
        .iter()
        .filter(|v| machine_only(v.name))
        .map(|v| v.name)
        .collect();
    assert_eq!(machine, ["restamp", "accounts"]);
    assert!(!machine_only("wat"));
}

/// The one decision, case by case: the home account (signed in, or this
/// machine signed out) reads its own rows and the unstamped ones; any other
/// account its own alone; no readable home and no account — no one.
#[test]
fn whose_a_call_is() {
    let home = Some(AccountScope::Home(Some("u-home".into())));
    assert_eq!(scope_of(&Who::Owner, &at_home()), home);
    assert_eq!(scope_of(&Who::Owner, &machine(None, home_h())), home);
    assert_eq!(
        scope_of(&Who::Owner, &machine(None, Home::NotYet)),
        Some(AccountScope::Home(None))
    );
    assert_eq!(
        scope_of(&Who::Owner, &machine(Some("u-b"), home_h())),
        Some(AccountScope::Id("u-b".into()))
    );
    assert_eq!(
        scope_of(&Who::Owner, &machine(Some("u-b"), Home::Unknown)),
        Some(AccountScope::Id("u-b".into()))
    );
    assert_eq!(scope_of(&Who::Owner, &machine(None, Home::Unknown)), None);
    // A phone is its person, the home account's own phone included.
    assert_eq!(
        scope_of(&mei(), &at_home()),
        Some(AccountScope::Id("u-2".into()))
    );
    let homes_phone = Who::Person(person("u-home", "Alex"));
    assert_eq!(
        scope_of(&homes_phone, &machine(Some("u-b"), home_h())),
        home
    );
    // The direct path is the home account's alone.
    assert!(home_use(&at_home()).is_some());
    assert!(home_use(&machine(Some("u-b"), home_h())).is_none());
    assert!(home_use(&machine(None, Home::Unknown)).is_none());
}

fn fit_at(who: &Who, verb: &str, args: &mut Value, at: &Machine) -> Result<(), MemError> {
    fit(who, verb, args, at)
}

/// Signed in to the home account, this machine's rows are stamped with it;
/// signed out, with none; whatever the body claimed comes off.
#[test]
fn this_machines_rows_are_stamped_with_the_account_signed_in() {
    let claim =
        || json!({"content": "x", "account_id": "u-9", "account": "u-9", "all_accounts": true});
    let mut add = claim();
    fit_at(&Who::Owner, "add", &mut add, &at_home()).unwrap();
    assert_eq!(
        add,
        json!({"content": "x", "home": true, "account": "u-home", "account_id": "u-home", "account_name": "name of u-home"})
    );
    let mut add = claim();
    fit_at(&Who::Owner, "add", &mut add, &machine(None, home_h())).unwrap();
    assert_eq!(
        add,
        json!({"content": "x", "home": true, "account": "u-home"})
    );
    let mut add = claim();
    fit_at(&Who::Owner, "add", &mut add, &machine(None, Home::NotYet)).unwrap();
    assert_eq!(add, json!({"content": "x"}));
    // Another account signed in here: its own stamp, its own rows.
    let mut add = claim();
    fit_at(
        &Who::Owner,
        "add",
        &mut add,
        &machine(Some("u-b"), home_h()),
    )
    .unwrap();
    assert_eq!(
        add,
        json!({"content": "x", "account": "u-b", "account_id": "u-b", "account_name": "name of u-b"})
    );
    let mut list = json!({"tier": "core", "account": "u-home", "home": true});
    fit_at(
        &Who::Owner,
        "list",
        &mut list,
        &machine(Some("u-b"), home_h()),
    )
    .unwrap();
    assert_eq!(list, json!({"tier": "core", "account": "u-b"}));
}

/// Another account at this machine runs only the verbs kept per account —
/// the upkeep records are the home account's — and
/// the home account runs every verb.
#[test]
fn another_account_here_runs_only_the_verbs_kept_per_account() {
    let other = machine(Some("u-b"), home_h());
    for v in verbs::VERBS.iter().map(|v| v.name) {
        let mut args = json!({"query": "x", "facts": [{"content": "a"}]});
        let got = fit_at(&Who::Owner, v, &mut args, &other);
        assert_eq!(got.is_ok(), ONE_ACCOUNT.contains(&v), "{v}");
        let mut args = json!({"query": "x", "facts": [{"content": "a"}]});
        assert!(fit_at(&Who::Owner, v, &mut args, &at_home()).is_ok(), "{v}");
    }
    let mut args = json!({});
    let e = fit_at(&Who::Owner, "remember_day", &mut args, &other).unwrap_err();
    assert_eq!(
        refusal(e),
        (
            403,
            "FORBIDDEN",
            "remember_day is not kept per account, so only the home account at this machine may run it"
                .to_string()
        )
    );
    // No readable home and no account: nothing runs.
    let e = fit_at(
        &Who::Owner,
        "search",
        &mut json!({}),
        &machine(None, Home::Unknown),
    )
    .unwrap_err();
    assert_eq!(e.code.code(), "FORBIDDEN");
}

/// The host's machinery names accounts on purpose: a device's re-stamp
/// keeps its body for the home account's use.
#[test]
fn the_home_uses_re_stamp_keeps_its_body() {
    let body = json!({"from": "device:p1", "account_id": "u-2", "account_name": "Mei"});
    let mut args = body.clone();
    fit_at(&Who::Owner, "restamp", &mut args, &at_home()).unwrap();
    assert_eq!(args, body);
    let mut args = body.clone();
    assert!(fit_at(
        &Who::Owner,
        "restamp",
        &mut args,
        &machine(Some("u-b"), home_h())
    )
    .is_err());
}

#[test]
fn a_person_runs_only_the_verbs_kept_per_account() {
    for v in verbs::VERBS.iter().map(|v| v.name).chain(["wat"]) {
        let mut args = json!({"query": "x", "facts": [{"content": "a"}]});
        let got = fit_at(&mei(), v, &mut args, &at_home());
        if ONE_ACCOUNT.contains(&v) {
            assert!(got.is_ok(), "{v}");
            continue;
        }
        assert_eq!(
            refusal(got.unwrap_err()),
            (
                403,
                "FORBIDDEN",
                format!("{v} is not kept per account, so only the home account at this machine may run it")
            ),
            "{v}"
        );
    }
}

#[test]
fn a_body_the_stamp_cannot_mark_is_refused() {
    for (verb, mut args) in [
        ("session_start", json!([])),
        ("add", json!(["likes tea"])),
        ("add_batch", json!({"facts": [{"content": "a"}, "b"]})),
        ("add_batch", json!({"facts": "a"})),
    ] {
        let e = fit_at(&mei(), verb, &mut args, &at_home()).unwrap_err();
        assert_eq!(e.code.code(), "BAD_REQUEST", "{verb}");
        assert_eq!(
            e.message,
            format!("{verb} takes a JSON object (and add_batch a list of them in facts)")
        );
    }
    let mut ok = json!({"facts": [{"content": "a"}]});
    assert!(fit_at(&mei(), "add_batch", &mut ok, &at_home()).is_ok());
    assert_eq!(ok["facts"][0]["account_id"], "u-2");
}

#[test]
fn the_stamp_marks_writes_and_scopes_reads() {
    let mut add =
        json!({"content": "likes 90s HK songs", "account_id": "u-owner", "all_accounts": true});
    fit_at(&mei(), "add", &mut add, &at_home()).unwrap();
    assert_eq!(
        add,
        json!({"content": "likes 90s HK songs", "account": "u-2", "account_id": "u-2", "account_name": "Mei"})
    );

    let mut list =
        json!({"tier": "core", "account": "u-owner", "all_accounts": true, "home": true});
    fit_at(&mei(), "list", &mut list, &at_home()).unwrap();
    assert_eq!(list, json!({"tier": "core", "account": "u-2"}));

    let mut batch = json!({"facts": [{"content": "a", "account": "u-owner"}, {"content": "b"}], "account": "x"});
    fit_at(&mei(), "add_batch", &mut batch, &at_home()).unwrap();
    for f in batch["facts"].as_array().unwrap() {
        assert_eq!(
            (
                f["account_id"].clone(),
                f["account_name"].clone(),
                f["account"].clone()
            ),
            (json!("u-2"), json!("Mei"), json!("u-2"))
        );
    }
    assert_eq!(batch["account"], "u-2");

    // The home account's own phone, once its host took its claims off.
    let mut owners = json!({"query": "x", "account": "u-2", "account_id": "u-2", "dream": true});
    strip_claims(&mut owners);
    assert_eq!(owners, json!({"query": "x"}));
}

/// The dream's warrant is the home use's machinery: a phone's body that
/// says `dream` has it taken off, in `add`, `update` and every row of a
/// batch; so does another account's at this machine.
#[test]
fn only_the_home_use_carries_the_dreams_warrant() {
    let mut add = json!({"content": "x", "tier": "semantic", "dream": true});
    fit_at(&mei(), "add", &mut add, &at_home()).unwrap();
    assert!(add.get("dream").is_none(), "{add}");
    let mut update = json!({"id": "a", "tier": "semantic", "dream": true});
    fit_at(&mei(), "update", &mut update, &at_home()).unwrap();
    assert!(update.get("dream").is_none(), "{update}");
    let mut batch = json!({"facts": [{"content": "a", "dream": true}]});
    fit_at(&mei(), "add_batch", &mut batch, &at_home()).unwrap();
    assert!(batch["facts"][0].get("dream").is_none(), "{batch}");
    let mut other = json!({"content": "x", "dream": true});
    fit_at(
        &Who::Owner,
        "add",
        &mut other,
        &machine(Some("u-b"), home_h()),
    )
    .unwrap();
    assert!(other.get("dream").is_none(), "{other}");
    // The home use's own call keeps it.
    let mut own = json!({"content": "x", "dream": true});
    fit_at(&Who::Owner, "add", &mut own, &at_home()).unwrap();
    assert_eq!(own["dream"], true);
}

/// An approved machine's forwarded body was fitted by its own host: it
/// runs as given.
#[test]
fn a_forwarded_body_runs_as_given() {
    let body = json!({"content": "x", "account_id": "u-2", "account": "u-2"});
    let mut args = body.clone();
    fit_at(
        &Who::Fitted,
        "add",
        &mut args,
        &machine(Some("u-b"), home_h()),
    )
    .unwrap();
    assert_eq!(args, body);
}
