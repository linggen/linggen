//! Who a turn speaks with: the name their account holds, and whose Mac it
//! runs on. Whose Mac, told to one that speaks with somebody else: in
//! a typed turn's system prompt, a live voice's instruction and a light turn.
//! Which turns those are is `session_policy::host_is_theirs`'s to say; a
//! room's guest has a frame of their own (`consumer_frame`).

use super::join_sections;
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

    /// The name of the turn's account, the one the chat shows over the
    /// person's lines (`/api/user/name`), so that she says the same. None
    /// while the account holds none: core memory names them then, in both.
    pub(super) fn their_name_note(&self) -> Option<String> {
        if self.prompt_profile.consumer_frame {
            return None;
        }
        let name = crate::account::preferred::known(&self.tools.builtins.data_account()?)?;
        let name = serde_json::to_string(&name).ok()?;
        Some(
            self.prompt_store
                .render_or_fallback(keys::SYSTEM_THEIR_NAME, &[("name", &name)])
                .trim()
                .to_string(),
        )
    }

    /// Who she speaks with and on whose Mac, for the end of a system prompt.
    pub(super) fn with_whom(&self) -> String {
        join_sections([
            self.their_name_note().unwrap_or_default(),
            self.whose_mac_note().unwrap_or_default(),
        ])
    }
}
