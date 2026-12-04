//! The short cards a live voice gets where a typed turn gets the full
//! description, and the names the voice calls them by. A tool's card stands
//! beside its description (`Tool::card`, `ling_mem::catalog::memory::CARDS`);
//! which tools have one is the voice's hand
//! (`turn_place::toolset::VOICE_HAND`) and a test holds the two together.
//! The engine's name and the wire's are mapped here alone, both ways.

use crate::engine::turn_place::VOICE_HAND;
use crate::engine::types::ToolUse;
use ling_mem::catalog::Card;
use serde_json::{json, Map, Value};

const MEMORY: &str = "mcp__memory__";

/// The card of the tool the engine calls `name`.
pub(crate) fn card_of(name: &str) -> Option<Card> {
    match name.strip_prefix(MEMORY) {
        Some(tool) => ling_mem::catalog::memory::CARDS
            .iter()
            .find(|(of, _)| *of == tool)
            .map(|(_, card)| *card),
        None => crate::engine::tools::builtin_card(name),
    }
}

/// What a voice calls the tool the engine calls `name`: a carded memory tool
/// without its server's prefix, every other tool by its own name.
pub(crate) fn wire_name(name: &str) -> &str {
    match VOICE_HAND.contains(&name) {
        true => name.strip_prefix(MEMORY).unwrap_or(name),
        false => name,
    }
}

/// The engine's name of the tool a voice called `wire`.
fn engine_name(wire: &str) -> &str {
    VOICE_HAND
        .iter()
        .copied()
        .find(|name| wire_name(name) == wire)
        .unwrap_or(wire)
}

/// One definition as a live voice is sent it: the card when the tool has
/// one, else the definition as it is (an app's own tool).
pub(crate) fn for_a_voice(def: Value) -> Value {
    let name = def.pointer("/function/name").and_then(Value::as_str);
    let Some((name, card)) = name.and_then(|name| Some((name, card_of(name)?))) else {
        return def;
    };
    let properties: Map<String, Value> = card
        .args
        .iter()
        .map(|a| (a.name.to_string(), json!({"type": a.kind, "description": a.says})))
        .collect();
    let required: Vec<&str> = card.args.iter().filter(|a| a.required).map(|a| a.name).collect();
    json!({
        "type": "function",
        "function": {
            "name": wire_name(name),
            "description": card.line,
            "parameters": {"type": "object", "properties": properties, "required": required},
        }
    })
}

/// A voice's call under the engine's names: the tool it called, and the one
/// it named to `use_tool` or `find_tools`.
pub(crate) fn by_engine_name(mut call: ToolUse) -> ToolUse {
    call.action.tool = engine_name(&call.action.tool).to_string();
    let names_a_tool = match call.action.tool.as_str() {
        "use_tool" => "name",
        "find_tools" => "what",
        _ => return call,
    };
    if let Some(named) = call.action.args.get_mut(names_a_tool) {
        if let Some(wire) = named.as_str() {
            *named = json!(engine_name(wire));
        }
    }
    call
}

#[cfg(test)]
mod tests;
