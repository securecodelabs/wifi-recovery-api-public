use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CONTRACT: u32 = 2;
use crate::execution::{AttemptSettings, Execution};
pub use crate::search::Search;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub search: Search,
    #[serde(default)]
    pub execution: Execution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversion: Option<crate::capture::Options>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub sha256: String,
    #[serde(with = "crate::wire::integer")]
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Running,
    Stopping,
    Stopped,
    Interrupted,
    LimitReached,
    Recovered,
    Exhausted,
    Failed,
}

impl State {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Stopping)
    }

    pub fn resumable(self) -> bool {
        matches!(self, Self::Stopped | Self::Interrupted | Self::LimitReached)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Progress {
    pub stage: String,
    #[serde(default, with = "crate::wire::optional")]
    pub sample_at_ms: Option<u64>,
    #[serde(default, with = "crate::wire::optional")]
    pub rate_sample_at_ms: Option<u64>,
    #[serde(default, with = "crate::wire::optional")]
    pub estimate_sample_at_ms: Option<u64>,
    pub fresh: bool,
    #[serde(default, with = "crate::wire::optional")]
    pub tested_candidates: Option<u64>,
    #[serde(default, with = "crate::wire::optional")]
    pub total_candidates: Option<u64>,
    pub fraction: Option<f64>,
    #[serde(default, with = "crate::wire::optional")]
    pub recovered_records: Option<u64>,
    #[serde(default, with = "crate::wire::optional")]
    pub total_records: Option<u64>,
    pub candidate_hex: Option<String>,
    pub candidate_text: Option<String>,
    pub candidates_per_second: Option<f64>,
    pub kh_per_second: Option<f64>,
    pub speed_basis: String,
    pub search_elapsed_seconds: Option<f64>,
    pub estimated_full_seconds: Option<f64>,
    pub search_eta_seconds: Option<f64>,
    #[serde(default, with = "crate::wire::optional")]
    pub estimated_finish_at_ms: Option<u64>,
    pub runtime_remaining_seconds: Option<f64>,
    #[serde(default, with = "crate::wire::optional")]
    pub candidate_limit_remaining: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Attempt {
    pub number: u32,
    #[serde(with = "crate::wire::integer")]
    pub started_at_ms: u64,
    #[serde(default, with = "crate::wire::optional")]
    pub finished_at_ms: Option<u64>,
    #[serde(default, with = "crate::wire::optional")]
    pub search_started_at_ms: Option<u64>,
    pub elapsed_seconds: f64,
    pub timing_complete: bool,
    pub outcome: State,
    #[serde(default, with = "crate::wire::optional")]
    pub engine_run_at_ms: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
    pub settings: AttemptSettings,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MaskRange {
    pub minimum: u8,
    pub maximum: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Job {
    pub id: Uuid,
    pub state: State,
    pub search: Search,
    pub mask_ranges: Vec<MaskRange>,
    pub execution: Execution,
    pub pending_settings: Option<AttemptSettings>,
    pub artifacts: std::collections::BTreeMap<String, Artifact>,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversion: Option<crate::capture::Summary>,
    pub input_sha256: String,
    #[serde(with = "crate::wire::integer")]
    pub input_bytes: u64,
    #[serde(with = "crate::wire::integer")]
    pub created_at_ms: u64,
    #[serde(with = "crate::wire::integer")]
    pub updated_at_ms: u64,
    #[serde(default, with = "crate::wire::optional")]
    pub first_started_at_ms: Option<u64>,
    pub total_active_seconds: f64,
    pub attempts: Vec<Attempt>,
    pub progress: Progress,
    pub error: Option<String>,
    pub resume_available: bool,
    pub resume_reason: Option<String>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

impl Job {
    pub fn defaults(&self) -> AttemptSettings {
        AttemptSettings {
            execution: self.execution.clone(),
            candidate_limit: self.search.candidate_limit,
            time_limit_seconds: self.search.time_limit_seconds,
        }
    }

    pub fn effective(&self) -> AttemptSettings {
        self.attempts
            .last()
            .map(|a| a.settings.clone())
            .unwrap_or_else(|| self.defaults())
    }
}

pub fn display_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| {
            std::ascii::escape_default(*byte)
                .map(char::from)
                .collect::<String>()
        })
        .collect()
}
