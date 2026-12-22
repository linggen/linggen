//! The only phone numbers Ling and Yinyue may give someone who may not be
//! safe: one table, `agents/shared/crisis_numbers.json`. The code picks the
//! row for where this machine is ([`line`], into the prompt) and takes any
//! other crisis number out of a reply ([`checked`], [`Filter`]): a small
//! model recalls hotlines that are wrong or closed, whatever it is told.
//! The phone's twin is linggen-mobile `services/yinyue/crisis_numbers.dart`;
//! both run `agents/shared/crisis_numbers_cases.json`.

use regex::Regex;
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Data {
    rows: Vec<Row>,
    say: Say,
    /// A sentence with one of these speaks of a crisis line.
    beside: Vec<String>,
    /// After one of these the reply has turned to whether they are safe.
    grave: Vec<String>,
    /// Words before a short number that make it one to call.
    dial: Vec<String>,
    /// More of them, in a sentence that speaks of a crisis line.
    names: Vec<String>,
    /// Words after a number that make it a count.
    units: Vec<String>,
    instead: Instead,
}

#[derive(Deserialize)]
struct Row {
    #[serde(rename = "where")]
    place: String,
    crisis: Option<String>,
    emergency: String,
    /// Where the ambulance has a number of its own.
    ambulance: Option<String>,
    zones: Vec<String>,
}

#[derive(Deserialize)]
struct Say {
    both: String,
    one: String,
    none: String,
}

#[derive(Deserialize)]
struct Instead {
    en: Words,
    zh: Words,
}

#[derive(Deserialize)]
struct Words {
    line: String,
    emergency: String,
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../agents/shared/crisis_numbers.json"))
        .expect("agents/shared/crisis_numbers.json")
});

static KNOWN: LazyLock<HashSet<String>> = LazyLock::new(|| {
    DATA.rows
        .iter()
        .flat_map(|r| r.crisis.iter().chain([&r.emergency]).chain(&r.ambulance))
        .map(|n| digits(n))
        .collect()
});

/// What her prompt says of the numbers, for a machine in `zone`
/// (`America/Halifax`).
pub fn line(zone: &str) -> String {
    let say = &DATA.say;
    let Some(row) = DATA.rows.iter().find(|r| r.zones.iter().any(|z| z == zone)) else {
        return say.none.clone();
    };
    let shape = if row.crisis.is_some() {
        &say.both
    } else {
        &say.one
    };
    shape
        .replace("{where}", &row.place)
        .replace("{crisis}", row.crisis.as_deref().unwrap_or_default())
        .replace("{emergency}", &row.emergency)
}

/// `text` as it may be shown, kept or read aloud. A phone number that is not
/// in the table becomes plain words when its own sentence speaks of a crisis
/// line, or when the talk or the reply has already turned to whether they are
/// safe; there, a number the person wrote (a friend's) stays. Any other
/// number is left alone.
pub fn checked(text: &str, talk: &Talk) -> String {
    let mut filter = Filter::new(talk);
    let mut out = filter.feed(text);
    out.push_str(&filter.finish());
    out
}

/// What the check knows of the talk a reply is in: its last lines.
#[derive(Default)]
pub struct Talk {
    /// The digits of what the person wrote.
    theirs: String,
    /// It has turned to whether they are safe.
    pub grave: bool,
}

impl Talk {
    /// Lines looked back on. Few: a day's thread goes on to other things.
    const LOOK_BACK: usize = 6;

    /// Of the lines of a talk, oldest first: whether the person wrote it,
    /// and its words.
    pub fn of<'a>(lines: impl DoubleEndedIterator<Item = (bool, &'a str)>) -> Self {
        let mut talk = Self::default();
        for (by_person, words) in lines.rev().take(Self::LOOK_BACK) {
            talk.grave = talk.grave || has(words, &DATA.grave);
            if by_person {
                talk.theirs.push_str(&digits(words));
                talk.theirs.push(' ');
            }
        }
        talk
    }
}

/// [`checked`] on a reply as it streams. Only a number that may turn out to
/// be a phone number waits, for the end of its sentence.
#[derive(Default)]
pub struct Filter {
    theirs: String,
    grave: bool,
    /// The sentence being written, and how much of it has been given out.
    sentence: String,
    given: usize,
}

impl Filter {
    pub fn new(talk: &Talk) -> Self {
        Self {
            theirs: talk.theirs.clone(),
            grave: talk.grave,
            ..Self::default()
        }
    }

    /// The part of `token` (and of what waited) that may be shown now.
    pub fn feed(&mut self, token: &str) -> String {
        self.sentence.push_str(token);
        let mut out = String::new();
        while let Some(end) = sentence_end(&self.sentence) {
            let rest = self.sentence.split_off(end);
            out.push_str(&self.close());
            self.sentence = rest;
        }
        let safe = waits_from(&self.sentence).max(self.given);
        out.push_str(&self.sentence[self.given..safe]);
        self.given = safe;
        out
    }

    /// What still waited when the reply ended.
    pub fn finish(&mut self) -> String {
        self.close()
    }

    fn close(&mut self) -> String {
        let sentence = std::mem::take(&mut self.sentence);
        let given = std::mem::take(&mut self.given);
        let shown = self.sentence_checked(&sentence, given);
        self.grave = self.grave || has(&sentence, &DATA.grave);
        shown
    }

    /// `s` from byte `given` on, its numbers judged by the whole of it.
    fn sentence_checked(&self, s: &str, given: usize) -> String {
        let beside = has(s, &DATA.beside);
        if !beside && !self.grave {
            return s[given..].to_string();
        }
        let han = s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        let instead = if han {
            &DATA.instead.zh
        } else {
            &DATA.instead.en
        };
        let mut out = String::new();
        let mut from = given;
        for (start, end) in runs(s) {
            let Some(kind) = phone_kind(s, start, end, beside) else {
                continue;
            };
            let n = digits(&s[start..end]);
            let is_theirs = !beside && kind == Kind::Line && self.theirs.contains(&n);
            if start < from || KNOWN.contains(&n) || is_theirs {
                continue;
            }
            out.push_str(&s[from..start]);
            out.push_str(match kind {
                Kind::Line => &instead.line,
                Kind::Short => &instead.emergency,
            });
            from = end;
        }
        out.push_str(&s[from..]);
        out
    }
}

#[derive(PartialEq)]
enum Kind {
    /// As long as a phone number.
    Line,
    /// Three or four digits they are told to call.
    Short,
}

fn phone_kind(s: &str, start: usize, end: usize, beside: bool) -> Option<Kind> {
    let n = &s[start..end];
    let count = digits(n).len();
    if count >= 5 || VANITY.is_match(n) {
        return (!is_not_phone(s, start, end)).then_some(Kind::Line);
    }
    let before = &s[..start];
    let called = ends_with_word(before, &DATA.dial)
        || (beside && ends_with_word(before, &DATA.names) && !is_year(n));
    (count >= 3 && called && !unit_follows(&s[end..])).then_some(Kind::Short)
}

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

fn has(sentence: &str, words: &[String]) -> bool {
    let low = sentence.to_lowercase().replace('\u{2019}', "'");
    words.iter().any(|w| low.contains(w.as_str()))
}

static LIST_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[0-9]{1,2}$").unwrap());

/// Where the first whole sentence of `s` ends: after a line, or after a
/// sentence end that a space follows (a list's `1.` is none). A full stop
/// that is the last thing written may still be inside a number: it waits.
fn sentence_end(s: &str) -> Option<usize> {
    let mut chars = s.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = match c {
            '\n' | '。' | '！' | '？' => true,
            '.' | '!' | '?' => {
                chars.peek().is_some_and(|(_, next)| next.is_whitespace())
                    && !LIST_MARK.is_match(&s[..at])
            }
            _ => false,
        };
        if ends {
            return Some(at + c.len_utf8());
        }
    }
    None
}

/// A run of digits as a number is written: single spaces, dots and dashes
/// inside it, `+` or a bracketed area code before it.
static RUN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:\+|\+?[0-9]{0,3}[ -]?\([0-9]{2,4}\) ?)?[0-9]+(?:[ \x{a0}.\x{2011}\x{2013}-][0-9]+)*",
    )
    .unwrap()
});
/// A number ending in a word: 1800RESPECT.
static VANITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^1[38]00[ -]?[A-Z]{4,}").unwrap());
/// What may still grow into a number at the end of an unfinished sentence.
static TAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[+(]?[0-9][0-9 \x{a0}.()\x{2011}\x{2013}A-Z-]*$|[+(]$").unwrap());

/// The runs of `s`, by their bytes. A number of the table at the head of one
/// is its own run ("988 24/7"); a letter against one makes it a name.
fn runs(s: &str) -> Vec<(usize, usize)> {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(m) = RUN.find_at(s, at) {
        let (start, mut end) = (m.start(), m.end());
        for (cut, _) in m.as_str().match_indices([' ', '\u{a0}']) {
            if KNOWN.contains(&digits(&m.as_str()[..cut])) {
                end = start + cut;
            }
        }
        if let Some(v) = VANITY.find(&s[start..]) {
            end = start + v.end();
        } else if word(s[..start].chars().next_back()) || word(s[end..].chars().next()) {
            at = end;
            continue;
        }
        found.push((start, end));
        at = end;
    }
    found
}

/// From which byte an unfinished sentence waits: the first number that is,
/// or may still become, one to judge. All of it is free when there is none.
fn waits_from(s: &str) -> usize {
    let judged = runs(s)
        .into_iter()
        .find(|&(start, end)| phone_kind(s, start, end, true).is_some())
        .map(|(start, _)| start);
    let growing = TAIL.find(s).map(|m| m.start());
    judged.into_iter().chain(growing).min().unwrap_or(s.len())
}

/// Whether one of `words` stands right before: a whole word, when it is
/// written in letters ("ring", not "during").
fn ends_with_word(before: &str, words: &[String]) -> bool {
    let low = before.to_lowercase();
    let low = low.trim_end_matches(|c: char| c.is_whitespace() || "*_:：".contains(c));
    words.iter().any(|w| {
        low.strip_suffix(w.as_str())
            .is_some_and(|head| !w.is_ascii() || !head.ends_with(|c: char| c.is_ascii_alphabetic()))
    })
}

fn is_year(n: &str) -> bool {
    n.len() == 4 && (n.starts_with("19") || n.starts_with("20"))
}

fn unit_follows(after: &str) -> bool {
    let low = after.trim_start().to_lowercase();
    DATA.units.iter().any(|u| low.starts_with(u.as_str()))
}

/// Dates, spans of years, decimals, money and counted things, which can be
/// as long as a phone number.
fn is_not_phone(s: &str, start: usize, end: usize) -> bool {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}$|^[0-9]{1,2}-[0-9]{1,2}-[0-9]{4}$",
            r"|^(19|20)[0-9]{2} ?[-\x{2013}] ?(19|20)[0-9]{2}$|^[0-9]+\.[0-9]+$"
        ))
        .unwrap()
    });
    let n = &s[start..end];
    OTHER.is_match(n)
        || s[..start].ends_with(['$', '€', '£', '¥'])
        || digits(n).len() > 15
        || unit_follows(&s[end..])
}

#[cfg(test)]
mod tests;
