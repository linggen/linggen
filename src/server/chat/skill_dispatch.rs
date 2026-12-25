use crate::engine::{ActivationMode, ActivationOutcome};
use crate::server::chat::helpers::{emit_outcome_event, say, show_and_keep};
use crate::server::ServerEvent;
use crate::state_fs::sessions::ChatMsg;
use crate::engine::skill::launch::{launched, page_url};

use super::runtime::{
    push_user_turn_with_recall, run_loop_with_tracking, send_thinking_status, unwire_inbox, wire,
};
use super::ChatRunCtx;

/// Dispatch a skill (slash command) invocation.
pub(super) async fn run_skill_dispatch(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    let (cmd, user_args) = slash_command(&ctx.clean_msg);
    let user_args = user_args.map(str::to_string);

    // Resolve the skill, run policy/user_invocable checks, and handle
    // app-launcher (`--web`) flows that short-circuit before the agent
    // loop. Returns the resolved skill ready for activation, or `None`
    // when no skill matched the command (the loop still runs against
    // whatever `engine.active_skill` was previously set to).
    let resolved_skill = match resolve_slash_skill(ctx, engine, cmd, user_args.as_deref()).await {
        SlashResolution::Skill(skill) => Some(skill),
        SlashResolution::HandledOrBlocked => return,
        SlashResolution::NoMatch => None,
    };

    engine.begin_run(run_of(user_args, resolved_skill.as_ref()));

    // Hydrate session_permissions from permission.json BEFORE activate_skill
    // so the prompt's grant-comparison sees the trusted-policy state already
    // on disk. run_agent_loop hydrates later, but the prompt happens first
    // — without this preload it would re-prompt every turn.
    if let Some(ref sid) = ctx.session_id {
        let place = engine.turn_place().and_then(|p| p.grants_key()).map(str::to_string);
        engine.read_session_grants(sid, place.as_deref());
    }

    // Wire control channels before activation: activate_skill may prompt
    // the user (SlashCommand mode) and that flows through ask_permission_raw,
    // which needs the AskUser bridge in place.
    wire(ctx, engine);

    if let Some(skill) = resolved_skill {
        // Declared permission.paths apply silently on activation (the
        // SKILL.md declaration is the approval); undeclared runtime access
        // still prompts via the per-operation ceiling check. So no grant
        // prompt fires here regardless of mode.
        let name = skill.name.clone();
        match engine.activate_skill(skill, ActivationMode::SlashCommand).await {
            ActivationOutcome::Activated { grants_changed: true } => {
                let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
            }
            ActivationOutcome::Activated { .. } => {}
            ActivationOutcome::NotReached => {
                unwire_inbox(ctx, engine);
                say(ctx, &crate::account::data::not_your_app(&name), None).await;
                return;
            }
        }
    }

    let said = format!("Running skill: {cmd}");
    run_skill(ctx, engine, cmd, (&said, "chat:skill")).await;
}

/// The run a started skill makes: the words said with it, else its own work.
fn run_of(
    words: Option<String>,
    skill: Option<&crate::extensions::skills::Skill>,
) -> crate::engine::turn_place::RunSetup {
    let task = words
        .or_else(|| skill.map(|s| format!("Run the '{}' skill: {}", s.name, s.description)))
        .unwrap_or_else(|| "Initialize this workspace and summarize status.".to_string());
    crate::engine::turn_place::RunSetup::task(task)
}

/// Run a skill the person started, however they did (`said`, `detail`): the
/// engine is wired and its run begun.
async fn run_skill(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    name: &str,
    (said, detail): (&str, &str),
) {
    push_user_turn_with_recall(ctx, engine).await;
    say(ctx, said, None).await;

    tracing::info!("Skill started: {name}");
    send_thinking_status(ctx, format!("Running skill: {name}")).await;

    let outcome = run_loop_with_tracking(ctx, engine, detail).await;
    let run_id = engine.last_run_id.as_deref();
    match outcome {
        Err(e) => {
            tracing::warn!("Skill loop failed: {e}");
            super::helpers::end_failed_turn(ctx, run_id, &e).await;
        }
        Ok(outcome) => {
            tracing::info!("Skill completed: {name}");
            emit_outcome_event(ctx, &outcome, run_id).await;
            let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
        }
    }
}

/// A slash command's name and its arguments, from the message without the
/// `@name` that addressed it. The day's carry (`day_session`) reads it the
/// same way.
pub(crate) fn slash_command(words: &str) -> (&str, Option<&str>) {
    let mut parts = words.trim().splitn(2, ' ');
    let cmd = parts.next().unwrap_or("").trim_start_matches('/');
    let args = parts.next().map(str::trim).filter(|s| !s.is_empty());
    (cmd, args)
}

/// How a person started a skill: the one difference in what the gate says.
#[derive(Clone, Copy)]
enum UserStart<'a> {
    /// `/name`, as typed.
    Slash(&'a str),
    /// A trigger prefix the person set up.
    Trigger,
}

/// Whether the person may start `skill` here — by `/name` or by a trigger
/// alike: never one the skill keeps from users (`user-invocable: false`),
/// nor one this room does not offer. `Err` is the line the turn shows. The
/// model's side is `model_may_start` (`delegation.rs`).
/// `Ok` is the reach a `--web` bash app's entry runs with.
/// Locked by `the_user_side_skill_gate_is_written_once`.
fn user_may_start(
    skill: &crate::extensions::skills::Skill,
    policy: &crate::engine::session_policy::SessionPolicy,
    how: UserStart<'_>,
) -> Result<crate::account::data::AppReach, String> {
    if !skill.user_invocable {
        let by = match how {
            UserStart::Slash(cmd) => format!("with /{cmd}"),
            UserStart::Trigger => "via trigger".to_string(),
        };
        return Err(format!(
            "Skill '{}' is not user-invocable and cannot be activated {by}.",
            skill.name
        ));
    }
    if !policy.is_skill_allowed(&skill.name) {
        return Err(format!("Skill '{}' is not available in this room.", skill.name));
    }
    // Before `--web` runs an app's entry script, as activation asks it.
    crate::engine::session_policy::reach_app_under(Some(policy), &skill.name)
        .ok_or_else(|| crate::account::data::not_your_app(&skill.name))
}

enum SlashResolution {
    /// Skill resolved and ready to activate.
    Skill(crate::extensions::skills::Skill),
    /// Either the `--web` app launcher fired (skill ran as an app, no agent
    /// loop), or the skill was blocked by user_invocable / policy checks
    /// (caller emitted the error and should `return`).
    HandledOrBlocked,
    /// No skill matched this command — the loop continues against whatever
    /// `engine.active_skill` was previously set to.
    NoMatch,
}

/// Resolve `/skill-name` against the skill manager. Runs policy/user_invocable
/// checks and the `--web` app-launcher branch (web/url/bash). Returns
/// [`SlashResolution`] describing what should happen next.
async fn resolve_slash_skill(
    ctx: &ChatRunCtx,
    engine: &crate::engine::AgentEngine,
    cmd: &str,
    user_args: Option<&str>,
) -> SlashResolution {
    let Some(manager) = engine.tools.get_manager() else {
        return SlashResolution::NoMatch;
    };
    let Some(skill) = manager.skills.reload_one(cmd).await else {
        return SlashResolution::NoMatch;
    };

    let reach = match user_may_start(&skill, &ctx.policy, UserStart::Slash(cmd)) {
        Ok(reach) => reach,
        Err(line) => {
            say(ctx, &line, None).await;
            return SlashResolution::HandledOrBlocked;
        }
    };

    // App skill: launch app UI only when --web flag is present. Without --web,
    // fall through to run as a regular skill (model uses tools).
    let wants_web = user_args.is_some_and(|a| a.contains("--web"));
    if wants_web {
        if let Some(ref app) = skill.app {
            launch_skill_app(ctx, &skill, app, user_args, &reach).await;
            return SlashResolution::HandledOrBlocked;
        }
    }

    SlashResolution::Skill(skill)
}

/// Handle the three `--web` app-launcher variants (web/url/bash) for a
/// skill that declares an `app:` block. A bash entry runs with `reach`.
async fn launch_skill_app(
    ctx: &ChatRunCtx,
    skill: &crate::extensions::skills::Skill,
    app: &crate::extensions::skills::AppConfig,
    user_args: Option<&str>,
    reach: &crate::account::data::AppReach,
) {
    let launch_msg = format!("Launching app: {}", skill.name);
    let agent = ctx.agent_id.as_str();
    let row = ChatMsg::new(agent, "user", agent, launch_msg);
    show_and_keep(&ctx.manager, &ctx.events_tx, ctx.session_id.as_deref(), row).await;

    match app.launcher.as_str() {
        "web" => {
            let url = page_url(skill, app);
            let full_url = format!("http://localhost:{}{}", ctx.state.port, url);
            let _ = ctx.events_tx.send(launched(skill, app, url, ctx.session_id.clone(), None));
            if ctx.events_tx.receiver_count() <= 1 {
                let _ = super::open_in_browser(&full_url);
            }
        }
        "url" => {
            let _ = ctx.events_tx.send(launched(skill, app, app.entry.clone(), ctx.session_id.clone(), None));
            if ctx.events_tx.receiver_count() <= 1 {
                let _ = super::open_in_browser(&app.entry);
            }
        }
        "bash" => {
            if let Some(ref skill_dir) = skill.skill_dir {
                let script = skill_dir.join(&app.entry);
                let mut cmd = std::process::Command::new("sh");
                cmd.arg(script.as_os_str());
                if let Some(args) = user_args {
                    for arg in args.split_whitespace() {
                        cmd.arg(arg);
                    }
                }
                cmd.current_dir(&ctx.root);
                cmd.env("PATH", crate::util::shell_path());
                cmd.env(crate::language::ENV_KEY, crate::language::effective());
                let sync = skill.sync.as_ref().map(|s| s.dir.as_str());
                let ran = reach
                    .apply_command_env(&mut cmd, Some(skill_dir), sync)
                    .and_then(|()| cmd.output());
                match ran {
                    Ok(output) => {
                        let result_msg = String::from_utf8_lossy(&output.stdout).to_string();
                        if !result_msg.trim().is_empty() {
                            say(ctx, &result_msg, None).await;
                        }
                    }
                    Err(e) => {
                        let err_msg = format!("Failed to run app: {}", e);
                        say(ctx, &err_msg, None).await;
                    }
                }
            }
        }
        _ => {}
    }
    let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
}

/// Dispatch a user-defined trigger activation.
/// As [`run_skill_dispatch`], with the skill named and what followed the prefix.
pub(super) async fn run_trigger_dispatch(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    skill_name: &str,
    remaining: &str,
) {
    let words = (!remaining.is_empty()).then(|| remaining.to_string());
    let mut run = None;
    if let Some(manager) = engine.tools.get_manager() {
        if let Some(skill) = manager.skills.reload_one(skill_name).await {
            if let Err(line) = user_may_start(&skill, &ctx.policy, UserStart::Trigger) {
                say(ctx, &line, None).await;
                return;
            }
            run = Some(run_of(words.clone(), Some(&skill)));
            // Trigger mode is implicit-approval: prefix opt-in stands in for
            // the prompt.
            let name = skill.name.clone();
            let outcome = engine.activate_skill(skill, ActivationMode::Trigger).await;
            if matches!(outcome, ActivationOutcome::NotReached) {
                say(ctx, &crate::account::data::not_your_app(&name), None).await;
                return;
            }
        }
    }
    engine.begin_run(run.unwrap_or_else(|| run_of(words, None)));
    wire(ctx, engine);
    let said = format!("Running skill via trigger: {skill_name}");
    run_skill(ctx, engine, skill_name, (&said, "chat:trigger")).await;
}

#[cfg(test)]
mod tests {
    /// This file's code, its tests left out.
    fn code() -> &'static str {
        let all = include_str!("skill_dispatch.rs");
        all.split("#[cfg(test)]").next().unwrap_or(all)
    }

    use super::{user_may_start, UserStart};
    use crate::engine::session_policy::{ConsumerCeiling, SessionPolicy};
    use crate::extensions::skills::{parse_skill_text, SkillSource};

    fn skill(invocable: bool) -> crate::extensions::skills::Skill {
        let text = format!(
            "---\nname: dice\ndescription: Dice.\nuser-invocable: {invocable}\n---\nBody."
        );
        parse_skill_text(&text, SkillSource::Global).expect("skill")
    }

    /// Both ways a person starts a skill meet the same two refusals.
    #[test]
    fn a_person_may_start_only_an_offered_user_invocable_skill() {
        let owner = SessionPolicy::owner();
        let room = SessionPolicy::consumer(ConsumerCeiling {
            skills: vec!["other".into()],
            ..Default::default()
        });
        for how in [UserStart::Slash("dice"), UserStart::Trigger] {
            assert!(user_may_start(&skill(true), &owner, how).is_ok());
            let kept = user_may_start(&skill(false), &owner, how).unwrap_err();
            assert!(kept.contains("not user-invocable"), "{kept}");
            let not_here = user_may_start(&skill(true), &room, how).unwrap_err();
            assert!(not_here.contains("not available in this room"), "{not_here}");
        }
    }

    /// A skill this run's account does not reach — this Mac signed in to an
    /// account that is not home, or a person of another account — is not
    /// started by `/name`, `--web` or a trigger: `not_your_app`.
    #[test]
    fn a_skill_the_account_does_not_reach_is_not_started() {
        let other = crate::account::data::DataAccount::Account("u-not-home".into());
        let theirs = SessionPolicy::person(vec!["dice".into()], vec![], Some(other));
        let no_account = SessionPolicy::person(vec!["dice".into()], vec![], None);
        for how in [UserStart::Slash("dice"), UserStart::Trigger] {
            for policy in [&theirs, &no_account] {
                let refused = user_may_start(&skill(true), policy, how).unwrap_err();
                assert!(refused.starts_with("not_your_app: dice"), "{refused}");
            }
        }
    }

    /// The lock on `user_may_start`: a person's `/name` and a trigger ask
    /// the same gate, so each of its checks is written once in this file.
    #[test]
    fn the_user_side_skill_gate_is_written_once() {
        for check in [".user_invocable", ".is_skill_allowed("] {
            assert_eq!(
                code().matches(check).count(),
                1,
                "`{check}` is checked in more than one place; ask `user_may_start`"
            );
        }
    }
}
