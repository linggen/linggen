//! Ling speaks first (`doc/agent-spec.md` § Speaking first): this Mac's one
//! list of the events of the app and the account she tells the person of, and
//! the one entry that turns an event into her line.
//!
//! - **The list** is [`LingEvent`], closed. A producer reports what happened
//!   and nothing more; what she is told of it is [`words`]' one match.
//! - **The queue** ([`record`]) is the account's own, on disk: once per key,
//!   the newest of a pair, thirty minutes at most. A line belongs to the
//!   account it is about: only the account this Mac stands as is looked at,
//!   and the line lands in that account's day.
//! - **The loop** ([`start`]) says one at a time, when a Linggen page is in
//!   front, no turn runs in the day and no voice talk is open. The event is
//!   taken off the queue before its turn, so nothing says it twice, and a
//!   turn that fails is not tried again.
//! - **The entry** ([`speak`]) is the one starter of Ling's own turns: the
//!   newcomer's greeting and the starter tip, which the page rings, run as
//!   full turns (she reads the guide); everything else is one light reply —
//!   no tools, nothing kept but her line, nothing at all when it fails.
//! - **The floor:** where no model could answer, four events leave a plain
//!   status row (`words::floor`); the others leave nothing.
//!
//! The mirror on the phone is `linggen-mobile` `services/ling_events.dart`.
//! L12 (a plan renewed or changed) is not here: the site's entitlement names
//! neither the plan nor the size of its allowance, so a change cannot be seen.

mod record;
mod whats_new;
mod words;

use crate::account::data::{self, DataAccount};
use crate::account::purchase::{self, Offer};
use crate::account::standing::{self, Limit};
use crate::server::chat::{self, types::ChatRequest};
use crate::server::person::{self, Person};
use crate::server::{welcome, ServerEvent, ServerState};
use crate::state_fs::devices::{load_devices, DeviceKind, PairedDevice};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// Every event of the app and the account Ling speaks of on this Mac.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "snake_case"
)]
pub(crate) enum LingEvent {
    /// L1: a new person's first open (`server::welcome` decides when).
    Installed,
    /// L2: the first start of a newer version.
    Updated { version: String },
    /// L3: a sign-in the person did.
    SignedIn,
    /// L4: a sign-out the person did.
    SignedOut,
    /// L7: a phone was paired; its device row.
    PhoneJoined { device: String },
    /// L8: a fifth of the free trial is left, or less.
    TrialLow { left_percent: u8 },
    /// L9: a plan's allowance is used up.
    AllowanceSpent {
        limit: Option<Limit>,
        returns_at: Option<DateTime<Utc>>,
    },
    /// L10: a confirmed purchase (`account::purchase` decides what is one).
    Subscribed,
    /// L11: the subscription this Mac knew is over.
    SubscriptionEnded { status: Option<String> },
    /// L15: today's starter tip, tapped (`server::welcome` decides which).
    StarterTip,
}

impl LingEvent {
    /// Its name, the same on the phone (`LingEvent` there).
    pub(crate) fn name(&self) -> &'static str {
        match self {
            LingEvent::Installed => "installed",
            LingEvent::Updated { .. } => "updated",
            LingEvent::SignedIn => "signedIn",
            LingEvent::SignedOut => "signedOut",
            LingEvent::PhoneJoined { .. } => "phoneJoined",
            LingEvent::TrialLow { .. } => "trialLow",
            LingEvent::AllowanceSpent { .. } => "allowanceSpent",
            LingEvent::Subscribed => "subscribed",
            LingEvent::SubscriptionEnded { .. } => "subscriptionEnded",
            LingEvent::StarterTip => "starterTip",
        }
    }

    /// The event this one makes stale while it waits.
    fn undoes(&self) -> Option<&'static str> {
        match self {
            LingEvent::SignedIn => Some("signedOut"),
            LingEvent::SignedOut => Some("signedIn"),
            LingEvent::Subscribed => Some("subscriptionEnded"),
            LingEvent::Installed
            | LingEvent::Updated { .. }
            | LingEvent::PhoneJoined { .. }
            | LingEvent::TrialLow { .. }
            | LingEvent::AllowanceSpent { .. }
            | LingEvent::SubscriptionEnded { .. }
            | LingEvent::StarterTip => None,
        }
    }

    /// Whether the page rang for it: a full turn, shown as it comes. Any
    /// other event is one light reply.
    fn rung_by_the_page(&self) -> bool {
        match self {
            LingEvent::Installed | LingEvent::StarterTip => true,
            LingEvent::Updated { .. }
            | LingEvent::SignedIn
            | LingEvent::SignedOut
            | LingEvent::PhoneJoined { .. }
            | LingEvent::TrialLow { .. }
            | LingEvent::AllowanceSpent { .. }
            | LingEvent::Subscribed
            | LingEvent::SubscriptionEnded { .. } => false,
        }
    }
}

/// The agent who speaks: the day's lead.
const LEAD: &str = "ling";

/// How often a waiting event looks again whether it may be said.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

/// How often to look when nothing waits for the account this Mac stands as:
/// it may have become another one unheard (the CLI's sign-in).
const LOOK_IDLE: Duration = Duration::from_secs(30);

/// How long a phone just paired is given to have its account vouched for
/// before she speaks of it: whose it is comes with its first connection.
const VOUCH_SECS: i64 = 15;

/// Rung when an event was queued.
static RUNG: tokio::sync::Notify = tokio::sync::Notify::const_new();

fn now() -> i64 {
    Utc::now().timestamp()
}

// ---- what happened -------------------------------------------------------------

fn happened(who: &DataAccount, event: LingEvent) {
    tracing::info!("[ling-events] {}", event.name());
    record::raise(who, event, now());
    RUNG.notify_one();
}

/// The person signed in on this Mac. Silent while the account's welcome is
/// open: her greeting speaks for that sign-in. Called from the sign-in's
/// return (`api/account.rs`) alone, so a start of the engine is never one.
pub(crate) fn signed_in(state: &ServerState) {
    let who = data::this_mac();
    if matches!(who, DataAccount::Account(_)) && welcome::is_over(state, &who) {
        happened(&who, LingEvent::SignedIn);
    }
}

/// The person signed out on this Mac: said in the signed-out Mac's own chat,
/// which the account that left has no part in. Called from `api/account.rs`
/// alone.
pub(crate) fn signed_out() {
    let who = data::this_mac();
    if who == DataAccount::Local {
        happened(&who, LingEvent::SignedOut);
    }
}

/// A phone was paired with this Mac. Called from `api/pair` (`commit_paired`)
/// alone.
pub(crate) fn phone_joined(device: &str) {
    happened(
        &data::this_mac(),
        LingEvent::PhoneJoined {
            device: device.to_string(),
        },
    );
}

/// The engine started: note the version, and say what a newer one adds —
/// never to a newcomer, whose greeting is the one line of an install.
fn version_started(state: &ServerState) {
    let who = data::this_mac();
    let newcomer = !welcome::is_met(state, &who);
    if whats_new::first_start(!newcomer) && !newcomer {
        happened(
            &who,
            LingEvent::Updated {
                version: whats_new::THIS.to_string(),
            },
        );
    }
}

// ---- the loop --------------------------------------------------------------------

/// Called from `background.rs` alone, after `welcome::settle_at_start` and
/// before the first entitlement read.
pub(crate) fn start(state: &Arc<ServerState>) {
    purchase::listen();
    version_started(state);
    tokio::spawn(read_standing_after_use(state.clone()));
    tokio::spawn(say_when_free(state.clone()));
}

/// The account's standing is read again after each run and when linggen.dev
/// refuses one on the allowance, so a trial running low is known here
/// whatever page is open (`entitlement_cached` keeps it to one read a minute).
async fn read_standing_after_use(state: Arc<ServerState>) {
    use crate::engine::events::NotificationPayload::RunCompleted;
    use tokio::sync::broadcast::error::RecvError;
    let mut events = state.events_tx.listen();
    loop {
        match events.recv().await {
            Ok(ServerEvent::Notification(RunCompleted { .. })) => {
                crate::account::learn_entitlement().await
            }
            Ok(ServerEvent::AllowanceSpent { .. }) => crate::account::relearn_entitlement().await,
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

/// A confirmed purchase waiting to be thanked. It is kept in memory alone:
/// the site offers it again at a later read until it is claimed.
struct Thanks {
    offer: Offer,
    until: i64,
}

async fn say_when_free(state: Arc<ServerState>) {
    let mut thanks: Option<Thanks> = None;
    loop {
        let look = match say_next(&state, &mut thanks).await {
            true => LOOK_AGAIN,
            false => LOOK_IDLE,
        };
        tokio::select! {
            offer = purchase::next_offer() => {
                record::withdraw(offer.who(), "subscriptionEnded");
                thanks = Some(Thanks { offer, until: now() + record::KEEP_SECS });
            }
            standing = standing::next() => record::hear(&standing, now()),
            _ = RUNG.notified() => {}
            _ = tokio::time::sleep(look) => {}
        }
    }
}

/// Say the next event this Mac's account has waiting, when it may be said.
/// Whether to look again soon.
async fn say_next(state: &Arc<ServerState>, thanks: &mut Option<Thanks>) -> bool {
    let who = data::this_mac();
    if thanks.as_ref().is_some_and(|t| now() >= t.until) {
        *thanks = None;
    }
    let paid = thanks.as_ref().is_some_and(|t| *t.offer.who() == who);
    let waiting = record::next(&who, now());
    if !paid && waiting.is_none() {
        return false;
    }
    let Some(session) = free_place(state, &who).await else {
        return true;
    };
    if paid {
        if let Some(t) = thanks.take() {
            thank(state, &session, t.offer).await;
        }
        return true;
    }
    if let Some(waiting) = waiting {
        say(state, &session, &who, waiting).await;
    }
    true
}

/// The chat she may speak in now: the account's day, with a Linggen page in
/// front, no turn running there and no voice talk open. `None`: not now.
async fn free_place(state: &ServerState, who: &DataAccount) -> Option<String> {
    if !welcome::is_met(state, who) {
        return None;
    }
    state.manager.presence_front(crate::util::now_ts_secs())?;
    if !crate::server::resident::running_talks().is_empty() {
        return None;
    }
    let session = welcome::greeting_place(state, &Person::from_wire(None), None).await?;
    let running = state
        .manager
        .global_sessions
        .running_places
        .shown(&session)
        .is_some();
    // The account may have changed while the day was looked up.
    (!running && data::this_mac() == *who).then_some(session)
}

async fn thank(state: &Arc<ServerState>, session: &str, offer: Offer) {
    // An offer no model could thank is not claimed: a later read offers it again.
    if !can_answer(state).await || !purchase::claim(&offer) {
        return;
    }
    let name = crate::account::preferred::known(offer.who());
    let kickoff = words::thanks(&offer.facts, name.as_deref());
    if left_alone(&LingEvent::Subscribed, offer.who(), &kickoff) {
        return;
    }
    speak(
        state,
        LingEvent::Subscribed,
        Some(session.to_string()),
        kickoff,
    )
    .await;
}

async fn say(state: &Arc<ServerState>, session: &str, who: &DataAccount, waiting: record::Waiting) {
    if waits_for_its_account(&waiting) || !record::take(who, &waiting) {
        return;
    }
    let event = waiting.event;
    let world = world(state, who, &event).await;
    let Some(kickoff) = words::kickoff(&event, &world) else {
        return;
    };
    // Neither her line nor the status row in its place.
    if left_alone(&event, who, &kickoff) {
        return;
    }
    let said = match can_answer(state).await {
        true => speak(state, event.clone(), Some(session.to_string()), kickoff).await,
        false => false,
    };
    if said {
        // A sign-in's line told how the account stands: that is not news again.
        if let (LingEvent::SignedIn, Some(standing)) = (&event, &world.standing) {
            record::told(standing);
        }
        return;
    }
    if let Some(row) = words::floor(&event, &crate::language::effective()) {
        chat::keep_status_row(state, session, LEAD, &row).await;
    }
}

/// Whether `event` is about what `who` left alone. The greeting has no
/// matter; the tip is chosen among those that may be told (`server::welcome`).
fn left_alone(event: &LingEvent, who: &DataAccount, kickoff: &str) -> bool {
    let held = match event {
        LingEvent::Installed | LingEvent::StarterTip => false,
        LingEvent::Updated { .. }
        | LingEvent::SignedIn
        | LingEvent::SignedOut
        | LingEvent::PhoneJoined { .. }
        | LingEvent::TrialLow { .. }
        | LingEvent::AllowanceSpent { .. }
        | LingEvent::Subscribed
        | LingEvent::SubscriptionEnded { .. } => {
            !crate::leave_alone::may_raise(Some(who), words::happening(kickoff))
        }
    };
    if held {
        tracing::info!(
            "[ling-events] {} is about what they left alone",
            event.name()
        );
    }
    held
}

/// A phone just paired whose account claim nobody has vouched for yet.
fn waits_for_its_account(waiting: &record::Waiting) -> bool {
    let LingEvent::PhoneJoined { device } = &waiting.event else {
        return false;
    };
    let unvouched = row_of(device)
        .is_some_and(|d| person::whose_device(&d, mac_id().as_deref()) == "unverified");
    unvouched && now() - waiting.at < VOUCH_SECS
}

/// Whether some model of the person's can answer now.
async fn can_answer(state: &ServerState) -> bool {
    crate::account::learn_entitlement().await;
    !chat::usable_models(&*state.manager.models.read().await).is_empty()
}

// ---- the entry -------------------------------------------------------------------

/// Start Ling's own turn for `event` in `session` (`None`: a chat of its
/// own), from the facts in `kickoff`. THE one starter of her event turns: the
/// loop above for what was queued, `server::welcome` for the greeting and the
/// tip, whose rules decide when. Whether she spoke; a turn the page rang for
/// is only started here.
pub(crate) async fn speak(
    state: &Arc<ServerState>,
    event: LingEvent,
    session: Option<String>,
    kickoff: String,
) -> bool {
    tracing::info!("[ling-events] Ling speaks of {}", event.name());
    if event.rung_by_the_page() {
        let req = ChatRequest {
            agent_id: LEAD.to_string(),
            session_id: session,
            ..ChatRequest::saying(&kickoff)
        };
        chat::start_turn(state.clone(), req, chat::TurnOrigin::LingsEvent).await;
        return true;
    }
    let Some(session) = session else { return false };
    chat::event_line(state.clone(), &session, LEAD, &kickoff)
        .await
        .is_some()
}

// ---- what is true now ---------------------------------------------------------------

fn mac_id() -> Option<String> {
    match data::this_mac() {
        DataAccount::Account(id) => Some(id),
        DataAccount::Local => None,
    }
}

fn row_of(device: &str) -> Option<PairedDevice> {
    load_devices().into_iter().find(|d| d.id == device)
}

async fn world(state: &ServerState, who: &DataAccount, event: &LingEvent) -> words::World {
    match event {
        LingEvent::Updated { version } => {
            let skills = state.skills.list_skills().await;
            let apps: Vec<String> = skills.into_iter().map(|s| s.name).collect();
            let whats_new = whats_new::of(version, &apps, &crate::language::effective());
            words::World {
                whats_new,
                ..Default::default()
            }
        }
        LingEvent::SignedIn => {
            crate::account::learn_entitlement().await;
            let theirs =
                |d: &PairedDevice| d.kind() == DeviceKind::Phone && person::of_row(d).is_owner();
            words::World {
                name: crate::account::preferred::known(who),
                phones: load_devices()
                    .into_iter()
                    .filter(theirs)
                    .map(|d| d.name)
                    .collect(),
                standing: standing::last(who),
                ..Default::default()
            }
        }
        LingEvent::PhoneJoined { device } => words::World {
            phone: phone(device),
            ..Default::default()
        },
        LingEvent::Installed
        | LingEvent::SignedOut
        | LingEvent::TrialLow { .. }
        | LingEvent::AllowanceSpent { .. }
        | LingEvent::Subscribed
        | LingEvent::SubscriptionEnded { .. }
        | LingEvent::StarterTip => words::World::default(),
    }
}

fn phone(device: &str) -> Option<words::Phone> {
    let row = row_of(device)?;
    let level = crate::server::people::current()
        .level_of(&person::of_row(&row))
        .as_str();
    let whose = match person::whose_device(&row, mac_id().as_deref()) {
        "owner" => words::Whose::Owner,
        "other" => words::Whose::Other {
            person: crate::state_fs::devices::person_label(&row.account),
            level,
        },
        "signed_out" => words::Whose::NoAccount { level },
        _ => words::Whose::Unconfirmed { level },
    };
    Some(words::Phone {
        name: row.name,
        whose,
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::names_for_the_phone;
