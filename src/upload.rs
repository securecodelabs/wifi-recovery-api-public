use crate::{
    app::App,
    engine,
    error::{ApiError, ApiResult},
    library,
    model::{Artifact, Job, Progress, Request, State, now_ms},
    search::MaskSource,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Multipart, State as HttpState},
    http::{HeaderMap, StatusCode},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

struct Upload {
    staging: TempDir,
    request: Request,
    filename: String,
    artifacts: BTreeMap<String, Artifact>,
    original: Option<Artifact>,
    conversion: Option<crate::capture::Summary>,
    mask_ranges: Vec<crate::model::MaskRange>,
}

pub async fn submit(
    HttpState(app): HttpState<Arc<App>>,
    headers: HeaderMap,
    body: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<(StatusCode, HeaderMap, Json<Job>)> {
    let _slot = app.uploads.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Upload capacity reached".into(),
        )
    })?;
    let key = headers
        .get("Idempotency-Key")
        .map(|v| Uuid::parse_str(v.to_str().map_err(ApiError::invalid)?).map_err(ApiError::invalid))
        .transpose()?;
    let upload = timed_receive(&app, body, true).await?;
    // Admission owns staging and permits until helpers are reaped even if HTTP
    // disconnects. Accepted work remains retrievable with its request ID.
    tokio::spawn(admit(app.clone(), upload, key))
        .await
        .map_err(anyhow::Error::from)?
}

async fn admit(
    app: Arc<App>,
    mut upload: Upload,
    key: Option<Uuid>,
) -> ApiResult<(StatusCode, HeaderMap, Json<Job>)> {
    if let Some(job) = replay(&app, &mut upload, key)? {
        return response(&app, StatusCode::OK, job);
    }
    let _library = library::gate(&app)?;
    if let Some(job) = replay(&app, &mut upload, key)? {
        return response(&app, StatusCode::OK, job);
    }
    capacity(&app)?;
    prepare(&app, &mut upload).await?;
    validate(&app, &mut upload).await?;
    let fingerprint = fingerprint(&upload)?;
    let job = make_job(&upload)?;
    library::retain_new(&app, job.id, &job.search.wordlist_ids).await?;
    let result = publish(&app, &upload, &job, key, &fingerprint).await;
    if result.is_err() {
        library::release(&app, job.id, &job.search.wordlist_ids).await?;
    }
    result?;
    app.changed.notify_one();
    response(&app, StatusCode::CREATED, job)
}

fn replay(app: &App, upload: &mut Upload, key: Option<Uuid>) -> ApiResult<Option<Job>> {
    // Accepted retries use their saved defaults, even while a library task is busy.
    if let Some(saved) = key
        .map(|k| app.store.requested(k))
        .transpose()
        .map_err(ApiError::conflict)?
        .flatten()
    {
        replay_defaults(&mut upload.request, &saved);
        let job = app
            .store
            .replay(key.context("Missing request key")?, &fingerprint(upload)?)
            .map_err(ApiError::conflict)?
            .context("Accepted request disappeared")?;
        return Ok(Some(job));
    }
    Ok(None)
}

pub async fn preview(
    HttpState(app): HttpState<Arc<App>>,
    body: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Json<serde_json::Value>> {
    let _slot = app.uploads.try_acquire().map_err(ApiError::conflict)?;
    let upload = timed_receive(&app, body, false).await?;
    tokio::spawn(preview_owned(app.clone(), upload))
        .await
        .map_err(anyhow::Error::from)?
}

async fn preview_owned(app: Arc<App>, mut upload: Upload) -> ApiResult<Json<serde_json::Value>> {
    let _library = library::gate(&app)?;
    prepare(&app, &mut upload).await?;
    let mut value = validate(&app, &mut upload).await?;
    value["request"] = serde_json::to_value(&upload.request).map_err(anyhow::Error::from)?;
    if let Some(summary) = &upload.conversion {
        value["conversion"] = serde_json::to_value(summary).map_err(anyhow::Error::from)?;
    }
    Ok(Json(value))
}

async fn prepare(app: &App, upload: &mut Upload) -> ApiResult<()> {
    if app.shutdown.is_cancelled() {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Shutting down".into(),
        ));
    }
    if let Some((artifact, summary)) = crate::capture::prepare(
        app,
        upload.staging.path(),
        upload.original.as_ref(),
        upload.request.conversion.as_ref(),
    )
    .await?
    {
        upload.artifacts.insert("file".into(), artifact);
        upload.conversion = Some(summary);
    }
    Ok(())
}

async fn timed_receive(
    app: &App,
    body: Result<Multipart, axum::extract::multipart::MultipartRejection>,
    hashes: bool,
) -> ApiResult<Upload> {
    crate::capture::check_space(&app.config).map_err(|_| {
        ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "Insufficient free space for admission".into(),
        )
    })?;
    tokio::time::timeout(
        Duration::from_secs(60),
        receive(app, body.map_err(ApiError::invalid)?, hashes),
    )
    .await
    .map_err(|_| ApiError(StatusCode::REQUEST_TIMEOUT, "Upload timed out".into()))?
    .map_err(ApiError::invalid)
}

fn replay_defaults(request: &mut Request, job: &Job) {
    if request.search.wordlist_format.is_none() {
        request
            .search
            .wordlist_format
            .clone_from(&job.search.wordlist_format);
    }
    normalize(&mut request.search);
    request.execution = job.execution.overlay(&request.execution);
}

fn normalize(search: &mut crate::model::Search) {
    if search.increment {
        search
            .increment_min
            .get_or_insert(if search.mode == crate::search::Mode::Mask {
                8
            } else {
                1
            });
        search.increment_max.get_or_insert(63);
    }
}

async fn validate(app: &App, upload: &mut Upload) -> ApiResult<serde_json::Value> {
    normalize(&mut upload.request.search);
    library::validate(&app.config, &mut upload.request.search)
        .await
        .map_err(ApiError::invalid)?;
    upload.request.execution = app.config.resolve(&upload.request.execution);
    let backends: Vec<String> = serde_json::from_value(app.capabilities["backends"].clone())
        .map_err(anyhow::Error::from)?;
    upload
        .request
        .execution
        .validate(&backends)
        .map_err(ApiError::invalid)?;
    let value = engine::preview(&app.config, &upload.request, upload.staging.path())
        .await
        .map_err(|error| preview_error(upload, error))?;
    if let Some(summary) = &upload.conversion {
        crate::capture::validate_preview(
            summary,
            &value,
            &upload.staging.path().join("input.hc22000"),
        )?;
    }
    upload.request.execution = engine::resolved(&value, &upload.request.execution)?;
    upload.mask_ranges =
        serde_json::from_value(value["mask_ranges"].clone()).map_err(anyhow::Error::from)?;
    Ok(value)
}

fn preview_error(upload: &Upload, error: anyhow::Error) -> ApiError {
    let message = error.to_string();
    let source = upload.staging.path().join("input.hc22000");
    // The pinned engine prefixes record errors with the input path; file-wide
    // input-limit errors identify HC22000 directly. Generated input is our
    // responsibility, while mask/search errors remain request validation errors.
    if upload.conversion.is_some()
        && (message
            .replace('\\', "/")
            .contains(&source.to_string_lossy().replace('\\', "/"))
            || message.contains("HC22000"))
    {
        return error.into();
    }
    let directory = upload.staging.path().to_string_lossy();
    ApiError::invalid(
        message
            .replace(directory.as_ref(), "<input>")
            .replace(&directory.replace('\\', "/"), "<input>"),
    )
}

fn fingerprint(upload: &Upload) -> Result<String> {
    let mut original_artifacts = upload.artifacts.clone();
    if let Some(original) = &upload.original {
        original_artifacts.insert("file".into(), original.clone());
    }
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        &upload.request,
        &original_artifacts,
    ))?)))
}

async fn publish(
    app: &App,
    upload: &Upload,
    job: &Job,
    key: Option<Uuid>,
    fingerprint: &str,
) -> ApiResult<()> {
    let _mutation = app.mutation.lock().await;
    if app.shutdown.is_cancelled() {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Shutting down".into(),
        ));
    }
    capacity(app)?;
    let directory = app.directory(job.id);
    publish_directory(upload.staging.path(), &directory, &app.library_gate, || {
        sync_directory(directory.parent().context("Missing jobs parent")?)?;
        app.store
            .insert(job, key.map(|key| (key, fingerprint)), app.config.max_jobs)
    })?;
    Ok(())
}

fn publish_directory(
    staging: &Path,
    directory: &Path,
    gate: &tokio::sync::Semaphore,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    std::fs::rename(staging, directory)?;
    if let Err(error) = commit() {
        if std::fs::remove_dir_all(directory).is_err() {
            gate.close();
        }
        return Err(error);
    }
    Ok(())
}

fn capacity(app: &App) -> ApiResult<()> {
    let (_, count) = app.store.list(0, 0)?;
    if count >= u64::from(app.config.max_jobs) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Job storage is full".into(),
        ));
    }
    Ok(())
}

fn response(
    app: &App,
    status: StatusCode,
    job: Job,
) -> ApiResult<(StatusCode, HeaderMap, Json<Job>)> {
    let mut headers = HeaderMap::new();
    headers.insert(
        "Location",
        format!("/v2/jobs/{}", job.id)
            .parse()
            .map_err(anyhow::Error::from)?,
    );
    Ok((status, headers, Json(app.present(job))))
}

async fn receive(app: &App, mut body: Multipart, hashes: bool) -> Result<Upload> {
    let staging = tempfile::tempdir_in(app.config.data_dir.join("staging"))?;
    std::fs::create_dir(staging.path().join("masks"))?;
    std::fs::create_dir(staging.path().join("kernel"))?;
    let mut request = None;
    let mut artifacts = BTreeMap::new();
    let mut filename = "input.hc22000".to_owned();
    while let Some(mut field) = body.next_field().await? {
        let name = field
            .name()
            .context("Multipart field requires a name")?
            .to_owned();
        if name == "metadata" {
            ensure!(request.is_none(), "Duplicate metadata field");
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await? {
                ensure!(
                    bytes.len() + chunk.len() <= 256 * 1024,
                    "Metadata exceeds limit"
                );
                bytes.extend_from_slice(&chunk);
            }
            request = Some(serde_json::from_slice::<Request>(&bytes)?);
        } else {
            ensure!(
                !artifacts.contains_key(&name) && artifacts.len() < 34,
                "Duplicate or too many artifacts"
            );
            let (path, limit) = artifact_target(app, staging.path(), &name)?;
            if name == "file" {
                filename = field
                    .file_name()
                    .unwrap_or("input.hc22000")
                    .chars()
                    .take(256)
                    .collect();
            }
            artifacts.insert(name, write_file(field, &path, limit).await?);
        }
    }
    let mut request = request.context("Missing metadata field")?;
    crate::capture::Options::normalize(&mut request.conversion)?;
    request.search.validate()?;
    check_artifacts(&request, &artifacts, hashes)?;
    for child in ["masks", "kernel"] {
        sync_directory(&staging.path().join(child))?;
    }
    sync_directory(staging.path())?;
    Ok(Upload {
        staging,
        request,
        filename,
        original: artifacts.get("file").cloned(),
        artifacts,
        conversion: None,
        mask_ranges: Vec::new(),
    })
}

fn artifact_target(app: &App, directory: &Path, name: &str) -> Result<(std::path::PathBuf, u64)> {
    if name == "file" {
        return Ok((
            directory.join("input.hc22000"),
            app.config.max_hash_bytes.max(app.config.max_capture_bytes),
        ));
    }
    let (purpose, file) = name.split_once(':').context("Unknown multipart field")?;
    ensure!(crate::search::safe_name(file), "Invalid artifact name");
    match purpose {
        "mask" => Ok((
            directory.join("masks").join(file),
            app.config.max_mask_bytes,
        )),
        "kernel" => Ok((
            directory.join("kernel").join(file),
            app.config.max_kernel_bytes,
        )),
        _ => anyhow::bail!("Unknown artifact purpose"),
    }
}

fn check_artifacts(
    request: &Request,
    artifacts: &BTreeMap<String, Artifact>,
    hashes: bool,
) -> Result<()> {
    let mut required = BTreeSet::new();
    if hashes || artifacts.contains_key("file") {
        required.insert("file".to_owned());
    }
    for source in &request.search.masks {
        if let MaskSource::File { name } = source {
            required.insert(format!("mask:{name}"));
        }
    }
    if let Some(name) = &request.execution.kernel_file {
        required.insert(format!("kernel:{name}"));
    }
    ensure!(
        required == artifacts.keys().cloned().collect(),
        "Missing or unreferenced artifact"
    );
    Ok(())
}

async fn write_file(
    mut field: axum::extract::multipart::Field<'_>,
    path: &Path,
    limit: u64,
) -> Result<Artifact> {
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .await?;
    let mut digest = Sha256::new();
    let mut length = 0_u64;
    while let Some(chunk) = field.chunk().await? {
        length += chunk.len() as u64;
        ensure!(length <= limit, "Artifact exceeded size limit");
        digest.update(&chunk);
        file.write_all(&chunk).await?;
    }
    ensure!(length > 0, "Artifact is empty");
    file.sync_all().await?;
    Ok(Artifact {
        sha256: hex::encode(digest.finalize()),
        bytes: length,
    })
}

fn make_job(upload: &Upload) -> Result<Job> {
    let input = upload.original.as_ref().context("Missing input")?;
    let now = now_ms();
    Ok(Job {
        id: Uuid::new_v4(),
        state: State::Queued,
        search: upload.request.search.clone(),
        mask_ranges: upload.mask_ranges.clone(),
        execution: upload.request.execution.clone(),
        pending_settings: None,
        artifacts: upload.artifacts.clone(),
        filename: upload.filename.clone(),
        conversion: upload.conversion.clone(),
        input_sha256: input.sha256.clone(),
        input_bytes: input.bytes,
        created_at_ms: now,
        updated_at_ms: now,
        first_started_at_ms: None,
        total_active_seconds: 0.0,
        attempts: Vec::new(),
        progress: Progress::default(),
        error: None,
        resume_available: false,
        resume_reason: None,
    })
}

pub fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_failures_clean_renamed_files_and_success_retains_them() {
        let root = tempfile::tempdir().unwrap();
        let gate = tokio::sync::Semaphore::new(1);
        for outcome in ["sync", "database", "success"] {
            let staging = tempfile::tempdir_in(root.path()).unwrap();
            std::fs::write(staging.path().join("input.hc22000"), "synthetic").unwrap();
            let directory = root.path().join(outcome);
            let result = publish_directory(staging.path(), &directory, &gate, || {
                assert!(directory.join("input.hc22000").is_file());
                match outcome {
                    "sync" => std::fs::File::open(root.path().join("absent"))?
                        .sync_all()
                        .map_err(Into::into),
                    "database" => anyhow::bail!("Injected database commit failure"),
                    _ => sync_directory(root.path()),
                }
            });
            assert_eq!(result.is_ok(), outcome == "success");
            assert_eq!(directory.exists(), outcome == "success");
            assert!(!gate.is_closed());
        }
    }
}
