use super::*;
use serde_json::json;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const LATER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const NOW: i64 = 1_800_000_000;

fn purchase(key: &str) -> Value {
    json!({ "key": key, "confirmed_at": NOW - 60, "product": "linggen_cloud", "covers": ["chat", "live_voice", "read_aloud"] })
}

/// A fresh plan read whose general reset (the day's) and monthly reset differ on purpose.
fn plan_read(status: &str) -> Value {
    json!({
        "cloud": {
            "purse": "plan", "percent": 40, "resets_at": "2027-01-15T00:00:00Z",
            "month_percent": 12.4, "month_resets_at": "2027-02-01T00:00:00Z", "limit": null
        },
        "plan": { "entitled": true, "status": status, "current_period_end": 1_802_000_000, "source": "stripe" },
        "purchase": purchase(KEY),
    })
}

fn proof(key: &str) -> Proof {
    proof_of(&purchase(key)).expect("proof")
}

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

// ---- the proof and its facts -------------------------------------------------

#[test]
fn only_an_opaque_key_for_linggen_cloud_is_a_proof() {
    let p = proof(KEY);
    assert_eq!(p.confirmed_at, NOW - 60);
    assert_eq!(p.covers, [Cover::Chat, Cover::LiveVoice, Cover::ReadAloud]);
    assert_eq!(
        proof_of(&json!({ "key": "sub_123", "confirmed_at": 1, "product": "linggen_cloud" })),
        None
    );
    assert_eq!(
        proof_of(&json!({ "key": KEY, "confirmed_at": 1, "product": "other" })),
        None
    );
    assert_eq!(
        proof_of(&json!({ "key": KEY, "product": "linggen_cloud" })),
        None
    );
    // A use the site names later is not passed on until it is listed.
    let p = proof_of(
        &json!({ "key": KEY, "confirmed_at": 1, "product": "linggen_cloud", "covers": ["chat", "images"] }),
    );
    assert_eq!(p.unwrap().covers, [Cover::Chat]);
}

#[test]
fn the_facts_are_the_months_as_the_site_states_them() {
    let f = facts_of(&plan_read("active"), &proof(KEY)).expect("facts");
    assert_eq!(
        f.month_used_percent, 12.4,
        "the month's percent is percent used"
    );
    // The monthly reset, never the general (the day's) one.
    assert_eq!(f.month_resets_at, at("2027-02-01T00:00:00Z"));
    assert_eq!(
        f.renewal,
        Renewal::Renews(DateTime::from_timestamp(1_802_000_000, 0).unwrap())
    );
    let f = facts_of(&plan_read("canceling"), &proof(KEY)).unwrap();
    assert_eq!(
        f.renewal,
        Renewal::EndsAt(DateTime::from_timestamp(1_802_000_000, 0).unwrap())
    );
    // Another status, or no period end, claims no billing date.
    assert_eq!(
        facts_of(&plan_read("past_due"), &proof(KEY))
            .unwrap()
            .renewal,
        Renewal::Unknown
    );
    let mut no_end = plan_read("active");
    no_end["plan"]["current_period_end"] = Value::Null;
    assert_eq!(
        facts_of(&no_end, &proof(KEY)).unwrap().renewal,
        Renewal::Unknown
    );
}

#[test]
fn a_missing_fact_offers_nothing_rather_than_a_guess() {
    let p = proof(KEY);
    // A stale trial read right after the purchase: not yet.
    let mut trial = plan_read("active");
    trial["cloud"] = json!({ "purse": "trial", "percent": 20, "resets_at": null });
    assert_eq!(facts_of(&trial, &p), None);
    // No month percent is not 100 % left.
    let mut no_percent = plan_read("active");
    no_percent["cloud"]
        .as_object_mut()
        .unwrap()
        .remove("month_percent");
    assert_eq!(facts_of(&no_percent, &p), None);
    // No monthly reset never falls back to the general one.
    let mut no_reset = plan_read("active");
    no_reset["cloud"]
        .as_object_mut()
        .unwrap()
        .remove("month_resets_at");
    assert_eq!(facts_of(&no_reset, &p), None);
    let mut odd = plan_read("active");
    odd["cloud"]["month_percent"] = json!(140);
    assert_eq!(facts_of(&odd, &p), None);
    assert_eq!(facts_of(&json!({}), &p), None);
}

// ---- the record --------------------------------------------------------------

#[test]
fn a_proof_present_at_the_first_read_here_was_bought_before() {
    let (record, offer) = judge(None, "u-a", Some(&proof(KEY)), NOW);
    assert!(!offer, "a restore or an upgrade is never thanked");
    let record = record.expect("the first read keeps a record");
    assert_eq!(record.owner, "u-a");
    assert_eq!(record.kept[KEY].how, How::Before);
    // Its later reads offer nothing for it either.
    assert_eq!(
        judge(Some(record), "u-a", Some(&proof(KEY)), NOW),
        (None, false)
    );
}

#[test]
fn a_purchase_after_the_first_read_is_new_once() {
    let (first, offer) = judge(None, "u-a", None, NOW);
    assert!(!offer);
    let first = first.expect("an empty record");
    let (changed, offer) = judge(Some(first.clone()), "u-a", Some(&proof(KEY)), NOW);
    assert!(offer, "a proof after the first read is new");
    assert_eq!(changed, None, "an offer writes nothing: the claim does");
    // No proof, no offer.
    assert_eq!(judge(Some(first), "u-a", None, NOW), (None, false));
}

fn scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("scratch");
    let file = dir.path().join("purchases").join("thanks.json");
    (dir, file)
}

#[test]
fn a_claim_is_kept_once_across_restarts_and_a_later_purchase_has_its_own() {
    let (_dir, file) = scratch();
    let (record, _) = judge(None, "u-a", None, NOW);
    write(&file, &record.unwrap()).unwrap();
    assert!(claim_at(&file, "u-a", KEY, NOW - 60));
    assert!(
        !claim_at(&file, "u-a", KEY, NOW - 60),
        "two reads of one purchase claim once"
    );
    // A restart reads the same record: the proof, read again, is not new.
    let kept = read(&file, "u-a").expect("kept");
    assert_eq!(kept.kept[KEY].how, How::Thanked);
    assert_eq!(
        judge(Some(kept.clone()), "u-a", Some(&proof(KEY)), NOW),
        (None, false)
    );
    // A genuinely new later purchase is its own.
    assert_eq!(judge(Some(kept), "u-a", Some(&proof(LATER)), NOW).1, true);
    assert!(claim_at(&file, "u-a", LATER, NOW));
}

#[test]
fn another_accounts_record_is_never_read_or_claimed() {
    let (_dir, file) = scratch();
    let (record, _) = judge(None, "u-a", None, NOW);
    write(&file, &record.unwrap()).unwrap();
    assert_eq!(read(&file, "u-b"), None);
    assert!(!claim_at(&file, "u-b", KEY, NOW), "no record of u-b there");
    assert!(read(&file, "u-a").unwrap().kept.is_empty());
}

#[test]
fn old_keys_are_dropped_after_the_proof_cannot_return() {
    let mut record = Record {
        v: 1,
        owner: "u-a".into(),
        kept: BTreeMap::new(),
    };
    record.kept.insert(
        KEY.into(),
        Kept {
            confirmed_at: NOW - KEEP_SECS - 1,
            how: How::Thanked,
        },
    );
    record.kept.insert(
        LATER.into(),
        Kept {
            confirmed_at: NOW - 60,
            how: How::Thanked,
        },
    );
    let (changed, _) = judge(Some(record), "u-a", None, NOW);
    let changed = changed.expect("pruned");
    assert_eq!(changed.kept.keys().collect::<Vec<_>>(), [LATER]);
}

// ---- the entry ---------------------------------------------------------------

/// The proof is taken out of every read, heard or not, so no cache, snapshot,
/// page or CLI ever carries it.
#[test]
fn the_proof_is_taken_out_of_every_read() {
    let mut ent = plan_read("active");
    heard(None, &mut ent, NOW);
    assert!(ent.get("purchase").is_none(), "{ent}");
    assert_eq!(ent["cloud"]["purse"], "plan", "the rest stays");
}

/// An offer for an account this Mac no longer stands as is never claimed
/// (account A bought; B signed in before her turn).
#[test]
fn an_offer_for_another_account_is_never_claimed() {
    let facts = facts_of(&plan_read("active"), &proof(KEY)).unwrap();
    let other = DataAccount::Account("u-not-this-mac".into());
    assert_ne!(data::this_mac(), other);
    let offer = Offer {
        who: other,
        key: KEY.into(),
        confirmed_at: NOW,
        facts,
    };
    assert!(!claim(&offer));
}
