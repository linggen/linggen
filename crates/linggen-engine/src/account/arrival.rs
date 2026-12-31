//! A sign-in arrives with a key: whether this computer simply takes it, or
//! asks first. The one place that decides it, for the web UI's callback and
//! `ling account login` alike; `save_account` is private to this module's
//! parent, so there is no other way in.
//!
//! The account this computer used before is the one signed in, else the one
//! that signed out last (`accounts/last.json`), else the home account. The
//! same account, or a first one, is taken at once. Another one waits as a
//! [`Switch`]: until the person says yes, the sign-in here and its data stay
//! as they are.

use super::{config_from_me, data, fetch_me, load_account, AccountConfig};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What became of a key that arrived.
pub enum Arrival {
    /// Signed in.
    In(AccountConfig),
    /// Another account than before: the person is asked.
    Asks(Switch),
}

/// The account used here before. No id: a key from before ids were kept, of
/// which the site says nothing now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Used {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    /// How the person knows it: its name and address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

impl Used {
    fn of(config: &AccountConfig) -> Self {
        Used {
            account: config.user_id.clone(),
            label: label_of(config),
        }
    }
}

/// Take the key of a finished sign-in. An error leaves everything as it was.
pub async fn arrive(token: String) -> Result<Arrival> {
    let me = fetch_me(&token).await;
    let Some(before) = used_before().await else {
        // A first sign-in succeeds even when the profile cannot be read.
        let config = config_from_me(token, &me.unwrap_or_default());
        super::save_account(&config)?;
        return Ok(Arrival::In(config));
    };
    let config = config_from_me(token, &me.unwrap_or_default());
    if config.user_id.is_none() {
        super::revoke(&config.api_token).await;
        anyhow::bail!(if crate::language::in_chinese() {
            "没能确认这是哪个账号，这里什么都没变，请再试一次。"
        } else {
            "Could not check which account this is. Nothing changed here. Please try again."
        });
    }
    if config.user_id == before.account {
        super::save_account(&config)?;
        return Ok(Arrival::In(config));
    }
    Ok(Arrival::Asks(Switch { before, config }))
}

/// Another account's sign-in, waiting for the person's word.
pub struct Switch {
    before: Used,
    config: AccountConfig,
}

impl Switch {
    /// The question, in the person's language.
    pub fn question(&self) -> String {
        self.question_in(crate::language::in_chinese())
    }

    fn question_in(&self, chinese: bool) -> String {
        let mac = cfg!(target_os = "macos");
        let or = |label: Option<String>, en: &str, zh: &str| {
            label.unwrap_or_else(|| if chinese { zh } else { en }.to_string())
        };
        let from = or(self.before.label.clone(), "another account", "另一个账号");
        let to = or(label_of(&self.config), "this account", "这个账号");
        if chinese {
            let here = if mac { "这台 Mac" } else { "这台电脑" };
            format!("{here} 之前用的是 {from}，现在要换成 {to} 吗？")
        } else {
            let here = if mac { "Mac" } else { "computer" };
            format!("This {here} was using {from}. Switch to {to}?")
        }
    }

    /// Yes: this computer is the new account's from now on, and the key it
    /// had before is revoked, as a sign-out does.
    pub async fn agree(self) -> Result<AccountConfig> {
        let old = load_account();
        super::save_account(&self.config)?;
        super::forget_readings();
        if let Some(old) = old {
            super::revoke(&old.api_token).await;
        }
        Ok(self.config)
    }

    /// No: the key that arrived is revoked, and nothing here has changed.
    pub async fn refuse(self) {
        super::revoke(&self.config.api_token).await;
    }
}

/// "Alex (alex@example.com)", or what there is of it. The address tells two
/// accounts of one person apart.
fn label_of(config: &AccountConfig) -> Option<String> {
    let said = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    match (said(&config.user_name), said(&config.user_email)) {
        (Some(name), Some(email)) if name != email => Some(format!("{name} ({email})")),
        (name, email) => name.or(email),
    }
}

async fn used_before() -> Option<Used> {
    if let Some(mut config) = load_account() {
        // Kept by an earlier version: ask the site for what it did not keep.
        if config.user_id.is_none() || config.user_email.is_none() {
            if let Ok(me) = fetch_me(&config.api_token).await {
                config = config_from_me(config.api_token, &me);
            }
        }
        return Some(Used::of(&config));
    }
    if let Some(last) = last_used() {
        return Some(last);
    }
    match data::home() {
        Some(data::DataAccount::Account(id)) => Some(Used {
            account: Some(id),
            label: None,
        }),
        _ => None,
    }
}

// ---- the account that signed out last ------------------------------------

fn last_path() -> PathBuf {
    data::accounts_dir().join("last.json")
}

fn last_used() -> Option<Used> {
    let text = std::fs::read_to_string(last_path()).ok()?;
    let last: Used = serde_json::from_str(&text).ok()?;
    last.account.is_some().then_some(last)
}

/// `config` is signing out: remember whose it was, never its key.
pub(super) fn remember(config: &AccountConfig) -> Result<()> {
    if config.user_id.is_none() {
        return Ok(());
    }
    let path = last_path();
    std::fs::create_dir_all(data::accounts_dir()).context("create accounts")?;
    std::fs::write(&path, serde_json::to_vec_pretty(&Used::of(config))?)
        .context("write last.json")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(name: Option<&str>, email: Option<&str>) -> AccountConfig {
        AccountConfig {
            api_token: "usr_x".into(),
            user_id: Some("u".into()),
            user_name: name.map(String::from),
            user_email: email.map(String::from),
            avatar_url: None,
        }
    }

    fn switch(before: Option<&str>, to: AccountConfig) -> Switch {
        Switch {
            before: Used {
                account: Some("u-old".into()),
                label: before.map(String::from),
            },
            config: to,
        }
    }

    #[test]
    fn the_question_names_both_accounts_in_both_languages() {
        let s = switch(
            Some("Alex (alex@example.com)"),
            account(Some("Alex"), Some("alex@work.example")),
        );
        for (chinese, words) in [(false, "Switch to"), (true, "现在要换成")] {
            let said = s.question_in(chinese);
            assert!(said.contains(words), "{said}");
            assert!(said.contains("Alex (alex@example.com)"), "{said}");
            assert!(said.contains("Alex (alex@work.example)"), "{said}");
            assert!(said.split_whitespace().count() <= 20, "{said}");
        }
    }

    #[test]
    fn an_account_with_no_name_kept_is_still_asked_about() {
        let s = switch(None, account(None, Some("alex@example.com")));
        assert!(s
            .question_in(false)
            .contains("was using another account. Switch to alex@example.com?"));
        assert!(s.question_in(true).contains("之前用的是 另一个账号"));
    }
}
