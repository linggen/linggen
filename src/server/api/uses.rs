//! Owner's defaults: a snapshot for the card and one validated edit per PUT.

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use linggen_engine::pictures;
use serde::{Deserialize, Serialize};

use super::{
    providers::{owner_refusal, parse, save_config, Failure, BAD},
    tts,
};
use crate::{
    config::{providers::Way, Config, ModelConfig},
    provider::models::{providers_view::provider_source, ModelManager, NotReady},
    runtime,
    server::ServerState,
};

#[derive(Clone, Serialize)]
struct Source {
    way: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_gb: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    free: bool,
}

impl Source {
    fn new(way: Way, provider: Option<String>) -> Self {
        Self {
            way: way.as_str(),
            provider,
            size_gb: None,
            free: way == Way::Local,
        }
    }

    fn chat(row: &ModelConfig) -> Self {
        let (provider, way) = provider_source(row.sign_in(), row.provider_name(), &row.url);
        Self::new(
            way,
            (way != Way::Subscription && !provider.is_empty()).then_some(provider),
        )
    }
}

#[derive(Serialize)]
struct OptionRow {
    id: String,
    name: String,
    source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_id: Option<String>,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<NotReady>,
    /// A local lane not yet ready: what it needs, what this Mac has, and its
    /// fetch (`runtime::LaneView`, decided there).
    #[serde(skip_serializing_if = "Option::is_none")]
    lane: Option<runtime::LaneView>,
}

impl OptionRow {
    fn new(id: &str, name: &str, source: Source, state: &'static str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            source,
            model_id: None,
            state,
            reason: None,
            lane: None,
        }
    }

    /// A chosen-on-demand lane's model: `ready` on disk, else downloadable
    /// exactly when the lane's gate (memory and free disk) admits this Mac.
    fn lane(id: &str, model: &str, ready: bool, view: runtime::LaneView) -> Self {
        let row = Self::local(id, model, ready, view.refused.is_none());
        Self { lane: (!ready).then_some(view), ..row }
    }

    fn local(id: &str, model: &str, ready: bool, supported: bool) -> Self {
        let hub = runtime::HUB_MODELS
            .iter()
            .find(|m| m.repo == model)
            .expect("declared local model");
        let source = Source {
            size_gb: Some(hub.size_gb),
            ..Source::new(Way::Local, None)
        };
        let state = if ready {
            "ready"
        } else if supported {
            "download"
        } else {
            "unavailable"
        };
        OptionRow {
            model_id: Some(model.into()),
            ..Self::new(id, hub.name, source, state)
        }
    }
}

#[derive(Serialize)]
struct Use {
    choice: Option<String>,
    options: Vec<OptionRow>,
    effective: Option<String>,
}

impl Use {
    fn new(choice: Option<&str>, options: Vec<OptionRow>, effective: Option<&str>) -> Self {
        Self {
            choice: choice.map(Into::into),
            options,
            effective: effective.map(Into::into),
        }
    }

    fn accepts(&self, id: &str, states: &[&str]) -> bool {
        self.options
            .iter()
            .any(|o| o.id == id && states.contains(&o.state))
    }
}

#[derive(Serialize)]
struct Table {
    chat: Use,
    chain: Vec<String>,
    model_fallback: bool,
    effort: std::collections::BTreeMap<String, Use>,
    speak: Use,
    voice: Use,
    draw: Use,
    hear: Use,
}

fn chat_row(models: &ModelManager, row: &ModelConfig) -> OptionRow {
    let reason = models.readiness(&row.id).and_then(|r| r.reason);
    let state = match reason {
        None => "ready",
        Some(NotReady::NoKey) => "no_key",
        Some(NotReady::NotSignedIn | NotReady::SignInExpired | NotReady::ProviderSignIn) => {
            "signed_out"
        }
        Some(_) => "unavailable",
    };
    let name = models.display_name(row);
    let name = if name == row.model {
        name.rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&name)
    } else {
        &name
    };
    OptionRow {
        reason,
        model_id: (name != row.model).then(|| row.model.clone()),
        ..OptionRow::new(&row.id, name, Source::chat(row), state)
    }
}

/// Dictation: one fact, no choice. A Mac hears with Apple's own on-device recognition
/// (`runtime::hearing_by_apple`, as `stt::default_provider` decides); elsewhere Whisper.
fn hear_use(state: &ServerState) -> Use {
    if !runtime::hearing_by_apple() {
        let ready = runtime::hearing_ready();
        return Use::new(
            None,
            vec![OptionRow::local(
                "local-stt",
                runtime::STT_MODEL,
                ready,
                runtime::lane_verdict(&runtime::VOICE_LANE).is_ok(),
            )],
            Some("local-stt"),
        );
    }
    let state_word = if state
        .stt
        .can_hear()
        .is_err_and(|no| no.next == super::stt::Next::Never)
    {
        "unavailable"
    } else {
        "ready"
    };
    let apple = OptionRow::new(
        "apple-speech",
        "Apple speech recognition",
        Source::new(Way::Local, None),
        state_word,
    );
    Use::new(None, vec![apple], Some("apple-speech"))
}

/// Linggen Cloud's read-aloud, named by its model (the voice is chosen for
/// Yinyue, not by the person: `cloud_voice::SPEECH_VOICE`), paid by the account's Linggen Cloud allowance.
fn cloud_voice_row(id: &str, ready: bool) -> OptionRow {
    let source = Source {
        provider: Some("Linggen Cloud".into()),
        ..Source::new(Way::Account, None)
    };
    let signed_in = crate::account::resolve_token().is_some();
    let state = match (ready, signed_in) {
        (true, _) => "ready",
        (false, false) => "signed_out",
        (false, true) => "unavailable",
    };
    OptionRow::new(id, crate::account::cloud_voice::SPEECH_MODEL, source, state)
}

async fn table(state: &ServerState, config: &Config, mac: &runtime::Machine) -> Table {
    let models = state.manager.models.read().await.clone();
    let chain = config.routing.default_models.clone();
    let first = chain.first().map(String::as_str);
    let mut chat: Vec<_> = models
        .list_models()
        .into_iter()
        .map(|row| chat_row(&models, row))
        .collect();
    chat.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    let effort = chat
        .iter()
        .map(|row| {
            let options: Vec<_> = models
                .effort_choices(&row.id)
                .into_iter()
                .map(|id| OptionRow::new(id, id, row.source.clone(), "ready"))
                .collect();
            (
                row.id.clone(),
                Use::new(
                    models
                        .effort_shown(
                            &row.id,
                            config.uses.model_effort.get(&row.id).map(String::as_str),
                        )
                        .as_deref(),
                    options,
                    None,
                ),
            )
        })
        .collect();
    // The entitlement is asked for here (a cached fetch), so the Cloud voice's readiness,
    // which reads it with no network, is not stale on a freshly started engine.
    crate::account::learn_entitlement().await;
    let speech = tts::Source::readiness(true); // the route is the owner's (`owner_refusal`)
    let [voice_lane, pictures_lane] = runtime::lane_views(mac);
    let speak = tts::Source::ALL
        .into_iter()
        .zip(speech)
        .map(|(source, ready)| match source {
            tts::Source::Cloud => cloud_voice_row(source.id(), ready),
            tts::Source::Qwen => OptionRow::lane(source.id(), runtime::TTS_MODEL, ready, voice_lane.clone()),
            tts::Source::System => OptionRow::new(
                source.id(),
                "macOS system voices",
                Source::new(Way::Local, None),
                if ready { "ready" } else { "unavailable" },
            ),
        })
        .collect();
    let signed_in = crate::provider::codex_auth::chatgpt_signed_in();
    let lane = runtime::lane_verdict(&runtime::PICTURES_LANE);
    let drawing = vec![
        // ChatGPT picks the image generator; the Responses model is only its host.
        OptionRow::new(
            "chatgpt",
            "ChatGPT drawing",
            Source::new(Way::Subscription, None),
            if signed_in { "ready" } else { "signed_out" },
        ),
        OptionRow::lane(
            "local",
            runtime::PICTURE_MODEL,
            lane.is_ok() && runtime::pictures_ready(),
            pictures_lane,
        ),
    ];
    let drawer = pictures::Source::select(config.uses.draw.as_deref(), signed_in, lane)
        .ok()
        .map(|source| source.id());
    Table {
        chat: Use::new(first, chat, first),
        chain,
        model_fallback: config.routing.model_fallback,
        effort,
        speak: Use::new(
            config.uses.speak.as_deref(),
            speak,
            tts::default_provider(config.uses.speak.as_deref(), speech).map(|s| s.id()),
        ),
        voice: Use::new(
            Some(&config.pet.voice),
            super::tts_mlx::SPEAKERS
                .iter()
                .map(|id| OptionRow::new(id, id, Source::new(Way::Local, None), "ready"))
                .collect(),
            None,
        ),
        draw: Use::new(config.uses.draw.as_deref(), drawing, drawer),
        hear: hear_use(state),
    }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "use", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Chat { choice: String },
    ChatFallbacks { choices: Vec<String> },
    ModelFallback { enabled: bool },
    Effort { model: String, choice: String },
    Speak { choice: Option<String> },
    Voice { choice: String },
    Draw { choice: Option<String> },
}

fn set_chat_fallbacks(
    view: &Table,
    config: &mut Config,
    choices: Vec<String>,
) -> Result<(), Failure> {
    let Some(default) = view.chat.choice.as_ref() else {
        return Err(BAD);
    };
    let existing = &view.chain[1..];
    let mut seen = std::collections::HashSet::from([default]);
    for id in &choices {
        if !seen.insert(id) || (!existing.contains(id) && !view.chat.accepts(id, &["ready"])) {
            return Err(BAD);
        }
    }
    config.routing.default_models = std::iter::once(default.clone()).chain(choices).collect();
    Ok(())
}

impl Edit {
    fn start_download(&self, voice: impl FnOnce(), pictures: impl FnOnce()) {
        match self {
            Self::Speak { choice: Some(id) } if id == tts::Source::Qwen.id() => voice(),
            Self::Draw { choice: Some(id) } if id == pictures::Source::ThisMac.id() => pictures(),
            _ => {}
        }
    }

    fn apply(self, view: &Table, config: &mut Config) -> Result<(), Failure> {
        match self {
            Self::Chat { choice } if view.chat.accepts(&choice, &["ready"]) => {
                config.make_default(&choice)
            }
            Self::ChatFallbacks { choices } => set_chat_fallbacks(view, config, choices)?,
            Self::ModelFallback { enabled } => config.set_model_fallback(enabled),
            Self::Effort { model, choice }
                if view.effort.get(&model).is_some_and(|row| {
                    !row.options.is_empty() && row.accepts(&choice, &["ready"])
                }) =>
            {
                config.uses.model_effort.insert(model, choice);
            }
            Self::Speak { choice }
                if choice
                    .as_ref()
                    .is_none_or(|id| view.speak.accepts(id, &["ready", "download"])) =>
            {
                config.uses.speak = choice
            }
            Self::Voice { choice } if view.voice.accepts(&choice, &["ready"]) => {
                config.pet.voice = choice
            }
            Self::Draw { choice }
                if choice
                    .as_ref()
                    .is_none_or(|id| view.draw.accepts(id, &["ready", "download"])) =>
            {
                config.uses.draw = choice
            }
            _ => return Err(BAD),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn local_choices_start_only_their_download() {
        let voice = Cell::new(0);
        let pictures = Cell::new(0);
        for body in [r#"{"use":"speak","choice":"qwen"}"#, r#"{"use":"speak","choice":"linggen-cloud"}"#, r#"{"use":"draw","choice":"local"}"#] {
            let edit: Edit = serde_json::from_str(body).unwrap();
            edit.start_download(|| voice.set(voice.get() + 1), || pictures.set(pictures.get() + 1));
        }
        assert_eq!(voice.get(), 1);
        assert_eq!(pictures.get(), 1);
    }

    fn view(refused: Option<&str>) -> runtime::LaneView {
        runtime::LaneView {
            needs_memory_gb: 16,
            needs_disk_gb: 6,
            memory_gb: 8,
            disk_free_gb: Some(100),
            refused: refused.map(Into::into),
            fetch: None,
        }
    }

    /// A local lane the gate refuses cannot be chosen (the engine, not the page,
    /// decides); one not yet here carries what the confirm panel shows.
    #[test]
    fn a_local_option_carries_its_lane_until_ready() {
        let refused = OptionRow::lane("qwen", runtime::TTS_MODEL, false, view(Some("needs 16 GB of memory, this Mac has 8 GB")));
        assert_eq!(refused.state, "unavailable");
        let answer = serde_json::to_value(&refused).unwrap();
        assert_eq!(answer["lane"]["refused"], "needs 16 GB of memory, this Mac has 8 GB");
        assert_eq!(answer["lane"]["needs_memory_gb"], 16);
        assert_eq!(answer["source"]["size_gb"], 2.5);
        let speak = Use::new(None, vec![refused], None);
        assert!(!speak.accepts("qwen", &["ready", "download"]), "a refused lane is not saved");

        let open = OptionRow::lane("qwen", runtime::TTS_MODEL, false, view(None));
        assert_eq!(open.state, "download");
        assert!(open.lane.is_some());
        let ready = OptionRow::lane("qwen", runtime::TTS_MODEL, true, view(None));
        assert_eq!((ready.state, ready.lane.is_none()), ("ready", true));
    }
}

pub(crate) async fn list(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Some(refused) = owner_refusal(&headers) {
        return refused;
    }
    let mac = this_mac().await;
    let _write = state.settings_write.lock().await;
    let config = state.manager.get_config_snapshot().await;
    Json(table(&state, &config, &mac).await).into_response()
}

/// This Mac as the lane gate measures it (`runtime::Machine::now`), read off
/// the async runtime and before the settings lock: a measure spawns processes.
async fn this_mac() -> runtime::Machine {
    tokio::task::spawn_blocking(runtime::Machine::now)
        .await
        .expect("measuring this Mac does not panic")
}

pub(crate) async fn put(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refused) = owner_refusal(&headers) {
        return refused;
    }
    async {
        let edit = parse::<Edit>(&body)?;
        let mac = this_mac().await;
        let _write = state.settings_write.lock().await;
        let mut config = state.manager.get_config_snapshot().await;
        edit.clone().apply(&table(&state, &config, &mac).await, &mut config)?;
        save_config(&state, &config).await?;
        edit.start_download(runtime::ensure_voice_in_background, runtime::ensure_pictures_in_background);
        let config = state.manager.get_config_snapshot().await;
        Ok::<_, Failure>(Json(table(&state, &config, &mac).await))
    }
    .await
    .into_response()
}
