//! `POST /api/memory/session_start` — what every host loads when a session
//! begins, rendered once, in the daemon, so every host injects the same text:
//!
//! - **core** — who the user is (`tier = core`). Every session.
//! - **candidates** — given a `cwd`, the scopes a row written here may take
//!   (see `memory::scope`), as one line the model reads once.
//! - **index** — given a `cwd`, the summaries of the rows filed anywhere in
//!   its project (root and below) or at a parent, nearest first, within
//!   [`INDEX_BUDGET_CHARS`].
//!   One line each; the agent reads a row in full by its id (`memory_search` op=get).
//!
//! Everything else surfaces by subject through per-turn recall. A host that
//! sends no `cwd` gets core alone; `budget_chars` (sent by 1.9.0-era hosts)
//! is ignored.

use super::state::SharedState;
use super::verb;
use crate::ops::reminders::RecallRequest;
use crate::ops::session::SessionStartRequest;
use crate::ops::tasks::{TaskBriefRequest, TaskCommitRequest, TasksRequest};
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/api/memory/session_start", post(session_start))
        .route("/api/memory/tasks", post(tasks))
        .route("/api/memory/recall", post(recall))
        .route("/api/memory/task_commit", post(task_commit))
        .route("/api/memory/task_brief", post(task_brief))
}

async fn session_start(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<SessionStartRequest>(state, "session_start", req).await
}

/// A turn's recall, rendered (`ops::reminders`).
async fn recall(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<RecallRequest>(state, "recall", req).await
}

/// `task_get` (`ops::tasks`).
async fn tasks(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<TasksRequest>(state, "tasks", req).await
}

/// A commit naming tasks (`ops::tasks::task_commit`).
async fn task_commit(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<TaskCommitRequest>(state, "task_commit", req).await
}

/// The manager brief saved from the task wall (`ops::tasks::task_brief`).
async fn task_brief(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<TaskBriefRequest>(state, "task_brief", req).await
}
