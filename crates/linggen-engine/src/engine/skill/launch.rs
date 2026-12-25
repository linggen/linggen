//! An app brought up: the one `AppLaunched` every way of opening an app
//! sends (`RunApp`, a person's `/name`, a script's `/api/apps/launch`, a
//! press on a page that is not open), and the word of the window that opened
//! it ([`Shown`]): only a window knows whether a page came up.

use crate::engine::events::ServerEvent;
use crate::engine::skill::{AppConfig, Skill};
use crate::util::LockExt;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// How long a window may take to open an app's page and say so.
const SHOWN_WAIT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 4_000 });

/// The launches no window has answered yet.
static ASKED: LazyLock<Mutex<HashMap<String, oneshot::Sender<()>>>> = LazyLock::new(Default::default);

/// The address of `skill`'s own web page.
pub fn page_url(skill: &Skill, app: &AppConfig) -> String {
    format!("/apps/{}/{}", skill.name, app.entry)
}

/// The launch of `skill`'s `app` at `url`, asked for in `session`; with
/// `shown`, the window that opens it says so ([`shown`]).
pub fn launched(
    skill: &Skill,
    app: &AppConfig,
    url: String,
    session: Option<String>,
    shown: Option<&Shown>,
) -> ServerEvent {
    ServerEvent::AppLaunched {
        skill: skill.name.clone(),
        launcher: app.launcher.clone(),
        url,
        title: skill.description.clone(),
        width: app.width,
        height: app.height,
        session_id: session,
        launch: shown.map(|s| s.id.clone()),
    }
}

/// A launch whose asker waits to hear that a window opened the page.
pub struct Shown {
    id: String,
    told: oneshot::Receiver<()>,
}

impl Shown {
    pub fn new() -> Self {
        let id = uuid::Uuid::new_v4().to_string();
        let (tell, told) = oneshot::channel();
        ASKED.lock_ok().insert(id.clone(), tell);
        Self { id, told }
    }

    /// Whether a window said it opened the page. A window that does not (none
    /// is open, a browser refused the new tab) says nothing.
    pub async fn came_up(mut self) -> bool {
        matches!(tokio::time::timeout(SHOWN_WAIT, &mut self.told).await, Ok(Ok(())))
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        ASKED.lock_ok().remove(&self.id);
    }
}

/// A window opened the page of launch `id`. False when nobody waits for it.
pub fn shown(id: &str) -> bool {
    let tell = ASKED.lock_ok().remove(id);
    tell.is_some_and(|tell| tell.send(()).is_ok())
}
