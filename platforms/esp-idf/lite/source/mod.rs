//! Opt-in native source builds. A trusted producer proves the SDK closure.
//! No local application, IDE state or legacy binary is used to select tools.
pub mod auth;
pub mod cache;
mod executor;
pub mod frontend;
mod headers;
pub mod image;
pub mod packs;
pub mod partition;
mod recipe;
pub mod remote;
pub mod solver;

use crate::{lite_registry::cache as storage, util::*};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use tempfile::{NamedTempFile, TempDir};

fn declarations(root: &Path, target: Option<&str>) -> Result<J> {
    let mut scan = frontend::scan(root)?;
    if let Some(selected) = target {
        ensure!(
            scan["target"].is_null() || scan["target"] == selected,
            "Target differs from the export"
        );
        scan["target"] = json!(selected);
    }
    ensure!(
        scan["target"].is_string(),
        "Standalone project needs an explicit --target"
    );
    ensure!(
        scan["target"] == "esp-idf/reterminal-sticky",
        "Unqualified source target"
    );
    Ok(scan)
}

#[derive(clap::Args)]
pub struct Producer {
    /// Trusted, neutral native project with a successful reproducible Full build.
    #[arg(long, required = true)]
    project: Vec<PathBuf>,
    #[arg(long)]
    target: String,
    /// Full toolchain root containing bin/xtensa-esp32s3-elf-gcc.
    #[arg(long)]
    compiler: PathBuf,
    /// New directory for this local release.
    #[arg(long)]
    registry: PathBuf,
    /// Private signing seed file outside the release tree.
    #[arg(long)]
    key: PathBuf,
    #[arg(long)]
    generation: u64,
}

fn witness(project: &Path, build: &Path, req: &J, scan: &J) -> Result<J> {
    let desc = read(&build.join("project_description.json"))?;
    let cfg = read(&build.join("config/sdkconfig.json"))?;
    ensure!(
        desc["project_name"] == scan["name"]
            && desc["project_version"] == "1"
            && desc["target"] == "esp32s3"
            && desc["git_revision"] == "v6.0.2"
            && Path::new(s(&desc["project_path"])?).canonicalize()? == project
            && Path::new(s(&desc["build_dir"])?).canonicalize()? == build,
        "Wrong project or unsupported Full build identity"
    );
    solver::verify_config(req, &cfg)?;
    solver::verify_graph(req, &desc["build_component_info"])?;
    let mut graph = std::collections::BTreeMap::new();
    for (name, component) in obj(&desc["build_component_info"])? {
        for field in ["reqs", "priv_reqs", "managed_reqs", "managed_priv_reqs"] {
            if let Some(names) = component[field].as_array() {
                for dep in names {
                    graph
                        .entry(name)
                        .or_insert_with(BTreeSet::new)
                        .insert(s(dep)?);
                }
            }
        }
    }
    Ok(
        json!({"config_sha256":identity(&cfg),"idf":desc["git_revision"],
        "target":desc["target"],"edges":graph,"version":desc["project_version"]}),
    )
}

impl Producer {
    pub fn run(self) -> Result<J> {
        ensure!(
            !self.registry.try_exists()? && !self.registry.is_symlink(),
            "Use a fresh registry directory"
        );
        let parent = std::env::current_dir()?.join(&self.registry);
        let stage = TempDir::new_in(parent.parent().context("Missing registry parent")?)?;
        let mut solutions = Vec::new();
        let mut seen = BTreeSet::new();
        let mut summary = Vec::new();
        for root in &self.project {
            let scan = declarations(root, Some(&self.target))?;
            let project = Path::new(s(&scan["project"])?);
            let build = project.join("build").canonicalize()?;
            let req = solver::requirements(&scan)?;
            ensure!(
                req["lock"].is_object(),
                "Neutral producer requires a native dependency lock"
            );
            ensure!(
                seen.insert(identity(&req)),
                "Duplicate producer requirements"
            );
            let evidence = witness(project, &build, &req, &scan)?;
            let sdk = TempDir::new()?;
            let commands =
                recipe::capture(project, &build, sdk.path(), &self.compiler.canonicalize()?)?;
            let imaging = image::capture(project, &build, sdk.path())?;
            let manifest = packs::pack(sdk.path(), stage.path())?;
            let entry = json!({"requirements":req,"recipe":commands,"image":imaging,
                "manifest":manifest,"evidence":evidence});
            summary.push(json!({"solution":identity(&entry),"raw_bytes":manifest["raw_bytes"],
                "download_bytes":manifest["download_bytes"],"packs":arr(&manifest["packs"])?.len()}));
            solutions.push(entry);
        }
        let mut result = auth::sign(
            stage.path(),
            &self.key,
            &json!({"solutions":solutions}),
            self.generation,
        )?;
        result["solutions"] = json!(summary);
        ensure!(
            !self.registry.try_exists()? && !self.registry.is_symlink(),
            "Registry already exists"
        );
        fs::rename(stage.path(), &self.registry)?;
        Ok(result)
    }
}

#[derive(clap::Args, Default)]
pub struct Options {
    /// Local signed source registry or a direct HTTPS origin.
    #[arg(long)]
    registry: Option<String>,
    /// Trusted Ed25519 public key from outside the source project.
    #[arg(long)]
    public_key: Option<String>,
    /// Private SDK store, shared across projects.
    #[arg(long)]
    store: Option<PathBuf>,
    #[arg(long)]
    offline: bool,
    /// Fail if the selected SDK or recorded application inputs differ.
    #[arg(long)]
    frozen: bool,
    /// Explicit target for a standalone native project.
    #[arg(long)]
    target: Option<String>,
    /// Refuse a larger SDK transfer before fetching any payload.
    #[arg(long)]
    max_download_bytes: Option<u64>,
    /// Show the resolved component edges and individual pack hits.
    #[arg(long)]
    explain: bool,
}

fn fingerprint(scan: &J) -> Result<J> {
    let project = Path::new(s(&scan["project"])?);
    let bsp = Path::new(s(&scan["bsp"])?);
    let mut graph = BTreeMap::new();
    for name in [
        "CMakeLists.txt",
        "bsp.cmake",
        "sdkconfig.defaults",
        "partitions.csv",
        "dependencies.lock",
    ] {
        let file = project.join(name);
        if name != "dependencies.lock" || file.try_exists()? {
            graph.insert(name.to_string(), digest(&file)?);
        }
    }
    graph.insert("helper".into(), s(&scan["helper_sha256"])?.to_owned());
    for (base, prefix) in [(project.join("main"), "main"), (bsp.to_owned(), "bsp")] {
        for entry in walkdir::WalkDir::new(&base)
            .into_iter()
            .filter_entry(|entry| !frontend::ignored(&entry.file_name().to_string_lossy()))
        {
            let file = entry?;
            let p = file.path();
            if file.file_type().is_file()
                && (frontend::source_input(p)
                    || matches!(
                        file.file_name().to_str(),
                        Some("CMakeLists.txt" | "idf_component.yml")
                    ))
            {
                graph.insert(
                    format!("{prefix}/{}", p.strip_prefix(&base)?.display()),
                    digest(p)?,
                );
            }
        }
    }
    Ok(json!(graph))
}

fn save(path: &Path, value: &J) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().context("Missing lock directory")?)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn promote(state: &Path, ready: TempDir, lock_path: &Path, lock: &J) -> Result<()> {
    let out = state.join("output");
    ensure!(!out.is_symlink(), "Refuse redirected output");
    let backup = TempDir::new_in(state)?;
    let old = backup.path().join("previous");
    if out.try_exists()? {
        ensure!(
            out.join("build-report.json").is_file(),
            "Existing folder is not a source build output"
        );
        for file in fs::read_dir(&out)? {
            let entry = file?;
            ensure!(
                entry.file_type()?.is_file()
                    && matches!(
                        entry.file_name().to_str(),
                        Some(
                            "app.bin"
                                | "firmware.bin"
                                | "flash-manifest.json"
                                | "SHA256SUMS"
                                | "build-report.json"
                        )
                    ),
                "Unexpected content in source output directory, refusing to replace it"
            );
        }
        fs::rename(&out, &old)?;
    }
    let publish = fs::rename(ready.path(), &out)
        .map_err(anyhow::Error::from)
        .and_then(|_| save(lock_path, lock));
    if let Err(e) = publish {
        // Preserve the backup for manual recovery even if a rollback fails.
        let saved = backup.keep();
        if !ready.path().exists() {
            fs::rename(&out, ready.path())
                .with_context(|| format!("Previous output retained at {}", saved.display()))?;
        }
        if old.exists() {
            fs::rename(&old, &out)
                .with_context(|| format!("Previous output retained at {}", saved.display()))?;
        }
        fs::remove_dir(saved)?;
        return Err(e);
    }
    Ok(())
}

impl Options {
    pub fn is_empty(&self) -> bool {
        self.public_key.is_none()
            && self.store.is_none()
            && self.registry.is_none()
            && !self.offline
            && !self.frozen
            && self.target.is_none()
            && self.max_download_bytes.is_none()
            && !self.explain
    }

    pub fn run(&self, root: &Path, plan_only: bool) -> Result<J> {
        let start = Instant::now();
        let root = root.canonicalize()?;
        let scan = declarations(&root, self.target.as_deref())?;
        let project = Path::new(s(&scan["project"])?);
        let req = solver::requirements(&scan)?;
        let key = self
            .public_key
            .clone()
            .or_else(|| std::env::var("CODECRAFT_SOURCE_PUBLIC_KEY").ok())
            .context("Pass a separately trusted --public-key for Lite source mode")?;
        let store = match &self.store {
            Some(dir) => dir.clone(),
            None => PathBuf::from(std::env::var_os("HOME").context("Supply --store")?)
                .join(".codecraft/source-store"),
        };
        let source = self
            .registry
            .clone()
            .or_else(|| std::env::var("CODECRAFT_SOURCE_REGISTRY").ok())
            .unwrap_or_default();
        let remote_source = !self.offline && source.contains("://");
        let payload = if self.offline {
            auth::cached(&key, &store)?
        } else if remote_source {
            remote::catalog(&source, &key, &store)?
        } else {
            ensure!(!source.is_empty(), "Supply --registry or --offline");
            auth::verify(Path::new(&source), &key, &store)?
        };
        let solution = solver::resolve(&req, &payload["solutions"])?;
        image::preflight(project, &solution["image"])?;
        let manifest = &solution["manifest"];
        let id = identity(&solution);
        let mut result = json!({"backend":"lite","mode":"source","target":scan["target"],
            "solution":id,"project":scan["name"],"requirements":req,"resolved":solution["requirements"]["lock"],
            "component_count":obj(&solution["evidence"]["edges"])?.len(),
            "config_sha256":solution["evidence"]["config_sha256"],"offline":self.offline});
        if self.explain {
            result["evidence"] = solution["evidence"].clone();
        }
        if plan_only {
            result["installation"] = packs::plan(manifest, &store)?;
            result["status"] = json!("planned");
            return Ok(result);
        }
        let state = root.join(".codecraft").join("source");
        storage::directory(&root.join(".codecraft"))?;
        storage::directory(&state)?;
        let _lease = storage::lock(&state.join("build.lock"))?;
        let lock_path = state.join("lite.lock");
        ensure!(!lock_path.is_symlink(), "Redirected source lock");
        let previous = if lock_path.try_exists()? {
            let v = read(&lock_path)?;
            ensure!(
                v["schema"] == 1 && v["initial_import"].is_string() && v["public_key"] == key,
                "Invalid source lock or a different signing identity"
            );
            Some(v)
        } else {
            None
        };
        let graph = fingerprint(&scan)?;
        let source_id = identity(&graph);
        let cli = digest(&std::env::current_exe()?)?;
        let lock = json!({"schema":1,"initial_import":previous.as_ref().map(|v|v["initial_import"].clone()).unwrap_or_else(||json!(source_id)),
            "source_sha256":source_id,"solution":id,"graph":graph,"cli_sha256":cli,"public_key":key,
            "requirements":solution["requirements"]});
        if self.frozen {
            ensure!(
                previous.as_ref() == Some(&lock),
                "Frozen source inputs or SDK identity changed"
            );
        }
        result["source_sha256"] = json!(source_id);
        result["resolution_seconds"] = json!(start.elapsed().as_secs_f64());
        let fetch = Instant::now();
        let installation = {
            let _network_lease = remote_source.then(|| remote::lock(&store)).transpose()?;
            let plan = if remote_source || self.max_download_bytes.is_some() {
                packs::plan(manifest, &store)?
            } else {
                J::Null
            };
            if let Some(limit) = self.max_download_bytes {
                ensure!(
                    plan["download_bytes"]
                        .as_u64()
                        .context("Missing byte count")?
                        <= limit,
                    "Lite SDK transfer exceeds --max-download-bytes"
                );
            }
            if remote_source {
                let stage = remote::fetch(&source, &plan, &store)?;
                let installed = packs::install(&stage, manifest, &store, false)?;
                remote::cleanup(&stage)?;
                installed
            } else {
                packs::install(Path::new(&source), manifest, &store, self.offline)?
            }
        };
        result["install_seconds"] = json!(fetch.elapsed().as_secs_f64());
        let sdk = Path::new(s(&installation["sdk"])?);
        let work = state.join("work");
        storage::directory(&work)?;
        let execution = executor::build(&scan, &solution["recipe"], sdk, &work)?;
        let convert = Instant::now();
        let ready = TempDir::new_in(&state)?;
        let image = image::generate(
            project,
            s(&scan["name"])?,
            &solution["image"],
            sdk,
            Path::new(s(&execution["elf"])?),
            ready.path(),
        )?;
        ensure!(
            image["status"] == "passed" && image["firmware"]["status"] == "passed",
            "Incomplete factory verification"
        );
        ensure!(
            graph == fingerprint(&scan)?,
            "Source inputs changed during build"
        );
        result["image_seconds"] = json!(convert.elapsed().as_secs_f64());
        result["installation"] = installation;
        result["execution"] = execution;
        result["image"] = image;
        result["status"] = json!("passed");
        result["output"] = json!(state.join("output"));
        result["total_seconds"] = json!(start.elapsed().as_secs_f64());
        save(&ready.path().join("build-report.json"), &result)?;
        promote(&state, ready, &lock_path, &lock)?;
        Ok(result)
    }
}
