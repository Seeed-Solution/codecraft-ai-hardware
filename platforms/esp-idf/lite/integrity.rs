//! Content inventory for a staged or installed Lite package.
//! Source-tree ignore rules do not apply to compiler or generated inputs.
use crate::lite_bundle::{names, regular, MAX_FILE, MAX_TREE};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::Path,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    thread,
};

fn fingerprint(path: &Path, buffer: &mut [u8], total: &AtomicU64) -> Result<Value> {
    let mut file = regular(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.len() <= MAX_FILE
            && total.fetch_add(meta.len(), Ordering::Relaxed) + meta.len() <= MAX_TREE,
        "Lite size limit exceeded"
    );
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;

    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    loop {
        let n = file.read(buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        ensure!(bytes <= meta.len(), "File grew during verification");
        hash.update(&buffer[..n]);
    }
    ensure!(bytes == meta.len(), "File changed during verification");
    Ok(json!({
        "sha256": format!("{:x}", hash.finalize()),
        "bytes": bytes,
        "executable": executable
    }))
}

/// The caller pins manifest.json separately. Check its type even when
/// excluding it from its own inventory. Fail on links, including the root.
pub fn tree(root: &Path) -> Result<Value> {
    let mut paths = Vec::new();
    for (path, directory) in names(root)? {
        if path.eq_ignore_ascii_case("manifest.json") {
            ensure!(
                path == "manifest.json" && !directory,
                "Invalid Lite manifest path"
            );
        } else if !directory {
            paths.push(path);
        }
    }

    // Bound both open files and buffering. Workers take another path as
    // soon as they finish, so a large driver cannot block smaller headers.
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(paths.len());
    let next = AtomicUsize::new(0);
    let total = AtomicU64::new(0);
    thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..workers {
            handles.push(thread::Builder::new().spawn_scoped(scope, || -> Result<_> {
                let mut buffer = vec![0; 128 * 1024];
                let mut records = Vec::new();
                while let Some(key) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let entry = fingerprint(&root.join(key), &mut buffer, &total)
                        .with_context(|| format!("Hash Lite file {key}"))?;
                    records.push((key.clone(), entry));
                }
                Ok(records)
            })?);
        }
        let mut files = Map::new();
        for handle in handles {
            files.extend(
                handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("Lite hash worker panicked"))??,
            );
        }
        Ok(Value::Object(files))
    })
}

/// Require the complete inventory, including file sizes and execute bits.
/// Never open paths supplied by a manifest.
pub fn verify(root: &Path, expected: &Value) -> Result<()> {
    let expected = expected.as_object().context("Invalid Lite inventory")?;
    let actual = tree(root)?;
    let actual = actual.as_object().context("Invalid Lite file tree")?;
    for (path, record) in actual {
        ensure!(
            expected.get(path) == Some(record),
            "Unexpected or changed Lite file {path}"
        );
    }
    ensure!(actual.len() == expected.len(), "Missing Lite package file");
    Ok(())
}
