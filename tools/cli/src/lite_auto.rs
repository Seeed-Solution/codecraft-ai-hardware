//! Offline setup chooses exactly the application lock's profile. A pinned kit
//! can bind a pristine export or restore an existing selection, never switch it.
//! Signed registry acquisition stays explicit in `new --backend lite`.
use crate::{
    lite, lite_bundle, lite_kit, lite_setup,
    util::{digest, s, J},
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{path::Path, time::Instant};

/// A source checkout carries the bound lock, but excludes .codecraft/. Restore
/// just that SDK using its original archive and manifest identities. Never
/// replace an existing installation, repair corruption or relock user edits.
fn restore(root: &Path, app: &Path, kit: &lite_kit::Kit, name: &str, lock: &J) -> Result<()> {
    let entry = &kit.profiles[name];
    let toolchain = &lock["resolved_toolchain"];
    let source = lite_kit::archive(root, name);
    lite_kit::checked_dir(&root.join("packages"))?;
    lite_bundle::regular(&source)?;
    ensure!(
        !app.join(".codecraft/lite-plan.json").try_exists()?,
        "Pending setup already exists. Review it before restoring the Lite SDK."
    );
    // The producer pins the initial template. A reviewed checkout has its own
    // source digest and a bound toolchain. Require this exact lock throughout
    // the setup transaction and check all the original SDK pins independently.
    let current = digest(&app.join("codecraft.lock"))?;
    ensure!(lite::checked_lock(app)? == *lock, "Lite lock changed");
    lite_kit::donor::with_base(root, kit, name, |base| {
        let plan = lite_setup::plan_checked(app, &source, &entry.archive_sha256, base, |data| {
            entry.check_plan_for_lock(data, &current)?;
            lite::check_selection(toolchain, data)?;
            ensure!(
                data["host"] == kit.host
                    && data["cli"] == lock["cli"]
                    && data["cache_hit"] == false,
                "Restored SDK differs from locked selection"
            );
            Ok(())
        })?;
        lite_setup::apply(app, s(&plan["plan_sha256"])?)
    })?;
    Ok(())
}

pub fn setup(root: &Path, kit: Option<&Path>, sha256: Option<&str>) -> Result<J> {
    let timer = Instant::now();
    ensure!(
        kit.is_some() == sha256.is_some(),
        "Use --kit and --sha256 together"
    );
    let app = lite_kit::checked_dir(root.components().as_path())?;
    lite_bundle::regular(&app.join("project.yaml")).context("Expected a CodeCraft application")?;
    lite_bundle::regular(&app.join("codecraft.lock")).context("Expected a locked application")?;
    let state = app.join(".codecraft");
    if state.is_symlink() || state.try_exists()? {
        ensure!(
            lite_kit::checked_dir(&state)? == state,
            "Redirected Lite workspace"
        );
    }
    let mut lock = lite::checked_lock(&app)?;
    let selected = &lock["resolved_toolchain"];
    let fresh = selected["status"] == "not_run" && selected.get("backend").is_none();
    ensure!(
        fresh || (selected["backend"] == "lite" && selected["status"] == "passed"),
        "Automatic Lite setup cannot switch a Full or failed toolchain. Check the existing selection with codecraft doctor."
    );
    let receipt = state.join("lite-install.json");
    // A pristine lock can also mean setup stopped after writing its receipt
    // and before binding. Count the work of this invocation only.
    let had_receipt = receipt.try_exists()?;
    let mut restored = false;
    let pinned = if let (Some(path), Some(pin)) = (kit, sha256) {
        let dir = lite_kit::checked_dir(path.components().as_path())?;
        let catalog = lite_kit::schema::load(&dir, pin)?;
        let name = catalog.profile_for(
            s(&lock["target"])?,
            s(&lock["example"])?,
            lite::variant(&lock)?,
        )?;
        let entry = &catalog.profiles[name];
        if fresh {
            // Reuse all kit-start preconditions, including recovery from an
            // interrupted first install, without running the compiler.
            lock = lite_kit::start::prepare(&dir, &catalog, name, &app)?.0;
        } else {
            entry.check_profile(selected)?;
            ensure!(
                selected["manifest_sha256"] == entry.manifest_sha256
                    && selected["archive_sha256"] == entry.archive_sha256
                    && selected["host"] == catalog.host
                    && selected["cli"] == lock["cli"],
                "Pinned kit differs from the selected Lite toolchain"
            );
            lite_bundle::names(&app)?;
            if !receipt.try_exists()?
                && !lite::installed_path(&app, &entry.archive_sha256)?.try_exists()?
            {
                restore(&dir, &app, &catalog, name, &lock)?;
                restored = true;
            }
        }
        Some((name.to_owned(), entry.clone()))
    } else {
        ensure!(
            !fresh,
            "No toolchain selected. Use --kit <directory> --sha256 <trusted kit.json digest> with a pristine kit project, or create one from a signed registry with codecraft new --backend lite."
        );
        None
    };
    // Validate the current tree even on a warm setup. A receipt by itself is
    // not evidence that the compiler or the locked project is still intact.
    let tc = &lock["resolved_toolchain"];
    let package = lite::installed_path(&app, s(&tc["archive_sha256"])?)?;
    let pin = s(&tc["manifest_sha256"])?;
    let applied = lite_setup::reviewed(&receipt, true).context(
        "Missing or invalid Lite receipt. For a fresh checkout supply --kit and --sha256.",
    )?;
    ensure!(
        applied["schema_version"] == 1
            && applied["project"] == json!(app)
            && applied["package"] == json!(package)
            && package.canonicalize()? == package
            && receipt.canonicalize()? == receipt,
        "Invalid or redirected Lite installation"
    );
    lite::check_selection(tc, &applied)?;
    if let Some((_, entry)) = &pinned {
        entry.check_package(&applied)?;
    }
    let mut inspected = lite::inspect(&app, &package, pin)?;
    inspected["archive_sha256"] = tc["archive_sha256"].clone();
    ensure!(
        inspected == *tc && lite::checked_lock(&app)? == lock,
        "Lite selection changed during setup"
    );
    let hit = had_receipt || applied["cache_hit"] == true;
    let installed = applied["installed_bytes"]
        .as_u64()
        .context("Missing installed size")?;
    let mut out = json!({
        "schema_version": 1, "operation": "setup", "status": "passed", "backend": "lite",
        "project": app, "target": lock["target"], "example": lock["example"], "variant": lock["variant"],
        "profile": pinned.map(|(name, _)| name), "host": tc["host"], "source_digest": lock["source_digest"],
        "manifest_sha256": pin, "archive_sha256": tc["archive_sha256"], "archive_bytes": applied["archive_bytes"],
        "download_bytes": 0, "installed_bytes": installed, "cache_hit": hit,
        "additional_bytes": if hit { 0 } else { installed }, "restored": restored,
        "timings_ms": {"total":timer.elapsed().as_millis()}, "device_verification": "not_run"
    });
    if !hit {
        if let Some(store) = crate::lite_store::telemetry(&app, pin) {
            out["store"] = store;
        }
    }
    Ok(out)
}
