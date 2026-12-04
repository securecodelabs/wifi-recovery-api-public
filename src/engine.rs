use crate::{
    config::Config,
    model::{Job, State},
    process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{ffi::OsString, io::Read, path::Path, time::Duration};

// Match the engine's HC22000 admission ceiling. Fully recovered results include
// the uploaded hashes and escaped password/SSID displays for every record.
pub const MAX_RECORDS: u64 = 100_000;
pub const RESULT_LIMIT: u64 = 128 * 1024 * 1024;
const CHECKPOINT_LIMIT: u64 = 32 * 1024 * 1024;

pub async fn ready(config: &Config) -> Result<Value> {
    let value = probe(config, vec!["capabilities".into(), "--json".into()]).await?;
    ensure!(
        value["schema"] == 2 && value["checkpoint_schema"] == 2,
        "Engine v2 is required"
    );
    ensure!(
        value["mask_repetition"] == true,
        "Engine v2 with compact mask repetition support is required"
    );
    let backends: Vec<String> = serde_json::from_value(value["backends"].clone())?;
    config.defaults().validate(&backends)?;
    let mut args = vec![
        "preview".into(),
        "--json".into(),
        "--mode".into(),
        "mask".into(),
        "--mask".into(),
        "password".into(),
    ];
    args.extend(config.defaults().arguments(&config.data_dir));
    probe(config, args).await?;
    Ok(value)
}

pub async fn probe(config: &Config, args: Vec<OsString>) -> Result<Value> {
    let text = process::probe_cancellable(
        &config.engine,
        &args,
        Duration::from_secs(3600),
        &config.data_dir.join("probe.lock"),
        Some(&config.shutdown),
    )
    .await?;
    let value: Value = serde_json::from_str(&text)?;
    ensure!(value["schema"] == 2, "Unsupported engine document schema");
    Ok(value)
}

pub async fn preview(
    config: &Config,
    request: &crate::model::Request,
    dir: &Path,
) -> Result<Value> {
    let mut args = vec!["preview".into(), "--json".into()];
    args.extend(request.search.arguments(dir, &config.library_dir(), false));
    args.extend(request.execution.arguments(dir));
    args.extend([
        "--candidate-limit".into(),
        request.search.candidate_limit.to_string().into(),
        "--time-limit".into(),
        request.search.time_limit_seconds.to_string().into(),
    ]);
    if dir.join("input.hc22000").is_file() {
        args.extend([
            "--hashes".into(),
            dir.join("input.hc22000").into_os_string(),
        ]);
    }
    probe(config, args).await
}

pub fn resolved(
    preview: &Value,
    original: &crate::execution::Execution,
) -> Result<crate::execution::Execution> {
    let mut value = preview["execution"].clone();
    let object = value
        .as_object_mut()
        .context("Missing effective engine settings")?;
    object.remove("time_limit_seconds");
    object.remove("candidate_limit");
    let mut execution: crate::execution::Execution = serde_json::from_value(value)?;
    execution.kernel_file = original.kernel_file.clone();
    Ok(execution)
}

pub fn arguments(config: &Config, job: &Job, dir: &Path) -> Vec<OsString> {
    let settings = job.effective();
    let resume = job.attempts.len() > 1;
    let mut args = vec![
        "recover".into(),
        "--hashes".into(),
        dir.join("input.hc22000").into_os_string(),
    ];
    args.extend(job.search.arguments(dir, &config.library_dir(), resume));
    args.extend(settings.execution.arguments(dir));
    args.extend([
        "--time-limit".into(),
        settings.time_limit_seconds.to_string().into(),
        "--candidate-limit".into(),
        settings.candidate_limit.to_string().into(),
        "--progress-json".into(),
        "--results-file".into(),
        dir.join("result.json").into_os_string(),
        if resume {
            "--resume-from"
        } else {
            "--checkpoint-file"
        }
        .into(),
        dir.join("checkpoint").into_os_string(),
    ]);
    args
}

pub fn document(path: &Path) -> Result<Value> {
    let file = std::fs::File::open(path)?;
    ensure!(
        file.metadata()?.len() <= RESULT_LIMIT,
        "Engine document exceeded limit"
    );
    let mut bytes = Vec::new();
    file.take(RESULT_LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= RESULT_LIMIT,
        "Engine document exceeded limit"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn verify_artifacts(job: &Job, directory: &Path) -> Result<()> {
    for (name, expected) in &job.artifacts {
        let path = if name == "file" {
            directory.join("input.hc22000")
        } else {
            let (kind, file) = name.split_once(':').context("Invalid saved artifact")?;
            ensure!(
                crate::search::safe_name(file),
                "Invalid saved artifact filename"
            );
            let folder = match kind {
                "mask" => "masks",
                "kernel" => "kernel",
                _ => bail!("Invalid saved artifact kind"),
            };
            directory.join(folder).join(file)
        };
        let mut file = std::fs::File::open(&path).context("Saved artifact is missing")?;
        ensure!(
            file.metadata()?.len() == expected.bytes,
            "Saved artifact size changed: {name}"
        );
        let mut digest = Sha256::new();
        let mut buffer = [0; 65536];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        ensure!(
            hex::encode(digest.finalize()) == expected.sha256,
            "Saved artifact content changed: {name}"
        );
    }
    Ok(())
}

pub fn checkpoint_ready(dir: &Path) -> Result<()> {
    let path = dir.join("checkpoint");
    let size = std::fs::metadata(&path)?.len();
    ensure!(
        (1..=CHECKPOINT_LIMIT).contains(&size),
        "Checkpoint is missing or oversized"
    );
    let text = std::fs::read_to_string(path)?;
    let (payload, checksum) = text
        .rsplit_once("sha256\t")
        .context("Missing checkpoint checksum")?;
    ensure!(
        checksum == format!("{}\n", hex::encode(Sha256::digest(payload.as_bytes()))),
        "Checkpoint checksum failed"
    );
    let mut lines = payload.lines();
    ensure!(
        lines.next() == Some("WIFI-GPU-CHECKPOINT\t2"),
        "Unsupported checkpoint format"
    );
    let identity = lines
        .next()
        .and_then(|line| line.strip_prefix("job\t"))
        .context("Missing checkpoint identity")?;
    ensure!(
        identity.len() == 64 && hex::decode(identity).is_ok(),
        "Invalid checkpoint identity"
    );
    checkpoint_counters(&mut lines)?;
    if let Ok(result) = document(&dir.join("result.json")) {
        ensure!(
            result["job_id"] == identity,
            "Checkpoint belongs to different engine input"
        );
    }
    // The engine independently verifies saved matches and the immutable input fingerprint.
    Ok(())
}

fn checkpoint_counters(lines: &mut std::str::Lines<'_>) -> Result<()> {
    let mut counters = [0; 3];
    for (field, counter) in ["initial", "next", "tested"].into_iter().zip(&mut counters) {
        let prefix = format!("{field}\t");
        let value = lines
            .next()
            .and_then(|line| line.strip_prefix(&prefix))
            .context("Missing checkpoint counter")?;
        *counter = crate::wire::parse(value).map_err(anyhow::Error::msg)?;
    }
    ensure!(
        counters[1]
            .checked_sub(counters[0])
            .is_some_and(|span| counters[2] <= span),
        "Invalid checkpoint counters"
    );
    Ok(())
}

pub fn validate_result(value: &Value) -> Result<()> {
    ensure!(value["schema"] == 2, "Unsupported engine result schema");
    let total = value["total_records"]
        .as_u64()
        .context("Missing record count")?;
    let recovered = value["recovered"]
        .as_u64()
        .context("Missing recovered count")?;
    let matches = value["matches"]
        .as_array()
        .context("Missing verified matches")?;
    ensure!(
        total > 0
            && total <= MAX_RECORDS
            && recovered <= total
            && recovered == matches.len() as u64,
        "Invalid result counts"
    );
    for item in matches {
        let password = item["password_hex"]
            .as_str()
            .context("Missing password bytes")?;
        let bytes = hex::decode(password)?;
        ensure!(
            item["verified"] == true && (8..=63).contains(&bytes.len()),
            "Unverified or invalid result"
        );
    }
    Ok(())
}

pub fn outcome(code: Option<i32>, value: &Value) -> Result<State> {
    validate_result(value)?;
    let status = value["status"].as_str().context("Missing result status")?;
    match (code, status) {
        (Some(0), "recovered") if value["recovered"] == value["total_records"] => {
            Ok(State::Recovered)
        }
        (Some(2), "exhausted") => Ok(State::Exhausted),
        (Some(3), "interrupted") => Ok(State::Stopped),
        (Some(4), "runtime_limit" | "candidate_limit") => Ok(State::LimitReached),
        _ => bail!("Engine exit {code:?} disagrees with result status {status}"),
    }
}
