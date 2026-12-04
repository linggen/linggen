//! What a live voice would be given (doc/session.md § Typed or spoken), read
//! through the prompt export with `driver=live_voice`: the short cards under
//! the names a voice calls, one instruction with nothing beside it, and a
//! size that a voice model still follows. No talk is opened here.

use crate::app_index::{action, install_app_with};
use crate::support::{skipped, Setup, World};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The seven, as a voice calls them.
const CARDS: [&str; 7] = [
    "WebFetch",
    "WebSearch",
    "find_tools",
    "memory_add",
    "memory_search",
    "recent_activity",
    "use_tool",
];

/// The most the engine's part may come to (instruction and cards, at a place
/// with no long text), in tokens as [`tokens`] counts them. A voice was
/// measured right at about five thousand in all; the rest is the app's text.
const MOST_TOKENS: usize = 3300;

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

/// At home: the seven cards and nothing else, all in one instruction, and the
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
    for part in ["## Who you are", "## Where you are", "## Linggen", "## How you speak here", "## Your other tools"] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    within_the_size("home", &voice);

    let typed = typed["system_prompt"].as_str().unwrap();
    assert!(typed.contains("### Planning") && !typed.contains("## How you speak here"));
}

/// At an ordinary app: its text and its own tools beside the cards; what it
/// only names of the engine's, and everything of hers, is in the directory.
/// At a private app the directory holds what that app names and no more.
#[tokio::test]
async fn at_an_app_a_voice_has_its_tools_beside_the_cards() {
    let w = World::start(Setup::default()).await;
    let saw = action("Saw", "edit", false, "echo sawed {{what}}");
    install_app_with(&w, "bench", "A test workbench.", "allowed-tools: [mcp__memory, Read]\n", &saw).await;
    let count = action("Count", "read", false, "echo {{what}}");
    let private = "allowed-tools: [mcp__memory, Read]\nprivate-talk: true\n";
    install_app_with(&w, "purse", "A test purse.", private, &count).await;
    let at = |app: &'static str| json!({"title": app, "skill": app});

    let sid = w.api.create_session(at("bench")).await;
    let bench = voice_at(&w, &sid, Some("bench")).await;
    let mut held = CARDS.map(String::from).to_vec();
    held.insert(0, "Saw".into());
    assert_eq!(names(&bench), held);
    let said = bench["system_prompt"].as_str().unwrap();
    for part in ["You run bench.", "Read: ", "Bash: ", "mcp__memory__memory_delete"] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    assert!(!said.contains("mcp__memory__memory_search"), "a card is listed twice\n{said}");
    within_the_size("an ordinary app", &bench);

    let sid = w.api.create_session(at("purse")).await;
    let purse = voice_at(&w, &sid, Some("purse")).await;
    assert_eq!(names(&purse), ["Count", "find_tools", "memory_add", "memory_search", "use_tool"]);
    let said = purse["system_prompt"].as_str().unwrap();
    assert!(said.contains("Read: ") && !said.contains("Bash") && !said.contains("bench/"), "{said}");
}

/// About eighty tools in the directory, the person's facts there and their
/// companion met: the folders fall back to names and the size holds. The
/// directory is printed (`-- --nocapture`).
#[tokio::test]
async fn with_a_full_directory_the_size_holds() {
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
        install_app_with(&w, app, "An app they use most days, with a page of its own.", "", &tools).await;
    }
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let voice = voice_at(&w, &sid, None).await;
    let said = voice["system_prompt"].as_str().unwrap();
    let directory = said.split("## Your other tools").nth(1).unwrap();
    let directory = directory.split("This talk was opened").next().unwrap();
    eprintln!("{directory}");
    let actions = apps.iter().flat_map(|(app, verbs)| verbs.split(' ').map(move |v| format!("{app}/{v}")));
    for named in actions.chain(["Bash".to_string(), "browser_open".to_string()]) {
        assert!(directory.contains(&named), "{named} is not named\n{directory}");
    }
    assert!(directory.chars().count() < 3300, "{}", directory.chars().count());
    within_the_size("a full directory", &voice);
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
