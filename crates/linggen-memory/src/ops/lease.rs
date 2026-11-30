//! `dream_lease` — retired: no lease is taken to dream a day any more.
//!
//! A plugin runbook or an engine mission from before the lease was dropped
//! still calls it (acquire / renew / release) before its pages. It is
//! answered ok and does nothing, so an old dream goes on. Two executors on
//! one day need no lock: `remember_day` pages close only the page they
//! were handed (`ops::days`), and twice-promoted rows are left to add-time
//! dedup and the audit's merge.

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::MemError;
use crate::handle::Memory;

/// Whatever an old caller sends (`day`, `holder`, `action`); read by no one.
#[derive(Deserialize)]
pub struct RetiredLeaseRequest {}

/// Accepted, no effect.
pub(in crate::ops) async fn dream_lease(
    _state: &Memory,
    _req: RetiredLeaseRequest,
) -> Result<Value, MemError> {
    Ok(json!({ "retired": true, "note": "No lease is needed; go on with remember_day." }))
}
