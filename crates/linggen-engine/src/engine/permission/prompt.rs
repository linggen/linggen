//! Permission prompt construction and answer parsing.
//!
//! These build/parse the AskUser widget shown to the user when a tool call
//! exceeds the session ceiling. Pure functions — no I/O, no state.

use crate::engine::render::normalize_tool_path_arg;
use crate::engine::tools::{
    AskUserAnswer, AskUserOption, AskUserQuestion, DirectoryPermissionMetadata,
};
use std::path::Path;

use super::model::PermissionAction;
use super::model::{OnceAsk, PermissionMode};

pub fn permission_target_summary(tool: &str, args: &serde_json::Value, cwd: &Path) -> String {
    match tool {
        "Write" | "Edit" => {
            normalize_tool_path_arg(cwd, args).unwrap_or_else(|| "<unknown file>".to_string())
        }
        "Bash" => args
            .get("cmd")
            .or_else(|| args.get("command"))
            .and_then(|v| v.as_str())
            .map(|cmd| truncate_for_prompt(cmd, 80))
            .unwrap_or_else(|| "<unknown command>".to_string()),
        "Patch" => args
            .get("diff")
            .or_else(|| args.get("patch"))
            .and_then(|v| v.as_str())
            .and_then(|diff| {
                diff.lines().find_map(|line| {
                    line.strip_prefix("+++ b/")
                        .or_else(|| line.strip_prefix("+++ "))
                        .map(|s| s.to_string())
                })
            })
            .unwrap_or_else(|| "<patch>".to_string()),
        "WebFetch" => args
            .get("url")
            .and_then(|v| v.as_str())
            .map(|url| truncate_for_prompt(url, 120))
            .unwrap_or_else(|| "<unknown URL>".to_string()),
        "WebSearch" | "ImageSearch" | "VideoSearch" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| truncate_for_prompt(q, 120))
            .unwrap_or_else(|| "<unknown query>".to_string()),
        _ => skill_tool_summary(args).unwrap_or_else(|| tool.to_string()),
    }
}

fn skill_tool_summary(args: &serde_json::Value) -> Option<String> {
    for key in &["query", "content", "id", "endpoint", "path", "url"] {
        if let Some(v) = args.get(*key).and_then(|v| v.as_str()) {
            if !v.is_empty() {
                return Some(truncate_for_prompt(v, 120));
            }
        }
    }
    None
}

/// `s` cut to `max` bytes with `...`, never inside a character (a byte
/// cut through a CJK character panics).
fn truncate_for_prompt(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max.saturating_sub(3);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// Build AskUser question for an ExceedsCeiling prompt.
pub fn build_exceeds_ceiling_question(
    tool_summary: &str,
    target_mode: &PermissionMode,
    path: &str,
    directories: &[String],
) -> AskUserQuestion {
    AskUserQuestion {
        question: tool_summary.to_string(),
        header: "Permission".to_string(),
        permission: Some(DirectoryPermissionMetadata {
            path: super::model::display_path(std::path::Path::new(path)),
            mode: *target_mode,
            once: None,
            allow_grants: None,
        }),
        options: {
            // One button per directory, broadest first, so the repo root is a
            // single click. Then the same level everywhere, admin everywhere
            // when this ask is below admin, and Deny.
            let mut options = Vec::new();
            for dir in directories {
                options.push(AskUserOption {
                    label: format!("grant:at:{target_mode}:{dir}"),
                    description: Some(format!(
                        "{} and its children — {target_mode} for this session",
                        super::model::display_path(std::path::Path::new(dir))
                    )),
                    preview: None,
                });
            }
            options.push(AskUserOption {
                label: format!("grant:all:{target_mode}"),
                description: Some(format!(
                    "All directories; replaces existing directory grants — {target_mode} for this session"
                )),
                preview: None,
            });
            if *target_mode != PermissionMode::Admin {
                options.push(AskUserOption {
                    label: "grant:all:admin".into(),
                    description: Some(
                        "Full Access: all directories at admin, no more asks; replaces existing directory grants — for this session"
                            .into(),
                    ),
                    preview: None,
                });
            }
            options.push(AskUserOption {
                label: DENY.into(),
                description: Some("Block this action".into()),
                preview: None,
            });
            options
        },
        multi_select: false,
    }
}

/// Drop the grant rows above a turn's ceiling from a card: an answer from a
/// device below admin never writes a grant beyond its own level ("admin
/// everywhere" above all). An answer is taken only among the options
/// offered, so what is not offered is not granted.
pub fn without_grants_above(question: &mut AskUserQuestion, ceiling: Option<PermissionMode>) {
    let Some(ceiling) = ceiling else { return };
    question.options.retain(|option| {
        let mode = option.label.strip_prefix("grant:").and_then(|rest| rest.split(':').nth(1));
        mode.and_then(PermissionMode::parse).is_none_or(|mode| mode <= ceiling)
    });
}

/// The option that lets the action through: "Allow". What it covers is
/// decided in one place, [`parse_permission_answer`]: on the person's path
/// question ([`build_scoped_read_question`]) the target for the rest of the
/// session; on every other question that offers it (an outward, destroying or
/// rule question, a caller's question) this one action only.
pub const ALLOW: &str = "Allow";

/// The option that blocks the action.
pub const DENY: &str = "Deny";

/// The Chinese for the two permission answers the engine writes — the words
/// the page shows for them (`ui/src/lib/strings-zh.ts`, the page's one table;
/// its two entries must read the same — `the_page_shows_what_the_table_says`).
/// A spoken answer may be said in either form
/// (`tools::builtin::answer_prompt::relay_heard`), whatever language the page
/// is in: a person who speaks Chinese says 拒绝 to an English page too, and
/// the words mean one thing. Nothing else is here: a label that is not one of
/// these two is only ever said as it is written.
const SAID_IN_CHINESE: [(&str, &str); 2] = [(ALLOW, "允许"), (DENY, "拒绝")];

/// The Chinese form of `label`; `None` when it has none.
pub fn label_in_chinese(label: &str) -> Option<&'static str> {
    SAID_IN_CHINESE.iter().find(|(english, _)| *english == label).map(|(_, chinese)| *chinese)
}

/// The option label that grants `path` at `mode` for the session.
pub fn grant_at_label(mode: &PermissionMode, path: &str) -> String {
    format!("grant:at:{mode}:{path}")
}

/// The grant row of one folder (or the target itself) at `mode`.
fn grant_row(mode: &PermissionMode, dir: &str, what: &str) -> AskUserOption {
    AskUserOption {
        label: grant_at_label(mode, dir),
        description: Some(format!("{what} — {mode} for this session")),
        preview: None,
    }
}

fn deny_option() -> AskUserOption {
    AskUserOption { label: DENY.into(), description: Some("Block this action".into()), preview: None }
}

/// The question a non-interactive session raises to its caller: the target
/// itself, its folders, this one action, or deny — never a session-wide
/// grant.
pub fn build_caller_question(
    tool_summary: &str,
    target_mode: &PermissionMode,
    path: &str,
    directories: &[String],
) -> AskUserQuestion {
    let mut options: Vec<AskUserOption> = directories
        .iter()
        .map(|dir| grant_row(target_mode, dir, &format!("{dir} and its children")))
        .collect();
    if !directories.iter().any(|dir| dir == path) {
        options.push(grant_row(target_mode, path, path));
    }
    options.push(AskUserOption {
        label: ALLOW.into(),
        description: Some("Run this one action".into()),
        preview: None,
    });
    options.push(deny_option());
    AskUserQuestion {
        question: tool_summary.to_string(),
        header: "Permission".to_string(),
        permission: Some(DirectoryPermissionMetadata {
            path: super::model::display_path(std::path::Path::new(path)),
            mode: *target_mode,
            once: None,
            allow_grants: None,
        }),
        options,
        multi_select: false,
    }
}

/// The question the person is asked of a read that needs their say (a
/// protected place, a secret file): the folders that would cover it, then
/// "Allow" — the target itself at `target_mode` for the rest of the session,
/// so it is not asked again — or deny. The target is never also a folder row:
/// "Allow" is that row.
pub fn build_scoped_read_question(
    tool_summary: &str,
    target_mode: &PermissionMode,
    path: &str,
    directories: &[String],
) -> AskUserQuestion {
    let mut options: Vec<AskUserOption> = directories
        .iter()
        .filter(|dir| dir.as_str() != path)
        .map(|dir| grant_row(target_mode, dir, &format!("{dir} and its children")))
        .collect();
    options.push(AskUserOption {
        label: ALLOW.into(),
        description: Some(format!("{path} — {target_mode} for this session")),
        preview: None,
    });
    options.push(deny_option());
    AskUserQuestion {
        question: tool_summary.to_string(),
        header: "Permission".to_string(),
        permission: Some(DirectoryPermissionMetadata {
            path: super::model::display_path(std::path::Path::new(path)),
            mode: *target_mode,
            once: None,
            allow_grants: Some(path.to_string()),
        }),
        options,
        multi_select: false,
    }
}

/// The question for an outward command (`PromptKind::ExceedsCeiling`
/// with `outward`), to the person or the caller alike: this one command, or
/// deny — no grant covers the next one.
pub fn build_outward_question(
    tool_summary: &str,
    target_mode: &PermissionMode,
    path: &str,
) -> AskUserQuestion {
    let option = |label: &str, description: &str| AskUserOption {
        label: label.into(),
        description: Some(description.into()),
        preview: None,
    };
    AskUserQuestion {
        question: tool_summary.to_string(),
        header: "Permission".to_string(),
        permission: Some(DirectoryPermissionMetadata {
            path: super::model::display_path(std::path::Path::new(path)),
            mode: *target_mode,
            once: Some(OnceAsk::Outward),
            allow_grants: None,
        }),
        options: vec![
            option(ALLOW, "Run this one command; it leaves this machine"),
            option(DENY, "Block this action"),
        ],
        multi_select: false,
    }
}

/// An action a rule in the person's Claude Code settings asks before, or a
/// change to one of those files (`claude_rules`): allow this one action or deny, like [`build_outward_question`] —
/// no grant can satisfy the rule.
pub fn build_rule_question(
    tool_summary: &str,
    target_mode: &PermissionMode,
    path: &str,
) -> AskUserQuestion {
    let mut question = build_outward_question(tool_summary, target_mode, path);
    question.options[0].description = Some("Run this one action; it is asked every time".into());
    marked_once(&mut question, OnceAsk::Rule);
    question
}

/// An action that destroys what it acts on, asked of the person or the
/// caller: allow this one action or deny, like [`build_outward_question`] — no grant
/// stands for the next one.
pub fn build_destroy_question(
    tool_summary: &str,
    target_mode: &PermissionMode,
    path: &str,
) -> AskUserQuestion {
    let mut question = build_outward_question(tool_summary, target_mode, path);
    question.options[0].description = Some("Run this one action; it cannot be undone".into());
    marked_once(&mut question, OnceAsk::Destroys);
    question
}

fn marked_once(question: &mut AskUserQuestion, once: OnceAsk) {
    if let Some(permission) = question.permission.as_mut() {
        permission.once = Some(once);
    }
}

/// Whether answering `question` with the option `choice` is a tap on the
/// screen only, never a word said to a live voice (design-one-agent-many-
/// models § 11.1): an allow of an action that destroys, leaves this machine
/// or a rule of theirs asks before every time, of an action at admin, or a
/// grant at admin. A Deny never is, and nor is any choice of a question
/// that is not a permission. The one place that decides it.
pub fn answer_is_a_tap(question: &AskUserQuestion, choice: &str) -> bool {
    let Some(permission) = &question.permission else {
        return false;
    };
    if choice == DENY {
        return false;
    }
    let once = permission.once.is_some_and(|once| match once {
        OnceAsk::Outward | OnceAsk::Destroys | OnceAsk::Rule => true,
    });
    let grants_admin = choice.strip_prefix("grant:").and_then(|g| g.split(':').nth(1)) == Some("admin");
    once || permission.mode == PermissionMode::Admin || grants_admin
}

/// What a plain yes said aloud ("yes, allow it") answers of a permission
/// `question`: the narrowest choice it offers that is not a tap only
/// ([`answer_is_a_tap`]) — "Allow" where there is one, else the deepest
/// folder offered. Never every folder. `None`: a plain yes answers nothing
/// here (every allow is a tap, or the question is no permission).
pub fn plain_yes(question: &AskUserQuestion) -> Option<&AskUserOption> {
    question.permission.as_ref()?;
    let sayable = || question.options.iter().filter(|o| !answer_is_a_tap(question, &o.label));
    let deep = |o: &&AskUserOption| {
        let folder = o.label.strip_prefix("grant:at:").and_then(|rest| rest.split_once(':'));
        folder.map(|(_, folder)| std::path::Path::new(folder).components().count())
    };
    sayable()
        .find(|o| o.label == ALLOW)
        .or_else(|| sayable().filter(|o| deep(o).is_some()).max_by_key(deep))
}

/// A native permission answer must be exactly one offered option for question zero.
/// A directory answer grants that offered path at the needed level. Anything
/// that was not offered denies, so a client cannot name its own path.
pub fn parse_exceeds_ceiling_answer(
    answers: &[AskUserAnswer],
    target_mode: &PermissionMode,
    offered: &[String],
) -> PermissionAction {
    if answers.len() != 1 || answers[0].question_index != 0 {
        return PermissionAction::Deny;
    }
    let answer = &answers[0];
    if answer.custom_text.as_deref().is_some_and(|s| !s.is_empty()) {
        return PermissionAction::Deny;
    }
    if answer.selected.len() != 1 {
        return PermissionAction::Deny;
    }
    let selected = answer.selected[0].as_str();
    if !offered.iter().any(|label| label == selected) {
        return PermissionAction::Deny;
    }
    if selected == ALLOW {
        return PermissionAction::AllowOnce;
    }
    if let Some(dir) = selected
        .strip_prefix(&format!("grant:at:{target_mode}:"))
        .filter(|dir| !dir.is_empty())
    {
        return PermissionAction::AllowDirectory {
            all: false,
            mode: *target_mode,
            path: dir.to_string(),
        };
    }
    if selected == format!("grant:all:{target_mode}") {
        return PermissionAction::AllowDirectory {
            all: true,
            mode: *target_mode,
            path: "*".to_string(),
        };
    }
    if selected == "grant:all:admin" {
        return PermissionAction::AllowDirectory {
            all: true,
            mode: PermissionMode::Admin,
            path: "*".to_string(),
        };
    }
    PermissionAction::Deny
}

/// The action a permission question's answer stands for — the one place that
/// decides what "Allow" covers. On a question whose "Allow" grants its target
/// ([`build_scoped_read_question`]) that is the target, at the level asked,
/// for the rest of the session: the grant a folder row writes. On any other
/// question it is this one action.
pub fn parse_permission_answer(answers: &[AskUserAnswer], question: &AskUserQuestion) -> PermissionAction {
    let Some(permission) = &question.permission else {
        return PermissionAction::Deny;
    };
    let offered: Vec<String> = question.options.iter().map(|option| option.label.clone()).collect();
    match (parse_exceeds_ceiling_answer(answers, &permission.mode, &offered), &permission.allow_grants) {
        (PermissionAction::AllowOnce, Some(target)) => PermissionAction::AllowDirectory {
            all: false,
            mode: permission.mode,
            path: target.clone(),
        },
        (action, _) => action,
    }
}
