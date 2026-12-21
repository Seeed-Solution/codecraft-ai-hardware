//! Opt-in acceptance for a trusted, locally produced, pristine v2 kit.
//! CODECRAFT_LITE_RELEASE_KIT=/absolute/kit cargo test --locked --release
//! -p codecraft --test lite_registry_matrix -- --ignored --nocapture
//! One sample per profile. OS caches remain warm. No network benchmarks.
use anyhow::{ensure, Context, Result};
use codecraft::util::{arr, digest, hash, obj, read, s, safe, write, J};
use ed25519_dalek::SigningKey;
use serde_json::json;
use std::{
    env, fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

const MARKER: &str = "codecraft-lite-registry-acceptance-edit";

fn setting(name: &str) -> Result<Option<String>> {
    env::var_os(name)
        .map(|v| {
            v.into_string()
                .map_err(|_| anyhow::anyhow!("Invalid {name}"))
        })
        .transpose()
}

fn positive(name: &str) -> Result<Option<u64>> {
    setting(name)?
        .map(|v| v.parse::<NonZeroU64>().map(NonZeroU64::get))
        .transpose()
        .with_context(|| format!("{name} must be a positive integer"))
}

// Invoke only the matching test CLI, with no inherited SDK, registry, home
// directory or compiler search paths. OS-level network isolation is separate.
fn cli(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codecraft"));
    cmd.current_dir(root).env_clear().env("PATH", "").args(args);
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
            cmd.env(name, value);
        }
    }
    cmd
}

fn run(cmd: &mut Command) -> Result<J> {
    let output = cmd.output()?;
    let mut result: J = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("Expected CLI JSON, got {}", output.status))?;
    ensure!(
        output.status.success() && result["schema_version"] == 2 && result["ok"] == true,
        "codecraft {:?} exited {}: {}",
        cmd.get_args()
            .take_while(|a| !a.to_string_lossy().starts_with('-'))
            .collect::<Vec<_>>(),
        output.status,
        result["error"]["message"]
            .as_str()
            .or_else(|| result["data"]["reason"].as_str())
            .or_else(|| result["data"]["results"][0]["reason"].as_str())
            .unwrap_or("invalid CLI result")
    );
    Ok(result["data"].take())
}

fn stage(root: &Path, kit: &Path, pin: &str) -> Result<J> {
    let channel = setting("CODECRAFT_LITE_RELEASE_CHANNEL")?.unwrap_or_else(|| "preview".into());
    let generation = positive("CODECRAFT_LITE_RELEASE_GENERATION")?.unwrap_or(1);
    let release = root.join("release");
    let staged = run(cli(root, &["lite", "registry", "stage", "--kit"])
        .arg(kit)
        .args([
            "--kit-sha256",
            pin,
            "--channel",
            &channel,
            "--generation",
            &generation.to_string(),
            "--output",
        ])
        .arg(&release))?;
    let index = release.join("index.json");
    let index_sha = digest(&index)?;
    let doc = read(&index)?;
    ensure!(
        staged["index_sha256"] == index_sha
            && staged["kit_sha256"] == pin
            && doc["kit"] == read(&kit.join("kit.json"))?
            && doc["channel"] == channel
            && doc["generation"] == generation
            && staged["profile_count"] == obj(&doc["kit"]["profiles"])?.len(),
        "Staging changed the kit or release identity"
    );

    // The synthetic seed never leaves this disposable directory. Derive the
    // expected public key independently of the signing command's response.
    let synthetic = [0x3a; 32];
    let public: String = SigningKey::from_bytes(&synthetic)
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let seed = tempfile::NamedTempFile::new_in(root)?.into_temp_path();
    fs::write(&seed, synthetic)?;
    let signature = release.join("index.sig");
    let signed = run(cli(root, &["lite", "registry", "sign", "--index"])
        .arg(&index)
        .args(["--index-sha256", &index_sha, "--key"])
        .arg(&seed)
        .arg("--output")
        .arg(&signature))?;
    seed.close()?;
    ensure!(
        signed["public_key"] == public && signed["index_sha256"] == index_sha,
        "Unexpected signer or index"
    );
    let verified = run(cli(root, &["lite", "registry", "verify", "--index"])
        .arg(index)
        .arg("--signature")
        .arg(signature)
        .args([
            "--public-key",
            &public,
            "--channel",
            &channel,
            "--min-generation",
            &generation.to_string(),
        ]))?;
    ensure!(
        verified["channel"] == channel
            && verified["generation"] == generation
            && verified["index_sha256"] == index_sha
            && verified["profile_count"] == staged["profile_count"],
        "Verification reported a different release"
    );
    write(
        &root.join("trust.json"),
        &json!({
            "schema_version":1, "source":release, "cache":root.join("cache"),
            "public_key":public, "channel":channel, "min_generation":generation
        }),
    )?;
    Ok(doc)
}

fn select(cmd: &mut Command, entry: &J) -> Result<()> {
    cmd.args([
        "--target",
        s(&entry["target"])?,
        "--example",
        s(&entry["example"])?,
    ]);
    if let Some(variant) = entry["variant"].as_str() {
        cmd.args(["--variant", variant]);
    }
    Ok(())
}

fn matches(report: &J, entry: &J) -> bool {
    ["target", "example", "variant"]
        .iter()
        .all(|key| report.get(*key) == Some(&entry[*key]))
}

fn list(root: &Path, index: &J, pin: &str, offline: bool) -> Result<()> {
    let mut cmd = cli(
        root,
        &["lite", "registry", "list", "--config", "trust.json"],
    );
    if offline {
        cmd.arg("--offline");
    }
    let report = run(&mut cmd)?;
    ensure!(
        report["profiles"] == index["kit"]["profiles"]
            && report["index_sha256"] == pin
            && report["offline"] == offline
            && report["status"] == "passed",
        "Registry listing did not match the entire staged kit"
    );
    Ok(())
}

fn fetch(root: &Path, name: &str, entry: &J, bytes: u64, offline: bool) -> Result<f64> {
    let mut cmd = cli(
        root,
        &["lite", "registry", "fetch", "--config", "trust.json"],
    );
    select(&mut cmd, entry)?;
    if offline {
        cmd.arg("--offline");
    }
    let start = Instant::now();
    let report = run(&mut cmd)?;
    let ms = start.elapsed().as_secs_f64() * 1000.;
    ensure!(
        report["profile"] == name
            && matches(&report, entry)
            && report["offline"] == offline
            && report["cache_hit"] == offline
            && report["transferred_bytes"] == bytes
            && report["archive_sha256"] == entry["archive_sha256"]
            && report["blob_count"] == if entry["base_sha256"].is_null() { 2 } else { 3 },
        "Unexpected registry fetch for {name}, expected {bytes} bytes"
    );
    Ok(ms)
}

fn build(app: &Path, lock: &J, cached: bool, edited: bool) -> Result<(String, f64)> {
    let start = Instant::now();
    let report = run(&mut cli(app, &["build-project", "."]))?;
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let rows = arr(&report["results"])?;
    ensure!(
        report["backend"] == "lite"
            && matches(&report, lock)
            && report["resolved_toolchain"] == lock["resolved_toolchain"]
            && report["project_source_digest"] == lock["source_digest"]
            && report["cache_hit"] == cached
            && report["device_verification"] == "not_run"
            && rows.len() == 1
            && rows[0]["status"] == "passed"
            && matches(&rows[0], lock),
        "Unexpected Lite build result"
    );
    let path = Path::new(s(&report["bin"])?);
    ensure!(
        path.is_absolute() && path.canonicalize()?.starts_with(app.canonicalize()?),
        "Expected a project-local application BIN"
    );
    let bin = fs::read(path)?;
    let sha = hash(&bin);
    ensure!(
        !bin.is_empty()
            && report["image"]["sha256"] == sha
            && bin.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()) == edited,
        "BIN does not reflect the current source and receipt"
    );
    Ok((sha, ms))
}

fn edit(app: &Path, lock: &J) -> Result<()> {
    let device = s(&lock["target"])?
        .strip_prefix("esp-idf/")
        .context("Expected ESP-IDF")?;
    let example = s(&lock["example"])?;
    let relative = format!("devices/{device}/targets/examples/{example}/main/main.c");
    let path = safe(app, &relative)?;
    let mut source = fs::read_to_string(&path)?;
    ensure!(
        hash(source.as_bytes()) == lock["files"][&relative],
        "Unreviewed source"
    );
    let entry = regex::Regex::new(r"\bvoid\s+app_main\s*\(\s*void\s*\)\s*\{")?;
    let at = entry.find(&source).context("Missing app_main")?.end();
    source.insert_str(
        at,
        &format!(
            "\n    static volatile char registry_edit[] = \"{MARKER}\"; (void)registry_edit[0];"
        ),
    );
    fs::write(path, source)?;
    let check = cli(app, &["verify-project", "."]).output()?;
    let result: J = serde_json::from_slice(&check.stdout)?;
    ensure!(
        check.status.code() == Some(1) && result["data"]["drift"] == json!([relative]),
        "The controlled edit was not the sole change"
    );
    Ok(())
}

fn exercise(root: &Path, kit: &Path, name: &str, entry: &J) -> Result<J> {
    fetch(root, name, entry, 0, true)?;
    let scratch = tempfile::tempdir_in(root)?;
    let app = scratch.path().join("app");
    let mut cmd = cli(
        root,
        &[
            "new",
            "--backend",
            "lite",
            "--lite-config",
            "trust.json",
            "--offline",
        ],
    );
    select(&mut cmd, entry)?;
    let start = Instant::now();
    let new = run(cmd.arg("--output").arg(&app))?;
    let new_ms = start.elapsed().as_secs_f64() * 1000.;
    let lock = read(&app.join("codecraft.lock"))?;
    let mut expected = read(&kit.join("examples").join(name).join("codecraft.lock"))?;
    expected["resolved_toolchain"] = lock["resolved_toolchain"].clone();
    ensure!(
        new["profile"] == name
            && matches(&new, entry)
            && new["backend"] == "lite"
            && new["cache_hit"] == true
            && new["transferred_bytes"] == 0
            && new["offline"] == true
            && new["source_digest"] == lock["source_digest"]
            && lock == expected
            && new["toolchain"] == lock["resolved_toolchain"]
            && new["toolchain"]["manifest_sha256"] == entry["manifest_sha256"]
            && !app.join(".codecraft/lite-receipt.json").try_exists()?,
        "Offline new changed the template, failed to bind the SDK or built prematurely"
    );
    // The installed application must remain usable after the shared cache
    // moves. Restore it only for the next profile's offline installation.
    let cache = root.join("cache");
    let parked = root.join("parked");
    fs::rename(&cache, &parked)?;
    let (original, build_ms) = build(&app, &lock, false, false)?;
    ensure!(
        entry["bin_sha256"] == original,
        "First BIN differs from the producer"
    );
    edit(&app, &lock)?;
    let start = Instant::now();
    let updated = run(&mut cli(&app, &["lock-project", "."]))?;
    let lock_ms = start.elapsed().as_secs_f64() * 1000.;
    ensure!(
        updated["origin"] == lock["origin"]
            && updated["resolved_toolchain"] == lock["resolved_toolchain"]
            && updated["source_digest"] != lock["source_digest"],
        "Reviewed edit must preserve the original import and bound SDK"
    );
    let (edited, rebuild_ms) = build(&app, &updated, false, true)?;
    let (cached, unchanged_ms) = build(&app, &updated, true, true)?;
    ensure!(
        edited != original && cached == edited,
        "Stale or unstable edited BIN"
    );
    fs::rename(parked, cache)?;
    scratch.close()?;
    Ok(json!({
        "profile":name, "target":entry["target"], "example":entry["example"], "variant":entry["variant"],
        "original_sha256":original, "edited_sha256":edited, "new_ms":new_ms,
        "build_ms":build_ms, "edit_ms":lock_ms + rebuild_ms, "unchanged_ms":unchanged_ms
    }))
}

fn distribution(samples: &[J], phase: &str) -> Result<J> {
    let mut values = samples
        .iter()
        .map(|v| v[phase].as_f64().context("Missing timing"))
        .collect::<Result<Vec<_>>>()?;
    values.sort_unstable_by(f64::total_cmp);
    let rank = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
    Ok(json!({"p50":rank(50), "p95":rank(95), "max":rank(100)}))
}

#[test]
#[ignore = "requires a trusted pristine Lite release kit produced with this exact CLI"]
fn signed_registry_offline_matrix() -> Result<()> {
    let kit = PathBuf::from(env::var("CODECRAFT_LITE_RELEASE_KIT")?);
    ensure!(
        kit.is_absolute() && kit.symlink_metadata()?.is_dir(),
        "Use an absolute kit directory"
    );
    let catalog = kit.join("kit.json");
    ensure!(
        catalog.symlink_metadata()?.is_file(),
        "Expected a regular kit.json"
    );
    let kit_pin = digest(&catalog)?;
    if let Some(expected) = setting("CODECRAFT_LITE_RELEASE_SHA256")? {
        ensure!(kit_pin == expected, "Unexpected kit.json SHA-256");
    }
    let budgets = [
        ("new_ms", positive("CODECRAFT_LITE_MAX_NEW_MS")?),
        ("build_ms", positive("CODECRAFT_LITE_MAX_BUILD_MS")?),
        ("edit_ms", positive("CODECRAFT_LITE_MAX_EDIT_MS")?),
        ("unchanged_ms", positive("CODECRAFT_LITE_MAX_UNCHANGED_MS")?),
    ];
    let temp = env::temp_dir().canonicalize()?;
    ensure!(
        !temp.starts_with(kit.canonicalize()?),
        "Keep temporary files outside the kit"
    );
    for parent in temp.ancestors() {
        ensure!(
            !parent.join(".git").try_exists()?,
            "The synthetic signing fixture requires a temporary directory outside Git"
        );
    }
    let tmp = tempfile::tempdir_in(temp)?;
    let root = tmp.path().canonicalize()?;
    let index = stage(&root, &kit, &kit_pin)?;
    let pin = digest(&root.join("release/index.json"))?;
    list(&root, &index, &pin, false)?;
    let profiles = obj(&index["kit"]["profiles"])?;
    let base = s(&index["kit"]["base"])?;
    let base_bytes = profiles[base]["archive_bytes"]
        .as_u64()
        .context("Missing base bytes")?;
    let mut queue = Vec::new();
    // A delta first must fetch the base. All other profiles, including the
    // base itself, must reuse the SDK without downloading it a second time.
    let mut names: Vec<_> = profiles.keys().collect();
    names.sort_by_key(|name| name.as_str() == base);
    for name in names {
        let entry = &profiles[name];
        let mut bytes = index["projects"][name]["bytes"]
            .as_u64()
            .context("Missing template bytes")?;
        if queue.is_empty() {
            bytes += base_bytes;
        }
        if name != base {
            bytes += entry["archive_bytes"]
                .as_u64()
                .context("Missing SDK bytes")?;
        }
        let fetch_ms = fetch(&root, name, entry, bytes, false)?;
        queue.push((name, bytes, fetch_ms));
    }

    // Remove the only registry source before offline commands. Every project
    // has a fresh installation and cannot borrow another project's build.
    fs::remove_dir_all(root.join("release"))?;
    list(&root, &index, &pin, true)?;
    let mut samples = Vec::new();
    let mut violations = Vec::new();
    for (name, bytes, fetch_ms) in queue {
        let mut sample = exercise(&root, &kit, name, &profiles[name])
            .with_context(|| format!("Offline profile {name}"))?;
        sample["transferred_bytes"] = json!(bytes);
        sample["fetch_ms"] = json!(fetch_ms);
        for (phase, limit) in budgets {
            let ms = sample[phase].as_f64().context("Missing timing")?;
            if let Some(max) = limit.filter(|max| ms > *max as f64) {
                violations.push(format!("{name} {phase}={ms:.3} > {max}"));
            }
        }
        println!("LITE_REGISTRY_SAMPLE {sample}");
        samples.push(sample);
    }
    ensure!(
        !samples.is_empty() && samples.len() == profiles.len(),
        "Incomplete registry matrix"
    );
    let mut summary = json!({
        "schema_version":1, "host":index["kit"]["host"], "cli_sha256":index["kit"]["cli_sha256"],
        "kit_sha256":kit_pin, "index_sha256":pin,
        "channel":index["channel"], "generation":index["generation"], "profiles":samples.len(),
        "device_verification":"not_run", "violations":violations, "limits":{}, "timings":{}
    });
    for (phase, budget) in budgets {
        summary["limits"][phase] = json!(budget);
        summary["timings"][phase] = distribution(&samples, phase)?;
    }
    summary["timings"]["fetch_ms"] = distribution(&samples, "fetch_ms")?;
    println!("LITE_REGISTRY_SUMMARY {summary}");
    ensure!(
        violations.is_empty(),
        "Performance limits exceeded: {}",
        violations.join(", ")
    );
    tmp.close()?;
    println!("LITE_REGISTRY_MATRIX passed profiles={}", samples.len());
    Ok(())
}
