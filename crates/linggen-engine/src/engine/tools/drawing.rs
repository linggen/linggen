//! `GenerateImage`: draw one picture (`crate::pictures`) and hand it back
//! as a [`ToolResult::Picture`], which the session numbers and keeps like a
//! screenshot. In a skill the skill also gets its own copy under
//! `pictures/` of its data folder as the run's account has it
//! (`AppReach::data_dir`), for its page.

use super::builtin::GenerateImageArgs;
use super::{ToolResult, Tools};
use crate::account::data::{not_your_app, AppReach};
use crate::pictures::{self, Ask, Source};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use std::path::{Path, PathBuf};

/// What the chat shows under the picture.
const CAPTION_CHARS: usize = 120;

impl Tools {
    pub(crate) async fn generate_image(&self, args: GenerateImageArgs) -> Result<ToolResult> {
        let default = match self.get_manager() {
            Some(manager) => manager.get_config_snapshot().await.uses.draw,
            None => None,
        };
        let source = Source::select(
            args.model.as_deref().or(default.as_deref()),
            crate::provider::codex_auth::chatgpt_signed_in(),
            crate::runtime::lane_verdict(&crate::runtime::PICTURES_LANE),
        )?;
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
        if source == Source::ThisMac {
            if let Some(line) = local_lane_not_ready()? {
                return Ok(ToolResult::Success(line));
            }
        }
        let ask = Ask {
            prompt: args.prompt.clone(),
            shape: pictures::Shape::parse(args.shape.as_deref())?,
            reference: reference_for(skill.as_ref(), args.reference.as_deref())?,
            seed: args.seed.unwrap_or_else(clock_seed),
        };
        let drawn = pictures::draw(source, ask).await?;
        let saved = match &skill {
            Some((reach, dir)) => {
                Some(save_in_skill(reach, dir, args.name.as_deref(), &drawn.png).await?)
            }
            None => None,
        };
        Ok(ToolResult::Picture {
            base64: base64::engine::general_purpose::STANDARD.encode(&drawn.png),
            caption: caption(&args.prompt),
            source: drawn.source.label().to_string(),
            seconds: drawn.seconds,
            seed: drawn.seed,
            saved,
            id: String::new(),
        })
    }
}

/// This Mac draws only once its lane is installed: the first call starts
/// the install and says so in one line.
fn local_lane_not_ready() -> Result<Option<String>> {
    if let Err(reason) = crate::runtime::lane_gate(&crate::runtime::PICTURES_LANE) {
        bail!("this Mac cannot draw pictures: {reason}");
    }
    if crate::runtime::pictures_ready() {
        return Ok(None);
    }
    // What the last try said of itself (why it gave up, or that it is trying
    // again) comes before the generic line.
    let said = crate::runtime::pictures_note();
    crate::runtime::ensure_pictures_in_background();
    Ok(Some(picture_line(said.as_ref())))
}

/// What the first call tells: the install is starting; or why the last try
/// gave up (a call starts another try, so the advice is to ask again), or that
/// one is retrying. At most 20 words (`hf_fetch_tests`).
const PICTURE_AGAIN: &str = "Trying once more; ask again in a few minutes.";

fn picture_line(said: Option<&crate::hf_fetch::Note>) -> String {
    match said {
        Some(note) => note.told(crate::runtime::what_is_fetched(crate::runtime::PICTURE_MODEL), PICTURE_AGAIN),
        None => "The picture model is being installed on this Mac (about 5 GB). Try again in a few minutes.".to_string(),
    }
}

/// A reference picture is a file inside the active skill, as the run's
/// account has it; outside a skill there is none to name.
fn reference_for(
    skill: Option<&(AppReach, PathBuf)>,
    reference: Option<&str>,
) -> Result<Option<PathBuf>> {
    let Some(reference) = reference.filter(|r| !r.trim().is_empty()) else {
        return Ok(None);
    };
    let Some((reach, dir)) = skill else {
        bail!("A reference picture works only inside a skill.");
    };
    Ok(Some(pictures::reference_inside(reach, dir, reference)?))
}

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

fn clock_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() % 1_000_000)
        .unwrap_or(7)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_prompt_is_cut_at_a_word() {
        assert_eq!(caption(" a coffee machine "), "a coffee machine");
        let long = format!("{} enamel, small glass cup", "word ".repeat(23));
        let cut = caption(&long);
        assert!(cut.ends_with("word…"), "{cut}");
        assert!(cut.chars().count() <= CAPTION_CHARS + 1);
    }

    #[test]
    fn a_reference_needs_a_skill() {
        assert!(reference_for(None, None).unwrap().is_none());
        assert!(reference_for(None, Some("  ")).unwrap().is_none());
        let err = reference_for(None, Some("plate.png"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("only inside a skill"), "{err}");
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
