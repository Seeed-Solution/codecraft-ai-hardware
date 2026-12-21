//! Source-bound firmware receipts and immutable release orchestration.
use crate::{catalog::Catalog, lite, platform, project, util::*};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(crate) struct Guard(PathBuf);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}
pub(crate) fn guard(root: &Path, id: &str) -> Result<Guard> {
    let mut path = root.canonicalize()?;
    for part in [".codecraft", "firmware", "locks"] {
        path.push(part);
        ensure!(!path.is_symlink(), "Redirected firmware state directory");
        fs::create_dir_all(&path)?;
        ensure!(
            path.canonicalize()? == path,
            "Redirected firmware state directory"
        );
    }
    path.push(identity(&json!(id)));
    fs::create_dir(&path).context("Another firmware operation is active; inspect the lock before recovering an interrupted operation")?;
    Ok(Guard(path))
}
fn receipt_path(root: &Path, tid: &str, example: &str, variant: Option<&str>) -> PathBuf {
    root.join(".codecraft/firmware/receipts").join(format!(
        "{}.json",
        identity(&json!([tid, example, variant]))
    ))
}
pub fn selection(t: &J) -> Result<Vec<(String, Option<String>)>> {
    let variants: Vec<_> = if obj(&t["variants"])?.is_empty() {
        vec![None]
    } else {
        obj(&t["variants"])?.keys().cloned().map(Some).collect()
    };
    Ok(strings(&t["examples"])?
        .into_iter()
        .flat_map(|e| variants.iter().cloned().map(move |v| (e.clone(), v)))
        .collect())
}
fn source(c: &Catalog, t: &J) -> Result<J> {
    let lock = c.root.join("codecraft.lock");
    if lock.exists() {
        ensure!(
            project::verify(&c.root)?["status"] == "passed",
            "Project source differs from lock"
        );
    }
    Ok(
        json!({"source_digest":c.graph(t)?.fingerprint(),"attempt":if c.root.join(".codecraft/build-attempt.json").exists(){Some(digest(&c.root.join(".codecraft/build-attempt.json"))?)}else{None},"lock_sha256":if lock.exists(){Some(digest(&lock)?)}else{None},"cli":project::cli_identity()?}),
    )
}
pub fn build(c: &Catalog, t: &J) -> Result<Vec<J>> {
    build_with_toolchain(c, t, None)
}
pub(crate) fn build_with_toolchain(c: &Catalog, t: &J, preflight: Option<&J>) -> Result<Vec<J>> {
    let tid = s(&t["id"])?;
    let _guard = guard(&c.root, tid)?;
    let cases = selection(t)?;
    let enabled =
        c.platforms[s(&t["platform"])?]["operations"]["firmware-plan"]["supported"] == true;
    if enabled {
        for (ex, v) in &cases {
            write(
                &receipt_path(&c.root, tid, ex, v.as_deref()),
                &json!({"schema_version":2,"status":"not_run","reason":"A new build was requested; no completed firmware receipt exists"}),
            )?;
        }
    }
    let before = source(c, t)?;
    let case_sources = cases
        .iter()
        .map(|(ex, variant)| source(c, &c.selected(tid, Some(ex), variant.as_deref())?))
        .collect::<Result<Vec<_>>>()?;
    let adapter = platform::adapter(s(&t["platform"])?)?;
    let tools = match preflight {
        Some(locked) => locked.clone(),
        None => adapter.probe(&c.root, t)?,
    };
    let mut rows = adapter.build_probed(&c.root, t, &tools)?;
    ensure!(
        source(c, t)? == before,
        "Source/lock/CLI changed during build"
    );
    ensure!(
        adapter.probe(&c.root, t)? == tools,
        "Toolchain changed during build"
    );
    if enabled {
        for ((ex, v), case_source) in cases.into_iter().zip(case_sources) {
            let name = format!(
                "{tid}/{ex}{}",
                v.as_ref().map(|v| format!("/{v}")).unwrap_or_default()
            );
            let row = rows
                .iter_mut()
                .find(|r| r["name"] == name)
                .context("Missing build result")?;
            let mut record = json!({"schema_version":2,"kind":"firmware-build","target":tid,"example":ex,"variant":v,"status":row["status"],"reason":row["reason"],"source":case_source,"toolchain":tools});
            if row["status"] == "passed" {
                match adapter.image_layout(
                    &c.root,
                    t,
                    &c.devices[s(&t["device"])?],
                    &ex,
                    v.as_deref(),
                ) {
                    Ok(layout) => record["layout"] = layout,
                    Err(e) => {
                        record["status"] = json!("failed");
                        record["reason"] =
                            json!(format!("Firmware input validation failed: {e:#}"));
                        row["status"] = record["status"].clone();
                        row["reason"] = record["reason"].clone();
                    }
                }
            }
            write(&receipt_path(&c.root, tid, &ex, v.as_deref()), &record)?;
        }
    }
    Ok(rows)
}
fn choose(
    root: &Path,
    tid: Option<&str>,
    example: Option<&str>,
    variant: Option<&str>,
) -> Result<(Catalog, J, String, Option<String>)> {
    let c = Catalog::load(root)?;
    let (tid, example, variant) = if root.join("project.yaml").is_file() {
        let p = read(&root.join("project.yaml"))?;
        ensure!(
            tid.is_none_or(|v| p["target"] == v)
                && example.is_none_or(|v| p["example"] == v)
                && variant.is_none_or(|v| p["variant"] == v),
            "Firmware selection differs from project"
        );
        (
            s(&p["target"])?.to_owned(),
            s(&p["example"])?.to_owned(),
            p["variant"].as_str().map(str::to_owned),
        )
    } else {
        (
            tid.context("Firmware requires --target or --project")?
                .into(),
            example.context("Firmware requires --example")?.into(),
            variant.map(str::to_owned),
        )
    };
    let t = c.selected(&tid, Some(&example), variant.as_deref())?;
    let selected = t["selected_variant"].as_str().map(str::to_owned);
    Ok((c, t, example, selected))
}
pub(crate) fn check(c: &Catalog, t: &J, example: &str, variant: Option<&str>) -> Result<J> {
    check_support(t)?;
    check_full(c, t, example, variant)
}
fn check_support(t: &J) -> Result<()> {
    if !t["firmware"]["formats"]
        .as_array()
        .is_some_and(|v| v.contains(&json!("bin")))
    {
        return Err(unsupported("Factory BIN is not supported for this Target"));
    }
    Ok(())
}
fn check_full(c: &Catalog, t: &J, example: &str, variant: Option<&str>) -> Result<J> {
    let path = receipt_path(&c.root, s(&t["id"])?, example, variant);
    if !path.exists() {
        return Err(Unavailable(
            "not_run",
            "Build the selected example/variant before planning firmware".into(),
        )
        .into());
    }
    let r = read(&path)?;
    if r["status"] == "not_run" {
        return Err(Unavailable(
            "not_run",
            "The latest build attempt has no successful firmware output".into(),
        )
        .into());
    }
    ensure!(
        r["schema_version"] == 2 && r["kind"] == "firmware-build" && r["status"] == "passed",
        "No current passing firmware build receipt"
    );
    ensure!(
        r["target"] == t["id"] && r["example"] == example && r["variant"] == json!(variant),
        "Receipt selection mismatch"
    );
    // Every receipt binds its own example/variant graph, regardless of whether
    // the command built one case, a variant, or the complete Target.
    let identity = source(c, t)?;
    ensure!(
        r["source"] == identity,
        "Firmware source/lock/CLI is stale; rebuild"
    );
    let adapter = platform::adapter(s(&t["platform"])?)?;
    ensure!(
        adapter.probe(&c.root, t)? == r["toolchain"],
        "Firmware toolchain changed"
    );
    ensure!(
        adapter.image_layout(&c.root, t, &c.devices[s(&t["device"])?], example, variant)?
            == r["layout"],
        "Firmware inputs changed; rebuild"
    );
    Ok(r)
}
// Keep the Full receipt check used by Lite capture separate. An installed Lite
// project may only release the current bound build, never an older Full build
// or an ad-hoc invocation using an arbitrary package.
fn current(c: &Catalog, t: &J, ex: &str, variant: Option<&str>) -> Result<J> {
    check_support(t)?;
    let root = &c.root;
    if !root.join("project.yaml").is_file()
        || read(&root.join("codecraft.lock"))?["resolved_toolchain"]["backend"] != "lite"
    {
        return check_full(c, t, ex, variant);
    }
    let lock = lite::checked_lock(root)?;
    ensure!(
        lock["target"] == t["id"]
            && lock["example"] == ex
            && lock.get("variant") == Some(&json!(variant)),
        "Lite firmware selection changed"
    );
    let (package, receipt) = lite::firmware_inputs(root, &lock)?;
    let adapter = platform::adapter(s(&t["platform"])?)?;
    let layout =
        adapter.lite_image_layout(root, t, &c.devices[s(&t["device"])?], &package, &receipt)?;
    let source = json!({
        "source_digest": lock["source_digest"],
        "lock_sha256": receipt["lock_sha256"],
        "cli": lock["cli"],
        "attempt": digest(&root.join(".codecraft/build-attempt.json"))?,
        "lite_receipt_sha256": identity(&receipt),
        "sdk_manifest_sha256": receipt["manifest_sha256"],
    });
    Ok(json!({
        "schema_version": 2, "kind": "firmware-build", "backend":"lite",
        "target":t["id"], "example":ex, "variant":variant, "status":"passed",
        "source":source, "toolchain": lock["resolved_toolchain"], "layout":layout,
    }))
}

fn make_plan(c: &Catalog, t: &J, ex: &str, variant: Option<&str>) -> Result<J> {
    let r = current(c, t, ex, variant)?;
    let mut p = json!({"schema_version":2,"kind":"firmware-plan","root":c.root,"target":t["id"],"example":ex,"variant":variant,"format":"bin","purpose":"factory","build":r});
    p["plan_sha256"] = json!(identity(&p));
    Ok(p)
}

// Resolve existing ancestors before creating any directories. A plan written
// into a project's source tree would immediately invalidate its own lock.
fn destination(root: Option<&Path>, out: &Path) -> Result<PathBuf> {
    let out = std::env::current_dir()?.join(out);
    ensure!(
        !out.try_exists()? && !out.is_symlink(),
        "Output must be new"
    );
    let parent = out.parent().context("Missing firmware output parent")?;
    let base = parent
        .ancestors()
        .find(|p| p.exists())
        .context("Missing output ancestor")?;
    let suffix = parent.strip_prefix(base)?;
    ensure!(
        suffix
            .components()
            .all(|p| matches!(p, std::path::Component::Normal(_))),
        "Noncanonical firmware output"
    );
    let parent = base.canonicalize()?.join(suffix);
    if let Some(root) = root {
        let state = root.join(".codecraft");
        ensure!(
            (!out.starts_with(root) || out.starts_with(&state))
                && (!parent.starts_with(root) || parent.starts_with(&state)),
            "Firmware outputs inside a project belong under .codecraft"
        );
    }
    fs::create_dir_all(&parent)?;
    ensure!(
        parent.canonicalize()? == parent,
        "Redirected firmware output"
    );
    Ok(parent.join(out.file_name().context("Missing firmware output name")?))
}

pub fn plan(
    root: &Path,
    tid: Option<&str>,
    ex: Option<&str>,
    variant: Option<&str>,
    out: &Path,
) -> Result<J> {
    let (c, t, ex, v) = choose(root, tid, ex, variant)?;
    let _guard = guard(&c.root, s(&t["id"])?)?;
    let p = make_plan(&c, &t, &ex, v.as_deref())?;
    let project = c
        .root
        .join("project.yaml")
        .is_file()
        .then_some(c.root.as_path());
    let out = destination(project, out)?;
    let staged = tempfile::NamedTempFile::new_in(out.parent().unwrap())?;
    write(staged.path(), &p)?;
    staged.persist_noclobber(out)?;
    Ok(json!({"status":"passed","plan":p,"device_verification":"not_run"}))
}

pub fn merge(plan: &Path, out: &Path) -> Result<J> {
    let p = read(plan)?;
    let mut content = p.clone();
    obj(&p)?;
    content.as_object_mut().unwrap().remove("plan_sha256");
    ensure!(
        p["schema_version"] == 2
            && p["kind"] == "firmware-plan"
            && identity(&content) == s(&p["plan_sha256"])?,
        "Invalid firmware plan"
    );
    let (c, t, ex, v) = choose(
        Path::new(s(&p["root"])?),
        Some(s(&p["target"])?),
        Some(s(&p["example"])?),
        p["variant"].as_str(),
    )?;
    let _guard = guard(&c.root, s(&t["id"])?)?;
    ensure!(
        make_plan(&c, &t, &ex, v.as_deref())? == p,
        "Build changed after planning"
    );
    publish(&c, &t, &p, out)
}

/// Finish exactly the application build returned by project::build. Hold one
/// guard across planning, merging and verification, with no public pending plan.
pub fn factory(root: &Path, out: &Path, build: &J) -> Result<J> {
    let (c, t, ex, v) = choose(root, None, None, None)?;
    let _guard = guard(&c.root, s(&t["id"])?)?;
    let p = make_plan(&c, &t, &ex, v.as_deref())?;
    let receipt = &p["build"];
    ensure!(
        build["ok"] == true
            && build["target"] == t["id"]
            && build["resolved_toolchain"] == receipt["toolchain"]
            && arr(&build["results"])?.len() == 1
            && build["results"][0]["status"] == "passed",
        "Expected a successful matching application build"
    );
    let matches = if receipt["backend"] == "lite" {
        build["backend"] == "lite"
            && receipt["source"]["lite_receipt_sha256"] == identity(&build["results"][0])
    } else {
        read(&c.root.join(".codecraft/build-receipt.json"))? == *build
    };
    ensure!(
        matches,
        "Application build changed before firmware planning"
    );
    publish(&c, &t, &p, out)
}

fn publish(c: &Catalog, t: &J, p: &J, out: &Path) -> Result<J> {
    let receipt = &p["build"];
    let out = destination(Some(&c.root), out)?;
    // Never expose incomplete releases or recursively remove a directory
    // another process may have populated during a failed publication.
    let stage = tempfile::tempdir_in(out.parent().unwrap())?;
    let adapter = platform::adapter(s(&t["platform"])?)?;
    let mut manifest = adapter.image_merge(&c.root, &receipt["layout"], stage.path())?;
    manifest["schema_version"] = json!(2);
    manifest["kind"] = json!("firmware-release");
    manifest["layout"] = receipt["layout"].clone();
    manifest["target"] = t["id"].clone();
    manifest["format"] = json!("bin");
    manifest["purpose"] = json!("factory");
    manifest["source"] = receipt["source"].clone();
    manifest["plan_sha256"] = p["plan_sha256"].clone();
    manifest["device_verification"] = json!("not_run");
    if receipt["backend"] == "lite" {
        manifest["backend"] = json!("lite");
        manifest["example"] = p["example"].clone();
        manifest["variant"] = p["variant"].clone();
        manifest["manifest_sha256"] = json!(identity(&manifest));
        verify_lite_binding(c, &manifest)?;
    }
    write(&stage.path().join("manifest.json"), &manifest)?;
    adapter.image_verify(stage.path(), &manifest)?;
    ensure!(
        current(c, t, s(&p["example"])?, p["variant"].as_str())? == *receipt,
        "Build changed during merge"
    );
    tempfile::TempPath::try_from_path(stage.path())?.persist_noclobber(&out)?;
    Ok(
        json!({"status":"passed","path":out,"sha256":manifest["image"]["sha256"],"manifest":manifest,"device_verification":"not_run"}),
    )
}

// This digest detects accidental metadata drift, not authenticity. The native
// verifier independently checks each image, region and partition.
fn verify_lite_binding(c: &Catalog, manifest: &J) -> Result<()> {
    let mut content = manifest.clone();
    let checksum = content
        .as_object_mut()
        .context("Invalid firmware manifest")?
        .remove("manifest_sha256")
        .context("Missing Lite release checksum")?;
    ensure!(
        checksum == identity(&content),
        "Lite release checksum mismatch"
    );
    let tools = &manifest["layout"]["tools"];
    let source = &manifest["source"];
    let target = c.selected(
        s(&manifest["target"])?,
        Some(s(&manifest["example"])?),
        manifest["variant"].as_str(),
    )?;
    ensure!(
        manifest["backend"] == "lite"
            && tools["backend"] == "lite"
            && manifest.get("variant") == Some(&target["selected_variant"])
            && manifest["format"] == "bin"
            && manifest["purpose"] == "factory"
            && manifest["device_verification"] == "not_run"
            && source["sdk_manifest_sha256"] == tools["manifest_sha256"],
        "Lite release profile mismatch"
    );
    for pin in [
        &source["sdk_manifest_sha256"],
        &source["lite_receipt_sha256"],
        &source["source_digest"],
        &source["lock_sha256"],
        &source["cli"]["sha256"],
        &source["attempt"],
        &manifest["plan_sha256"],
    ] {
        ensure!(
            pin.as_str()
                .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())),
            "Invalid Lite firmware provenance"
        );
    }
    Ok(())
}

pub fn verify(root: &Path, bundle: &Path) -> Result<J> {
    let bundle = bundle.canonicalize()?;
    let manifest = read(&bundle.join("manifest.json"))?;
    ensure!(
        manifest["schema_version"] == 2 && manifest["kind"] == "firmware-release",
        "Unsupported firmware manifest"
    );
    let c = Catalog::load(root)?;
    let t = c.target(s(&manifest["target"])?)?;
    if manifest.get("backend").is_some()
        || manifest["layout"]["tools"]["backend"] == "lite"
        || manifest["source"].get("lite_receipt_sha256").is_some()
    {
        verify_lite_binding(&c, &manifest)?;
    }
    platform::adapter(s(&t["platform"])?)?.image_verify(&bundle, &manifest)?;
    Ok(
        json!({"status":"passed","path":bundle,"sha256":manifest["image"]["sha256"],"scope":"offline-integrity-and-layout","device_verification":"not_run"}),
    )
}
