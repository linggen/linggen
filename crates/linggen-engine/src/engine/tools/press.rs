//! Ling presses a button of an app's open page: who may, whose page, and
//! how long it is waited for. The desk itself is `engine::page_press`.

use super::{ToolResult, Tools};
use crate::engine::page_press::{press, Seat};
use crate::engine::skill::launch::page_url;
use crate::engine::skill_tool::SkillToolDef;
use anyhow::Result;
use serde_json::Value;
use std::time::Duration;

/// The longest a page is waited for, whatever its tool declares.
const LONGEST: Duration = Duration::from_secs(60);

impl Tools {
    /// Press the button `tool` names on `app`'s open page on this Mac, and
    /// hand back the page's own word. The one way a press is made: a tool
    /// the turn holds, `AppTool` and a live voice all come here, once the
    /// permission gate let them.
    ///
    /// It holds no lock of the app: the page runs the app's own commands
    /// while it does what its button does.
    pub(crate) async fn press_button(
        &self,
        app: &str,
        tool: &SkillToolDef,
        args: Value,
    ) -> Result<ToolResult> {
        self.may_press()?;
        let reached = self.reach_app(app).and_then(|_| self.data_account());
        let Some(account) = reached else {
            anyhow::bail!("{}", crate::account::data::not_your_app(app));
        };
        let button = tool.press.as_deref().unwrap_or_default();
        let skill = match self.get_manager() {
            Some(manager) => manager.skills.get_skill(app).await,
            None => None,
        };
        let open = || {
            let page = skill.as_ref().and_then(|s| Some((s, s.app.as_ref()?)));
            page.is_some_and(|(s, a)| self.send_launch(s, a, page_url(s, a), None))
        };
        let seat = Seat {
            app: app.to_string(),
            account,
        };
        let wait = Duration::from_millis(tool.timeout_ms).min(LONGEST);
        // "Not done, and why" is a word to tell the person, not a failed call:
        // a failure asks the model to try again.
        let word = press(&seat, button, args, wait, open).await;
        Ok(ToolResult::Success(
            word.unwrap_or_else(|why| why.to_string()),
        ))
    }

    /// Whether this turn may press a button at all: it answers the person's
    /// own words, said at this Mac, and it is not Yinyue's.
    fn may_press(&self) -> Result<()> {
        if self.is_companion() {
            anyhow::bail!("not pressed: a page's buttons are Ling's, not yours");
        }
        if !self.answers_a_person() {
            anyhow::bail!("not pressed: only in a turn that answers the person's own words");
        }
        if !self.at_this_mac || !self.host_is_theirs() {
            anyhow::bail!("not pressed: that page is on the Mac, and they are not asking from it");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::data::DataAccount;
    use crate::engine::page_press::{answer, stand, Said};
    use crate::engine::session_policy::{SessionPolicy, Whose};
    use serde_json::json;

    fn tool() -> SkillToolDef {
        serde_norway::from_str(
            "name: Begin\ndescription: d\npress: begin\ntier: edit\ntimeout_ms: 5000\n",
        )
        .unwrap()
    }

    fn asked_here() -> Tools {
        let mut tools = Tools::new(std::env::temp_dir()).unwrap();
        tools.person_spoke = true;
        tools.at_this_mac = true;
        tools
    }

    async fn said(tools: &Tools, app: &str) -> Result<String, String> {
        match tools.press_button(app, &tool(), json!({})).await {
            Ok(ToolResult::Success(text)) => Ok(text),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The page's word is what she is told, and with no page to press she is
    /// told that.
    #[tokio::test]
    async fn she_is_told_what_the_page_says() {
        let app = "press-word";
        let why = said(&asked_here(), app).await.unwrap();
        assert!(why.contains("nothing was pressed"), "{why}");
        let seat = Seat {
            app: app.into(),
            account: crate::account::data::this_mac(),
        };
        tokio::spawn(async move {
            let press = stand(&seat, "tab", true, LONGEST).await.unwrap();
            assert_eq!(press.button, "begin");
            answer(
                &seat,
                &press.id,
                Said {
                    done: true,
                    said: "It runs.".into(),
                },
            );
        });
        tokio::task::yield_now().await;
        assert_eq!(said(&asked_here(), app).await.unwrap(), "It runs.");
    }

    /// No one presses but Ling, answering the person's own words, said at
    /// this Mac, in this Mac's own account.
    #[tokio::test]
    async fn who_may_press() {
        let app = "press-who";
        let seat = Seat {
            app: app.into(),
            account: crate::account::data::this_mac(),
        };
        let page = tokio::spawn(async move { stand(&seat, "tab", true, LONGEST).await });
        tokio::task::yield_now().await;
        let of = |change: fn(&mut Tools)| {
            let mut tools = asked_here();
            change(&mut tools);
            tools
        };
        let theirs = |t: &mut Tools| {
            let mut policy = SessionPolicy::default();
            policy.whose = Whose::Account(DataAccount::Account("u-other".into()));
            t.session_policy = Some(policy);
        };
        for (who, tools) in [
            ("a mission, a look, a task", of(|t| t.person_spoke = false)),
            ("a delegate", of(|t| t.delegated_session = true)),
            ("a phone or a remote page", of(|t| t.at_this_mac = false)),
            ("another account", of(theirs)),
            (
                "Yinyue",
                of(|t| t.agent_id = Some(crate::engine::agent::COMPANION_AGENT_ID.into())),
            ),
        ] {
            let why = said(&tools, app).await.expect_err(who);
            assert!(why.starts_with("not pressed"), "{who}: {why}");
        }
        assert!(!page.is_finished(), "nothing reached the page");
        page.abort();
    }
}
