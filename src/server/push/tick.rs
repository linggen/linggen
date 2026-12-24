//! Once a minute: every waiting line, every phone that registered. A line
//! goes to a phone when it is due, the phone has not told it, the phone's
//! herald has the line on, and the day's budget is not spent. Her words are
//! written once per language and kept on the line, so a restart or a second
//! phone never asks her again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::account::data::DataAccount;
use std::time::Duration;

use crate::engine::skill::NoticeTier;
use crate::server::ServerState;

use super::relay::{self, Ring, Sent};
use super::store::{self, LastPush, Pending, Phone};
use super::{compose, seal, timing};

const TICK_SECS: u64 = 60;
const COMPOSE_CEILING_SECS: u64 = 90;

#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    /// Not yet: not due, or waiting out a refused send.
    Wait,
    /// Never for this phone: told already, the line is off, the day is spent.
    Skip,
    Go,
}

/// Whether [p] goes to [phone] now. Pure.
pub(crate) fn step(p: &Pending, phone: &Phone, device: &str, now: u64) -> Step {
    if phone.told.contains_key(&p.told_key()) {
        return Step::Skip;
    }
    // A line the phone does not list is one its herald does not know: it
    // would show, unasked for. Off is off.
    if phone.lines.get(&p.herald_id()) != Some(&true) {
        return Step::Skip;
    }
    if now < timing::due_at(p.tier, p.raised_at, &phone.morning) {
        return Step::Wait;
    }
    if p.retry_at.get(device).is_some_and(|t| now < *t) {
        return Step::Wait;
    }
    let spent = phone.spent.get(&timing::day_of(now)).copied().unwrap_or(0);
    if p.tier != NoticeTier::Warning && spent >= timing::DAY_BUDGET {
        return Step::Skip;
    }
    Step::Go
}

/// The note as the phone's extension reads it (doc/phone-push-spec.md).
pub(crate) fn plaintext(p: &Pending, title: &str, text: &str, now: u64) -> serde_json::Value {
    serde_json::json!({
        "v": 1,
        "app": p.app,
        "line": p.line,
        "key": p.key,
        "told": p.told_key(),
        "title": title,
        "text": text,
        "route": p.route,
        "tier": p.tier,
        "at": now,
    })
}

pub(crate) async fn run(state: Arc<ServerState>) {
    tracing::info!("[push] tick started");
    loop {
        tokio::time::sleep(Duration::from_secs(TICK_SECS)).await;
        tick(&state).await;
    }
}

async fn tick(state: &Arc<ServerState>) {
    let now = crate::util::now_ts_secs();
    let devices = crate::server::api::pair::load_devices();
    let paired: BTreeSet<String> = devices.iter().map(|d| d.id.clone()).collect();
    let accounts = phones_accounts(&devices);
    let snapshot = store::modify(|s| {
        s.queue.retain(|p| p.until > now);
        // An unpaired phone takes its registration with it.
        s.phones.retain(|id, _| paired.contains(id));
        s.clone()
    });
    send_due(&snapshot, &accounts, now, |p, device, phone| async move {
        ring(state, &p, &device, &phone, now).await
    })
    .await;
}

/// Each paired device's account as it stands now (`Person::data_account`;
/// none for a phone signed out): whose lines it may be rung for.
fn phones_accounts(devices: &[crate::server::api::pair::PairedDevice]) -> BTreeMap<String, Option<DataAccount>> {
    devices
        .iter()
        .map(|d| (d.id.clone(), crate::server::person::of_row(d).data_account()))
        .collect()
}

/// Ring each line due in `snapshot` to each phone it should reach: a phone
/// of the account the line is for (`accounts`, [`phones_accounts`];
/// `account::data::is_account_of`), never another's or one with none.
/// `ring` answers whether that line was delivered. A delivered line is
/// counted on the phone at once, so the next line in the same tick sees the
/// day's budget as it now stands.
async fn send_due<F, Fut>(
    snapshot: &store::PushState,
    accounts: &BTreeMap<String, Option<DataAccount>>,
    now: u64,
    mut ring: F,
) where
    F: FnMut(Pending, String, Phone) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let mut phones = snapshot.phones.clone();
    for p in &snapshot.queue {
        for (device, phone) in phones.iter_mut() {
            let theirs = accounts.get(device).and_then(Option::as_ref);
            if !crate::account::data::is_account_of(p.account.as_ref(), theirs)
                || step(p, phone, device, now) != Step::Go
            {
                continue;
            }
            if ring(p.clone(), device.clone(), phone.clone()).await {
                count_sent(phone, &p.told_key(), p.tier, now);
            }
        }
    }
}

/// A line delivered to `phone`: told, and counted against the day's budget.
fn count_sent(phone: &mut Phone, told: &str, tier: NoticeTier, now: u64) {
    phone.told.insert(told.to_string(), now);
    if tier != NoticeTier::Warning {
        *phone.spent.entry(timing::day_of(now)).or_default() += 1;
    }
}

/// The account a waiting line is for.
fn account_of(p: &Pending) -> Option<DataAccount> {
    let home = crate::account::data::home();
    crate::account::data::named_or_home(p.account.as_ref(), home.as_ref())
}

/// Whether a line of `text` is about what its person left alone: it stays,
/// unsent, until its time is over or they lift it. A warning always goes.
fn left_alone(p: &Pending, text: &str) -> bool {
    p.tier != NoticeTier::Warning && !crate::leave_alone::may_raise(account_of(p).as_ref(), text)
}

/// The words in `facts`, keys and values, one to a line.
fn words_in(facts: &serde_json::Value) -> String {
    use serde_json::Value;
    let lines: Vec<String> = match facts {
        Value::String(s) => vec![s.clone()],
        Value::Array(all) => all.iter().map(words_in).collect(),
        Value::Object(all) => all.iter().map(|(k, v)| format!("{k}\n{}", words_in(v))).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) => Vec::new(),
    };
    lines.join("\n")
}

/// Whether the line was delivered.
async fn ring(
    state: &Arc<ServerState>,
    p: &Pending,
    device: &str,
    phone: &Phone,
    now: u64,
) -> bool {
    let told = p.told_key();
    if left_alone(p, &words_in(&p.facts)) {
        return false;
    }
    let (title, text) = match her_words(state, p, &phone.language).await {
        Ok(w) => w,
        Err(e) => {
            tracing::info!(
                "[push] {told}: no words yet ({e}); next try in {} min",
                timing::RETRY_SECS / 60
            );
            wait(&told, device, now, "no_words");
            return false;
        }
    };
    // Judged as she wrote them, and again when they wait from before a no.
    if left_alone(p, &format!("{title}\n{text}")) {
        return false;
    }
    let Some(key) = seal::key_of(&phone.key) else {
        wait(&told, device, now, "bad_key");
        return false;
    };
    let note = plaintext(p, &title, &text, now).to_string();
    let sealed = match seal::seal(&key, note.as_bytes()) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("[push] {told}: {e}");
            wait(&told, device, now, "too_long");
            return false;
        }
    };
    let sent = relay::send(&Ring {
        token: &phone.token,
        sealed: &sealed,
        collapse_id: &relay::collapse_id(&told),
        priority: timing::priority(p.tier),
        expires_at: p.until,
        fallback: &phone.fallback,
    })
    .await;
    tracing::info!("[push] {told} → {device}: {sent:?}");
    match sent {
        Sent::Delivered => {
            delivered(&told, p.tier, device, now);
            return true;
        }
        Sent::Gone => {
            store::modify(|s| s.phones.remove(device));
        }
        Sent::Later(code) => wait(&told, device, now, &code),
    }
    false
}

/// Her words in [language], written once and kept on the line.
async fn her_words(
    state: &Arc<ServerState>,
    p: &Pending,
    language: &str,
) -> Result<(String, String), String> {
    if let Some(w) = p.words.get(language) {
        return Ok(w.clone());
    }
    let skill = state.skills.get_skill(&p.app).await.ok_or("skill gone")?;
    let decl = skill
        .notices
        .iter()
        .find(|n| n.line == p.line)
        .ok_or("line no longer declared")?;
    // Her model takes one stream at a time; a hung one must not hold every
    // push behind it. Out of time is no words yet — the next try asks again.
    let left_alone = match p.tier {
        NoticeTier::Warning => None,
        _ => crate::leave_alone::told(account_of(p).as_ref()),
    };
    let words = tokio::time::timeout(
        Duration::from_secs(COMPOSE_CEILING_SECS),
        compose::write(state, &skill, decl, (language, left_alone.as_deref()), &p.facts),
    )
    .await
    .map_err(|_| "her model took too long".to_string())??;
    let told = p.told_key();
    store::modify(|s| {
        if let Some(q) = s.queue.iter_mut().find(|q| q.told_key() == told) {
            q.words.insert(language.to_string(), words.clone());
        }
    });
    Ok(words)
}

fn delivered(told: &str, tier: NoticeTier, device: &str, now: u64) {
    store::modify(|s| {
        let Some(phone) = s.phones.get_mut(device) else {
            return;
        };
        count_sent(phone, told, tier, now);
        phone.last = Some(LastPush {
            at: now,
            told: told.to_string(),
            outcome: "sent".into(),
        });
        store::prune(phone, now);
    });
}

fn wait(told: &str, device: &str, now: u64, why: &str) {
    store::modify(|s| {
        if let Some(q) = s.queue.iter_mut().find(|q| q.told_key() == told) {
            q.retry_at
                .insert(device.to_string(), now + timing::RETRY_SECS);
        }
        if let Some(phone) = s.phones.get_mut(device) {
            phone.last = Some(LastPush {
                at: now,
                told: told.to_string(),
                outcome: why.to_string(),
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(tier: NoticeTier, raised: u64) -> Pending {
        Pending {
            app: "cfo".into(),
            line: "watch".into(),
            key: "watch|2026-10-27".into(),
            tier,
            facts: serde_json::json!([]),
            route: Some("cfo/invest".into()),
            raised_at: raised,
            until: raised + 86400,
            words: Default::default(),
            retry_at: Default::default(),
            account: None,
        }
    }

    fn phone() -> Phone {
        let mut p = Phone {
            morning: "07:00".into(),
            ..Default::default()
        };
        p.lines.insert("cfo.watch".into(), true);
        p
    }

    const RAISED: u64 = 1_800_000_000;
    const LATER: u64 = RAISED + 2 * 86400;

    #[test]
    fn a_due_untold_line_that_is_on_goes() {
        assert_eq!(
            step(
                &pending(NoticeTier::Hand, RAISED),
                &phone(),
                "d",
                RAISED + 121
            ),
            Step::Go
        );
    }

    #[test]
    fn not_before_it_is_due() {
        assert_eq!(
            step(
                &pending(NoticeTier::Hand, RAISED),
                &phone(),
                "d",
                RAISED + 60
            ),
            Step::Wait
        );
    }

    #[test]
    fn a_line_the_phone_told_never_goes() {
        let mut ph = phone();
        ph.told.insert("cfo.watch:watch|2026-10-27".into(), RAISED);
        assert_eq!(
            step(&pending(NoticeTier::Record, RAISED), &ph, "d", LATER),
            Step::Skip
        );
    }

    #[test]
    fn a_line_switched_off_or_unknown_to_the_phone_never_goes() {
        let mut ph = phone();
        ph.lines.insert("cfo.watch".into(), false);
        assert_eq!(
            step(&pending(NoticeTier::Record, RAISED), &ph, "d", LATER),
            Step::Skip
        );
        ph.lines.clear();
        assert_eq!(
            step(&pending(NoticeTier::Record, RAISED), &ph, "d", LATER),
            Step::Skip
        );
    }

    /// Judged by its facts before a word is written, and by her words, those
    /// kept from before the no too; a warning goes whatever they left alone,
    /// and another account's no holds nothing here.
    #[test]
    fn a_line_about_what_they_left_alone_stays_and_a_warning_goes() {
        let who = crate::leave_alone::left_for_test("u-left-push", &["exam", "苹果"]);
        let mut p = pending(NoticeTier::Record, RAISED);
        p.account = Some(who);
        p.facts = serde_json::json!([{ "title": "one\nexam", "n": 3 }]);
        assert!(left_alone(&p, &words_in(&p.facts)));
        assert!(left_alone(&p, "早\n苹果涨了"));
        assert!(!left_alone(&p, "早\n今天有雨"));
        assert_eq!(words_in(&serde_json::json!({ "exam": [1, null, "a"] })), "exam\n\n\na");
        let warning = Pending { tier: NoticeTier::Warning, ..p.clone() };
        assert!(!left_alone(&warning, &words_in(&p.facts)));
        let theirs = crate::leave_alone::left_for_test("u-left-push-other", &[]);
        let other = Pending { account: Some(theirs), ..p.clone() };
        assert!(!left_alone(&other, &words_in(&p.facts)));
    }

    #[test]
    fn a_refused_send_waits_its_turn() {
        let mut p = pending(NoticeTier::Hand, RAISED);
        p.retry_at.insert("d".into(), RAISED + 900);
        assert_eq!(step(&p, &phone(), "d", RAISED + 300), Step::Wait);
        assert_eq!(step(&p, &phone(), "other", RAISED + 300), Step::Go);
        assert_eq!(step(&p, &phone(), "d", RAISED + 901), Step::Go);
    }

    #[test]
    fn two_a_day_then_only_a_warning() {
        let mut ph = phone();
        ph.lines.insert("cfo.alarm".into(), true);
        ph.spent.insert(timing::day_of(LATER), 2);
        assert_eq!(
            step(&pending(NoticeTier::Hand, RAISED), &ph, "d", LATER),
            Step::Skip
        );
        let mut warn = pending(NoticeTier::Warning, RAISED);
        warn.line = "alarm".into();
        assert_eq!(step(&warn, &ph, "d", LATER), Step::Go);
    }

    #[test]
    fn the_note_carries_the_told_key_and_her_words() {
        let n = plaintext(&pending(NoticeTier::Record, RAISED), "早", "AAPL 涨了", 5);
        assert_eq!(n["told"], "cfo.watch:watch|2026-10-27");
        assert_eq!(n["tier"], "record");
        assert_eq!(n["title"], "早");
        assert_eq!(n["route"], "cfo/invest");
        assert_eq!(n["v"], 1);
    }

    /// Two lines due for one phone in the same tick, one push left in the
    /// day: the first goes, the second waits for tomorrow.
    #[tokio::test]
    async fn the_day_budget_is_counted_as_each_line_is_sent() {
        let now = RAISED + 121;
        let mut first = pending(NoticeTier::Hand, RAISED);
        first.key = "one".into();
        let mut second = pending(NoticeTier::Hand, RAISED);
        second.key = "two".into();
        let mut p = phone();
        p.spent.insert(timing::day_of(now), timing::DAY_BUDGET - 1);
        let mut snapshot = store::PushState::default();
        snapshot.queue = vec![first, second];
        snapshot.phones.insert("d".into(), p);
        let rung = std::cell::RefCell::new(Vec::new());
        let home = BTreeMap::from([("d".to_string(), Some(DataAccount::Local))]);
        send_due(&snapshot, &home, now, |line, _, _| {
            rung.borrow_mut().push(line.key.clone());
            async { true }
        })
        .await;
        assert_eq!(rung.into_inner(), vec!["one".to_string()]);
    }

    /// A line rings only the phones of the account it is for: the home
    /// account's line (named none, as lines were kept before) the home
    /// account's device, another account's line that account's phone, and
    /// neither a signed-out phone that registered on this Mac.
    #[tokio::test]
    async fn a_line_rings_only_the_phones_of_its_account() {
        use crate::state_fs::devices::{AccountRef, DeviceKind, PairedDevice};
        let now = RAISED + 121;
        let row = |id: &str, kind, account: Option<&str>| PairedDevice {
            id: id.into(),
            kind: Some(kind),
            account: account.map(|a| AccountRef {
                id: a.into(),
                email: None,
                name: None,
                at: None,
            }),
            verified_account: account.map(str::to_string),
            ..PairedDevice::default()
        };
        // The test home is this Mac signed out, home itself: its own
        // machine is the home account's device.
        let devices = vec![
            row("home", DeviceKind::Machine, None),
            row("friend", DeviceKind::Phone, Some("u-friend")),
            row("signed-out", DeviceKind::Phone, None),
        ];
        let accounts = phones_accounts(&devices);
        let friends = DataAccount::Account("u-friend".into());
        let mut theirs = pending(NoticeTier::Hand, RAISED);
        theirs.key = "theirs".into();
        theirs.account = crate::account::data::named_account(&friends);
        assert_eq!(theirs.account.as_ref(), Some(&friends));
        assert_eq!(crate::account::data::named_account(&DataAccount::Local), None, "home's names none");
        let mut snapshot = store::PushState::default();
        snapshot.queue = vec![pending(NoticeTier::Hand, RAISED), theirs];
        for d in &devices {
            snapshot.phones.insert(d.id.clone(), phone());
        }
        let rung = std::cell::RefCell::new(Vec::new());
        send_due(&snapshot, &accounts, now, |line, device, _| {
            rung.borrow_mut().push((line.key.clone(), device));
            async { true }
        })
        .await;
        assert_eq!(
            rung.into_inner(),
            vec![
                ("watch|2026-10-27".to_string(), "home".to_string()),
                ("theirs".to_string(), "friend".to_string()),
            ]
        );
    }
}
