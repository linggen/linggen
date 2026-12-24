//! What a line of theirs says about leaving a matter alone: that they ask for
//! it, or that it may be talked about again. THE place on this Mac that
//! answers "was this asked for" ([`asked`]) and "may this be lifted"
//! ([`openings`], with the names `List::opened_by` finds in them): a model
//! may think what it likes, only their own words keep or lift.
//!
//! The patterns are data both devices read (`leave_alone_words.json`; the
//! phone's reader is `linggen-mobile` `lib/services/yinyue/leave_words.dart`)
//! and `leave_alone_cases.json` holds both readers to the same answers. In
//! doubt nothing is lifted: a question, a condition, a quote, someone else's
//! word for it, a line too long to be plain.

use super::names::length;
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

/// How many of their newest lines are looked at for the asking: a voice's
/// words come in pieces, and her side beside a talk reads them a little late.
const ALOUD_LINES: usize = 3;

#[derive(Deserialize)]
struct Written {
    longest_line: usize,
    sigh: String,
    refuses: Vec<String>,
    lift: WrittenLift,
}

#[derive(Deserialize)]
struct WrittenLift {
    maybe: Vec<String>,
    says: Vec<String>,
    no_need: Vec<String>,
    aside: Vec<String>,
    not: Vec<String>,
    unsure: Vec<String>,
    bare: Vec<String>,
}

struct Words {
    longest_line: usize,
    sigh: Regex,
    refuses: Regex,
    maybe: Regex,
    says: Regex,
    no_need: Regex,
    aside: Regex,
    not: Regex,
    unsure: Regex,
    bare: Regex,
}

static WORDS: LazyLock<Words> = LazyLock::new(|| {
    let w: Written = serde_json::from_str(include_str!("leave_alone_words.json"))
        .expect("leave_alone_words.json parses");
    let any = |of: &[String]| Regex::new(&of.join("|")).expect("a pattern");
    Words {
        longest_line: w.longest_line,
        sigh: any(&[w.sigh]),
        refuses: any(&w.refuses),
        maybe: any(&w.lift.maybe),
        says: any(&w.lift.says),
        no_need: any(&w.lift.no_need),
        aside: any(&w.lift.aside),
        not: any(&w.lift.not),
        unsure: any(&w.lift.unsure),
        bare: any(&w.lift.bare),
    }
});

/// A line as the patterns are written: lowercase, a phone's curly
/// apostrophes straight.
fn plain(line: &str) -> String {
    line.trim()
        .replace(['\u{2018}', '\u{2019}'], "'")
        .to_lowercase()
}

/// Whether a line of theirs says not to talk of a thing: it names the thing
/// and does not raise it.
pub(super) fn refuses(line: &str) -> bool {
    let line = plain(line);
    WORDS.refuses.is_match(&line) && !is_sigh(&line)
}

/// 「别提了，今天堵了两个小时」: a sigh that goes on to tell, not a wish to be
/// left alone.
fn is_sigh(line: &str) -> bool {
    WORDS
        .sigh
        .captures(line)
        .is_some_and(|c| length(&c[1]) >= 4 && !WORDS.refuses.is_match(&c[1]))
}

/// Whether they asked for a thing to be left alone just now: `lines` are
/// their own of late, oldest first. The newest one says so; of lines said
/// `aloud`, one of the last few, with no opening after it.
pub(super) fn asked(lines: &[String], aloud: bool) -> bool {
    let newest = lines.iter().rev().take(if aloud { ALOUD_LINES } else { 1 });
    for line in newest {
        if !openings(line).is_empty() {
            return false;
        }
        if length(line) <= WORDS.longest_line && refuses(line) {
            return true;
        }
    }
    false
}

/// Whether `line` may be about lifting something, plainly or not: what a
/// prompt is told on, never what lifts.
pub(super) fn may_open(line: &str) -> bool {
    let line = plain(line);
    length(&line) <= WORDS.longest_line && WORDS.maybe.is_match(&line)
}

/// One plain saying in a line that a matter may be talked about again.
pub(super) struct Opening {
    /// The part that says so. What it names is what is open.
    pub(super) clause: String,
    /// It names nothing itself (「可以提了」, "you can bring it up again"):
    /// what is meant stands in its sentence, or in the line.
    pub(super) bare: bool,
    pub(super) sentence: String,
    pub(super) line: String,
}

/// Every plain "it may be talked about again" in `line`.
pub(super) fn openings(line: &str) -> Vec<Opening> {
    let line = plain(line);
    if length(&line) > WORDS.longest_line || line.contains('\n') {
        return Vec::new();
    }
    let mut found = Vec::new();
    for sentence in line.split_inclusive(ENDS_A_SENTENCE) {
        let asks = sentence.contains(['?', '？']);
        let sentence = sentence.trim_matches(|c: char| ENDS_A_SENTENCE.contains(&c) || c == ' ');
        if asks
            || WORDS
                .unsure
                .is_match(&WORDS.aside.replace_all(sentence, ""))
        {
            continue;
        }
        let clauses = sentence.split(['，', ',']).map(str::trim);
        found.extend(clauses.filter(|c| opens(c)).map(|clause| Opening {
            clause: clause.to_string(),
            bare: WORDS.bare.is_match(clause),
            sentence: sentence.to_string(),
            line: line.clone(),
        }));
    }
    found
}

const ENDS_A_SENTENCE: [char; 9] = ['。', '！', '!', '？', '?', '；', ';', '…', '.'];

fn opens(clause: &str) -> bool {
    let said = WORDS.aside.replace_all(clause, "");
    WORDS.no_need.is_match(clause) || (WORDS.says.is_match(&said) && !WORDS.not.is_match(&said))
}
