//! What a live voice is told, where a typed turn's prompt says it at length:
//! the parts `PromptProfile::spoken` turns on or puts in place of another
//! (doc/session.md § Typed or spoken). The order of the whole is the
//! builder's (`super::system_message`); the texts are `prompts/voice.toml`.

use super::{join_sections, PromptPurpose, Soul};
use crate::engine::catalogue::Shorten;
use crate::engine::AgentEngine;
use crate::prompts::keys;
use std::collections::HashSet;

/// The most characters of directory a live voice carries; a typed turn's is
/// 6000. Past it the folders fall back to their tools' names, then to a count.
const DIRECTORY_CHARS: usize = 3000;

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
                let here = app.map(|app| format!("{}. {}", app.name, app.description)).unwrap_or_default();
                prompt.push_str(&self.voice_text(keys::VOICE_PLACE, &[("app", &here), ("text", text)]));
            }
            (None, Some(app)) => prompt.push_str(&self.active_skill_section(app)),
            (None, None) => {}
        }
        let language = crate::language::display_name(&crate::language::effective());
        prompt.push_str(&self.voice_text(keys::VOICE_LANGUAGE, &[("language", &language)]));
        prompt
    }

    /// What Linggen is, how she speaks here, and the tools she reaches
    /// through the directory.
    pub(super) fn spoken_sections(&self, allowed: Option<&HashSet<String>>) -> String {
        let in_hand = self.in_hand_names(allowed);
        let listed = self.uses_catalogue(allowed).then(|| self.catalogue(allowed)).unwrap_or_default();
        let mut out = self.voice_text(keys::VOICE_LINGGEN, &[]);
        if in_hand.contains("WebFetch") {
            out.push_str(&self.voice_text(keys::VOICE_GUIDE, &[]));
        }
        let apps: Vec<String> = listed.apps().iter().map(|(app, line)| format!("- {app}: {line}")).collect();
        if !apps.is_empty() {
            out.push_str(&self.voice_text(keys::VOICE_APPS, &[("apps", &apps.join("\n"))]));
        }
        out.push_str(&self.voice_text(keys::VOICE_MANNER, &[]));
        let directory = listed.directory_shortened(DIRECTORY_CHARS, &in_hand, Shorten::LinesBeforeNames);
        if !directory.is_empty() {
            out.push_str(&self.voice_text(keys::VOICE_DIRECTORY, &[]));
            out.push_str(&directory);
        }
        out
    }

    /// The hour the talk is opened, and the world as of then.
    pub(super) fn spoken_now(&self, allowed: Option<&HashSet<String>>, purpose: PromptPurpose) -> String {
        let now = chrono::Local::now().format("%A, %Y-%m-%d, %H:%M").to_string();
        let zone = super::local_timezone();
        let mut out = self.voice_text(keys::VOICE_NOW, &[("now", &now), ("zone", &zone)]);
        if let Some(world) = self.world_note(allowed, purpose) {
            out.push_str("\n\n");
            out.push_str(&world);
        }
        out
    }

    fn voice_text(&self, key: &str, vars: &[(&str, &str)]) -> String {
        self.prompt_store.render_or_fallback(key, vars)
    }
}

/// A soul's body without its `###` parts: how to hand work to a helper, to
/// plan, to write memory. Those are manuals for tools a live voice reaches
/// through the directory; every `##` part, who she is, stays word for word.
fn without_manuals(body: &str) -> String {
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
