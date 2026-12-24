//! Whose Mac a turn runs on, told to one that speaks with somebody else: in
//! a typed turn's system prompt, a live voice's instruction and a light turn.
//! Which turns those are is `session_policy::host_is_theirs`'s to say; a
//! room's guest has a frame of their own (`consumer_frame`).

use crate::engine::session_policy::Whose;
use crate::engine::AgentEngine;
use crate::prompts::keys;

impl AgentEngine {
    /// Whether this Mac's host is not the turn's.
    pub(crate) fn someone_elses_mac(&self) -> bool {
        !self.tools.builtins.host_is_theirs()
    }

    pub(super) fn whose_mac_note(&self) -> Option<String> {
        if !self.someone_elses_mac() || self.prompt_profile.consumer_frame {
            return None;
        }
        let key = match self.session_spec().policy.as_ref()?.whose {
            Whose::Account(_) => keys::SYSTEM_OTHERS_MAC,
            Whose::NoAccount => keys::SYSTEM_SIGNED_OUT_MAC,
            Whose::ThisMac => return None,
        };
        Some(
            self.prompt_store
                .render_or_fallback(key, &[])
                .trim()
                .to_string(),
        )
    }
}
