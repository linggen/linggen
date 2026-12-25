//! [`Memory::call`] — memory's one JSON entry point: a verb's name and its
//! args, for a caller ([`Who`]), run through the verb table (`ops::verbs`),
//! with a replica's writes going to its primary, and a write that comes
//! before the embedding model is warm kept for later (`kept`).

#[cfg(test)]
#[path = "lock_tests.rs"]
mod lock_tests;
pub mod getting_ready;
pub mod kept;
mod reply;
mod route;
mod who;

pub use reply::Reply;
pub(crate) use route::{route_of, Route};
pub use who::{home_use, machine_only, scope_of, strip_claims, Home, Machine, Person, Who};

use crate::error::MemError;
use crate::handle::Memory;
use crate::ops::verbs::{self, Verb};
use crate::replica::forward;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// [`who::fit`] on a machine that is `machine`, for a host's test.
#[cfg(any(test, feature = "test-support"))]
pub fn fit_for_test(
    who: &Who,
    verb: &str,
    args: &mut Value,
    machine: &Machine,
) -> Result<(), MemError> {
    who::fit(who, verb, args, machine)
}

impl Memory {
    /// Run the verb `verb` with `args` (the JSON body its route takes) for
    /// `who`: fitted to the caller first ([`Memory::fit`] — refused, or
    /// given the caller's account), then as a request to its route would
    /// run: the activity clock is stamped, and
    ///
    /// - on a primary (or a store on its own) the verb runs here;
    /// - on a replica a read runs here, a primary-only verb is refused
    ///   (`REPLICA`, 409), and a write goes to the primary as these raw args
    ///   (anything queued earlier first; a pull after a success) — or, when
    ///   the primary does not answer, runs here and is queued for it — the
    ///   stamped args, so the primary scopes them as this store would.
    pub async fn call(
        self: &Arc<Self>,
        who: &Who,
        verb: &str,
        mut args: Value,
    ) -> Result<Reply, MemError> {
        self.fit(who, verb, &mut args)?;
        self.run(verb, args, kept::FULL_WAIT).await
    }

    /// Fit `args` for `verb` to `who` as this store's machine is now
    /// (`who::fit`), or refuse.
    pub fn fit(&self, who: &Who, verb: &str, args: &mut Value) -> Result<(), MemError> {
        who::fit(who, verb, args, &self.machine())
    }

    /// [`call`](Self::call) for args already fitted to their caller, who
    /// waits `wait` for the answer: a write is kept before that is over.
    pub(crate) async fn run(
        self: &Arc<Self>,
        verb: &str,
        mut args: Value,
        wait: Duration,
    ) -> Result<Reply, MemError> {
        self.mark_request();
        let verb = find(verb)?;
        refuse_retired(&args)?;
        // Before it is run here or sent on: an update whose whole change is
        // an empty summary clears it (the MCP doors say it earlier too,
        // `catalog::memory::said_empty`).
        if verb.name == "update" {
            if let Some(fields) = args.as_object_mut() {
                crate::memory::index::read_empty_summary(fields);
            }
        }
        // Before forwarding or applying a write: one that comes before the
        // model is warm is kept and applied once it is (`kept`), whatever
        // its route. A search waits for the warm-up as long as a write does
        // (the automatic recall, `skip_if_warming`, is answered at once);
        // past it, refused as WARMING_UP, which a model reads as
        // `getting_ready`, no failure. Neither loads a quiet CLI store.
        if let Some(kept) = kept::keep_or_run(self, verb.name, &args, wait).await? {
            return Ok(Reply::Kept(kept));
        }
        if verb.name == "search" {
            if let Some(error) = self.warming(patience_of(&args, wait)).await {
                return Err(error);
            }
        }
        self.dispatch(verb, args).await
    }

    /// A kept write, once the model is warm: run as it would have run then
    /// (its args fitted at the time of the call), past the keeping.
    pub(crate) async fn apply_kept(self: &Arc<Self>, verb: &str, args: Value) -> Result<Reply, MemError> {
        self.dispatch(find(verb)?, args).await
    }

    /// Run `verb` here, refuse it, or send it to the primary.
    async fn dispatch(self: &Arc<Self>, verb: &'static Verb, args: Value) -> Result<Reply, MemError> {
        match route::route(self, verb) {
            Route::Here => (verb.run)(Arc::clone(self), args).await.map(Reply::Done),
            Route::Refuse => Err(forward::primary_only(self)),
            Route::Forward => forward_or_queue(self, verb, args).await,
        }
    }
}

/// The fields memory stopped reading in 2026-12. A body is read leniently,
/// so a retired name would be read past: as a filter it would narrow
/// nothing, and an older `ling forget --indexed false` would delete every
/// row its other filters match. Every door's call passes `run`, so a body
/// that names one is refused here, before it is kept, run or sent on. The
/// MCP doors refuse them earlier, as fields their tools do not take.
const RETIRED_FIELDS: [&str; 6] =
    ["indexed", "outcome", "clear_outcome", "review_at", "bump_recalled", "bump_used"];

fn refuse_retired(args: &Value) -> Result<(), MemError> {
    let Some(fields) = args.as_object() else {
        return Ok(());
    };
    let named = RETIRED_FIELDS.iter().find(|f| fields.get(**f).is_some_and(|v| !v.is_null()));
    match named {
        Some(field) => Err(MemError::bad_request(format!(
            "`{field}` was retired in 2026-12; this caller is older than its Linggen. Update it (ling, the plugin)"
        ))),
        None => Ok(()),
    }
}

/// How a call waits for the warm-up: the automatic recall says
/// `skip_if_warming` and is answered at once; every other call waits as a
/// write does. Counted from the warm-up's start, so on a new Mac, fetching
/// the model for minutes, several searches do not each hold the turn.
fn patience_of(args: &Value, wait: Duration) -> crate::embed::Patience {
    match args.get("skip_if_warming").and_then(Value::as_bool) {
        Some(true) => crate::embed::Patience::AnswerNow,
        _ => kept::patience_within(wait),
    }
}

/// Whether `verb` writes rows a caller names: one given up on may still land.
pub fn is_write(verb: &str) -> bool {
    verbs::find(verb).is_some_and(|v| v.kind == verbs::Kind::Write)
}

fn find(name: &str) -> Result<&'static Verb, MemError> {
    verbs::find(name).ok_or_else(|| MemError::not_found(format!("no memory verb {name}")))
}

/// A replica's write: the primary's answer, or applied here and queued.
async fn forward_or_queue(
    state: &Arc<Memory>,
    verb: &Verb,
    args: Value,
) -> Result<Reply, MemError> {
    if let Some(answer) = forward::forward_in_order(state, verb.path, &args).await {
        return Ok(answer);
    }
    let data = (verb.run)(Arc::clone(state), args.clone()).await?;
    // Applied here; not queued means the primary will never hear of it.
    forward::queue(state, verb.path, args, &data).map_err(|e| {
        MemError::internal(anyhow::anyhow!(
            "applied on this machine but not queued for the primary: {e:#}"
        ))
    })?;
    Ok(Reply::Queued(data))
}
