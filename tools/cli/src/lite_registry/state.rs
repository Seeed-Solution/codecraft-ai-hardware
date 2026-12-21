//! A mirror may change, but the last signed generation belongs to the trust
//! identity. Serialize verification and replacement across CLI processes.
use super::{
    auth, cache,
    schema::{self, Index, MAX_INDEX_BYTES},
    transport,
};
use crate::{
    lite_index, lite_kit, lite_setup, project,
    util::{hash, identity, parse},
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::{
    env,
    io::Read,
    path::{Component, Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trust {
    schema_version: u32,
    pub source: String,
    pub cache: PathBuf,
    public_key: String,
    channel: String,
    min_generation: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    index: String,
    signature: String,
}

pub(super) fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    cache::regular(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Oversized Lite registry record");
    Ok(data)
}

// Resolve the existing prefix so a path alias cannot place the cache or an
// exported project in the local release directory.
fn resolved(path: &Path) -> Result<PathBuf> {
    let parent = path
        .ancestors()
        .find(|p| p.exists())
        .context("Missing filesystem root")?;
    Ok(parent.canonicalize()?.join(path.strip_prefix(parent)?))
}

fn separate(a: &Path, b: &Path) -> Result<()> {
    ensure!(
        !a.starts_with(b) && !b.starts_with(a),
        "Lite source, cache and output must be separate"
    );
    Ok(())
}

impl Trust {
    pub(super) fn load(config: Option<PathBuf>, offline: bool, out: Option<&Path>) -> Result<Self> {
        let path = config
            .or_else(|| env::var_os("CODECRAFT_LITE_CONFIG").map(PathBuf::from))
            .context("Supply a trusted Lite configuration or set CODECRAFT_LITE_CONFIG")?;
        let document = parse(std::str::from_utf8(&bounded(&path, 16 << 10)?)?)?;
        ensure!(
            document.is_object(),
            "Expected a Lite trust configuration object"
        );
        let mut cfg: Self = serde_json::from_value(document)?;
        ensure!(
            cfg.schema_version == 1 && cfg.min_generation > 0,
            "Invalid Lite trust version or generation"
        );
        schema::validate_channel(&cfg.channel)?;
        lite_index::verifying_key(&cfg.public_key)?;
        transport::validate_source(&cfg.source)?;
        ensure!(
            cfg.cache.is_absolute()
                && cfg.cache.parent().is_some()
                && !cfg.cache.components().any(|c| c == Component::ParentDir)
                && !cfg.cache.is_symlink(),
            "Expected an absolute private Lite cache directory"
        );
        #[cfg(windows)]
        ensure!(
            matches!(cfg.cache.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
            "Expected a local Lite cache drive"
        );
        let cache = resolved(&cfg.cache)?;
        if let Some(out) = out {
            separate(out, &cache)?;
        }
        let src = Path::new(&cfg.source);
        if src.is_absolute() {
            // A cached install must even work with a disconnected volume.
            let source = if offline {
                src.to_owned()
            } else {
                lite_kit::checked_dir(src)?
            };
            separate(&source, &cache)?;
            if let Some(out) = out {
                separate(out, &source)?;
            }
        }
        if !offline {
            for p in cache
                .ancestors()
                .take_while(|p| !p.exists())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                cache::directory(p)?;
            }
        }
        cfg.cache =
            lite_kit::checked_dir(&cfg.cache).context("Missing or invalid Lite cache directory")?;
        ensure!(cfg.cache == cache, "Lite cache location changed");
        Ok(cfg)
    }

    fn restore(&self, path: &Path) -> Result<(Index, String)> {
        let record = bounded(path, MAX_INDEX_BYTES * 2 + 1024)?;
        let document = parse(std::str::from_utf8(&record)?)?;
        ensure!(document.is_object(), "Invalid cached registry state");
        let saved: Saved = serde_json::from_value(document)?;
        let hex = saved.signature;
        ensure!(
            hex.len() == 128
                && hex
                    .as_bytes()
                    .chunks_exact(64)
                    .all(|part| std::str::from_utf8(part).is_ok_and(lite_index::valid_hex)),
            "Invalid cached registry signature"
        );
        let mut signature = [0; 64];
        for (i, byte) in signature.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)?;
        }
        let raw = saved.index.as_bytes();
        // An old cache below a newly raised floor can still be upgraded.
        let index = auth::verify(raw, &signature, &self.public_key, &self.channel, 1)?;
        Ok((index, hash(raw)))
    }

    pub(super) fn index(&self, offline: bool) -> Result<(Index, String)> {
        let id = identity(&json!([
            self.public_key,
            self.channel,
            lite_kit::host(),
            project::cli_identity()?["sha256"]
        ]));
        let parent = self.cache.join("registries");
        let dir = parent.join(id);
        for p in [&parent, &dir] {
            if offline {
                lite_kit::checked_dir(p).context("No cached Lite registry")?;
            } else {
                cache::directory(p)?;
            }
        }
        let _guard = cache::lock(&dir.join("state.lock"))?;
        let path = dir.join("state.json");
        ensure!(!path.is_symlink(), "Redirected Lite registry state");
        let previous = path
            .try_exists()?
            .then(|| self.restore(&path))
            .transpose()?;
        if offline {
            let saved = previous.context("No authenticated cached Lite registry")?;
            ensure!(
                saved.0.generation >= self.min_generation,
                "Cached Lite generation below minimum"
            );
            return Ok(saved);
        }
        let bytes = transport::read(&self.source, "index.json", MAX_INDEX_BYTES)?;
        let signature = transport::read(&self.source, "index.sig", 64)?;
        let index = auth::verify(
            &bytes,
            &signature,
            &self.public_key,
            &self.channel,
            self.min_generation,
        )?;
        let pin = hash(&bytes);
        if let Some((last, digest)) = previous {
            ensure!(
                index.generation >= last.generation,
                "Lite registry rollback detected"
            );
            if index.generation == last.generation {
                ensure!(
                    pin == digest,
                    "Conflicting Lite registry at this generation"
                );
                return Ok((index, pin));
            }
        }
        let signature: String = signature.iter().map(|b| format!("{b:02x}")).collect();
        lite_setup::publish(
            &path,
            &json!({"index":std::str::from_utf8(&bytes)?,"signature":signature}),
        )?;
        Ok((index, pin))
    }
}
