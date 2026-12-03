use crate::{
    app::App,
    error::{ApiError, ApiResult},
    library::{self, Operation},
    library_task,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/v2/library/catalog", get(catalog))
        .route("/v2/library/catalog/{id}", get(catalog_info))
        .route("/v2/library/catalog/{id}/files", get(files))
        .route("/v2/library/wordlists", get(list))
        .route("/v2/library/wordlists/{id}", get(info))
        .route("/v2/library/task", get(task))
        .route("/v2/library/tasks", post(start))
        .route("/v2/library/tasks/{id}/cancel", post(cancel))
}

async fn query(app: &App, args: &[&str]) -> ApiResult<Json<Value>> {
    let _gate = library::gate(app)?;
    Ok(Json(
        library::call(&app.config, args)
            .await
            .map_err(ApiError::invalid)?,
    ))
}
async fn catalog(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    query(&app, &["list"]).await
}
async fn catalog_info(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    query(&app, &["info", "--id", &id]).await
}
async fn files(State(app): State<Arc<App>>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let _gate = library::gate(&app)?;
    Ok(Json(
        library::files(&app.config, &id)
            .await
            .map_err(ApiError::invalid)?,
    ))
}
async fn list(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    query(&app, &["library", "list"]).await
}
async fn info(State(app): State<Arc<App>>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !crate::search::wordlist_id(&id) {
        return Err(ApiError::invalid("Invalid wordlist ID"));
    }
    query(&app, &["library", "info", "--id", &id]).await
}
async fn task(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    Ok(Json(
        serde_json::to_value(app.store.task()?).map_err(anyhow::Error::from)?,
    ))
}
async fn start(
    State(app): State<Arc<App>>,
    body: Result<Json<Operation>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Json<library::Task>> {
    let Json(operation) = body.map_err(ApiError::invalid)?;
    Ok(Json(library_task::start(app, operation).await?))
}
async fn cancel(
    State(app): State<Arc<App>>,
    id: Result<Path<Uuid>, axum::extract::rejection::PathRejection>,
) -> ApiResult<Json<library::Task>> {
    Ok(Json(
        library_task::cancel(&app, id.map_err(ApiError::invalid)?.0).await?,
    ))
}
