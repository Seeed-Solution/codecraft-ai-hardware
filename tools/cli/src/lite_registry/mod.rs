//! Signed releases supply data to a separately trusted, matching CLI.
//! List authenticates metadata only. Fetch and new resolve one exact tuple.
mod auth;
pub(crate) mod cache;
mod install;
mod schema;
mod stage;
mod state;
pub(crate) mod transport;

use crate::{
    lite_kit::Entry,
    project,
    util::{hash, obj, J},
};
use anyhow::Result;
use schema::{Blob, Index};
use serde_json::json;
use state::Trust;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Stage a pristine kit locally without signing or publishing.
    Stage {
        #[arg(long)]
        kit: PathBuf,
        #[arg(long)]
        kit_sha256: String,
        #[arg(long)]
        channel: String,
        #[arg(long)]
        generation: u64,
        /// Stage digest-named assets beside index.json for flat release storage.
        #[arg(long)]
        flat: bool,
        #[arg(long)]
        output: PathBuf,
    },
    /// Sign the exact index bytes with a local Ed25519 seed.
    Sign {
        #[arg(long)]
        index: PathBuf,
        #[arg(long)]
        index_sha256: Option<String>,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Check a detached signature and enforce host, CLI, channel and generation.
    Verify {
        #[arg(long)]
        index: PathBuf,
        #[arg(long)]
        signature: PathBuf,
        #[arg(long)]
        public_key: String,
        #[arg(long)]
        channel: String,
        #[arg(long)]
        min_generation: u64,
    },
    /// List authenticated profiles without fetching SDKs or project archives.
    List {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        target: Option<String>,
    },
    /// Cache the exact signed template and all SDK archives needed for it.
    Fetch {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        target: String,
        #[arg(long)]
        example: String,
        #[arg(long)]
        variant: Option<String>,
    },
}

fn receipt(index: &Index, pin: &str) -> J {
    json!({"status":"passed","index_sha256":pin,"channel":index.channel,"generation":index.generation,
        "host":index.kit.host,"cli_sha256":index.kit.cli_sha256,"flat":index.flat,"device_verification":"not_run"})
}

impl Index {
    fn blob_path(&self, digest: &str) -> String {
        let prefix = if self.flat { "" } else { "blobs/" };
        format!("{prefix}{digest}.ccl")
    }

    // Report the cold transfer set without fetching any assets. A target-filtered
    // listing still needs the base SDK even when it belongs to a different board.
    fn downloads(&self, target: Option<&str>) -> BTreeMap<&str, J> {
        let base = &self.kit.profiles[&self.kit.base];
        self.kit
            .profiles
            .iter()
            .filter(|(_, entry)| target.is_none_or(|id| id == entry.target))
            .map(|(name, entry)| {
                let project = &self.projects[name];
                let donor = entry.base_sha256.as_ref().map(|_| base);
                let bytes =
                    project.bytes + entry.archive_bytes + donor.map_or(0, |b| b.archive_bytes);
                (
                    name.as_str(),
                    json!({
                        "project": self.blob_path(&project.sha256),
                        "base": donor.map(|b| self.blob_path(&b.archive_sha256)),
                        "sdk": self.blob_path(&entry.archive_sha256),
                        "bytes": bytes,
                    }),
                )
            })
            .collect()
    }
}

impl Command {
    pub fn run(self) -> Result<J> {
        match self {
            Self::Stage {
                kit,
                kit_sha256,
                channel,
                generation,
                output,
                flat,
            } => stage::run(&kit, &kit_sha256, &channel, generation, &output, flat),
            Self::Sign {
                index,
                index_sha256,
                key,
                output,
            } => match index_sha256 {
                Some(pin) => auth::sign_pinned(&index, &key, &output, &pin),
                None => auth::sign(&index, &key, &output),
            },
            Self::Verify {
                index,
                signature,
                public_key,
                channel,
                min_generation,
            } => {
                let bytes = state::bounded(&index, schema::MAX_INDEX_BYTES)?;
                let signature = state::bounded(&signature, 64)?;
                let index =
                    auth::verify(&bytes, &signature, &public_key, &channel, min_generation)?;
                let mut data = receipt(&index, &hash(&bytes));
                data["profile_count"] = json!(index.kit.profiles.len());
                Ok(data)
            }
            Self::List {
                config,
                offline,
                target,
            } => {
                let (mut index, pin) = Trust::load(config, offline, None)?.index(offline)?;
                let mut data = receipt(&index, &pin);
                data["downloads"] = json!(index.downloads(target.as_deref()));
                if let Some(t) = target {
                    index.kit.profiles.retain(|_, entry| entry.target == t);
                }
                data["offline"] = json!(offline);
                data["base"] = json!(index.kit.base);
                data["profile_count"] = json!(index.kit.profiles.len());
                data["profiles"] = json!(index.kit.profiles);
                Ok(data)
            }
            Self::Fetch {
                config,
                offline,
                target,
                example,
                variant,
            } => resolve(config, offline, &target, &example, variant.as_deref(), None),
        }
    }
}

pub fn create(
    root: &Path,
    output: &Path,
    config: Option<PathBuf>,
    offline: bool,
    target: &str,
    example: &str,
    variant: Option<&str>,
) -> Result<J> {
    let out = project::destination(root, output)?;
    resolve(
        config,
        offline,
        target,
        example,
        variant,
        Some((root, &out)),
    )
}

fn archive(entry: &Entry) -> Blob {
    Blob {
        sha256: entry.archive_sha256.clone(),
        bytes: entry.archive_bytes,
    }
}

fn resolve(
    config: Option<PathBuf>,
    offline: bool,
    target: &str,
    example: &str,
    variant: Option<&str>,
    install_at: Option<(&Path, &Path)>,
) -> Result<J> {
    let trust = Trust::load(config, offline, install_at.map(|(_, out)| out))?;
    let (index, pin) = trust.index(offline)?;
    let kit = &index.kit;
    let profile = kit.profile_for(target, example, variant)?;
    let entry = &kit.profiles[profile];
    let template = &index.projects[profile];
    let mut blobs = Vec::new();
    let mut total = 0;
    let mut hit = true;
    let mut fetch = |role: &str, blob: &Blob| -> Result<PathBuf> {
        let relative = index.blob_path(&blob.sha256);
        let fetched = cache::fetch(&trust.cache, &trust.source, &relative, blob, offline)?;
        total += fetched.transferred;
        hit &= fetched.hit;
        blobs.push(json!({"role":role,"sha256":blob.sha256,"bytes":blob.bytes,
             "cache_hit":fetched.hit,"transferred_bytes":fetched.transferred}));
        Ok(fetched.path)
    };
    let app = fetch("project", template)?;
    let base = (profile != kit.base)
        .then(|| fetch("base", &archive(&kit.profiles[&kit.base])))
        .transpose()?;
    let sdk = fetch("sdk", &archive(entry))?;
    let mut data = receipt(&index, &pin);
    let fields = data.as_object_mut().unwrap();
    fields.extend(obj(&json!({"offline":offline,"target":target,"example":example,"variant":variant,
        "profile":profile,"manifest_sha256":entry.manifest_sha256,"archive_sha256":entry.archive_sha256,
        "transferred_bytes":total,"cache_hit":hit,"blob_count":blobs.len(),"blobs":blobs}))?.clone());
    if let Some((root, out)) = install_at {
        let donor = base
            .map(|p| cache::base(&trust.cache, &p, kit))
            .transpose()?;
        let created = install::create(root, out, &app, &sdk, donor.as_deref(), entry, template)?;
        fields.extend(obj(&created)?.clone());
    }
    Ok(data)
}
