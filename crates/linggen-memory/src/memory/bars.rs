//! How near a row must be to come back by itself: the one place that decides.
//!
//! - A search an agent makes has no bar: it gets the best rows and their
//!   scores, and judges them.
//! - What memory brings unasked has two: [`LIFE_BAR`] for a fact about the
//!   person ([`about_the_person`]), [`WORK_BAR`] for everything else. A
//!   question seldom uses the words of the fact it needs; a row of work said
//!   for nothing costs a turn's attention.
//! - A number someone chose holds for every row: a caller's `min_score`, or
//!   a setting moved off its default ([`chosen`]).

use super::hybrid::is_cjk;
use super::scope::{home, is_persons};
use super::types::{Memory, MemoryType, Tier};

/// The unasked bar for facts about the person.
pub const LIFE_BAR: f32 = 0.5;
/// The unasked bar for rows of work, and the default of the settings.
pub const WORK_BAR: f32 = 0.7;

/// The bar a search is held to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bar {
    /// Every row, best first.
    None,
    /// One number for every row: someone chose it.
    Same(f32),
    /// The two bars of unasked recall.
    Unasked,
}

impl Bar {
    /// A caller's own number, or none.
    pub fn asked(min_score: Option<f32>) -> Self {
        min_score.map_or(Bar::None, Bar::Same)
    }

    /// Unasked recall: a caller's number, else the store's setting where
    /// someone moved it, else the two bars.
    pub fn unasked(min_score: Option<f32>, setting: f32) -> Self {
        min_score
            .or(chosen(setting, WORK_BAR))
            .map_or(Bar::Unasked, Bar::Same)
    }

    pub fn admits(self, row: &Memory, score: f32) -> bool {
        match self {
            Bar::None => true,
            Bar::Same(bar) => score >= bar,
            Bar::Unasked if about_the_person(row) => score >= LIFE_BAR,
            Bar::Unasked => score >= WORK_BAR,
        }
    }
}

/// A setting's number when someone chose it. The settings files are written
/// whole, so a value equal to the default says nothing: it reads as no choice.
pub fn chosen(setting: f32, default: f32) -> Option<f32> {
    ((setting - default).abs() > 1e-4).then_some(setting)
}

/// Is the row a fact about the person's life: about the person and no work
/// ([`is_persons`]), a fact or a preference, no open task (the dream closes a fact it found still true, so
/// `close` is one). A `core` row is left out: every session has it in its
/// prompt, so it needs no low bar and no uses.
pub fn about_the_person(row: &Memory) -> bool {
    is_persons(row.scope.as_deref(), &home())
        && matches!(row.r#type, MemoryType::Fact | MemoryType::Preference)
        && !row.status.is_open()
        && row.tier != Tier::Core
}

/// Does what a person said hold enough to recall by? "ok", "thanks" and 好的 do
/// not: their search would rank noise. A Chinese, Japanese or Korean character
/// says about what two letters do, so 我今年搬过家吗 is a question and not a
/// greeting; punctuation says nothing. The phone asks the same
/// (`recall_cases.json`).
pub fn says_enough(prompt: &str) -> bool {
    let held: usize = prompt
        .trim()
        .chars()
        .map(|c| match c {
            _ if is_cjk(c) => 2,
            _ if c.is_alphanumeric() || c.is_whitespace() => 1,
            _ => 0,
        })
        .sum();
    held >= ENOUGH_TO_RECALL
}

/// In letters: eight, or four characters of Chinese.
const ENOUGH_TO_RECALL: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{Origin, Status};

    fn fact() -> Memory {
        Memory::new("Alex keeps bees", MemoryType::Fact, Origin::User)
    }

    #[test]
    fn only_an_unfiled_fact_or_preference_is_about_the_person() {
        assert!(about_the_person(&fact()));
        assert!(about_the_person(&Memory {
            r#type: MemoryType::Preference,
            ..fact()
        }));
        let told_on_the_phone = super::super::scope::own_talk_dirs(&home()).next().unwrap();
        assert!(about_the_person(&Memory {
            scope: Some(told_on_the_phone.to_string_lossy().into()),
            ..fact()
        }));
        assert!(about_the_person(&Memory {
            status: Status::Close,
            ..fact()
        }));
        for row in [
            Memory {
                scope: Some("/w/a".into()),
                ..fact()
            },
            Memory {
                r#type: MemoryType::Decision,
                ..fact()
            },
            Memory {
                r#type: MemoryType::Built,
                ..fact()
            },
            Memory {
                status: Status::Todo,
                ..fact()
            },
            Memory {
                tier: Tier::Core,
                ..fact()
            },
        ] {
            assert!(!about_the_person(&row), "{row:?}");
        }
    }

    #[test]
    fn unasked_has_two_bars_until_someone_chooses_one() {
        let work = Memory {
            scope: Some("/w/a".into()),
            ..fact()
        };
        let both = |bar: Bar, score| (bar.admits(&fact(), score), bar.admits(&work, score));
        let default = Bar::unasked(None, WORK_BAR);
        assert_eq!(both(default, 0.6), (true, false));
        assert_eq!(both(default, 0.7), (true, true));
        assert_eq!(both(default, 0.49), (false, false));
        assert_eq!(both(Bar::unasked(None, 0.8), 0.75), (false, false));
        assert_eq!(both(Bar::unasked(None, 0.3), 0.35), (true, true));
        assert_eq!(both(Bar::unasked(Some(0.7), 0.3), 0.6), (false, false));
        assert_eq!(both(Bar::asked(None), 0.0), (true, true));
        // The setting as an f32 that went through JSON.
        assert_eq!(chosen(0.699_999_99, WORK_BAR), None);
    }
}
