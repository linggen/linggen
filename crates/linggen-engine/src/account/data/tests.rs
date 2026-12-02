use super::*;

fn account(id: &str) -> DataAccount {
    DataAccount::Account(id.to_string())
}

// ---- folder ---------------------------------------------------------------

/// A plain id is its own folder; any other id is `a-` and 16 hex digits of
/// its SHA-256; a signed-out Mac is `local`, and no account takes that name.
#[test]
fn an_account_folder_is_its_id_or_its_hash() {
    assert_eq!(account("usr_Abc-123").folder(), "usr_Abc-123");
    assert_eq!(DataAccount::Local.folder(), "local");
    let long = "x".repeat(65);
    for odd in [
        "a/b",
        "..",
        "",
        "名字",
        "a b",
        long.as_str(),
        "local",
        "LOCAL",
    ] {
        let folder = account(odd).folder();
        assert!(
            folder.starts_with("a-") && folder.len() == 18,
            "{odd:?} → {folder}"
        );
        assert!(folder[2..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }
    // SHA-256("a/b") = c14cddc0…
    assert_eq!(account("a/b").folder(), "a-c14cddc033f64b9d");
    assert_ne!(account("a/b").folder(), account("a/c").folder());
    assert_eq!(account(&"y".repeat(64)).folder(), "y".repeat(64));
}

// ---- the home latch ---------------------------------------------------------

/// No latch and signed in: that account is adopted and latched, once.
#[test]
fn a_mac_signed_in_with_no_home_adopts_its_account() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(home_in(dir.path(), &account("u-a")), Some(account("u-a")));
    let kept = std::fs::read_to_string(dir.path().join(HOME_FILE)).unwrap();
    let kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    assert_eq!(kept, serde_json::json!({"account": "u-a"}));
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "nothing but the latch is left");
}

/// A second account signed in later never adopts; nor does signing out.
#[test]
fn a_second_account_never_adopts() {
    let dir = tempfile::tempdir().unwrap();
    home_in(dir.path(), &account("u-a"));
    assert_eq!(home_in(dir.path(), &account("u-b")), Some(account("u-a")));
    assert_eq!(
        home_in(dir.path(), &DataAccount::Local),
        Some(account("u-a"))
    );
    assert_eq!(
        adopt_in(dir.path(), "u-b"),
        Some(account("u-a")),
        "the first writer wins"
    );
}

/// Signed out with no latch: the Mac itself is home, and nothing is written.
#[test]
fn a_signed_out_mac_with_no_home_is_home_itself() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        home_in(dir.path(), &DataAccount::Local),
        Some(DataAccount::Local)
    );
    assert!(!dir.path().join(HOME_FILE).exists());
}

/// A latch that does not read makes no account home, and is never written
/// over by an adoption.
#[test]
fn a_latch_that_does_not_read_makes_no_one_home() {
    let dir = tempfile::tempdir().unwrap();
    for bad in ["{ not json", "{\"account\": \"\"}", "{}"] {
        std::fs::write(dir.path().join(HOME_FILE), bad).unwrap();
        assert_eq!(home_in(dir.path(), &account("u-b")), None, "{bad}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(HOME_FILE)).unwrap(),
            bad
        );
    }
}

// ---- the root ------------------------------------------------------------------

/// The four cases of the design's table: the home account keeps every app's
/// existing places; another account has its own root for a declared app
/// and none for the rest; a signed-out Mac with no home is home; and once
/// a home is set, a signed-out Mac is another account like any other.
#[test]
fn an_app_root_follows_the_account() {
    let accounts = Path::new("/h/.linggen/accounts");
    let a = account("u-a");
    let b = account("u-b");
    // The home account (A, signed in): every app where it is.
    for declared in [true, false] {
        assert_eq!(
            root_in(accounts, "dj", &a, Some(&a), declared),
            Some(AppRoot::Existing)
        );
    }
    // Another account: its own root for a declared app, none otherwise.
    assert_eq!(
        root_in(accounts, "dj", &b, Some(&a), true),
        Some(AppRoot::Own(PathBuf::from(
            "/h/.linggen/accounts/u-b/apps/dj"
        )))
    );
    assert_eq!(root_in(accounts, "pulse", &b, Some(&a), false), None);
    // Signed out, no home kept: the Mac is home.
    let local = DataAccount::Local;
    assert_eq!(
        root_in(accounts, "pulse", &local, Some(&local), false),
        Some(AppRoot::Existing)
    );
    // A home is set and the Mac signs out: Local is another account.
    assert_eq!(
        root_in(accounts, "dj", &local, Some(&a), true),
        Some(AppRoot::Own(PathBuf::from(
            "/h/.linggen/accounts/local/apps/dj"
        )))
    );
    assert_eq!(root_in(accounts, "pulse", &local, Some(&a), false), None);
    // A latch that does not read: no one is home, a declared app still has roots.
    assert_eq!(root_in(accounts, "pulse", &a, None, false), None);
    assert!(root_in(accounts, "dj", &a, None, true).is_some());
    // An app name that is not one folder has no own root.
    assert_eq!(root_in(accounts, "../x", &b, Some(&a), true), None);
}

/// Every one of the engine's own stores is the home account's alone: the
/// home account reaches it where it is (a signed-out Mac too, while it is
/// home); another account — a signed-out Mac once a home is set included —
/// reaches none, nor does anyone while no account is home.
#[test]
fn an_engine_store_is_the_home_accounts() {
    let a = account("u-a");
    let b = account("u-b");
    let local = DataAccount::Local;
    for kind in [
        Store::Activity,
        Store::Quests,
        Store::Media,
        Store::SkillSync,
        Store::Facts,
        Store::Topics,
        Store::Push,
    ] {
        assert_eq!(store_with_home(kind, &a, Some(&a)), Some(StoreRoot::Existing), "{kind:?}");
        assert_eq!(store_with_home(kind, &local, Some(&local)), Some(StoreRoot::Existing), "{kind:?}");
        assert_eq!(store_with_home(kind, &b, Some(&a)), None, "{kind:?}");
        assert_eq!(store_with_home(kind, &local, Some(&a)), None, "{kind:?}");
        assert_eq!(store_with_home(kind, &a, Some(&local)), None, "{kind:?}");
        assert_eq!(store_with_home(kind, &a, None), None, "{kind:?}");
    }
}

/// The data and sync folders of a root: the existing ones at home; under the
/// account's own root for another; no sync for an app that declares none.
#[test]
fn a_root_names_its_data_and_sync() {
    let skill = Path::new("/h/.linggen/skills/dj");
    let music = Path::new("/h/Music/DJ");
    let own = AppRoot::Own(PathBuf::from("/h/.linggen/accounts/u-b/apps/dj"));
    assert_eq!(AppRoot::Existing.data_dir(skill), skill.join("data"));
    assert_eq!(
        AppRoot::Existing.sync_dir(Some(music)),
        Some(music.to_path_buf())
    );
    assert_eq!(
        own.data_dir(skill),
        PathBuf::from("/h/.linggen/accounts/u-b/apps/dj/data")
    );
    assert_eq!(
        own.sync_dir(Some(music)),
        Some(PathBuf::from("/h/.linggen/accounts/u-b/apps/dj/sync"))
    );
    assert_eq!(own.sync_dir(None), None);
}

// ---- the lock: app data is reached only through the resolver -----------------

/// The forms that compute where an app's data, or an account's store, lives.
const MARKERS: &[&str] = &[
    "skill_dir.join(",
    "skill_dir.clone()?",
    "join(\"data\")",
    "join(\"data/",
    "quests_dir()",
    "topics_dir()",
    "join(\"facts\")",
    "join(\"activity\")",
    "join(\"push\")",
    "join(\"sync\")",
    "\"iPhone Backup\"",
    ".is_set(",
];

/// The places that reach app data, or a store kept per account, without the
/// resolver today: by file, how many marker forms, and what they are. The
/// list only shrinks (`doc/product-spec.md` design principle 9); a new site
/// fails here until it goes through [`app_root`] or is looked at and listed.
const ALLOWED: &[(&str, usize, &str)] = &[
    // An app's data in its own folder.
    ("src/server/app_pages.rs", 1, "shared files in the skill folder"),
    ("crates/linggen-engine/src/pictures/mod.rs", 1, "a reference picture inside the app's folder"),
    ("crates/linggen-engine/src/engine/agent/met.rs", 1, "an agent met on this Mac: the app's flag in its own folder"),
    (
        "crates/linggen-engine/src/extensions/skills/mod.rs",
        6,
        "SKILL.md, the install script, a reload, the world-line mirror, a renamed app's data/ moved (2)",
    ),
    ("crates/linggen-engine/src/account/cloud_save.rs", 1, "the app's shipped folder, for its rule"),
    ("src/server/api/media.rs", 2, "photos: their records and the backup folder"),
    // Stores kept under Linggen's home, one for the Mac today.
    ("crates/linggen-engine/src/paths.rs", 2, "the quests and topics folders"),
    ("src/server/api/quests.rs", 1, "an app's quests"),
    ("src/server/milestones.rs", 4, "the setup quests"),
    ("src/server/quests_watch.rs", 1, "quests written"),
    ("src/server/api/topic.rs", 1, "a retained topic"),
    ("crates/linggen-engine/src/perception/state.rs", 1, "a topic read for the world"),
    ("crates/linggen-engine/src/perception/activity.rs", 1, "the activity log"),
    ("src/server/facts.rs", 1, "a phone's facts ledger"),
    ("src/server/push/store.rs", 1, "push state"),
    ("src/server/api/skill_sync/ledger.rs", 1, "the sync ledger"),
    // An app's shipped files, not its data.
    ("crates/linggen-engine/src/extensions/skills/assets_link.rs", 1, "the asset manifest's folder"),
    ("crates/linggen-engine/src/assets/manifest.rs", 1, "the asset manifest"),
    ("crates/linggen-engine/src/extensions/marketplace.rs", 1, "an update's walk of the folder"),
    ("crates/linggen-engine/src/engine/tools/delegation.rs", 1, "an app's entry script"),
    ("src/server/chat/skill_dispatch.rs", 1, "an app's entry script"),
];

/// The source-scan reader the server's locks use, shared as one file.
#[allow(dead_code)]
#[path = "../../../../../src/server/lock_scan.rs"]
mod lock_scan;

#[test]
fn app_data_is_reached_only_through_the_resolver() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = engine.parent().and_then(Path::parent).unwrap();
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        lock_scan::rust_files(&root.join(dir), &mut files);
    }
    let mut wrong = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // The resolver itself, and files that are test modules whole.
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if rel.starts_with("crates/linggen-engine/src/account/data") || name.ends_with("tests.rs") {
            continue;
        }
        let code = lock_scan::without_tests(&std::fs::read_to_string(&file).unwrap());
        let found: usize = MARKERS.iter().map(|m| code.matches(m).count()).sum();
        let want = ALLOWED
            .iter()
            .find(|(f, _, _)| *f == rel)
            .map_or(0, |e| e.1);
        if found != want {
            wrong.push(format!("{rel}: {found} (listed {want})"));
        }
    }
    assert!(
        wrong.is_empty(),
        "reach app data through account::data::app_root, or look at it and list it:\n{}",
        wrong.join("\n")
    );
}

// ---- the lock: an account's folders are named here alone ----------------------

/// The forms that build a path under `accounts/`, or name one of the values
/// a command of an app is told: none of them is written outside this
/// module — a command learns its account's folders only from
/// [`AppReach::apply_command_env`].
const LAYOUT_MARKERS: &[&str] = &[
    "join(\"accounts\")",
    "join(\"accounts/",
    "join(\"apps\")",
    "accounts/{",
    "LINGGEN_APP_DATA",
    "LINGGEN_QUESTS_DIR",
    "LINGGEN_SYNC_DIR",
];

/// The places that start a command for an app and tell it its account's
/// folders ([`AppReach::apply_command_env`]), once each: the command of an
/// app's tool (every runner, page door, stamp, notice, on-list and run-if
/// ends there), a `bash` app's entry the model starts (`RunApp`), the one a
/// person starts (`/name --web`), and a page's shell command (`/api/bash`).
const COMMAND_ENV_SITES: &[(&str, &str)] = &[
    ("crates/linggen-engine/src/engine/skill_tool.rs", "an app's tool command"),
    ("crates/linggen-engine/src/engine/tools/foreground_shell.rs", "RunApp's bash entry"),
    ("src/server/chat/skill_dispatch.rs", "/name --web's bash entry"),
    ("src/server/api/workspace.rs", "a page's shell command"),
];

#[test]
fn an_accounts_folders_are_named_only_here() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = engine.parent().and_then(Path::parent).unwrap();
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        lock_scan::rust_files(&root.join(dir), &mut files);
    }
    let mut wrong = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if rel.starts_with("crates/linggen-engine/src/account/data") || name.ends_with("tests.rs") {
            continue;
        }
        let code = lock_scan::without_tests(&std::fs::read_to_string(&file).unwrap());
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for marker in LAYOUT_MARKERS {
            if compact.contains(marker) {
                wrong.push(format!("{rel}: writes {marker}"));
            }
        }
        let applied = code.matches("apply_command_env(").count();
        let listed = usize::from(COMMAND_ENV_SITES.iter().any(|(f, _)| *f == rel));
        if applied != listed {
            wrong.push(format!("{rel}: tells an app's command its folders {applied} times (listed {listed})"));
        }
    }
    assert!(
        wrong.is_empty(),
        "an account's folders are named in account::data alone, and told a command only by AppReach::apply_command_env at a listed site:\n{}",
        wrong.join("\n")
    );
}

// ---- the lock: the engine's own stores are asked whose they are ------------

/// Every place that asks whose one of the engine's own stores is
/// ([`store`], through `server::person::Person::store`): by file, how many
/// times it names a [`Store`], and what it asks for. A route asks at the
/// seam, through its row in `routes::classes::STORE_ROUTES` (locked there by
/// `every_route_into_a_store_is_listed`); every other door — a frame, the
/// media channel, a page, the push tick, a list of devices — asks here.
/// A door removed or a new one added fails until this list says so.
const STORE_ASKERS: &[(&str, usize, &str)] = &[
    ("src/server/routes/classes.rs", 13, "each route into a store, asked at the seam"),
    ("src/server/rtc/peer/control.rs", 2, "a phone's fact; a phone's topic"),
    ("src/server/api/topic.rs", 2, "a topic given to its receiver; a topic published over HTTP"),
    ("src/server/rtc/peer/mod.rs", 1, "an upload on the media channel"),
    ("src/server/push/tick.rs", 1, "the phones a line rings"),
    ("src/server/api/skill_sync/mod.rs", 1, "the devices a sync ledger lists"),
    ("src/server/milestones.rs", 1, "a moment the setup quests see"),
    ("src/server/app_pages.rs", 1, "an app page the setup quests see"),
];

/// The forms that decide by who the builder is, not by account: none of the
/// doors above may decide with them.
const BUILDER_RULES: &[&str] = &["shares_builders(", "is_builder("];

#[test]
fn every_engine_store_door_asks_whose_it_is() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = engine.parent().and_then(Path::parent).unwrap();
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        lock_scan::rust_files(&root.join(dir), &mut files);
    }
    let asks: Vec<String> = [
        "Activity", "Quests", "Media", "SkillSync", "Facts", "Topics", "Push",
    ]
    .iter()
    .map(|v| format!("Store::{v}"))
    .collect();
    let mut wrong = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if rel.starts_with("crates/linggen-engine/src/account/data") || name.ends_with("tests.rs") {
            continue;
        }
        let code = lock_scan::without_tests(&std::fs::read_to_string(&file).unwrap());
        let found: usize = asks.iter().map(|a| code.matches(a.as_str()).count()).sum();
        let listed = STORE_ASKERS.iter().find(|(f, _, _)| *f == rel);
        if found != listed.map_or(0, |e| e.1) {
            wrong.push(format!("{rel}: asks {found} times (listed {})", listed.map_or(0, |e| e.1)));
        }
        if listed.is_some() && BUILDER_RULES.iter().any(|r| code.contains(r)) {
            wrong.push(format!("{rel}: a store's door decides by the builder, not the account"));
        }
    }
    assert!(
        wrong.is_empty(),
        "a door into the engine's own stores asks Person::store (account::data::store), and is listed:\n{}",
        wrong.join("\n")
    );
}

// ---- the lock: a cloud save is had only through its target ----------------------

/// The forms that read or write a save's ledger or facts, call linggen.dev
/// for a save, or make a save by hand: none of them is written outside the
/// save module (`account/cloud_save`), whose one way in is
/// `cloud_save::target(skill, reach)` — the place that decides whose save it
/// is, where its account keeps it and as whom it is synced.
const SAVE_MARKERS: &[&str] = &[
    "cloud-{",
    ".state.json",
    "save_get(",
    "save_put(",
    "state::read(",
    "state::write(",
    "SaveTarget{",
    "SavePlace{",
    "save_books_dir(",
];

#[test]
fn a_cloud_save_is_had_only_through_its_target() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = engine.parent().and_then(Path::parent).unwrap();
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        lock_scan::rust_files(&root.join(dir), &mut files);
    }
    let module = "crates/linggen-engine/src/account/cloud_save";
    let mut wrong = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if name.ends_with("tests.rs") {
            continue;
        }
        let code = lock_scan::without_tests(&std::fs::read_to_string(&file).unwrap());
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if rel.starts_with(module) {
            // Inside: a save is made in one place, from a reach.
            let made = compact.matches("SaveTarget{").count()
                - compact.matches("structSaveTarget{").count()
                - compact.matches("implSaveTarget{").count();
            let want = usize::from(rel == format!("{module}.rs"));
            if made != want {
                wrong.push(format!("{rel}: makes a SaveTarget {made} times (want {want})"));
            }
            continue;
        }
        // The site's save calls and the books' folder, named where they are
        // defined.
        for marker in SAVE_MARKERS {
            let at = compact.matches(marker).count();
            let allowed = match (*marker, rel.as_str()) {
                ("save_get(" | "save_put(", "crates/linggen-engine/src/account/cloud.rs") => 1,
                ("save_books_dir(", "crates/linggen-engine/src/account/data.rs") => 1,
                _ => 0,
            };
            if at != allowed {
                wrong.push(format!("{rel}: writes {marker} {at} times"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a cloud save's ledger, facts and site calls are reached only through cloud_save::target:\n{}",
        wrong.join("\n")
    );
}

// ---- a use inside the engine ---------------------------------------------------

/// A reach keeps the account's root; an account with no root reaches nothing.
#[test]
fn a_reach_carries_the_accounts_root() {
    let own = AppRoot::Own(PathBuf::from("/h/.linggen/accounts/u-b/apps/dj"));
    let b = account("u-b");
    for root in [AppRoot::Existing, own] {
        let reach = reach_of("dj", &b, Some(root.clone())).unwrap();
        assert_eq!(reach.app(), "dj");
        assert_eq!(reach.account(), &b);
        assert_eq!(reach.root(), &root);
    }
    assert_eq!(reach_of("dj", &b, None), None);
}

/// What `command` is told of the three values: set, removed (`None`), or
/// absent from the map when nothing was said.
fn told(command: &Command) -> std::collections::BTreeMap<&'static str, Option<PathBuf>> {
    let mut out = std::collections::BTreeMap::new();
    for name in [APP_DATA_ENV, QUESTS_DIR_ENV, SYNC_DIR_ENV] {
        if let Some((_, value)) = command.get_envs().find(|(k, _)| *k == name) {
            out.insert(name, value.map(PathBuf::from));
        }
    }
    out
}

/// The home account's command is told the app's existing places — its own
/// `data/`, the existing quests folder, its declared sync folder — and
/// nothing is made there.
#[test]
fn a_home_command_is_told_the_existing_places() {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("skills/dj");
    let music = dir.path().join("Music/DJ");
    let reach = reach_of("dj", &account("u-a"), Some(AppRoot::Existing)).unwrap();
    let mut command = Command::new("true");
    reach
        .apply_command_env(&mut command, Some(&skill_dir), Some(music.to_str().unwrap()))
        .unwrap();
    let seen = told(&command);
    assert_eq!(seen[APP_DATA_ENV], Some(skill_dir.join("data")));
    assert_eq!(seen[QUESTS_DIR_ENV], Some(crate::paths::quests_dir()));
    assert_eq!(seen[SYNC_DIR_ENV], Some(music.clone()));
    assert!(!skill_dir.exists() && !music.exists(), "nothing is made for the home account");

    // An app that declares no sync is told none, never one inherited.
    let mut command = Command::new("true");
    command.env(SYNC_DIR_ENV, "/elsewhere");
    reach.apply_command_env(&mut command, Some(&skill_dir), None).unwrap();
    assert_eq!(told(&command)[SYNC_DIR_ENV], None);
}

/// Another account's command is told its own root's folders, made empty on
/// first use: `data/`, the account's quests, and `sync/` only for an app
/// that declares sync. The app's folder plays no part.
#[test]
fn an_own_command_is_told_its_own_roots_folders() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts");
    let b = account("u-b");
    let Some(AppRoot::Own(root)) = root_in(&accounts, "dj", &b, Some(&account("u-a")), true) else {
        panic!("an own root");
    };
    let reach = reach_of("dj", &b, Some(AppRoot::Own(root.clone()))).unwrap();
    let skill_dir = dir.path().join("skills/dj");

    let mut command = Command::new("true");
    command.env(SYNC_DIR_ENV, "/elsewhere");
    reach.apply_command_env(&mut command, Some(&skill_dir), None).unwrap();
    let told_now = told(&command);
    assert_eq!(told_now[APP_DATA_ENV], Some(accounts.join("u-b/apps/dj/data")));
    assert_eq!(told_now[QUESTS_DIR_ENV], Some(accounts.join("u-b/quests")));
    assert_eq!(told_now[SYNC_DIR_ENV], None, "no sync declared: none told");
    assert!(accounts.join("u-b/apps/dj/data").is_dir() && accounts.join("u-b/quests").is_dir());
    assert!(!root.join("sync").exists(), "no sync folder for an app that declares none");
    assert_eq!(std::fs::read_dir(root.join("data")).unwrap().count(), 0, "made empty");
    assert!(!skill_dir.exists());

    let mut command = Command::new("true");
    reach.apply_command_env(&mut command, None, Some("~/Music/DJ")).unwrap();
    assert_eq!(told(&command)[SYNC_DIR_ENV], Some(root.join("sync")));
    assert!(root.join("sync").is_dir());
}

/// The values reach the command as it runs.
#[test]
fn a_command_runs_with_the_values_told() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("accounts/u-b/apps/dj");
    let reach = reach_of("dj", &account("u-b"), Some(AppRoot::Own(root.clone()))).unwrap();
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!("printf %s \"${APP_DATA_ENV}\""));
    reach.apply_command_env(&mut command, None, None).unwrap();
    let out = command.output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), root.join("data").to_string_lossy());
}

/// Every place that asks whether a use reaches an app's data
/// ([`reach_app`]; through `session_policy::reach_app_under`,
/// `Tools::reach_app`, `Person::reach_app` and `person::app_reach`): by file,
/// how many times, and what it is. A command of an app runs only with the
/// reach one of them minted (`SkillToolDef::execute_bound`), and a cloud save
/// is had only so (`cloud_save::target`), so a new way to run, read or sync
/// an app's data either asks here — and this list says so — or does not
/// compile. A door added or removed fails until the list says so.
const APP_ASKERS: &[(&str, usize, &str)] = &[
    // The one question, as each kind of asker reaches it.
    ("crates/linggen-engine/src/engine/session_policy.rs", 2, "a run under a policy: the account it carries, else this Mac's"),
    ("crates/linggen-engine/src/engine/tools/mod.rs", 2, "a turn's tools ask it of their run's policy"),
    ("src/server/person/who.rs", 2, "a person: their account"),
    ("src/server/person.rs", 2, "a door's answer: 403 not_your_app"),
    // A turn's ways into an app.
    ("crates/linggen-engine/src/engine/tool_registry.rs", 1, "a tool the turn holds, at each call"),
    ("crates/linggen-engine/src/engine/tools/delegation.rs", 1, "the Skill tool and RunApp, as they run"),
    ("crates/linggen-engine/src/engine/tool_exec.rs", 1, "the Skill tool and RunApp, before anyone is asked"),
    ("crates/linggen-engine/src/engine/tools/builtin/app_tool.rs", 3, "AppTool: what it offers, its run, and whether its agent is kept away"),
    ("crates/linggen-engine/src/engine/skill_activation.rs", 2, "a skill taken up; a mission's skill tools lent"),
    ("crates/linggen-engine/src/engine/turn_place/bind.rs", 1, "a turn standing in an app's place"),
    ("src/server/chat/skill_dispatch.rs", 1, "a person's /name, --web and trigger"),
    ("src/server/chat/handler.rs", 1, "a chat turn at an app's place"),
    // Missions: this Mac's own use.
    ("crates/linggen-engine/src/extensions/missions/scheduler.rs", 1, "an app's mission, before anything of it runs"),
    ("crates/linggen-engine/src/extensions/missions/run_if.rs", 1, "a mission's run-if"),
    // The cloud save.
    ("crates/linggen-engine/src/engine/cloud_meter.rs", 1, "the push after a model call"),
    ("src/server/chat/cloud_gate.rs", 1, "the sync at a turn's edges"),
    ("src/server/api/skill_cloud.rs", 1, "the save's facts and its sync: the asker's own"),
    ("src/server/api/skill_save.rs", 1, "a device's copy of the save"),
    // An app's state read for an agent: its gate, its world line.
    ("src/server/chat/presence.rs", 2, "a place's gate, as the session's person; an app's moment, as this Mac"),
    ("crates/linggen-engine/src/perception/apps/mod.rs", 1, "a world line, as the reader's account"),
    // Other doors that run or read an app's data.
    ("src/server/api/skill_tools.rs", 1, "the page's door"),
    ("src/server/api/workspace.rs", 1, "a page's shell command"),
    ("src/server/app_pages.rs", 2, "a page's data files; the home account's data named by a link"),
    ("src/server/mcp/app.rs", 1, "the MCP door's app tool"),
    ("src/server/facts.rs", 1, "a quest stamp a phone's fact makes"),
    ("src/server/push/raise.rs", 1, "a notice's facts after a mission"),
    ("src/server/api/skill_sync/mod.rs", 1, "sync.on-list"),
];

/// The forms that ask whether a use reaches an app's data.
const REACH_ASKS: &[&str] = &["reach_app(", "reach_app_under(", "app_reach("];

#[test]
fn every_use_of_an_apps_data_asks_whose_it_is() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = engine.parent().and_then(Path::parent).unwrap();
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        lock_scan::rust_files(&root.join(dir), &mut files);
    }
    let mut wrong = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if rel.starts_with("crates/linggen-engine/src/account/data") || name.ends_with("tests.rs") {
            continue;
        }
        let code = lock_scan::without_tests(&std::fs::read_to_string(&file).unwrap());
        if code.contains("AppReach::for_test") {
            wrong.push(format!("{rel}: mints a reach without asking (AppReach::for_test*)"));
        }
        let found: usize = REACH_ASKS.iter().map(|a| code.matches(a).count()).sum();
        let listed = APP_ASKERS.iter().find(|(f, _, _)| *f == rel).map_or(0, |e| e.1);
        if found != listed {
            wrong.push(format!("{rel}: asks {found} times (listed {listed})"));
        }
    }
    assert!(
        wrong.is_empty(),
        "a use of an app's data asks account::data::reach_app (through its askers), and is listed:\n{}",
        wrong.join("\n")
    );
}

// ---- memory -----------------------------------------------------------------

fn signed(id: &str, name: Option<&str>) -> Option<(String, Option<String>)> {
    Some((id.to_string(), name.map(str::to_string)))
}

/// Memory is told the account signed in (with its name) and the home
/// account as the latch reads it: none latched yet is a home with no
/// account; a latch that does not read is no home at all.
#[test]
fn memory_is_told_who_is_signed_in_and_who_is_home() {
    let m = machine_of(signed("u-1", Some("Alex")), Some(account("u-1")));
    assert_eq!(
        m.signed_in,
        Some(ling_mem::Person {
            id: "u-1".into(),
            name: Some("Alex".into())
        })
    );
    assert_eq!(m.home, ling_mem::Home::Account("u-1".into()));
    assert_eq!(
        machine_of(None, Some(DataAccount::Local)).home,
        ling_mem::Home::NotYet
    );
    assert_eq!(machine_of(None, None).home, ling_mem::Home::Unknown);
}

/// The status line says whose rows are being written: the account's name
/// (its id without one), whether it is this Mac's home account, or that no
/// account is signed in and rows are the home account's.
#[test]
fn the_status_names_the_account_rows_are_written_to() {
    let home = Some(account("u-1"));
    assert_eq!(
        memory_account_line(&machine_of(signed("u-1", Some("Alex")), home.clone())),
        "Alex"
    );
    assert_eq!(
        memory_account_line(&machine_of(signed("u-1", None), home.clone())),
        "u-1"
    );
    assert_eq!(
        memory_account_line(&machine_of(signed("u-2", Some("Mei")), home.clone())),
        "Mei (not this Mac's home account: its own rows only)"
    );
    assert_eq!(
        memory_account_line(&machine_of(None, home)),
        "no account signed in; rows are this Mac's home account's"
    );
    assert_eq!(
        memory_account_line(&machine_of(None, None)),
        "no account signed in; this Mac's home account cannot be read"
    );
}
