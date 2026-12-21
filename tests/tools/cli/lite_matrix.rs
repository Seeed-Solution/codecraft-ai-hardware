//! Opt-in native comparison, independent of the SDK-free host suite.
//! With ESP-IDF active, run `cargo test --locked --release -p codecraft
//! --test lite_matrix -- --ignored --nocapture`. The default is Watcher only.
//! Set CODECRAFT_LITE_TARGET=all for all eligible ESP-IDF profiles or esp-idf/<board>
//! to contribute one board. CODECRAFT_LITE_EXAMPLE and CODECRAFT_LITE_VARIANT
//! narrow the selection. A single case may set CODECRAFT_LITE_KEEP to a new
//! absolute directory to retain the producer, package and consumer.
//! Default Watcher and complete all-target runs create and exercise a kit.
//! CODECRAFT_LITE_KIT_INPUT retains pairs in a trusted absolute directory.
//! Start empty. Filtered runs may populate distinct profiles in parallel.
//! CODECRAFT_LITE_KIT_OUTPUT retains a pristine kit at a new absolute path
//! and enables kit creation for a complete, explicitly selected board.
//! Qualified kit runs verify and resume pairs for the selected scope.
//! A board kit can also use the shared input of an all-target run.
//! CODECRAFT_LITE_MAX_ARCHIVE_BYTES and CODECRAFT_LITE_MAX_DELTA_BYTES set
//! optional per-archive limits for kit runs, enforced before any kit starts.
use anyhow::{ensure, Context, Result};
use codecraft::util::{arr, digest, hash, obj, read, s, strings, write};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

const WATCHER: &str = "esp-idf/sensecap-watcher";
const MARKER: &str = "watcher-matrix-application-edit";
const WATCHER_BASE: &str = "touch_read";
const CHECKPOINT: &str = "project/.codecraft/lite-matrix.json";
const CLI: &str = env!("CARGO_BIN_EXE_codecraft");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Case {
    profile: String,
    target: String,
    device: String,
    example: String,
    variant: Option<String>,
}

impl Case {
    fn select<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command.args(["--target", &self.target, "--example", &self.example]);
        if let Some(variant) = &self.variant {
            command.args(["--variant", variant]);
        }
        command
    }

    fn example_root(&self) -> PathBuf {
        Path::new("devices")
            .join(&self.device)
            .join("targets/examples")
            .join(&self.example)
    }

    fn main_file(&self) -> PathBuf {
        self.example_root().join("main/main.c")
    }

    fn matches(&self, data: &Value) -> bool {
        data["target"] == self.target
            && data["example"] == self.example
            && data.get("variant") == Some(&json!(self.variant))
    }
}

#[derive(Serialize, Deserialize)]
struct Reference {
    schema_version: u8,
    status: String,
    #[serde(flatten)]
    case: Case,
    original: String,
    edited: String,
    manifest: String,
    cli_sha256: String,
    source_digest: String,
    edited_source_digest: String,
}

fn cases(
    repo: &Path,
    target: Option<&str>,
    example: Option<&str>,
    variant: Option<&str>,
) -> Result<Vec<Case>> {
    // Full discovery also includes boards for unrelated toolchains. Only
    // package declared Lite profiles, retaining every supported variant.
    let discovery = run(cli(repo).args(["lite", "candidates"]))?;
    let eligible = arr(&discovery["profiles"])?;
    let mut seen_targets = BTreeSet::new();
    let mut selected = vec![];
    let mut profiles = BTreeSet::new();
    for candidate in eligible {
        let id = s(&candidate["target"])?;
        if !id.starts_with("esp-idf/")
            || (target != Some("all") && id != target.unwrap_or(WATCHER))
            || !seen_targets.insert(id)
        {
            continue;
        }
        let context = run(cli(repo).args(["context", "--target", id]))?;
        let manifest = &context["target"];
        let device = s(&manifest["device"])?;
        ensure!(
            manifest["id"] == id && id == format!("esp-idf/{device}"),
            "Invalid ESP-IDF context for {id}"
        );
        let variants = obj(&manifest["variants"])?;
        // The build default must never silently collapse a variant matrix.
        let variants = if variants.is_empty() {
            vec![None]
        } else {
            variants.keys().map(|v| Some(v.as_str())).collect()
        };
        for name in strings(&manifest["examples"])? {
            if example.is_some_and(|filter| filter != name) {
                continue;
            }
            for &assembly in &variants {
                if variant.is_some() && variant != assembly {
                    continue;
                }
                ensure!(
                    eligible.iter().any(|row| row["target"] == id
                        && row["example"] == name
                        && row["variant"] == json!(assembly)),
                    "Incomplete Lite coverage for {id}/{name} {assembly:?}"
                );
                let profile = match assembly {
                    Some(v) => format!("{device}--{v}--{name}"),
                    None if target.is_some() => format!("{device}--{name}"),
                    None => name.clone(),
                };
                ensure!(
                    profiles.insert(profile.to_ascii_lowercase()),
                    "Duplicate Lite profile {profile}"
                );
                selected.push(Case {
                    profile,
                    target: id.to_owned(),
                    device: device.to_owned(),
                    example: name.clone(),
                    variant: assembly.map(str::to_owned),
                });
            }
        }
    }
    ensure!(
        !selected.is_empty(),
        "No ESP-IDF profiles for target={target:?}, example={example:?}, variant={variant:?}"
    );
    Ok(selected)
}

struct KitPlan {
    base: String,
    target: Option<String>,
}

fn kit_plan(
    selection: &[Case],
    target: Option<&str>,
    filtered: bool,
    retain: bool,
) -> Result<Option<KitPlan>> {
    // A board-only run without KIT_OUTPUT can still contribute pairs to
    // a shared input directory without attempting to package its siblings.
    if filtered || (!retain && target.is_some_and(|id| id != "all")) {
        ensure!(!retain, "A retained kit requires all examples and variants");
        return Ok(None);
    }
    let expected = match target {
        Some("all") => None,
        _ => Some(target.unwrap_or(WATCHER)),
    };
    if let Some(id) = expected {
        ensure!(
            selection.iter().all(|case| case.target == id),
            "Expected only profiles for {id}"
        );
    }
    // Prefer the historical Watcher base. Other boards use a stable order
    // independent of discovery, manifest and checkpoint directory ordering.
    let base = selection
        .iter()
        .min_by_key(|case| {
            let watcher = case.target == WATCHER && case.example == WATCHER_BASE;
            (!watcher, case.profile.as_str())
        })
        .context("Missing kit profiles")?;
    Ok(Some(KitPlan {
        base: base.profile.clone(),
        target: expected.map(str::to_owned),
    }))
}

fn kit_limits() -> Result<Vec<String>> {
    let mut args = Vec::new();
    for (name, flag) in [
        ("CODECRAFT_LITE_MAX_ARCHIVE_BYTES", "--max-archive-bytes"),
        ("CODECRAFT_LITE_MAX_DELTA_BYTES", "--max-delta-bytes"),
    ] {
        if let Some(value) = filter(name)? {
            let limit = value
                .parse::<u64>()
                .with_context(|| format!("Invalid byte limit for {name}"))?;
            args.extend([flag.to_owned(), limit.to_string()]);
        }
    }
    Ok(args)
}

// A qualified board can reuse the same trusted pair directory as an all-
// target run. Accept only other declared profiles, never arbitrary entries.
fn shared_input(
    repo: &Path,
    input: &Path,
    target: Option<&str>,
    selection: &[Case],
) -> Result<bool> {
    let mut allowed: BTreeSet<_> = selection.iter().map(|case| case.profile.clone()).collect();
    let mut shared = false;
    for entry in fs::read_dir(input)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("Invalid input profile name")?;
        if !shared && !allowed.contains(name) && target.is_some_and(|id| id != "all") {
            allowed.extend(
                cases(repo, Some("all"), None, None)?
                    .into_iter()
                    .map(|case| case.profile),
            );
            shared = true;
        }
        ensure!(
            target.is_some() && entry.file_type()?.is_dir() && allowed.contains(name),
            "Unexpected kit input: {}",
            entry.path().display()
        );
    }
    Ok(shared)
}

fn board_input(input: &Path, selection: &[Case]) -> Result<tempfile::TempDir> {
    let stage = tempfile::tempdir()?;
    ensure!(
        !stage.path().canonicalize()?.starts_with(input),
        "Keep temporary files outside kit input"
    );
    for case in selection {
        copy_tree(
            &input.join(&case.profile),
            &stage.path().join(&case.profile),
        )?;
    }
    Ok(stage)
}

fn cli(root: &Path) -> Command {
    let mut command = Command::new(CLI);
    command.current_dir(root).env("IDF_CCACHE_ENABLE", "0");
    command
}

fn consumer_cli(root: &Path) -> Command {
    offline(Path::new(CLI), root)
}

fn offline(executable: &Path, root: &Path) -> Command {
    // No ambient SDK, Python environment, compiler search paths or home caches.
    // This checks tool resolution, not OS-level network isolation.
    let mut command = Command::new(executable);
    command.current_dir(root).env_clear().env("PATH", "");
    for name in [
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "TMPDIR",
        "TEMP",
        "TMP",
    ] {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

fn run(command: &mut Command) -> Result<Value> {
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "codecraft {:?} exited {}\n{}\n{}",
        command.get_args().collect::<Vec<_>>(),
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let mut envelope: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        envelope["schema_version"] == 2 && envelope["ok"] == true,
        "Invalid CLI result"
    );
    Ok(envelope["data"].take())
}

fn export(repo: &Path, app: &Path, case: &Case) -> Result<()> {
    let report = run(case.select(cli(repo).arg("new")).arg("--output").arg(app))?;
    ensure!(case.matches(&report), "Wrong exported case");
    let defaults = app.join(case.example_root()).join("sdkconfig.defaults");
    let mut file = fs::OpenOptions::new().append(true).open(defaults)?;
    writeln!(file, "\nCONFIG_APP_REPRODUCIBLE_BUILD=y\nCONFIG_APP_PROJECT_VER_FROM_CONFIG=y\nCONFIG_APP_PROJECT_VER=\"watcher-m0\"")?;
    Ok(())
}

fn edited_main(source: &str) -> Result<String> {
    let entry = regex::Regex::new(r"\bvoid\s+app_main\s*\(\s*void\s*\)\s*\{")?;
    let body = entry.find(source).context("No app_main definition")?.end();
    // An observable volatile access survives optimization. A comment-only
    // change could otherwise pass while replaying a stale object.
    let mut edited = source.to_owned();
    edited.insert_str(
        body,
        &format!("\n    static volatile char replay_marker[] = \"{MARKER}\";\n    (void) replay_marker[0];"),
    );
    Ok(edited)
}

fn copy_tree(source: &Path, dest: &Path) -> Result<()> {
    for entry in walkdir::WalkDir::new(source).follow_root_links(false) {
        let entry = entry?;
        let target = dest.join(entry.path().strip_prefix(source)?);
        if entry.file_type().is_dir() {
            fs::create_dir(target)?;
        } else {
            ensure!(entry.file_type().is_file(), "Expected regular kit files");
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn full_build(app: &Path, case: &Case) -> Result<Vec<u8>> {
    let report = run(cli(app).args(["build-project", "."]))?;
    let rows = arr(&report["results"])?;
    ensure!(
        report["target"] == case.target
            && report["resolved_toolchain"]["status"] == "passed"
            && rows.len() == 1
            && rows[0]["status"] == "passed"
            && rows[0]["composition"]["variant"] == json!(case.variant),
        "Expected one successful full build of the selected case"
    );
    let mut build = app
        .join(".codecraft/builds")
        .join(&case.device)
        .join(&case.example);
    if let Some(variant) = &case.variant {
        build.push(variant);
    }
    let config = read(&build.join("config/sdkconfig.json"))?;
    ensure!(
        config["APP_REPRODUCIBLE_BUILD"] == true && config["APP_PROJECT_VER"] == "watcher-m0",
        "Expected reproducible producer configuration"
    );
    let bin = fs::read(build.join(format!("{}.bin", case.example)))?;
    ensure!(!bin.is_empty(), "Empty reference BIN");
    Ok(bin)
}

fn compare(
    consumer: &Path,
    package: &Path,
    sha256: &str,
    expected: &[u8],
    cached: bool,
) -> Result<()> {
    let report = run(consumer_cli(consumer)
        .args(["lite", "build", ".", "--package"])
        .arg(package)
        .args(["--sha256", sha256]))?;
    let bin = checked_bin(consumer, &report, cached)?;
    ensure!(
        bin == expected,
        "BIN mismatch: full={} lite={}",
        hash(expected),
        hash(&bin)
    );
    Ok(())
}

fn checked_bin(consumer: &Path, report: &Value, cached: bool) -> Result<Vec<u8>> {
    let path = Path::new(s(&report["bin"])?);
    ensure!(
        path.is_absolute() && path.canonicalize()?.starts_with(consumer.canonicalize()?),
        "Expected consumer-local application BIN"
    );
    let bin = fs::read(path)?;
    ensure!(
        report["image"]["sha256"] == hash(&bin),
        "Invalid BIN receipt"
    );
    ensure!(
        report["cache_hit"] == cached,
        "Unexpected Lite cache status"
    );
    Ok(bin)
}

fn exercise(
    repo: &Path,
    case: &Case,
    keep: Option<&Path>,
    input: Option<&Path>,
) -> Result<Reference> {
    let scratch = tempfile::tempdir()?;
    let lab = keep.unwrap_or(scratch.path());
    let producer = lab.join("producer");
    let consumer = lab.join("consumer");
    // Capture directly into the staged pair unless KEEP also needs the SDK.
    let stage = input.map(tempfile::tempdir_in).transpose()?;
    let package = keep
        .or_else(|| stage.as_ref().map(|t| t.path()))
        .unwrap_or(lab)
        .join("package");
    export(repo, &producer, case)?;
    export(repo, &consumer, case)?;
    let full_lock = run(cli(&producer).args(["lock-project", ".", "--toolchain"]))?;
    let original = full_build(&producer, case)?;
    let capture = run(cli(&producer)
        .args(["lite", "capture", ".", "--output"])
        .arg(&package))?;
    let sha256 = s(&capture["sha256"])?;
    ensure!(
        sha256 == digest(&package.join("manifest.json"))?,
        "Wrong manifest digest"
    );
    let lock = run(consumer_cli(&consumer).args(["lock-project", "."]))?;
    ensure!(
        case.matches(&lock)
            && case.matches(&full_lock)
            && lock["resolved_toolchain"]["status"] == "not_run"
            && lock["source_digest"] == full_lock["source_digest"],
        "Expected a matching fresh export without a selected toolchain"
    );
    // Save the original source-only lock before even the first direct replay.
    if let Some(dir) = &stage {
        copy_tree(&consumer, &dir.path().join("project"))?;
    }
    compare(&consumer, &package, sha256, &original, false)?;
    compare(&consumer, &package, sha256, &original, true)?;

    let main = case.main_file();
    let source = fs::read_to_string(producer.join(&main))?;
    ensure!(
        source == fs::read_to_string(consumer.join(&main))?,
        "Exports diverged"
    );
    let edited = edited_main(&source)?;
    fs::write(producer.join(&main), &edited)?;
    fs::write(consumer.join(&main), &edited)?;
    let changed_lock = run(cli(&producer).args(["lock-project", "."]))?;
    let edited_lock = run(consumer_cli(&consumer).args(["lock-project", "."]))?;
    ensure!(
        changed_lock["source_digest"] == edited_lock["source_digest"]
            && changed_lock["source_digest"] != lock["source_digest"],
        "Edited exports diverged or failed to change"
    );
    let changed = full_build(&producer, case)?;
    let marked = |bin: &[u8]| bin.windows(MARKER.len()).any(|w| w == MARKER.as_bytes());
    ensure!(
        !marked(&original) && marked(&changed),
        "Controlled edit marker must appear only in the edited full BIN"
    );
    compare(&consumer, &package, sha256, &changed, false)?;
    compare(&consumer, &package, sha256, &changed, true)?;
    let reference = Reference {
        schema_version: 1,
        status: "passed".into(),
        case: case.clone(),
        original: hash(&original),
        edited: hash(&changed),
        manifest: sha256.to_owned(),
        cli_sha256: s(&lock["cli"]["sha256"])?.to_owned(),
        source_digest: s(&lock["source_digest"])?.to_owned(),
        edited_source_digest: s(&edited_lock["source_digest"])?.to_owned(),
    };
    if let (Some(dir), Some(input)) = (stage, input) {
        if keep.is_some() {
            copy_tree(&package, &dir.path().join("package"))?;
        }
        // An ignored project-local record travels atomically with the pair.
        // The kit exports only locked files, never this private checkpoint.
        if case.profile != case.example {
            write(&dir.path().join(CHECKPOINT), &json!(reference))?;
        }
        tempfile::TempPath::try_from_path(dir.path())?
            .persist_noclobber(input.join(&case.profile))?;
    }
    Ok(reference)
}

fn resume(repo: &Path, case: &Case, pair: &Path) -> Result<Reference> {
    let project = pair.join("project");
    let checkpoint = pair.join(CHECKPOINT);
    let manifest = pair.join("package/manifest.json");
    for path in [&checkpoint, &manifest, &project.join("codecraft.lock")] {
        ensure!(
            path.canonicalize()? == *path && path.symlink_metadata()?.is_file(),
            "Redirected or non-regular checkpoint input"
        );
    }
    let reference: Reference = serde_json::from_value(read(&checkpoint)?)?;
    ensure!(
        reference.schema_version == 1
            && reference.status == "passed"
            && &reference.case == case
            && reference.original != reference.edited
            && reference.manifest == digest(&manifest)?
            && reference.cli_sha256 == digest(Path::new(CLI))?,
        "Stale or incomplete matrix checkpoint"
    );
    let package = read(&manifest)?;
    let lock = read(&project.join("codecraft.lock"))?;
    // Reconstruct both source selections with the current checkout. The kit
    // producer independently verifies the saved project and the entire SDK.
    let temp = tempfile::tempdir()?;
    let fresh = temp.path().join("fresh");
    export(repo, &fresh, case)?;
    let current = run(cli(&fresh).args(["lock-project", ".", "--toolchain"]))?;
    ensure!(
        case.matches(&lock)
            && lock["resolved_toolchain"]["status"] == "not_run"
            && lock["origin"]["import_digest"] == current["origin"]["import_digest"]
            && lock["cli"] == current["cli"]
            && lock["source_digest"] == reference.source_digest
            && current["source_digest"] == reference.source_digest
            && current["resolved_toolchain"]["status"] == "passed"
            && package["toolchain"] == current["resolved_toolchain"]
            && package["reference"]["sha256"] == reference.original,
        "Source, toolchain or reference image changed since comparison"
    );
    let main = fresh.join(case.main_file());
    fs::write(&main, edited_main(&fs::read_to_string(&main)?)?)?;
    let edited = run(consumer_cli(&fresh).args(["lock-project", "."]))?;
    ensure!(
        edited["source_digest"] == reference.edited_source_digest,
        "Controlled edit has changed since comparison"
    );
    Ok(reference)
}

fn create_kit(
    input: &Path,
    kit: &Path,
    output: Option<&Path>,
    count: usize,
    plan: &KitPlan,
    limits: &[String],
) -> Result<String> {
    let dest = output.unwrap_or(kit);
    let report = run(consumer_cli(input)
        .args(["lite", "kit", "create", "--input"])
        .arg(input)
        .args(["--base", &plan.base, "--output"])
        .arg(dest))?;
    let pin = s(&report["kit_sha256"])?;
    ensure!(
        report["profile_count"] == count && pin == digest(&dest.join("kit.json"))?,
        "Incomplete kit or invalid catalog digest"
    );
    // Check the actual producer output with the trusted CLI before running
    // the bundled executable or changing any project locks.
    let checked = run(consumer_cli(input)
        .args(["lite", "kit", "check", "--kit"])
        .arg(dest)
        .args(["--sha256", pin])
        .args(limits))?;
    ensure!(
        checked["status"] == "passed"
            && checked["kit_sha256"] == pin
            && checked["profile_count"] == count
            && checked["base"] == plan.base
            && checked.get("target") == Some(&json!(plan.target))
            && checked["device_verification"] == "not_run",
        "Kit check did not verify the selected scope"
    );
    if output.is_some() {
        // Starts install SDKs and update locks. Only modify a private copy.
        copy_tree(dest, kit)?;
    }
    Ok(pin.to_owned())
}

fn check_profile(executable: &Path, kit: &Path, pin: &str, reference: &Reference) -> Result<()> {
    let Reference {
        case,
        original,
        edited,
        ..
    } = reference;
    let profile = &case.profile;
    let app = kit.join("examples").join(profile);
    let start = |expected: &str, cached: bool| -> Result<()> {
        let mut command = offline(executable, kit);
        command
            .args(["lite", "kit", "start", "--kit"])
            .arg(kit)
            .args(["--sha256", pin]);
        if cached {
            case.select(&mut command);
        } else {
            command.args(["--profile", profile]);
        }
        let report = run(&mut command)?;
        ensure!(
            report["profile"] == *profile
                && report["backend"] == "lite"
                && case.matches(&report["resolved_toolchain"])
                && report["results"][0]["status"] == "passed",
            "Expected a successful Lite kit build for {profile}"
        );
        let actual = hash(&checked_bin(&app, &report, cached)?);
        ensure!(
            actual == expected,
            "Kit BIN mismatch: full={expected} kit={actual}"
        );
        Ok(())
    };
    start(original, false)?;
    start(original, true)?;
    let main = app.join(case.main_file());
    fs::write(&main, edited_main(&fs::read_to_string(&main)?)?)?;
    let lock = run(offline(executable, &app).args(["lock-project", "."]))?;
    ensure!(
        case.matches(&lock) && lock["source_digest"] == reference.edited_source_digest,
        "Kit edit differs from the full build"
    );
    start(edited, false)?;
    let build = run(offline(executable, &app).args(["build-project", "."]))?;
    ensure!(
        build["backend"] == "lite"
            && build["results"][0]["status"] == "passed"
            && hash(&checked_bin(&app, &build, true)?) == *edited,
        "The standard offline build did not reuse the edited kit BIN"
    );
    eprintln!("{profile} kit passed: original={original} edited={edited}");
    Ok(())
}

// A separately distributed profile must reconstruct the reference application
// without the original kit's shared donor, an activated SDK or home caches.
fn check_selected_profile(kit: &Path, pin: &str, reference: &Reference) -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().canonicalize()?;
    let selected = root.join("selected");
    let mut command = consumer_cli(&root);
    command
        .args(["lite", "kit", "select", "--kit"])
        .arg(kit)
        .args(["--sha256", pin, "--output"])
        .arg(&selected);
    let report = run(reference.case.select(&mut command))?;
    let output_pin = digest(&selected.join("kit.json"))?;
    let executable = selected.join(format!("codecraft{}", env::consts::EXE_SUFFIX));
    ensure!(
        report["status"] == "passed"
            && report["source_kit_sha256"] == pin
            && report["kit_sha256"] == output_pin
            && report["profile_count"] == 1
            && report["base"] == reference.case.profile
            && digest(&executable)? == digest(Path::new(CLI))?,
        "Incomplete single-profile kit"
    );
    check_profile(&executable, &selected, &output_pin, reference)
}

fn check_kit(kit: &Path, pin: &str, references: &mut [Reference], plan: &KitPlan) -> Result<()> {
    let executable = kit.join(format!("codecraft{}", env::consts::EXE_SUFFIX));
    ensure!(
        digest(&executable)? == digest(Path::new(CLI))?,
        "Incorrect bundled CLI"
    );
    let list = run(offline(&executable, kit)
        .args(["lite", "kit", "list", "--kit"])
        .arg(kit)
        .args(["--sha256", pin]))?;
    let catalog = read(&kit.join("kit.json"))?;
    let base = plan.base.as_str();
    ensure!(
        list["kit_sha256"] == pin
            && list["profiles"] == catalog["profiles"]
            && catalog["schema_version"] == 2
            && catalog["base"] == base
            && catalog.get("target") == Some(&json!(plan.target))
            && obj(&catalog["profiles"])?.len() == references.len(),
        "Unexpected kit catalog"
    );

    // When deltas exist, exercise one with a temporary donor and the rest
    // after the base is installed. A single-profile board still tests every
    // cold, cached and edited start of its full archive.
    let index = references
        .iter()
        .position(|r| r.case.profile == base)
        .context("Missing kit base")?;
    if references.len() > 1 {
        references.swap(index, 1);
        check_selected_profile(kit, pin, &references[0])?;
    }
    let base_app = kit.join("examples").join(base);
    let base_lock = base_app.join("codecraft.lock");
    let initial = digest(&base_lock)?;
    let profiles = &catalog["profiles"];
    for (i, reference) in references.iter().enumerate() {
        let profile = &reference.case.profile;
        let entry = &profiles[profile];
        ensure!(
            reference.case.matches(entry)
                && entry["bin_sha256"] == reference.original
                && entry["manifest_sha256"] == reference.manifest
                && if profile == base {
                    entry["base_sha256"].is_null()
                } else {
                    entry["base_sha256"] == profiles[base]["tree_sha256"]
                },
            "Unexpected kit reference or delta base for {profile}"
        );
        check_profile(&executable, kit, pin, reference)
            .with_context(|| format!("Kit profile {profile}"))?;
        if i == 0 && profile != base {
            ensure!(
                !base_app.join(".codecraft").try_exists()? && digest(&base_lock)? == initial,
                "Delta installation modified its sibling base"
            );
        }
    }
    let label = if base == WATCHER_BASE {
        "Watcher"
    } else {
        plan.target.as_deref().unwrap_or("ESP-IDF")
    };
    eprintln!(
        "{label} kit passed: profiles={} kit_sha256={pin}",
        references.len()
    );
    Ok(())
}

fn filter(name: &str) -> Result<Option<String>> {
    env::var_os(name)
        .map(|v| {
            v.into_string()
                .map_err(|_| anyhow::anyhow!("Invalid {name}"))
        })
        .transpose()
}

// Exercise the producer selection in the ordinary SDK-free host suite.
#[test]
fn board_kits_require_complete_qualified_profiles() -> Result<()> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let indicator = "esp-idf/sensecap-indicator";
    let mut board = cases(&repo, Some(indicator), None, None)?;
    assert_eq!(board.len(), 6);
    assert!(kit_plan(&board, Some(indicator), false, false)?.is_none());
    assert!(kit_plan(&board, Some(indicator), true, true).is_err());
    assert!(kit_plan(&board, Some(WATCHER), false, true).is_err());
    for variant in ["dx", "gx"] {
        assert!(board.iter().any(|case| {
            case.variant.as_deref() == Some(variant)
                && case.profile == format!("sensecap-indicator--{variant}--touch_read")
        }));
    }
    board.reverse();
    let plan = kit_plan(&board, Some(indicator), false, true)?.unwrap();
    assert_eq!(plan.target.as_deref(), Some(indicator));
    assert_eq!(plan.base, "sensecap-indicator--dx--button_backlight");

    let wio = "esp-idf/wio-tracker-l2";
    let complete = cases(&repo, Some(wio), None, None)?;
    assert_eq!(complete.len(), 2);
    assert_eq!(
        kit_plan(&complete, Some(wio), false, true)?.unwrap().base,
        "wio-tracker-l2--config_demo"
    );
    // Model a board with just one profile for the single-entry kit path.
    let single = cases(&repo, Some(wio), Some("wifi_scan"), None)?;
    assert_eq!(single.len(), 1);
    let plan = kit_plan(&single, Some(wio), false, true)?.unwrap();
    assert_eq!(plan.target.as_deref(), Some(wio));
    assert_eq!(plan.base, "wio-tracker-l2--wifi_scan");

    let input = tempfile::tempdir()?;
    let dir = input.path().canonicalize()?;
    fs::create_dir(dir.join(&plan.base))?;
    fs::write(dir.join(&plan.base).join("marker"), "selected")?;
    assert!(!shared_input(&repo, &dir, Some(wio), &single)?);
    assert!(shared_input(&repo, &dir, None, &single).is_err());
    fs::create_dir(dir.join(&board[0].profile))?;
    assert!(shared_input(&repo, &dir, Some(wio), &single)?);
    let staged = board_input(&dir, &single)?;
    let marker = staged.path().join(&plan.base).join("marker");
    assert_eq!(fs::read_to_string(&marker)?, "selected");
    assert!(!staged.path().join(&board[0].profile).try_exists()?);
    fs::write(marker, "staged")?;
    assert_eq!(
        fs::read_to_string(dir.join(&plan.base).join("marker"))?,
        "selected"
    );
    fs::create_dir(dir.join("unknown--profile"))?;
    assert!(shared_input(&repo, &dir, Some(wio), &single).is_err());
    Ok(())
}

#[test]
fn complete_matrices_keep_the_watcher_base() -> Result<()> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let default = cases(&repo, None, None, None)?;
    let plan = kit_plan(&default, None, false, false)?.unwrap();
    assert_eq!(plan.base, "touch_read");
    assert_eq!(plan.target.as_deref(), Some(WATCHER));

    let p4 = "esp-idf/reterminal-d1001";
    assert!(cases(&repo, Some(p4), None, None).is_err());
    for target in [WATCHER, "all"] {
        let qualified = cases(&repo, Some(target), None, None)?;
        if target == "all" {
            assert_eq!(qualified.len(), 33);
            assert!(qualified.iter().all(|case| case.target != p4));
            assert!(qualified
                .iter()
                .any(|case| case.profile == "wio-tracker-l2--config_demo"));
        }
        let plan = kit_plan(&qualified, Some(target), false, true)?.unwrap();
        assert_eq!(plan.base, "sensecap-watcher--touch_read");
        assert_eq!(
            plan.target.as_deref(),
            (target == WATCHER).then_some(WATCHER)
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires activated ESP-IDF and native toolchain"]
fn watcher_full_and_lite_match() -> Result<()> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let target = filter("CODECRAFT_LITE_TARGET")?;
    let example = filter("CODECRAFT_LITE_EXAMPLE")?;
    let variant = filter("CODECRAFT_LITE_VARIANT")?;
    let selection = cases(
        &repo,
        target.as_deref(),
        example.as_deref(),
        variant.as_deref(),
    )?;
    let output = env::var_os("CODECRAFT_LITE_KIT_OUTPUT").map(PathBuf::from);
    let plan = kit_plan(
        &selection,
        target.as_deref(),
        example.is_some() || variant.is_some(),
        output.is_some(),
    )?;
    let limits = kit_limits()?;
    ensure!(
        plan.is_some() || limits.is_empty(),
        "Archive limits require a kit-producing run"
    );
    let resumable = plan.is_some() && target.is_some();
    let input = env::var_os("CODECRAFT_LITE_KIT_INPUT").map(PathBuf::from);
    let temporary = (plan.is_some() && input.is_none())
        .then(tempfile::tempdir)
        .transpose()?;
    let input = input
        .as_deref()
        .or_else(|| temporary.as_ref().map(|d| d.path()));
    let mut shared = false;
    if let Some(dir) = input {
        ensure!(
            dir.is_absolute() && dir.symlink_metadata()?.is_dir(),
            "Kit input must be an existing absolute directory"
        );
        if plan.is_some() {
            shared = shared_input(&repo, dir, target.as_deref(), &selection)?;
        } else {
            for case in &selection {
                let child = dir.join(&case.profile);
                ensure!(
                    !child.try_exists()? && !child.is_symlink(),
                    "Use a new input profile: {} already exists",
                    case.profile
                );
            }
        }
    }
    let canonical = input.map(Path::canonicalize).transpose()?;
    let input = canonical.as_deref();
    if let Some(dir) = &output {
        let parent = dir
            .parent()
            .context("Missing kit output parent")?
            .canonicalize()?;
        ensure!(
            dir.is_absolute()
                && !dir.try_exists()?
                && !dir.is_symlink()
                && !parent.starts_with(input.context("Missing kit input")?),
            "Use a new absolute kit output path outside the input"
        );
    }
    let keep = env::var_os("CODECRAFT_LITE_KEEP").map(PathBuf::from);
    if let Some(path) = &keep {
        ensure!(
            selection.len() == 1 && path.is_absolute(),
            "Keeping the lab requires a single selected example and a new absolute path"
        );
        ensure!(
            output.as_ref() != Some(path),
            "Keep the lab separate from kit output"
        );
        if let Some(input) = input {
            ensure!(
                !resumable || !input.join(&selection[0].profile).try_exists()?,
                "Keeping a fresh lab is unavailable when resuming a saved pair"
            );
            let parent = path
                .parent()
                .context("Missing lab parent")?
                .canonicalize()?;
            ensure!(!parent.starts_with(input), "Keep the lab outside kit input");
        }
        fs::create_dir(path)?;
    }
    let mut references = vec![];
    let mut failures = vec![];
    for case in &selection {
        let profile = &case.profile;
        let existing = input.map(|dir| dir.join(profile)).filter(|p| p.exists());
        let (status, result) = if let Some(pair) = existing.filter(|_| resumable) {
            eprintln!("Verifying saved {profile}");
            ("resumed", resume(&repo, case, &pair))
        } else {
            eprintln!("Testing {profile}");
            ("passed", exercise(&repo, case, keep.as_deref(), input))
        };
        match result {
            Ok(reference) => {
                eprintln!(
                    "{profile} {status}: original={} edited={} manifest={}",
                    reference.original, reference.edited, reference.manifest
                );
                references.push(reference);
            }
            Err(error) => {
                eprintln!("{profile} failed: {error:#}");
                failures.push(format!("{profile}: {error:#}"));
            }
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    if let Some(plan) = plan {
        let scratch = tempfile::tempdir()?;
        let kit = scratch.path().canonicalize()?.join("kit");
        let input = input.context("Missing kit input")?;
        let staged = shared.then(|| board_input(input, &selection)).transpose()?;
        let pin = create_kit(
            staged.as_ref().map_or(input, |d| d.path()),
            &kit,
            output.as_deref(),
            references.len(),
            &plan,
            &limits,
        )?;
        // Free the temporary raw SDK trees before installing the kit.
        drop(staged);
        drop(temporary);
        check_kit(&kit, &pin, &mut references, &plan)?;
    }
    Ok(())
}
