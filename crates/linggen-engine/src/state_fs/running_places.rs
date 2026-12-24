//! The place of each side's running turn in a session (`state_fs::side`),
//! kept while the turn runs: the text side's under the session's turn lock,
//! the voice's for a live talk. A typed turn at home beside a talk at an app
//! stamps its rows at home, and the talk's at the app.

use super::side::Side;
use super::turn_place::TurnPlace;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Each session's running turns' places, by side, while they run, each with
/// the number of its mark.
#[derive(Debug, Default, Clone)]
pub struct RunningPlaces {
    by_session: Arc<Mutex<HashMap<(String, Side), (TurnPlace, u64)>>>,
    /// The sessions with an open talk, in either mode, whose page ends it when
    /// Ling hangs up; one entry each, since a switch opens one before the last
    /// is gone.
    hang_up: Arc<Mutex<Vec<String>>>,
}

/// A talk Ling can hang up is open, until this is dropped.
#[derive(Debug)]
pub struct HangUpMark {
    open: Arc<Mutex<Vec<String>>>,
    session: String,
}

impl Drop for HangUpMark {
    fn drop(&mut self) {
        let mut open = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(at) = open.iter().position(|s| *s == self.session) {
            open.remove(at);
        }
    }
}

/// The next mark's number: one engine never gives two marks one number.
static NEXT_MARK: AtomicU64 = AtomicU64::new(1);

/// A running turn's place, kept until this is dropped.
#[derive(Debug)]
pub struct PlaceMark {
    places: RunningPlaces,
    key: (String, Side),
}

impl Drop for PlaceMark {
    fn drop(&mut self) {
        self.places.map().remove(&self.key);
    }
}

impl RunningPlaces {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<(String, Side), (TurnPlace, u64)>> {
        self.by_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A talk Ling can hang up opened in `session`, until the mark is dropped.
    pub fn takes_hang_up(&self, session: &str) -> HangUpMark {
        self.hang_up
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(session.to_string());
        HangUpMark { open: self.hang_up.clone(), session: session.to_string() }
    }

    pub fn can_hang_up(&self, session: &str) -> bool {
        self.hang_up
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|s| s == session)
    }

    /// Keep `place` as the place of `side`'s running turn in `session`,
    /// until the mark is dropped. `None` when that side's place is kept
    /// there already: whoever marked it first holds it for the whole turn.
    pub fn mark(&self, session: &str, side: Side, place: &TurnPlace) -> Option<PlaceMark> {
        let key = (session.to_string(), side);
        let mut map = self.map();
        if map.contains_key(&key) {
            return None;
        }
        map.insert(
            key.clone(),
            (place.clone(), NEXT_MARK.fetch_add(1, Ordering::Relaxed)),
        );
        Some(PlaceMark {
            places: self.clone(),
            key,
        })
    }

    /// The place of `side`'s turn running in `session`, when one is kept:
    /// where a row that side writes stands.
    pub fn of(&self, session: &str, side: Side) -> Option<TurnPlace> {
        self.map()
            .get(&(session.to_string(), side))
            .map(|(place, _)| place.clone())
    }

    /// The number of the mark `side`'s running turn holds in `session`: a
    /// new one at every mark, so what lasts one turn (the voice's: one live
    /// talk) is told from the next.
    pub fn mark_number(&self, session: &str, side: Side) -> Option<u64> {
        self.map()
            .get(&(session.to_string(), side))
            .map(|(_, number)| *number)
    }

    /// The place a page is told of what runs in `session`: the text side's
    /// turn, else a live talk. (Events carry no side; the chat shows the
    /// text side's work.)
    pub fn shown(&self, session: &str) -> Option<TurnPlace> {
        self.of(session, Side::Text)
            .or_else(|| self.of(session, Side::Voice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> TurnPlace {
        TurnPlace {
            skill: Some(name.to_string()),
            ..TurnPlace::home()
        }
    }

    /// The two sides keep a place each in one session; a page is told the
    /// text side's while it runs.
    #[test]
    fn each_side_keeps_its_own_place() {
        let places = RunningPlaces::default();
        let talk = places.mark("s", Side::Voice, &app("lingyu")).unwrap();
        assert!(places.mark("s", Side::Voice, &TurnPlace::home()).is_none());
        assert_eq!(places.shown("s"), Some(app("lingyu")));
        let typed = places.mark("s", Side::Text, &TurnPlace::home()).unwrap();
        assert_eq!(places.of("s", Side::Voice), Some(app("lingyu")));
        assert_eq!(places.of("s", Side::Text), Some(TurnPlace::home()));
        assert_eq!(places.shown("s"), Some(TurnPlace::home()));
        drop(typed);
        assert_eq!(places.shown("s"), Some(app("lingyu")));
        drop(talk);
        assert_eq!(places.shown("s"), None);
    }

    /// A switch opens the next talk before the last is let go: one is open
    /// until both are gone.
    #[test]
    fn a_talk_can_be_hung_up_while_one_is_open() {
        let places = RunningPlaces::default();
        let first = places.takes_hang_up("s");
        let second = places.takes_hang_up("s");
        drop(first);
        assert!(places.can_hang_up("s") && !places.can_hang_up("other"));
        drop(second);
        assert!(!places.can_hang_up("s"));
    }

    /// Every mark has a number of its own: a talk is told from the next.
    #[test]
    fn each_mark_has_its_own_number() {
        let places = RunningPlaces::default();
        let first = places.mark("s", Side::Voice, &TurnPlace::home()).unwrap();
        let one = places.mark_number("s", Side::Voice).unwrap();
        assert_eq!(places.mark_number("s", Side::Text), None);
        drop(first);
        assert_eq!(places.mark_number("s", Side::Voice), None);
        let _second = places.mark("s", Side::Voice, &TurnPlace::home()).unwrap();
        assert_ne!(places.mark_number("s", Side::Voice), Some(one));
    }
}
