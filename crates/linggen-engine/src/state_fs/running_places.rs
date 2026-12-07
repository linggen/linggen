//! The place of each side's running turn in a session (`state_fs::side`),
//! kept while the turn runs: the text side's under the session's turn lock,
//! the voice's for a live talk. A typed turn at home beside a talk at an app
//! stamps its rows at home, and the talk's at the app.

use super::side::Side;
use super::turn_place::TurnPlace;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Each session's running turns' places, by side, while they run.
#[derive(Debug, Default, Clone)]
pub struct RunningPlaces {
    by_session: Arc<Mutex<HashMap<(String, Side), TurnPlace>>>,
}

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
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<(String, Side), TurnPlace>> {
        self.by_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
        map.insert(key.clone(), place.clone());
        Some(PlaceMark {
            places: self.clone(),
            key,
        })
    }

    /// The place of `side`'s turn running in `session`, when one is kept:
    /// where a row that side writes stands.
    pub fn of(&self, session: &str, side: Side) -> Option<TurnPlace> {
        self.map().get(&(session.to_string(), side)).cloned()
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
}
