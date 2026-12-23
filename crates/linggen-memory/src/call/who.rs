//! Whose rows a call reaches, and whose a row it writes is — decided here,
//! once, for every caller of [`Memory::call`](crate::Memory::call).
//!
//! Every row belongs to one account. A row with no account belongs to the
//! **home** account of the machine that holds the store (its host says
//! which, [`Machine`]; a replica's is its primary's). So:
//!
//! - the home account reads and writes the unstamped rows and those stamped
//!   with its id;
//! - any other account — another account signed in at this machine, or a
//!   phone's person — reads and writes only the rows stamped with its id;
//! - a row is stamped with the account its writer is now (none while this
//!   machine is signed out: it is the home account's).
//!
//! Whatever a caller's args said about accounts comes off first; the fitted
//! args then name the caller's scope (`account`, `home`) and, on a write,
//! its stamp (`account_id`, `account_name`). [`asker`] is the one decision
//! of whose a call is; [`AccountScope`] only renders it.
//!
//! A person's call (a phone) runs only a verb the table keeps per person
//! (`ops::verbs`, [`RunnableBy::Person`]); so does this machine's own use when
//! another account than home is signed in here: the upkeep records are
//! the home account's.

use crate::error::MemError;
use crate::memory::AccountScope;
use crate::ops::verbs::{self, RunnableBy};
use serde_json::{json, Map, Value};

/// Who a call is for. Every call names one; there is no default.
#[derive(Debug, Clone, PartialEq)]
pub enum Who {
    /// This machine's own use — its host's sessions and doors, the plugin
    /// hosts, the CLI. Whose it is, its host says at each call
    /// ([`Machine`], `Memory::set_machine`).
    Owner,
    /// A paired phone's person.
    Person(Person),
    /// A body fitted to its caller already: by this store before its
    /// host's own clean-ups (`Memory::fit`), or by an approved machine's host
    /// before it forwarded the write here. Run as given.
    Fitted,
}

/// A person as the store names them: the id rows are kept under, and the
/// name a row they write is labelled with.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: Option<String>,
}

/// Whose this machine's own use is now, as its host says: the account
/// signed in here (`None`: signed out) and this machine's home account.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Machine {
    pub signed_in: Option<Person>,
    pub home: Home,
}

/// The home account: the one the unstamped rows belong to.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Home {
    /// No account is home yet: a machine never signed in. Its own use,
    /// signed out, holds the unstamped rows.
    #[default]
    NotYet,
    /// The home account, by id.
    Account(String),
    /// Which account is home cannot be read: no one holds the unstamped
    /// rows until it can.
    Unknown,
}

impl Home {
    /// The home account's id, when there is one.
    pub fn id(&self) -> Option<&str> {
        match self {
            Home::Account(id) => Some(id),
            Home::NotYet | Home::Unknown => None,
        }
    }
}

/// Whose a call is, once its caller is known.
#[derive(Debug, Clone, PartialEq)]
enum Asker {
    /// The home account (`id`: its id, if it has one); `stamp`: the account
    /// a row written now is stamped with (`None`: signed out).
    Home {
        id: Option<String>,
        stamp: Option<Person>,
    },
    /// Any other account: its rows, and only those.
    Account(Person),
    /// No one: whose the call is cannot be said.
    Nobody,
}

/// THE decision of whose a call is: `account` (the one signed in at this
/// machine, or a phone's person; `None`: signed out) against the home
/// account `home`.
fn asker(account: Option<&Person>, home: &Home) -> Asker {
    match (account, home) {
        (Some(p), Home::Account(h)) if &p.id == h => Asker::Home {
            id: Some(h.clone()),
            stamp: Some(p.clone()),
        },
        (Some(p), _) => Asker::Account(p.clone()),
        (None, Home::Account(h)) => Asker::Home {
            id: Some(h.clone()),
            stamp: None,
        },
        (None, Home::NotYet) => Asker::Home {
            id: None,
            stamp: None,
        },
        (None, Home::Unknown) => Asker::Nobody,
    }
}

impl Asker {
    /// The rows this asker reads and touches.
    fn reads(&self) -> Option<AccountScope> {
        match self {
            Asker::Home { id, .. } => Some(AccountScope::Home(id.clone())),
            Asker::Account(p) => Some(AccountScope::Id(p.id.clone())),
            Asker::Nobody => None,
        }
    }

    /// The account a row this asker writes is stamped with.
    fn stamp(&self) -> Option<&Person> {
        match self {
            Asker::Home { stamp, .. } => stamp.as_ref(),
            Asker::Account(p) => Some(p),
            Asker::Nobody => None,
        }
    }
}

/// Whose a call by `who` is, on a machine that is `machine` now: the rows
/// it may read (`None`: none). What a host shows as "whose memory".
pub fn scope_of(who: &Who, machine: &Machine) -> Option<AccountScope> {
    match who {
        Who::Owner => asker(machine.signed_in.as_ref(), &machine.home).reads(),
        Who::Person(p) => asker(Some(p), &machine.home).reads(),
        Who::Fitted => None,
    }
}

/// This machine's own use when it is the home account's: the rows it reads
/// and the account a row it writes is stamped with. `None` when another
/// account is signed in here, or no one can be said — the store's direct
/// path (memory's CLI with no host running) serves the home account alone.
pub fn home_use(machine: &Machine) -> Option<(AccountScope, Option<Person>)> {
    let asker = asker(machine.signed_in.as_ref(), &machine.home);
    match &asker {
        Asker::Home { .. } => Some((asker.reads()?, asker.stamp().cloned())),
        Asker::Account(_) | Asker::Nobody => None,
    }
}

/// Fit `args` for `verb` to `who` on a machine that is `machine` now, or
/// refuse. The one place a call's args are given an account.
pub(crate) fn fit(
    who: &Who,
    verb: &str,
    args: &mut Value,
    machine: &Machine,
) -> Result<(), MemError> {
    let (asker, own_machine) = match who {
        Who::Fitted => return Ok(()),
        Who::Person(p) => (asker(Some(p), &machine.home), false),
        Who::Owner => (asker(machine.signed_in.as_ref(), &machine.home), true),
    };
    let Some(scope) = asker.reads() else {
        return Err(MemError::forbidden(
            "memory is closed: which account is this machine's home cannot be read",
        ));
    };
    let home_use = own_machine && matches!(asker, Asker::Home { .. });
    if home_use && reach(verb) == Some(RunnableBy::ThisMachine) {
        // The host's own machinery (a device's re-stamp, the accounts
        // listing): its body names accounts on purpose.
        return Ok(());
    }
    if !home_use && reach(verb) != Some(RunnableBy::Person) {
        return Err(MemError::forbidden(format!(
            "{verb} is not kept per account, so only the home account at this machine may run it"
        )));
    }
    if !home_use && !stampable(verb, args) {
        return Err(MemError::bad_request(format!(
            "{verb} takes a JSON object (and add_batch a list of them in facts)"
        )));
    }
    let Some(obj) = args.as_object_mut() else {
        // The home account's bare verb: nothing to fit.
        return Ok(());
    };
    put(verb, obj, &scope, asker.stamp(), home_use);
    Ok(())
}

fn reach(verb: &str) -> Option<RunnableBy> {
    verbs::find(verb).map(|v| v.reach)
}

/// May only this machine's owner run `verb` — not a phone, even the
/// owner's? (A verb that crosses account lines by design.)
pub fn machine_only(verb: &str) -> bool {
    reach(verb) == Some(RunnableBy::ThisMachine)
}

/// Can the fitting mark this body? It must be an object, and every element
/// of `add_batch`'s `facts` an object too — anything else would reach the
/// store unmarked, which it reads as the home account's.
fn stampable(verb: &str, args: &Value) -> bool {
    let Some(obj) = args.as_object() else {
        return false;
    };
    if verb != "add_batch" {
        return true;
    }
    obj.get("facts")
        .and_then(Value::as_array)
        .is_some_and(|facts| facts.iter().all(Value::is_object))
}

/// What a body may say about accounts; the fitting takes it all off.
const ACCOUNT_CLAIMS: &[&str] = &[
    "account",
    "account_id",
    "account_name",
    "all_accounts",
    "home",
];

/// The dream's warrant: this machine's home use's machinery, never another
/// caller's to claim.
const DREAM: &str = "dream";

fn strip(obj: &mut Map<String, Value>, keep_dream: bool) {
    for k in ACCOUNT_CLAIMS {
        obj.remove(*k);
    }
    if !keep_dream {
        obj.remove(DREAM);
    }
}

/// Name `scope` in a body: `account` and `home`. A home with no account
/// yet names nothing — a body that names no scope is read as the unstamped
/// rows alone (`AccountScope::from_args`).
fn name_scope(obj: &mut Map<String, Value>, scope: &AccountScope) {
    match scope {
        AccountScope::Home(None) | AccountScope::Any => {}
        AccountScope::Home(Some(id)) => {
            obj.insert("home".into(), json!(true));
            obj.insert("account".into(), json!(id));
        }
        AccountScope::Id(id) => {
            obj.insert("account".into(), json!(id));
        }
    }
}

/// Stamp a row being written with `stamp` (none: no account).
fn mark(obj: &mut Map<String, Value>, stamp: Option<&Person>) {
    let Some(p) = stamp else {
        return;
    };
    obj.insert("account_id".into(), json!(p.id));
    obj.insert("account_name".into(), json!(p.name));
}

/// Take every claim off `obj`, then name the caller's scope and, on a
/// write, its stamp.
fn put(
    verb: &str,
    obj: &mut Map<String, Value>,
    scope: &AccountScope,
    stamp: Option<&Person>,
    keep_dream: bool,
) {
    strip(obj, keep_dream);
    name_scope(obj, scope);
    match verb {
        "add" => mark(obj, stamp),
        "add_batch" => {
            let Some(facts) = obj.get_mut("facts").and_then(Value::as_array_mut) else {
                return;
            };
            for fo in facts.iter_mut().filter_map(Value::as_object_mut) {
                strip(fo, keep_dream);
                name_scope(fo, scope);
                mark(fo, stamp);
            }
        }
        _ => {}
    }
}

/// Take every account claim (and the dream's warrant) off `args` before a
/// call this machine's host makes for another caller as its own use (the
/// home account's own phone).
pub fn strip_claims(args: &mut Value) {
    let Some(obj) = args.as_object_mut() else {
        return;
    };
    strip(obj, false);
    if let Some(facts) = obj.get_mut("facts").and_then(Value::as_array_mut) {
        for fo in facts.iter_mut().filter_map(Value::as_object_mut) {
            strip(fo, false);
        }
    }
}

#[cfg(test)]
#[path = "who_tests.rs"]
mod tests;
