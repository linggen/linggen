//! The locks on the short cards: which tools have one, what a card may say,
//! and that a call by its wire name is the real tool's.

use super::*;
use crate::engine::session_spec::Driver;
use crate::engine::tools;
use crate::engine::actions::ModelAction;
use crate::engine::AgentEngine;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

/// The longest line a card may have: a manual belongs behind `find_tools`.
const MOST_CHARS: usize = 180;

fn voice() -> AgentEngine {
    let mut e = super::super::tests::engine();
    e.respec(|spec| *spec = spec.clone().driven_by(Driver::LiveVoice));
    e
}

fn call(tool: &str, args: Value) -> ToolUse {
    ToolUse { action: ModelAction { tool: tool.into(), args }, id: Some("a".into()) }
}

/// The real schema of the tool the engine calls `name`; of a memory tool with
/// several ops, the one a call without `op` runs.
fn real_schema(name: &str) -> Value {
    let Some(tool) = name.strip_prefix(MEMORY) else {
        let one: HashSet<String> = [name.to_string()].into();
        return tools::json_schema::oai_tool_definitions(Some(&one))[0]["function"]["parameters"].clone();
    };
    let catalog = ling_mem::catalog::memory::catalog();
    let op = catalog.tools().iter().find(|t| t.name == tool).unwrap().implicit_op;
    let branch = catalog
        .branches()
        .iter()
        .find(|b| b.tool == tool && op.is_none_or(|op| b.op == op))
        .unwrap();
    (branch.schema)()
}

#[test]
fn the_voices_hand_and_the_tools_with_a_card_are_the_same_set() {
    let hand: BTreeSet<String> = VOICE_HAND.iter().map(|n| n.to_string()).collect();
    assert_eq!(hand.len(), VOICE_HAND.len());
    let built_in = tools::json_schema::oai_tool_definitions(None)
        .iter()
        .filter_map(|d| d["function"]["name"].as_str().map(str::to_string))
        .chain(["find_tools".to_string(), "use_tool".to_string()])
        .filter(|name| crate::engine::tools::builtin_card(name).is_some())
        .collect::<Vec<_>>();
    let memory = ling_mem::catalog::memory::CARDS.iter().map(|(tool, _)| format!("{MEMORY}{tool}"));
    let carded: BTreeSet<String> = built_in.into_iter().chain(memory).collect();
    assert_eq!(hand, carded);
}

#[test]
fn a_card_is_one_line_of_the_real_tools_arguments() {
    for name in VOICE_HAND {
        let card = card_of(name).unwrap();
        for text in [card.line].into_iter().chain(card.args.iter().map(|a| a.says)) {
            assert!(!text.contains('\n') && text.chars().count() <= MOST_CHARS, "{name}: {text}");
        }
        let real = real_schema(name);
        for arg in card.args {
            assert!(real["properties"].get(arg.name).is_some(), "{name} has no {}: {real}", arg.name);
        }
        for required in real["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            assert!(card.args.iter().any(|a| a.name == required && a.required), "{name} needs {required}");
        }
    }
}

#[test]
fn the_two_names_of_a_tool_are_one_mapping_both_ways() {
    let wires: BTreeSet<&str> = VOICE_HAND.iter().map(|n| wire_name(n)).collect();
    assert_eq!(wires.len(), VOICE_HAND.len(), "two cards under one wire name");
    for name in VOICE_HAND {
        assert_eq!(engine_name(wire_name(name)), name);
    }
    assert_eq!(wire_name("mcp__memory__memory_search"), "memory_search");
    for other in ["mcp__memory__memory_delete", "mcp__example__read", "Bash"] {
        assert_eq!((wire_name(other), engine_name(other)), (other, other));
    }
}

/// A voice's call by a card's name, straight or through `use_tool`, is the
/// real tool's; a typed turn's calls are left as they were.
#[test]
fn a_call_by_wire_name_reaches_the_real_tool() {
    let mut e = voice();
    let reached = |e: &AgentEngine, c: ToolUse| {
        let action = e.translate_listed_calls(vec![c]).remove(0).action;
        (action.tool, action.args)
    };
    let search = || call("memory_search", json!({"query": "daughter"}));
    let real = ("mcp__memory__memory_search".to_string(), json!({"query": "daughter"}));
    assert_eq!(reached(&e, search()), real, "with no directory built");

    e.tools.builtins.catalogue = Some(Arc::new(e.catalogue(None)));
    assert_eq!(reached(&e, search()), real);
    let web = call("use_tool", json!({"name": "WebFetch", "args": "{\"url\":\"https://example.com\"}"}));
    assert_eq!(reached(&e, web), ("WebFetch".into(), json!({"url": "https://example.com"})));
    let play = call("use_tool", json!({"name": "music/Search", "args": "{\"query\":\"calm\"}"}));
    assert_eq!(reached(&e, play).0, "AppTool");
    let asked = call("find_tools", json!({"what": "memory_add"}));
    assert_eq!(reached(&e, asked).1["what"], "mcp__memory__memory_add");

    e.respec(|spec| spec.driver = Driver::Typed);
    assert_eq!(reached(&e, search()).0, "memory_search");
}

/// What the voice is sent: cards under their wire names, nothing else of the
/// agent's, and the rest in the directory once.
#[tokio::test]
async fn a_voice_is_sent_the_cards_and_the_directory_holds_the_rest() {
    let _held = crate::mcp_client::test_memory::global_registry().await;
    let (url, _dir) = crate::mcp_client::test_memory::mcp_url().await;
    connect_memory(Some(&url)).await;
    let e = voice();
    let sent = e.offered_tool_definitions(None);
    let mut names: Vec<&str> = sent.iter().map(|d| d["function"]["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["WebFetch", "WebSearch", "find_tools", "memory_add", "memory_search", "recent_activity", "use_tool"]
    );
    let search = sent.iter().find(|d| d["function"]["name"] == "memory_search").unwrap();
    assert_eq!(search["function"]["parameters"]["required"], json!(["query"]));
    assert!(sent.iter().all(|d| d["function"]["description"].as_str().unwrap().chars().count() <= MOST_CHARS));

    let directory = e.catalogue(None).directory(100_000, &e.in_hand_names(None));
    for listed in ["Bash:", "Read:", "mcp__memory__memory_delete:", "music/Search:", "music/open:"] {
        assert!(directory.contains(listed), "{listed} {directory}");
    }
    for held in ["memory_search", "memory_add", "WebSearch", "recent_activity"] {
        assert!(!directory.contains(&format!("{held}:")), "{held} twice: {directory}");
    }
    for withheld in ["AskUser", "EnterPlanMode", "ExitPlanMode", "answer_prompt"] {
        assert!(!directory.contains(withheld), "she asks aloud: {withheld}");
    }
    connect_memory(None).await;
}

async fn connect_memory(url: Option<&str>) {
    let server = |url: &str| crate::mcp_client::McpServerConfig { url: Some(url.into()), ..Default::default() };
    let servers = url.map(|url| (crate::mcp_client::BUILTIN_MEMORY.to_string(), server(url)));
    crate::mcp_client::registry().connect_all(&servers.into_iter().collect()).await;
}
