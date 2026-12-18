//! Local action receipts. The executor holds the workspace lease and binds its
//! verified SDK, tool identity and deterministic environment into each argv.
//! Cache hits require both the exact action key and a fresh output digest.
use crate::lite_bundle::{regular, MAX_FILE};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, Metadata},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

fn digest(value: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}

fn file_digest(path: &Path) -> Result<String> {
    let input = regular(path)?;
    let size = input.metadata()?.len();
    ensure!(size <= MAX_FILE, "Oversized Lite action input");
    let mut hasher = Sha256::new();
    let len = io::copy(&mut input.take(size + 1), &mut hasher)?;
    ensure!(len == size, "Lite action input changed while reading");
    Ok(format!("{:x}", hasher.finalize()))
}

// Metadata detects concurrent edits inside a build. Between invocations the
// only source of content identity is the digest, even for same-size edits.
#[cfg(unix)]
fn stamp(meta: &Metadata) -> (u64, u64, i64, i64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
}

#[cfg(not(unix))]
fn stamp(meta: &Metadata) -> (u64, Option<std::time::SystemTime>) {
    (meta.len(), meta.modified().ok())
}

pub struct Headers {
    sdk: PathBuf,
    names: String,
    entries: BTreeMap<PathBuf, (Metadata, Option<String>)>,
}

/// Snapshot once across parallel translation units. Track all visible names
/// for shadowing but read only supported source files and headers.
pub fn headers(dirs: &[PathBuf], sdk: &Path) -> Result<Headers> {
    ensure!(
        sdk.canonicalize()? == sdk && sdk.is_dir(),
        "Invalid SDK path"
    );
    let mut entries = BTreeMap::new();
    for root in dirs {
        ensure!(
            root.canonicalize()? == *root && root.is_dir(),
            "Invalid local include root"
        );
        for entry in WalkDir::new(root)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| !super::frontend::ignored(&e.file_name().to_string_lossy()))
        {
            let entry = entry?;
            let path = entry.into_path();
            if entries.contains_key(&path) {
                continue;
            }
            let meta = path.symlink_metadata()?;
            ensure!(
                meta.is_file() || meta.is_dir(),
                "Unsupported local include entry"
            );
            let hash = (meta.is_file() && super::frontend::source_input(&path))
                .then(|| file_digest(&path))
                .transpose()?;
            entries.insert(path, (meta, hash));
        }
    }
    let names = digest(
        entries
            .iter()
            .map(|(path, (meta, _))| (path, meta.is_file()))
            .collect::<Vec<_>>(),
    )?;
    Ok(Headers {
        sdk: sdk.to_owned(),
        names,
        entries,
    })
}

fn unchanged(path: &Path, before: &Metadata) -> Result<()> {
    let after = path.symlink_metadata()?;
    ensure!(
        after.file_type() == before.file_type() && stamp(&after) == stamp(before),
        "Local source tree changed during Lite build: {}",
        path.display()
    );
    Ok(())
}

pub fn verify(headers: &Headers) -> Result<()> {
    for (path, (meta, _)) in &headers.entries {
        unchanged(path, meta)?;
    }
    Ok(())
}

// GCC -MD -MT cache emits a single make rule. Decode escaped spaces, hashes,
// dollars and line continuations without evaluating make syntax.
fn dependencies(text: &str) -> Option<Vec<PathBuf>> {
    let line = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut chars = line.trim().strip_prefix("cache:")?.chars();
    let mut paths = Vec::new();
    let mut token = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' => {
                if !token.is_empty() {
                    paths.push(PathBuf::from(std::mem::take(&mut token)));
                }
            }
            '\\' => match chars.next()? {
                escaped @ (' ' | '\t' | '#' | '\\' | ':') => token.push(escaped),
                _ => return None,
            },
            '$' if chars.next()? == '$' => token.push('$'),
            '$' | '#' | '\0' | '\r' | '\n' => return None,
            _ => token.push(ch),
        }
    }
    if !token.is_empty() {
        paths.push(PathBuf::from(token));
    }
    Some(paths)
}

fn bounded(path: &Path, max: u64) -> Result<Option<String>> {
    if !present(path)? {
        return Ok(None);
    }
    let mut data = Vec::new();
    regular(path)?.take(max + 1).read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Ok(None);
    }
    Ok(String::from_utf8(data).ok())
}

/// Call once to probe and again after GCC writes a fresh depfile. An empty
/// key forces a miss and can never be recorded as a successful action.
pub fn compile_key(
    argv: &[String],
    source: &Path,
    headers: &Headers,
    depfile: &Path,
    cwd: &Path,
) -> Result<String> {
    let Some(text) = bounded(depfile, 4 << 20)? else {
        return Ok(String::new());
    };
    let Some(paths) = dependencies(&text) else {
        return Ok(String::new());
    };
    let mut found = false;
    let mut local = Vec::new();
    for dependency in paths {
        let mut path = cwd.join(dependency);
        if path.components().any(|c| c == Component::ParentDir) {
            let Ok(resolved) = path.canonicalize() else {
                return Ok(String::new());
            };
            path = resolved;
        }
        found |= path == source;
        // The installer verified all SDK files, directories and membership.
        // The signed SDK identity is part of argv for every action.
        if path.starts_with(&headers.sdk) {
            continue;
        }
        let Some((meta, Some(hash))) = headers.entries.get(&path) else {
            return Ok(String::new());
        };
        unchanged(&path, meta)?;
        local.push((path, hash));
    }
    if !found {
        return Ok(String::new());
    }
    digest((
        "source-compile-v1",
        argv,
        cwd,
        source,
        &headers.names,
        text,
        local,
    ))
}

/// Inputs are ordered. Archive members, repeated libraries and group options
/// affect the result, even when their sets of file contents are identical.
pub fn key(argv: &[String], inputs: &[PathBuf]) -> Result<String> {
    let hashes: Result<Vec<_>> = inputs.iter().map(|path| file_digest(path)).collect();
    digest(("source-action-v1", argv, inputs, hashes?))
}

fn present(path: &Path) -> Result<bool> {
    let parent = path.parent().context("Missing Lite action directory")?;
    ensure!(
        parent.canonicalize()? == parent,
        "Redirected action directory"
    );
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "Expected a regular Lite action file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(meta.nlink() == 1, "Linked Lite action file");
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn receipt(dst: &Path) -> PathBuf {
    let mut name = dst.as_os_str().to_owned();
    name.push(".action");
    PathBuf::from(name)
}

pub fn hit(dst: &Path, key: &str) -> Result<bool> {
    if !present(dst)? || key.is_empty() {
        return Ok(false);
    }
    let Some(proof) = bounded(&receipt(dst), 130)? else {
        return Ok(false);
    };
    if let Some((saved, expected)) = proof.split_once('\n') {
        return Ok(saved == key && expected == file_digest(dst)?);
    }
    Ok(false)
}

pub fn record(dst: &Path, key: &str) -> Result<()> {
    ensure!(
        !key.is_empty(),
        "Missing or unsupported GCC dependency closure for {}",
        dst.display()
    );
    ensure!(present(dst)?, "Missing Lite action output");
    let proof = receipt(dst);
    present(&proof)?;
    let mut temp = NamedTempFile::new_in(dst.parent().context("Missing output directory")?)?;
    write!(temp, "{key}\n{}", file_digest(dst)?)?;
    temp.persist(proof)?;
    Ok(())
}
