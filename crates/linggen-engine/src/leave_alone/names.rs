//! Whether a text goes by a name. The phone has the same rules in its own code
//! (`linggen-mobile` `lib/services/yinyue/bring_up.dart`); both are held to
//! `leave_alone_cases.json`.

/// Beside the words of grammar (`empty_words.json`), words that are in any
/// talk and so name no matter.
pub(super) const IN_ANY_TALK: [&str; 8] = [
    "today",
    "tomorrow",
    "今天",
    "明天",
    "事情",
    "这件事",
    "thing",
    "day",
];

fn is_han(text: &str) -> bool {
    text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Characters as the phone counts them (UTF-16).
pub(super) fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The names in `words` that can be looked for: lowercase, without the ones
/// too short or in any sentence.
pub(super) fn usable<'a>(words: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for word in words {
        let word = word.trim().to_lowercase();
        let least = if is_han(&word) { 2 } else { 3 };
        let empty =
            ling_mem::memory::hybrid::is_empty_word(&word) || IN_ANY_TALK.contains(&word.as_str());
        if length(&word) >= least && !empty && !kept.contains(&word) {
            kept.push(word);
        }
    }
    kept
}

/// Whether `text` goes by one of `words`: a Chinese one is found anywhere,
/// one in letters as a whole word, or its plural.
pub(super) fn named<'a>(words: impl IntoIterator<Item = &'a str>, text: &str) -> bool {
    let text = text.to_lowercase();
    usable(words).iter().any(|word| {
        if is_han(word) {
            text.contains(word.as_str())
        } else {
            has_whole_word(&text, word)
        }
    })
}

/// `word`, `words` or `wordes` in `text`, with no letter or digit against it.
fn has_whole_word(text: &str, word: &str) -> bool {
    let part_of_a_word =
        |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    text.char_indices().any(|(at, _)| {
        let Some(after) = text[at..].strip_prefix(word) else {
            return false;
        };
        !part_of_a_word(text[..at].chars().next_back())
            && ["", "s", "es"]
                .iter()
                .filter_map(|plural| after.strip_prefix(plural))
                .any(|rest| !part_of_a_word(rest.chars().next()))
    })
}

/// The names in a topic given with none: the whole of it, and each word of
/// one in letters.
pub(super) fn names_in(topic: &str) -> Vec<String> {
    let whole = std::iter::once(topic);
    if is_han(topic) {
        return usable(whole);
    }
    let part_of_a_word = |c: char| c.is_ascii_alphanumeric() || c == '\'';
    usable(whole.chain(topic.split(|c| !part_of_a_word(c))))
}
