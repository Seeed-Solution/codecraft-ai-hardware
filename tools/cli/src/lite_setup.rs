//! Both offline phases verify a private unpack without running its tools.
//! Only apply publishes the tree or selects an existing verified installation.
use crate::{firmware, lite, lite_auth, lite_bundle, lite_store, util::*};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::{NamedTempFile, TempPath};

const TTL_MS: u64 = 60 * 60 * 1000;
const PLAN: &str = ".codecraft/lite-plan.json";
const RECEIPT: &str = ".codecraft/lite-install.json";

enum Trust<'a> {
    Pin(&'a str),
    Signed(lite_auth::Auth, J),
}

fn now() -> Result<u64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH)?;
    Ok(elapsed.as_millis().try_into()?)
}

fn workspace(root: &Path) -> Result<(PathBuf, firmware::Guard)> {
    let root = absolute(root)?;
    lite_bundle::regular(&root.join("project.yaml"))?;
    lite_bundle::regular(&root.join("codecraft.lock"))?;
    for dir in [
        ".codecraft",
        ".codecraft/firmware",
        ".codecraft/firmware/locks",
        ".codecraft/lite-sdk",
    ] {
        let path = root.join(dir);
        ensure!(
            !path.is_symlink()
                && (!path.try_exists()? || (path.is_dir() && path.canonicalize()? == path)),
            "Redirected setup directory: {dir}"
        );
    }
    let lock = read(&root.join("codecraft.lock"))?;
    let guard = firmware::guard(&root, s(&lock["target"])?)?;
    Ok((root, guard))
}

pub(crate) fn publish(path: &Path, value: &J) -> Result<()> {
    ensure!(!path.is_symlink(), "Redirected Lite record");
    let mut stage = NamedTempFile::new_in(path.parent().context("Invalid Lite record path")?)?;
    serde_json::to_writer_pretty(stage.as_file_mut(), value)?;
    stage.as_file().sync_all()?;
    stage.persist(path)?;
    Ok(())
}

pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(!path.is_symlink(), "Symlinked setup input");
    let path = path.canonicalize()?;
    path.to_str().context("Expected UTF-8 setup path")?;
    Ok(path)
}

pub(crate) fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    lite_bundle::regular(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Oversized setup record");
    Ok(bytes)
}

/// Recover the exact reviewed fields from either a pending plan or an applied
/// receipt. Both manual binding and kit start must check the same record.
pub(crate) fn reviewed(path: &Path, applied: bool) -> Result<J> {
    let mut data = parse(std::str::from_utf8(&bounded(path, 1 << 20)?)?)?;
    let fields = data.as_object_mut().context("Invalid Lite setup record")?;
    let pin = fields.remove("plan_sha256");
    if applied {
        let sha = fields
            .remove("sha256")
            .context("Missing Lite receipt digest")?;
        ensure!(
            sha.is_string() && fields.get("manifest_sha256") == Some(&sha),
            "Invalid Lite setup receipt"
        );
    }
    ensure!(
        pin == Some(json!(identity(&data))),
        "Lite installation differs from the reviewed setup plan"
    );
    Ok(data)
}

fn tree_size(dir: &Path) -> Result<u64> {
    let mut size = 0u64;
    for (name, directory) in lite_bundle::names(dir)? {
        if !directory {
            let len = dir.join(name).metadata()?.len();
            size = size.checked_add(len).context("Base size overflow")?;
        }
    }
    ensure!(size <= lite_bundle::MAX_TREE, "Oversized Lite base");
    Ok(size)
}

fn evaluate(
    root: &Path,
    archive: &Path,
    trust: Trust<'_>,
    base: Option<&Path>,
    issued: u64,
    stage: &Path,
) -> Result<J> {
    let lock = digest(&root.join("codecraft.lock"))?;
    let receipt = root.join(RECEIPT);
    let prior = receipt
        .try_exists()?
        .then(|| bounded(&receipt, 1 << 20))
        .transpose()?;
    let archive = absolute(archive)?;
    let base = base.map(absolute).transpose()?;
    let reserved = |path: &Path| {
        path == root.join(PLAN) || path == receipt || path == root.join(lite_store::RECORD)
    };
    ensure!(!reserved(&archive), "Reserved setup path");
    let pin = match &trust {
        Trust::Pin(pin) => *pin,
        Trust::Signed(auth, index) => {
            ensure!(
                !reserved(&auth.index) && !reserved(&auth.signature),
                "Reserved setup path"
            );
            s(&index["sha256"])?
        }
    };
    let bundle = lite_bundle::install(&archive, stage, base.as_deref(), pin)?;
    // install has already checked that pin is a lowercase SHA-256 digest.
    let package = root.join(".codecraft/lite-sdk").join(pin);
    ensure!(
        base.as_ref().is_none_or(|b| !package.starts_with(b)),
        "Installation inside delta base"
    );
    // For signed releases the adapter must authenticate the exact manifest
    // bytes before interpreting the target, example or variant.
    let sha256 = match &trust {
        Trust::Pin(_) => hash(&bounded(&stage.join("manifest.json"), 16 << 20)?),
        Trust::Signed(_, index) => lite_auth::manifest_pin(index)?.to_owned(),
    };
    let mut data = lite::inspect(root, stage, &sha256)
        .context("Inspect Lite package against manifest_sha256")?;
    let hit = package.try_exists()?;
    ensure!(!package.is_symlink(), "Redirected package");
    if hit {
        ensure!(
            package.canonicalize()? == package
                && lite_bundle::names(stage)? == lite_bundle::names(&package)?
                && lite::inspect(root, &package, &sha256)? == data,
            "Invalid cached package"
        );
    }
    let bytes = |key: &str| bundle[key].as_u64().context("Missing bundle size");
    let installed = bytes("installed_bytes")?;
    let local = bytes("archive_bytes")?;
    let cached = if hit { installed } else { 0 };
    let donor = base.as_deref().map(tree_size).transpose()?.unwrap_or(0);
    // Logical file bytes touched by setup. Filesystem allocation, a previously
    // installed CLI and unrelated workspace files are outside this estimate.
    let peak = local + installed + cached + donor;
    let details = json!({
        "schema_version":1,"project":root,"lock_sha256":lock,"package":package,
        "previous_install_sha256":prior.as_deref().map(hash),
        "archive":archive,"archive_sha256":pin,"base":base,"base_sha256":bundle["base_sha256"],
        "tree_sha256":bundle["tree_sha256"],"cache_hit":hit,"cached_bytes":cached,
        "download_bytes":0,"archive_bytes":local,"base_bytes":donor,"installed_bytes":installed,
        "staging_bytes":installed,"additional_bytes":installed-cached,"peak_bytes":peak,
        "within_archive_target":local<=150_000_000,"within_installed_target":installed<=750<<20,
        "issued_at_ms":issued,"expires_at_ms":issued.checked_add(TTL_MS).context("Invalid plan time")?,
        "device_verification":"not_run"
    });
    ensure!(
        digest(&root.join("codecraft.lock"))? == lock,
        "Lock changed during setup"
    );
    data.as_object_mut()
        .context("Expected inspection record")?
        .extend(obj(&details)?.clone());
    if let Trust::Signed(auth, index) = trust {
        lite_auth::check(&index, &data)?;
        data["auth"] = serde_json::to_value(auth)?;
        data["signed_index"] = index;
    }
    Ok(data)
}

pub fn plan(root: &Path, archive: &Path, sha256: &str, base: Option<&Path>) -> Result<J> {
    plan_checked(root, archive, sha256, base, |_| Ok(()))
}

pub(crate) fn plan_checked(
    root: &Path,
    archive: &Path,
    sha256: &str,
    base: Option<&Path>,
    check: impl FnOnce(&J) -> Result<()>,
) -> Result<J> {
    plan_with(root, archive, Trust::Pin(sha256), base, check)
}

pub fn plan_signed(
    root: &Path,
    archive: &Path,
    base: Option<&Path>,
    auth: &lite_auth::Auth,
) -> Result<J> {
    let (auth, index) = lite_auth::authenticate(auth)?;
    plan_with(root, archive, Trust::Signed(auth, index), base, |_| Ok(()))
}

fn plan_with(
    root: &Path,
    archive: &Path,
    trust: Trust<'_>,
    base: Option<&Path>,
    check: impl FnOnce(&J) -> Result<()>,
) -> Result<J> {
    let (root, _guard) = workspace(root)?;
    let temp = tempfile::tempdir_in(root.join(".codecraft"))?;
    let stage = temp.path().join("package");
    let mut data = evaluate(&root, archive, trust, base, now()?, &stage)?;
    temp.close()?;
    // Validate a kit's pinned selection before replacing any pending plan.
    check(&data)?;
    data["plan_sha256"] = json!(identity(&data));
    publish(&root.join(PLAN), &data)?;
    Ok(data)
}

pub fn apply(root: &Path, plan_sha256: &str) -> Result<J> {
    let (root, _guard) = workspace(root)?;
    let path = root.join(PLAN);
    let mut data = reviewed(&path, false)?;
    ensure!(
        identity(&data) == plan_sha256 && data["project"] == json!(root),
        "Setup plan digest or project mismatch"
    );
    let issued = data["issued_at_ms"].as_u64().context("Missing plan time")?;
    let expires = issued.checked_add(TTL_MS).context("Invalid plan time")?;
    ensure!(
        (issued..expires).contains(&now()?),
        "Expired or future setup plan"
    );
    // Authenticate the original selection again before unpacking, even on a cache hit.
    let trust = match (data.get("auth"), data.get("signed_index")) {
        (None, None) => Trust::Pin(s(&data["archive_sha256"])?),
        (Some(auth), Some(reviewed)) => {
            let (auth, index) = lite_auth::authenticate(&serde_json::from_value(auth.clone())?)?;
            ensure!(&index == reviewed, "Signed Lite index changed");
            Trust::Signed(auth, index)
        }
        _ => anyhow::bail!("Incomplete signed setup plan"),
    };
    let temp = tempfile::tempdir_in(root.join(".codecraft"))?;
    let stage = temp.path().join("package");
    let base = data["base"].as_str().map(Path::new);
    let archive = Path::new(s(&data["archive"])?);
    let current = evaluate(&root, archive, trust, base, issued, &stage)?;
    ensure!(
        current == data && now()? < expires,
        "Setup inputs changed or plan expired"
    );
    if data["cache_hit"] == false {
        // Deduplicate only after both trust checks. Reusing a workspace cache
        // above never requires the store and never modifies existing files.
        let record = root.join(lite_store::RECORD);
        ensure!(
            !record.is_symlink() && (!record.try_exists()? || record.is_file()),
            "Invalid Lite store record"
        );
        let stats = lite_store::share(&root, &stage, s(&data["manifest_sha256"])?, base)
            .context("Lite sharing failed. Choose a private absolute CODECRAFT_LITE_STORE directory or set CODECRAFT_LITE_STORE='' to disable sharing")?;
        let package = Path::new(s(&data["package"])?);
        fs::create_dir_all(root.join(".codecraft/lite-sdk"))?;
        TempPath::try_from_path(stage)?.persist_noclobber(package)?;
        publish(&record, &stats)?;
    }
    // Consume the reviewed plan before switching the active receipt. A write
    // failure leaves any previous selection intact and the verified SDK reusable.
    fs::remove_file(path)?;
    data["plan_sha256"] = json!(plan_sha256);
    data["sha256"] = data["manifest_sha256"].clone();
    publish(&root.join(RECEIPT), &data)?;
    Ok(data)
}
