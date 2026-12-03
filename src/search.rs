use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, path::Path};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Mask,
    Wordlist,
    Append,
    Prepend,
}

impl Mode {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Mask => "mask",
            Self::Wordlist => "wordlist",
            Self::Append => "append",
            Self::Prepend => "prepend",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaskSource {
    Mask { value: String },
    File { name: String },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub mode: Mode,
    #[serde(default)]
    pub wordlist_ids: Vec<String>,
    pub wordlist_format: Option<String>,
    #[serde(default)]
    pub masks: Vec<MaskSource>,
    #[serde(default)]
    pub charsets: [Option<String>; 4],
    #[serde(default)]
    pub increment: bool,
    pub increment_min: Option<u8>,
    pub increment_max: Option<u8>,
    #[serde(default, with = "crate::wire::integer")]
    pub candidate_offset: u64,
    #[serde(default, with = "crate::wire::integer")]
    pub candidate_limit: u64,
    #[serde(default, with = "crate::wire::integer")]
    pub time_limit_seconds: u64,
    pub nonce_error_corrections: Option<u32>,
}

pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub fn wordlist_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn literal(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= 4096,
        "Mask or charset size is invalid"
    );
    ensure!(
        !value.chars().any(char::is_control),
        "Literal controls are not allowed in masks/charsets"
    );
    Ok(())
}

impl Search {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.wordlist_ids.len() <= 32 && self.masks.len() <= 4096,
            "Too many sources"
        );
        ensure!(
            self.wordlist_ids.iter().all(|id| wordlist_id(id)),
            "Invalid wordlist ID"
        );
        ensure!(
            self.wordlist_format
                .as_deref()
                .is_none_or(|v| matches!(v, "text" | "hex")),
            "Invalid wordlist format"
        );
        let words = !self.wordlist_ids.is_empty();
        let masks = !self.masks.is_empty();
        let valid = match self.mode {
            Mode::Mask => masks && !words,
            Mode::Wordlist => words && !masks,
            Mode::Append | Mode::Prepend => words && masks,
        };
        ensure!(valid, "Sources do not match the explicit mode");
        ensure!(
            words || self.wordlist_format.is_none(),
            "Wordlist format requires a wordlist"
        );
        self.validate_masks()?;
        ensure!(
            self.nonce_error_corrections.is_none_or(|v| v <= 1024),
            "Nonce correction limit is 1024"
        );
        ensure!(
            self.time_limit_seconds <= 100 * 366 * 24 * 3600,
            "Time limit exceeds supported range"
        );
        Ok(())
    }

    fn validate_masks(&self) -> Result<()> {
        let mut files = 0;
        for source in &self.masks {
            match source {
                MaskSource::Mask { value } => literal(value)?,
                MaskSource::File { name } => {
                    ensure!(safe_name(name), "Invalid mask artifact name");
                    files += 1;
                }
            }
        }
        ensure!(files <= 32, "At most 32 mask files are supported");
        for value in self.charsets.iter().flatten() {
            ensure!(!self.masks.is_empty(), "Custom charsets require masks");
            literal(value)?;
        }
        ensure!(
            self.increment || (self.increment_min.is_none() && self.increment_max.is_none()),
            "Increment bounds require increment"
        );
        ensure!(
            !self.increment || !self.masks.is_empty(),
            "Increment requires masks"
        );
        Ok(())
    }

    pub fn arguments(&self, directory: &Path, library: &Path, resume: bool) -> Vec<OsString> {
        let mut args = vec!["--mode".into(), self.mode.name().into()];
        for id in &self.wordlist_ids {
            args.extend([
                "--wordlist".into(),
                library
                    .join("versions")
                    .join(id)
                    .join("words.txt")
                    .into_os_string(),
            ]);
        }
        if let Some(format) = &self.wordlist_format {
            args.extend(["--wordlist-format".into(), format.into()]);
        }
        for source in &self.masks {
            match source {
                MaskSource::Mask { value } => args.extend(["--mask".into(), value.into()]),
                MaskSource::File { name } => args.extend([
                    "--mask-file".into(),
                    directory.join("masks").join(name).into_os_string(),
                ]),
            }
        }
        self.append_controls(&mut args, resume);
        args
    }

    fn append_controls(&self, args: &mut Vec<OsString>, resume: bool) {
        for (index, value) in self.charsets.iter().enumerate() {
            if let Some(value) = value {
                args.extend([format!("--charset{}", index + 1).into(), value.into()]);
            }
        }
        if self.increment {
            args.push("--increment".into());
        }
        for (name, value) in [
            ("--increment-min", self.increment_min),
            ("--increment-max", self.increment_max),
        ] {
            if let Some(value) = value {
                args.extend([name.into(), value.to_string().into()]);
            }
        }
        if !resume {
            args.extend([
                "--candidate-offset".into(),
                self.candidate_offset.to_string().into(),
            ]);
        }
        if let Some(value) = self.nonce_error_corrections {
            args.extend(["--nonce-error-corrections".into(), value.to_string().into()]);
        }
    }
}
