//! The words a person is shown for the two answers a spoken reply may name
//! (`prompt::label_in_chinese`), held to what the page shows.

use super::*;
use std::path::Path;

/// The page's Chinese for `english`, read from its one table.
fn page_says(english: &str) -> Option<String> {
    let table = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/src/lib/strings-zh.ts");
    let text = std::fs::read_to_string(&table).expect("the page's string table");
    let key = format!("'{english}': '");
    let line = text.lines().map(str::trim).find(|l| l.starts_with(&key))?;
    Some(
        line.strip_prefix(&key)?
            .trim_end_matches(',')
            .trim_end_matches('\'')
            .to_string(),
    )
}

/// Lock: the engine's words and the page's are one pair. Change one and this
/// fails until the other follows; a label added to the table with no page
/// entry fails too.
#[test]
fn the_page_shows_what_the_table_says() {
    for label in [ALLOW, DENY] {
        let shown = label_in_chinese(label).expect("both answers have a Chinese form");
        assert_eq!(
            page_says(label).as_deref(),
            Some(shown),
            "{label}: the page and the table differ"
        );
    }
}

/// The table is the two answers every permission question the engine writes
/// ends in, and nothing a grant carries.
#[test]
fn only_the_two_answers_have_a_chinese_form() {
    assert_eq!(label_in_chinese(ALLOW), Some("允许"));
    assert_eq!(label_in_chinese(DENY), Some("拒绝"));
    for label in ["grant:all:admin", "grant:at:read:/p", "allow once", "Deny the request", ""] {
        assert_eq!(label_in_chinese(label), None, "{label}");
    }
}

/// Every permission question the engine writes offers the two answers by
/// the labels the table is keyed on.
#[test]
fn the_questions_offer_the_labels_the_table_is_keyed_on() {
    let dirs = ["/p".to_string()];
    let questions = [
        build_caller_question("Read", &PermissionMode::Read, "/p/f", &dirs),
        build_scoped_read_question("Read", &PermissionMode::Read, "/p/f", &dirs),
        build_outward_question("Bash", &PermissionMode::Admin, "/p"),
        build_rule_question("Bash", &PermissionMode::Admin, "/p"),
    ];
    for question in &questions {
        let labels: Vec<&str> = question.options.iter().map(|o| o.label.as_str()).collect();
        assert!(
            labels.contains(&ALLOW) && labels.contains(&DENY),
            "{labels:?}"
        );
    }
}

/// What a live voice may answer of a card (design § 11.1): a Deny always; an
/// allow of an action that destroys, leaves the machine, a rule asks before,
/// or one at admin, never; nor a grant at admin; a folder or a session grant
/// below admin may be. A question that is no permission is answered as said.
#[test]
fn an_allow_that_destroys_leaves_or_raises_is_a_tap() {
    let edit = PermissionMode::Edit;
    for once in [
        build_outward_question("Bash curl -X POST", &edit, "/p"),
        build_destroy_question("Bash rm -rf x", &edit, "/p"),
        build_rule_question("Edit settings", &edit, "/p"),
    ] {
        assert!(answer_is_a_tap(&once, ALLOW), "{once:?}");
        assert!(!answer_is_a_tap(&once, DENY));
    }
    // The person's path question: "Allow" grants its target, a folder row
    // may be a tap-free choice too; neither is at admin.
    let scoped = build_scoped_read_question("Read", &edit, "/p/f", &["/p".into(), "/p/f".into()]);
    assert!(!answer_is_a_tap(&scoped, ALLOW));
    let grants = build_exceeds_ceiling_question("Write notes.md", &edit, "/p/notes.md", &["/p".into()]);
    assert!(!answer_is_a_tap(&grants, &grant_at_label(&edit, "/p")));
    assert!(!answer_is_a_tap(&grants, "grant:all:edit"));
    assert!(answer_is_a_tap(&grants, "grant:all:admin"));
    assert!(!answer_is_a_tap(&grants, DENY));
    let admin = build_exceeds_ceiling_question("Bash sudo x", &PermissionMode::Admin, "/p", &["/p".into()]);
    assert!(answer_is_a_tap(&admin, &grant_at_label(&PermissionMode::Admin, "/p")));
    assert!(!answer_is_a_tap(&admin, DENY));
    let mut plain = build_outward_question("Which color?", &edit, "/p");
    plain.permission = None;
    assert!(!answer_is_a_tap(&plain, ALLOW));
    // The mark is kept in process only: what the page is sent has none.
    let sent = serde_json::to_value(build_destroy_question("Bash rm x", &edit, "/p")).unwrap();
    assert!(sent["permission"].get("once").is_none(), "{sent}");
}

/// A plain yes said aloud is the narrowest choice offered: never a wider
/// folder, every folder or admin, and nothing where every allow is a tap.
#[test]
fn a_plain_yes_is_the_narrowest_choice() {
    let read = PermissionMode::Read;
    let said = |q: &crate::engine::tools::AskUserQuestion| plain_yes(q).map(|o| o.label.clone());
    let folders = ["/Users".to_string(), "/Users/x/Desktop".into(), "/Users/x".into()];
    let grants = build_exceeds_ceiling_question("Bash ls", &read, "/Users/x/Desktop", &folders);
    assert_eq!(said(&grants), Some(grant_at_label(&read, "/Users/x/Desktop")));
    let everywhere = build_exceeds_ceiling_question("Bash ls", &read, "/dev", &[]);
    assert_eq!(said(&everywhere), None, "a plain yes never opens every folder");
    let scoped = build_scoped_read_question("Read", &read, "/p/f", &["/p".into()]);
    assert_eq!(said(&scoped).as_deref(), Some(ALLOW));
    for tap in [
        build_outward_question("Bash curl", &PermissionMode::Edit, "/p"),
        build_destroy_question("Bash rm", &PermissionMode::Edit, "/p"),
        build_exceeds_ceiling_question("Bash sudo", &PermissionMode::Admin, "/p", &["/p".into()]),
    ] {
        assert_eq!(said(&tap), None, "{tap:?}");
    }
    let mut question = scoped;
    question.permission = None;
    assert_eq!(said(&question), None, "no permission: answered as said");
}
