//! Capture admission only. Workers and resumes always consume the saved HC22000.
use crate::{
    app::App,
    error::{ApiError, ApiResult},
    model::Artifact,
    process,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{Read, Write},
    path::Path,
    time::Duration,
};

const PAIRING_MS: u64 = 5000;
const REPORT_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Options {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bssid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssid_hex: Option<String>,
}

impl Options {
    pub fn normalize(options: &mut Option<Self>) -> Result<()> {
        let Some(value) = options else { return Ok(()) };
        if let Some(bssid) = &mut value.bssid {
            let parts: Vec<_> = bssid.split(':').collect();
            ensure!(
                parts.len() == 1 || (parts.len() == 6 && parts.iter().all(|p| p.len() == 2)),
                "Invalid BSSID spelling"
            );
            let bytes = hex::decode(parts.join(""))?;
            ensure!(
                bytes.len() == 6 && bytes.iter().any(|b| *b != 0) && bytes[0] & 1 == 0,
                "BSSID must be a nonzero unicast address"
            );
            *bssid = hex::encode(bytes);
        }
        if let Some(ssid) = &mut value.ssid_hex {
            ensure!(value.bssid.is_some(), "SSID requires BSSID");
            let bytes = hex::decode(&*ssid)?;
            ensure!(
                (1..=32).contains(&bytes.len()),
                "SSID must contain 1..32 bytes"
            );
            *ssid = hex::encode(bytes);
        }
        if value.bssid.is_none() && value.ssid_hex.is_none() {
            *options = None;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub format: String,
    pub converter_version: String,
    #[serde(with = "crate::wire::integer")]
    pub pairing_window_ms: u64,
    pub options: Options,
    #[serde(with = "crate::wire::integer")]
    pub exported_records: u64,
    pub warnings: Warnings,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Warnings {
    #[serde(with = "crate::wire::integer")]
    pub skipped_packets: u64,
    #[serde(with = "crate::wire::integer")]
    pub skipped_m2: u64,
    #[serde(with = "crate::wire::integer")]
    pub duplicate_exports: u64,
}

#[derive(Deserialize)]
struct Report {
    converter_version: String,
    source: String,
    #[serde(flatten)]
    data: ReportData,
}

#[derive(Deserialize)]
struct ReportData {
    format: String,
    input_bytes: u64,
    timeout_ms: u64,
    selected_bssid: Option<String>,
    ssid_override_hex: Option<String>,
    skipped_packets: BTreeMap<String, u64>,
    skipped_m2: BTreeMap<String, u64>,
    duplicate_exports: u64,
    exports: Vec<serde::de::IgnoredAny>,
}

pub async fn version(config: &crate::config::Config) -> Result<String> {
    let text = process::probe(
        &config.converter,
        &["--version".into()],
        Duration::from_secs(10),
        &config.data_dir.join("probe.lock"),
    )
    .await?;
    let version = text
        .trim()
        .strip_prefix("wifi-cap2hashcat ")
        .context("Invalid converter identity")?;
    ensure!(
        version.len() <= 64
            && version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)),
        "Invalid converter version"
    );
    Ok(version.to_owned())
}

pub fn format(path: &Path) -> Result<Option<&'static str>> {
    let mut prefix = [0; 4];
    let read = std::fs::File::open(path)?.read(&mut prefix)?;
    if read != 4 {
        return Ok(None);
    }
    Ok(match prefix {
        [0x0a, 0x0d, 0x0d, 0x0a] => Some("pcapng"),
        [0xd4, 0xc3, 0xb2, 0xa1]
        | [0xa1, 0xb2, 0xc3, 0xd4]
        | [0x4d, 0x3c, 0xb2, 0xa1]
        | [0xa1, 0xb2, 0x3c, 0x4d] => Some("pcap"),
        _ => None,
    })
}

pub fn check_space(config: &crate::config::Config) -> Result<()> {
    // Four uploads, one bounded converter, report publication's temporary copy,
    // and headroom for the pinned converter's bounded metadata/export report.
    let uploads = 4
        * (config.max_capture_bytes.max(config.max_hash_bytes)
            + 32 * config.max_mask_bytes
            + config.max_kernel_bytes);
    let required = config
        .free_reserve_bytes
        .checked_add(uploads + 2 * REPORT_LIMIT + config.max_hash_bytes + 128 * 1024 * 1024)
        .context("Free-space requirement overflow")?;
    ensure!(
        fs2::available_space(&config.data_dir)? >= required,
        "Insufficient free space for capture admission"
    );
    Ok(())
}

pub async fn prepare(
    app: &App,
    directory: &Path,
    original: Option<&Artifact>,
    options: Option<&Options>,
) -> ApiResult<Option<(Artifact, Summary)>> {
    let path = directory.join("input.hc22000");
    let detected = original.map(|_| format(&path)).transpose()?.flatten();
    let Some(format) = detected else {
        if options.is_some() {
            return Err(ApiError::invalid(
                "Conversion options require a PCAP or PCAPNG input",
            ));
        }
        if original.is_some_and(|a| a.bytes > app.config.max_hash_bytes) {
            return Err(ApiError::invalid("HC22000 input exceeds hash byte limit"));
        }
        return Ok(None);
    };
    let original = original.context("Missing capture identity")?;
    if original.bytes > app.config.max_capture_bytes {
        return Err(ApiError::invalid("Capture exceeds capture byte limit"));
    }
    let work =
        tempfile::tempdir_in(app.config.data_dir.join("staging")).map_err(anyhow::Error::from)?;
    let source = work.path().join("source.capture");
    let report = work.path().join("report.json");
    std::fs::rename(&path, &source).map_err(anyhow::Error::from)?;
    let options = options.cloned().unwrap_or_default();
    let args = arguments(&source, &report, &options);
    let output = process::probe_output(
        &app.config.converter,
        &args,
        Duration::from_secs(60),
        &app.config.data_dir.join("probe.lock"),
        app.config.max_hash_bytes as usize,
        Some(&app.shutdown),
    )
    .await?;
    let summary = inspect(app, &output, &report, &source, original, format, &options)?;
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .map_err(anyhow::Error::from)?;
    file.write_all(&output.stdout)
        .map_err(anyhow::Error::from)?;
    file.sync_all().map_err(anyhow::Error::from)?;
    crate::upload::sync_directory(directory)?;
    let artifact = Artifact {
        sha256: hex::encode(Sha256::digest(&output.stdout)),
        bytes: output.stdout.len() as u64,
    };
    Ok(Some((artifact, summary)))
}

fn arguments(source: &Path, report: &Path, options: &Options) -> Vec<OsString> {
    let mut args = vec![
        source.into(),
        "--report".into(),
        report.into(),
        "--timeout-ms".into(),
        PAIRING_MS.to_string().into(),
    ];
    if let Some(value) = &options.bssid {
        args.extend(["--bssid".into(), value.into()]);
    }
    if let Some(value) = &options.ssid_hex {
        args.extend(["--ssid-hex".into(), value.into()]);
    }
    args
}

fn inspect(
    app: &App,
    output: &process::Output,
    report: &Path,
    source: &Path,
    original: &Artifact,
    format: &str,
    options: &Options,
) -> ApiResult<Summary> {
    if output.status.code() == Some(1) && !report.exists() && input_error(&output.stderr) {
        // The pinned converter uses exit 1 for both decoding and I/O failures.
        // Recognize its input diagnostics; unknown/helper failures remain 500.
        return Err(ApiError::invalid(
            "Capture could not be decoded; check its format and contents",
        ));
    }
    let report = read_report(report)?;
    let data = report.data;
    (report.converter_version == app.converter_version
        && Path::new(&report.source) == source
        && data.format == format
        && data.input_bytes == original.bytes
        && data.timeout_ms == PAIRING_MS
        && data.selected_bssid == options.bssid
        && data.ssid_override_hex == options.ssid_hex)
        .then_some(())
        .context("Inconsistent converter report")?;
    if output.status.code() == Some(2) && data.exports.is_empty() && output.stdout.is_empty() {
        return Err(ApiError::invalid("No eligible WPA2-PSK handshake found"));
    }
    (output.status.success()
        && !data.exports.is_empty()
        && data.exports.len() <= 100_000
        && !output.stdout.is_empty())
    .then_some(())
    .context("Converter failed or produced invalid output")?;
    Ok(Summary {
        format: data.format,
        converter_version: report.converter_version,
        pairing_window_ms: PAIRING_MS,
        options: options.clone(),
        exported_records: data.exports.len() as u64,
        warnings: Warnings {
            skipped_packets: sum(data.skipped_packets)?,
            skipped_m2: sum(data.skipped_m2)?,
            duplicate_exports: data.duplicate_exports,
        },
    })
}

fn input_error(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr);
    let Some(message) = text.strip_prefix("error: ") else {
        return false;
    };
    let first = message.lines().next().unwrap_or_default();
    [
        "PCAP",
        "Only PCAP",
        "Modified PCAP",
        "Invalid or incomplete PCAP",
        "Invalid lengths in PCAP",
        "Invalid timestamp in PCAP",
        "Invalid PCAP",
        "Truncated PCAP",
        "Short PCAP",
        "Unsupported PCAP",
        "Missing PCAP",
        "Embedded metadata",
        "Invalid embedded metadata",
        "Packets follow final capture metadata",
        "Key frame limit",
        "SSID context limit",
        "Input exceeds the 256 MiB",
    ]
    .iter()
    .any(|prefix| first.starts_with(prefix))
}

fn read_report(path: &Path) -> Result<Report> {
    let file = std::fs::File::open(path).context("Converter report is missing")?;
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() <= REPORT_LIMIT,
        "Invalid converter report size"
    );
    let mut bytes = Vec::new();
    file.take(REPORT_LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= REPORT_LIMIT,
        "Converter report exceeds limit"
    );
    serde_json::from_slice(&bytes).context("Invalid converter report")
}

fn sum(values: BTreeMap<String, u64>) -> Result<u64> {
    values.values().try_fold(0_u64, |total, value| {
        total.checked_add(*value).context("Invalid warning count")
    })
}

pub fn validate_preview(summary: &Summary, value: &serde_json::Value, path: &Path) -> Result<()> {
    let meta = std::fs::metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "Converted hashes are missing"
    );
    ensure!(
        value["input"]["record_count"].as_u64() == Some(summary.exported_records)
            && value["input"]["duplicates"].as_u64() == Some(0),
        "Converter and engine record counts disagree"
    );
    Ok(())
}
