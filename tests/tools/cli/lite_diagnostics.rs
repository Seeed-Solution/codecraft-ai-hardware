//! Synthetic UART messages from devices/sensecap-watcher/targets/examples/touch_read/main/main.c.
use serde_json::{json, Value};
use std::{fmt::Write, fs, process::Command};

fn diagnostics(input: &str, success: bool) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("touch capture.log");
    fs::write(&file, input).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codecraft"))
        .current_dir(dir.path())
        .args(["lite", "diagnostics", "--input"])
        .arg(&file)
        .output()
        .unwrap();
    let body: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(
        out.status.code(),
        Some(i32::from(!success)),
        "Last line {:?}: {body}",
        input.lines().next_back()
    );
    assert_eq!(body["ok"], success);
    assert_eq!(fs::read_to_string(file).unwrap(), input);
    if success {
        assert_eq!(body["data"]["status"], "passed");
        assert_eq!(body["data"]["device_verification"], "not_run");
        assert_eq!(body["data"]["visible_latency"], "not_run");
    } else {
        assert_eq!(body["error"]["type"], "contract");
    }
    body["data"].clone()
}

// The last completion ends the sweep just after 60 s and is outside the bins.
const SUMMARY: &str =
    "I (61010) touch_read: full frames=1801 elapsed_us=60010000 fps_x100=3001 frame_p95_ms=34\n";

fn sweep() -> String {
    let mut log = SUMMARY.to_owned();
    for i in (0..60).step_by(10) {
        writeln!(
            log,
            "I (61011) touch_read: full seconds[{i}]=30,30,30,30,30,30,30,30,30,30"
        )
        .unwrap();
    }
    log
}

#[test]
fn two_hundred_fast_dma_samples_do_not_measure_visible_latency() {
    let mut log = String::from("I (1000) touch_read: touch the screen\r\n");
    for i in 1..=200 {
        // Opposite order ensures each percentile is calculated independently.
        writeln!(log, "\x1b[0;32mI ({}) touch_read: feedback sample_to_submit_us={} sample_to_dma_us={}\x1b[0m\r",
            1000 + i * 200, 201 - i, 1000 + i).unwrap();
    }
    log.push_str(&sweep());
    let data = diagnostics(&log, true);
    assert_eq!(data["dma_samples"], 200);
    assert_eq!(data["sample_to_submit_p95_us"], 190);
    assert_eq!(data["sample_to_dma_p95_us"], 1190);
    assert_eq!(data["frame_completion"], "measured");
    assert_eq!(data["fps_by_second"], json!(vec![30; 60]));
    assert_eq!(data["seconds_observed"], 60);
    assert_eq!(data["min_fps"], 30);
    assert_eq!(data["seconds_below_30"], 0);
}

#[test]
fn one_slow_second_is_visible_despite_the_average() {
    let log = sweep().replace("seconds[40]=30,30", "seconds[40]=29,31");
    let data = diagnostics(&log, true);
    assert_eq!(data["fps_by_second"][40], 29);
    assert_eq!(data["fps_by_second"][41], 31);
    assert_eq!(data["min_fps"], 29);
    assert_eq!(data["seconds_below_30"], 1);
}

#[test]
fn missing_rows_and_feedback_are_unknown_even_with_a_summary() {
    let log = sweep()
        .lines()
        .filter(|line| !line.contains("seconds[20]"))
        .collect::<Vec<_>>()
        .join("\n");
    let data = diagnostics(&log, true);
    assert_eq!(data["frame_completion"], "not_run");
    assert_eq!(data["seconds_observed"], 50);
    let mut expected = vec![json!(30); 60];
    expected[20..30].fill(Value::Null);
    assert_eq!(data["fps_by_second"], json!(expected));
    assert_eq!(data["dma_samples"], 0);
    for key in [
        "min_fps",
        "seconds_below_30",
        "sample_to_submit_p95_us",
        "sample_to_dma_p95_us",
    ] {
        assert_eq!(data.get(key), Some(&Value::Null), "{key}");
    }
}

#[test]
fn memory_low_water_marks_and_error_counters_are_independent() {
    let data = diagnostics(concat!(
        "I (10) boot: Starting scheduler\n",
        "I (1000) touch_read: memory internal_free=12000 internal_min=8000 largest=7000 psram_free=10000 display_stack_min=500\n",
        "W (2000) touch_read: touch sample failed: ESP_FAIL\n",
        "I (3000) touch_read: alive, count=1 errors=1 touch_stack_min=600\n",
        "W (4000) touch_read: touch sample failed: ESP_FAIL\n",
        "I (5000) touch_read: alive, count=0 errors=7 touch_stack_min=550\n",
        "I (11000) touch_read: memory internal_free=10000 internal_min=7000 largest=8000 psram_free=11000 display_stack_min=490\n",
    ), true);
    assert_eq!(
        data["memory_min"],
        json!({
            "internal_free":10000, "internal_min":7000, "largest":7000,
            "psram_free":10000, "display_stack_min":490, "touch_stack_min":550
        })
    );
    assert_eq!(data["touch_errors"], 7);
    assert_eq!(data["touch_error_warnings"], 2);
    assert_eq!(data.get("dropped_samples"), Some(&Value::Null));
}

#[test]
fn damaged_or_mixed_captures_are_rejected() {
    diagnostics("I (6) boot: Starting scheduler\n", false);
    diagnostics(
        &sweep().replace("seconds[20]=30,30,", "seconds[20]="),
        false,
    );
    for damaged in [
        SUMMARY,
        "touch_read: full seconds[10]=30,30,30,30,30,30,30,30,30,30",
        "touch_read: full seconds[60]=30,30,30,30,30,30,30,30,30,30",
        "touch_read: feedback sample_to_submit_us=10 sample_to_dma_us=9",
        "touch_read: feedback sample_to_submit_us=10 sample_to_dma_us=bad",
        "touch_read: feedback sample_to_submit_us=10 sample_to_submit_us=11 sample_to_dma_us=20",
        "touch_read: alive, count=0 errors=1",
    ] {
        diagnostics(&format!("{}{damaged}", sweep()), false);
    }
}
