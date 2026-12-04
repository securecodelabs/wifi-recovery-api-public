use crate::{
    app::App,
    engine,
    execution::{AttemptSettings, Execution, ResumeOptions},
    library,
    model::{Job, Request},
};
use anyhow::{Result, ensure};

pub async fn validate(app: &App, job: &Job, options: ResumeOptions) -> Result<AttemptSettings> {
    engine::verify_artifacts(job, &app.directory(job.id))?;
    let prior = job.effective();
    ensure!(
        options
            .execution
            .kernel_file
            .as_ref()
            .is_none_or(|name| Some(name) == job.execution.kernel_file.as_ref()),
        "Resume cannot change the kernel artifact"
    );
    let changed = options
        .execution
        .backend
        .as_ref()
        .is_some_and(|b| Some(b) != prior.execution.backend.as_ref());
    let base = if changed {
        Execution {
            progress_interval_seconds: prior.execution.progress_interval_seconds,
            kernel_file: job.execution.kernel_file.clone(),
            ..Execution::default()
        }
    } else {
        prior.execution
    };
    let mut request = Request {
        conversion: None,
        search: job.search.clone(),
        execution: base.overlay(&options.execution),
    };
    request.search.candidate_limit = options.candidate_limit.unwrap_or(prior.candidate_limit);
    request.search.time_limit_seconds = options
        .time_limit_seconds
        .unwrap_or(prior.time_limit_seconds);
    request.search.validate()?;
    library::validate(&app.config, &mut request.search).await?;
    let backends: Vec<String> = serde_json::from_value(app.capabilities["backends"].clone())?;
    request.execution.validate(&backends)?;
    let preview = engine::preview(&app.config, &request, &app.directory(job.id)).await?;
    Ok(AttemptSettings {
        execution: engine::resolved(&preview, &request.execution)?,
        time_limit_seconds: request.search.time_limit_seconds,
        candidate_limit: request.search.candidate_limit,
    })
}
