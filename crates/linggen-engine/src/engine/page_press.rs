//! A button of an app's open page, pressed by Ling (`press:` on a skill's
//! tool; doc/skill-spec.md § A button of the page).
//!
//! One desk carries every press: the open page stands here ([`stand`], its
//! long poll), is handed the press, does what its own button does, and says
//! what came of it ([`answer`]). What Ling is told is the page's own word;
//! where there is none (no page, no answer) she is told that, never that it
//! was done. Nothing here knows an app or a button by name.
//!
//! A page stands for one app in one account's data ([`Seat`]): a press made
//! in another account's name never reaches it. Who may stand is the route's
//! (`server::api::page_press`: this Mac's own page), who may press is
//! [`Tools::press_button`](super::tools::Tools::press_button)'s.

use crate::account::data::DataAccount;
use crate::util::LockExt;
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Notify};

/// How long a page that was here a moment ago is waited for before the app
/// is opened: the gap between two of its polls.
const BETWEEN_POLLS: Duration = Duration::from_millis(if cfg!(test) { 400 } else { 2_000 });
/// How long an opened app's page may take to come up and stand here.
const PAGE_WAIT: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 12_000 });
/// The longest a page's word may be: a sentence or two.
const SAID_CHARS: usize = 600;

/// Whose page: an app, in one account's data.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Seat {
    pub app: String,
    pub account: DataAccount,
}

/// A press as the page is handed it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Press {
    pub id: String,
    pub button: String,
    pub args: Value,
}

/// What the page says came of a press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub done: bool,
    pub said: String,
}

/// A page standing at the desk.
struct Page {
    id: String,
    hand: oneshot::Sender<Press>,
}

#[derive(Default)]
struct AtSeat {
    /// The pages standing now, the one last in front at the end.
    pages: Vec<Page>,
    /// When a page last came or went.
    seen: Option<Instant>,
}

#[derive(Default)]
struct Desk {
    seats: HashMap<Seat, AtSeat>,
    /// The presses handed over and not answered yet.
    handed: HashMap<String, (Seat, oneshot::Sender<Said>)>,
}

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(Default::default);
static CAME: LazyLock<Arc<Notify>> = LazyLock::new(Default::default);

impl Desk {
    fn leave(&mut self, seat: &Seat, page: &str) {
        if let Some(at) = self.seats.get_mut(seat) {
            at.pages.retain(|p| p.id != page || !p.hand.is_closed());
            at.seen = Some(Instant::now());
        }
    }

    /// Hand `press` to the page last in front; it comes back when none
    /// stands here.
    fn hand(&mut self, seat: &Seat, mut press: Press) -> Result<oneshot::Receiver<Said>, Press> {
        let at = self.seats.entry(seat.clone()).or_default();
        while let Some(page) = at.pages.pop() {
            at.seen = Some(Instant::now());
            let id = press.id.clone();
            match page.hand.send(press) {
                Ok(()) => {
                    let (tell, told) = oneshot::channel();
                    self.handed.insert(id, (seat.clone(), tell));
                    return Ok(told);
                }
                Err(back) => press = back,
            }
        }
        Err(press)
    }
}

/// Take a waiting page off the desk when its request is dropped.
struct Leaving<'a>(&'a Seat, &'a str);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        DESK.lock_ok().leave(self.0, self.1);
    }
}

/// Forget a press nobody waits for any more.
struct Forget(String);

impl Drop for Forget {
    fn drop(&mut self) {
        DESK.lock_ok().handed.remove(&self.0);
    }
}

/// Page `page` of `seat` stands here for `wait`: the press handed to it, or
/// none. Standing again under the same id takes the place of its earlier
/// wait. `front`: it is the page the person sees, and is handed the next one.
pub async fn stand(seat: &Seat, page: &str, front: bool, wait: Duration) -> Option<Press> {
    let (hand, handed) = oneshot::channel();
    {
        let mut desk = DESK.lock_ok();
        let at = desk.seats.entry(seat.clone()).or_default();
        at.pages.retain(|p| p.id != page && !p.hand.is_closed());
        at.seen = Some(Instant::now());
        let new = Page {
            id: page.to_string(),
            hand,
        };
        match front {
            true => at.pages.push(new),
            false => at.pages.insert(0, new),
        }
    }
    CAME.notify_waiters();
    let _leaving = Leaving(seat, page);
    let mut handed = handed;
    tokio::select! {
        press = &mut handed => press.ok(),
        _ = tokio::time::sleep(wait) => {
            // One handed over as the wait ran out is still this page's.
            handed.close();
            handed.try_recv().ok()
        }
    }
}

/// The page's word on press `id`. False when nobody waits for it: it was
/// never `seat`'s, or its asker is gone.
pub fn answer(seat: &Seat, id: &str, said: Said) -> bool {
    let mut desk = DESK.lock_ok();
    if desk.handed.get(id).is_none_or(|(whose, _)| whose != seat) {
        return false;
    }
    let Some((_, tell)) = desk.handed.remove(id) else {
        return false;
    };
    let said = Said {
        said: said.said.trim().chars().take(SAID_CHARS).collect(),
        ..said
    };
    tell.send(said).is_ok()
}

/// Press `button` on `seat`'s page and wait up to `answer_wait` for its
/// word. With no page here, `open` is called once to bring the app up; its
/// `false` says it cannot be. An error is a sentence for Ling.
pub async fn press(
    seat: &Seat,
    button: &str,
    args: Value,
    answer_wait: Duration,
    open: impl FnOnce() -> bool,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let press = Press {
        id: id.clone(),
        button: button.to_string(),
        args,
    };
    let _forget = Forget(id);
    let told = hand_over(seat, press, open).await?;
    match tokio::time::timeout(answer_wait, told).await {
        Ok(Ok(Said { done: true, said })) => Ok(said),
        Ok(Ok(Said { done: false, said })) => anyhow::bail!("not done: {said}"),
        _ => anyhow::bail!(
            "the page has not said whether it is done. Do not say it is: tell the person to look at the page"
        ),
    }
}

/// Give `press` to a page of `seat`, opening the app when none is there.
async fn hand_over(
    seat: &Seat,
    press: Press,
    open: impl FnOnce() -> bool,
) -> Result<oneshot::Receiver<Said>> {
    let mut press = press;
    let mut open = Some(open);
    let begun = Instant::now();
    let mut until = begun;
    loop {
        // Listening before looking, so a page that comes between is not missed.
        let came = CAME.notified();
        tokio::pin!(came);
        came.as_mut().enable();
        press = match DESK.lock_ok().hand(seat, press) {
            Ok(told) => return Ok(told),
            Err(back) => back,
        };
        if open.is_some() && until == begun && was_here(seat) {
            until = begun + BETWEEN_POLLS;
        }
        let left = until.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            let _ = tokio::time::timeout(left, came).await;
            continue;
        }
        match open.take().is_some_and(|open| open()) {
            true => until = Instant::now() + PAGE_WAIT,
            false => anyhow::bail!(
                "nothing was pressed: the page of '{}' is not open on this Mac, and did not come up. \
                 Say so, and that they can open it themselves",
                seat.app
            ),
        }
    }
}

/// Whether a page stood here a moment ago: it is between two polls.
fn was_here(seat: &Seat) -> bool {
    let desk = DESK.lock_ok();
    let seen = desk.seats.get(seat).and_then(|at| at.seen);
    seen.is_some_and(|t| t.elapsed() < BETWEEN_POLLS)
}

#[cfg(test)]
mod tests;
