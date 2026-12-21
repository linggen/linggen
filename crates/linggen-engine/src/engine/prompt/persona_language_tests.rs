//! A lock on the language of the persona texts (`agents/*.md`,
//! `agents/places/*.md`, `agents/shared/*.md`).
//!
//! Ling and Yinyue read these English texts as their own knowledge, and an
//! English reader gets back what they hold. A story name left in Chinese
//! (银月, 灵境, 九鼎录, 黑松岭 …) comes out as characters that reader cannot
//! read: say Yinyue, Lingjing, The Nine Cauldrons, Black Pine Ridge.
//!
//! Chinese stays only where the text is explicitly about Chinese: a line that
//! quotes Chinese in 「…」, a `（中文）` example line, a `backticked` token
//! (an @-mention), or a line that says "Chinese" (a note for the agent about
//! what to say in Chinese) — and even there the story's names are refused.
//! The same rule is run over the phone's copies of these files by
//! linggen-mobile's `test/persona_language_test.dart`, and over
//! linggensite's `public/guide.md` by `tests/guideEnglish.test.mts`.

use std::path::Path;

/// The story's names that have an English form; refused in every line.
const STORY_NAMES: [&str; 8] = ["银月", "灵境", "灵语", "九鼎录", "黑松岭", "青丘", "妖王", "狐妖"];

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{303f}' | '\u{3400}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

/// `text` without the spans that are Chinese on purpose: 「…」 and `…`.
fn without_quoted_chinese(text: &str) -> String {
    let mut out = String::new();
    let mut closing: Option<char> = None;
    for c in text.chars() {
        match (closing, c) {
            (None, '「') => closing = Some('」'),
            (None, '`') => closing = Some('`'),
            (Some(end), c) if c == end => closing = None,
            (Some(_), _) => {}
            (None, c) => out.push(c),
        }
    }
    out
}

/// The lines of a persona text that hold Chinese where the person's language
/// should be, each as `line N: text`.
fn chinese_where_it_should_not_be(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (i, line) in text.lines().enumerate() {
        // The `aliases:` of an agent are the words a person types to name her.
        if line.starts_with("aliases:") || line.starts_with("> ✓ （中文）") {
            continue;
        }
        let rest = without_quoted_chinese(line);
        if !rest.chars().any(is_cjk) {
            continue;
        }
        let names_a_story_name = STORY_NAMES.iter().any(|n| rest.contains(n));
        if names_a_story_name || !line.contains("Chinese") {
            found.push(format!("line {}: {}", i + 1, line.trim()));
        }
    }
    found
}

fn persona_files() -> Vec<std::path::PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../agents");
    let mut files = Vec::new();
    for dir in [root.clone(), root.join("places"), root.join("shared")] {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "md") {
                files.push(path);
            }
        }
    }
    assert!(files.len() >= 10, "found only {files:?}");
    files
}

#[test]
fn the_persona_texts_hold_no_chinese_where_the_persons_language_belongs() {
    let mut found = Vec::new();
    for path in persona_files() {
        let text = std::fs::read_to_string(&path).unwrap();
        for line in chinese_where_it_should_not_be(&text) {
            found.push(format!("{}: {line}", path.display()));
        }
    }
    assert!(found.is_empty(), "Chinese in an English persona text:\n{}", found.join("\n"));
}

#[test]
fn the_rule_lets_explicit_chinese_through_and_stops_a_story_name() {
    let fine = [
        "aliases: [\"银月\"]",
        "> ✓ （中文）\"本王乃青丘之主……银月。\"",
        "In Chinese: 「我是 Ling，住在你的 Linggen 里」 Never call yourself an engine.",
        "(`@Yinyue` or `@银月` brings her)",
        "In Chinese you call yourself 本王, never 我.",
        "Plain English, nothing else.",
    ];
    for line in fine {
        assert!(chinese_where_it_should_not_be(line).is_empty(), "{line}");
    }
    let refused = [
        "Yinyue is the companion — 银月, the proud fox",
        "the fox 妖王 of Qingqiu, from the story 《九鼎录》",
        "In Chinese she is 银月, in English Yinyue.",
        "Tell them about 灵境 in a line.",
    ];
    for line in refused {
        assert_eq!(chinese_where_it_should_not_be(line).len(), 1, "{line}");
    }
}
