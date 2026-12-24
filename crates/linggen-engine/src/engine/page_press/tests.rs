//! The desk between Ling and an app's open page.

use super::*;
use serde_json::json;

const LONG: Duration = Duration::from_secs(60);

fn seat(app: &str) -> Seat {
    Seat {
        app: app.into(),
        account: DataAccount::Account("u-1".into()),
    }
}

/// A page that answers every press with `done` and its own name.
fn page(
    seat: &Seat,
    name: &'static str,
    front: bool,
    done: bool,
) -> tokio::task::JoinHandle<Option<Press>> {
    let seat = seat.clone();
    tokio::spawn(async move {
        let press = stand(&seat, name, front, LONG).await?;
        answer(
            &seat,
            &press.id,
            Said {
                done,
                said: format!("{name}: {}", press.button),
            },
        );
        Some(press)
    })
}

async fn standing(seat: &Seat, pages: usize) {
    while DESK
        .lock_ok()
        .seats
        .get(seat)
        .map_or(0, |at| at.pages.len())
        < pages
    {
        tokio::task::yield_now().await;
    }
}

fn never() -> bool {
    panic!("the page is open: the app is not opened again")
}

#[tokio::test]
async fn the_page_is_handed_the_press_and_its_word_is_the_answer() {
    let at = seat("pp-word");
    let pages = page(&at, "tab", true, true);
    standing(&at, 1).await;
    let said = press(&at, "begin", json!({"in": "en"}), LONG, never)
        .await
        .unwrap();
    assert_eq!(said, "tab: begin");
    let taken = pages.await.unwrap().unwrap();
    assert_eq!(
        (taken.button.as_str(), &taken.args),
        ("begin", &json!({"in": "en"}))
    );

    let _pages = page(&at, "tab", true, false);
    standing(&at, 1).await;
    let why = press(&at, "begin", json!({}), LONG, never)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(why, "not done: tab: begin");
}

/// Not open: the app is brought up once, and the press waits for its page.
#[tokio::test]
async fn a_page_that_is_not_open_is_opened_and_waited_for() {
    let at = seat("pp-open");
    let opens = at.clone();
    let open = move || {
        page(&opens, "new", true, true);
        true
    };
    assert_eq!(
        press(&at, "begin", json!({}), LONG, open).await.unwrap(),
        "new: begin"
    );
    for up in [true, false] {
        let gone = seat("pp-gone");
        let why = press(&gone, "begin", json!({}), LONG, || up)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            why.contains("nothing was pressed") && why.contains("'pp-gone'"),
            "{why}"
        );
    }
}

/// Between two of its polls a page is waited for, not opened again.
#[tokio::test]
async fn a_page_between_two_polls_is_not_opened_again() {
    let at = seat("pp-gap");
    assert_eq!(
        stand(&at, "tab", true, Duration::from_millis(5)).await,
        None
    );
    let back = at.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        page(&back, "tab", true, true).await
    });
    assert_eq!(
        press(&at, "begin", json!({}), LONG, never).await.unwrap(),
        "tab: begin"
    );
}

/// A page that says nothing is never taken for done.
#[tokio::test]
async fn a_page_that_does_not_answer_is_said_so() {
    let at = seat("pp-mute");
    let mute = at.clone();
    let taken = tokio::spawn(async move { stand(&mute, "tab", true, LONG).await });
    standing(&at, 1).await;
    let why = press(&at, "begin", json!({}), Duration::from_millis(50), never)
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("Do not say it is"), "{why}");
    let id = taken.await.unwrap().unwrap().id;
    let late = Said {
        done: true,
        said: "late".into(),
    };
    assert!(!answer(&at, &id, late), "nobody waits any more");
}

/// The page last in front is handed the press; one that stands again takes
/// its own earlier place.
#[tokio::test]
async fn the_page_in_front_is_pressed() {
    let at = seat("pp-front");
    page(&at, "front", true, true);
    standing(&at, 1).await;
    page(&at, "behind", false, true);
    standing(&at, 2).await;
    page(&at, "front", true, true);
    tokio::task::yield_now().await;
    assert_eq!(DESK.lock_ok().seats[&at].pages.len(), 2);
    assert_eq!(
        press(&at, "begin", json!({}), LONG, never).await.unwrap(),
        "front: begin"
    );
}

/// Another account's page is not this one's: it is neither pressed nor may
/// it answer.
#[tokio::test]
async fn another_accounts_page_is_never_pressed() {
    let mine = seat("pp-whose");
    let theirs = Seat {
        account: DataAccount::Account("u-2".into()),
        ..mine.clone()
    };
    let other = page(&theirs, "theirs", true, true);
    standing(&theirs, 1).await;
    let why = press(&mine, "begin", json!({}), LONG, || false)
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("nothing was pressed"), "{why}");
    assert!(!other.is_finished());

    let (at, them) = (mine.clone(), theirs.clone());
    tokio::spawn(async move {
        let press = stand(&at, "tab", true, LONG).await.unwrap();
        assert!(!answer(
            &them,
            &press.id,
            Said {
                done: true,
                said: "from elsewhere".into()
            }
        ));
        assert!(answer(
            &at,
            &press.id,
            Said {
                done: true,
                said: "mine".into()
            }
        ));
    });
    standing(&mine, 1).await;
    assert_eq!(
        press(&mine, "begin", json!({}), LONG, never).await.unwrap(),
        "mine"
    );
}

/// A call dropped before a page took it presses nothing afterwards.
#[tokio::test]
async fn a_dropped_call_presses_nothing_later() {
    let at = seat("pp-dropped");
    let gone = press(&at, "begin", json!({}), LONG, || true);
    assert!(tokio::time::timeout(Duration::from_millis(50), gone)
        .await
        .is_err());
    assert_eq!(
        stand(&at, "tab", true, Duration::from_millis(50)).await,
        None
    );
}
