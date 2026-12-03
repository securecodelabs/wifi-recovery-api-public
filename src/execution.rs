use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, path::Path};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Execution {
    pub backend: Option<String>,
    pub device_index: Option<u32>,
    pub cpu_threads: Option<u32>,
    pub batch_size: Option<u32>,
    pub workgroup_size: Option<u32>,
    pub pbkdf2_chunk_size: Option<u32>,
    pub progress_interval_seconds: Option<u32>,
    pub kernel_file: Option<String>,
    pub allow_software_vulkan: Option<bool>,
}

impl Execution {
    pub fn overlay(&self, request: &Self) -> Self {
        Self {
            backend: request.backend.clone().or_else(|| self.backend.clone()),
            device_index: request.device_index.or(self.device_index),
            cpu_threads: request.cpu_threads.or(self.cpu_threads),
            batch_size: request.batch_size.or(self.batch_size),
            workgroup_size: request.workgroup_size.or(self.workgroup_size),
            pbkdf2_chunk_size: request.pbkdf2_chunk_size.or(self.pbkdf2_chunk_size),
            progress_interval_seconds: request
                .progress_interval_seconds
                .or(self.progress_interval_seconds),
            kernel_file: request
                .kernel_file
                .clone()
                .or_else(|| self.kernel_file.clone()),
            allow_software_vulkan: request.allow_software_vulkan.or(self.allow_software_vulkan),
        }
    }

    pub fn validate(&self, backends: &[String]) -> Result<()> {
        let backend = self.backend.as_deref().unwrap_or("cpu");
        ensure!(
            backends.iter().any(|b| b == backend),
            "Backend is unavailable in this engine build"
        );
        if backend == "cpu" {
            ensure!(
                self.device_index.is_none()
                    && self.kernel_file.is_none()
                    && self.workgroup_size.is_none()
                    && self.pbkdf2_chunk_size.is_none()
                    && self.allow_software_vulkan != Some(true),
                "GPU settings cannot be used with CPU"
            );
        } else {
            ensure!(
                self.cpu_threads.is_none(),
                "CPU threads require the CPU backend"
            );
        }
        ensure!(
            self.allow_software_vulkan != Some(true) || backend == "vulkan",
            "Software Vulkan requires Vulkan"
        );
        if let Some(name) = &self.kernel_file {
            ensure!(
                crate::search::safe_name(name),
                "Invalid kernel artifact name"
            );
        }
        Ok(())
    }

    pub fn arguments(&self, directory: &Path) -> Vec<OsString> {
        let mut args = Vec::new();
        if let Some(value) = &self.backend {
            args.extend(["--backend".into(), value.into()]);
        }
        for (flag, value) in [
            ("--device-index", self.device_index),
            ("--cpu-threads", self.cpu_threads),
            ("--batch-size", self.batch_size),
            ("--workgroup-size", self.workgroup_size),
            ("--pbkdf2-chunk-size", self.pbkdf2_chunk_size),
            ("--progress-interval", self.progress_interval_seconds),
        ] {
            if let Some(value) = value {
                args.extend([flag.into(), value.to_string().into()]);
            }
        }
        if let Some(name) = &self.kernel_file {
            args.extend([
                "--kernel-file".into(),
                directory.join("kernel").join(name).into_os_string(),
            ]);
        }
        if self.allow_software_vulkan == Some(true) {
            args.push("--allow-software-vulkan".into());
        }
        args
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AttemptSettings {
    pub execution: Execution,
    #[serde(with = "crate::wire::integer")]
    pub time_limit_seconds: u64,
    #[serde(with = "crate::wire::integer")]
    pub candidate_limit: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeOptions {
    #[serde(default)]
    pub execution: Execution,
    #[serde(default, with = "crate::wire::optional")]
    pub time_limit_seconds: Option<u64>,
    #[serde(default, with = "crate::wire::optional")]
    pub candidate_limit: Option<u64>,
}
