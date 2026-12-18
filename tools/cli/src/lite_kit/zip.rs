//! Reproducible, directly extractable ZIP of an authenticated pristine kit.
use super::{check, checked_dir, create};
use crate::{lite_bundle, util::J};
use ::zip::{write::SimpleFileOptions, CompressionMethod, DateTime, ZipArchive, ZipWriter};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{self, Read, Seek},
    path::Path,
};
use tempfile::NamedTempFile;

fn write_zip(file: &mut File, root: &Path, files: &BTreeMap<String, String>) -> Result<()> {
    let mut zip = ZipWriter::new(file);
    let cli = format!("codecraft{}", env::consts::EXE_SUFFIX);
    // Keep the authenticated order and names. Never collect a second set of
    // files from disk, inherit local permissions or copy filesystem timestamps.
    for name in files.keys() {
        let path = root.join(name);
        ensure!(path.canonicalize()? == path, "Redirected kit input: {name}");
        let input = lite_bundle::regular(&path)?;
        let size = input.metadata()?.len();
        let options = SimpleFileOptions::default()
            .last_modified_time(DateTime::default())
            .unix_permissions(if *name == cli { 0o755 } else { 0o644 });
        let options = if name.starts_with("packages/") {
            // CCL already contains a compressed Zstd frame.
            options.compression_method(CompressionMethod::Stored)
        } else {
            options.compression_method(CompressionMethod::Deflated)
        };
        zip.start_file(name, options)?;
        ensure!(
            io::copy(&mut input.take(size + 1), &mut zip)? == size,
            "Kit input changed size: {name}"
        );
    }
    zip.finish()?.sync_all()?;
    Ok(())
}

// Verify the bytes a recipient will read, including any input that changed
// between the pristine-kit check and opening its file for the ZIP writer.
fn verify_zip(file: &mut File, files: &BTreeMap<String, String>) -> Result<()> {
    let mut zip = ZipArchive::new(file)?;
    ensure!(zip.len() == files.len(), "Incomplete kit ZIP");
    for (i, (name, expected)) in files.iter().enumerate() {
        let mut entry = zip.by_index(i)?;
        ensure!(entry.name() == name, "Unexpected kit ZIP entry");
        let mut digest = Sha256::new();
        io::copy(&mut entry, &mut digest)?;
        ensure!(
            format!("{:x}", digest.finalize()) == *expected,
            "Kit ZIP digest mismatch: {name}"
        );
    }
    Ok(())
}

pub(super) fn run(kit: &Path, pin: &str, output: &Path) -> Result<J> {
    let root = checked_dir(kit.components().as_path())?;
    let output = create::destination(&root, output)?;
    let (catalog, files) = check::inventory(&root, pin)?;
    let mut stage = NamedTempFile::new_in(output.parent().context("Missing kit ZIP parent")?)?;
    let file = stage.as_file_mut();
    write_zip(file, &root, &files)?;
    verify_zip(file, &files)?;
    file.rewind()?;
    let mut digest = Sha256::new();
    let bytes = io::copy(file, &mut digest)?;
    let sha256 = format!("{:x}", digest.finalize());
    stage.persist_noclobber(&output)?;
    Ok(json!({
        "status": "passed", "output": output, "sha256": sha256, "archive_bytes": bytes,
        "kit_sha256": pin, "profile_count": catalog.profiles.len(), "files": files.len(),
        "device_verification": "not_run"
    }))
}
