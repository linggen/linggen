//! The fake model: llmposter in the test process, scripted per agent.
//!
//! A test says what each member answers, call by call — Ling's first call
//! uses Look, his second says a line — and gets exactly that. A member is
//! told apart by its system prompt (its soul's opening line), so one fake
//! server serves every member and model at the table. A call no script
//! covers gets [`UNSCRIPTED`], and shows up in [`FakeModel::unscripted`].

use llmposter::{CapturedRequest, Fixture, MockServer, RequestOutcome, ServerBuilder, ToolCall};
use serde_json::Value;

/// What a call nobody scripted gets back.
pub const UNSCRIPTED: &str = "(unscripted reply)";

/// The scenario name of the catch-all, so its calls can be counted.
const CATCH_ALL: &str = "unscripted";

/// What every note of a look beside a live talk begins with (the engine's
/// `prompts/talk.toml`): Ling's calls that answer one are a look's.
pub const LOOK: &str = "[beside the talk]";
/// What an ask of the voice sent to a text run at its next step begins with.
pub const ASKS: &str = "[your voice asks]";
/// The scenario of the scripted looks.
const LOOKS: &str = "look";

/// One member, as the fake model recognises it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Ling,
    Yinyue,
    /// The memory keeper (agents/memory.md), which runs the memory missions.
    Memory,
}

impl Agent {
    pub fn id(self) -> &'static str {
        match self {
            Agent::Ling => "ling",
            Agent::Yinyue => "yinyue",
            Agent::Memory => "memory",
        }
    }

    /// The opening of the agent's soul (agents/<id>.md), in every system prompt
    /// of its own.
    fn marker(self) -> &'static str {
        match self {
            Agent::Ling => "You are Ling — Linggen itself",
            Agent::Yinyue => "You are Yinyue, the fox Demon Queen",
            Agent::Memory => "You are the memory keeper.",
        }
    }
}

/// One scripted answer.
#[derive(Clone, Debug)]
pub enum Reply {
    Text(String),
    Tool(String, Value),
    ParallelTools(Vec<ToolCall>),
    /// The provider refuses the call: an HTTP status and its message.
    Error(u16, String),
    /// The inner reply, streamed slowly: the turn stays running meanwhile.
    Slow(Box<Reply>),
}

/// `reply`, streamed one character at a time, 150 ms apart.
pub fn slow(reply: Reply) -> Reply {
    Reply::Slow(Box::new(reply))
}

pub fn text(s: &str) -> Reply {
    Reply::Text(s.to_string())
}

/// Her reply to a turn the engine started, choosing to speak: one line in the
/// envelope the kickoff asks for.
pub fn say(line: &str) -> Reply {
    Reply::Text(format!("<say>{line}</say>"))
}

pub fn tool(name: &str, args: Value) -> Reply {
    Reply::Tool(name.to_string(), args)
}

pub fn error(status: u16, message: &str) -> Reply {
    Reply::Error(status, message.to_string())
}

/// Extra fixtures a test needs beside the member scripts (a summarizer…).
pub struct Extra {
    pub system_contains: &'static str,
    pub reply: &'static str,
}

pub struct FakeModel {
    server: MockServer,
}

/// A captured call, its body parsed.
pub struct Call {
    pub path: String,
    pub body: Value,
    pub scenario: Option<String>,
    pub matched: bool,
}

impl FakeModel {
    /// `looks`: what Ling's looks beside a live talk answer, call by call;
    /// past them, and with none, every look answers SILENT. Ling's own script
    /// is for her other turns.
    pub async fn start(scripts: &[(Agent, Vec<Reply>)], extras: &[Extra], looks: &[Reply]) -> Self {
        let mut builder = ServerBuilder::new();
        for (agent, replies) in scripts {
            builder = builder.fixtures(member_fixtures(*agent, replies));
        }
        let told = |marker: &str| Fixture::new().match_system_prompt(Agent::Ling.marker()).match_user_message(marker);
        // A scripted look's next step may be on an ask it was sent; an ask
        // sent to a typed turn falls to Ling's own script.
        for (i, reply) in looks.iter().enumerate() {
            let need = if i == 0 { String::new() } else { i.to_string() };
            let next = (i + 1).to_string();
            for marker in [LOOK, ASKS] {
                let step = respond(told(marker), reply).with_scenario(LOOKS, Some(&need), Some(&next));
                builder = builder.fixture(step.with_priority(7));
            }
        }
        builder = builder.fixture(told(LOOK).respond_with_content("SILENT").with_priority(6));
        for extra in extras {
            builder = builder.fixture(
                Fixture::new()
                    .match_system_prompt(extra.system_contains)
                    .respond_with_content(extra.reply)
                    .with_priority(10),
            );
        }
        let catch_all = Fixture::new()
            .respond_with_content(UNSCRIPTED)
            .with_scenario(CATCH_ALL, None, None)
            .as_catch_all();
        let server = builder
            .fixture(catch_all)
            .build()
            .await
            .expect("start llmposter");
        Self { server }
    }

    /// The base URL the fixture config's models point at.
    pub fn url(&self) -> String {
        self.server.url()
    }

    pub fn calls(&self) -> Vec<Call> {
        self.server.get_requests().iter().map(parse_call).collect()
    }

    /// The calls made by `agent` (by its scenario), in order.
    pub fn calls_of(&self, agent: Agent) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|c| c.scenario.as_deref() == Some(agent.id()))
            .collect()
    }

    /// Ling's calls that a look beside a live talk or an ask of the voice
    /// started or went on with, in order: its note or notice is their last
    /// person's message.
    pub fn looks(&self) -> Vec<Call> {
        let told = |c: &Call| [LOOK, ASKS].iter().any(|m| c.last_user().contains(m));
        self.calls().into_iter().filter(|c| c.scenario.as_deref() != Some(Agent::Ling.id()) && told(c)).collect()
    }

    /// Calls no script covered: unmatched, or answered by the catch-all.
    pub fn unscripted(&self) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|c| !c.matched || c.scenario.as_deref() == Some(CATCH_ALL))
            .collect()
    }
}

/// A member's replies as a chain of scenario states: call 0 needs the
/// initial state and moves to "1", call 1 needs "1", and so on.
fn member_fixtures(agent: Agent, replies: &[Reply]) -> Vec<Fixture> {
    replies
        .iter()
        .enumerate()
        .map(|(i, reply)| {
            let need = if i == 0 { String::new() } else { i.to_string() };
            let next = (i + 1).to_string();
            respond(Fixture::new().match_system_prompt(agent.marker()), reply)
                .with_scenario(agent.id(), Some(&need), Some(&next))
                .with_priority(5)
        })
        .collect()
}

fn respond(fixture: Fixture, reply: &Reply) -> Fixture {
    match reply {
        Reply::Text(s) => fixture.respond_with_content(s),
        Reply::Tool(name, args) => fixture.respond_with_tool_calls(vec![ToolCall {
            name: name.clone(),
            arguments: args.clone(),
        }]),
        Reply::ParallelTools(calls) => fixture.respond_with_tool_calls(calls.clone()),
        Reply::Error(status, message) => fixture.with_error(*status, message),
        Reply::Slow(inner) => respond(fixture, inner).with_streaming(Some(150), Some(1)),
    }
}

fn parse_call(r: &CapturedRequest) -> Call {
    Call {
        path: r.path.clone(),
        body: serde_json::from_str(&r.body).unwrap_or(Value::Null),
        scenario: r.matched_scenario.clone(),
        matched: r.outcome == RequestOutcome::Matched,
    }
}

impl Call {
    /// The text of the call's last user message.
    pub fn last_user(&self) -> String {
        let messages = self.body["messages"].as_array().cloned().unwrap_or_default();
        let last = messages.iter().rev().find(|m| m["role"] == "user");
        last.map(|m| match &m["content"] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default()
    }

    /// Every image the call carried, as its `data:` URL.
    pub fn images(&self) -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::Object(map) => {
                    if let Some(url) = map.get("image_url").and_then(|u| u["url"].as_str()) {
                        out.push(url.to_string());
                    }
                    map.values().for_each(|v| walk(v, out));
                }
                Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        walk(&self.body, &mut out);
        out
    }

    /// The model id the engine asked for.
    pub fn model(&self) -> &str {
        self.body["model"].as_str().unwrap_or("")
    }

    /// Tool names offered on this call (Chat Completions or Responses shape).
    pub fn tool_names(&self) -> Vec<String> {
        let tools = self.body["tools"].as_array().cloned().unwrap_or_default();
        tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().or(t["name"].as_str()))
            .map(str::to_string)
            .collect()
    }

    /// The description of the tool `name` offered on this call ("" when
    /// it was not offered).
    pub fn tool_description(&self, name: &str) -> String {
        let tools = self.body["tools"].as_array().cloned().unwrap_or_default();
        tools
            .iter()
            .find(|t| t["function"]["name"] == name || t["name"] == name)
            .and_then(|t| {
                t["function"]["description"]
                    .as_str()
                    .or(t["description"].as_str())
            })
            .unwrap_or("")
            .to_string()
    }

    /// The conversation as (role, text) pairs — Chat Completions `messages`
    /// or Responses `input` — with the system prompt left out.
    pub fn thread(&self) -> Vec<(String, String)> {
        if let Some(msgs) = self.body["messages"].as_array() {
            let skip = usize::from(msgs.first().is_some_and(|m| m["role"] == "system"));
            return msgs.iter().skip(skip).map(chat_message).collect();
        }
        let items = self.body["input"].as_array().cloned().unwrap_or_default();
        items.iter().map(responses_item).collect()
    }

    /// Everything the call carried, as one string (for `contains` checks).
    pub fn text(&self) -> String {
        self.body.to_string()
    }
}

fn chat_message(m: &Value) -> (String, String) {
    let role = m["role"].as_str().unwrap_or("?").to_string();
    let mut text = content_text(&m["content"]);
    if let Some(calls) = m["tool_calls"].as_array() {
        for c in calls {
            let f = &c["function"];
            text.push_str(&format!(
                "[call {} {}]",
                f["name"].as_str().unwrap_or("?"),
                f["arguments"].as_str().unwrap_or("")
            ));
        }
    }
    (role, text)
}

fn responses_item(item: &Value) -> (String, String) {
    let kind = item["type"].as_str().unwrap_or("message");
    match kind {
        "function_call" => (
            "assistant".into(),
            format!(
                "[call {} {}]",
                item["name"].as_str().unwrap_or("?"),
                item["arguments"].as_str().unwrap_or("")
            ),
        ),
        "function_call_output" => ("tool".into(), item["output"].as_str().unwrap_or("").into()),
        _ => (
            item["role"].as_str().unwrap_or("?").to_string(),
            content_text(&item["content"]),
        ),
    }
}

fn content_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    let parts = content.as_array().cloned().unwrap_or_default();
    parts
        .iter()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
