//! Pictures: drawing them (`GenerateImage`, doc/agent-spec.md), and the
//! picture helpers every tool shares ([`kind`], [`for_model`], [`sheet`]).
//! One source draws: Linggen Cloud (`account::cloud_picture`), for an
//! account that may spend on it. The tool is offered only then. The caller
//! gets PNG bytes and keeps them where they belong (the session's pictures,
//! or a skill's `data/pictures/`).

pub mod for_model;
pub mod kind;
pub mod sheet;

use crate::account::cloud_picture::{self, Size};
use anyhow::{bail, Result};

/// The tool's offer gate: `Ok` when a picture can be asked for now, else what
/// drawing needs and what is missing here, in one line.
pub fn offered() -> Result<(), String> {
    cloud_picture::usable().map_err(not_offered)
}

/// [`offered`]'s refusal, on the missing thing `missing` names.
fn not_offered(missing: &str) -> String {
    format!("draws pictures with Linggen Cloud; needs a Linggen subscription. Here: {missing}")
}

/// What to draw.
pub struct Ask {
    pub prompt: String,
    pub shape: Shape,
}

/// A drawn picture: PNG bytes, and how long it took.
pub struct Drawn {
    pub png: Vec<u8>,
    pub seconds: f64,
}

/// Who drew it, as a result names it.
pub const SOURCE: &str = "Linggen Cloud";

/// Draw one picture. A refusal is the error, in one line for the model.
pub async fn draw(ask: Ask) -> Result<Drawn> {
    let started = std::time::Instant::now();
    match cloud_picture::draw(&ask.prompt, ask.shape.size()).await {
        Ok(png) => Ok(Drawn {
            png,
            seconds: started.elapsed().as_secs_f64(),
        }),
        Err(why) => bail!("{}", why.line()),
    }
}

/// The shapes a caller may ask for, one per size the cloud draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Square,
    Portrait,
    Landscape,
}

impl Shape {
    pub fn parse(s: Option<&str>) -> Result<Self> {
        match s.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("square") => Ok(Shape::Square),
            Some("portrait") | Some("tall") => Ok(Shape::Portrait),
            Some("landscape") | Some("wide") => Ok(Shape::Landscape),
            Some(other) => bail!("shape must be square, portrait or landscape, not {other:?}"),
        }
    }

    fn size(self) -> Size {
        match self {
            Shape::Square => Size::Square,
            Shape::Portrait => Size::Portrait,
            Shape::Landscape => Size::Landscape,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_says_what_drawing_needs_in_one_line() {
        let why = not_offered("not signed in to Linggen");
        assert!(why.contains("Linggen Cloud") && why.contains("subscription"), "{why}");
        assert!(why.ends_with("Here: not signed in to Linggen"), "{why}");
        assert!(!why.contains('\n'), "one line: {why}");
    }

    #[test]
    fn shapes_parse() {
        assert_eq!(Shape::parse(None).unwrap(), Shape::Square);
        assert_eq!(Shape::parse(Some("wide")).unwrap(), Shape::Landscape);
        assert_eq!(Shape::parse(Some("Landscape")).unwrap(), Shape::Landscape);
        assert_eq!(Shape::parse(Some("portrait")).unwrap(), Shape::Portrait);
        assert!(Shape::parse(Some("huge")).is_err());
    }

    #[test]
    fn stems_are_url_safe() {
        assert_eq!(safe_stem("夫諸 1597 / plate"), "1597-plate");
        assert_eq!(safe_stem("  "), "picture");
        assert_eq!(safe_stem("iron_sword-2"), "iron_sword-2");
    }

    /// Lock: one picture source. Drawing is `account::cloud_picture`'s alone —
    /// the one file that names the site's picture route — and this module
    /// holds no drawing source of its own beside the shared helpers.
    #[test]
    fn linggen_cloud_is_the_one_picture_source() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut naming = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let code = std::fs::read_to_string(&path).unwrap();
                    let production = code.split("#[cfg(test)]").next().unwrap_or("");
                    if production.contains(concat!("/api", "/image")) {
                        naming.push(path.strip_prefix(&root).unwrap().display().to_string());
                    }
                }
            }
        }
        assert_eq!(naming, vec!["account/cloud_picture.rs"], "a second place asks for pictures");
        let mut here: Vec<String> = std::fs::read_dir(root.join("pictures"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        here.sort();
        assert_eq!(
            here,
            ["for_model.rs", "kind.rs", "mod.rs", "sheet.rs"],
            "a new file under pictures/: is it a second source? Drawing is Linggen Cloud's (doc/models.md)"
        );
        let code = include_str!("mod.rs");
        let production = &code[..code.find("#[cfg(test)]").unwrap()];
        assert_eq!(production.matches("cloud_picture::draw(").count(), 1, "one call draws");
    }
}
