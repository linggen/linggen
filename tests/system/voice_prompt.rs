//! What a live voice would be given (doc/session.md § Typed or spoken), read
//! through the prompt export with `driver=live_voice`: the short cards under
//! the names a voice calls — her text side and one memory search, and the
//! place's instant tools (design-one-agent-many-models § 5.1) — one
//! instruction with nothing beside it, and a size that a voice model still
//! follows. No talk is opened here.

use crate::app_index::{action, install_app_with};
use crate::support::{skipped, Setup, World};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The two, as a voice calls them.
const CARDS: [&str; 3] = ["hang_up", "memory_search", "text_side"];

/// The most the engine's part may come to (instruction and cards, at a place
/// with no long text), in tokens as [`tokens`] counts them. A voice was
/// measured right at about five thousand in all; the rest is the app's text.
/// Raised from 3300 on 2026-12-22: each line added that day was measured to
/// change what she does (she knows Linggen, one of her, a yes is the card's);
/// and to 4000 for `agents/shared/care.md`, which every road carries whole;
/// and to 4200 on 2026-12-24 for `hang_up` and "opened only after a tool said so".
const MOST_TOKENS: usize = 4200;

/// Tokens by kind of character, never by one average: Chinese and other full
/// width characters, and everything else. The two ratios are Qwen's own
/// tokenizer's over these texts and over Chinese prose, on the safe side.
fn tokens(text: &str) -> (usize, usize, usize) {
    let wide = text.chars().filter(|c| ('\u{2e80}'..='\u{ffef}').contains(c)).count();
    let latin = text.chars().count() - wide;
    (wide, latin, (wide as f64 * 0.85 + latin as f64 / 3.6).ceil() as usize)
}

fn names(export: &Value) -> Vec<String> {
    let mut names: Vec<String> = export["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

/// The export once the memory server's tools have arrived.
pub(crate) async fn voice_at(w: &World, sid: &str, app: Option<&str>) -> Value {
    let start = Instant::now();
    loop {
        let got = w.api.export_for_a_voice(sid, "ling", &w.work(), app).await;
        if names(&got).iter().any(|n| n == "memory_search") {
            return got;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no memory cards: {:?}", names(&got));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn within_the_size(what: &str, export: &Value) -> usize {
    let said = export["system_prompt"].as_str().unwrap();
    let cards = export["tools"].to_string();
    let (wide, latin, instruction) = tokens(said);
    let (_, card_chars, card_tokens) = tokens(&cards);
    eprintln!("{what}: instruction {wide} wide + {latin} other chars = {instruction} tokens; tools {card_chars} chars = {card_tokens} tokens");
    assert!(instruction + card_tokens <= MOST_TOKENS, "{what}: {} tokens\n{said}", instruction + card_tokens);
    instruction + card_tokens
}

/// At home: the three cards and nothing else, all in one instruction, and the
/// typed turn's export of the same session as it was.
#[tokio::test]
async fn a_voice_is_given_the_cards_and_one_instruction() {
    let w = World::start(Setup::default()).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let typed = w.api.export(&sid, "ling", &w.work()).await;
    let voice = voice_at(&w, &sid, None).await;
    assert_eq!(names(&voice), CARDS);
    assert_eq!(voice["beside_turn"], json!([]));
    assert_eq!(voice["driver"], "live_voice");
    let search = voice["tools"].as_array().unwrap().iter().find(|t| t["name"] == "memory_search").unwrap();
    assert_eq!(search["parameters"]["required"], json!(["query"]), "the plain form: {search}");
    assert!(voice.get("model_id").is_none(), "the session's text model is not the voice's");
    let said = voice["system_prompt"].as_str().unwrap();
    // Never "I played it" with no tool's answer saying so (build 77, 2026-12-21: she said she played a recording nobody called).
    for part in ["## Who you are", "## Where you are", "## Linggen", "## How you speak here", "Your text side is you too", "saying it does not do it"] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    assert!(!said.contains("## Your other tools") && !said.contains("find_tools"), "{said}");
    within_the_size("home", &voice);

    assert!(!names(&typed).contains(&"text_side".to_string()), "a typed turn is no voice's text side's door");
    let typed = typed["system_prompt"].as_str().unwrap();
    assert!(typed.contains("### Planning") && !typed.contains("## How you speak here"));
}

/// The name the chat shows over the person's lines is the one she is told,
/// typed and aloud (2026-12-24: a chat said one name and her voice another).
#[tokio::test]
async fn she_is_told_the_name_the_chat_shows_typed_and_aloud() {
    let w = World::start_with_home(Setup::default(), |home| {
        let root = home.linggen_home();
        std::fs::write(root.join("account.toml"), "api_token = 'tok-owner'\nuser_id = 'u-owner'\n").unwrap();
        std::fs::create_dir_all(root.join("identity")).unwrap();
        let kept = json!({"owner": "u-owner", "value": "Alex", "pending": true});
        std::fs::write(root.join("identity/preferred.json"), kept.to_string()).unwrap();
    })
    .await;
    let shown = w.api.get("/api/user/name").await["name"].as_str().unwrap_or_default().to_string();
    assert_eq!(shown, "Alex");
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let told = format!("Their name is \"{shown}\"");
    for export in [w.api.export(&sid, "ling", &w.work()).await, voice_at(&w, &sid, None).await] {
        let said = export["system_prompt"].as_str().unwrap();
        assert!(said.contains(&told), "{said}");
    }
}

/// At an app: its text and the tools it names instant beside the cards,
/// named in the instruction too; its other tools, what it names of the
/// engine's and everything of hers are her text side's, and not listed.
#[tokio::test]
async fn at_an_app_a_voice_has_its_instant_tools_beside_the_cards() {
    let w = World::start(Setup::default()).await;
    let tools = [action("Saw", "edit", false, "echo sawed {{what}}"), action("Plane", "edit", false, "echo planed {{what}}")];
    let front = "allowed-tools: [mcp__memory, Read]\nlive:\n  instant: [Saw]\n";
    install_app_with(&w, "bench", "A test workbench.", front, &tools.concat()).await;
    let at = |app: &'static str| json!({"title": app, "skill": app});

    let sid = w.api.create_session(at("bench")).await;
    let bench = voice_at(&w, &sid, Some("bench")).await;
    let mut held = CARDS.map(String::from).to_vec();
    held.insert(0, "Saw".into());
    assert_eq!(names(&bench), held);
    let said = bench["system_prompt"].as_str().unwrap();
    for part in ["You run bench.", "Here your instant tools are: Saw."] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    for out in ["Read: ", "Bash: ", "mcp__memory__memory_delete", "find_tools"] {
        assert!(!said.contains(out), "{out}\n{said}");
    }
    within_the_size("an ordinary app", &bench);
}

/// Seven apps with about fifty tools: each app is a line, none of their
/// tools is named, and the size holds.
#[tokio::test]
async fn with_many_apps_the_size_holds() {
    let w = World::start(Setup::default()).await;
    let apps = [
        ("player", "PlayQueue PauseMusic ResumeMusic StopMusic NextSong PreviousSong FindSongs AddToPlaylist MakePlaylist SetVolume NowPlaying ListPlaylists"),
        ("purse", "SpendByMonth FindTransactions Balances Subscriptions SetBudget Budgets NetWorth ImportStatement"),
        ("care", "SleepByDay StepsByDay HeartRate LastWorkout LogWeight WeeklyReview"),
        ("machine", "DiskSpace LargestFolders RunningApps BatteryHealth SecurityCheck CleanCaches FindDuplicates StartupItems"),
        ("news", "TodaysNews SearchNews FollowTopic SavedStories DraftPost"),
        ("tutor", "NextLesson WordsToReview LessonReport"),
        ("tale", "WhereTheyStand TodaysQuest"),
    ];
    for (app, verbs) in apps {
        let tools: String = verbs.split(' ').map(|v| action(v, "read", true, "echo {{what}}")).collect();
        let page = "app:\n  launcher: web\n  entry: index.html\n";
        install_app_with(&w, app, "An app they use most days, with a page of its own.", page, &tools).await;
    }
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let voice = voice_at(&w, &sid, None).await;
    let said = voice["system_prompt"].as_str().unwrap();
    for (app, _) in apps {
        assert!(said.contains(&format!("- {app}: An app they use most days")), "{app}\n{said}");
    }
    let actions = apps.iter().flat_map(|(app, verbs)| verbs.split(' ').map(move |v| format!("{app}/{v}")));
    for named in actions.chain(["Bash".to_string(), "browser_open".to_string()]) {
        assert!(!said.contains(&named), "{named} is named\n{said}");
    }
    within_the_size("many apps", &voice);
}

/// The person's own facts go with the voice; the manual of how to keep them
/// does not.
#[tokio::test]
async fn a_voice_knows_the_person_without_the_manual() {
    if !crate::support::memory::embedder_available() {
        skipped("a_voice_knows_the_person_without_the_manual", "no embedding model here");
        return;
    }
    let w = World::start(Setup {
        embedder: true,
        memory_rows: Some("alex.json"),
        ..Setup::default()
    })
    .await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let voice = voice_at(&w, &sid, None).await;
    let said = voice["system_prompt"].as_str().unwrap();
    assert!(said.contains("Alex lives in Lisbon"), "{said}");
    assert!(!said.contains("replace_ids") && !said.contains("MCP server"), "{said}");
    within_the_size("home, the person's facts", &voice);
}
