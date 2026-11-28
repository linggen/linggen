//! The dream's completion and stall checks use the memory store, not
//! the model's account of what it did.

use serde_json::json;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct PendingDay {
    date: String,
    rows: u64,
    unjudged: u64,
}

impl PendingDay {
    pub(crate) fn line(&self) -> String {
        let judged = self.rows.saturating_sub(self.unjudged);
        format!("Day {}: judged {judged} of {}; will continue.", self.date, self.rows)
    }
}

pub(crate) async fn pending(day: Option<&str>) -> anyhow::Result<Option<PendingDay>> {
    let mut args = json!({"verb": "days", "undreamed_only": true});
    if let Some(day) = day {
        args["from"] = json!(day);
        args["to"] = json!(day);
    }
    let answer = super::tools::memory_http::call_memory(ling_mem::Who::Owner, "dream progress", args).await?;
    Ok(serde_json::from_value::<Vec<PendingDay>>(answer["days"].clone())?.into_iter().next())
}

/// Check at each remember-turn seam. Two turns on the same pending page
/// without a checkpoint end the run. The scheduler reports the remainder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DreamProgress {
    day: Option<String>,
    previous: Option<PendingDay>,
    without_progress: u8,
}

impl DreamProgress {
    pub(crate) async fn start(day: Option<String>) -> Self {
        let previous = pending(day.as_deref()).await.ok().flatten();
        Self { day, previous, without_progress: 0 }
    }

    pub(super) fn next_page(&self) -> Option<String> {
        let day = self.day.as_ref()?;
        self.previous.as_ref()?;
        Some(format!("Judge one more page of {day} per the remember procedure, then stop and wait."))
    }

    pub(super) async fn stalled(&mut self) -> bool {
        // Once clear, the remaining kickoff turns are audits, not judging.
        if self.previous.is_none() {
            return false;
        }
        let Ok(current) = pending(self.day.as_deref()).await else {
            return true;
        };
        self.without_progress = if current == self.previous { self.without_progress + 1 } else { 0 };
        self.previous = current;
        self.without_progress >= 2
    }
}
