//! The pattern or program operand of grep, rg, sed, awk, jq and `git grep`:
//! text, not a path (`grep -E '/a/b' src` searches for `/a/b`).
//!
//! Failing closed: a flag form not listed here that may carry the pattern
//! makes the whole command opaque, and every word is judged as a path as
//! before.

use super::classify::dequote;
use super::model::Token;

/// How a pattern program takes its pattern (or program) text. Flags not
/// listed are taken to be switches; a long one that is not listed and
/// stands right before the would-be pattern makes the segment opaque, as
/// it may take that word as its value.
///
/// A flag is listed as taking a value only when every implementation in
/// use takes one: a flag that is a switch somewhere (BSD `sed -l`, BSD
/// `grep --context`, gawk's `-i` under the one-true-awk) would make the
/// pattern its value and hide the file after it as the pattern
/// (`scripts/permission-flagcheck.sh` shows how each one reads them). For the
/// same reason BSD `sed -i ''` gets no special reading: GNU sed takes the
/// empty word as its script and the next word as a file.
struct PatternFlags {
    /// Flags whose next word is pattern text (`grep -e`).
    pattern: &'static [&'static str],
    /// Flags whose next word is a file holding the pattern (`grep -f`).
    file: &'static [&'static str],
    /// Short letters that start `pattern` or `file` flags: any other form
    /// of them (`-e/a`, `-rfp`) makes the segment opaque.
    letters: &'static str,
    /// Long names (`--regexp`) any abbreviation or `=` form of which makes
    /// the segment opaque.
    long: &'static [&'static str],
    /// Short letters that take a value: the rest of the cluster, else the
    /// next word (`-A 3`, `-A3`).
    value_letters: &'static str,
    /// Long flags whose next word is a value (`--glob '*.rs'`).
    value_long: &'static [&'static str],
    /// Long flags whose next two words are values (`jq --arg name v`).
    value_long2: &'static [&'static str],
    /// Flags after which no operand is a pattern (`rg --files`).
    no_pattern: &'static [&'static str],
}

const GREP: PatternFlags = PatternFlags {
    pattern: &["-e", "--regexp"],
    file: &["-f", "--file"],
    letters: "ef",
    long: &["regexp", "file"],
    value_letters: "ABCmdD",
    value_long: &[
        "--after-context",
        "--before-context",
        "--max-count",
        "--directories",
        "--devices",
        "--label",
        "--include",
        "--exclude",
        "--exclude-dir",
        "--exclude-from",
        "--binary-files",
    ],
    value_long2: &[],
    no_pattern: &[],
};

const RG: PatternFlags = PatternFlags {
    pattern: &["-e", "--regexp"],
    file: &["-f", "--file"],
    letters: "ef",
    long: &["regexp", "file"],
    value_letters: "ABCmgtTjMErd",
    value_long: &[
        "--glob",
        "--iglob",
        "--type",
        "--type-not",
        "--type-add",
        "--max-count",
        "--max-depth",
        "--pre",
        "--pre-glob",
        "--ignore-file",
        "--encoding",
        "--replace",
        "--context",
        "--after-context",
        "--before-context",
        "--threads",
        "--max-columns",
        "--max-filesize",
        "--sort",
        "--sortr",
        "--color",
        "--colors",
        "--engine",
        "--path-separator",
    ],
    value_long2: &[],
    no_pattern: &["--files", "--type-list"],
};

const SED: PatternFlags = PatternFlags {
    pattern: &["-e", "--expression"],
    file: &["-f", "--file"],
    letters: "ef",
    long: &["expression", "file"],
    value_letters: "",
    value_long: &[],
    value_long2: &[],
    no_pattern: &[],
};

const AWK: PatternFlags = PatternFlags {
    pattern: &["-e", "--source"],
    file: &["-f", "--file", "-E", "--exec"],
    letters: "efE",
    long: &["source", "file", "exec"],
    value_letters: "Fv",
    value_long: &[],
    value_long2: &[],
    no_pattern: &[],
};

const JQ: PatternFlags = PatternFlags {
    pattern: &[],
    file: &["-f", "--from-file"],
    letters: "f",
    long: &["from-file"],
    value_letters: "L",
    value_long: &["--indent"],
    value_long2: &["--arg", "--argjson", "--slurpfile", "--rawfile"],
    no_pattern: &[],
};

/// `git grep` (git 2.54, `scripts/permission-flagcheck.sh`): words after
/// the pattern are revisions or pathspecs, judged as paths; a `--` before
/// the pattern is skipped, one after it starts the pathspecs. Its long
/// options may be abbreviated: an unlisted one before the would-be pattern
/// makes the segment opaque, as it may take that word as its value.
const GIT_GREP: PatternFlags = PatternFlags {
    pattern: &["-e"],
    file: &["-f"],
    letters: "ef",
    long: &[],
    value_letters: "ABCm",
    value_long: &[
        "--after-context",
        "--before-context",
        "--context",
        "--max-count",
        "--threads",
        "--max-depth",
    ],
    value_long2: &[],
    no_pattern: &[],
};

fn pattern_flags(program: &str) -> Option<&'static PatternFlags> {
    match program {
        "grep" | "egrep" | "fgrep" => Some(&GREP),
        "rg" => Some(&RG),
        "sed" => Some(&SED),
        "awk" | "gawk" | "mawk" => Some(&AWK),
        "jq" => Some(&JQ),
        _ => None,
    }
}

/// For each token of `tokens`, whether it is pattern or program text of a
/// grep / rg / sed / awk / jq / `git grep` command rather than a possible
/// path.
pub(super) fn text_words(tokens: &[Token]) -> Vec<bool> {
    mark(tokens, |words| words.text)
}

/// For each token of `tokens`, whether it is the value of one of the same
/// programs' options (`grep -m 8`, `rg --glob '*.rs'`): never a folder the
/// search walks (`read_shell::segment_roots`). It may still name a file the
/// program reads (`--exclude-from`), so the path gate does not use it.
pub(super) fn option_values(tokens: &[Token]) -> Vec<bool> {
    mark(tokens, |words| words.values)
}

fn mark(tokens: &[Token], pick: fn(Words) -> Vec<usize>) -> Vec<bool> {
    let mut mask = vec![false; tokens.len()];
    let mut segment = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::Word(w) => segment.push((i, w.as_str())),
            Token::Op(_) => mark_segment(&std::mem::take(&mut segment), &mut mask, pick),
        }
    }
    mark_segment(&segment, &mut mask, pick);
    mask
}

fn mark_segment(segment: &[(usize, &str)], mask: &mut [bool], pick: fn(Words) -> Vec<usize>) {
    let Some(((_, program), args)) = segment.split_first() else {
        return;
    };
    let program = dequote(program);
    let found = match pattern_flags(&program) {
        Some(flags) => Some((flags, args)),
        None if program == "git" => git_grep_args(args).map(|rest| (&GIT_GREP, rest)),
        None => None,
    };
    let Some((flags, args)) = found else {
        return;
    };
    let words: Vec<&str> = args.iter().map(|(_, w)| *w).collect();
    for at in scan_words(flags, &words).map(pick).unwrap_or_default() {
        mask[args[at].0] = true;
    }
}

/// The words after `grep` in `git [-C <dir>]… grep …`. `None` for any
/// other git command, any other option before `grep`, or a `(` or `)`
/// word (`git grep` reads them as grouping, not as a pattern).
fn git_grep_args<'a>(args: &'a [(usize, &'a str)]) -> Option<&'a [(usize, &'a str)]> {
    let mut rest = args;
    while rest.first().is_some_and(|(_, w)| dequote(w) == "-C") {
        rest = rest.get(2..)?;
    }
    let ((_, sub), tail) = rest.split_first()?;
    if dequote(sub) != "grep" {
        return None;
    }
    let grouping = tail
        .iter()
        .any(|(_, w)| matches!(dequote(w).as_str(), "(" | ")"));
    (!grouping).then_some(tail)
}

/// What a pattern program's words are, by their index in its arguments.
struct Words {
    /// Pattern or program text.
    text: Vec<usize>,
    /// Values of its options.
    values: Vec<usize>,
}

/// Which of `args` are pattern text and which are option values; `None`
/// when a flag form is not understood, so neither is known.
fn scan_words(flags: &PatternFlags, args: &[&str]) -> Option<Words> {
    let mut scan = Scan::default();
    let mut i = 0;
    while i < args.len() {
        let raw = args[i];
        i += 1;
        if let Some(takes_next) = redirect(raw) {
            i += usize::from(takes_next);
            continue;
        }
        let w = dequote(raw);
        if scan.options_done || w == "-" || !w.starts_with('-') {
            scan.operand(i - 1)?;
            continue;
        }
        i += scan.flag(flags, &w, (i < args.len()).then_some(i))?;
    }
    let values = std::mem::take(&mut scan.values);
    Some(Words {
        text: scan.text(),
        values,
    })
}

/// What a pattern program's words said so far.
#[derive(Default)]
struct Scan {
    /// Words a pattern flag gave as text.
    explicit: Vec<usize>,
    /// A flag gave the pattern (or said there is none): no operand is text.
    given_by_flag: bool,
    /// The first operand: the pattern, unless a flag gave it.
    first_operand: Option<usize>,
    options_done: bool,
    /// The index right after an unlisted long flag, which may be its value.
    after_unknown_long: Option<usize>,
    /// Words a flag took as its value.
    values: Vec<usize>,
}

impl Scan {
    fn operand(&mut self, at: usize) -> Option<()> {
        if self.first_operand.is_none() {
            if self.after_unknown_long == Some(at) {
                return None;
            }
            self.first_operand = Some(at);
        }
        Some(())
    }

    /// Takes in flag `w`, followed by the word at `next`; how many
    /// following words it consumes, or `None` when it is not understood.
    fn flag(&mut self, flags: &PatternFlags, w: &str, next: Option<usize>) -> Option<usize> {
        if w == "--" {
            self.options_done = true;
            return Some(0);
        }
        if flags.pattern.contains(&w) {
            self.given_by_flag = true;
            self.explicit.extend(next);
            return Some(1);
        }
        if flags.file.contains(&w) || flags.no_pattern.contains(&w) {
            self.given_by_flag = true;
            return Some(usize::from(flags.file.contains(&w)));
        }
        if is_unclear_flag(flags, w) {
            return None;
        }
        let takes = if flags.value_long2.contains(&w) {
            2
        } else if flags.value_long.contains(&w) {
            1
        } else if w.starts_with("--") {
            self.after_unknown_long = next.filter(|_| !w.contains('='));
            0
        } else {
            usize::from(short_takes_next(flags, w))
        };
        if let Some(next) = next {
            self.values.extend(next..next + takes);
        }
        Some(takes)
    }

    fn text(self) -> Vec<usize> {
        if self.given_by_flag {
            return self.explicit;
        }
        self.first_operand.into_iter().collect()
    }
}

/// A short cluster whose value letter ends it, so its value is the next word.
fn short_takes_next(flags: &PatternFlags, w: &str) -> bool {
    let cluster = &w[1..];
    match cluster.find(|c| flags.value_letters.contains(c)) {
        Some(at) => at + 1 == cluster.len(),
        None => false,
    }
}

/// A flag that may carry or name a pattern in a form not listed: a short
/// cluster holding a pattern letter, or a long name's abbreviation or
/// `=` form.
fn is_unclear_flag(flags: &PatternFlags, w: &str) -> bool {
    if let Some(long) = w.strip_prefix("--") {
        let name = long.split('=').next().unwrap_or("");
        return !name.is_empty() && flags.long.iter().any(|l| l.starts_with(name));
    }
    let cluster = &w[1..];
    let value_at = cluster
        .find(|c| flags.value_letters.contains(c))
        .unwrap_or(cluster.len());
    cluster[..value_at]
        .chars()
        .any(|c| flags.letters.contains(c))
}

/// A redirect word: `Some(true)` when its target is the next word
/// (`>`, `2>>`), `Some(false)` when glued (`2>/x`), `None` when no redirect.
fn redirect(raw: &str) -> Option<bool> {
    let rest = raw.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&');
    if !rest.starts_with(['>', '<']) {
        return None;
    }
    Some(rest.trim_start_matches(['>', '<', '|', '&']).is_empty())
}
