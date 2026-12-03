use crate::{
    model::{Progress, display_bytes, now_ms},
    wire::count,
};
use serde_json::Value;

#[derive(Default)]
pub struct Observation {
    pub progress: Progress,
    pub engine_run: Option<u64>,
    pub search_started: Option<u64>,
    pub previous_run: Option<u64>,
    pub start_offset: u64,
    pub candidate_limit: u64,
    pub error: Option<String>,
    pub stderr_tail: String,
}

impl Observation {
    pub fn activity(&mut self, line: &str) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if value["schema"] != 2 {
            return;
        }
        if value["event"] == "error" {
            self.error = value["message"]
                .as_str()
                .map(|s| s.chars().take(8192).collect());
            return;
        }
        if value["event"] != "progress" && value["event"] != "complete" {
            return;
        }
        if let Some(stage) = value["stage"].as_str() {
            self.progress.stage = stage.chars().take(100).collect();
            if stage == "recovering" {
                self.search_started.get_or_insert(now_ms());
            }
        }
        candidate(&mut self.progress, value["latest_candidate_hex"].as_str());
        self.progress.sample_at_ms = Some(now_ms());
        self.snapshot(&value["snapshot"]);
    }

    pub fn stderr(&mut self, line: &str) {
        self.stderr_tail.push_str(line);
        self.stderr_tail.push('\n');
        if self.stderr_tail.len() > 8192 {
            let mut start = self.stderr_tail.len() - 8192;
            while !self.stderr_tail.is_char_boundary(start) {
                start += 1;
            }
            self.stderr_tail.drain(..start);
        }
    }

    pub fn snapshot(&mut self, value: &Value) {
        let telemetry = &value["telemetry"];
        let marker = count(&telemetry["run_started_at_ms"]);
        if marker.is_none() || marker == self.previous_run {
            return;
        }
        self.engine_run = marker;
        let p = &mut self.progress;
        p.sample_at_ms = Some(now_ms());
        p.estimate_sample_at_ms = p.sample_at_ms;
        p.tested_candidates = count(&value["tested_candidates"]);
        p.total_candidates = count(&value["total_candidates"]);
        p.recovered_records = value["recovered"].as_u64();
        p.total_records = value["total_records"].as_u64();
        p.candidates_per_second = number(&telemetry["candidates_per_second"]);
        p.kh_per_second = number(&telemetry["derivations_per_second"]).map(|v| v / 1000.0);
        p.rate_sample_at_ms = p.sample_at_ms;
        p.speed_basis = "engine_run_average_pbkdf2_derivations".into();
        p.search_elapsed_seconds = number(&telemetry["elapsed_seconds"]);
        p.search_eta_seconds = number(&telemetry["search_eta_seconds"]);
        p.runtime_remaining_seconds = number(&telemetry["runtime_remaining_seconds"]);
        p.fraction = p
            .tested_candidates
            .zip(p.total_candidates)
            .filter(|(_, total)| *total > 0)
            .map(|(tested, total)| (tested as f64 / total as f64).min(1.0));
        p.estimated_full_seconds = p
            .total_candidates
            .zip(p.candidates_per_second)
            .filter(|(_, rate)| *rate > 0.0)
            .map(|(total, rate)| total as f64 / rate);
        p.estimated_finish_at_ms = p
            .search_eta_seconds
            .map(|eta| now_ms().saturating_add((eta * 1000.0) as u64));
        p.candidate_limit_remaining = (self.candidate_limit > 0).then(|| {
            self.candidate_limit.saturating_sub(
                count(&value["next_candidate"])
                    .unwrap_or(self.start_offset)
                    .saturating_sub(self.start_offset),
            )
        });
        candidate(p, value["latest_candidate_hex"].as_str());
    }
}

pub fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn candidate(progress: &mut Progress, value: Option<&str>) {
    let Some(value) = value.filter(|text| (16..=126).contains(&text.len())) else {
        return;
    };
    let Ok(bytes) = hex::decode(value) else {
        return;
    };
    progress.candidate_text = Some(display_bytes(&bytes));
    progress.candidate_hex = Some(value.to_ascii_lowercase());
}

pub fn stop_live(progress: &mut Progress) {
    progress.fresh = false;
    progress.candidates_per_second = None;
    progress.kh_per_second = None;
    progress.search_eta_seconds = None;
    progress.estimated_finish_at_ms = None;
    progress.runtime_remaining_seconds = None;
}

pub fn age_estimates(progress: &mut Progress, now: u64) {
    if progress
        .rate_sample_at_ms
        .is_none_or(|at| now.saturating_sub(at) > 5000)
    {
        progress.kh_per_second = None;
    }
    let age = progress
        .estimate_sample_at_ms
        .map(|at| now.saturating_sub(at));
    if age.is_none_or(|age| age > 5000) {
        progress.candidates_per_second = None;
        progress.search_eta_seconds = None;
        progress.estimated_finish_at_ms = None;
        progress.runtime_remaining_seconds = None;
        return;
    }
    let elapsed = age.unwrap_or(0) as f64 / 1000.0;
    progress.search_eta_seconds = progress
        .search_eta_seconds
        .map(|seconds| (seconds - elapsed).max(0.0));
    progress.runtime_remaining_seconds = progress
        .runtime_remaining_seconds
        .map(|seconds| (seconds - elapsed).max(0.0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn ignores_old_attempt_and_preserves_large_counters() {
        let mut sample = Observation {
            previous_run: Some(12),
            ..Observation::default()
        };
        sample.snapshot(&json!({"telemetry":{"run_started_at_ms":"12"},"tested_candidates":"99"}));
        assert_eq!(sample.progress.tested_candidates, None);
        sample.activity(r#"{"schema":2,"event":"progress","stage":"recovering","latest_candidate_hex":"70617373776f7264","snapshot":{"telemetry":{"run_started_at_ms":"13","derivations_per_second":12345},"tested_candidates":"9007199254740993"}}"#);
        assert_eq!(sample.progress.tested_candidates, Some(9007199254740993));
        assert_eq!(sample.progress.candidate_text.as_deref(), Some("password"));
        assert_eq!(sample.progress.kh_per_second, Some(12.345));
    }
    #[test]
    fn errors_are_bounded_and_structured() {
        let mut sample = Observation::default();
        sample.activity(r#"{"schema":2,"event":"error","message":"Device unavailable"}"#);
        sample.stderr(&"é".repeat(9000));
        assert_eq!(sample.error.as_deref(), Some("Device unavailable"));
        assert!(sample.stderr_tail.len() <= 8192);
    }
}
