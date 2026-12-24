//! What a card in the chat holds: plain data, as it is kept with a message and
//! sent to the page. Below the engine and the store, which both name it;
//! `engine::tool_card` decides what may become one and when it stands.

use serde::{Deserialize, Serialize};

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
