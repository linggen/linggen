//! Drawing pictures (`GenerateImage`, doc/agent-spec.md). Two sources, in
//! order: ChatGPT's image generation on the person's ChatGPT sign-in
//! ([`chatgpt`]), else the local FLUX lane on a Mac that can carry it
//! ([`local`]). The tool is offered only when one of them can draw here.
//! Either way the caller gets PNG bytes and keeps them where they belong
//! (the session's pictures, or a skill's `data/pictures/`).

pub mod chatgpt;
pub mod for_model;
pub mod kind;
pub mod local;
pub mod sheet;

use crate::account::data::{AppReach, AppRoot};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Who draws a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    ChatGpt,
    ThisMac,
}

impl Source {
    /// The source to use: ChatGPT when signed in, else this Mac when its
    /// lane passes, else none (the tool is not offered).
    pub fn pick(chatgpt_signed_in: bool, lane_ok: bool) -> Option<Self> {
        if chatgpt_signed_in {
            return Some(Source::ChatGpt);
        }
        lane_ok.then_some(Source::ThisMac)
    }

    /// Select a requested source without silently substituting another.
    pub fn select(model: Option<&str>, signed_in: bool, lane: Result<(), String>) -> Result<Self> {
        match model.unwrap_or("auto") {
            "auto" => Self::pick(signed_in, lane.is_ok())
                .ok_or_else(|| anyhow::anyhow!(offer(signed_in, lane).unwrap_err())),
            "chatgpt" if signed_in => Ok(Self::ChatGpt),
            "chatgpt" => bail!("ChatGPT drawing requires a ChatGPT sign-in in Settings → Models."),
            "local" => {
                lane.map_err(|reason| anyhow::anyhow!("this Mac cannot draw pictures: {reason}"))?;
                Ok(Self::ThisMac)
            }
            other => bail!("model must be auto, chatgpt, or local, not {other:?}"),
        }
    }

    pub fn id(self) -> &'static str {
        match self { Self::ChatGpt => "chatgpt", Self::ThisMac => "local" }
    }

    /// How a result names it.
    pub fn label(self) -> &'static str {
        match self {
            Source::ChatGpt => "ChatGPT",
            Source::ThisMac => "this Mac",
        }
    }
}

/// The tool's offer gate: `Ok` when something here can draw, else what
/// drawing needs and what this machine lacks, in one line.
pub fn offered() -> Result<(), String> {
    offer(
        crate::provider::codex_auth::chatgpt_signed_in(),
        crate::runtime::lane_verdict(&crate::runtime::PICTURES_LANE),
    )
}

/// [`offered`] on given facts: a ChatGPT sign-in, and the pictures lane's
/// verdict (its `Err` is the gate's own reason).
fn offer(chatgpt_signed_in: bool, lane: Result<(), String>) -> Result<(), String> {
    if Source::pick(chatgpt_signed_in, lane.is_ok()).is_some() {
        return Ok(());
    }
    let need = crate::runtime::PICTURES_LANE;
    let this_mac = lane.err().unwrap_or_default();
    Err(format!(
        "draws pictures; needs a ChatGPT sign-in, or an Apple Silicon Mac with {} GB of memory and {} GB free disk. Here: not signed in to ChatGPT, and the picture lane {this_mac}",
        need.min_memory_gb, need.disk_gb
    ))
}

/// What to draw.
pub struct Ask {
    pub prompt: String,
    pub shape: Shape,
    /// A picture whose pose and shape to keep.
    pub reference: Option<PathBuf>,
    pub seed: u64,
}

/// A drawn picture: PNG bytes and how it was made.
pub struct Drawn {
    pub png: Vec<u8>,
    pub source: Source,
    pub seconds: f64,
    /// The seed, when the source takes one (this Mac).
    pub seed: Option<u64>,
}

/// Draw one picture with `source`.
pub async fn draw(source: Source, ask: Ask) -> Result<Drawn> {
    match source {
        Source::ChatGpt => chatgpt::draw(&ask).await,
        Source::ThisMac => local::draw(ask).await,
    }
}

/// The shapes a caller may ask for. Each source maps them to its own sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Square,
    Landscape,
}

impl Shape {
    pub fn parse(s: Option<&str>) -> Result<Self> {
        match s.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("square") => Ok(Shape::Square),
            Some("landscape") | Some("wide") => Ok(Shape::Landscape),
            Some(other) => bail!("shape must be square or landscape, not {other:?}"),
        }
    }
}

/// A file stem safe for a URL and a folder: ASCII letters, digits, `-`,
/// `_`; anything else becomes `-`; empty falls back to `picture`.
pub fn safe_stem(name: &str) -> String {
    let mut stem = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            stem.push(c);
        } else if !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem = stem.trim_matches('-').to_string();
    if stem.is_empty() {
        "picture".to_string()
    } else {
        stem.chars().take(64).collect()
    }
}

/// Resolve a reference picture the caller named: relative to the skill's
/// folder `skill_dir`, `data/…` in the data folder of it as `reach`'s account
/// has it. It must stay inside — the tool never reads outside the skill, nor
/// another account's data of it.
pub fn reference_inside(reach: &AppReach, skill_dir: &Path, reference: &str) -> Result<PathBuf> {
    let rel = Path::new(reference.trim_start_matches('/'));
    let data = reach.data_dir(skill_dir);
    let candidate = match rel.strip_prefix("data") {
        Ok(rest) => data.join(rest),
        Err(_) => skill_dir.join(rel),
    };
    let real = candidate
        .canonicalize()
        .with_context(|| format!("reference picture not found: {reference}"))?;
    let within = |dir: &Path| dir.canonicalize().is_ok_and(|dir| real.starts_with(dir));
    let shipped = within(skill_dir) && !within(&AppRoot::Existing.data_dir(skill_dir));
    if !shipped && !within(&data) {
        bail!("reference must be a file inside the skill's folder");
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatgpt_first_then_this_mac_else_nothing() {
        assert_eq!(Source::pick(true, true), Some(Source::ChatGpt));
        assert_eq!(Source::pick(true, false), Some(Source::ChatGpt));
        assert_eq!(Source::pick(false, true), Some(Source::ThisMac));
        assert_eq!(
            Source::pick(false, false),
            None,
            "nothing draws: not offered"
        );
    }

    #[test]
    fn explicit_selection_never_falls_back() {
        let unavailable = || Err("insufficient memory".to_string());
        assert_eq!(Source::select(None, true, Ok(())).unwrap(), Source::ChatGpt);
        assert_eq!(
            Source::select(Some("auto"), false, Ok(())).unwrap(),
            Source::ThisMac
        );
        assert!(Source::select(None, false, unavailable()).is_err());
        assert_eq!(
            Source::select(Some("local"), true, Ok(())).unwrap(),
            Source::ThisMac
        );
        assert_eq!(
            Source::select(Some("chatgpt"), true, unavailable()).unwrap(),
            Source::ChatGpt
        );
        assert!(Source::select(Some("chatgpt"), false, Ok(()))
            .unwrap_err()
            .to_string()
            .contains("sign-in"));
        assert!(Source::select(Some("local"), true, unavailable())
            .unwrap_err()
            .to_string()
            .contains("insufficient memory"));
        assert!(Source::select(Some("unknown"), true, Ok(())).is_err());
    }

    #[test]
    fn the_reason_names_both_ways_and_what_this_machine_lacks() {
        let small = Err("needs 16 GB of memory, this Mac has 8 GB".to_string());
        let why = offer(false, small.clone()).unwrap_err();
        assert!(why.contains("ChatGPT sign-in"), "{why}");
        let need = crate::runtime::PICTURES_LANE;
        let mac = format!(
            "Apple Silicon Mac with {} GB of memory and {} GB free disk",
            need.min_memory_gb, need.disk_gb
        );
        assert!(why.contains(&mac), "{why}");
        assert!(
            why.ends_with("the picture lane needs 16 GB of memory, this Mac has 8 GB"),
            "{why}"
        );
        assert!(!why.contains('\n'), "one line: {why}");
        assert_eq!(offer(true, small), Ok(()), "signed in: offered");
        assert_eq!(offer(false, Ok(())), Ok(()), "the lane passes: offered");
    }

    #[test]
    fn shapes_parse() {
        assert_eq!(Shape::parse(None).unwrap(), Shape::Square);
        assert_eq!(Shape::parse(Some("wide")).unwrap(), Shape::Landscape);
        assert_eq!(Shape::parse(Some("Landscape")).unwrap(), Shape::Landscape);
        assert!(Shape::parse(Some("huge")).is_err());
    }

    #[test]
    fn stems_are_url_safe() {
        assert_eq!(safe_stem("夫諸 1597 / plate"), "1597-plate");
        assert_eq!(safe_stem("  "), "picture");
        assert_eq!(safe_stem("iron_sword-2"), "iron_sword-2");
    }

    #[test]
    fn reference_stays_inside_the_skill() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plate.jpg"), b"x").unwrap();
        let home = AppReach::for_test("game");
        assert!(reference_inside(&home, dir.path(), "plate.jpg").is_ok());
        assert!(reference_inside(&home, dir.path(), "../plate.jpg").is_err());
        assert!(reference_inside(&home, dir.path(), "missing.jpg").is_err());
    }

    #[test]
    fn a_reference_in_the_data_folder_is_the_accounts_own() {
        let (dir, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let home = AppReach::for_test("game");
        let other = AppReach::for_test_own("game", root.path().to_path_buf());
        for (reach, name) in [(&home, "theirs.jpg"), (&other, "mine.jpg")] {
            let data = reach.data_dir(dir.path());
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join(name), b"x").unwrap();
        }
        std::fs::write(dir.path().join("plate.jpg"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("art")).unwrap();
        assert!(reference_inside(&home, dir.path(), "data/theirs.jpg").is_ok());
        assert!(reference_inside(&other, dir.path(), "data/mine.jpg").is_ok());
        assert!(reference_inside(&other, dir.path(), "plate.jpg").is_ok());
        for named in ["data/theirs.jpg", "art/../data/theirs.jpg", "Data/theirs.jpg"] {
            assert!(reference_inside(&other, dir.path(), named).is_err(), "{named}");
        }
    }
}
