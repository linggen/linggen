//! What a fact about the person can be for: the one list (`uses.json`).
//! A row's `uses` holds ids from it, the dream picks from it, and a search
//! compares a question with its words (`doc/memory-spec.md` § "It must come
//! back"). To add a use, add an entry with the day it was added: facts filled
//! before that day are handed to the dream once more
//! (`ops::cues`).

use chrono::{NaiveDate, NaiveTime};
use serde::Deserialize;
use std::sync::LazyLock;

/// One use. `en` and `zh` are its words; `what` says which facts belong.
#[derive(Debug, Deserialize)]
pub struct Use {
    /// Stored in rows: never renamed, never given to another use.
    pub id: String,
    pub group: String,
    pub en: String,
    pub zh: String,
    pub what: String,
    /// The day it joined the list.
    pub since: NaiveDate,
}

impl Use {
    /// The words a question is compared with.
    pub fn words(&self) -> String {
        format!("{} · {}", self.en, self.zh)
    }

    /// The line the dream reads.
    pub fn line(&self) -> String {
        format!("{} — {} ({}): {}", self.id, self.en, self.zh, self.what)
    }
}

static USES: LazyLock<Vec<Use>> =
    LazyLock::new(|| serde_json::from_str(include_str!("uses.json")).expect("uses.json parses"));

/// Every use, in the list's order.
pub fn all() -> &'static [Use] {
    &USES
}

/// The use a caller named, by its id in any case, or by its own words.
pub fn find(named: &str) -> Option<&'static Use> {
    let named = named.trim().to_lowercase().replace([' ', '-'], "_");
    let same = |word: &str| word.trim().to_lowercase().replace([' ', '-'], "_") == named;
    USES.iter().find(|u| same(&u.id)).or_else(|| {
        USES.iter()
            .find(|u| u.en.split(',').any(same) || u.zh.split(' ').any(same) || same(&u.en))
    })
}

/// When the newest use joined: a row filled before it has not been judged
/// against the whole list.
pub fn newest() -> chrono::DateTime<chrono::Utc> {
    let day = USES
        .iter()
        .map(|u| u.since)
        .max()
        .expect("the list is not empty");
    day.and_time(NaiveTime::MIN).and_utc()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_use_is_whole_and_named_once() {
        let mut ids: Vec<_> = all().iter().map(|u| u.id.as_str()).collect();
        assert!(ids.len() >= 50, "{}", ids.len());
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all().len());
        for u in all() {
            assert!(
                u.id.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{}",
                u.id
            );
            assert!(
                ![&u.group, &u.en, &u.zh, &u.what]
                    .iter()
                    .any(|s| s.trim().is_empty()),
                "{}",
                u.id
            );
            assert_eq!(find(&u.id).unwrap().id, u.id);
        }
    }

    #[test]
    fn a_use_is_found_by_its_words_and_an_unknown_one_is_not() {
        assert_eq!(find("Taxes").unwrap().id, "taxes");
        assert_eq!(find("报税").unwrap().id, "taxes");
        assert_eq!(find("eating out").unwrap().id, "eating_out");
        assert!(find("astrology").is_none());
    }
}
