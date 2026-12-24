//! What a live voice is told, where a typed turn's prompt says it at length:
//! the parts `PromptProfile::spoken` turns on or puts in place of another
//! (doc/session.md § Typed or spoken). The order of the whole is the
//! builder's (`super::system_message`); the texts are `prompts/voice.toml`.

use super::{join_sections, PromptPurpose, Soul};
use crate::engine::AgentEngine;
use crate::prompts::keys;
use std::collections::HashSet;

impl AgentEngine {
    /// Who she is and where she stands: the soul without its working manuals,
    /// the place as a typed turn gets it, and the line on language.
    pub(super) fn spoken_persona(&self, mut soul: Soul) -> String {
        soul.body = without_manuals(&soul.body);
        let mut prompt = join_sections([
            soul.identity.clone(),
            self.soul_body(&soul),
            self.place_section().unwrap_or_default(),
        ]);
        let app = self.active_skill.as_ref().filter(|_| self.is_lead());
        // What the page says goes on here stands in for the app's manual: that
        // one is for a typed turn, and two guides to one talk contradict.
        match (self.turn_place_text.as_deref(), app) {
            (Some(text), _) => {
                let here = app
                    .map(|app| format!("{}. {}", app.name, app.description))
                    .unwrap_or_default();
                prompt.push_str(
                    &self.voice_text(keys::VOICE_PLACE, &[("app", &here), ("text", text)]),
                );
            }
            (None, Some(app)) => prompt.push_str(&self.active_skill_section(app)),
            (None, None) => {}
        }
        if let Some(note) = self.whose_mac_note() {
            prompt.push_str("\n\n");
            prompt.push_str(&note);
        }
        let language = crate::language::display_name(&crate::language::effective());
        prompt.push_str(&self.voice_text(keys::VOICE_LANGUAGE, &[("language", &language)]));
        prompt
    }

    /// What Linggen is, their apps in a line each, how she speaks here, and
    /// the instant tools she has: her place's, then those of the other apps
    /// she may reach. No directory: what she does not hold, her text side
    /// does (design § 5.1).
    pub(super) fn spoken_sections(&self, allowed: Option<&HashSet<String>>) -> String {
        let mut out = self.voice_text(keys::VOICE_LINGGEN, &[]);
        let apps: Vec<String> = self
            .apps_here()
            .iter()
            .map(|(app, line)| format!("- {app}: {line}"))
            .collect();
        if !apps.is_empty() {
            out.push_str(&self.voice_text(keys::VOICE_APPS, &[("apps", &apps.join("\n"))]));
        }
        out.push_str(&self.voice_text(keys::VOICE_MANNER, &[]));
        let place = self.active_skill.as_ref().map(|app| app.live.instant.clone());
        let mut instant = place.unwrap_or_default();
        instant.extend(self.reached_instant(allowed).into_iter().map(|held| held.name));
        if !instant.is_empty() {
            out.push_str(&self.voice_text(keys::VOICE_INSTANT, &[("tools", &instant.join(", "))]));
        }
        if let Some(project) = self.coding_project() {
            out.push_str(&self.voice_text(keys::VOICE_PROJECT, &[("project", &project)]));
        }
        out
    }

    /// The project a coding session (its folder a project, `preset::codes`) is in, by its folder's
    /// name: the one line a realtime voice is told of it.
    fn coding_project(&self) -> Option<String> {
        self.session_spec().work?;
        let folder = self.tools.builtins.cwd();
        let name = folder.file_name()?.to_string_lossy().trim().to_string();
        (!name.is_empty()).then_some(name)
    }

    /// The note beside a turn the person listens to (`TurnSettings::aloud`),
    /// with what of her last reply they did not hear; none on any other
    /// turn. Never in the system prompt: a talk that switches modes keeps
    /// the prompt's cache.
    pub(crate) fn aloud_note(&self) -> Option<String> {
        if !self.turn_aloud {
            return None;
        }
        let mut note = self.voice_text(keys::VOICE_ALOUD, &[]);
        if let Some(unheard) = &self.turn_unheard {
            note.push_str(&self.voice_text(keys::VOICE_UNHEARD, &[("unheard", unheard)]));
        }
        Some(note)
    }

    /// The silent check of a line that handed nothing over. The page sends it
    /// as one reply's own instruction, so it is never part of hers.
    pub(crate) fn promise_check(&self) -> String {
        self.voice_text(keys::VOICE_PROMISE, &[])
    }

    /// The hour the talk is opened, and the world as of then.
    pub(super) fn spoken_now(
        &self,
        allowed: Option<&HashSet<String>>,
        purpose: PromptPurpose,
    ) -> String {
        let now = chrono::Local::now()
            .format("%A, %Y-%m-%d, %H:%M")
            .to_string();
        let zone = super::local_timezone();
        let mut out = self.voice_text(keys::VOICE_NOW, &[("now", &now), ("zone", &zone)]);
        if let Some(world) = self.world_note(allowed, purpose) {
            out.push_str("\n\n");
            out.push_str(&world);
        }
        if let Some(note) = self.left_alone_note() {
            out.push_str("\n\n");
            out.push_str(&note);
        }
        out
    }

    fn voice_text(&self, key: &str, vars: &[(&str, &str)]) -> String {
        self.prompt_store.render_or_fallback(key, vars)
    }
}

/// A soul's body without its `###` parts: how to hand work to a helper, to
/// plan, to write memory. Those are manuals for tools her text side holds;
/// every `##` part, who she is, stays word for word.
pub(super) fn without_manuals(body: &str) -> String {
    let mut manual = false;
    let kept = body.lines().filter(|line| {
        match line.split_once(' ').map(|(marks, _)| marks) {
            Some("###") => manual = true,
            Some("#" | "##") => manual = false,
            _ => {}
        }
        !manual
    });
    kept.collect::<Vec<_>>().join("\n").trim_end().to_string()
}

#[cfg(test)]
mod tests;
