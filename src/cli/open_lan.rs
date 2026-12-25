//! `ling open-lan on | off | show` — the open-network switch
//! (`server::open_lan`), for a machine with no screen whose Settings page is
//! itself behind the gate. Run on the machine.
//!
//! A running engine is asked over loopback (`PUT /api/open-lan`), so it is the
//! one writer of its config and the change is in force at once, no restart.
//! With no engine running the config file is written, and the switch is read
//! when the engine starts.

use crate::config::Config;
use anyhow::{Context, Result};
use serde_json::json;
use std::time::Duration;

#[derive(clap::Subcommand, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Anyone on this network may use this Linggen, as the owner
    On,
    /// Back to pairing: only paired devices and this machine
    Off,
    /// Say whether it is on
    Show,
}

pub async fn run(action: Action, config: &Config, port: u16) -> Result<()> {
    for line in lines(action, config, port, None).await? {
        println!("{line}");
    }
    Ok(())
}

/// What the command says, one line each.
/// `config_dir` is where the config file is written when no engine runs
/// (`None`: the home's own).
async fn lines(
    action: Action,
    config: &Config,
    port: u16,
    config_dir: Option<&std::path::Path>,
) -> Result<Vec<String>> {
    let on = match action {
        Action::Show => return Ok(vec![state_line(config.server.open_lan)]),
        Action::On => true,
        Action::Off => false,
    };
    let reached_engine = ask_engine(port, on).await;
    if !reached_engine {
        write_config(config, on, config_dir)?;
    }
    let mut out = vec![state_line(on)];
    out.push(if reached_engine {
        "In force now; no restart needed.".to_string()
    } else {
        "Saved. It takes effect when Linggen starts.".to_string()
    });
    // A running engine's own bind is not the config's (`--host`); say it only
    // of the engine this command will not see start.
    if on && !reached_engine && is_loopback_only(&config.server.host()) {
        out.push(format!(
            "Linggen listens on {} only. Set [server].url to 0.0.0.0:{port} to reach it.",
            config.server.host()
        ));
    }
    Ok(out)
}

/// The one line `show` and the switch's commands lead with.
fn state_line(on: bool) -> String {
    if on {
        format!("Open network: on. {}", crate::server::open_lan::WARNING)
    } else {
        "Open network: off.".to_string()
    }
}

fn is_loopback_only(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// Ask the running engine to move the switch. False when none answers, or
/// what answers is not an engine that moved it (an older engine, or another
/// program, answers an unknown path with a page or a 404): it must say `on`.
async fn ask_engine(port: u16, on: bool) -> bool {
    let sent = reqwest::Client::new()
        .put(format!("http://127.0.0.1:{port}/api/open-lan"))
        .json(&json!({ "on": on }))
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    let Ok(reply) = sent else {
        return false;
    };
    if !reply.status().is_success() {
        return false;
    }
    let body = reply.json::<serde_json::Value>().await.ok();
    body.is_some_and(|b| b["on"] == on)
}

/// No engine to ask: the switch is written to the config file.
fn write_config(config: &Config, on: bool, config_dir: Option<&std::path::Path>) -> Result<()> {
    let mut next = config.clone();
    next.server.open_lan = on;
    next.save_runtime(config_dir)
        .context("could not save the config")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A port nothing listens on: no engine to ask.
    const NO_ENGINE: u16 = 1;

    #[tokio::test]
    async fn show_says_the_state_in_one_line() {
        let mut config = Config::default();
        let shown = lines(Action::Show, &config, NO_ENGINE, None).await.unwrap();
        assert_eq!(shown, ["Open network: off."]);
        config.server.open_lan = true;
        let shown = lines(Action::Show, &config, NO_ENGINE, None).await.unwrap();
        assert_eq!(shown.len(), 1);
        assert!(
            shown[0].contains(crate::server::open_lan::WARNING),
            "{shown:?}"
        );
    }

    /// No engine answers: the config file holds the switch, and the command
    /// says it takes effect when Linggen starts.
    #[tokio::test]
    async fn on_and_off_without_an_engine_write_the_config() {
        let home = tempfile::tempdir().unwrap();
        let config = Config::default();
        let path = Config::runtime_config_path(Some(home.path()));
        let said = lines(Action::On, &config, NO_ENGINE, Some(home.path()))
            .await
            .unwrap();
        assert!(said[0].starts_with("Open network: on."), "{said:?}");
        assert!(said.contains(&"Saved. It takes effect when Linggen starts.".to_string()));
        assert!(
            Config::from_toml(&std::fs::read_to_string(&path).unwrap())
                .unwrap()
                .server
                .open_lan
        );
        let said = lines(Action::Off, &config, NO_ENGINE, Some(home.path()))
            .await
            .unwrap();
        assert_eq!(said[0], "Open network: off.");
        assert!(
            !std::fs::read_to_string(&path).unwrap().contains("open_lan"),
            "off is not written"
        );
    }

    /// An engine that answers is the one writer: the command writes no file.
    #[tokio::test]
    async fn on_with_an_engine_asks_it_and_writes_nothing() {
        let app = axum::Router::new().route(
            "/api/open-lan",
            axum::routing::put(|axum::Json(b): axum::Json<serde_json::Value>| async move {
                assert_eq!(b["on"], true);
                axum::Json(serde_json::json!({ "on": true }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let home = tempfile::tempdir().unwrap();
        let said = lines(Action::On, &Config::default(), port, Some(home.path()))
            .await
            .unwrap();
        assert!(
            said.contains(&"In force now; no restart needed.".to_string()),
            "{said:?}"
        );
        assert!(!Config::runtime_config_path(Some(home.path())).exists());
    }

    /// Something that answers 200 with a page (an engine without the route)
    /// is not an engine that moved the switch: the file is written.
    #[tokio::test]
    async fn an_answer_that_is_not_the_switchs_is_not_taken_for_it() {
        let app = axum::Router::new().fallback(|| async { "<html>a page</html>" });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let home = tempfile::tempdir().unwrap();
        let said = lines(Action::On, &Config::default(), port, Some(home.path()))
            .await
            .unwrap();
        assert!(
            said.contains(&"Saved. It takes effect when Linggen starts.".to_string()),
            "{said:?}"
        );
    }

    #[test]
    fn a_loopback_bind_is_warned_about() {
        assert!(is_loopback_only("127.0.0.1"));
        assert!(!is_loopback_only("0.0.0.0"));
    }
}
