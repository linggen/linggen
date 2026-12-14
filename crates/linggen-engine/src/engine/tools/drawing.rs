//! `GenerateImage`: draw one picture (`crate::pictures`) and hand it back
//! as a [`ToolResult::Picture`], which the session numbers and keeps like a
//! screenshot. In a skill the skill also gets its own copy under
//! `pictures/` of its data folder as the run's account has it
//! (`AppReach::data_dir`), for its page.

use super::builtin::GenerateImageArgs;
use super::{ToolResult, Tools};
use crate::account::data::{not_your_app, AppReach, DataAccount};
use crate::pictures::{self, Ask};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use std::path::Path;

/// What the chat shows under the picture.
const CAPTION_CHARS: usize = 120;

impl Tools {
    pub(crate) async fn generate_image(&self, args: GenerateImageArgs) -> Result<ToolResult> {
        if !pays_for_itself(self.data_account(), crate::account::data::this_mac()) {
            bail!("{NOT_YOUR_ALLOWANCE}");
        }
        let skill = self.active_skill().cloned();
        if skill.is_none() && self.session_id.is_none() {
            bail!("GenerateImage needs a conversation to keep the picture in.");
        }
        // Whose data of the skill this run reads and writes.
        let skill = match skill {
            Some((name, dir)) => {
                let reach = self
                    .reach_app(&name)
                    .ok_or_else(|| anyhow!(not_your_app(&name)))?;
                Some((reach, dir))
            }
            None => None,
        };
        let ask = Ask {
            prompt: args.prompt.clone(),
            shape: pictures::Shape::parse(args.shape.as_deref())?,
        };
        let drawn = pictures::draw(ask).await?;
        let saved = match &skill {
            Some((reach, dir)) => {
                Some(save_in_skill(reach, dir, args.name.as_deref(), &drawn.png).await?)
            }
            None => None,
        };
        Ok(ToolResult::Picture {
            base64: base64::engine::general_purpose::STANDARD.encode(&drawn.png),
            caption: caption(&args.prompt),
            source: pictures::SOURCE.to_string(),
            seconds: drawn.seconds,
            saved,
            id: String::new(),
        })
    }
}

/// A picture is paid from the allowance of the account this Mac is signed in
/// to (its key), so only a run of this Mac's own use draws; another account's
/// run (a household member's phone) is refused, as Linggen Cloud's read-aloud
/// is the owner's alone (`server::api::tts` `Source::readiness`). Whether the
/// Mac may spend at all is the offer's question (`pictures::offered`).
fn pays_for_itself(run: Option<DataAccount>, mac: DataAccount) -> bool {
    run.as_ref() == Some(&mac)
}

const NOT_YOUR_ALLOWANCE: &str = "Pictures are drawn on this Mac's own Linggen subscription, not available to another account.";

/// The skill's copy: `pictures/<name>.png` in the account's data folder of
/// it, as (url, path) — the page's `data/…` is served from that folder.
/// Without a name it gets a fresh one, so an older picture is never
/// overwritten.
async fn save_in_skill(
    reach: &AppReach,
    dir: &Path,
    name: Option<&str>,
    png: &[u8],
) -> Result<(String, String)> {
    let stem = match name.filter(|n| !n.trim().is_empty()) {
        Some(name) => pictures::safe_stem(name),
        None => format!("picture-{}", uuid::Uuid::new_v4().simple()),
    };
    let file = format!("pictures/{stem}.png");
    let path = reach.data_dir(dir).join(&file);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&path, png).await?;
    let url = format!("/apps/{}/data/{file}", reach.app());
    Ok((url, path.display().to_string()))
}

/// The prompt as a caption: whole words up to [`CAPTION_CHARS`], with `…`
/// when cut.
fn caption(prompt: &str) -> String {
    let prompt = prompt.trim();
    if prompt.chars().count() <= CAPTION_CHARS {
        return prompt.to_string();
    }
    let cut: String = prompt.chars().take(CAPTION_CHARS).collect();
    let words = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", words.trim_end_matches([',', ';', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_long_prompt_is_cut_at_a_word() {
        assert_eq!(caption(" a coffee machine "), "a coffee machine");
        let long = format!("{} enamel, small glass cup", "word ".repeat(23));
        let cut = caption(&long);
        assert!(cut.ends_with("word…"), "{cut}");
        assert!(cut.chars().count() <= CAPTION_CHARS + 1);
    }

    #[test]
    fn only_the_macs_own_account_draws_on_its_allowance() {
        let mac = DataAccount::Account("u-home".into());
        assert!(pays_for_itself(Some(mac.clone()), mac.clone()));
        assert!(!pays_for_itself(Some(DataAccount::Account("u-friend".into())), mac.clone()));
        assert!(!pays_for_itself(None, mac));
        assert!(!pays_for_itself(Some(DataAccount::Account("u-friend".into())), DataAccount::Local));
        assert!(NOT_YOUR_ALLOWANCE.split_whitespace().count() <= 20);
    }

    #[tokio::test]
    async fn a_skill_keeps_its_own_copy() {
        let dir = tempfile::tempdir().unwrap();
        let home = AppReach::for_test("game");
        let (url, path) = save_in_skill(&home, dir.path(), Some("fu zhu"), b"png")
            .await
            .unwrap();
        assert_eq!(url, "/apps/game/data/pictures/fu-zhu.png");
        assert_eq!(std::fs::read(path).unwrap(), b"png");
    }

    #[tokio::test]
    async fn another_accounts_copy_is_in_its_own_data_folder() {
        let (dir, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let other = AppReach::for_test_own("game", root.path().to_path_buf());
        let (url, path) = save_in_skill(&other, dir.path(), Some("fox"), b"png")
            .await
            .unwrap();
        assert_eq!(url, "/apps/game/data/pictures/fox.png");
        assert_eq!(
            PathBuf::from(path),
            other.data_dir(dir.path()).join("pictures/fox.png")
        );
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "nothing in the skill's folder"
        );
    }
}
