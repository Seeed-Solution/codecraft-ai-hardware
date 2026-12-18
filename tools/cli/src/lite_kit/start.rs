//! A kit authorizes one initial Lite binding. Subsequent starts only build it.
use super::{archive, check_name, checked_dir, donor, project, Entry, Kit};
use crate::{
    lite, lite_bundle, lite_setup,
    util::{digest, hash, parse, s, J},
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{io::Read, path::Path};

impl Entry {
    // Directory IDs locate the files. Only the catalog entry identifies the
    // selected target, example and (explicitly nullable) hardware variant.
    pub(crate) fn check_profile(&self, data: &J) -> Result<()> {
        lite::check_profile(
            data,
            &json!({"target": self.target, "example": self.example, "variant": self.variant}),
        )
    }

    fn check_selection(&self, data: &J) -> Result<()> {
        self.check_profile(data)
            .context("Toolchain differs from the selected Lite kit profile")?;
        ensure!(
            data["backend"] == "lite"
                && data["status"] == "passed"
                && data["archive_sha256"] == self.archive_sha256
                && data["manifest_sha256"] == self.manifest_sha256,
            "Toolchain differs from the selected Lite kit profile"
        );
        Ok(())
    }

    /// Check only package identity. Callers must also bind the host and
    /// CLI identity shared by the catalog, and verify project provenance.
    pub(crate) fn check_package(&self, data: &J) -> Result<()> {
        self.check_selection(data)?;
        ensure!(
            data["schema_version"] == 1
                && data["tree_sha256"] == self.tree_sha256
                && data.get("base_sha256") == Some(&json!(self.base_sha256))
                && data["archive_bytes"] == self.archive_bytes
                && data["installed_bytes"] == self.installed_bytes,
            "Setup plan differs from the Lite kit catalog"
        );
        Ok(())
    }

    /// A restored application can carry a separately verified bound lock.
    pub(crate) fn check_plan_for_lock(&self, data: &J, lock: &str) -> Result<()> {
        self.check_package(data)?;
        ensure!(
            data["lock_sha256"] == lock
                && data.get("previous_install_sha256") == Some(&J::Null)
                && data.get("auth").is_none()
                && data.get("signed_index").is_none(),
            "Setup plan differs from the Lite kit catalog"
        );
        Ok(())
    }

    /// Initial setup always requires the pristine catalog lock.
    pub(crate) fn check_plan(&self, data: &J) -> Result<()> {
        self.check_plan_for_lock(data, &self.lock_sha256)
    }
}

fn check_runtime(data: &J, kit: &Kit) -> Result<()> {
    ensure!(
        data["host"] == kit.host && data["cli"]["sha256"] == kit.cli_sha256,
        "Toolchain differs from the selected Lite kit profile"
    );
    Ok(())
}

fn selection(data: &J, kit: &Kit, entry: &Entry) -> Result<()> {
    check_runtime(data, kit)?;
    entry.check_selection(data)
}

fn check_plan(data: &J, kit: &Kit, entry: &Entry) -> Result<()> {
    check_runtime(data, kit)?;
    entry.check_plan(data)
}

fn install(root: &Path, app: &Path, kit: &Kit, name: &str, entry: &Entry) -> Result<J> {
    checked_dir(&root.join("packages"))?;
    let source = archive(root, name);
    lite_bundle::regular(&source)?;
    let pending = app.join(".codecraft/lite-plan.json");
    if pending.try_exists()? {
        // Regenerate a matching interrupted plan. It may name a temporary
        // delta donor that no longer exists, or have expired since review.
        let old = lite_setup::reviewed(&pending, false)?;
        check_plan(&old, kit, entry)?;
        ensure!(
            old["project"] == json!(app)
                && old["archive"] == json!(source)
                && old["package"]
                    == json!(app.join(".codecraft/lite-sdk").join(&entry.archive_sha256)),
            "Unrelated setup plan in Lite kit application"
        );
    }
    donor::with_base(root, kit, name, |base| {
        let plan = lite_setup::plan_checked(app, &source, &entry.archive_sha256, base, |data| {
            check_plan(data, kit, entry)
        })?;
        lite_setup::apply(app, s(&plan["plan_sha256"])?)
    })
}

/// Authenticate an exact kit profile and bind its SDK without executing it.
/// A separately exported workspace must pass the same pristine lock checks.
pub(crate) fn prepare(root: &Path, kit: &Kit, name: &str, app: &Path) -> Result<(J, bool)> {
    check_name(name)?;
    let entry = kit.profiles.get(name).context("Unknown Lite kit profile")?;
    let app = checked_dir(app)?;
    // Include ignored files and cache directories in the link check before
    // any setup or build operation can write through a redirected path.
    lite_bundle::names(&app)?;
    let lock_path = app.join("codecraft.lock");
    let mut bytes = String::new();
    lite_bundle::regular(&lock_path)?.read_to_string(&mut bytes)?;
    let mut lock = parse(&bytes)?;
    entry
        .check_profile(&lock)
        .context("Lite kit lock does not match the selected profile")?;
    ensure!(
        lock["cli"]["sha256"] == kit.cli_sha256,
        "Lite kit lock CLI digest mismatch"
    );
    let selected = &lock["resolved_toolchain"];
    let fresh = selected["status"] == "not_run" && selected.get("backend").is_none();
    let receipt = app.join(".codecraft/lite-install.json");
    if fresh {
        ensure!(
            hash(bytes.as_bytes()) == entry.lock_sha256,
            "Initial Lite kit lock digest mismatch"
        );
        ensure!(lite::checked_lock(&app)? == lock, "Lite kit lock changed");
        if !receipt.try_exists()? {
            install(root, &app, kit, name, entry)?;
        }
    } else {
        selection(selected, kit, entry)?;
    }

    // The receipt preserves the original lock digest even after a reviewed
    // source-only relock. Never select an SDK from a different installation.
    let applied = lite_setup::reviewed(&receipt, true)?;
    check_plan(&applied, kit, entry)?;
    if fresh {
        let package = app.join(".codecraft/lite-sdk").join(&entry.archive_sha256);
        ensure!(
            applied["project"] == json!(app)
                && applied["archive"] == json!(archive(root, name))
                && applied["package"] == json!(package)
                && !app.join(".codecraft/lite-plan.json").try_exists()?,
            "Existing setup differs from the Lite kit"
        );
        let original = lite::inspect_original(&app, &package, &entry.manifest_sha256)?;
        entry.check_profile(&original)?;
        ensure!(
            original["bin_sha256"] == entry.bin_sha256 && digest(&lock_path)? == entry.lock_sha256,
            "Initial Lite kit lock or reference BIN mismatch"
        );
        lock = lite::bind_reviewed(&app, Some((&entry.lock_sha256, &applied)))?;
        selection(&lock["resolved_toolchain"], kit, entry)?;
    } else {
        lite::check_selection(selected, &applied)?;
    }
    Ok((lock, fresh))
}

pub(super) fn run(root: &Path, kit: &Kit, name: &str) -> Result<J> {
    check_name(name)?;
    let entry = kit.profiles.get(name).context("Unknown Lite kit profile")?;
    checked_dir(&root.join("examples"))?;
    let app = checked_dir(&project(root, name))?;
    let (lock, fresh) = prepare(root, kit, name, &app)?;
    // Use build-project's bound branch directly. A concurrent relock must
    // never redirect this offline operation to the full SDK.
    let mut result = lite::build_bound(&app, &lock)?;
    entry.check_profile(&result)?;
    entry.check_profile(&result["results"][0])?;
    ensure!(
        !fresh || result["image"]["sha256"] == entry.bin_sha256,
        "Initial Lite kit BIN mismatch"
    );
    result["profile"] = json!(name);
    Ok(result)
}
