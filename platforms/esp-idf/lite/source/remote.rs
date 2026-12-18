//! An online mirror supplies data only. Use the same signature, rollback,
//! wire framing and authentication checks as the corresponding local paths.
use super::auth;
use crate::{
    lite_bundle::MAX_ARCHIVE,
    lite_index::valid_hex,
    lite_kit::checked_dir,
    lite_registry::{cache, transport},
    util::identity,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const DOWNLOADS: &str = "source-downloads-v1";

fn check_url(url: &str) -> Result<()> {
    ensure!(
        url.starts_with("https://") || url.starts_with("http://"),
        "Expected online Lite source registry"
    );
    transport::validate_source(url)
}

pub fn catalog(url: &str, public: &str, store: &Path) -> Result<Value> {
    check_url(url)?;
    let mut tmp = tempfile::Builder::new();
    tmp.prefix("lite-source-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = tmp.tempdir()?;
    let sig = transport::read(url, "index.sig", 64)?;
    ensure!(sig.len() == 64, "Invalid Lite source signature length");
    fs::write(dir.path().join("index.sig"), sig)?;
    fs::write(
        dir.path().join("index.json"),
        transport::read(url, "index.json", 32 << 20)?,
    )?;
    auth::verify(dir.path(), public, store)
}

/// Hold from the first pack plan until the verified SDK is published and
/// cleanup finishes. A waiting installer replans against the new SDK.
pub fn lock(store: &Path) -> Result<File> {
    cache::directory(store)?;
    cache::lock(&store.join("source-downloads.lock"))
}

fn verified(path: &Path, pin: &str, size: u64) -> Result<bool> {
    let file = cache::regular(path)?;
    let mut sha = Sha256::new();
    Ok(file.metadata()?.len() == size
        && io::copy(&mut file.take(size + 1), &mut sha)? == size
        && format!("{:x}", sha.finalize()) == pin)
}

fn transfer(url: &str, dir: &Path, pin: &str, size: u64) -> Result<()> {
    let dest = dir.join(format!("{pin}.zst"));
    if dest.try_exists()? {
        if verified(&dest, pin, size)? {
            return Ok(());
        }
        fs::remove_file(&dest)?;
    }
    let part = dir.join(format!("{pin}.part"));
    let mut file = cache::lock(&part)?;
    let offset = file.metadata()?.len();
    if offset > size {
        file.set_len(0)?;
    }
    if offset != size {
        if let Err(error) = transport::download_pack(url, pin, &mut file, size) {
            // Persist interrupted streams. If the server did not honor a
            // range, allow the next invocation to start from byte zero.
            if offset > 0 && file.metadata()?.len() == offset {
                file.set_len(0)?;
            }
            return Err(error);
        }
    }
    file.sync_all()?;
    drop(file);
    if !verified(&part, pin, size)? {
        fs::remove_file(&part)?;
        bail!("Downloaded Lite pack digest or size mismatch: {pin}");
    }
    tempfile::TempPath::try_from_path(part)?.persist_noclobber(dest)?;
    Ok(())
}

// Only a plan computed from an authenticated manifest can reach this helper.
// Check its missing set and wire bounds in full before the first payload GET.
fn requests(plan: &Value) -> Result<Vec<(&str, u64)>> {
    let packs = plan["packs"].as_array().context("Missing Lite pack plan")?;
    let missing = plan["missing"]
        .as_array()
        .context("Missing Lite transfer set")?;
    ensure!(
        (1..=128).contains(&packs.len()) && missing.len() <= packs.len(),
        "Invalid Lite transfer count"
    );
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    let mut bytes = 0;
    for pack in packs {
        let pin = pack["sha256"].as_str().context("Missing Lite digest")?;
        let size = pack["bytes"].as_u64().context("Missing Lite length")?;
        ensure!(
            valid_hex(pin) && seen.insert(pin) && (1..=MAX_ARCHIVE).contains(&size),
            "Invalid Lite transfer identity"
        );
        if !pack["hit"].as_bool().context("Missing Lite hit state")? {
            ensure!(
                missing.get(jobs.len()).and_then(Value::as_str) == Some(pin),
                "Inconsistent Lite transfer set"
            );
            jobs.push((pin, size));
            bytes += size;
        }
    }
    ensure!(
        bytes <= MAX_ARCHIVE
            && jobs.len() == missing.len()
            && plan["download_bytes"].as_u64() == Some(bytes),
        "Invalid Lite transfer totals"
    );
    jobs.sort_unstable_by_key(|(_, size)| std::cmp::Reverse(*size));
    Ok(jobs)
}

/// Interrupted plans share resumable staging across invocations. No private
/// project information is included in a URL, only the verified digest.
pub fn fetch(url: &str, plan: &Value, store: &Path) -> Result<PathBuf> {
    check_url(url)?;
    let jobs = requests(plan)?;
    let root = checked_dir(store)?.join(DOWNLOADS);
    cache::directory(&root)?;
    let dir = root.join(identity(&plan["missing"]));
    cache::directory(&dir)?;
    let next = AtomicUsize::new(0);
    thread::scope(|scope| -> Result<()> {
        let mut workers = Vec::new();
        for _ in 0..jobs.len().min(4) {
            workers.push(scope.spawn(|| -> Result<()> {
                while let Some(&(pin, size)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(err) = transfer(url, &dir, pin, size) {
                        next.store(jobs.len(), Ordering::Relaxed);
                        return Err(err);
                    }
                }
                Ok(())
            }));
        }
        for worker in workers {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Lite transfer worker failed"))??;
        }
        Ok(())
    })?;
    Ok(dir)
}

/// Remove only this plan's compressed payloads after packs::install succeeds.
pub fn cleanup(path: &Path) -> Result<()> {
    let dir = checked_dir(path)?;
    ensure!(
        dir.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(valid_hex)
            && dir
                .parent()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str())
                == Some(DOWNLOADS),
        "Invalid temporary Lite pack directory"
    );
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        ensure!(
            entry.file_type()?.is_file()
                && entry
                    .file_name()
                    .to_str()
                    .and_then(|n| n.strip_suffix(".zst"))
                    .is_some_and(valid_hex),
            "Unexpected temporary Lite pack entry"
        );
        fs::remove_file(entry.path())?;
    }
    fs::remove_dir(dir)?;
    Ok(())
}
