//! Descriptive benchmark reports. Input is an operator's observation, never
//! source-bound evidence or permission to promote a release.
use crate::util::{read, s, J};
use anyhow::{ensure, Result};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Benchmarks {
    schema_version: u32,
    host: String,
    profile: String,
    #[serde(default)]
    install: Install,
    #[serde(default)]
    lite: Builds,
    #[serde(default)]
    full: Builds,
    #[serde(default)]
    ccache: Builds,
    device: Option<Device>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Builds {
    cold: Vec<Sample>,
    edit: Vec<Sample>,
    unchanged: Vec<Sample>,
    recovery: Vec<Sample>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Install {
    download_bytes: Option<u64>,
    resident_bytes: Option<u64>,
    bandwidth_mbps: Option<u32>,
    offline_rebuild: Option<bool>,
    cold: Vec<Sample>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    revision: String,
    environment: String,
    #[serde(default)]
    touch: Vec<Sample>,
    missed: Option<u32>,
    false_touches: Option<u32>,
    #[serde(default)]
    fps_by_second: Vec<u32>,
    app_bytes: Option<u64>,
    stress_seconds: Option<u32>,
    resets: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    status: Outcome,
    duration_ms: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Passed,
    Failed,
    Skipped,
    NotRun,
    NotSupported,
}

fn status(check: Option<bool>) -> &'static str {
    match check {
        Some(true) => "passed",
        Some(false) => "failed",
        None => "not_run",
    }
}

fn aggregate(checks: &[&str]) -> &'static str {
    if checks.contains(&"failed") {
        "failed"
    } else if checks.iter().all(|s| *s == "passed") {
        "passed"
    } else {
        "not_run"
    }
}

fn timings(samples: &[Sample], minimum: usize, limit_ms: Option<u32>) -> Result<J> {
    let mut passed = Vec::new();
    let mut failed = 0;
    let mut skipped = 0;
    let mut not_run = 0;
    let mut not_supported = 0;
    for sample in samples {
        if let Some(ms) = sample.duration_ms {
            ensure!(ms.is_finite() && ms >= 0.0, "Invalid duration_ms");
        }
        match sample.status {
            Outcome::Passed => {
                let ms = sample.duration_ms.unwrap_or_default();
                ensure!(ms > 0.0, "Passed samples require positive duration_ms");
                passed.push(ms);
            }
            Outcome::Failed => failed += 1,
            Outcome::Skipped => skipped += 1,
            Outcome::NotRun => not_run += 1,
            Outcome::NotSupported => not_supported += 1,
        }
    }
    passed.sort_unstable_by(f64::total_cmp);
    let count = passed.len();
    // Nearest rank. Missing, failed and skipped attempts are never zero-time successes.
    let percentile = |p: usize| (count > 0).then(|| passed[(count * p).div_ceil(100) - 1]);
    let p95 = percentile(95);
    let attempted = count + failed;
    let gate = if failed > 0 {
        Some(false)
    } else if count < minimum || count != samples.len() {
        None
    } else {
        Some(limit_ms.is_none_or(|limit| p95.is_some_and(|v| v <= f64::from(limit))))
    };
    Ok(json!({
        "status": status(gate), "minimum":minimum, "limit_ms":limit_ms,
        "passed":count, "failed":failed, "skipped":skipped,
        "not_run":not_run, "not_supported":not_supported,
        "failure_rate": (attempted > 0).then(|| failed as f64 / attempted as f64),
        "p50_ms":percentile(50), "p95_ms":p95, "max_ms":passed.last()
    }))
}

fn builds(group: &Builds, lite: bool) -> Result<J> {
    let cold = timings(&group.cold, 20, lite.then_some(5_000))?;
    let edit = timings(&group.edit, 50, lite.then_some(2_000))?;
    let unchanged = timings(&group.unchanged, 1, lite.then_some(500))?;
    let recovery = timings(&group.recovery, 1, None)?;
    let gate = aggregate(&[
        s(&cold["status"])?,
        s(&edit["status"])?,
        s(&unchanged["status"])?,
        s(&recovery["status"])?,
    ]);
    Ok(json!({"status":gate, "cold":cold, "edit":edit, "unchanged":unchanged, "recovery":recovery}))
}

fn installation(i: &Install) -> Result<J> {
    let mut cold = timings(&i.cold, 20, Some(60_000))?;
    if i.bandwidth_mbps != Some(50) && cold["failed"] == 0 {
        // Retain descriptive timings from other networks without testing a
        // threshold defined for a different link speed.
        cold["status"] = json!("not_run");
    }
    let download = status(i.download_bytes.map(|n| (1..=150_000_000).contains(&n)));
    let resident = status(
        i.resident_bytes
            .map(|n| (1..=750 * 1024 * 1024).contains(&n)),
    );
    let gate = aggregate(&[
        download,
        resident,
        status(i.offline_rebuild),
        s(&cold["status"])?,
    ]);
    Ok(json!({
        "status":gate, "cold":cold, "bandwidth_mbps":i.bandwidth_mbps,
        "download_bytes":i.download_bytes, "download_status":download,
        "resident_bytes":i.resident_bytes, "resident_status":resident,
        "offline_rebuild":i.offline_rebuild
    }))
}

fn observations(device: Option<&Device>) -> Result<J> {
    let Some(d) = device else {
        return Ok(json!({"status":"not_run"}));
    };
    let touch = timings(&d.touch, 200, Some(50))?;
    let min_fps = d.fps_by_second.iter().min().copied();
    let gate = aggregate(&[
        s(&touch["status"])?,
        status(d.missed.map(|n| n == 0)),
        status(d.false_touches.map(|n| n == 0)),
        status(
            min_fps
                .filter(|_| d.fps_by_second.len() >= 60)
                .map(|n| n >= 30),
        ),
        status(d.app_bytes.map(|n| (1..=320 * 1024).contains(&n))),
        status(d.stress_seconds.map(|n| n >= 1800)),
        status(d.resets.map(|n| n == 0)),
    ]);
    Ok(json!({
        "status":gate, "revision":d.revision, "environment":d.environment,
        "touch":touch, "missed":d.missed, "false_touches":d.false_touches,
        "min_fps":min_fps, "fps_seconds":d.fps_by_second.len(),
        "app_bytes":d.app_bytes, "stress_seconds":d.stress_seconds, "resets":d.resets
    }))
}

pub fn report(input: &Path) -> Result<J> {
    let b: Benchmarks = serde_json::from_value(read(input)?)?;
    ensure!(b.schema_version == 1, "Unsupported benchmark schema");
    ensure!(
        !b.host.trim().is_empty() && !b.profile.trim().is_empty(),
        "Missing host or profile"
    );
    if let Some(d) = &b.device {
        for text in [&d.revision, &d.environment] {
            ensure!(
                !text.trim().is_empty() && !text.trim().eq_ignore_ascii_case("unknown"),
                "Device observations require a known revision and environment"
            );
        }
    }
    Ok(json!({
        "schema_version":1, "host":b.host, "profile":b.profile,
        "m2":installation(&b.install)?, "m3":builds(&b.lite, true)?,
        "controls":{"full":builds(&b.full, false)?, "ccache":builds(&b.ccache, false)?},
        "m4":observations(b.device.as_ref())?, "physical_verification":"not_run"
    }))
}
