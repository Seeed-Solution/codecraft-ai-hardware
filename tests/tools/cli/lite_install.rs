//! Opt-in first-use timing. One paced local stream at 50,000,000 bits/s
//! carries the release CLI, locked project and complete archive. No network,
//! DNS, TLS, extra latency, delta donor or cache flush is simulated. Both
//! digests are trusted inputs supplied separately by the operator.

use anyhow::{ensure, Context, Result};
use codecraft::util::{digest, obj, read, s, safe, Unavailable, J};
use serde_json::json;
use std::{
    env,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

struct Transfer {
    start: Instant,
    bytes: u64,
}

impl Transfer {
    fn deliver(&mut self, source: &Path, destination: &Path) -> Result<()> {
        let mut input = File::open(source)?;
        fs::create_dir_all(destination.parent().unwrap())?;
        let mut output = File::create_new(destination)?;
        let mut buf = [0; 65536];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            self.bytes += n as u64;
            // 160 ns per byte. Cumulative deadlines avoid compounding
            // scheduler delays across small files and short final chunks.
            let due = Duration::from_nanos(160 * self.bytes);
            thread::sleep(due.saturating_sub(self.start.elapsed()));
            output.write_all(&buf[..n])?;
        }
        Ok(())
    }
}

fn run(cli: &Path, cwd: &Path, args: &[&str]) -> Result<J> {
    let mut cmd = Command::new(cli);
    cmd.current_dir(cwd).env_clear().env("PATH", "").args(args);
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
    let result = cmd.output()?;
    let mut doc: J = serde_json::from_slice(&result.stdout).context("Invalid copied CLI output")?;
    if result.status.code() == Some(2) {
        let status = match doc["data"]["status"].as_str() {
            Some("not_supported") => "not_supported",
            Some("skipped") => "skipped",
            _ => "not_run",
        };
        return Err(Unavailable(status, doc["data"]["reason"].to_string()).into());
    }
    ensure!(
        result.status.success() && doc["ok"] == true,
        "Lite {} failed: {}",
        args[0],
        doc["error"]["message"]
    );
    Ok(doc["data"].take())
}

fn verify_build(cli: &Path, app: &Path, manifest: &str) -> Result<PathBuf> {
    let build = run(cli, app, &["build-project", "."])?;
    ensure!(
        build["backend"] == "lite" && build["results"][0]["status"] == "passed",
        "Expected the selected offline backend"
    );
    let data = read(&app.join(".codecraft/lite-receipt.json"))?;
    ensure!(
        build["bin"] == data["bin"] && build["image"] == data["image"],
        "Build result differs from receipt"
    );
    let path = PathBuf::from(s(&data["bin"])?).canonicalize()?;
    ensure!(
        data["backend"] == "lite"
            && data["cache_hit"] == false
            && data["manifest_sha256"] == manifest
            && read(&app.join(".codecraft/build-attempt.json"))? == data["attempt"]
            && path.starts_with(app.canonicalize()?.join(".codecraft"))
            && digest(&path)? == data["image"]["sha256"],
        "Invalid first-use receipt or BIN"
    );
    Ok(path)
}

// Sum actual allocated blocks on Unix, counting each path in full even if
// blocks are shared. Bound each entry below by its logical length. Non-Unix
// std lacks physical allocation data, so leave that gate unmeasured there.
#[cfg(unix)]
fn resident(root: &Path) -> Result<Option<u64>> {
    use std::os::unix::fs::MetadataExt;
    let mut bytes = 0;
    for entry in walkdir::WalkDir::new(root) {
        let meta = entry?.metadata()?;
        bytes += meta.len().max(meta.blocks() * 512);
    }
    Ok(Some(bytes))
}

#[cfg(not(unix))]
fn resident(_: &Path) -> Result<Option<u64>> {
    Ok(None)
}

struct Inputs {
    source: PathBuf,
    archive: PathBuf,
    sha256: String,
    manifest: String,
    lock: J,
}

impl Inputs {
    fn trial(
        &self,
        root: &Path,
        transfer: &mut Transfer,
        ms: &mut Option<f64>,
    ) -> Result<Option<u64>> {
        let cli = root.join(format!("codecraft{}", env::consts::EXE_SUFFIX));
        let app = root.join("app");
        let archive = root.join("full.bundle");
        transfer.deliver(Path::new(env!("CARGO_BIN_EXE_codecraft")), &cli)?;
        ensure!(
            digest(&cli)? == self.lock["cli"]["sha256"],
            "CLI differs from lock"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
        }
        for name in obj(&self.lock["files"])?
            .keys()
            .map(String::as_str)
            .chain(["codecraft.lock"])
        {
            transfer.deliver(&safe(&self.source, name)?, &app.join(name))?;
        }
        ensure!(
            read(&app.join("codecraft.lock"))? == self.lock,
            "Lock changed"
        );
        transfer.deliver(&self.archive, &archive)?;
        let plan = run(
            &cli,
            &app,
            &[
                "setup",
                "--backend",
                "lite",
                "--plan",
                "--archive",
                "../full.bundle",
                "--sha256",
                &self.sha256,
            ],
        )?;
        ensure!(
            plan["archive_sha256"] == self.sha256
                && plan["manifest_sha256"] == self.manifest
                && plan["base_sha256"].is_null()
                && plan["cache_hit"] == false,
            "Expected the pinned independent full package"
        );
        let install = run(
            &cli,
            &app,
            &[
                "setup",
                "--backend",
                "lite",
                "--apply",
                "--plan-sha256",
                s(&plan["plan_sha256"])?,
            ],
        )?;
        ensure!(
            install["status"] == "passed" && install["manifest_sha256"] == self.manifest,
            "Invalid installation"
        );
        let lock = run(
            &cli,
            &app,
            &["lock-project", ".", "--toolchain", "--backend", "lite"],
        )?;
        ensure!(
            lock["resolved_toolchain"]["archive_sha256"] == self.sha256
                && lock["origin"] == self.lock["origin"],
            "Unpinned installation"
        );
        fs::remove_file(archive)?;
        let first = verify_build(&cli, &app, &self.manifest)?;
        *ms = Some(transfer.start.elapsed().as_secs_f64() * 1000.);
        let size = resident(root)?;
        // Outside first-use timing, force another offline compile and require
        // an identical fresh BIN. Only remove our own temporary artifact.
        let expected = digest(&first)?;
        fs::remove_file(first)?;
        let second = verify_build(&cli, &app, &self.manifest)?;
        ensure!(digest(&second)? == expected, "Offline rebuild differs");
        Ok(size)
    }
}

#[test]
#[ignore = "requires a locked Watcher export and pinned full release package"]
fn watcher_first_install() -> Result<()> {
    let source = PathBuf::from(env::var("CODECRAFT_INSTALL_PROJECT")?).canonicalize()?;
    let inputs = Inputs {
        lock: read(&safe(&source, "codecraft.lock")?)?,
        source,
        archive: PathBuf::from(env::var("CODECRAFT_INSTALL_ARCHIVE")?).canonicalize()?,
        sha256: env::var("CODECRAFT_INSTALL_SHA256")?,
        manifest: env::var("CODECRAFT_INSTALL_MANIFEST_SHA256")?,
    };
    ensure!(
        inputs.lock["target"] == "esp-idf/sensecap-watcher",
        "Expected Watcher"
    );
    let count = env::var("CODECRAFT_INSTALL_COUNT").map_or(Ok(20usize), |n| n.parse())?;
    ensure!(count > 0, "Positive sample count required");
    let output = PathBuf::from(env::var("CODECRAFT_INSTALL_OUTPUT")?);
    ensure!(
        output.is_absolute()
            && !output
                .parent()
                .context("Output directory")?
                .canonicalize()?
                .starts_with(&inputs.source),
        "Use a new absolute output path outside the project"
    );
    let mut file = File::create_new(output)?;
    let mut report = json!({"schema_version":1,"host":format!("{}-{}", env::consts::ARCH, env::consts::OS),
        "profile":inputs.lock["example"],"install":{"bandwidth_mbps":50,"cold":[]}});
    let mut maximum = None;
    for i in 1..=count {
        let install = &mut report["install"];
        let dir = tempfile::tempdir()?;
        let mut transfer = Transfer {
            start: Instant::now(),
            bytes: 0,
        };
        let mut ms = None;
        let result = inputs.trial(dir.path(), &mut transfer, &mut ms);
        let elapsed = ms.unwrap_or_else(|| transfer.start.elapsed().as_secs_f64() * 1000.);
        let status = match &result {
            Ok(size) => {
                maximum = maximum.max(*size);
                install["resident_bytes"] = json!(maximum);
                install["download_bytes"] = json!(transfer.bytes);
                install["offline_rebuild"] = json!(true);
                "passed"
            }
            Err(err) => {
                install["offline_rebuild"] = if ms.is_some() { json!(false) } else { J::Null };
                err.downcast_ref::<Unavailable>().map_or("failed", |e| e.0)
            }
        };
        eprintln!("paced 50 Mbps {i}/{count} {status} {elapsed:.2} ms, {} bytes, resident upper bound {maximum:?}", transfer.bytes);
        install["cold"]
            .as_array_mut()
            .unwrap()
            .push(json!({"status":status,"duration_ms":elapsed}));
        file.rewind()?;
        file.set_len(0)?;
        serde_json::to_writer_pretty(&file, &report)?;
        file.sync_all()?;
        result?;
    }
    Ok(())
}
