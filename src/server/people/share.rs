//! What this Mac's owner shares of their own data (`doc/product-spec.md`
//! design principle 9, its one exception): an app's sync folder, opened to
//! the household by the owner's own hand, off until then.
//!
//! The one place that answers whether a person may see it is
//! [`People::shared_reach`]; the doors (`api::skill_share`) and the greeting
//! ([`People::shared_with`]) both ask it. A share belongs to the account that
//! opened it and counts only while this Mac is signed in to that account. It
//! gives no more than reading: the other's own data stays in their own place.

use std::collections::BTreeMap;

use crate::account::data::{reach_app, AppReach, DataAccount};
use crate::server::person::Person;

use super::People;

/// The apps shared, each with the accounts that share it (`owner.shared`).
pub(super) type Shares = BTreeMap<String, Vec<DataAccount>>;

/// Why a person is not shown an app's shared folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotShared {
    /// They may not use the app at all ([`People::may_use_app`]).
    NotTheirApp,
    /// The owner shares nothing of it (or it is the owner who asks: their
    /// own library is theirs already).
    Off,
}

impl People {
    /// Whether `owner` shares app `app` from this Mac.
    pub(crate) fn is_shared(&self, app: &str, owner: &DataAccount) -> bool {
        self.owner
            .shared
            .get(app)
            .is_some_and(|by| by.contains(owner))
    }

    /// `owner` shares app `app`, or takes it back.
    pub(crate) fn set_shared(&mut self, app: &str, owner: &DataAccount, on: bool) {
        let by = self.owner.shared.entry(app.to_string()).or_default();
        by.retain(|account| account != owner);
        if on {
            by.push(owner.clone());
        }
        if by.is_empty() {
            self.owner.shared.remove(app);
        }
    }

    /// The owner's data of app `app` as `person` may read it, with this Mac
    /// signed in to `owner`: another account that may use the app, while
    /// `owner` shares it.
    pub(crate) fn shared_reach(
        &self,
        person: &Person,
        app: &str,
        owner: &DataAccount,
    ) -> Result<AppReach, NotShared> {
        if !self.may_use_app(person, app) {
            return Err(NotShared::NotTheirApp);
        }
        if !person.is_another() || !self.is_shared(app, owner) {
            return Err(NotShared::Off);
        }
        reach_app(app, owner).ok_or(NotShared::Off)
    }

    /// The apps shared with `person`, with this Mac signed in to `owner`.
    pub(crate) fn shared_with(&self, person: &Person, owner: &DataAccount) -> Vec<String> {
        let open = |app: &&String| self.shared_reach(person, app, owner).is_ok();
        self.owner.shared.keys().filter(open).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::people::Role;

    fn account(id: &str) -> DataAccount {
        DataAccount::Account(id.into())
    }

    fn friend() -> Person {
        Person::for_test(Some("u-friend"))
    }

    /// On, a person whose group has the app reads the owner's folder; off,
    /// taken back, kept by the owner, or in a group without it: nothing.
    #[test]
    fn a_share_is_read_while_it_is_on_by_those_given_the_app() {
        crate::account::data::declare_for_test("dj");
        let owner = crate::account::data::this_mac();
        let mut people = People::default();
        let reach = |people: &People, who: &Person| people.shared_reach(who, "dj", &owner);
        assert_eq!(
            reach(&people, &friend()),
            Err(NotShared::Off),
            "off until the owner opens it"
        );
        assert!(people.shared_with(&friend(), &owner).is_empty());

        people.set_shared("dj", &owner, true);
        assert_eq!(
            reach(&people, &friend()).unwrap().account(),
            &owner,
            "a Guest has DJ"
        );
        assert_eq!(people.shared_with(&friend(), &owner), ["dj"]);
        assert_eq!(
            reach(&people, &crate::server::person::owner()),
            Err(NotShared::Off)
        );
        for nobody in [
            Person::for_test(Some(&crate::server::person::stamp_of("dev-1"))),
            crate::server::person::no_one(),
        ] {
            assert_eq!(
                reach(&people, &nobody),
                Err(NotShared::NotTheirApp),
                "no account, no share"
            );
        }

        let mut kept = people.clone();
        kept.keep_for_owner(vec!["dj".into()]);
        assert_eq!(reach(&kept, &friend()), Err(NotShared::NotTheirApp));
        assert!(kept.shared_with(&friend(), &owner).is_empty());
        let mut without = people.clone();
        let guest = without.roles()[0].clone();
        without
            .save_role(Role {
                apps: Some(vec!["lingjing".into()]),
                ..guest
            })
            .unwrap();
        assert_eq!(reach(&without, &friend()), Err(NotShared::NotTheirApp));

        people.set_shared("dj", &owner, false);
        assert_eq!(reach(&people, &friend()), Err(NotShared::Off), "taken back");
        assert!(people.owner.shared.is_empty());
    }

    /// A share is the account's that opened it: with this Mac signed in to
    /// another, nothing of either is shared.
    #[test]
    fn a_share_counts_only_for_the_account_that_opened_it() {
        crate::account::data::declare_for_test("dj");
        let mut people = People::default();
        people.set_shared("dj", &account("u-owner"), true);
        assert!(people.is_shared("dj", &account("u-owner")));
        assert!(!people.is_shared("dj", &account("u-second")));
        assert_eq!(
            people.shared_reach(&friend(), "dj", &account("u-second")),
            Err(NotShared::Off)
        );
        let kept: People = serde_json::from_str(&serde_json::to_string(&people).unwrap()).unwrap();
        assert_eq!(kept, people);
    }
}
