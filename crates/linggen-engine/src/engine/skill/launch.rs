//! An app brought up: the one `AppLaunched` every way of opening an app
//! sends (`RunApp`, a person's `/name`, a script's `/api/apps/launch`, a
//! press on a page that is not open).

use crate::engine::events::ServerEvent;
use crate::engine::skill::{AppConfig, Skill};

/// The address of `skill`'s own web page.
pub fn page_url(skill: &Skill, app: &AppConfig) -> String {
    format!("/apps/{}/{}", skill.name, app.entry)
}

/// The launch of `skill`'s `app` at `url`, asked for in `session`.
pub fn launched(
    skill: &Skill,
    app: &AppConfig,
    url: String,
    session: Option<String>,
) -> ServerEvent {
    ServerEvent::AppLaunched {
        skill: skill.name.clone(),
        launcher: app.launcher.clone(),
        url,
        title: skill.description.clone(),
        width: app.width,
        height: app.height,
        session_id: session,
    }
}
