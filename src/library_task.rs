use crate::{
    app::App,
    error::{ApiError, ApiResult},
    library::{self, Operation, Task},
    model::now_ms,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{process::Command, sync::mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub async fn start(app: Arc<App>, operation: Operation) -> ApiResult<Task> {
    let permit = library::gate(&app)?;
    {
        let _mutation = app.mutation.lock().await;
        let (jobs, _) = app.store.list(u32::MAX, 0)?;
        if jobs.iter().any(|job| job.state.active()) {
            return Err(ApiError::conflict(
                "Library changes require recovery to be idle",
            ));
        }
        crate::process::lock(&app.config.data_dir.join("engine.lock"))
            .map_err(ApiError::conflict)?;
    }
    let args = operation
        .arguments(&app.config)
        .await
        .map_err(ApiError::invalid)?;
    ensure_space(&app)?;
    let task = Task {
        id: Uuid::new_v4(),
        operation,
        state: "running".into(),
        created_at_ms: now_ms(),
        updated_at_ms: now_ms(),
        progress: None,
        result: None,
        error: None,
    };
    let cancellation = CancellationToken::new();
    *app.library_cancel.lock().await = Some((task.id, cancellation.clone()));
    app.store.save_task(&task)?;
    let launched = task.clone();
    tokio::spawn(async move {
        let _permit = permit;
        let result = execute(&app, launched.clone(), args, &cancellation).await;
        let mut finished = app.store.task().ok().flatten().unwrap_or(launched);
        finished.updated_at_ms = now_ms();
        match result {
            Ok(value) => {
                finished.state = "completed".into();
                finished.error = None;
                finished.result = Some(value);
            }
            Err(error) => {
                finished.state = if cancellation.is_cancelled() {
                    "cancelled"
                } else if app.shutdown.is_cancelled() {
                    "interrupted"
                } else {
                    "failed"
                }
                .into();
                finished.error = Some(format!("{error:#}").chars().take(8192).collect());
            }
        }
        if let Err(error) = app.store.save_task(&finished) {
            eprintln!("Saving library task: {error:#}");
        }
        *app.library_cancel.lock().await = None;
    });
    Ok(task)
}

pub async fn cancel(app: &App, id: Uuid) -> ApiResult<Task> {
    let task = app
        .store
        .task()?
        .filter(|t| t.id == id)
        .ok_or_else(ApiError::missing)?;
    if let Some((running, token)) = app.library_cancel.lock().await.as_ref()
        && *running == id
    {
        token.cancel();
    }
    Ok(task)
}

fn ensure_space(app: &App) -> Result<()> {
    ensure!(
        fs2::available_space(&app.config.data_dir)? >= app.config.free_reserve_bytes,
        "Library task stopped: free disk reserve reached"
    );
    Ok(())
}

async fn execute(
    app: &App,
    task: Task,
    args: Vec<std::ffi::OsString>,
    cancel: &CancellationToken,
) -> Result<Value> {
    let directory = app.config.data_dir.join("staging");
    let logs = tempfile::tempdir_in(directory)?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("__engine-guard")
        .arg(app.config.data_dir.join("library.lock"))
        .arg(std::process::id().to_string())
        .arg(&app.config.wordlists)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut parent = child.stdin.take();
    let stdout = child.stdout.take().context("Missing helper stdout")?;
    let stderr = child.stderr.take().context("Missing helper stderr")?;
    let output = tokio::spawn(crate::process::bounded(stdout, 32 * 1024 * 1024));
    let (sender, mut events) = mpsc::channel(128);
    let drain = tokio::spawn(crate::worker::drain(
        stderr,
        false,
        sender,
        logs.path().join("stderr"),
    ));
    let mut current = task;
    let mut failure = None;
    let mut timer = tokio::time::interval(Duration::from_millis(250));
    let status = loop {
        tokio::select! {
            line = events.recv(), if !events.is_closed() => {
                if let Some((_, line)) = line { update_progress(&mut current, &line); }
            }
            _ = timer.tick() => {
                if let Some(status) = child.try_wait()? { break status; }
                if let Err(error) = ensure_space(app) { failure = Some(error); parent.take(); }
                if cancel.is_cancelled() || app.shutdown.is_cancelled() { parent.take(); }
                if let Err(error) = app.store.save_task(&current) { failure = Some(error); parent.take(); }
            }
        }
    };
    parent.take();
    drain.await??;
    while let Ok((_, line)) = events.try_recv() {
        update_progress(&mut current, &line);
    }
    app.store.save_task(&current)?;
    let bytes = output.await??;
    if let Some(error) = failure {
        return Err(error);
    }
    ensure!(
        status.success(),
        "Wordlists helper failed: {}",
        current
            .error
            .as_deref()
            .map(str::to_owned)
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).chars().take(8192).collect())
    );
    library::decode(std::str::from_utf8(&bytes)?)
}

fn update_progress(task: &mut Task, line: &str) {
    task.updated_at_ms = now_ms();
    if let Ok(value) = serde_json::from_str::<Value>(line)
        && value["schema_version"] == 2
        && value["type"] == "progress"
    {
        task.progress = Some(value);
        return;
    }
    task.error = Some(line.chars().take(8192).collect());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn entry_progress_survives_parsing_and_storage_without_changing_number_types() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("tasks.sqlite3");
        let mut task: Task = serde_json::from_value(json!({
            "id":Uuid::new_v4(), "operation":{"action":"prepare","catalog_id":"lt",
            "case":["original"],"transliteration":"ascii"}, "state":"running",
            "created_at_ms":"1", "updated_at_ms":"1", "progress":null,"result":null,"error":null
        }))
        .unwrap();
        let progress = json!({"schema_version":2,"type":"progress","phase":"Prepare dictionary forms",
            "done":9007199254740993_u64,"total":null,"unit":"forms","entries":{"done":3,"total":10}});
        update_progress(&mut task, &progress.to_string());
        let store = crate::store::Store::open(&path).unwrap();
        store.save_task(&task).unwrap();
        drop(store);
        let saved = crate::store::Store::open(&path)
            .unwrap()
            .task()
            .unwrap()
            .unwrap();
        let value = serde_json::to_value(saved).unwrap();
        assert_eq!(value["progress"], progress);
        assert!(value["updated_at_ms"].is_string());
        update_progress(&mut task, &json!({"schema_version":2,"type":"progress","phase":"Finalize preparation","done":0,"total":null,"unit":"bytes"}).to_string());
        assert!(task.progress.unwrap().get("entries").is_none());
    }
}
