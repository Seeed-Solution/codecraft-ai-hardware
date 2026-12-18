//! One verified base and a set of independent, single-hop offline profiles.
mod create;
pub(crate) mod donor;
pub(crate) use donor::check_manifest as check_base_manifest;
pub(crate) mod check;
pub(crate) mod export;
pub(crate) mod schema;
mod select;
pub(crate) mod start;
mod zip;

use crate::{lite_bundle, util::J};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

const SCHEMA_VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kit {
    pub(crate) schema_version: u32,
    pub(crate) host: String,
    pub(crate) target: Option<String>,
    pub(crate) cli_sha256: String,
    pub(crate) base: String,
    pub(crate) profiles: BTreeMap<String, Entry>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) target: String,
    pub(crate) example: String,
    pub(crate) variant: Option<String>,
    pub(crate) archive_sha256: String,
    pub(crate) manifest_sha256: String,
    pub(crate) tree_sha256: String,
    pub(crate) base_sha256: Option<String>,
    pub(crate) lock_sha256: String,
    pub(crate) bin_sha256: String,
    pub(crate) archive_bytes: u64,
    pub(crate) installed_bytes: u64,
}

impl Kit {
    // Validation guarantees a unique tuple. A missing variant matches only
    // a variant-free target, even when the kit includes just one variant.
    pub(crate) fn profile_for(
        &self,
        target: &str,
        example: &str,
        variant: Option<&str>,
    ) -> Result<&str> {
        self.profiles
            .iter()
            .find(|(_, entry)| {
                entry.target == target
                    && entry.example == example
                    && entry.variant.as_deref() == variant
            })
            .map(|(name, _)| name.as_str())
            .context(
                "Unknown Lite kit profile. Match the target, example and any required --variant.",
            )
    }
}

pub(crate) fn host() -> String {
    format!("{}-{}", env::consts::ARCH, env::consts::OS)
}

fn check_name(name: &str) -> Result<()> {
    ensure!(
        (1..=96).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "Invalid Lite kit profile name"
    );
    lite_bundle::validate_name(name)
}

// Call once for each directory below a user-selected root before descending.
pub(crate) fn checked_dir(path: &Path) -> Result<PathBuf> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_dir(), "Invalid Lite kit directory");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "Invalid Lite kit reparse point"
        );
    }
    let path = path.canonicalize()?;
    path.to_str().context("Expected a UTF-8 kit directory")?;
    Ok(path)
}

pub(crate) fn project(root: &Path, name: &str) -> PathBuf {
    root.join("examples").join(name)
}

pub(crate) fn archive(root: &Path, name: &str) -> PathBuf {
    root.join("packages").join(format!("{name}.ccl"))
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Verify an entire pristine kit, optionally enforcing SDK byte budgets.
    Check {
        #[arg(long)]
        kit: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        max_archive_bytes: Option<u64>,
        #[arg(long)]
        max_delta_bytes: Option<u64>,
    },
    /// Write and verify a portable ZIP of a pristine kit.
    Zip {
        #[arg(long)]
        kit: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// Create and round-trip a portable kit from fresh projects and captured SDKs.
    Create {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        base: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// Repack one board or exact profile as a standalone kit with its own base.
    Select {
        #[arg(long)]
        kit: PathBuf,
        #[arg(long)]
        sha256: String,
        /// Target ID (stack/board). Includes every profile for this Target by default.
        #[arg(long)]
        target: String,
        /// Restrict the kit to this example. Specify its variant when applicable.
        #[arg(long)]
        example: Option<String>,
        #[arg(long, requires = "example")]
        variant: Option<String>,
        #[arg(long)]
        output: PathBuf,
    },
    /// Verify the pinned kit.json and list its profiles.
    List {
        #[arg(long)]
        kit: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Set up a fresh profile when needed, then build it offline.
    Start {
        #[arg(long)]
        kit: PathBuf,
        #[arg(long)]
        sha256: String,
        /// Exact profile ID from kit list.
        #[arg(
            long,
            required_unless_present = "target",
            conflicts_with_all = ["target", "example", "variant"]
        )]
        profile: Option<String>,
        /// Target ID (stack/board) to select together with --example.
        #[arg(long, requires = "example")]
        target: Option<String>,
        #[arg(long, requires = "target")]
        example: Option<String>,
        /// Required for targets with variants, even if only one is included.
        #[arg(long, requires = "target")]
        variant: Option<String>,
    },
}

impl Command {
    pub fn run(self) -> Result<J> {
        match self {
            Self::Check {
                kit,
                sha256,
                max_archive_bytes,
                max_delta_bytes,
            } => check::run(&kit, &sha256, max_archive_bytes, max_delta_bytes),
            Self::Zip {
                kit,
                sha256,
                output,
            } => zip::run(&kit, &sha256, &output),
            Self::Create {
                input,
                base,
                output,
            } => create::run(&input, &base, &output),
            Self::Select {
                kit,
                sha256,
                target,
                example,
                variant,
                output,
            } => select::run(
                &kit,
                &sha256,
                &target,
                example.as_deref(),
                variant.as_deref(),
                &output,
            ),
            Self::List { kit, sha256 } => {
                let mut data = serde_json::to_value(schema::load(&checked_dir(&kit)?, &sha256)?)?;
                data["status"] = json!("passed");
                data["kit_sha256"] = json!(sha256);
                Ok(data)
            }
            Self::Start {
                kit,
                sha256,
                profile,
                target,
                example,
                variant,
            } => {
                let root = checked_dir(&kit)?;
                let catalog = schema::load(&root, &sha256)?;
                let name = match (&profile, &target, &example, variant.as_deref()) {
                    (Some(id), None, None, None) => id.as_str(),
                    (None, Some(target), Some(example), variant) => {
                        catalog.profile_for(target, example, variant)?
                    }
                    _ => {
                        bail!("Select --profile or --target and --example with optional --variant")
                    }
                };
                start::run(&root, &catalog, name)
            }
        }
    }
}
