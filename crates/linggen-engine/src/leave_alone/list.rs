//! One account's list, and how two copies of it become one.

use super::names::{named, names_in, usable};
use super::said::{openings, refuses, Opening};
use chrono::{DateTime, Days, FixedOffset, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// How many of the matters asked about once are kept, the newest; what the
/// person asked not to have raised is all kept.
const ASKED_KEPT: usize = 40;
/// How many of them a prompt names.
const ASKED_TOLD: usize = 8;
/// How many ids that are gone are kept, the newest.
const GONE_KEPT: usize = 1000;
/// Unasked this many days after its day, a promise is over.
const PROMISE_KEPT_DAYS: u64 = 2;

/// How a matter came to be left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum No {
    /// It was asked about once. Raising it is no wrong; asking again is.
    Asked,
    /// Not until they speak of it themselves.
    NotNow,
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Topic {
    at: String,
    id: String,
    topic: String,
    words: Vec<String>,
    no: No,
}

/// A thing of theirs with a day, which the phone `asker` said it would ask
/// about. This Mac never asks.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Promise {
    day: NaiveDate,
    hour: u32,
    id: String,
    about: String,
    words: Vec<String>,
    by: String,
    asker: String,
}

/// The document both devices keep. What a build does not know in it, or what
/// is not whole, is left out entry by entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct List {
    /// Oldest first.
    topics: Vec<Topic>,
    /// Ids lifted, edited or withdrawn; an id is never used twice.
    gone: Vec<String>,
    promises: Vec<Promise>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hard_on: Option<NaiveDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    asked_on: Option<NaiveDate>,
}

// ---- reading ---------------------------------------------------------------

fn text(of: &Value, key: &str) -> Option<String> {
    let text = of[key].as_str()?;
    (!text.trim().is_empty()).then(|| text.to_string())
}

fn texts(of: &Value) -> Vec<String> {
    let all = of.as_array().into_iter().flatten();
    all.filter_map(|w| w.as_str().map(String::from)).collect()
}

fn day(of: &Value) -> Option<NaiveDate> {
    let raw = of.as_str()?;
    let day = NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
    (day.to_string() == raw).then_some(day)
}

fn instant(at: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(at).ok()
}

impl Topic {
    fn read(of: &Value) -> Option<Self> {
        let at = text(of, "at")?;
        instant(&at)?;
        Some(Self {
            at,
            id: text(of, "id")?,
            topic: text(of, "topic")?,
            words: texts(&of["words"]),
            no: No::deserialize(&of["no"]).ok()?,
        })
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        names(&self.topic, &self.words)
    }

    /// Whether `text` goes by one of its names.
    fn is_in(&self, text: &str) -> bool {
        named(self.names(), text)
    }

    fn is_same_matter(&self, other: &Self) -> bool {
        same_matter((&self.topic, &self.words), (&other.topic, &other.words))
    }

    fn covers(&self, promise: &Promise) -> bool {
        self.is_in(&promise.names().collect::<Vec<_>>().join("\n"))
            || named(promise.names(), &self.topic)
    }

    fn quiets(&self) -> bool {
        match self.no {
            No::Never | No::NotNow => true,
            No::Asked => false,
        }
    }

    fn newness(&self) -> (Option<DateTime<FixedOffset>>, &str) {
        (instant(&self.at), &self.id)
    }
}

impl Promise {
    fn read(of: &Value) -> Option<Self> {
        Some(Self {
            day: day(&of["day"])?,
            hour: of["hour"].as_u64().filter(|h| *h < 24)? as u32,
            id: text(of, "id")?,
            about: text(of, "about")?,
            words: texts(&of["words"]),
            by: text(of, "by")?,
            asker: text(of, "asker")?,
        })
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        names(&self.about, &self.words)
    }
}

fn names<'a>(first: &'a str, words: &'a [String]) -> impl Iterator<Item = &'a str> {
    std::iter::once(first).chain(words.iter().map(String::as_str))
}

/// One matter under two entries: they are called the same, or share a name.
fn same_matter(a: (&str, &[String]), b: (&str, &[String])) -> bool {
    let low = str::to_lowercase;
    low(a.0) == low(b.0) || a.1.iter().any(|w| b.1.iter().any(|v| low(w) == low(v)))
}

/// An id never used before, as the phone makes one (`LeftAlone.newId`): when
/// it was made tells which of two is older.
fn new_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut at = Utc::now().timestamp_micros().max(0) as u64;
    let mut digits = Vec::new();
    while at > 0 {
        digits.push(char::from_digit((at % 36) as u32, 36).unwrap_or('0'));
        at /= 36;
    }
    let at: String = digits.iter().rev().collect();
    format!("q{at}{}", COUNT.fetch_add(1, Ordering::Relaxed))
}

/// An id by when it was made: a letter for its kind, then the time.
fn made(id: &str) -> (&str, &str) {
    let mut chars = id.chars();
    chars.next();
    (chars.as_str(), id)
}

impl List {
    /// The list in `document`; `None` when it is no document at all.
    pub(super) fn read(document: &Value) -> Option<Self> {
        document.as_object()?;
        let entries = |key: &str| document[key].as_array().into_iter().flatten();
        let list = Self {
            topics: entries("topics").filter_map(Topic::read).collect(),
            gone: texts(&document["gone"]),
            promises: entries("promises").filter_map(Promise::read).collect(),
            hard_on: day(&document["hardOn"]),
            asked_on: day(&document["askedOn"]),
        };
        Some(list.settled())
    }

    pub(super) fn document(&self) -> Value {
        let mut document = serde_json::to_value(self).unwrap_or_default();
        document["v"] = 1.into();
        document
    }

    // ---- two copies become one ---------------------------------------------

    /// Both lists as one. The same whichever side asks, and however often:
    /// what is gone on either is gone, and no clock decides.
    pub(super) fn join(&self, other: &Self) -> Self {
        let both = |a: &[Topic], b: &[Topic]| [a, b].concat();
        Self {
            topics: both(&self.topics, &other.topics),
            gone: [&self.gone[..], &other.gone].concat(),
            promises: [&self.promises[..], &other.promises].concat(),
            hard_on: self.hard_on.max(other.hard_on),
            asked_on: self.asked_on.max(other.asked_on),
        }
        .settled()
    }

    /// One entry to an id, none that is gone, one to a matter where the rules
    /// allow one, and each part in its own order.
    fn settled(self) -> Self {
        let mut gone: BTreeSet<String> = self.gone.into_iter().collect();
        // Two entries of one id are one that was changed in place, by a phone
        // from before an edit took a new id: the later in order, on any side.
        let mut topics = BTreeMap::new();
        for topic in self.topics {
            keep_later(&mut topics, topic.id.clone(), topic);
        }
        let mut promises = BTreeMap::new();
        for promise in self.promises {
            keep_later(&mut promises, promise.id.clone(), promise);
        }
        topics.retain(|id, _| !gone.contains(id));
        promises.retain(|id, _| !gone.contains(id));

        let mut topics: Vec<Topic> = topics.into_values().collect();
        topics.sort_by(|a, b| a.newness().cmp(&b.newness()));
        let topics = asked_trimmed(never_stands(topics, &mut gone));
        let promises = older_stands(promises.into_values().collect(), &mut gone);

        let mut gone: Vec<String> = gone.into_iter().collect();
        gone.sort_by(|a, b| made(a).cmp(&made(b)));
        gone.drain(..gone.len().saturating_sub(GONE_KEPT));
        Self {
            topics,
            gone,
            promises,
            ..self
        }
    }

    /// Without the promises whose time is over on `today`.
    pub(super) fn as_of(mut self, today: NaiveDate) -> Self {
        self.promises
            .retain(|p| p.day.checked_add_days(Days::new(PROMISE_KEPT_DAYS)) >= Some(today));
        self
    }

    // ---- what is asked of it -----------------------------------------------

    /// Whether a line of `text` may be said unasked.
    pub(super) fn may_raise(&self, text: &str) -> bool {
        !self.topics.iter().any(|t| t.quiets() && t.is_in(text))
    }

    /// The list after they said `line`: what they raise themselves is open
    /// again, but for a "never", which only their own plain words open.
    pub(super) fn heard(&self, line: &str) -> Self {
        let mut list = self.clone();
        list.gone
            .extend(self.opened_by(line).iter().map(|t| t.id.clone()));
        if !refuses(line) {
            let raised = |t: &&Topic| t.no != No::Never && t.is_in(line);
            let raised = self.topics.iter().filter(raised);
            list.gone.extend(raised.map(|t| t.id.clone()));
        }
        list.settled()
    }

    /// What `line` says may be talked about again: what the saying names;
    /// where it names nothing itself, the one matter its sentence names, else
    /// the line. Two are no plain word for either.
    fn opened_by(&self, line: &str) -> Vec<&Topic> {
        let quiet = |text: &str| -> Vec<&Topic> {
            let topics = self.topics.iter();
            topics.filter(|t| t.quiets() && t.is_in(text)).collect()
        };
        let one_matter = |text: &str| -> Option<Vec<&Topic>> {
            let named = quiet(text);
            let one = named.windows(2).all(|m| m[0].is_same_matter(m[1]));
            (!named.is_empty()).then(|| if one { named } else { Vec::new() })
        };
        let meant = |o: Opening| match quiet(&o.clause) {
            named if !named.is_empty() || !o.bare => named,
            _ => one_matter(&o.sentence)
                .or_else(|| one_matter(&o.line))
                .unwrap_or_default(),
        };
        openings(line).into_iter().flat_map(meant).collect()
    }

    /// What `line` opens, as a prompt names it: each once.
    pub(super) fn topics_opened_by(&self, line: &str) -> BTreeSet<String> {
        let opened = self.opened_by(line).into_iter();
        opened.map(|t| t.topic.clone()).collect()
    }

    /// Whether `topic`, by its `names`, is left alone already.
    pub(super) fn leaves(&self, topic: &str, names: &[String]) -> bool {
        let mut quiet = self.topics.iter().filter(|t| t.quiets());
        quiet.any(|t| same_matter((&t.topic, &t.words), (topic, names)))
    }

    /// The list with `topic` left alone, by its `names` in either language;
    /// every promise about it goes, and what was kept of it before. "Never"
    /// stands. `None` when nothing it is called can be looked for.
    pub(super) fn leave(&self, topic: &str, names: &[String], no: No) -> Option<Self> {
        let words = match names.is_empty() {
            true => names_in(topic),
            false => usable(std::iter::once(topic).chain(names.iter().map(String::as_str))),
        };
        if words.is_empty() {
            return None;
        }
        let new = Topic {
            at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            id: new_id(),
            topic: topic.to_string(),
            words,
            no,
        };
        let mut list = self.clone();
        let over = self.promises.iter().filter(|p| new.covers(p));
        list.gone.extend(over.map(|p| p.id.clone()));
        let mut same = self.topics.iter().filter(|t| t.is_same_matter(&new));
        let stands = no != No::Never && same.clone().any(|t| t.no == No::Never);
        if !stands {
            list.gone.extend(same.by_ref().map(|t| t.id.clone()));
            list.topics.push(new);
        }
        Some(list.settled())
    }

    /// Whether anything is left alone at their asking.
    pub(super) fn leaves_any(&self) -> bool {
        self.topics.iter().any(Topic::quiets)
    }

    /// What a prompt says of it; `None` when nothing is left alone and
    /// nothing promised.
    pub(super) fn told(&self) -> Option<String> {
        let newest = || self.topics.iter().rev();
        let quoted = |t: &Topic| Value::from(t.topic.as_str()).to_string();
        let no: Vec<_> = newest().filter(|t| t.quiets()).map(quoted).collect();
        let asked = newest().filter(|t| !t.quiets()).take(ASKED_TOLD);
        let asked: Vec<_> = asked.map(quoted).collect();
        let open = |p: &&Promise| !self.topics.iter().any(|t| t.covers(p));
        let promised = self.promises.iter().filter(open);
        let promised: Vec<_> = promised
            .map(|p| format!("{} ({})", Value::from(p.about.as_str()), p.day))
            .collect();
        let mut lines = Vec::new();
        if !no.is_empty() {
            lines.push(format!("They asked you not to bring up: {}. Never raise it, hint at it or ask after it, not even kindly or when they ask what is coming up, and do not say that you are not. When they talk of it themselves, talk with them as ever.", no.join(", ")));
        }
        if !asked.is_empty() {
            lines.push(format!(
                "You have asked them once about: {}. Do not ask again.",
                asked.join(", ")
            ));
        }
        if !promised.is_empty() {
            lines.push(format!("The phone will ask them, on the day, about: {}. Do not bring it up before then, and do not ask about it yourself.", promised.join(", ")));
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// How much is on it, for the log: never what.
    pub(super) fn counts(&self) -> String {
        let quiet = self.topics.iter().filter(|t| t.quiets()).count();
        format!(
            "{quiet} left alone, {} asked, {} promised, {} gone",
            self.topics.len() - quiet,
            self.promises.len(),
            self.gone.len()
        )
    }
}

fn keep_later<T: Ord>(kept: &mut BTreeMap<String, T>, id: String, new: T) {
    match kept.get(&id) {
        Some(old) if *old >= new => {}
        _ => {
            kept.insert(id, new);
        }
    }
}

/// "Not now" beside "never" on one matter goes; "never" stands.
fn never_stands(topics: Vec<Topic>, gone: &mut BTreeSet<String>) -> Vec<Topic> {
    let nevers: Vec<Topic> = topics
        .iter()
        .filter(|t| t.no == No::Never)
        .cloned()
        .collect();
    let (over, kept): (Vec<_>, Vec<_>) = topics
        .into_iter()
        .partition(|t| t.no == No::NotNow && nevers.iter().any(|n| n.is_same_matter(t)));
    gone.extend(over.into_iter().map(|t| t.id));
    kept
}

/// The newest of those asked about once (`topics` oldest first).
fn asked_trimmed(topics: Vec<Topic>) -> Vec<Topic> {
    let asked = topics.iter().filter(|t| t.no == No::Asked).count();
    let mut over = asked.saturating_sub(ASKED_KEPT);
    let in_time = |t: &Topic| {
        let drop = t.no == No::Asked && over > 0;
        over -= usize::from(drop);
        !drop
    };
    topics.into_iter().filter(in_time).collect()
}

/// Of two promises of one matter on one day, the older; the other is gone.
fn older_stands(mut promises: Vec<Promise>, gone: &mut BTreeSet<String>) -> Vec<Promise> {
    promises.sort_by(|a, b| made(&a.id).cmp(&made(&b.id)));
    let mut kept: Vec<Promise> = Vec::new();
    for p in promises {
        let again = kept
            .iter()
            .any(|k| k.day == p.day && same_matter((&k.about, &k.words), (&p.about, &p.words)));
        if again {
            gone.insert(p.id);
        } else {
            kept.push(p);
        }
    }
    kept.sort();
    kept
}
