use crate::execution::Execution;
use anyhow::{Result, ensure};
use clap::Parser;
use std::{net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug, Parser)]
#[command(version, about)]
pub struct Config {
    #[arg(skip)]
    pub shutdown: tokio_util::sync::CancellationToken,
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub listen: SocketAddr,
    #[arg(long)]
    pub data_dir: PathBuf,
    #[arg(long)]
    pub engine: PathBuf,
    /// Operator-owned capture converter executable.
    #[arg(long)]
    pub converter: PathBuf,
    #[arg(long)]
    pub wordlists: PathBuf,
    /// Operator-owned catalog configuration, never supplied by an HTTP caller.
    #[arg(long)]
    pub wordlists_config: Option<PathBuf>,
    #[arg(long, default_value = "hip", value_parser = ["cpu", "hip", "opencl", "vulkan"])]
    pub backend: String,
    #[arg(long)]
    pub device_index: Option<u32>,
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=64))]
    pub cpu_threads: Option<u32>,
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=262144))]
    pub batch_size: Option<u32>,
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=256))]
    pub workgroup_size: Option<u32>,
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1024))]
    pub pbkdf2_chunk_size: Option<u32>,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=3600))]
    pub progress_interval: u32,
    #[arg(long)]
    pub allow_software_vulkan: bool,
    #[arg(long)]
    pub gpu_pci: Option<String>,
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=10000))]
    pub max_jobs: u32,
    #[arg(long, default_value_t = 8 * 1024 * 1024)]
    pub max_hash_bytes: u64,
    #[arg(long, default_value_t = 64 * 1024 * 1024)]
    pub max_capture_bytes: u64,
    #[arg(long, default_value_t = 1024 * 1024)]
    pub max_mask_bytes: u64,
    #[arg(long, default_value_t = 1024 * 1024)]
    pub max_kernel_bytes: u64,
    #[arg(long, default_value_t = 256 * 1024 * 1024 * 1024)]
    pub max_wordlist_bytes: u64,
    #[arg(long, default_value_t = 1024 * 1024 * 1024)]
    pub free_reserve_bytes: u64,
}

impl Config {
    pub fn normalize(mut self) -> Result<Self> {
        self.engine = self.engine.canonicalize()?;
        self.converter = self.converter.canonicalize()?;
        self.wordlists = self.wordlists.canonicalize()?;
        self.wordlists_config = self
            .wordlists_config
            .map(|p| p.canonicalize())
            .transpose()?;
        std::fs::create_dir_all(&self.data_dir)?;
        self.data_dir = self.data_dir.canonicalize()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.data_dir, std::fs::Permissions::from_mode(0o700))?;
        }
        ensure!(
            self.max_hash_bytes > 0 && self.max_hash_bytes <= 8 * 1024 * 1024,
            "Hash size limit must be 1..8 MiB in bytes"
        );
        ensure!(
            self.max_capture_bytes > 0 && self.max_capture_bytes <= 256 * 1024 * 1024,
            "Capture size limit must be 1..256 MiB in bytes"
        );
        ensure!(
            self.max_mask_bytes > 0 && self.max_mask_bytes <= 1024 * 1024,
            "Mask size limit must be 1..1 MiB in bytes"
        );
        ensure!(
            self.max_kernel_bytes > 0 && self.max_kernel_bytes <= 1024 * 1024,
            "Kernel size limit must be 1..1 MiB in bytes"
        );
        ensure!(
            self.max_wordlist_bytes > 0,
            "Wordlist size limit must be positive"
        );
        if let Some(address) = &self.gpu_pci {
            ensure!(
                address.len() == 12
                    && address.bytes().enumerate().all(|(i, c)| match i {
                        4 | 7 => c == b':',
                        10 => c == b'.',
                        _ => c.is_ascii_hexdigit(),
                    }),
                "GPU PCI address must look like 0000:01:00.0"
            );
        }
        Ok(self)
    }

    pub fn defaults(&self) -> Execution {
        Execution {
            backend: Some(self.backend.clone()),
            device_index: self.device_index,
            cpu_threads: self.cpu_threads,
            batch_size: self.batch_size,
            workgroup_size: self.workgroup_size,
            pbkdf2_chunk_size: self.pbkdf2_chunk_size,
            progress_interval_seconds: Some(self.progress_interval),
            allow_software_vulkan: Some(self.allow_software_vulkan),
            kernel_file: None,
        }
    }

    pub fn resolve(&self, request: &Execution) -> Execution {
        let defaults = if request.backend.as_ref().is_some_and(|v| v != &self.backend) {
            Execution {
                progress_interval_seconds: Some(self.progress_interval),
                ..Execution::default()
            }
        } else {
            self.defaults()
        };
        defaults.overlay(request)
    }

    pub fn library_dir(&self) -> PathBuf {
        self.data_dir.join("wordlists")
    }
}
