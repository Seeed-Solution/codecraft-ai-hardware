use serde_json::{json, Value};
use std::{fs, process::Command};

fn run(input: &str) -> anyhow::Result<Value> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("samples.json");
    fs::write(&path, input).unwrap();
    codecraft::lite_metrics::report(&path)
}

fn report(input: &Value) -> Value {
    run(&input.to_string()).unwrap()
}

fn samples(n: usize, ms: u32) -> Vec<Value> {
    vec![json!({"status":"passed","duration_ms":ms}); n]
}

fn base() -> Value {
    json!({"schema_version":1,"host":"fixture-host","profile":"synthetic"})
}

fn builds() -> Value {
    json!({
        "cold":samples(20,5000), "edit":samples(50,2000),
        "unchanged":samples(1,500), "recovery":samples(1,1000)
    })
}

#[test]
fn report_command_distinguishes_generation_from_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("raw observations.json");
    let mut b = base();
    b["lite"] = json!({"edit":[{"status":"failed"}]});
    fs::write(&path, b.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_codecraft"))
        .args(["lite", "report", "--input"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["m3"]["status"], "failed");
    assert_eq!(envelope["data"]["physical_verification"], "not_run");
}

#[test]
fn empty_groups_are_unmeasured_even_with_successful_controls() {
    let mut b = base();
    b["full"] = builds();
    b["full"]["cold"] = json!(samples(20, 35_000));
    let r = report(&b);
    for key in ["m2", "m3", "m4"] {
        assert_eq!(r[key]["status"], "not_run");
    }
    assert_eq!(r["controls"]["full"]["status"], "passed");
    assert_eq!(r["controls"]["ccache"]["status"], "not_run");
    assert!(r["m3"]["cold"]["p95_ms"].is_null());
    assert!(r["m3"]["cold"]["failure_rate"].is_null());
}

#[test]
fn nearest_rank_statistics_include_the_slowest_success_and_gate_independently() {
    let mut b = base();
    b["lite"] = builds();
    b["lite"]["cold"][0]["duration_ms"] = json!(80_000);
    for n in 1..=10 {
        b["lite"]["cold"][n]["duration_ms"] = json!(100.5);
    }
    let r = report(&b);
    assert_eq!(r["m3"]["status"], "passed");
    assert_eq!(r["m3"]["cold"]["p50_ms"], 100.5);
    assert_eq!(r["m3"]["cold"]["p95_ms"], 5000.0);
    assert_eq!(r["m3"]["cold"]["max_ms"], 80_000.0);
    b["lite"]["cold"][1]["duration_ms"] = json!(5000.01);
    b["lite"]["edit"] = json!(samples(49, 123));
    b["lite"]["unchanged"][0]["duration_ms"] = json!(500.01);
    let r = report(&b);
    assert_eq!(r["m3"]["status"], "failed");
    assert_eq!(r["m3"]["cold"]["status"], "failed");
    assert_eq!(r["m3"]["edit"]["status"], "not_run");
    assert_eq!(r["m3"]["unchanged"]["status"], "failed");
}

#[test]
fn failures_and_non_attempts_are_visible_even_after_enough_successes() {
    let mut b = base();
    b["lite"] = builds();
    b["lite"]["recovery"] = json!([
        {"status":"passed","duration_ms":10},
        {"status":"failed","duration_ms":5},
        {"status":"skipped"},{"status":"not_run"},{"status":"not_supported"}
    ]);
    let r = report(&b);
    let group = &r["m3"]["recovery"];
    assert_eq!(r["m3"]["status"], "failed");
    assert_eq!(group["p50_ms"], 10.0);
    assert_eq!(group["failure_rate"], 0.5);
    for key in ["failed", "skipped", "not_run", "not_supported"] {
        assert_eq!(group[key], 1);
    }
    b["lite"]["recovery"].as_array_mut().unwrap().remove(1);
    assert_eq!(report(&b)["m3"]["status"], "not_run");
}

#[test]
fn install_uses_decimal_download_binary_resident_and_matching_network() {
    let mut b = base();
    b["install"] = json!({
        "cold":samples(20,60_000),"download_bytes":150_000_000,
        "resident_bytes":786_432_000,"bandwidth_mbps":50,"offline_rebuild":true
    });
    assert_eq!(report(&b)["m2"]["status"], "passed");
    for (field, value, expected) in [
        ("bandwidth_mbps", json!(100), "not_run"),
        ("download_bytes", json!(150_000_001), "failed"),
        ("resident_bytes", json!(786_432_001), "failed"),
        ("offline_rebuild", json!(false), "failed"),
        ("cold", json!(samples(19, 60_000)), "not_run"),
        ("cold", json!(samples(20, 60_001)), "failed"),
    ] {
        let mut modified = b.clone();
        modified["install"][field] = value;
        assert_eq!(report(&modified)["m2"]["status"], expected, "{field}");
    }
}

#[test]
fn submitted_device_observations_never_promote_hardware_evidence() {
    let mut b = base();
    b["device"] = json!({
        "revision":"synthetic","environment":"test fixture","touch":samples(200,50),
        "missed":0,"false_touches":0,"fps_by_second":vec![30;60],
        "app_bytes":327_680,"stress_seconds":1800,"resets":0
    });
    let r = report(&b);
    assert_eq!(r["m4"]["status"], "passed");
    assert_eq!(r["physical_verification"], "not_run");
    let mut fps = vec![31; 60];
    fps[4] = 29;
    for (field, value, expected) in [
        ("fps_by_second", json!(fps), "failed"),
        ("fps_by_second", json!(vec![31; 59]), "not_run"),
        ("touch", json!(samples(199, 30)), "not_run"),
        ("touch", json!(samples(200, 51)), "failed"),
        ("missed", json!(1), "failed"),
        ("false_touches", json!(1), "failed"),
        ("stress_seconds", json!(1799), "failed"),
        ("resets", json!(1), "failed"),
        ("app_bytes", json!(327_681), "failed"),
    ] {
        let mut modified = b.clone();
        modified["device"][field] = value;
        assert_eq!(report(&modified)["m4"]["status"], expected, "{field}");
    }
}

#[test]
fn rejects_unknown_duplicate_or_ill_typed_metrics() {
    for invalid in [
        json!({"lite":{"cold":[{"status":"passed"}]}}),
        json!({"lite":{"cold":[{"status":"passed","duration_ms":-1}]}}),
        json!({"lite":{"cold":[{"status":"unchecked","duration_ms":1}]}}),
        json!({"lite":{"edit_ms":[]}}),
        json!({"install":{"download_bytes":1.5}}),
        json!({"device":{"revision":"unknown","environment":"test"}}),
        json!({"schema_version":2}),
    ] {
        let mut b = base();
        b.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        assert!(run(&b.to_string()).is_err(), "{b}");
    }
    let duplicated =
        r#"{"schema_version":1,"host":"x","profile":"p","lite":{"edit":[],"edit":[]}}"#;
    assert!(run(duplicated).is_err());
}
