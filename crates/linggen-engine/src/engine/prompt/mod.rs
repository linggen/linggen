//! System-prompt assembly + prompt-shape co-location.
//!
//! - `profile` — `PromptProfile` (owner/consumer prompt-set selector).
//! - `core_block` — renders the `tier=core` rows from `ling-mem` into
//!   the system prompt's always-on core block.
//!
//! This submodule is purely organizational — prompt assembly is an
//! internal engine concern, not an extension-type contract like
//! `engine::skill` / `engine::agent` / `engine::mission`.

mod app_index;
pub mod core_block;
mod notes;
pub mod place;
pub mod profile;
mod spoken;
mod whose_mac;
pub(crate) mod work;
pub mod world;

#[cfg(test)]
mod care_tests;
#[cfg(test)]
mod persona_language_tests;
#[cfg(test)]
mod persona_tests;

/// Why a prompt is being built.
///
/// Most of a system prompt is a pure function of the world, but the doorbell
/// (`doc/perception-spec.md` §4) is not: rendering it is what marks it read, so
/// whoever builds a prompt decides whether the resident has been told. A turn
/// tells it. Anything that is merely *looking* at the prompt — the "Copy System
/// Prompt" export, a token count, a compaction preview — must not, or the user
/// clicks a debug button and the agent silently forgets six things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptPurpose {
    /// This prompt is going to the model as a turn.
    Turn,
    /// This prompt is being inspected, not sent.
    Preview,
}

use super::types::*;
use crate::engine::session_spec::Driver;
use crate::engine::tools;
use crate::engine::turn_place::PlaceTools;
use crate::message::ChatMessage;
use std::collections::HashSet;
use std::sync::OnceLock;

fn get_os_version() -> String {
    static OS_VERSION: OnceLock<String> = OnceLock::new();
    OS_VERSION
        .get_or_init(|| {
            #[cfg(unix)]
            {
                std::process::Command::new("uname")
                    .args(["-rs"])
                    .output()
                    .ok()
                    .and_then(|o| {
                        if o.status.success() {
                            String::from_utf8(o.stdout)
                                .ok()
                                .map(|s| s.trim().to_string())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| "unknown".into())
            }
            #[cfg(not(unix))]
            {
                "unknown".into()
            }
        })
        .clone()
}

/// The moment as a model is told it, typed and aloud, with its weekday: from
/// "2026-12-24" alone one made the next Friday the 26th.
pub fn day_and_time(at: chrono::DateTime<chrono::Local>) -> String {
    at.format("%A, %Y-%m-%d, %H:%M").to_string()
}

/// Best-effort IANA timezone name (e.g. "America/Halifax") from the
/// `/etc/localtime` symlink. Falls back to "unknown" where it can't be read.
/// Stable for the process lifetime, so it's safe in the cached prompt prefix.
pub fn local_timezone() -> String {
    static TZ: OnceLock<String> = OnceLock::new();
    TZ.get_or_init(|| {
        let zoneinfo = std::path::Path::new("/usr/share/zoneinfo");
        let from_env = std::env::var("TZ").ok();
        tz_env_zone(from_env.as_deref(), zoneinfo)
            .or_else(system_timezone)
            .unwrap_or_else(|| "unknown".into())
    })
    .clone()
}

/// The zone `TZ` names, when it names one this machine knows: `UTC`,
/// `Europe/Lisbon`, `:Europe/Lisbon`, or a path into a zoneinfo tree.
/// Unset, empty or unknown → `None` (the system zone, as libc falls back).
fn tz_env_zone(tz: Option<&str>, zoneinfo: &std::path::Path) -> Option<String> {
    let raw = tz?.trim().trim_start_matches(':');
    let (name, file) = if std::path::Path::new(raw).is_absolute() {
        (zone_name_of(raw)?, std::path::PathBuf::from(raw))
    } else {
        (raw, zoneinfo.join(raw))
    };
    let known = !name.is_empty() && !name.contains("..") && file.is_file();
    known.then(|| name.to_string())
}

/// `…/zoneinfo/Europe/Lisbon` → `Europe/Lisbon`.
fn zone_name_of(path: &str) -> Option<&str> {
    let idx = path.find("zoneinfo/")?;
    Some(path[idx + "zoneinfo/".len()..].trim_matches('/'))
}

/// The system zone, from where `/etc/localtime` points.
fn system_timezone() -> Option<String> {
    let target = std::fs::read_link("/etc/localtime").ok()?;
    let target = target.to_string_lossy();
    zone_name_of(&target)
        .filter(|tz| !tz.is_empty())
        .map(str::to_string)
}

/// Best-effort BCP-47-ish locale (e.g. "en-CA") from the environment.
/// Stable for the process lifetime.
fn locale_tag() -> String {
    static LOCALE: OnceLock<String> = OnceLock::new();
    LOCALE
        .get_or_init(|| {
            for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
                if let Ok(val) = std::env::var(key) {
                    let base = val.split('.').next().unwrap_or("").trim();
                    if !base.is_empty() && base != "C" && base != "POSIX" {
                        return base.replace('_', "-");
                    }
                }
            }
            "unknown".into()
        })
        .clone()
}

/// Did the chat runtime already append this turn to the conversation? It
/// pushes the person's message labeled (`[Name]: text`), so the check is
/// "last message is theirs and ends with the turn text".
fn turn_already_delivered(messages: &[ChatMessage], task: &str) -> bool {
    turn_message_index(messages)
        .map(|i| &messages[i])
        .map(|m| {
            m.role == "user"
                && crate::engine::shown_images::without_notes(&m.content).ends_with(task.trim())
        })
        .unwrap_or(false)
}

/// The last message before the world block a turn kept after itself.
fn turn_message_index(messages: &[ChatMessage]) -> Option<usize> {
    messages.iter().rposition(|m| !world::is_world_note(m))
}

/// The pictures ride on the turn's own message, never on a kept world note.
fn attach_images_to_turn(messages: &mut [ChatMessage], images: Vec<String>) {
    if let Some(i) = turn_message_index(messages) {
        messages[i].images = images;
    }
}

/// Put a per-turn note just before the turn's own message, where a turn's
/// memory recall sits too — before the world block the turn kept after it.
fn insert_before_turn(messages: &mut Vec<ChatMessage>, note: ChatMessage) {
    let kept = messages
        .iter()
        .rev()
        .take_while(|m| world::is_world_note(m))
        .count();
    let end = messages.len() - kept;
    let at = match messages[..end].last() {
        Some(last) if last.role == "user" => end - 1,
        _ => end,
    };
    messages.insert(at, note);
}

fn workspace_listing(ws_root: &std::path::Path) -> String {
    let entries = match std::fs::read_dir(ws_root) {
        Ok(e) => e,
        Err(_) => return String::new(),
    };
    let mut items: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            && !matches!(
                name.as_str(),
                ".claude"
                    | ".linggen"
                    | ".git"
                    | ".github"
                    | ".vscode"
                    | super::instruction_files::CURSOR
            )
        {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
        items.push(format!("  {}{}", name, if is_dir { "/" } else { "" }));
        if items.len() >= 50 {
            items.push("  ... (truncated)".to_string());
            break;
        }
    }
    items.sort();
    items.join("\n")
}

/// That Ling and Yinyue say they are AI when asked, and what they do when
/// someone may not be safe. The phone copies this
/// same file (linggen-mobile `tool/sync_persona.sh`).
const CARE: &str = include_str!("../../../../../agents/shared/care.md");

/// Said beside each message before memory's own reminder, which otherwise has
/// the save come first: on 2026-12-30 a cloud model called a tool before it
/// answered 11 of 32 such messages, and none of 32 with these words. The phone
/// copies this file too (`note_rule.dart`).
const CARE_TURN: &str = include_str!("../../../../../agents/shared/care-turn.md");

/// What stands beside each message of a chat that keeps memory: who may not be
/// safe is answered before anything is noted, then memory's reminder.
pub fn turn_reminder() -> String {
    format!("{} {}", CARE_TURN.trim(), ling_mem::reminders::CAPTURE_REMINDER)
}

/// [`CARE`] with the numbers for where this machine is.
fn care() -> String {
    CARE.trim()
        .replace("{numbers}", &crate::crisis_numbers::line(&local_timezone()))
}

/// `prompt` with [`CARE`] after everything that stands from turn to turn (a
/// live voice adds only the hour and the world behind it). Every road a soul
/// takes to a model ends here; `care_tests.rs` walks the roads.
fn with_care(prompt: String) -> String {
    format!("{}\n\n{}", prompt.trim_end(), care())
}

/// An agent's soul as its spec file gives it: the `## Identity` block (the
/// body's first short paragraph plus `personality:`) and the rest of the body.
struct Soul {
    identity: String,
    body: String,
    /// Whether the spec has any body at all.
    has_text: bool,
    /// What the soul says only while another agent is here
    /// (`place::soul_additions`); follows the body wherever the body goes.
    addition: String,
}

impl Soul {
    fn of(personality: &str, spec_body: &str) -> Self {
        // Hoist the first paragraph ("You are X — …") into ## Identity, so the
        // name survives where the body is left out (consumer sessions).
        let (preface, rest) = match spec_body.split_once("\n\n") {
            Some((head, tail)) if !head.trim().is_empty() && head.trim().len() <= 300 => {
                (head.trim(), tail.trim_start())
            }
            None if !spec_body.is_empty() && spec_body.len() <= 300 => (spec_body, ""),
            _ => ("", spec_body),
        };
        let identity = [preface, personality.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        Self {
            identity: if identity.is_empty() {
                String::new()
            } else {
                format!("## Identity\n\n{identity}")
            },
            body: rest.to_string(),
            has_text: !spec_body.is_empty(),
            addition: String::new(),
        }
    }

    /// The body with its additions right after it.
    fn with_additions(&self) -> String {
        join_sections([self.body.clone(), self.addition.clone()])
    }
}

/// An agent's soul alone — `## Identity` then the rest of its spec body, no
/// place and no tools: what a one-shot line in its voice is written from
/// (a push the Mac writes for a phone, `server/push`).
pub fn soul_text(personality: &str, spec_body: &str) -> String {
    let soul = Soul::of(personality, spec_body);
    with_care(join_sections([soul.identity, soul.body]))
}

fn join_sections(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Mission frame: identity leads, then the agent's full spec body, then the
/// mission body layered on top. The spec body is the agent's doctrine — for a
/// custom mission agent (e.g. `memory`, whose body carries the judgment rules
/// and status-line format) stripping it leaves the mission pointing at
/// instructions the model never sees (the 2026-07-06 dream run failure).
/// A turn the engine, an app or a page wrote rather than the person: it
/// carries the hidden marker (`[HIDDEN]`, `doc/session.md` hidden rows).
pub(crate) fn engine_authored(task: &str) -> bool {
    task.contains("[HIDDEN]")
}

/// The language a page's own message names for itself — `(lang <tag>)`, the
/// last one in it (`[scene] arrived … (lang en)`): an app played in another
/// language than Linggen's says so on what it sends. A short tag only,
/// normalized; anything else names nothing.
pub(crate) fn named_language(task: &str) -> Option<String> {
    let at = task.rfind("(lang ")?;
    let rest = &task[at + "(lang ".len()..];
    let tag = rest[..rest.find(')')?].trim();
    let shaped = !tag.is_empty()
        && tag.len() <= 16
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    shaped.then(|| crate::language::normalize(tag))
}

fn mission_prompt(soul: Soul, mission: &ActiveMission, language: String) -> String {
    let body = match &mission.mission_dir {
        Some(dir) => mission.body.replace("$MISSION_DIR", &dir.to_string_lossy()),
        None => mission.body.clone(),
    };
    join_sections([soul.identity.clone(), soul.with_additions(), body, language])
}

impl AgentEngine {
    /// The persona prompt, in this order: soul (identity + body) → where
    /// the agent is → the skills it may take up → the active skill.
    /// A mission frame keeps its own shape ([`Self::mission_prompt`]).
    #[cfg(test)]
    pub(crate) fn system_prompt(&self) -> String {
        self.system_prompt_for(self.allowed_tool_names().as_ref())
    }

    /// Who the running agent is, as its spec and its own additions say.
    fn soul(&self) -> Soul {
        let personality = self
            .spec
            .as_ref()
            .and_then(|s| s.personality.as_deref())
            .unwrap_or("");
        let spec_body = self
            .spec_system_prompt
            .as_deref()
            .map(str::trim)
            .unwrap_or("");
        let mut soul = Soul::of(personality, spec_body);
        soul.addition = self.soul_addition();
        soul
    }

    fn system_prompt_for(&self, allowed: Option<&HashSet<String>>) -> String {
        let mut soul = self.soul();
        if self.prompt_profile.spoken {
            return self.spoken_persona(soul);
        }
        // Helpers, plans of work and the owner's memory are this Mac's own:
        // a turn for somebody else holds none, so their manuals stay out.
        if self.whose_mac_note().is_some() {
            soul.body = spoken::without_manuals(&soul.body);
        }

        if let Some(mission) = &self.active_mission {
            return mission_prompt(soul, mission, self.language_line());
        }

        let mut prompt = join_sections([
            soul.identity.clone(),
            self.soul_body(&soul),
            self.place_section().unwrap_or_default(),
        ]);
        // What the session's work adds (its folder a project, `preset::codes`), for the model it runs on.
        if let Some(section) = self.work_section() {
            prompt.push_str("\n\n");
            prompt.push_str(&section);
        }
        prompt.push_str(&self.skills_listing(allowed));
        // The skill's SKILL.md is its lead's place and rules; another member
        // at the table has its own place instead.
        if let Some(skill) = self.active_skill.as_ref().filter(|_| self.is_lead()) {
            prompt.push_str(&self.active_skill_section(skill));
        }
        let whom = self.with_whom();
        if !whom.is_empty() {
            prompt.push_str("\n\n");
            prompt.push_str(&whom);
        }
        prompt.push_str("\n\n");
        prompt.push_str(&self.language_line());
        prompt
    }

    /// The persona for a light turn (`engine::light_turn`): the soul, where
    /// the agent is in one short block — its place, else the active skill's
    /// one-paragraph description — and the language line. No skills
    /// listing, no SKILL.md body, no environment, memory or tools, and none
    /// of the soul's manuals for them.
    pub(crate) fn light_system_prompt(&self) -> String {
        let mut soul = self.soul();
        // No tool is offered: the manuals of the tools are left out, as for a voice.
        soul.body = spoken::without_manuals(&soul.body);
        with_care(join_sections([
            soul.identity.clone(),
            self.soul_body(&soul),
            self.place_section()
                .or_else(|| self.skill_description())
                .unwrap_or_default(),
            // A light turn answers a hidden ask, never the person's typing.
            self.unprompted_language_line(),
            self.with_whom(),
            // She speaks unasked here too: who they are, and what they asked not to have brought up.
            core_block::load_app_start(None, self.prompt_profile.include_core).unwrap_or_default(),
        ]))
    }

    /// `## Where you are` from the active skill's description alone.
    fn skill_description(&self) -> Option<String> {
        let skill = self.active_skill.as_ref()?;
        let about = skill.description.trim();
        (!about.is_empty()).then(|| format!("## Where you are\n\n{about}"))
    }

    /// The one line on language: a mission (no person present) writes in
    /// the Linggen language; a chat answers in the person's own and writes
    /// page/report content in the Linggen language.
    fn language_line(&self) -> String {
        self.language_line_in(&crate::language::effective())
    }

    /// Whether the person typed this turn in Chinese. Not at an app, whose
    /// place says what language it runs in (a lesson, a game in English).
    fn typed_in_chinese(&self, task: &str) -> bool {
        self.active_mission.is_none()
            && self.active_skill.is_none()
            && !engine_authored(task)
            && crate::language::is_chinese(task)
    }

    /// The note beside a turn whose words name a companion who is not here yet: her soul says nothing of one
    /// (`met.rs`), so she is told to read about that one, not to make it up.
    fn absent_companion_note(&self, task: &str) -> Option<String> {
        if engine_authored(task) {
            return None;
        }
        let name = self.tools.get_manager()?.met.absent_named_in(task)?;
        Some(self.prompt_store.render_or_fallback(crate::prompts::keys::SYSTEM_ABSENT_COMPANION, &[("name", &name)]))
    }

    /// The language line for a turn the person did not type (a page's
    /// report, an app's event, any `[HIDDEN]` kickoff): its words are code
    /// or a prompt, never the person's language, so the reply is in the
    /// Linggen language — "the language the person writes in" would follow
    /// the English of a page's code words. A turn whose caller names its
    /// language (`turn_language`: an app in another language than Linggen's)
    /// answers in that one instead.
    pub(crate) fn unprompted_language_line(&self) -> String {
        match self.turn_language.as_deref() {
            Some(tag) => self.unprompted_language_line_in(tag),
            None => self.unprompted_language_line_in(&crate::language::effective()),
        }
    }

    pub(crate) fn unprompted_language_line_in(&self, tag: &str) -> String {
        let name = crate::language::display_name(tag);
        self.prompt_store.render_or_fallback(
            crate::prompts::keys::SYSTEM_LANGUAGE_UNPROMPTED,
            &[("language", &name)],
        )
    }

    pub(crate) fn language_line_in(&self, tag: &str) -> String {
        use crate::prompts::keys;
        let name = crate::language::display_name(tag);
        let key = match self.active_mission {
            Some(_) => keys::SYSTEM_LANGUAGE_MISSION,
            None => keys::SYSTEM_LANGUAGE_CHAT,
        };
        self.prompt_store
            .render_or_fallback(key, &[("language", &name)])
    }

    /// What this agent's soul adds while the agents it needs are here —
    /// the same on every surface (`place::soul_additions`).
    fn soul_addition(&self) -> String {
        let Some(agent) = self
            .agent_id
            .as_deref()
            .or(self.spec.as_ref().map(|s| s.name.as_str()))
        else {
            return String::new();
        };
        let manager = self.tools.get_manager();
        let here = |other: &str| manager.as_ref().is_none_or(|m| m.agent_present(other));
        place::soul_additions(agent, &here)
    }

    /// The soul's body for this session. Every session keeps it — an app
    /// adds a place, it doesn't take the soul away — except a consumer's,
    /// whose frame (`build_stable_system_content`) replaces the owner's
    /// working guidance.
    fn soul_body(&self, soul: &Soul) -> String {
        if self.prompt_profile.consumer_frame {
            return String::new();
        }
        if soul.has_text || self.is_app_session() {
            return soul.with_additions();
        }
        self.prompt_store
            .render_or_fallback(crate::prompts::keys::SYSTEM_FALLBACK_IDENTITY, &[])
    }

    /// The active skill is this session's place: an app, or the skill the
    /// session is bound to — its SKILL.md says where the agent is, and the
    /// agent takes up no other skill there.
    fn is_app_session(&self) -> bool {
        self.is_lead()
            && self
                .active_skill
                .as_ref()
                .is_some_and(|s| s.app.is_some() || self.skill_bound)
    }

    /// Whether this engine's agent leads its session (or the session names
    /// no other lead): its tools are the session's, a bound skill is its
    /// place. Another member sits at the lead's table.
    pub(crate) fn is_lead(&self) -> bool {
        self.session_lead
            .as_deref()
            .is_none_or(|lead| Some(lead) == self.agent_id.as_deref())
    }

    /// Where this engine speaks from, as far as the engine can tell. A
    /// delegate works for another agent and has no place of its own.
    pub(crate) fn surface(&self) -> Option<place::Surface> {
        if !self.is_lead() {
            return Some(place::Surface::Member);
        }
        if self.parent_agent_id.is_some() {
            return None;
        }
        if self.is_app_session() {
            return Some(place::Surface::App);
        }
        Some(place::Surface::Home)
    }

    /// The places the session's skill declares.
    fn declared_places(&self) -> Option<&crate::engine::skill::record::Places> {
        self.active_skill.as_ref().and_then(|s| s.place.as_ref())
    }

    /// `## Where you are` for the speaking agent — none in a consumer frame
    /// or for an agent no place speaks of.
    pub(crate) fn place_section(&self) -> Option<String> {
        if self.prompt_profile.consumer_frame {
            return None;
        }
        let surface = self.surface()?;
        // Home is this Mac, with the machine in reach: the owner's. For
        // anybody else `whose_mac_note` says where she stands.
        if surface == place::Surface::Home && self.whose_mac_note().is_some() {
            return None;
        }
        let agent = self
            .agent_id
            .as_deref()
            .or(self.spec.as_ref().map(|s| s.name.as_str()))?;
        let manager = self.tools.get_manager();
        let here = |other: &str| manager.as_ref().is_none_or(|m| m.agent_present(other));
        place::place_text(
            agent,
            surface,
            self.session_spec.driver,
            self.declared_places(),
            &here,
        )
        .map(|t| place::render(&t))
    }

    /// The skills this agent may take up. None in an app session — the model
    /// should focus entirely on the active skill.
    fn skills_listing(&self, allowed: Option<&HashSet<String>>) -> String {
        use crate::prompts::keys;
        if self.uses_catalogue(allowed) {
            return String::new();
        }
        let at_skill_table = self.active_skill.is_some() && !self.is_lead();
        if self.is_app_session() || at_skill_table || self.available_skills_metadata.is_empty() {
            return String::new();
        }
        // Filter by consumer_allowed_skills when in consumer mode.
        let skills: Vec<&(String, String, bool)> = match &self.cfg.consumer_allowed_skills {
            Some(allowed) => self
                .available_skills_metadata
                .iter()
                .filter(|(name, _, _)| allowed.contains(name))
                .collect(),
            None => self.available_skills_metadata.iter().collect(),
        };
        if skills.is_empty() {
            return String::new();
        }
        let mut out = self
            .prompt_store
            .render_or_fallback(keys::SYSTEM_SKILLS_HEADER, &[]);
        for (name, description, is_app) in skills {
            // Mark app skills so an agent (Yinyue) knows which are routable
            // apps it can hand requests to via agent_chat's `app` target.
            let display = if *is_app {
                format!("{name} (app)")
            } else {
                name.clone()
            };
            out.push_str(&self.prompt_store.render_or_fallback(
                keys::SYSTEM_SKILL_ENTRY,
                &[
                    ("name", display.as_str()),
                    ("description", description.as_str()),
                ],
            ));
        }
        out
    }

    /// The active skill's frame: its content, with `$SKILL_DIR` resolved, and
    /// the PageUpdate hint for an app that doesn't document it itself.
    fn active_skill_section(&self, skill: &crate::engine::skill::Skill) -> String {
        use crate::prompts::keys;
        let content = match &skill.skill_dir {
            Some(dir) => skill.content.replace("$SKILL_DIR", &dir.to_string_lossy()),
            None => skill.content.clone(),
        };
        let mut out = self.prompt_store.render_or_fallback(
            keys::SYSTEM_ACTIVE_SKILL_FRAME,
            &[
                ("name", skill.name.as_str()),
                ("description", skill.description.as_str()),
                ("content", &content),
            ],
        );
        if skill.app.is_some() && !content.contains("PageUpdate") {
            out.push_str(
                &self
                    .prompt_store
                    .render_or_fallback(keys::SYSTEM_APP_SKILL_DASHBOARD_HINT, &[]),
            );
        }
        out
    }

    /// The tools this session's agent would have but this machine cannot
    /// run, each with its one-line fact — empty when there are none. Only
    /// an environment requirement lands here (`Tool::offered`); a tool the
    /// agent never had, or one the session withholds, is not listed. It
    /// changes only on a sign-in or an install, so it sits in the stable
    /// prefix.
    fn unavailable_section(&self) -> String {
        use crate::prompts::keys;
        let allowed = self.allowed_tool_names();
        let missing = crate::engine::tools::unavailable_builtins(|name| {
            allowed.as_ref().is_none_or(|s| s.contains(name)) && !self.is_withheld(name)
        });
        if missing.is_empty() {
            return String::new();
        }
        let mut out = self
            .prompt_store
            .render_or_fallback(keys::SYSTEM_UNAVAILABLE_HEADER, &[]);
        for (tool, fact) in &missing {
            out.push_str(&self.prompt_store.render_or_fallback(
                keys::SYSTEM_UNAVAILABLE_ENTRY,
                &[("tool", tool), ("fact", fact.as_str())],
            ));
        }
        out
    }

    /// Build the stable portion of the system prompt (agent spec + project context + memory)
    /// and return (content, hash). This is the cacheable prefix.
    fn build_stable_system_content(
        &mut self,
        instructions: &super::instruction_files::Instructions,
        allowed: Option<&HashSet<String>>,
    ) -> (String, u64) {
        use crate::prompts::keys;
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut stable = self.system_prompt_for(allowed);

        // --- Environment block (owner only) ---
        if self.prompt_profile.include_environment {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "unknown".into());
            let os_version = get_os_version();
            let timezone = local_timezone();
            let locale = locale_tag();
            stable.push_str(&self.prompt_store.render_or_fallback(
                keys::SYSTEM_ENVIRONMENT_BLOCK,
                &[
                    ("linggen", env!("CARGO_PKG_VERSION")),
                    ("platform", std::env::consts::OS),
                    ("os_version", &os_version),
                    ("timezone", &timezone),
                    ("locale", &locale),
                    ("shell", &shell),
                    ("ws_root", &self.cfg.ws_root.display().to_string()),
                    ("interface_mode", &self.cfg.interface_mode.to_string()),
                ],
            ));
        }

        // --- Tools this machine cannot run (owner only) ---
        if self.prompt_profile.include_environment {
            stable.push_str(&self.unavailable_section());
        }

        if !instructions.sections.is_empty() {
            stable.push_str(
                &self
                    .prompt_store
                    .render_or_fallback(keys::SYSTEM_PROJECT_INSTRUCTIONS_HEADER, &[]),
            );
            for (label, content) in &instructions.sections {
                stable.push_str(&self.prompt_store.render_or_fallback(
                    keys::SYSTEM_PROJECT_INSTRUCTIONS_ENTRY,
                    &[("label", label.as_str()), ("content", content.as_str())],
                ));
            }
            stable.push_str(
                &self
                    .prompt_store
                    .render_or_fallback(keys::SYSTEM_PROJECT_INSTRUCTIONS_FOOTER, &[]),
            );
        }

        // --- Core memory (owner only) ---
        // Core = `tier=core` rows from the memory store, inlined
        // unconditionally (no similarity gate). Read in-process from
        // the hosted store via `Self::owner_memory` (`core_block::owner_block_with_note`) —
        // the same store every other memory surface reads. Empty / unreachable
        // store ⇒ the bootstrap block fires instead, telling the model
        // how to populate core. Semantic retrieval over the rest of the
        // store reaches the model through the memory server's own tools
        // (`mcp__memory__memory_search`) — not through here.
        tracing::info!(
            "prompt build: owner_memory={} active_mission={} agent={:?}",
            self.carries_owner_memory(),
            self.active_mission.is_some(),
            self.spec.as_ref().map(|s| s.name.clone()),
        );
        if self.memory_manual_rides() {
            // Head differs by whether the store has `tier=core` rows; the
            // shared tail (save triggers, retrieval-visibility, usage rules)
            // is one fragment so the two heads can't drift apart. Where the
            // session stands (`stands` in `Self::owner_memory`) adds the scope
            // candidates and the index and keys the session memo, so the memory
            // block stays fixed for the session until the standing folder changes.
            let mem = self.owner_memory();
            stable.push_str(&mem.block);
            // The memory *protocol* is no longer engine text: the memory
            // server ships it as MCP `initialize.instructions`, injected in
            // `prepare_loop_messages` alongside every other connected
            // server's instructions — one doctrine source for every host.
        }

        // --- A turn held to its app, or spoken: core and the app's own index, no manual ---
        if !self.memory_manual_rides() {
            let dir = self.prompt_profile.memory_app_dir.as_deref();
            let place = dir.and_then(crate::engine::tools::place_of);
            if let Some(text) =
                core_block::load_app_start(place.as_ref(), self.prompt_profile.include_core)
            {
                stable.push_str("\n\n");
                stable.push_str(&text);
            }
        }

        // --- Consumer frame (consumer only) ---
        if self.prompt_profile.consumer_frame {
            stable.push_str(
                &self
                    .prompt_store
                    .render_or_fallback(keys::SYSTEM_CONSUMER_FRAME, &[]),
            );
        }

        let mut hasher = DefaultHasher::new();
        stable.hash(&mut hasher);
        let hash = hasher.finish();
        (stable, hash)
    }

    /// The one place that decides the owner memory block and its chip note
    /// for this session. Fixed per standing folder (`stands`) so the memory
    /// block stays stable for the session (preserving the provider's
    /// prompt-cache prefix and keeping the `[memory-start]` chip in sync with
    /// the prompt) and reloads when the standing folder changes. Timeouts and
    /// unreachable stores (`!answered`) are not memoized so the next turn
    /// retries.
    fn owner_memory(&mut self) -> core_block::OwnerMemory {
        let cwd = match &self.prompt_profile.memory_app_dir {
            Some(app_dir) => app_dir.clone(),
            None => self.tools.builtins.cwd(),
        };
        // Keyed by the project, not the folder: moving about inside one
        // project keeps its index (no refetch, no new chip); entering another
        // project loads that one's. Every folder in no project shares the one
        // global index, so they share one key too.
        let stands = crate::engine::tools::memory_root(&cwd)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| cwd.clone());
        if let Some((cached_stands, mem)) = &self.owner_memory {
            if *cached_stands == stands {
                return mem.clone();
            }
        }
        let mem = core_block::owner_block_with_note(&self.prompt_store, &cwd, self.own_talk());
        if mem.answered {
            self.owner_memory = Some((stands, mem.clone()));
        }
        mem
    }

    /// The `[memory-start core=N index=M]\n...` note from this session's
    /// memoized owner memory (loading it via [`Self::owner_memory`] if not
    /// yet fetched for the current standing folder).
    pub fn memory_start_note(&mut self) -> Option<String> {
        if !self.memory_manual_rides() {
            return None;
        }
        self.owner_memory().start_note
    }

    /// Whether the owner's memory comes with how to keep it (the shared
    /// tail). A live voice gets the facts alone: its two cards say the rest.
    fn memory_manual_rides(&self) -> bool {
        self.carries_owner_memory() && !self.prompt_profile.spoken
    }

    /// Build the thread's system message again, the one way it is built:
    /// after parallel tools found the project files changed, and when a file
    /// tool met new place rules (`instruction_files::PlaceRules`).
    pub(crate) fn rebuild_system_message(
        &mut self,
        messages: &mut [crate::message::ChatMessage],
        allowed_tools: Option<&HashSet<String>>,
    ) {
        if messages.first().is_none_or(|first| first.role != "system") {
            return;
        }
        self.cached_system_prompt = None;
        let task = self.task.clone().unwrap_or_default();
        let native = self.native_tool_mode;
        let system = self.system_message(&task, native, allowed_tools);
        messages[0] = crate::message::ChatMessage::new("system", system);
    }

    /// The turn's system message: the cached stable prefix, then every part
    /// built per turn — the language line, the response format, the MCP
    /// servers' instructions, plan mode, delegation, an approved plan. The
    /// one place it is built: a turn's first request and a rebuild after the
    /// project files changed mid-turn both call this.
    pub(crate) fn system_message(
        &mut self,
        task: &str,
        native_tools: bool,
        allowed_tools: Option<&HashSet<String>>,
    ) -> String {
        with_care(self.system_sections(task, native_tools, allowed_tools))
    }

    /// Everything of [`Self::system_message`] before its last words.
    fn system_sections(
        &mut self,
        task: &str,
        native_tools: bool,
        allowed_tools: Option<&HashSet<String>>,
    ) -> String {
        // Build stable system content with caching.
        self.sync_session_grants();
        let instructions = self.instruction_scope().load();
        let (stable_content, hash) = self.build_stable_system_content(&instructions, allowed_tools);
        let cache_hit = self
            .cached_system_prompt
            .as_ref()
            .is_some_and(|c| c.input_hash == hash);
        let instruction_watch = std::sync::Arc::new(instructions.watch);
        if !cache_hit {
            self.cached_system_prompt = Some(CachedSystemPrompt {
                input_hash: hash,
                instruction_watch,
                content: stable_content,
            });
        } else if let Some(cache) = &mut self.cached_system_prompt {
            cache.instruction_watch = instruction_watch;
        }
        let mut system = self.cached_system_prompt.as_ref().unwrap().content.clone();
        if self.prompt_profile.spoken {
            system.push_str(&self.spoken_sections(allowed_tools));
            return system;
        }

        // A conversational companion (e.g. Yinyue) declares none of the "doing"
        // tools — no files, code, shell, delegation, or planning. It gets the
        // lean response block instead of the coding-framed one, so it talks
        // like a person, not a dev agent. (Whether the turn itself is wrapped
        // as a task is the profile's call — `task_bootstrap` — not the tool set's.)
        // Mission runs are never conversational, whatever their tool set: the
        // lean block's "just reply / never end with a status line" voice
        // countermands a mission's turn protocol (observed derailing the
        // dream mission's memory agent, whose tools are Memory-only).
        // At an app's place it goes by what she has in hand there, not by what
        // the directory reaches: she plays or teaches, she does not code.
        // A turn held to a level or kept off the host holds less than its
        // unrestricted set says: it goes by what it may call.
        let in_hand = self
            .offered_names_at_an_app(allowed_tools)
            .or_else(|| self.names_within_its_limits(allowed_tools));
        let held_tools = in_hand.as_ref().or(allowed_tools);
        let conversational = self.active_mission.is_none()
            && ![
                "Read",
                "Write",
                "Edit",
                "Bash",
                "Grep",
                "Glob",
                "Task",
                "EnterPlanMode",
                "UpdatePlan",
            ]
            .iter()
            .any(|t| held_tools.is_none_or(|s| s.contains(*t)));

        // Dynamic content appended after cached stable prefix.

        // A turn the person did not type answers in the Linggen language
        // (a mission's line already says so for all of it).
        // The turn's caller names its language first (`turn_language`), then
        // the page's message itself (`(lang en)`): an app in English answers
        // in English while Linggen is set to Chinese (2026-11-04: a road's
        // arrival told in Chinese under an English page).
        if self.active_mission.is_none() && engine_authored(task) {
            system.push_str("\n\n");
            let line = match (self.turn_language.as_deref(), named_language(task)) {
                (None, Some(tag)) => self.unprompted_language_line_in(&tag),
                _ => self.unprompted_language_line(),
            };
            system.push_str(&line);
        }

        // Check if tools are available — skip all tool-related prompt sections when empty.
        let has_tools = allowed_tools.is_none_or(|s| !s.is_empty());

        // --- Response Format ---
        if has_tools {
            if native_tools {
                // Native tool calling: model gets tool schemas via the API `tools` parameter.
                // Use a lightweight prompt with usage guidelines only (no JSON format
                // instructions). Sections that reference specific tools (AskUser, Plan
                // Mode, UpdatePlan, Task delegation) are appended only when those tools
                // are actually in `allowed_tools`. Advertising a tool the session can't
                // call wastes tokens and invites failed calls.
                let tool_allowed =
                    |name: &str| -> bool { held_tools.is_none_or(|s| s.contains(name)) };
                if conversational {
                    if let Some(lean) = self
                        .prompt_store
                        .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_LEAN)
                    {
                        system.push_str("\n\n");
                        system.push_str(lean);
                        if tool_allowed("AskUser") {
                            if let Some(b) = self
                                .prompt_store
                                .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_ASKUSER_BULLET)
                            {
                                system.push_str(b);
                            }
                        }
                    }
                } else if let Some(base) = self
                    .prompt_store
                    .get(crate::prompts::RESPONSE_FORMAT_NATIVE)
                {
                    system.push_str("\n\n");
                    system.push_str(base);
                    if tool_allowed("AskUser") {
                        if let Some(b) = self
                            .prompt_store
                            .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_ASKUSER_BULLET)
                        {
                            system.push_str(b);
                        }
                    }
                    if tool_allowed("ImageSearch") {
                        if let Some(b) = self
                            .prompt_store
                            .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_PICTURES_BULLET)
                        {
                            system.push_str(b);
                        }
                    }
                    if let Some(c) = self
                        .prompt_store
                        .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_CONVERSATIONAL)
                    {
                        system.push_str(c);
                    }
                    if tool_allowed("EnterPlanMode") {
                        if let Some(p) = self
                            .prompt_store
                            .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_PLAN_MODE)
                        {
                            system.push_str(p);
                        }
                    }
                    if tool_allowed("UpdatePlan") {
                        if let Some(u) = self
                            .prompt_store
                            .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_UPDATE_PLAN)
                        {
                            system.push_str(u);
                        }
                    }
                    if let Some(r) = self
                        .prompt_store
                        .get(crate::prompts::keys::RESPONSE_FORMAT_NATIVE_RULES_BASE)
                    {
                        system.push_str(r);
                    }
                }
            } else {
                // Legacy mode: inject JSON action format + inline tool schemas.
                let own: Vec<&str> = self.own_listed_tools().collect();
                let tools_json = self
                    .tools
                    .tool_schema_json(allowed_tools, &own, |t| self.is_withheld(t));
                if let Some(rendered) = self
                    .prompt_store
                    .render(crate::prompts::RESPONSE_FORMAT, &[("tools", &tools_json)])
                {
                    system.push_str("\n\n");
                    system.push_str(&rendered);
                }
            }
        }

        // --- MCP server instructions ---
        // A connected server states its own rules in `initialize.instructions`;
        // inject them for every server with at least one tool advertised in
        // this session — the same semantics Claude Code gives the field. This
        // replaced the engine's hand-copied [memory_protocol]: doctrine
        // travels with the server that owns it, identical on every host.
        if has_tools {
            let within = self.names_within_its_limits(allowed_tools);
            let advertised_from = within.as_ref().or(allowed_tools);
            for (server, text) in crate::mcp_client::registry().instructions() {
                let prefix = format!("mcp__{server}__");
                let advertised =
                    advertised_from.is_none_or(|s| s.iter().any(|t| t.starts_with(&prefix)));
                if advertised && !text.trim().is_empty() {
                    system.push_str(&format!(
                        "\n\n# MCP server `{server}` — its own usage instructions\n\n{}",
                        text.trim()
                    ));
                }
            }
        }

        // Plan mode: restrict to read-only tools and instruct the model to produce a plan.
        if has_tools && self.plan_mode {
            if let Some(content) = self.prompt_store.get(crate::prompts::PLAN_MODE) {
                system.push_str("\n\n");
                system.push_str(content);
            }
        }

        // Inject available agents for Task delegation (owner only).
        if has_tools
            && self.prompt_profile.include_delegation
            && !self.available_agents_metadata.is_empty()
        {
            let task_available = held_tools.is_none_or(|s| s.contains("Task"));
            if task_available {
                system.push_str(
                    &self
                        .prompt_store
                        .render_or_fallback(crate::prompts::keys::SYSTEM_DELEGATION_HEADER, &[]),
                );
                for (name, description) in &self.available_agents_metadata {
                    system.push_str(&self.prompt_store.render_or_fallback(
                        crate::prompts::keys::SYSTEM_DELEGATION_ENTRY,
                        &[
                            ("name", name.as_str()),
                            ("description", description.as_str()),
                        ],
                    ));
                }
                system.push('\n');
            }
        }

        // The apps whose actions `AppTool` reaches from here.
        if has_tools {
            if self.uses_catalogue(allowed_tools) {
                let in_hand = self.in_hand_names(allowed_tools);
                system.push_str(
                    &self
                        .prompt_store
                        .render_or_fallback("system-prompt.catalogue_header", &[]),
                );
                system.push_str(&self.catalogue(allowed_tools).directory(6000, &in_hand));
            } else {
                system.push_str(&self.app_index(allowed_tools));
            }
        }

        // If executing an approved plan, inject the plan into the prompt.
        if let Some(plan) = &self.plan {
            if plan.status == PlanStatus::Approved || plan.status == PlanStatus::Executing {
                if let Some(rendered) = self.prompt_store.render(
                    crate::prompts::PLAN_EXECUTE,
                    &[
                        ("plan_text", &plan.plan_text),
                        ("items", &plan.checklist_text()),
                    ],
                ) {
                    system.push_str("\n\n");
                    system.push_str(&rendered);
                }
            }
        }

        system
    }

    /// Build the initial message list and read-paths set for the structured agent loop.
    /// When `native_tools` is true, uses the native tool calling response format
    /// (no JSON action format instructions) instead of the legacy format.
    ///
    /// Building a prompt is not always having a turn — see [`PromptPurpose`].
    pub fn prepare_loop_messages(
        &mut self,
        task: &str,
        native_tools: bool,
        purpose: PromptPurpose,
    ) -> (Vec<ChatMessage>, Option<HashSet<String>>, HashSet<String>) {
        // Compute allowed tools early — needed for the response format schema.
        let mut allowed_tools = self.allowed_tool_names();
        if self.plan_mode {
            let read_only: HashSet<String> = [
                "Read",
                "Glob",
                "Grep",
                "WebSearch",
                "ImageSearch",
                "VideoSearch",
                "WebFetch",
                "AskUser",
                "ExitPlanMode",
                "Task",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            allowed_tools = Some(match allowed_tools {
                Some(existing) => existing.intersection(&read_only).cloned().collect(),
                None => read_only,
            });
        }

        // Apply config-level tool restrictions (mission tiers + consumer room settings).
        // Uses a single helper that computes the cascading intersection.
        if let Some(restrictions) = self.cfg.effective_tool_restrictions() {
            allowed_tools = Some(match allowed_tools {
                Some(existing) => existing.intersection(&restrictions).cloned().collect(),
                None => restrictions,
            });
        }
        self.drop_kept(&mut allowed_tools);
        // What the prompt speaks of is what is offered. A listed tool beyond
        // the turn's level stays in the set the call gates read, so that the
        // permission gate refuses it in its own words.
        let offered = allowed_tools.clone().map(|mut set| {
            set.retain(|t| !self.is_withheld(t));
            set
        });

        let mut system = self.system_message(task, native_tools, offered.as_ref());
        if self.prompt_profile.spoken {
            system.push_str(&self.spoken_now(offered.as_ref(), purpose));
        }

        let mut messages = vec![ChatMessage::new("system", system)];
        self.push_context_record(
            ContextType::System,
            Some("structured_loop_prompt".to_string()),
            None,
            None,
            messages[0].content.clone(),
            serde_json::json!({ "mode": "structured" }),
        );

        // Include chat history so the model has context of the current conversation.
        messages.extend(self.chat_history.clone());

        // The periodic "check whether the recent exchange produced anything
        // durable" nudge that used to fire here has been deleted — the
        // canonical Memory protocol block (`[memory_protocol]` in
        // system-prompt.toml) is already injected into every memory-enabled
        // session, and the nightly dream mission is the offline backstop.
        // A second nudge layer was redundant.

        for obs in &self.observations {
            messages.push(ChatMessage::new("user", self.observation_for_model(obs)));
        }

        // The turn's text reaches the model exactly once, as the final user
        // message. An autonomous run (mission, subagent, headless run) gets
        // its task framed as a task: the bootstrap wraps it with the
        // workspace listing and the step-by-step coda. A person's session
        // gets no wrapper at all — the chat runtime already appended their
        // message, labeled, to `chat_history`. Wrapping it a second time as
        // "Task: hi … explore the codebase before making changes" is what
        // turned a greeting into a coding job for a model that took the
        // wrapper literally (2026-09-08).
        let images = std::mem::take(&mut self.pending_images);
        if !images.is_empty() {
            tracing::info!(
                "Attaching {} inline image(s) to the turn ({} bytes total)",
                images.len(),
                images.iter().map(|i| i.len()).sum::<usize>()
            );
        }
        let turn_content = if self.prompt_profile.task_bootstrap {
            let ws_listing = workspace_listing(&self.cfg.ws_root);
            Some(
                self.prompt_store
                    .render(
                        crate::prompts::TASK_BOOTSTRAP,
                        &[
                            ("ws_root", &self.cfg.ws_root.display().to_string()),
                            ("platform", std::env::consts::OS),
                            ("role", &format!("{:?}", self.role)),
                            ("workspace_listing", &ws_listing),
                            ("task", task),
                        ],
                    )
                    .unwrap_or_else(|| {
                        format!(
                            "Autonomous agent loop started.\n\nWorkspace root: {}\nPlatform: {}\nCurrent Role: {:?}\n\nWorkspace contents:\n{}\n\nTask: {}",
                            self.cfg.ws_root.display(),
                            std::env::consts::OS,
                            self.role,
                            ws_listing,
                            task,
                        )
                    }),
            )
        } else if turn_already_delivered(&messages, task) {
            None
        } else {
            // A turn nobody appended: plan execution kicks off on a synthetic
            // task, and a headless caller may set `task` directly.
            Some(task.to_string())
        };
        match turn_content {
            Some(content) => {
                let msg = ChatMessage::new("user", content);
                messages.push(if images.is_empty() {
                    msg
                } else {
                    msg.with_images(images)
                });
            }
            None if !images.is_empty() => {
                // Images ride on the turn they came with, once. `messages` is
                // this loop's copy; in the kept history the turn stands with
                // a note per picture, so no later turn re-sends them
                // (`shown_images`).
                let count = images.len();
                attach_images_to_turn(&mut messages, images);
                crate::engine::shown_images::mark_sent(&mut self.chat_history, count);
            }
            None => {}
        }
        self.push_context_record(
            ContextType::UserInput,
            Some("structured_bootstrap".to_string()),
            Some("system".to_string()),
            self.agent_id.clone(),
            messages
                .last()
                .map(|m| m.content.clone())
                .unwrap_or_default(),
            serde_json::json!({ "source": "run_agent_loop" }),
        );

        // The room rides beside the turn, built per request, never in the
        // system prompt: its clock and idle time change every turn, and a
        // system prompt that changes is a cache that never hits. The world
        // is not built here: the turn kept it in the thread when it started
        // (`world::keep`). An export shows the block the next turn would
        // keep. A live voice has one instruction and nothing beside it: its
        // world is in there already (`spoken_now`).
        let beside = !self.prompt_profile.spoken;
        if let Some(room) = self
            .right_now_block(offered.as_ref())
            .filter(|_| beside)
        {
            insert_before_turn(&mut messages, ChatMessage::new("system", room));
        }
        // The agent's own notes ride the same way: hers alone, read fresh
        // for each request, never a row another member of the table reads.
        if let Some(notes) = self.notes_block(offered.as_ref()).filter(|_| beside) {
            insert_before_turn(&mut messages, ChatMessage::new("system", notes));
        }
        // A turn the person listens to says so beside it, never in the
        // system prompt: a switch of the talk's mode keeps the cache.
        if let Some(aloud) = self.aloud_note() {
            insert_before_turn(&mut messages, ChatMessage::new("system", aloud));
        }
        // What the turn's caller set beside it rides the same way.
        if let Some(note) = self.turn_note.clone().filter(|_| beside) {
            insert_before_turn(&mut messages, ChatMessage::new("system", note));
        }
        if beside && purpose == PromptPurpose::Preview {
            if let Some(world) = self.world_preview() {
                messages.push(ChatMessage::new("system", world));
            }
        }
        if let Some(note) = self.absent_companion_note(task).filter(|_| beside) {
            messages.push(ChatMessage::new("system", note));
        }
        if beside && self.typed_in_chinese(task) {
            let line = self
                .prompt_store
                .render_or_fallback(crate::prompts::keys::SYSTEM_LANGUAGE_OF_TURN, &[]);
            messages.push(ChatMessage::new("system", line));
        }

        // Pre-populate read_paths from prior context.
        let mut read_paths: HashSet<String> = HashSet::new();
        let base_dir = self.tools.builtins.cwd();
        let mut ingest_read_file_text = |text: &str| {
            if !text.contains("Read:") || text.contains("tool_error:") {
                return;
            }
            if let Some(start) = text.find("Read: ") {
                let path_part = &text[start + 6..];
                let raw_path = path_part.split_whitespace().next().unwrap_or("");
                if raw_path.is_empty() {
                    return;
                }
                let clean_path = raw_path
                    .trim_end_matches(')')
                    .trim_end_matches(',')
                    .trim_end_matches('.')
                    .to_string();
                if clean_path.is_empty() {
                    return;
                }
                read_paths.insert(clean_path.clone());
                if let Ok(abs) = base_dir.join(&clean_path).canonicalize() {
                    if let Ok(rel) = abs.strip_prefix(&base_dir) {
                        read_paths.insert(rel.to_string_lossy().to_string());
                    }
                }
            }
        };
        for obs in &self.observations {
            if obs.name == "Read" {
                ingest_read_file_text(&obs.content);
            }
        }
        for msg in &self.chat_history {
            ingest_read_file_text(&msg.content);
        }

        (messages, allowed_tools, read_paths)
    }

    /// This turn's read of the room, for a session that declares `sense` —
    /// `None` for every other.
    ///
    /// This block IS the `sense` tool's answer, handed over before it can be
    /// asked for. `sense` takes no arguments and reads only local state, so
    /// nothing the model says can change its result — which is what makes
    /// injecting it equivalent to the call, minus a whole model round trip.
    /// Measured on the companion: a turn that called `sense` cost two round
    /// trips (5-11s), and the first produced no text at all.
    ///
    /// Gated on the session EXPLICITLY declaring `sense`, never on an agent's
    /// name: an unrestricted tool set (`None` = everything allowed) must not
    /// pull presence data into every coding session. The machine's own
    /// readings are not here: they are the world block, kept in the thread
    /// of every session a person is in.
    ///
    /// Built per request, never kept in history — the next turn has its own.
    fn right_now_block(&self, allowed_tools: Option<&HashSet<String>>) -> Option<String> {
        // A whole set (`None`) holds `sense` for the companion alone: hers is
        // a person's companion's turn, Ling's is not one that reads the room.
        let offered = match allowed_tools {
            Some(set) => set.contains("sense"),
            None => self.tools.builtins.is_companion(),
        };
        if !offered || self.is_withheld("sense") {
            return None;
        }
        let now = tools::RightNow::gather(&self.tools.builtins)?;
        let block = self.prompt_store.render_or_fallback(
            crate::prompts::keys::SYSTEM_RIGHT_NOW_BLOCK,
            &[
                ("presence", now.state),
                ("idle", &humanize_secs(now.idle_seconds)),
                ("elsewhere", &elsewhere_line(&now)),
                ("active_runs", &now.active_runs.to_string()),
                ("runs_today", &now.runs_today.to_string()),
                ("local_time", &now.local_time),
                ("part_of_day", now.part_of_day),
            ],
        );
        Some(block.trim().to_string())
    }

    // -----------------------------------------------------------------------
    // Tool filtering
    // -----------------------------------------------------------------------

    /// The tools this turn may offer: the session's set, plus the agent's own
    /// notes when its own spec lists them — its notes follow it to every
    /// table it sits at. `None` is unrestricted: everything but the listed-only
    /// tools, and the agent's own notes ([`Self::own_note_tools`]) when its
    /// spec lists them.
    pub(crate) fn allowed_tool_names(&self) -> Option<HashSet<String>> {
        let mut allowed = self.session_tool_names()?;
        allowed.extend(self.own_note_tools().map(String::from));
        Some(allowed)
    }

    /// The note tools this agent's own spec lists. None for a stranger's
    /// session (a proxy room): the notes are the owner's.
    pub(crate) fn own_note_tools(&self) -> impl Iterator<Item = &'static str> + '_ {
        let listed = self
            .spec
            .as_ref()
            .map(|s| s.tools.as_slice())
            .unwrap_or_default();
        let owner = !self.prompt_profile.consumer_frame;
        crate::notes::TOOLS
            .into_iter()
            .filter(move |t| owner && listed.iter().any(|l| l == t))
    }

    /// The listed-only tools (`tools::is_listed_only`) this agent's own spec
    /// names beside a wildcard: its notes, and the companion's body and
    /// relay (`Express`, `answer_prompt`). An unrestricted set holds these
    /// and no other listed-only tool.
    pub(crate) fn own_listed_tools(&self) -> impl Iterator<Item = &'static str> + '_ {
        let listed = self
            .spec
            .as_ref()
            .map(|s| s.tools.as_slice())
            .unwrap_or_default();
        self.own_note_tools()
            .chain(["Express", "answer_prompt"].into_iter().filter(move |t| listed.iter().any(|l| l == t)))
    }

    /// Whether the agent's own spec lists the listed-only tool `name`, and
    /// an unrestricted set (`allowed` is `None`) therefore holds it too.
    pub(crate) fn holds_own_listed_tool(
        &self,
        allowed: Option<&HashSet<String>>,
        name: &str,
    ) -> bool {
        allowed.is_none() && self.own_listed_tools().any(|t| t == name)
    }

    fn session_tool_names(&self) -> Option<HashSet<String>> {
        // The companion's own turn holds her narrow set, wherever it stands
        // (`turn_place::toolset`).
        let place_tools = self.place_tools();
        let app = self.active_skill.as_ref().filter(|_| place_tools == PlaceTools::AppOnly);
        if let Some(own) = self.her_own_turn_tools(app) {
            let mut allowed: HashSet<String> =
                own.iter().flat_map(|tool| self.resolve_declared_tool(tool)).collect();
            if app.is_none() {
                self.add_owner_extras(&mut allowed);
            }
            return Some(allowed);
        }
        // When a skill is active and declares allowed-tools, those take
        // precedence — the agent can only use the tools the skill permits.
        // Not where the place adds them to hers (`turn_place::toolset`).
        if let Some(skill) = self
            .active_skill
            .as_ref()
            .filter(|_| place_tools == PlaceTools::AppOnly)
        {
            if let Some(ref tools_list) = skill.allowed_tools {
                if tools_list.is_empty() {
                    // allowed-tools: [] → no tools at all (not even Skill)
                    return Some(HashSet::new());
                }
                let mut allowed = tools_list
                    .iter()
                    .flat_map(|tool| self.resolve_declared_tool(tool))
                    .collect::<HashSet<String>>();
                // The active skill's own custom tools are always allowed.
                for td in &skill.tool_defs {
                    allowed.insert(td.name.clone());
                }
                // Skill tool is always allowed so the model can discover/invoke skills.
                allowed.insert("Skill".to_string());
                // A person can ask anyone to mute Yinyue.
                allowed.insert("Voice".to_string());
                // Core memory is curated by writing a `tier: "core"` row, not
                // by editing files, so the previous auto-grant of
                // Read/Write/Edit on `~/.linggen/memory/` is no longer
                // justified and has been removed. Skills that legitimately
                // need filesystem access must declare it through their own
                // permission surface.
                self.inject_memory_tools(&mut allowed);
                return Some(allowed);
            }
        }

        // The session's tool set: its lead's declared list — a member who
        // joined later uses it too (`session_tools`).
        let declared = match &self.session_tools {
            Some(lead_tools) => lead_tools.as_slice(),
            None => self.spec.as_ref()?.tools.as_slice(),
        };
        if declared.is_empty() {
            return None;
        }
        // Wildcard means unrestricted tool access.
        if declared.iter().any(|tool| tool.trim() == "*") {
            return None;
        }

        let mut allowed = declared
            .iter()
            .flat_map(|tool| self.resolve_declared_tool(tool))
            .collect::<HashSet<String>>();
        self.add_owner_extras(&mut allowed);
        if place_tools == PlaceTools::WithHers {
            allowed.extend(self.tools.skill_tools.keys().cloned());
        }
        Some(allowed)
    }

    /// Take the tools kept from this turn out of an explicit list. An
    /// unrestricted (`None`) list stays as it is — the execute gate
    /// (`tool_exec`) still refuses such a call.
    pub(crate) fn drop_kept(&self, allowed: &mut Option<HashSet<String>>) {
        if let Some(set) = allowed.as_mut() {
            set.retain(|t| !self.is_kept(t));
        }
    }

    /// The session's own withheld tools (`SessionMeta::withheld_tools`),
    /// withheld on top of what this turn's driver withheld: no member of the
    /// session is offered them, nor a run delegated from one. Read with them:
    /// whether the session takes a live talk (`tells_a_voice`).
    pub fn withhold_session_tools(
        &mut self,
        sessions: &crate::state_fs::sessions::SessionStore,
        session_id: Option<&str>,
    ) {
        let Some(sid) = session_id else {
            return;
        };
        if let Ok(Some(meta)) = sessions.get_session_meta(sid) {
            self.session_takes_a_talk = crate::engine::session_spec::takes_a_live_talk(&meta);
            self.session_withheld = meta.withheld_tools.into_iter().collect();
        }
    }

    /// Whether `tool` — under any of its names — is not offered to this turn:
    /// kept from it ([`Self::is_kept`]), or refused at its level whatever it
    /// is granted (`turn_place::level`). The gate refuses both by itself.
    pub fn is_withheld(&self, tool: &str) -> bool {
        let name = crate::engine::tools::canonical_tool_name(tool).unwrap_or(tool);
        self.is_kept(name) || self.beyond_its_level(name)
    }

    /// Whether `tool` — under any of its names, or as one of a withheld MCP
    /// server's (`mcp__memory`) — is kept from this turn, whatever its level.
    pub(crate) fn is_kept(&self, tool: &str) -> bool {
        let name = crate::engine::tools::canonical_tool_name(tool).unwrap_or(tool);
        self.not_in_a_voices_hand(name) || self.withheld_from_any_hand(name)
    }

    /// The same, but for what a live voice has in hand: why the tool the
    /// engine calls `name` is withheld from this turn, however it is held.
    pub(crate) fn withheld_from_any_hand(&self, name: &str) -> bool {
        // A mission, and the lead of an app's session held to that app's
        // tools, reach no app from outside the one they stand in.
        let held_to_app = self.is_app_session() && self.place_tools() == PlaceTools::AppOnly;
        (name == "AppTool" && (self.active_mission.is_some() || held_to_app))
            || self.off_host(name)
            || (name == crate::engine::tools::TELL_VOICE && !self.tells_a_voice())
            || (name == crate::engine::tools::HANG_UP && !self.may_hang_up())
            || self.kept_from_her(name)
            || self.session_spec.driver.withholds(name)
            || self
                .turn_tool_allowlist
                .as_ref()
                .is_some_and(|allowed| !allowed.contains(name))
            || self
                .withheld_tools
                .iter()
                .chain(&self.session_withheld)
                .any(|entry| crate::engine::tool_scope::entry_covers(entry, name))
    }

    /// The native tool definitions offered this turn: the allowed set's,
    /// less what is withheld — an unrestricted set (`None`) included — as the
    /// turn's driver is sent them: a live voice gets the short cards.
    pub fn offered_tool_definitions(
        &self,
        allowed: Option<&HashSet<String>>,
    ) -> Vec<serde_json::Value> {
        let defs = self.in_hand_definitions(allowed);
        match self.session_spec.driver {
            Driver::Typed => defs,
            Driver::LiveVoice => defs
                .into_iter()
                .map(super::catalogue::cards::for_a_voice)
                .chain(self.reached_instant(allowed).into_iter().map(|held| held.definition()))
                .collect(),
        }
    }

    /// The instant tools of other apps this turn's voice is given: hers
    /// (`turn_place::toolset::instant_elsewhere`), where the allowed set lets
    /// her reach an app.
    pub(crate) fn reached_instant(
        &self,
        allowed: Option<&HashSet<String>>,
    ) -> Vec<super::turn_place::InstantElsewhere<'_>> {
        match allowed.is_none_or(|set| self.is_tool_allowed(set, "AppTool")) {
            true => self.instant_elsewhere(),
            false => Vec::new(),
        }
    }

    /// The same, in full and under the engine's names: what is in hand
    /// (`turn_place::toolset::in_hand`) where the turn has a directory,
    /// everything it may call where it has none.
    pub(crate) fn in_hand_definitions(
        &self,
        allowed: Option<&HashSet<String>>,
    ) -> Vec<serde_json::Value> {
        let mut defs = self.callable_tool_definitions(allowed);
        if self.uses_catalogue(allowed) {
            defs.retain(|d| {
                d.pointer("/function/name")
                    .and_then(|n| n.as_str())
                    .is_some_and(|name| self.in_hand(name))
            });
            let wrappers = ["find_tools".to_string(), "use_tool".to_string()]
                .into_iter()
                .collect();
            defs.extend(self.tools.oai_tool_definitions(Some(&wrappers)));
        }
        defs
    }

    pub(crate) fn callable_tool_definitions(
        &self,
        allowed: Option<&HashSet<String>>,
    ) -> Vec<serde_json::Value> {
        let mut defs = self.tools.oai_tool_definitions(allowed);
        if allowed.is_none() {
            let own: Vec<&str> = self.own_listed_tools().collect();
            defs.extend(self.tools.own_tool_definitions(&own));
        }
        defs.retain(|d| {
            d.pointer("/function/name")
                .and_then(|n| n.as_str())
                .is_none_or(|n| !matches!(n, "find_tools" | "use_tool") && !self.is_withheld(n))
        });
        defs
    }

    /// What a declared (narrow) tool list gets beyond itself. Not `Skill`:
    /// a narrow set takes up no skill and its habits (2026-09-23: Yinyue
    /// loaded lingjing and copied Ling's AskUser) — it is in an unrestricted
    /// set already.
    fn add_owner_extras(&self, allowed: &mut HashSet<String>) {
        // A person can ask anyone to mute Yinyue.
        allowed.insert("Voice".to_string());
        // Where a talk may open, her text side tells her voice and may end the
        // talk (`is_withheld` keeps both from every other turn).
        allowed.insert(crate::engine::tools::TELL_VOICE.to_string());
        allowed.insert(crate::engine::tools::HANG_UP.to_string());
        self.inject_memory_tools(allowed);
    }

    /// One name a declaration can carry, resolved to what the model will be
    /// offered. Empty means the entry named nothing and is dropped.
    ///
    /// Three kinds of name reach here: a built-in (canonicalised, so an alias
    /// still resolves), a skill's own custom tool, and an MCP entry — either one
    /// qualified tool or a whole server, expanded through the same rule the
    /// scope sets use. That third arm is why memory can appear in an agent's
    /// `tools:` or a skill's `allowed-tools:` at all: before it, an
    /// `mcp__memory…` entry in either list was silently discarded, and a
    /// narrowed agent lost memory without a word about it.
    fn resolve_declared_tool(&self, tool: &str) -> Vec<String> {
        let built_in = tools::canonical_tool_names(tool);
        if !built_in.is_empty() {
            return built_in.into_iter().map(String::from).collect();
        }
        if self.tools.has_skill_tool(tool) {
            return vec![tool.to_string()];
        }
        if crate::mcp_client::is_mcp_tool(tool) {
            return crate::engine::tool_scope::expand_declaration(tool);
        }
        Vec::new()
    }

    /// Whether this turn keeps memory as the owner's own chat does — its
    /// section of the prompt, its tools, the reminder to save what is worth
    /// keeping: the session's memory is on, or the turn has Ling's whole set
    /// at an app's place. What is *recalled* there stays the app's
    /// (`PromptProfile::memory_app_dir`).
    pub fn carries_owner_memory(&self) -> bool {
        self.prompt_profile.include_memory || self.place_tools() == PlaceTools::WithHers
    }

    /// Memory tools are cross-cutting — they live outside any single agent's
    /// declared tool list, so owner sessions get them auto-injected. Mission /
    /// consumer sessions opt out ([`Self::carries_owner_memory`]).
    ///
    /// Which tools those *are* is read from the connected memory server, not
    /// listed here: ling-mem owns its own surface, and a version that adds a
    /// verb should not need an engine change to be reachable. A server that
    /// isn't connected injects nothing, which is the honest answer — the model
    /// is offered what actually exists.
    fn inject_memory_tools(&self, allowed: &mut HashSet<String>) {
        if !self.carries_owner_memory() {
            return;
        }
        for tool in crate::mcp_client::registry().advertised() {
            if tool.server == crate::mcp_client::BUILTIN_MEMORY {
                allowed.insert(tool.qualified);
            }
        }
    }

    pub(crate) fn is_tool_allowed(&self, allowed: &HashSet<String>, requested_tool: &str) -> bool {
        // Builtin tools: check via canonical name.
        if let Some(canonical) = tools::canonical_tool_name(requested_tool) {
            return allowed.contains(canonical);
        }
        // Skill tools: check by exact name.
        allowed.contains(requested_tool)
    }

    pub(crate) fn render_loop_breaker_prompt(template: &str, tool: &str) -> String {
        crate::prompts::PromptStore::substitute(template, &[("tool", tool)])
    }
}

/// The "Elsewhere" line of the right-now block: the Mac's own input clock
/// and the person's turns in coding tools — facts only, never what they typed.
fn elsewhere_line(now: &tools::RightNow) -> String {
    let mac = match now.mac_input_seconds {
        Some(secs) if secs < 60 => "Mac in use".to_string(),
        Some(secs) => format!("Mac untouched for {}", humanize_secs(secs)),
        None => "Mac input unknown".to_string(),
    };
    let tools: Vec<String> = now
        .elsewhere
        .iter()
        .map(|a| {
            let name =
                crate::host_plugins::Host::from_sighting_key(a.host).map_or(a.host, |h| h.name());
            format!(
                "{name}: {} turns in 30m, last {} ago",
                a.turns,
                humanize_secs(a.last_turn_seconds_ago)
            )
        })
        .collect();
    if tools.is_empty() {
        format!("{mac}; no coding-tool turns in 30m")
    } else {
        format!("{mac}; {}", tools.join("; "))
    }
}

/// Seconds as a person would say them — "40s", "12m", "2h 3m".
///
/// The companion reads this, so it must not sound like telemetry: "740" invites
/// her to recite a number, "12m" invites her to notice they stepped away.
fn humanize_secs(secs: u64) -> String {
    match secs {
        0..=89 => format!("{secs}s"),
        90..=3599 => format!("{}m", (secs + 30) / 60),
        _ => {
            let h = secs / 3600;
            let m = (secs % 3600) / 60;
            if m == 0 {
                format!("{h}h")
            } else {
                format!("{h}h {m}m")
            }
        }
    }
}

#[cfg(test)]
mod right_now_tests {
    use super::*;

    #[test]
    fn humanizes_the_way_a_person_would_say_it() {
        assert_eq!(humanize_secs(0), "0s");
        assert_eq!(humanize_secs(45), "45s");
        assert_eq!(humanize_secs(89), "89s");
        assert_eq!(humanize_secs(90), "2m"); // rounds to nearest minute
        assert_eq!(humanize_secs(740), "12m");
        assert_eq!(humanize_secs(3600), "1h");
        assert_eq!(humanize_secs(7380), "2h 3m");
    }
}

#[cfg(test)]
mod tests {
    use super::insert_before_turn;

    /// A turn's pictures go on the person's message, not on the world block
    /// the turn kept after it.
    #[test]
    fn pictures_ride_on_the_turn_not_the_world_note() {
        let mut m = vec![
            ChatMessage::new("user", "[Alex]: look"),
            ChatMessage::new("system", format!("{}- now", super::world::WORLD_HEADING)),
        ];
        assert!(super::turn_already_delivered(&m, "look"));
        super::attach_images_to_turn(&mut m, vec!["data:image/png;base64,AA".into()]);
        assert_eq!(m[0].images.len(), 1, "on the person's message");
        assert!(m[1].images.is_empty(), "never on the world note");
    }

    /// `TZ` names the zone when it names a known one; otherwise the system
    /// zone stands (`None` here).
    #[test]
    fn tz_names_the_zone_when_it_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let zi = dir.path().join("zoneinfo");
        std::fs::create_dir_all(zi.join("Europe")).unwrap();
        std::fs::write(zi.join("Europe/Lisbon"), "TZif").unwrap();
        std::fs::write(zi.join("UTC"), "TZif").unwrap();
        let zone = |tz: Option<&str>| super::tz_env_zone(tz, &zi);
        assert_eq!(zone(Some("UTC")).as_deref(), Some("UTC"));
        assert_eq!(
            zone(Some(":Europe/Lisbon")).as_deref(),
            Some("Europe/Lisbon")
        );
        let path = zi.join("Europe/Lisbon").display().to_string();
        assert_eq!(zone(Some(&path)).as_deref(), Some("Europe/Lisbon"));
        for none in [None, Some(""), Some("Mars/Olympus"), Some("../UTC")] {
            assert_eq!(zone(none), None, "{none:?}");
        }
    }
    use crate::message::ChatMessage;

    fn roles(messages: &[ChatMessage]) -> Vec<&str> {
        messages.iter().map(|m| m.role.as_str()).collect()
    }

    /// The system prompt stays what it was every turn; the turn's right-now
    /// note goes beside the turn, which still ends on the person's words.
    #[test]
    fn a_per_turn_note_sits_before_the_turn_never_in_the_system_prompt() {
        let turn = |text: &str, now: &str| {
            let mut m = vec![
                ChatMessage::new("system", "You are Yinyue."),
                ChatMessage::new("user", "hi"),
                ChatMessage::new("assistant", "hello"),
                ChatMessage::new("user", text),
            ];
            insert_before_turn(&mut m, ChatMessage::new("system", now));
            m
        };
        let (a, b) = (turn("first", "14:02"), turn("first", "14:09"));
        assert_eq!(a[0].content, b[0].content, "the system prompt holds");
        assert_eq!(roles(&a), ["system", "user", "assistant", "system", "user"]);
        assert_eq!(a.last().unwrap().content, "first");

        let mut no_turn = vec![ChatMessage::new("system", "s")];
        insert_before_turn(&mut no_turn, ChatMessage::new("system", "now"));
        assert_eq!(roles(&no_turn), ["system", "system"]);

        // A world block the turn kept after its words stays after them.
        let mut kept = vec![
            ChatMessage::new("system", "s"),
            ChatMessage::new("user", "first"),
            ChatMessage::new("system", "# World\n- disk"),
        ];
        insert_before_turn(&mut kept, ChatMessage::new("system", "room"));
        let order: Vec<&str> = kept.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(order, ["s", "room", "first", "# World\n- disk"]);
    }
}
