//! What one photo is: its parts, and whether this Mac holds all of them.
//!
//! A phone deletes a photo whole: the picture as the person sees it, a Live
//! Photo's movie, the original under an edit, the other shots of a burst. So
//! the phone says what each photo is made of (`photos.jsonl`, one line per
//! photo), and [`missing`] alone says whether a deletion would lose any of it.
//! Contract: `linggen-mobile/doc/shifu.md`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The picture as the person sees it: always there, and named plainly.
pub(crate) const CURRENT: &str = "current";

/// One file of a photo. `sha256` is `None` when the phone could not read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Part {
    pub role: String,
    pub sha256: Option<String>,
    #[serde(default)]
    pub byte_size: u64,
    /// The name iOS gives this file; only its extension names the copy here.
    #[serde(default)]
    pub filename: String,
}

/// One photo on a phone, as that phone last declared it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Photo {
    pub local_id: String,
    /// The name it was taken under.
    #[serde(default)]
    pub filename: String,
    pub parts: Vec<Part>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Value>,
}

impl Photo {
    pub(crate) fn owner(&self) -> Option<&str> {
        self.by.as_ref()?.get("device")?.as_str()
    }

    /// The part holding these bytes, the picture itself first.
    pub(crate) fn part_of(&self, sha: &str) -> Option<&Part> {
        let holds = |p: &&Part| p.sha256.as_deref() == Some(sha);
        self.parts
            .iter()
            .filter(|p| p.role == CURRENT)
            .find(holds)
            .or_else(|| self.parts.iter().find(holds))
    }

    /// The stem its files share: `IMG_4021`.
    pub(crate) fn stem(&self) -> String {
        split_name(&super::sanitize_filename(&self.filename)).0
    }
}

/// The copies this Mac holds now: sha → its file.
pub(crate) type Archive = HashMap<String, PathBuf>;

/// THE rule: what of this photo a deletion on the phone would lose, by role.
/// `None`: nobody said what it is made of, so nothing can be told. Backed up
/// is an empty list and nothing else ([`whole`]).
pub(crate) fn missing<'a>(photo: Option<&'a Photo>, archive: &Archive) -> Option<Vec<&'a str>> {
    let photo = photo.filter(|p| p.parts.iter().any(|part| part.role == CURRENT))?;
    Some(
        photo
            .parts
            .iter()
            .filter(|p| {
                !p.sha256
                    .as_ref()
                    .is_some_and(|sha| archive.contains_key(sha))
            })
            .map(|p| p.role.as_str())
            .collect(),
    )
}

/// Everything deleting this photo would take from the phone is in the archive.
pub(crate) fn whole(photo: Option<&Photo>, archive: &Archive) -> bool {
    missing(photo, archive).is_some_and(|m| m.is_empty())
}

/// What a part's file adds to the photo's stem, before the extension. The
/// roles with a name of their own are here; any other names itself (`2`, the
/// second file of a pair; `burst1`), so a part no one foresaw has a name too.
fn suffix(role: &str) -> String {
    match role {
        CURRENT | "movie" | "recipe" => String::new(),
        "original" | "original-movie" => "-original".into(),
        other => format!("-{}", super::sanitize_filename(other)),
    }
}

/// `stem` and extension (with its dot) of a file name.
pub(crate) fn split_name(name: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (name.to_string(), String::new()),
    }
}

/// What follows the stem in a part's name: `.HEIC`, `-original.HEIC`, `.AAE`.
pub(crate) fn tail(part: &Part) -> String {
    let ext = match part.role.as_str() {
        "recipe" => ".AAE".to_string(),
        _ => split_name(&super::sanitize_filename(&part.filename)).1,
    };
    format!("{}{ext}", suffix(&part.role))
}

/// The stem an archived part was filed under, whatever scheme named it.
pub(crate) fn stem_of(dest: &Path, role: &str) -> Option<String> {
    let stem = dest.file_stem()?.to_str()?;
    Some(
        stem.strip_suffix(suffix(role).as_str())
            .unwrap_or(stem)
            .to_string(),
    )
}

/// A staged row's path: `wireless/<localId>` for the picture, and
/// `wireless/<localId>#<role>` for each other part.
pub(crate) fn wire_path(local_id: &str, role: &str) -> String {
    match role {
        CURRENT => format!("{}{local_id}", super::WIRELESS_PREFIX),
        role => format!("{}{local_id}#{role}", super::WIRELESS_PREFIX),
    }
}

/// The photo a staged row belongs to, and its role there; `None` for a row of
/// the cable's.
pub(crate) fn of_row(row: &Value) -> Option<(&str, &str)> {
    let rest = row
        .get("path")?
        .as_str()?
        .strip_prefix(super::WIRELESS_PREFIX)?;
    Some(rest.split_once('#').unwrap_or((rest, CURRENT)))
}

/// Every photo as last declared: a later line replaces an earlier one.
pub(crate) fn declared(rows: Vec<Value>) -> HashMap<String, Photo> {
    rows.into_iter()
        .filter_map(|r| serde_json::from_value::<Photo>(r).ok())
        .map(|p| (p.local_id.clone(), p))
        .collect()
}

/// The movies beside archived pictures that no row speaks of: an earlier
/// cable backup copied a Live Photo's movie and did not record it.
pub(crate) fn unrecorded_movies(recorded: &HashSet<PathBuf>) -> Vec<PathBuf> {
    const PICTURES: &[&str] = &["heic", "heif", "jpg", "jpeg", "png"];
    let is_picture = |p: &&PathBuf| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| PICTURES.contains(&e.to_ascii_lowercase().as_str()))
    };
    let mut found: Vec<PathBuf> = recorded
        .iter()
        .filter(is_picture)
        .filter_map(|p| {
            ["MOV", "mov"]
                .iter()
                .map(|ext| p.with_extension(ext))
                .find(|m| m.is_file())
        })
        .filter(|m| {
            !["MOV", "mov"]
                .iter()
                .any(|e| recorded.contains(&m.with_extension(e)))
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(role: &str, sha: Option<&str>, filename: &str) -> Part {
        Part {
            role: role.into(),
            sha256: sha.map(Into::into),
            byte_size: 1,
            filename: filename.into(),
        }
    }

    fn photo(parts: Vec<Part>) -> Photo {
        Photo {
            local_id: "p".into(),
            filename: "IMG_4021.HEIC".into(),
            parts,
            by: None,
        }
    }

    fn archive(shas: &[&str]) -> Archive {
        shas.iter()
            .map(|s| (s.to_string(), PathBuf::from("/x")))
            .collect()
    }

    #[test]
    fn whole_is_every_declared_part_in_the_archive_and_nothing_less() {
        let live = |movie| {
            photo(vec![
                part(CURRENT, Some("a"), "x.heic"),
                part("movie", movie, "x.mov"),
            ])
        };
        for (what, p, shas, yes) in [
            (
                "nobody said what it is made of",
                None,
                &["a", "m"][..],
                false,
            ),
            (
                "it names no picture",
                Some(photo(vec![part("movie", Some("m"), "")])),
                &["a", "m"],
                false,
            ),
            ("it names nothing", Some(photo(vec![])), &["a", "m"], false),
            (
                "a part could not be read",
                Some(live(None)),
                &["a", "m"],
                false,
            ),
            (
                "a part is not archived, or its file is gone",
                Some(live(Some("m"))),
                &["a"],
                false,
            ),
            (
                "only the movie is archived",
                Some(live(Some("m"))),
                &["m"],
                false,
            ),
            ("all there", Some(live(Some("m"))), &["a", "m"], true),
        ] {
            assert_eq!(whole(p.as_ref(), &archive(shas)), yes, "{what}");
        }
        assert_eq!(
            missing(Some(&live(Some("m"))), &archive(&["a"])),
            Some(vec!["movie"])
        );
        assert_eq!(missing(None, &archive(&["a"])), None);
    }

    #[test]
    fn the_plain_name_is_the_picture_they_know() {
        for (role, file, name) in [
            (CURRENT, "FullSizeRender.jpg", "IMG_4021.jpg"),
            ("movie", "IMG_4021.MOV", "IMG_4021.MOV"),
            ("original", "IMG_4021.HEIC", "IMG_4021-original.HEIC"),
            ("original-movie", "IMG_4021.MOV", "IMG_4021-original.MOV"),
            ("recipe", "Adjustments.plist", "IMG_4021.AAE"),
            ("2", "IMG_4021.DNG", "IMG_4021-2.DNG"),
            ("burst1", "IMG_4022.HEIC", "IMG_4021-burst1.HEIC"),
            ("../x", "y", "IMG_4021-_x"),
        ] {
            let p = photo(vec![]);
            assert_eq!(
                format!("{}{}", p.stem(), tail(&part(role, None, file))),
                name
            );
        }
        assert_eq!(
            stem_of(Path::new("/b/IMG_4021-original.HEIC"), "original").as_deref(),
            Some("IMG_4021")
        );
        assert_eq!(
            stem_of(Path::new("/b/x_o_IMG_1.HEIC"), CURRENT).as_deref(),
            Some("x_o_IMG_1")
        );
    }

    #[test]
    fn a_row_names_its_photo_and_its_role() {
        for role in [CURRENT, "movie", "2"] {
            let row = serde_json::json!({ "path": wire_path("AB/L0/001", role) });
            assert_eq!(of_row(&row), Some(("AB/L0/001", role)));
        }
        assert_eq!(
            of_row(&serde_json::json!({"path": "/DCIM/100APPLE/IMG_1.HEIC"})),
            None
        );
    }
}
