//! Only a fully checked, bound application becomes visible at the requested path.
use super::schema::Blob;
use crate::{
    lite, lite_bundle,
    lite_kit::{self, Entry},
    lite_setup, project,
    util::{identity, s, J},
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{fs, path::Path};
use tempfile::TempPath;

fn bind(
    app: &Path,
    destination: &Path,
    archive: &Path,
    base: Option<&Path>,
    entry: &Entry,
) -> Result<J> {
    let mut expected = lite_kit::check::application(app, entry)?;
    // The host filesystem may alias names with different case or spelling.
    ensure!(
        !app.join(".codecraft").try_exists()?,
        "Signed Lite project contains an existing workspace"
    );
    let plan = lite_setup::plan_checked(app, archive, &entry.archive_sha256, base, |data| {
        entry.check_plan(data)?;
        ensure!(
            data["host"] == lite_kit::host()
                && data["cli"] == expected["cli"]
                && data["cache_hit"] == false,
            "Unexpected Lite setup for the signed project"
        );
        Ok(())
    })?;
    let pin = s(&plan["plan_sha256"])?;
    lite_setup::apply(app, pin)?;
    let receipt = app.join(".codecraft/lite-install.json");
    let mut reviewed = lite_setup::reviewed(&receipt, true)?;
    ensure!(identity(&reviewed) == pin, "Lite registry setup changed");

    // Normal binding permits reviewed source edits. An initial installation
    // must match the producer's source and reference image exactly.
    let package = Path::new(".codecraft/lite-sdk").join(&entry.archive_sha256);
    let original = lite::inspect_original(app, &app.join(&package), &entry.manifest_sha256)?;
    entry.check_profile(&original)?;
    ensure!(
        original["bin_sha256"] == entry.bin_sha256,
        "Signed Lite reference BIN mismatch"
    );
    let lock = lite::bind_reviewed(app, Some((&entry.lock_sha256, &reviewed)))?;
    expected["resolved_toolchain"] = lock["resolved_toolchain"].clone();
    ensure!(
        lock == expected,
        "Lite binding changed the signed application"
    );

    // The plan was private to this transaction. Rebind only its two absolute
    // workspace paths before the atomic move. Keep the original lock pin and
    // the external archive and donor paths unchanged for future inspection.
    reviewed["project"] = json!(destination);
    reviewed["package"] = json!(destination.join(package));
    reviewed["plan_sha256"] = json!(identity(&reviewed));
    reviewed["sha256"] = json!(entry.manifest_sha256);
    lite_setup::publish(&receipt, &reviewed)?;
    Ok(lock)
}

pub(crate) fn create(
    root: &Path,
    output: &Path,
    project_archive: &Path,
    archive: &Path,
    base: Option<&Path>,
    entry: &Entry,
    template: &Blob,
) -> Result<J> {
    let out = project::destination(root, output)?;
    out.to_str().context("Expected a UTF-8 project path")?;
    // Stage missing parents too. Even a late SDK or binding failure must not
    // leave a partial project or require removing anything under a user path.
    let mut parent = out.parent().context("Missing project parent")?;
    while !parent.try_exists()? {
        parent = parent.parent().context("Missing project ancestor")?;
    }
    let relative = out.strip_prefix(parent)?;
    let first = relative
        .iter()
        .next()
        .context("Missing project directory")?;
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(parent)?;
    let app = stage.path().join(relative);
    fs::create_dir_all(app.parent().context("Missing staged project parent")?)?;
    let unpacked = lite_bundle::install(project_archive, &app, None, &template.sha256)?;
    ensure!(
        unpacked["archive_bytes"] == template.bytes,
        "Signed Lite project archive size mismatch"
    );
    let lock = bind(&app, &out, archive, base, entry)?;
    ensure!(
        project::destination(root, output)? == out,
        "Lite project destination changed during setup"
    );
    TempPath::try_from_path(stage.path().join(first))?.persist_noclobber(parent.join(first))?;
    Ok(json!({
        "path":out, "backend":"lite", "target":entry.target, "example":entry.example,
        "variant":entry.variant, "source_digest":lock["source_digest"],
        "origin_source_digest":lock["origin"]["target_source_digest"],
        "toolchain":lock["resolved_toolchain"], "device_verification":"not_run"
    }))
}
