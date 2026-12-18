//! Opt-in native measurements. See docs/development/watcher-lite.md.
//! Cold means a new application directory with an already installed package.
//! OS file caches stay warm and the ccache control has its own run-local cache.

use anyhow::{ensure, Context, Result};
use codecraft::util::{hash, obj, read, s, safe, Unavailable, J};
use serde_json::json;
use std::{
    env,
    fs::{self, File},
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};
use tempfile::TempDir;

const MAIN: &str = "devices/sensecap-watcher/targets/examples/touch_read/main/main.c";
const FAILURE: &str = "CODECRAFT_BENCH_EXPECTED_ERROR";

struct Bench {
    source: PathBuf,
    package: PathBuf,
    pin: String,
    cache: TempDir,
    samples: J,
    output: File,
}

impl Bench {
    fn fresh_copy(&self) -> Result<TempDir> {
        let app = tempfile::tempdir()?;
        let lock = read(&safe(&self.source, "codecraft.lock")?)?;
        ensure!(
            lock["target"] == "esp-idf/sensecap-watcher" && lock["example"] == "touch_read",
            "Expected a captured Watcher touch_read application"
        );
        // No managed_components, build directories, SDK overrides or prior receipts.
        for (name, sha) in obj(&lock["files"])? {
            let bytes = fs::read(safe(&self.source, name)?)?;
            ensure!(hash(&bytes) == *sha, "Source drift in {name}");
            let dst = app.path().join(name);
            fs::create_dir_all(dst.parent().unwrap())?;
            fs::write(dst, bytes)?;
        }
        fs::copy(
            safe(&self.source, "codecraft.lock")?,
            app.path().join("codecraft.lock"),
        )?;
        Ok(app)
    }

    fn build(&self, app: &Path, mode: &str, phase: &str) -> Result<J> {
        let cli = || {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_codecraft"));
            cmd.current_dir(app);
            cmd
        };
        if matches!(phase, "edit" | "broken" | "recovery") {
            let lock = cli().args(["lock-project", "."]).output()?;
            ensure!(lock.status.success(), "Could not relock the temporary edit");
        }
        let mut cmd = cli();
        if mode == "lite" {
            cmd.args(["lite", "build", ".", "--package"])
                .arg(&self.package)
                .arg("--sha256")
                .arg(&self.pin)
                .env_remove("IDF_PATH")
                .env_remove("IDF_TOOLS_PATH");
        } else {
            cmd.args(["build-project", "."])
                .env("CCACHE_DIR", self.cache.path())
                .env_remove("CCACHE_STATSLOG");
            if mode == "ccache" {
                cmd.env_remove("IDF_CCACHE_ENABLE")
                    .env_remove("CCACHE_DISABLE");
            } else {
                cmd.env("IDF_CCACHE_ENABLE", "0").env("CCACHE_DISABLE", "1");
            }
        }
        let result = cmd.output()?;
        let mut doc: J = serde_json::from_slice(&result.stdout)?;
        let data = &doc["data"];
        if result.status.code() == Some(2) {
            let row = data["results"].get(0).unwrap_or(data);
            let status = match row["status"].as_str() {
                Some("not_supported") => "not_supported",
                Some("skipped") => "skipped",
                _ => "not_run",
            };
            return Err(Unavailable(
                status,
                format!("{mode}/{phase} unavailable: {}", row["reason"]),
            )
            .into());
        }
        if phase == "broken" {
            ensure!(
                result.status.code() == Some(1) && doc["ok"] == false,
                "Invalid source accepted or compiler unavailable"
            );
            let diagnostic = if mode == "lite" {
                doc.to_string()
            } else {
                fs::read_to_string(safe(app, s(&data["results"][0]["log"])?)?)?
            };
            ensure!(
                diagnostic.contains(FAILURE),
                "Missing intentional GCC error"
            );
        } else {
            ensure!(
                result.status.success() && doc["ok"] == true,
                "{mode}/{phase} exited with {}: {}",
                result.status,
                doc["error"]["message"]
                    .as_str()
                    .or_else(|| data["reason"].as_str())
                    .or_else(|| data["results"][0]["reason"].as_str())
                    .unwrap_or("build failed")
            );
        }
        Ok(doc["data"].take())
    }

    fn sample(
        &mut self,
        app: &Path,
        mode: &str,
        phase: &str,
        marker: &str,
        reference: &mut Option<String>,
    ) -> Result<()> {
        let start = Instant::now();
        let result = self.build(app, mode, phase);
        let ms = start.elapsed().as_secs_f64() * 1000.;
        // Independent artifact checks run after the CLI has finished publishing
        // its receipt, outside the measured interval.
        let checked = result.and_then(|data| {
            if phase == "broken" {
                return Ok(());
            }
            let path = if mode == "lite" {
                ensure!(
                    data["cache_hit"] == (phase == "unchanged"),
                    "Unexpected cache decision"
                );
                PathBuf::from(s(&data["bin"])?)
            } else {
                let cache = &data["results"][0]["build_metrics"]["ccache"];
                ensure!(
                    cache["configured"] == (mode == "ccache"),
                    "Wrong control toolchain"
                );
                app.join(".codecraft/builds/sensecap-watcher/touch_read/touch_read.bin")
            };
            ensure!(
                path.canonicalize()?.starts_with(app.canonicalize()?),
                "Unexpected output directory"
            );
            let bin = fs::read(path)?;
            ensure!(!bin.is_empty(), "Empty BIN");
            let digest = hash(&bin);
            if mode == "lite" {
                ensure!(digest == data["image"]["sha256"], "Receipt mismatch");
            }
            if !marker.is_empty() {
                ensure!(
                    bin.windows(marker.len()).any(|v| v == marker.as_bytes()),
                    "Missing current edit in BIN"
                );
            }
            ensure!(
                *reference.get_or_insert_with(|| digest.clone()) == digest,
                "Different BIN for identical inputs"
            );
            Ok(())
        });
        if phase == "broken" && checked.is_ok() {
            return Ok(());
        }
        let key = if phase == "broken" { "recovery" } else { phase };
        let status = match &checked {
            Ok(()) => "passed",
            Err(err) => err.downcast_ref::<Unavailable>().map_or("failed", |e| e.0),
        };
        eprintln!("{mode} {phase} {status} {ms:.2} ms");
        self.samples[mode][key].as_array_mut().unwrap().push(json!({
            "status":status, "duration_ms":ms
        }));
        // Keep all collected attempts, including the first failure.
        self.output.rewind()?;
        self.output.set_len(0)?;
        serde_json::to_writer_pretty(&self.output, &self.samples)?;
        self.output.flush()?;
        checked
    }
}

fn count(name: &str, default: usize) -> Result<usize> {
    let value = env::var(name).map_or(Ok(default), |n| n.parse())?;
    ensure!(value > 0, "{name} must be positive");
    Ok(value)
}

#[test]
#[ignore = "needs a captured Watcher project, matching release CLI and pinned native package"]
fn watcher_build_performance() -> Result<()> {
    let source = PathBuf::from(env::var("CODECRAFT_BENCH_PROJECT")?).canonicalize()?;
    let package = PathBuf::from(env::var("CODECRAFT_BENCH_PACKAGE")?).canonicalize()?;
    let pin = env::var("CODECRAFT_BENCH_SHA256")?;
    let output = PathBuf::from(env::var("CODECRAFT_BENCH_OUTPUT")?);
    ensure!(output.is_absolute(), "Use an absolute output path");
    let parent = output
        .parent()
        .context("Missing output directory")?
        .canonicalize()?;
    ensure!(
        !parent.starts_with(&source) && !parent.starts_with(&package),
        "Keep results separate from inputs"
    );
    let cold = count("CODECRAFT_BENCH_COLD", 20)?;
    let edits = count("CODECRAFT_BENCH_EDIT", 50)?;
    let mut bench = Bench {
        source,
        package,
        pin,
        cache: tempfile::tempdir()?,
        output: File::create_new(output)?,
        samples: json!({"schema_version":1,"profile":"touch_read",
            "host":format!("{}-{}",env::consts::ARCH,env::consts::OS)}),
    };
    let mut modes = vec!["lite"];
    if env::var("CODECRAFT_BENCH_CONTROLS").as_deref() == Ok("1") {
        modes.extend(["full", "ccache"]);
    }
    for mode in &modes {
        bench.samples[*mode] = json!({"cold":[],"edit":[],"unchanged":[],"recovery":[]});
    }
    let mut apps = Vec::new();
    let mut original = None;
    for _ in 0..cold {
        apps.clear();
        for mode in &modes {
            let app = bench.fresh_copy()?;
            bench.sample(app.path(), mode, "cold", "", &mut original)?;
            apps.push((*mode, app));
        }
        modes.rotate_left(1);
    }
    let main = fs::read_to_string(apps[0].1.path().join(MAIN))?;
    let entry = regex::Regex::new(r"\bvoid\s+app_main\s*\(\s*void\s*\)\s*\{")?;
    let (head, tail) = main.split_at(entry.find(&main).context("Missing app_main")?.end());
    for i in 0..=edits {
        let marker = format!("watcher-bench-{i:08}");
        // Force actual, observable bytes into the application image.
        let changed =
            format!("{head}\nstatic volatile char bench[] = \"{marker}\"; (void)bench[0];\n{tail}");
        let mut reference = None;
        for (mode, app) in &apps {
            let path = app.path().join(MAIN);
            if i == edits {
                fs::write(&path, format!("#error {FAILURE}\n{main}"))?;
                bench.sample(app.path(), mode, "broken", "", &mut reference)?;
                fs::write(path, &changed)?;
                bench.sample(app.path(), mode, "recovery", &marker, &mut reference)?;
            } else {
                fs::write(path, &changed)?;
                bench.sample(app.path(), mode, "edit", &marker, &mut reference)?;
                bench.sample(app.path(), mode, "unchanged", &marker, &mut reference)?;
            }
        }
        apps.rotate_left(1);
    }
    Ok(())
}
