//! Check a distribution before use. Never run bundled tools or install in a project.
use super::{archive, checked_dir, project, schema, Entry, Kit};
use crate::{
    lite, lite_bundle,
    util::{hash, identity, obj, parse, read, s, J},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, Read},
    path::Path,
};

type Files = BTreeMap<String, String>;

// The normal verifier skips cache paths and empty directories. Distribution
// allows only the pinned files and their ancestors, with exact case and type.
fn exact<'a>(root: &Path, files: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut paths = BTreeMap::from_iter(lite_bundle::names(root)?);
    for file in files {
        ensure!(
            paths.remove(file) == Some(false),
            "Missing Lite distribution file: {file}"
        );
        // Only ascend from a verified, canonical file name. These parent
        // directories may have been accounted for by earlier siblings.
        for (at, _) in file.match_indices('/') {
            paths.remove(&file[..at]);
        }
    }
    if let Some((name, _)) = paths.first_key_value() {
        bail!("Unexpected Lite distribution path: {name}");
    }
    Ok(())
}

/// Validate an unpacked release template before either packaging or binding.
pub(crate) fn application(app: &Path, entry: &Entry) -> Result<J> {
    let app = checked_dir(app.components().as_path())?;
    let mut bytes = Vec::new();
    lite_bundle::regular(&app.join("codecraft.lock"))?
        .take(lite_bundle::MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= lite_bundle::MAX_FILE && hash(&bytes) == entry.lock_sha256,
        "Lite kit lock digest mismatch"
    );
    let lock = parse(std::str::from_utf8(&bytes)?)?;
    entry.check_profile(&lock)?;
    entry.check_profile(&lock["origin"])?;
    ensure!(
        crate::lite_index::valid_hex(s(&lock["origin"]["target_source_digest"])?),
        "Invalid Lite project origin digest"
    );
    let toolchain = &lock["resolved_toolchain"];
    ensure!(
        toolchain["status"] == "not_run" && toolchain.get("backend").is_none(),
        "Expected a fresh Lite kit project without a selected toolchain"
    );

    // Even a relock must not silently add unrelated files to a release.
    // Validate explicit graph paths before project verification opens them.
    let generated = [
        ".gitignore",
        "AGENTS.md",
        "README.md",
        "README.zh_CN.md",
        "project.yaml",
    ];
    let graph = obj(&lock["dependency_graph"]["files"])?;
    let imported = obj(&lock["origin"]["import_graph"]["files"])?;
    let files = obj(&lock["files"])?;
    ensure!(
        generated.iter().all(|name| files.contains_key(*name))
            && graph.keys().eq(imported.keys())
            && graph.keys().all(|name| files.contains_key(name))
            && files
                .keys()
                .all(|name| graph.contains_key(name) || generated.contains(&name.as_str()))
            && !files.contains_key("codecraft.lock"),
        "Unexpected or incomplete Lite project inventory"
    );
    exact(
        &app,
        files.keys().map(String::as_str).chain(["codecraft.lock"]),
    )?;
    let mut total = bytes.len() as u64;
    for path in files.keys() {
        ensure!(
            !path
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".codecraft")),
            "Reserved Lite setup path"
        );
        let size = lite_bundle::regular(&app.join(path))?.metadata()?.len();
        ensure!(
            size <= lite_bundle::MAX_FILE && total + size <= lite_bundle::MAX_TREE,
            "Lite project size limit exceeded"
        );
        total += size;
    }
    ensure!(lite::checked_lock(&app)? == lock, "Lite kit lock changed");
    ensure!(
        read(&app.join("project.yaml"))?["skills"] == json!([]),
        "Expected a native Lite project without cloud Skills"
    );
    Ok(lock)
}

fn pinned(root: &Path, pin: &str) -> Result<(Kit, Files)> {
    let root = checked_dir(root.components().as_path())?;
    let kit = schema::load(&root, pin)?;
    checked_dir(&root.join("examples"))?;
    checked_dir(&root.join("packages"))?;
    let cli = format!("codecraft{}", env::consts::EXE_SUFFIX);
    let mut files = BTreeMap::from([
        ("kit.json".to_owned(), pin.to_owned()),
        (cli, kit.cli_sha256.clone()),
    ]);
    for (name, entry) in &kit.profiles {
        let lock = application(&project(&root, name), entry)
            .with_context(|| format!("Check Lite project {name}"))?;
        for (path, digest) in obj(&lock["files"])? {
            files.insert(format!("examples/{name}/{path}"), s(digest)?.to_owned());
        }
        files.insert(
            format!("examples/{name}/codecraft.lock"),
            entry.lock_sha256.clone(),
        );
        let archive = lite_bundle::regular(&archive(&root, name))?;
        let mut digest = Sha256::new();
        let count = io::copy(&mut archive.take(entry.archive_bytes + 1), &mut digest)?;
        ensure!(
            count == entry.archive_bytes
                && format!("{:x}", digest.finalize()) == entry.archive_sha256,
            "Lite kit archive size or digest mismatch for {name}"
        );
        files.insert(format!("packages/{name}.ccl"), entry.archive_sha256.clone());
    }
    exact(&root, files.keys().map(String::as_str))?;
    Ok((kit, files))
}

/// Registry staging runs the reconstruction check on its own final copies.
pub(crate) fn pristine(kit: &Path, pin: &str) -> Result<Kit> {
    Ok(pinned(kit, pin)?.0)
}

/// Reconstruct one SDK, then bind the receipt and the original source and
/// reference image to the entry. Return the compiler identity and logical reuse.
pub(crate) fn roundtrip(
    app: &Path,
    archive: &Path,
    base: Option<&Path>,
    unpacked: &Path,
    entry: &Entry,
) -> Result<(String, u64)> {
    let receipt = lite_bundle::install(archive, unpacked, base, &entry.archive_sha256)?;
    ensure!(
        receipt["tree_sha256"] == entry.tree_sha256
            && receipt.get("base_sha256") == Some(&json!(entry.base_sha256))
            && receipt["archive_bytes"] == entry.archive_bytes
            && receipt["installed_bytes"] == entry.installed_bytes,
        "Reconstructed Lite SDK differs from kit catalog"
    );
    let inspected = lite::inspect_original(app, unpacked, &entry.manifest_sha256)?;
    entry.check_profile(&inspected)?;
    ensure!(
        inspected["bin_sha256"] == entry.bin_sha256,
        "Lite kit reference BIN mismatch"
    );
    let toolchain = identity(&json!([
        inspected["toolchain"],
        s(&inspected["compiler_sha256"])?,
    ]));
    Ok((
        toolchain,
        receipt["reuse_bytes"]
            .as_u64()
            .context("Missing Lite reuse size")?,
    ))
}

fn reconstruct(root: &Path, kit: &Kit) -> Result<BTreeMap<String, u64>> {
    let temp = env::temp_dir().canonicalize()?;
    ensure!(
        !temp.starts_with(root),
        "Temporary directory inside Lite kit"
    );
    let mut builder = tempfile::Builder::new();
    builder.prefix("lite-check-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(temp)?;
    let donor = stage.path().join("base");
    let delta = stage.path().join("delta");
    let base = &kit.base;
    let (toolchain, bytes) = roundtrip(
        &project(root, base),
        &archive(root, base),
        None,
        &donor,
        &kit.profiles[base],
    )
    .with_context(|| format!("Check Lite kit base {base}"))?;
    let mut reuse = BTreeMap::from([(base.clone(), bytes)]);
    for (name, entry) in &kit.profiles {
        if name == base {
            continue;
        }
        let (id, bytes) = roundtrip(
            &project(root, name),
            &archive(root, name),
            Some(&donor),
            &delta,
            entry,
        )
        .with_context(|| format!("Check Lite kit delta {name}"))?;
        ensure!(
            id == toolchain,
            "Mixed kit toolchains for {base} and {name}"
        );
        reuse.insert(name.clone(), bytes);
        fs::remove_dir_all(&delta)?;
    }
    stage.close()?;
    Ok(reuse)
}

/// ZIP rechecks the pinned bytes while writing each member.
pub(super) fn inventory(kit: &Path, pin: &str) -> Result<(Kit, Files)> {
    let root = checked_dir(kit.components().as_path())?;
    let (catalog, files) = pinned(&root, pin)?;
    reconstruct(&root, &catalog)?;
    Ok((catalog, files))
}

pub(super) fn run(
    kit: &Path,
    pin: &str,
    max_archive_bytes: Option<u64>,
    max_delta_bytes: Option<u64>,
) -> Result<J> {
    let root = checked_dir(kit.components().as_path())?;
    let kit = pristine(&root, pin)?;
    for (name, entry) in &kit.profiles {
        ensure!(
            max_archive_bytes.is_none_or(|limit| entry.archive_bytes <= limit),
            "Lite kit archive {name} exceeds --max-archive-bytes"
        );
        ensure!(
            name == &kit.base || max_delta_bytes.is_none_or(|limit| entry.archive_bytes <= limit),
            "Lite kit delta {name} exceeds --max-delta-bytes"
        );
    }
    let reuse = reconstruct(&root, &kit)?;
    let mut report = serde_json::to_value(&kit)?;
    let mut targets = BTreeSet::new();
    let mut examples = BTreeSet::new();
    let mut archive_bytes = 0u64;
    let mut installed_bytes = 0u64;
    for (name, entry) in &kit.profiles {
        targets.insert(&entry.target);
        examples.insert((&entry.target, &entry.example));
        archive_bytes += entry.archive_bytes;
        installed_bytes += entry.installed_bytes;
        report["profiles"][name]["reuse_bytes"] = json!(reuse[name]);
    }
    report["status"] = json!("passed");
    report["kit_sha256"] = json!(pin);
    report["profile_count"] = json!(kit.profiles.len());
    report["target_count"] = json!(targets.len());
    report["example_count"] = json!(examples.len());
    report["archive_bytes"] = json!(archive_bytes);
    report["installed_bytes"] = json!(installed_bytes);
    report["reuse_bytes"] = json!(reuse.values().sum::<u64>());
    report["device_verification"] = json!("not_run");
    Ok(report)
}
