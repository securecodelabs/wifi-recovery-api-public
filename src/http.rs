use crate::{
    app::App,
    engine,
    error::{ApiError, ApiResult},
    library,
    model::{CONTRACT, Job, State},
    upload,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State as HttpState},
    http::{StatusCode, request::Parts},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

pub fn router(app: Arc<App>) -> Router {
    let limit = (app.config.max_hash_bytes.max(app.config.max_capture_bytes)
        + 32 * app.config.max_mask_bytes
        + app.config.max_kernel_bytes
        + 512 * 1024) as usize;
    Router::new()
        .route("/healthz", get(|| async { Json(json!({"status":"ok"})) }))
        .route("/readyz", get(ready))
        .route("/v2/system", get(system))
        .route("/v2/system/capabilities", get(capabilities))
        .route("/v2/previews", post(upload::preview))
        .merge(crate::library_http::routes())
        .route("/v2/jobs", get(list).post(upload::submit))
        .route("/v2/jobs/{id}", get(detail).delete(delete))
        .route("/v2/jobs/{id}/stop", post(stop))
        .route("/v2/jobs/{id}/resume", post(resume))
        .route("/v2/jobs/{id}/result", get(result))
        .method_not_allowed_fallback(|| async {
            ApiError(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed".into())
        })
        .fallback(|| async { ApiError(StatusCode::NOT_FOUND, "Endpoint not found".into()) })
        .layer(DefaultBodyLimit::max(limit))
        .with_state(app)
}

async fn ready(HttpState(app): HttpState<Arc<App>>) -> ApiResult<Json<Value>> {
    if app.library_gate.is_closed() {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Library cleanup failed; restart the API to reconcile".into(),
        ));
    }
    if app.shutdown.is_cancelled() {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Shutting down".into(),
        ));
    }
    Ok(Json(
        json!({"contract":CONTRACT,"version":env!("CARGO_PKG_VERSION"),"engine_version":app.capabilities["version"],
        "backend":app.config.backend,"converter_version":app.converter_version,"ready":true}),
    ))
}

async fn system(HttpState(app): HttpState<Arc<App>>) -> ApiResult<Json<Value>> {
    let resources = app
        .resources
        .read()
        .map_err(|_| anyhow::anyhow!("Resource cache poisoned"))?;
    Ok(Json(
        json!({"contract":CONTRACT,"sample_age_ms":crate::model::now_ms().saturating_sub(resources.sampled_at_ms).to_string(),
        "source":"linux_proc_and_amd_sysfs","resources":*resources}),
    ))
}

async fn capabilities(HttpState(app): HttpState<Arc<App>>) -> Json<Value> {
    Json(
        json!({"contract":CONTRACT,"engine":app.capabilities,"defaults":app.config.defaults(),
        "conversion":{"formats":["pcap","pcapng"],"converter_version":app.converter_version,"pairing_window_ms":"5000"},
        "input_formats":["hc22000","pcap","pcapng"],
        "upload_limits":{"hash_bytes":app.config.max_hash_bytes.to_string(),"capture_bytes":app.config.max_capture_bytes.to_string(),"mask_bytes":app.config.max_mask_bytes.to_string(),
        "kernel_bytes":app.config.max_kernel_bytes.to_string()},"library_changes":"idle_only"}),
    )
}

#[derive(Default, Deserialize)]
struct Pagination {
    limit: Option<u32>,
    offset: Option<u32>,
}

async fn list(
    HttpState(app): HttpState<Arc<App>>,
    pagination: Result<Query<Pagination>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Json<Value>> {
    let Query(page) = pagination.map_err(ApiError::invalid)?;
    let limit = page.limit.unwrap_or(50);
    let offset = page.offset.unwrap_or(0);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::invalid("Limit must be 1-100"));
    }
    let (jobs, total) = app.store.list(limit, offset)?;
    let jobs: Vec<_> = jobs.into_iter().map(|job| app.present(job)).collect();
    Ok(Json(
        json!({"jobs":jobs,"total":total.to_string(),"limit":limit,"offset":offset}),
    ))
}

struct JobId(Uuid);

impl<S: Send + Sync> FromRequestParts<S> for JobId {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> ApiResult<Self> {
        let Path(id) = Path::<Uuid>::from_request_parts(parts, state)
            .await
            .map_err(ApiError::invalid)?;
        Ok(Self(id))
    }
}

fn get_job(app: &App, id: Uuid) -> ApiResult<Job> {
    app.store.get(id)?.ok_or_else(ApiError::missing)
}

async fn detail(HttpState(app): HttpState<Arc<App>>, JobId(id): JobId) -> ApiResult<Json<Job>> {
    Ok(Json(app.present(get_job(&app, id)?)))
}

async fn stop(HttpState(app): HttpState<Arc<App>>, JobId(id): JobId) -> ApiResult<Json<Job>> {
    let _mutation = app.mutation.lock().await;
    let job = get_job(&app, id)?;
    let job = app.store.update(job.id, |job| {
        job.state = match job.state {
            State::Queued => State::Stopped,
            State::Running => State::Stopping,
            state => state,
        };
        Ok(())
    })?;
    app.changed.notify_one();
    Ok(Json(app.present(job)))
}

async fn resume(
    HttpState(app): HttpState<Arc<App>>,
    JobId(id): JobId,
    body: Result<Json<crate::execution::ResumeOptions>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Json<Job>> {
    let Json(options) = body.map_err(ApiError::invalid)?;
    let _library = library::gate(&app)?;
    let job = get_job(&app, id)?;
    if !job.state.resumable() {
        return Err(ApiError::conflict("Job state cannot be resumed"));
    }
    if !job.attempts.is_empty() {
        engine::checkpoint_ready(&app.directory(job.id)).map_err(ApiError::conflict)?;
    }
    let settings = crate::resume::validate(&app, &job, options)
        .await
        .map_err(ApiError::invalid)?;
    let _mutation = app.mutation.lock().await;
    let job = app.store.enqueue(job.id, settings)?;
    app.changed.notify_one();
    Ok(Json(app.present(job)))
}

async fn result(HttpState(app): HttpState<Arc<App>>, JobId(id): JobId) -> ApiResult<Json<Value>> {
    let _mutation = app.mutation.lock().await;
    let job = get_job(&app, id)?;
    if job.state.active() {
        return Err(ApiError::conflict(
            "Stop or finish the job before retrieving results",
        ));
    }
    let value = engine::document(&app.directory(job.id).join("result.json"))
        .map_err(|error| ApiError::conflict(format!("Result unavailable: {error}")))?;
    engine::validate_result(&value).map_err(ApiError::conflict)?;
    Ok(Json(
        json!({"contract":CONTRACT,"job_id":job.id,"state":job.state,"engine_result":value}),
    ))
}

async fn delete(HttpState(app): HttpState<Arc<App>>, JobId(id): JobId) -> ApiResult<StatusCode> {
    let _library = library::gate(&app)?;
    let mutation = app.mutation.lock().await;
    let job = get_job(&app, id)?;
    if job.state.active() {
        return Err(ApiError::conflict("Stop the job before deleting it"));
    }
    app.store.delete(job.id)?;
    drop(mutation);
    library::release(&app, job.id, &job.search.wordlist_ids).await?;
    let cleanup = std::fs::remove_dir_all(app.directory(job.id))
        .map_err(anyhow::Error::from)
        .and_then(|()| upload::sync_directory(&app.config.data_dir.join("jobs")));
    if let Err(error) = cleanup {
        app.library_gate.close();
        return Err(error
            .context("Job cleanup failed; restart the API to reconcile")
            .into());
    }
    Ok(StatusCode::NO_CONTENT)
}
