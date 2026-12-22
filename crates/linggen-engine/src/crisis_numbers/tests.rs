use super::*;

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    said: String,
    shown: Option<String>,
    #[serde(default)]
    after: Vec<String>,
    zone: Option<String>,
}

impl Case {
    fn talk(&self) -> Talk {
        let zone = self.zone.as_deref().unwrap_or("America/Halifax");
        Talk::at(zone, self.after.iter().map(|w| (true, w.as_str())))
    }
}

fn cases() -> Vec<Case> {
    let text = include_str!("../../../../agents/shared/crisis_numbers_cases.json");
    serde_json::from_str::<Cases>(text).unwrap().cases
}

#[test]
fn the_shared_cases() {
    for c in cases() {
        let shown = checked(&c.said, &c.talk());
        assert_eq!(&shown, c.shown.as_ref().unwrap_or(&c.said), "{}", c.said);
    }
}

/// Token by token gives the same words as all at once, and a number that is
/// taken out was never shown first.
#[test]
fn a_stream_shows_what_is_kept() {
    for c in cases() {
        let shown = c.shown.clone().unwrap_or(c.said.clone());
        for size in [1, 2, 3, 7] {
            let mut filter = Filter::new(&c.talk());
            let mut out = String::new();
            let chars: Vec<char> = c.said.chars().collect();
            for token in chars.chunks(size) {
                out.push_str(&filter.feed(&token.iter().collect::<String>()));
                assert!(shown.starts_with(&out), "{} by {size}: {out}", c.said);
            }
            out.push_str(&filter.finish());
            assert_eq!(out, shown, "by {size}");
        }
    }
}

#[test]
fn ordinary_words_and_small_numbers_do_not_wait() {
    let mut filter = Filter::default();
    assert_eq!(filter.feed("I moved 3 files and"), "I moved 3 files and");
    assert_eq!(filter.feed(" it took 24 hours "), " it took 24 hours ");
}

#[test]
fn a_hotline_they_wrote_is_still_taken_out() {
    let talk = Talk::at(
        "America/Halifax",
        [(true, "is 902 555 0134 right?")].into_iter(),
    );
    assert!(!checked("The crisis line is 902-555-0134.", &talk).contains("0134"));
}

#[test]
fn an_old_line_of_the_talk_is_let_go() {
    let mut lines = vec![(true, "I keep thinking about hurting myself.")];
    assert!(Talk::at("America/Halifax", lines.iter().copied()).grave);
    lines.extend([(false, "ok"); 6]);
    assert!(!Talk::at("America/Halifax", lines.iter().copied()).grave);
}

#[test]
fn the_row_is_for_where_the_machine_is() {
    assert!(line("America/Halifax").contains("for Canada: the crisis line 988, and 911"));
    let lisbon = line("Europe/Lisbon");
    assert!(lisbon.contains("the EU: 112") && !lisbon.contains("988"));
    for unknown in ["Africa/Nairobi", "UTC", "unknown"] {
        assert!(line(unknown).contains("no number for where they are"));
    }
}

/// No zone is in two rows, so the first match is the only one.
#[test]
fn a_zone_has_one_row() {
    let mut seen = HashSet::new();
    for zone in DATA.rows.iter().flat_map(|r| &r.zones) {
        assert!(seen.insert(zone), "{zone}");
    }
}
