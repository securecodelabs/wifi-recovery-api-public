use crate::{
    app::App,
    config::Config,
    error::{ApiError, ApiResult},
    model::Search,
    process,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Download {
        catalog_id: String,
    },
    Unpack {
        catalog_id: String,
    },
    Register {
        catalog_id: String,
        file: String,
        format: String,
    },
    Prepare {
        catalog_id: String,
        case: Vec<String>,
        transliteration: String,
        max_word_bytes: Option<u32>,
        #[serde(default)]
        leet: bool,
        #[serde(default)]
        substitutions: Vec<String>,
    },
    Delete {
        wordlist_id: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Task {
    pub id: Uuid,
    pub operation: Operation,
    pub state: String,
    #[serde(with = "crate::wire::integer")]
    pub created_at_ms: u64,
    #[serde(with = "crate::wire::integer")]
    pub updated_at_ms: u64,
    pub progress: Option<Value>,
    pub result: Option<Value>,
    pub error: Option<String>,
}

pub fn gate(app: &App) -> ApiResult<OwnedSemaphorePermit> {
    let permit = app.library_gate.clone().try_acquire_owned().map_err(|_| {
        ApiError::conflict(if app.library_gate.is_closed() {
            "Library cleanup failed; restart the API to reconcile before new work"
        } else {
            "Library is busy; retry after the current operation finishes"
        })
    })?;
    for name in ["library.lock", "probe.lock"] {
        process::lock(&app.config.data_dir.join(name)).map_err(ApiError::conflict)?;
    }
    Ok(permit)
}

pub fn base(config: &Config) -> Vec<OsString> {
    let mut args = vec![
        "--storage-dir".into(),
        config.library_dir().into_os_string(),
        "--json".into(),
    ];
    if let Some(path) = &config.wordlists_config {
        args.extend(["--config".into(), path.as_os_str().to_owned()]);
    }
    args
}

pub async fn call(config: &Config, arguments: &[&str]) -> Result<Value> {
    call_with_cancel(config, arguments, Some(&config.shutdown)).await
}

async fn call_with_cancel(
    config: &Config,
    arguments: &[&str],
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<Value> {
    let mut args = base(config);
    args.extend(arguments.iter().map(OsString::from));
    let text = process::probe_cancellable(
        &config.wordlists,
        &args,
        Duration::from_secs(3600),
        &config.data_dir.join("probe.lock"),
        cancel,
    )
    .await?;
    decode(&text)
}

pub fn decode(text: &str) -> Result<Value> {
    let value: Value = serde_json::from_str(text)?;
    ensure!(
        value["schema_version"] == 2 && value["ok"] == true,
        "Wordlists helper rejected the operation"
    );
    Ok(value)
}

pub async fn validate(config: &Config, search: &mut Search) -> Result<()> {
    for id in &search.wordlist_ids {
        let value = call(config, &["library", "verify", "--id", id]).await?;
        let format = value["manifest"]["format"]
            .as_str()
            .context("Wordlist format missing")?;
        if let Some(expected) = &search.wordlist_format {
            ensure!(
                expected == format,
                "Wordlists must use the requested, common format"
            );
        } else {
            search.wordlist_format = Some(format.into());
        }
        let file = config
            .library_dir()
            .join("versions")
            .join(id)
            .join("words.txt");
        contained(&config.library_dir(), &file)?;
    }
    Ok(())
}

pub async fn reference(config: &Config, job: Uuid, ids: &[String], retain: bool) -> Result<()> {
    let name = format!("api-job-{job}");
    for id in ids {
        change_reference(config, id, &name, retain).await?;
    }
    Ok(())
}

pub async fn release(app: &App, job: Uuid, ids: &[String]) -> Result<()> {
    reference(&app.config, job, ids, false)
        .await
        .map_err(|error| {
            app.library_gate.close();
            error.context("Reference cleanup failed; restart the API to reconcile before new work")
        })
}

pub async fn retain_new(app: &App, job: Uuid, ids: &[String]) -> Result<()> {
    let name = format!("api-job-{job}");
    for (index, id) in ids.iter().enumerate() {
        if let Err(error) = change_reference(&app.config, id, &name, true).await {
            // A failed acknowledgment can follow publication, so include this ID.
            release(app, job, &ids[..=index]).await?;
            return Err(error);
        }
    }
    Ok(())
}

async fn change_reference(config: &Config, id: &str, name: &str, retain: bool) -> Result<()> {
    call_with_cancel(
        config,
        &[
            "library",
            if retain { "retain" } else { "release" },
            "--id",
            id,
            "--reference",
            name,
        ],
        retain.then_some(&config.shutdown),
    )
    .await?;
    Ok(())
}

pub async fn reconcile(app: &App) -> Result<()> {
    let listed = call(&app.config, &["library", "list"]).await?;
    let (jobs, _) = app.store.list(u32::MAX, 0)?;
    for entry in listed["versions"].as_array().context("Missing versions")? {
        let id = entry["id"].as_str().context("Missing version ID")?;
        let info = call(&app.config, &["library", "info", "--id", id]).await?;
        for name in info["references"]
            .as_array()
            .context("Missing references")?
        {
            let name = name.as_str().context("Invalid reference")?;
            let Some(job_id) = name
                .strip_prefix("api-job-")
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                continue;
            };
            if !jobs
                .iter()
                .any(|j| j.id == job_id && j.search.wordlist_ids.iter().any(|v| v == id))
            {
                call(
                    &app.config,
                    &["library", "release", "--id", id, "--reference", name],
                )
                .await?;
            }
        }
    }
    for job in jobs {
        reference(&app.config, job.id, &job.search.wordlist_ids, true).await?;
    }
    Ok(())
}

pub fn contained(root: &Path, file: &Path) -> Result<PathBuf> {
    let mut original = Some(file);
    while let Some(path) = original {
        let metadata = std::fs::symlink_metadata(path)?;
        ensure!(
            !metadata.file_type().is_symlink(),
            "Managed files cannot be links"
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                metadata.file_attributes() & 0x400 == 0,
                "Managed files cannot be reparse points"
            );
        }
        original = path.parent();
    }
    let root = root.canonicalize()?;
    let file = file.canonicalize()?;
    ensure!(
        file.starts_with(&root) && file.is_file(),
        "Wordlist path is outside managed storage"
    );
    let mut current = root.clone();
    for part in file.strip_prefix(root)?.components() {
        current.push(part);
        ensure!(
            !std::fs::symlink_metadata(&current)?
                .file_type()
                .is_symlink(),
            "Managed files cannot be links"
        );
    }
    Ok(file)
}

pub async fn files(config: &Config, id: &str) -> Result<Value> {
    let paths = call(config, &["paths", "--id", id]).await?;
    let root = Path::new(paths["ready"].as_str().context("Missing ready directory")?);
    let mut listing = call(config, &["paths", "--id", id, "--ready-files"]).await?;
    for item in listing["files"]
        .as_array_mut()
        .context("Missing ready files")?
    {
        let absolute = contained(
            root,
            Path::new(item.as_str().context("Invalid ready file")?),
        )?;
        let relative = absolute
            .strip_prefix(root.canonicalize()?)?
            .to_str()
            .context("Non-Unicode ready file")?
            .replace('\\', "/");
        *item = Value::String(relative);
    }
    Ok(listing)
}

async fn ready_file(config: &Config, id: &str, file: &str) -> Result<PathBuf> {
    let listing = files(config, id).await?;
    ensure!(
        listing["files"]
            .as_array()
            .is_some_and(|v| v.iter().any(|item| item.as_str() == Some(file))),
        "Select a relative file from the catalog ready-file listing"
    );
    let paths = call(config, &["paths", "--id", id]).await?;
    let root = Path::new(paths["ready"].as_str().context("Missing ready directory")?);
    contained(root, &root.join(file))
}

impl Operation {
    pub async fn arguments(&self, config: &Config) -> Result<Vec<OsString>> {
        let mut args = base(config);
        args.push("--progress-json".into());
        match self {
            Self::Download { catalog_id } => {
                args.extend(["download".into(), "--id".into(), catalog_id.into()])
            }
            Self::Unpack { catalog_id } => {
                args.extend(["unpack".into(), "--id".into(), catalog_id.into()])
            }
            Self::Register {
                catalog_id,
                file,
                format,
            } => {
                ensure!(
                    matches!(format.as_str(), "text" | "hex"),
                    "Wordlist format must be text or hex"
                );
                let path = ready_file(config, catalog_id, file).await?;
                let info = call(config, &["info", "--id", catalog_id]).await?;
                let license = info["info"]["entry"]["license"]
                    .as_str()
                    .unwrap_or("See catalog source license");
                args.extend([
                    "library".into(),
                    "import".into(),
                    "--file".into(),
                    path.into_os_string(),
                    "--source".into(),
                    catalog_id.into(),
                    "--license".into(),
                    license.into(),
                    "--format".into(),
                    format.into(),
                    "--max-bytes".into(),
                    config.max_wordlist_bytes.to_string().into(),
                ]);
            }
            Self::Prepare {
                catalog_id,
                case,
                transliteration,
                max_word_bytes,
                leet,
                substitutions,
            } => args.extend(prepare_arguments(
                catalog_id,
                case,
                transliteration,
                *max_word_bytes,
                config.max_wordlist_bytes,
                *leet,
                substitutions,
            )?),
            Self::Delete { wordlist_id } => {
                ensure!(
                    crate::search::wordlist_id(wordlist_id),
                    "Invalid wordlist ID"
                );
                args.extend([
                    "library".into(),
                    "delete".into(),
                    "--id".into(),
                    wordlist_id.into(),
                    "--yes".into(),
                ]);
            }
        }
        Ok(args)
    }
}

fn prepare_arguments(
    catalog_id: &str,
    case: &[String],
    transliteration: &str,
    max_word_bytes: Option<u32>,
    max_output_bytes: u64,
    leet: bool,
    substitutions: &[String],
) -> Result<Vec<OsString>> {
    ensure!(
        !case.is_empty()
            && case.len() <= 4
            && case
                .iter()
                .all(|c| matches!(c.as_str(), "original" | "lower" | "capitalize" | "upper")),
        "Select explicit case variants"
    );
    ensure!(
        case.iter()
            .enumerate()
            .all(|(i, value)| !case[..i].contains(value)),
        "Case variants must not contain duplicates"
    );
    ensure!(
        max_word_bytes != Some(0),
        "Maximum word bytes must be positive"
    );
    ensure!(
        matches!(transliteration, "original" | "ascii" | "both"),
        "Invalid transliteration"
    );
    validate_substitutions(leet, substitutions)?;
    let mut args = vec![
        "prepare".into(),
        "--id".into(),
        catalog_id.into(),
        "--case".into(),
        case.join(",").into(),
        "--transliteration".into(),
        transliteration.into(),
        "--max-output-bytes".into(),
        max_output_bytes.to_string().into(),
    ];
    if let Some(max) = max_word_bytes {
        args.extend(["--max-word-bytes".into(), max.to_string().into()]);
    }
    if leet {
        args.push("--leet".into());
    }
    for mapping in substitutions {
        args.extend(["--substitute".into(), mapping.into()]);
    }
    Ok(args)
}

fn validate_substitutions(leet: bool, substitutions: &[String]) -> Result<()> {
    ensure!(
        !leet || substitutions.is_empty(),
        "Use either leet or substitutions, not both"
    );
    ensure!(
        substitutions.len() <= 52,
        "At most 52 substitutions are allowed"
    );
    let mut seen = [false; 128];
    for mapping in substitutions {
        let bytes = mapping.as_bytes();
        ensure!(
            bytes.len() == 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b'='
                && (b' '..=b'~').contains(&bytes[2]),
            "Substitution must be an ASCII letter, =, and one printable ASCII character"
        );
        ensure!(bytes[0] != bytes[2], "Substitution must change its letter");
        ensure!(
            !std::mem::replace(&mut seen[usize::from(bytes[0])], true),
            "Substitution source letters must be unique"
        );
    }
    Ok(())
}
