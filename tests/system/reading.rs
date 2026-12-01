//! Reading a picture file (doc/agent-spec.md Read): a model that sees gets
//! the picture once, scaled like a person's pasted one, in the turn that
//! read it; a blind model gets the plain facts. Either way the picture is
//! numbered, kept with the session, and shown by number in the answer —
//! still there after the file is gone.

use crate::support::model::Agent;
use crate::support::{text, tool, World};
use base64::Engine as _;
use serde_json::json;

/// A recovered queued picture must reach the continuing agent as a picture,
/// not merely as an opaque base64 string in its instructions.
#[tokio::test]
async fn recovered_queued_picture_is_readable_by_the_agent() {
    let mut w = World::start(crate::support::Setup::default().script(
        Agent::Ling,
        vec![tool("Read", json!({"path": "queued.png"})), text("Continuing.")],
    ))
    .await;
    let root = w.work();
    let sid = w.api.create_session(json!({"title": "Recovery", "project_root": root})).await;
    w.api.patch(
        "/api/sessions",
        json!({"session_id": sid, "agent_id": "ling", "model_id": "fake-eye"}),
    ).await;
    let picture = png(20, 10);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&picture);
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&picture);
    let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let kept = w.home.linggen_home().join("sessions").join(&sid).join("images").join(format!("{name}.png"));
    std::os::unix::fs::symlink(&kept, std::path::Path::new(&root).join("queued.png")).unwrap();
    crate::restart::leave_plan(&w, json!([{
        "session_id": sid, "agent_id": "ling", "caller": false, "tasks": [],
        "queued": [{"text": "What is in this picture?", "images": [encoded], "agent_id": "ling"}]
    }]));
    let mark = w.mark();
    w.engine.restart(&w.home).await;
    if let crate::support::engine::RunEnd::Asked(ask) = w.wait_run(&sid, Agent::Ling, mark).await {
        w.api.answer(&ask, "grant:all").await;
        w.finish_run(&sid, Agent::Ling, mark).await;
    }
    let calls = w.model.calls_of(Agent::Ling);
    let call = calls.first().expect("continuing agent called");
    assert!(call.text().contains("What is in this picture?"));
    assert!(call.text().contains(&kept.to_string_lossy().to_string()), "the message names the kept image");
    assert!(!call.text().contains(&encoded), "the message must not contain opaque image bytes");
    assert!(calls.iter().any(|call| call.text().contains("PNG, 20×10")), "Read must return image facts to a blind model");
    let bytes = std::fs::read(&kept).expect("kept image");
    let recovered = image::load_from_memory(&bytes).expect("readable picture");
    assert_eq!((recovered.width(), recovered.height()), (20, 10));
}

/// A noisy picture, so it is large on disk the way a screenshot is.
fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let v = ((x * 7919 + y * 104_729) % 251) as u8;
        image::Rgb([v, v.wrapping_mul(3), v.wrapping_mul(7)])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

/// Anthropic needs both results in the first user message after the calls.
#[tokio::test]
async fn anthropic_pairs_parallel_picture_and_bash_results() {
    use crate::support::{model::Reply, Setup};
    use llmposter::ToolCall;

    let w = World::start(Setup {
        config_append: Some(r#"
[[models]]
id = "fake-anthropic"
provider = "anthropic"
url = "{{MODEL_URL}}"
model = "claude-sonnet-5-5"
api_key = "test-not-a-key"
context_window = 200000
supports_tools = true
tags = ["vision"]
"#),
        ..Setup::default()
    }.script(Agent::Ling, vec![
        Reply::ParallelTools(vec![
            ToolCall { name: "Read".into(), arguments: json!({"path": "shot.png"}) },
            ToolCall { name: "Bash".into(), arguments: json!({"cmd": "printf bash-paired"}) },
        ]),
        text("Both tools finished."),
    ])).await;
    let root = w.work();
    std::fs::write(std::path::Path::new(&root).join("shot.png"), png(20, 10)).unwrap();
    let sid = w.api.create_session(json!({"title": "shot", "project_root": root})).await;
    w.api.patch("/api/sessions", json!({
        "session_id": sid, "agent_id": "ling", "model_id": "fake-anthropic"
    })).await;
    w.turn(&sid, &root, "Read shot.png and run the command.", Agent::Ling).await;

    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].path, "/v1/messages");
    let messages = calls[1].body["messages"].as_array().unwrap();
    let pair = messages.windows(2).find(|pair| pair[0]["content"].as_array()
        .is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "tool_use"))).unwrap();
    let uses: Vec<_> = pair[0]["content"].as_array().unwrap().iter()
        .filter(|b| b["type"] == "tool_use").collect();
    assert_eq!(uses.len(), 2);
    assert_eq!(pair[1]["role"], "user");
    let results = pair[1]["content"].as_array().unwrap();
    for (i, call) in uses.iter().enumerate() {
        assert_eq!(results.get(i).map(|b| &b["tool_use_id"]), Some(&call["id"]));
        assert_eq!(results[i]["type"], "tool_result");
    }
    assert!(results[0].to_string().contains("20×10"));
    assert!(results[1].to_string().contains("bash-paired"));
    assert!(messages.iter().any(|m| m.to_string().contains("\"type\":\"image\"")));
    assert!(w.api.history(&sid, &root).await["messages"].to_string().contains("Both tools finished."));
    w.assert_all_scripted();
}

/// A session reading `shot.png` (2000×1200) on `model`, answering with
/// its number, then a second turn.
async fn read_and_answer(model: &str) -> (World, String) {
    let w = World::start(crate::support::Setup::default().script(
        Agent::Ling,
        vec![
            tool("Read", json!({"path": "shot.png"})),
            text("Here it is [turn1image1]."),
            text("You're welcome."),
        ],
    ))
    .await;
    let root = w.work();
    std::fs::write(
        std::path::Path::new(&root).join("shot.png"),
        png(2000, 1200),
    )
    .expect("write shot.png");
    let sid = w
        .api
        .create_session(json!({"title": "shot", "project_root": root}))
        .await;
    w.api
        .patch(
            "/api/sessions",
            json!({"session_id": sid, "agent_id": "ling", "model_id": model}),
        )
        .await;
    w.turn(&sid, &root, "What does shot.png show?", Agent::Ling)
        .await;
    w.turn(&sid, &root, "Thanks", Agent::Ling).await;
    (w, sid)
}

/// The number resolves to the session's kept copy, which outlives the file.
async fn assert_shown_after_the_file_is_gone(w: &World, sid: &str) {
    std::fs::remove_file(std::path::Path::new(&w.work()).join("shot.png")).expect("rm");
    let history = w.api.history(sid, &w.work()).await;
    let shown = &history["refs"]["turn1image1"];
    assert_eq!(shown["caption"], "shot.png", "{history}");
    let src = shown["src"].as_str().expect("src");
    let bytes = reqwest::get(format!("{}{src}", w.engine.base_url()))
        .await
        .expect("get picture")
        .bytes()
        .await
        .expect("bytes");
    let kept = image::load_from_memory(&bytes).expect("a picture");
    assert_eq!(kept.width().max(kept.height()), 1568, "kept as sent");
    let dir = w
        .home
        .linggen_home()
        .join("sessions")
        .join(sid)
        .join("images");
    assert_eq!(std::fs::read_dir(dir).expect("images/").count(), 1);
}

#[tokio::test]
async fn a_seeing_model_gets_the_picture_once_and_the_answer_shows_it() {
    let (w, sid) = read_and_answer("fake-eye").await;
    let calls = w.model.calls_of(Agent::Ling);
    assert!(
        calls.iter().all(|c| c.model() == "fake-eye-1"),
        "not the seeing model"
    );

    // The turn that read it: the facts, the number, and the picture once,
    // scaled like a pasted one.
    let read = calls[1].text();
    assert!(read.contains("a picture (PNG, 2000×1200"), "{read}");
    assert!(read.contains("[turn1image1] shot.png"), "{read}");
    assert!(read.contains("attached below"), "{read}");
    let sent = calls[1].images();
    assert_eq!(sent.len(), 1, "one picture in its turn");
    let b64 = sent[0]
        .strip_prefix("data:image/jpeg;base64,")
        .expect("named as JPEG");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .expect("b64");
    let pic = image::load_from_memory(&bytes).expect("a picture");
    assert_eq!(pic.width(), 1568, "scaled to the chat input's long edge");

    // The next turn: no picture rides back.
    let next = calls.last().expect("next turn");
    assert!(next.images().is_empty(), "a picture was resent");
    assert!(!next.text().contains("data:image"));

    assert_shown_after_the_file_is_gone(&w, &sid).await;
    w.assert_all_scripted();
}

#[tokio::test]
async fn a_blind_model_reads_the_facts_and_the_answer_still_shows_it() {
    let (w, sid) = read_and_answer("fake-ling").await;
    let calls = w.model.calls_of(Agent::Ling);
    let read = calls[1].text();
    assert!(read.contains("a picture (PNG, 2000×1200"), "{read}");
    assert!(read.contains("cannot see pictures"), "{read}");
    assert!(read.contains("[turn1image1] shot.png"), "{read}");
    assert!(
        calls.iter().all(|c| c.images().is_empty()),
        "bytes reached a blind model"
    );
    assert!(
        !read.contains("PNG\\r\\n") && !read.contains("iVBOR"),
        "garbage text"
    );

    assert_shown_after_the_file_is_gone(&w, &sid).await;
    w.assert_all_scripted();
}
