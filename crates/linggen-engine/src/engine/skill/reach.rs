//! Where an app's action is offered: `reach:` in a skill's `tools:`.
//!
//! No word — Ling's, in any of the owner's talks. `here` — only in the app's
//! own session. `anywhere` — also to Yinyue, to an agent outside Linggen, and
//! out of a private app. A closed set held as this type from the moment the
//! skill is read, as the class is (`permission::ActionClass`): the written
//! word is read here, and who is offered what is [`Offer::to`]'s alone. Who
//! may then run what is offered is `skill::judge`'s.

use crate::engine::skill_tool::SkillToolDef;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reach {
    /// No word: Ling's, from any of the owner's talks.
    #[default]
    Ling,
    /// Only in the app's own session.
    Here,
    /// Everyone's who reaches apps at all, out of a private app too.
    Anywhere,
}

impl Reach {
    /// The reach a skill's `reach:` word names. A word this engine does not
    /// know is the narrow one, and is said in the log.
    pub fn declared(word: &str) -> Self {
        match word.trim() {
            "anywhere" => Self::Anywhere,
            "here" => Self::Here,
            other => {
                tracing::warn!("skill tool: unknown reach '{other}'; it stays 'here'");
                Self::Here
            }
        }
    }

    /// A page's own door is never offered elsewhere: the two words together
    /// are a skill's mistake.
    pub fn contradicts(self, page_only: bool) -> bool {
        page_only && self == Self::Anywhere
    }

    /// The word the reach is written as.
    pub fn word(self) -> &'static str {
        match self {
            Self::Ling => "",
            Self::Here => "here",
            Self::Anywhere => "anywhere",
        }
    }
}

/// Read from the skill's `reach:` — absent or empty is Ling's.
impl<'de> Deserialize<'de> for Reach {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let word = Option::<String>::deserialize(d)?;
        Ok(word.as_deref().filter(|w| !w.trim().is_empty()).map(Self::declared).unwrap_or_default())
    }
}

impl Serialize for Reach {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.word())
    }
}

/// Who reaches for an app's action from outside the app's own session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The model of a talk: Ling's, or another agent's the person sits with.
    Ling,
    /// Yinyue.
    Companion,
    /// An agent outside Linggen, through the MCP door.
    Outside,
}

/// What an app's action is offered as to a [`Caller`]. What they may then
/// run of it is `skill::judge`'s alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// Not offered outside the app's own session.
    Nobody,
    /// Yinyue's alone, to read (`pet: true`).
    HerRead,
    /// Ling's, in the owner's own talks.
    Ling,
    /// Offered anywhere (`reach: anywhere`): its class and who started the
    /// turn decide.
    Anywhere,
}

impl Offer {
    /// The one answer to who is offered what. `private`: the app keeps its
    /// talk private (`private-talk: true`). A `page_only` action is the
    /// page's; the one model that may be shown it is Yinyue, to read.
    pub fn to(tool: &SkillToolDef, private: bool, caller: Caller) -> Self {
        match (tool.reach, caller) {
            (Reach::Anywhere, _) if !tool.page_only => Self::Anywhere,
            (_, Caller::Companion) if tool.pet => Self::HerRead,
            (Reach::Ling, Caller::Ling) if !private && !tool.page_only => Self::Ling,
            (Reach::Ling | Reach::Here | Reach::Anywhere, _) => Self::Nobody,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_word_is_one_reach() {
        for (word, reach) in [
            ("anywhere", Reach::Anywhere),
            (" anywhere ", Reach::Anywhere),
            ("here", Reach::Here),
            ("everywhere", Reach::Here),
            ("Anywhere", Reach::Here),
        ] {
            assert_eq!(Reach::declared(word), reach, "{word:?}");
        }
        assert_eq!(Reach::default(), Reach::Ling, "no word is Ling's");
    }

    #[test]
    fn a_reach_is_read_from_a_skill_and_published_as_its_word() {
        let read = |yaml: &str| serde_norway::from_str::<Reach>(yaml).unwrap();
        assert_eq!(read("anywhere"), Reach::Anywhere);
        assert_eq!(read("null"), Reach::Ling);
        assert_eq!(read("\"\""), Reach::Ling);
        for reach in [Reach::Ling, Reach::Here, Reach::Anywhere] {
            let json = serde_json::to_value(reach).unwrap();
            assert_eq!(json, serde_json::json!(reach.word()));
            assert_eq!(serde_json::from_value::<Reach>(json).unwrap(), reach);
        }
    }

    /// The whole table: every reach, for every caller, out of an ordinary
    /// and a private app, with and without `pet` and `page_only`.
    #[test]
    fn who_is_offered_what() {
        use Caller::{Companion, Ling, Outside};
        let mut tool: SkillToolDef = serde_norway::from_str("name: T\ndescription: d\ncmd: echo\ntier: read\n").unwrap();
        // (reach, pet, page_only, private) → to Ling, to Yinyue, outside
        let n = Offer::Nobody;
        let (h, l, a) = (Offer::HerRead, Offer::Ling, Offer::Anywhere);
        for (reach, pet, page_only, private, to) in [
            (Reach::Ling, false, false, false, [l, n, n]),
            (Reach::Ling, false, false, true, [n, n, n]),
            (Reach::Ling, false, true, false, [n, n, n]),
            (Reach::Ling, false, true, true, [n, n, n]),
            (Reach::Ling, true, false, false, [l, h, n]),
            (Reach::Ling, true, false, true, [n, h, n]),
            (Reach::Ling, true, true, false, [n, h, n]),
            (Reach::Ling, true, true, true, [n, h, n]),
            (Reach::Here, false, false, false, [n, n, n]),
            (Reach::Here, false, false, true, [n, n, n]),
            (Reach::Here, false, true, false, [n, n, n]),
            (Reach::Here, false, true, true, [n, n, n]),
            (Reach::Here, true, false, false, [n, h, n]),
            (Reach::Here, true, false, true, [n, h, n]),
            (Reach::Here, true, true, false, [n, h, n]),
            (Reach::Here, true, true, true, [n, h, n]),
            (Reach::Anywhere, false, false, false, [a, a, a]),
            (Reach::Anywhere, false, false, true, [a, a, a]),
            (Reach::Anywhere, false, true, false, [n, n, n]),
            (Reach::Anywhere, false, true, true, [n, n, n]),
            (Reach::Anywhere, true, false, false, [a, a, a]),
            (Reach::Anywhere, true, false, true, [a, a, a]),
            (Reach::Anywhere, true, true, false, [n, h, n]),
            (Reach::Anywhere, true, true, true, [n, h, n]),
        ] {
            (tool.reach, tool.pet, tool.page_only) = (reach, pet, page_only);
            let got = [Ling, Companion, Outside].map(|who| Offer::to(&tool, private, who));
            assert_eq!(got, to, "{reach:?} pet={pet} page_only={page_only} private={private}");
        }
    }

    /// No one else reads a reach to decide who is offered an action.
    #[test]
    fn only_this_file_decides_by_a_reach() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.ends_with("skill/reach.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap();
                if ["Reach::Ling", "Reach::Here", "Reach::Anywhere"].iter().any(|w| code.contains(w)) {
                    found.push(path.display().to_string());
                }
            }
        }
        let mut found = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"), &mut found);
        assert!(found.is_empty(), "ask Offer::to instead: {found:?}");
    }
}
