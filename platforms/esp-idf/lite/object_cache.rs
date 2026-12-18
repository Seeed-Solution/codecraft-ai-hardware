//! Reuse only objects recorded by the previous successful, pinned Lite build.
//! The caller serializes builds, checks the attempt and manifest pin, and
//! publishes the new receipt only after the linked image passes validation.
use crate::{
    lite_bundle::{regular, MAX_FILE},
    util::{identity, J},
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
};
use tempfile::NamedTempFile;

struct Slot {
    path: PathBuf,
    key: String,
    previous: Option<String>,
    digest: OnceLock<String>,
}

impl Slot {
    // The directory can be replaced while a compiler subprocess is running.
    fn checked_path(&self) -> Result<&Path> {
        let dir = self
            .path
            .parent()
            .context("Missing Lite object directory")?;
        ensure!(
            dir.canonicalize()? == dir && !self.path.is_symlink(),
            "Redirected Lite object"
        );
        Ok(&self.path)
    }
}

#[derive(Default)]
pub struct Cache {
    slots: BTreeMap<String, Slot>,
    hits: AtomicUsize,
    misses: AtomicUsize,
}

// Open the source once, checking and hashing exactly the bytes copied. Never
// link directly against a mutable cache entry or write through an old inode.
fn stage(src: &Path, dest: &Path) -> Result<(NamedTempFile, String)> {
    let mut input = regular(src).context("Invalid Lite object")?;
    let size = input.metadata()?.len();
    ensure!((1..=MAX_FILE).contains(&size), "Invalid Lite object size");
    let mut out = NamedTempFile::new_in(dest.parent().context("Missing object directory")?)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut copied = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        copied += n as u64;
        ensure!(copied <= size, "Lite object grew during staging");
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    ensure!(copied == size, "Lite object changed during staging");
    Ok((out, format!("{:x}", hash.finalize())))
}

impl Cache {
    pub fn new(
        project: Option<(&Path, &J)>,
        manifest: &J,
        fixed: &str,
        files: &[(String, String)],
    ) -> Result<Self> {
        let Some((root, previous)) = project else {
            return Ok(Self::default());
        };
        let (mut sources, mut headers): (Vec<_>, Vec<_>) = files
            .iter()
            .partition(|(name, _)| name.ends_with(".c") || name.ends_with(".cpp"));
        // A single TU already has whole-image caching. Skip all extra I/O.
        if sources.len() < 2 {
            return Ok(Self::default());
        }
        sources.sort_unstable();
        headers.sort_unstable();
        let root = root.canonicalize()?;
        let state = root.join(".codecraft");
        ensure!(
            state.canonicalize()? == state,
            "Redirected Lite work directory"
        );
        let dir = state.join("lite-objects");
        if !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        ensure!(
            dir.symlink_metadata()?.is_dir() && dir.canonicalize()? == dir,
            "Redirected Lite object cache"
        );
        let eligible = previous["schema_version"] == 1
            && previous["status"] == "passed"
            && previous["backend"] == "lite"
            && ["cli", "host", "toolchain", "target", "example", "variant"]
                .iter()
                .all(|field| previous.get(field) == manifest.get(field));
        // Bind the full verified manifest (tool binaries, flags, SDK tree),
        // every header and all names. Even an added file can change __has_include.
        // Replay rejects dependencies on a sibling TU before calling save.
        let names: Vec<_> = sources.iter().map(|(name, _)| name).collect();
        let context = identity(&json!([root, identity(manifest), fixed, headers, names]));
        let mut slots = BTreeMap::new();
        for (index, (name, digest)) in sources.into_iter().enumerate() {
            let key = identity(&json!([context, name, digest]));
            let prior = &previous["objects"][name];
            let slot = Slot {
                // Bound disk use by the maximum TU count, even after renames.
                path: dir.join(format!("{index}.obj")),
                previous: prior["sha256"]
                    .as_str()
                    .filter(|_| eligible && prior["key"] == key)
                    .map(str::to_owned),
                key,
                digest: OnceLock::new(),
            };
            ensure!(
                slots.insert(name.clone(), slot).is_none(),
                "Duplicate Lite source"
            );
        }
        Ok(Self {
            slots,
            ..Self::default()
        })
    }

    pub fn restore(&self, name: &str, output: &Path) -> Result<bool> {
        if self.slots.is_empty() {
            return Ok(false);
        }
        let slot = self.slots.get(name).context("Unknown Lite object")?;
        let path = slot.checked_path()?;
        if let Some(expected) = &slot.previous {
            if path.try_exists()? {
                let (tmp, actual) = stage(path, output)?;
                ensure!(
                    actual == *expected,
                    "Cached Lite object integrity failure: {name}"
                );
                tmp.persist_noclobber(output)?;
                slot.digest
                    .set(actual)
                    .ok()
                    .context("Duplicate object restore")?;
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(true);
            }
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        Ok(false)
    }

    pub fn save(&self, name: &str, object: &Path) -> Result<()> {
        if self.slots.is_empty() {
            return Ok(());
        }
        let slot = self.slots.get(name).context("Unknown Lite object")?;
        let (tmp, digest) = stage(object, slot.checked_path()?)?;
        tmp.persist(slot.checked_path()?)?;
        slot.digest
            .set(digest)
            .ok()
            .context("Duplicate object save")
    }

    pub fn report(&self, timings: &mut J) {
        if !self.slots.is_empty() {
            timings["object_hits"] = json!(self.hits.load(Ordering::Relaxed));
            timings["object_misses"] = json!(self.misses.load(Ordering::Relaxed));
            for (name, slot) in &self.slots {
                if let Some(digest) = slot.digest.get() {
                    timings["objects"][name] = json!({"key":slot.key, "sha256":digest});
                }
            }
        }
    }
}
