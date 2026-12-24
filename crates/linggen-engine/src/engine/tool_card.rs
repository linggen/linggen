//! A card a tool's answer puts in the chat beside her words: figures drawn by
//! code from the tool's own result, never from what she says of them
//! (doc/skill-spec.md § A tool that brings a card).
//!
//! A tool declares its kind (`card: figures`); its JSON answer then holds a
//! `card` object. [`SkillToolDef::take_card`] is the one gate: it takes the
//! object out of every answer, so no model is sent it, and lets through only
//! plain data of the declared kind and size. `AgentEngine::card_beside` is
//! the one place that says whether it stands. The page draws it by kind; no
//! code here or there names an app.

use super::skill_tool::SkillToolDef;
use super::tools::ToolResult;
use super::types::AgentEngine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The kinds a tool may declare. One this engine does not know brings no
/// card, and the tool still loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    Figures,
    #[serde(other)]
    Unknown,
}

/// A card as the chat keeps and draws it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct ToolCard {
    /// The app a tap opens: the one whose tool brought the card, never one
    /// the card names.
    pub app: String,
    /// The view of that app's page a tap lands on.
    pub view: Option<String>,
    pub title: String,
    pub body: CardBody,
}

/// What a card holds, by kind. A second kind is a new case here, which the
/// compiler then asks the drawing for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CardBody {
    /// Amounts at a glance.
    Figures { groups: Vec<FigureGroup> },
}

/// One set of amounts that belong together; `name` tells it from the others
/// when there are several.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct FigureGroup {
    #[serde(default)]
    pub name: Option<String>,
    pub figures: Vec<Figure>,
    #[serde(default)]
    pub bars: Vec<FigureBar>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct Figure {
    pub label: String,
    /// Written out, in the person's language.
    pub amount: String,
    /// Below nothing: marked, so it is not read as the good news.
    #[serde(default)]
    pub short: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct FigureBar {
    pub label: String,
    pub amount: String,
    /// Of the whole, 0 to 1.
    pub share: f64,
}

/// The field of a tool's JSON answer that holds its card, and the one that
/// tells her it stands.
const FIELD: &str = "card";
const TOLD_FIELD: &str = "beside_your_words";

const MAX_GROUPS: usize = 6;
const MAX_FIGURES: usize = 3;
const MAX_BARS: usize = 6;
/// Characters. A name past its size is cut; an amount or a note is never
/// cut, for half a figure is a wrong one: the card is refused.
const MAX_NAME: usize = 60;
const MAX_AMOUNT: usize = 32;
const MAX_NOTE: usize = 160;
const MAX_VIEW: usize = 32;
/// How many cards one turn may bring.
const MAX_IN_A_TURN: usize = 2;

/// What a tool wrote as its card: the envelope, and the kind's own fields.
#[derive(Deserialize)]
struct Written {
    title: String,
    #[serde(default)]
    view: Option<String>,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

impl ToolCard {
    /// The card `written` is as `kind`, for `app`; `None` for any other shape
    /// or size.
    fn read(kind: CardKind, app: &str, written: Value) -> Option<Self> {
        let Written { title, view, rest } = serde_json::from_value(written).ok()?;
        let body = match kind {
            CardKind::Figures => CardBody::Figures {
                groups: figure_groups(rest)?,
            },
            CardKind::Unknown => return None,
        };
        Some(Self {
            app: app.to_string(),
            view: view.filter(|v| !v.is_empty() && v.len() <= MAX_VIEW),
            title: name(&title)?,
            body,
        })
    }
}

fn figure_groups(mut rest: serde_json::Map<String, Value>) -> Option<Vec<FigureGroup>> {
    let groups: Vec<FigureGroup> = serde_json::from_value(rest.remove("groups")?).ok()?;
    if !(1..=MAX_GROUPS).contains(&groups.len()) {
        return None;
    }
    groups.into_iter().map(checked_group).collect()
}

fn checked_group(group: FigureGroup) -> Option<FigureGroup> {
    let fits = (1..=MAX_FIGURES).contains(&group.figures.len()) && group.bars.len() <= MAX_BARS;
    if !fits
        || group
            .note
            .as_deref()
            .is_some_and(|n| n.chars().count() > MAX_NOTE)
    {
        return None;
    }
    let figure = |f: Figure| {
        Some(Figure {
            label: name(&f.label)?,
            amount: amount(f.amount)?,
            short: f.short,
        })
    };
    let bar = |b: FigureBar| {
        Some(FigureBar {
            label: name(&b.label)?,
            amount: amount(b.amount)?,
            share: b.share.clamp(0.0, 1.0),
        })
    };
    Some(FigureGroup {
        name: match group.name {
            Some(n) => Some(name(&n)?),
            None => None,
        },
        figures: group
            .figures
            .into_iter()
            .map(figure)
            .collect::<Option<_>>()?,
        bars: group.bars.into_iter().map(bar).collect::<Option<_>>()?,
        note: group.note.filter(|n| !n.trim().is_empty()),
    })
}

fn name(text: &str) -> Option<String> {
    let text = text.trim();
    match text.chars().count() {
        0 => None,
        n if n <= MAX_NAME => Some(text.to_string()),
        _ => Some(text.chars().take(MAX_NAME - 1).chain(['…']).collect()),
    }
}

fn amount(text: String) -> Option<String> {
    (1..=MAX_AMOUNT)
        .contains(&text.chars().count())
        .then_some(text)
}

/// The JSON object a command printed, when it printed one.
fn answer_of(result: &mut ToolResult) -> Option<(&mut String, serde_json::Map<String, Value>)> {
    let ToolResult::CommandOutput {
        exit_code: Some(0),
        stdout,
        ..
    } = result
    else {
        return None;
    };
    let answer = serde_json::from_str(stdout.trim()).ok()?;
    Some((stdout, answer))
}

impl SkillToolDef {
    /// Take the card out of `result`, whatever becomes of it. `Some` when this
    /// tool declares one and what it wrote is of that kind and size. `app` is
    /// whose tool this is, told by the caller: a definition read straight from
    /// a skill does not carry it.
    pub(crate) fn take_card(&self, app: &str, result: &mut ToolResult) -> Option<ToolCard> {
        let kind = self.card?;
        let (stdout, mut answer) = answer_of(result)?;
        let written = answer.shift_remove(FIELD)?;
        *stdout = Value::Object(answer).to_string();
        let card = ToolCard::read(kind, app, written);
        if card.is_none() {
            tracing::warn!(
                "Skill tool '{}' wrote a card that is not of its kind or size: none stands",
                self.name
            );
        }
        card
    }
}

impl AgentEngine {
    /// The card the call of `tool` with `args`, which gave `result`, puts
    /// beside her words: the one place that decides it. Only a turn that
    /// answers a person's own words brings one, and the same one stands once
    /// in a turn. She is told in `result` that it stands.
    pub(crate) async fn card_beside(
        &mut self,
        tool: &str,
        args: &Value,
        result: &mut ToolResult,
    ) -> Option<ToolCard> {
        let card = match tool {
            "AppTool" => self.tools.builtins.app_card(args, result).await,
            _ => self
                .tools
                .skill_tools
                .get(tool)
                .and_then(|def| def.take_card(def.skill_name.as_deref()?, result)),
        }?;
        if !self.tools.builtins.answers_a_person() {
            return None;
        }
        let stands = self.cards_shown.contains(&card);
        if !stands && self.cards_shown.len() >= MAX_IN_A_TURN {
            return None;
        }
        let told = self
            .prompt_store
            .render_or_fallback(crate::prompts::keys::CARD_BESIDE, &[("title", &card.title)]);
        if let Some((stdout, mut answer)) = answer_of(result) {
            answer.insert(TOLD_FIELD.into(), told.into());
            *stdout = Value::Object(answer).to_string();
        }
        if stands {
            return None;
        }
        self.cards_shown.push(card.clone());
        Some(card)
    }
}

#[cfg(test)]
#[path = "tool_card_tests.rs"]
mod tests;
