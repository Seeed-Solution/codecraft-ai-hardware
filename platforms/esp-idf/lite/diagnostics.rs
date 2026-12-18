//! Offline observations from devices/sensecap-watcher/targets/examples/touch_read/main/main.c.
//! A completed transfer does not measure when a pixel becomes visible.
use crate::util::J;
use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde_json::json;
use std::{collections::BTreeMap, io::Read, path::Path};

const MAX_LOG: u64 = 8 << 20;
const MEMORY: &[&str] = &[
    "internal_free",
    "internal_min",
    "largest",
    "psram_free",
    "display_stack_min",
];

fn number(value: &str) -> Result<u32> {
    ensure!(value.bytes().all(|c| c.is_ascii_digit()), "Invalid counter");
    value.parse().context("Invalid counter")
}

// Only return whitelisted numeric fields. Never echo UART text in errors.
fn fields<'a>(
    text: &'a str,
    required: &[&str],
    optional: Option<&str>,
) -> Result<BTreeMap<&'a str, u32>> {
    let mut parsed = BTreeMap::new();
    for field in text.split_ascii_whitespace() {
        let (key, value) = field
            .split_once('=')
            .context("Malformed diagnostic field")?;
        ensure!(
            required.contains(&key) || optional == Some(key),
            "Unexpected diagnostic field"
        );
        ensure!(
            parsed.insert(key, number(value)?).is_none(),
            "Duplicate diagnostic field"
        );
    }
    ensure!(
        required.iter().all(|k| parsed.contains_key(k)),
        "Missing diagnostic field"
    );
    Ok(parsed)
}

fn seconds(text: &str, bins: &mut [Option<u32>; 60]) -> Result<()> {
    let (start, counts) = text.split_once("]=").context("Malformed seconds group")?;
    let start = number(start)? as usize;
    ensure!(start < 60 && start % 10 == 0, "Invalid seconds index");
    ensure!(bins[start].is_none(), "Duplicate seconds group");
    let mut values = counts.split(',');
    for bin in &mut bins[start..start + 10] {
        *bin = Some(number(values.next().context("Missing second")?)?);
    }
    ensure!(values.next().is_none(), "Too many seconds in group");
    Ok(())
}

fn p95(samples: &mut [u32]) -> Option<u32> {
    samples.sort_unstable();
    (!samples.is_empty()).then(|| samples[(samples.len() * 95).div_ceil(100) - 1])
}

pub fn analyze(input: &Path) -> Result<J> {
    let mut log = String::new();
    crate::lite_bundle::regular(input)?
        .take(MAX_LOG + 1)
        .read_to_string(&mut log)?;
    ensure!(log.len() as u64 <= MAX_LOG, "Diagnostic log exceeds 8 MiB");
    let log = Regex::new(r"\x1b\[[0-9;]*m")?.replace_all(&log, "");
    let mut bins = [None; 60];
    let mut summary = None;
    let mut memory = BTreeMap::<&str, u32>::new();
    let (mut errors, mut dropped, mut warnings) = (None, None, 0u32);
    let (mut submit, mut dma) = (Vec::new(), Vec::new());
    let mut observed = false;
    let mut started = false;
    for line in log.lines() {
        let message = match line.split_once("touch_read:") {
            Some((prefix, text)) if prefix.is_empty() || prefix.ends_with(char::is_whitespace) => {
                text
            }
            _ => line,
        }
        .trim();
        let (kind, args) = message.split_once(' ').unwrap_or((message, ""));
        match kind {
            "touch" if args == "the screen" => {
                // poll_touch may already have logged a warning at startup.
                ensure!(
                    !started
                        && summary.is_none()
                        && bins.iter().all(Option::is_none)
                        && dma.is_empty()
                        && memory.is_empty(),
                    "Multiple touch_read sessions"
                );
                started = true;
                continue;
            }
            "full" => {
                if let Some(row) = args.strip_prefix("seconds[") {
                    seconds(row, &mut bins)?;
                } else {
                    ensure!(summary.is_none(), "Duplicate frame summary");
                    let data = fields(
                        args,
                        &["frames", "elapsed_us", "fps_x100", "frame_p95_ms"],
                        None,
                    )?;
                    let elapsed = u64::from(data["elapsed_us"]);
                    let frames = u64::from(data["frames"]);
                    ensure!(
                        elapsed >= 60_000_000
                            && frames > 0
                            && data["frame_p95_ms"] <= 101
                            && frames * 100_000_000 / elapsed == u64::from(data["fps_x100"]),
                        "Invalid frame summary"
                    );
                    summary = Some(data);
                }
            }
            "feedback" => {
                let data = fields(args, &["sample_to_submit_us", "sample_to_dma_us"], None)?;
                let (s, d) = (data["sample_to_submit_us"], data["sample_to_dma_us"]);
                ensure!(s <= d, "DMA completion precedes submission");
                submit.push(s);
                dma.push(d);
            }
            "memory" => {
                for (key, value) in fields(args, MEMORY, None)? {
                    memory
                        .entry(key)
                        .and_modify(|v| *v = value.min(*v))
                        .or_insert(value);
                }
            }
            "alive," => {
                let data = fields(
                    args,
                    &["count", "errors", "touch_stack_min"],
                    Some("dropped"),
                )?;
                ensure!(data["count"] <= 1, "Invalid touch count");
                // Heartbeats carry cumulative counters. Warnings are rate limited.
                errors = errors.max(Some(data["errors"]));
                // The current example does not report drops. Keep absence unknown.
                dropped = dropped.max(data.get("dropped").copied());
                let margin = data["touch_stack_min"];
                memory
                    .entry("touch_stack_min")
                    .and_modify(|v| *v = margin.min(*v))
                    .or_insert(margin);
            }
            "touch" if args.starts_with("sample failed:") => warnings += 1,
            _ => continue,
        }
        observed = true;
    }
    ensure!(observed, "No touch_read diagnostics found");
    let count = bins.iter().flatten().count();
    let complete = count == bins.len();
    if let Some(data) = &summary {
        // The sweep ends on the first completion at or past 60 seconds.
        // A final frame strictly after the window is excluded from the bins.
        let expected = u64::from(data["frames"]) - u64::from(data["elapsed_us"] > 60_000_000);
        let total: u64 = bins.iter().flatten().copied().map(u64::from).sum();
        ensure!(
            total <= expected && (!complete || total == expected),
            "Frame counts disagree with summary"
        );
    }
    Ok(json!({
        "schema_version":1, "status":"passed",
        "device_verification":"not_run", "visible_latency":"not_run",
        "frame_completion": if complete { "measured" } else { "not_run" },
        "frame_summary":summary, "seconds_observed":count, "fps_by_second":&bins[..],
        "min_fps":bins.iter().flatten().min().filter(|_| complete),
        "seconds_below_30":complete.then(|| bins.iter().flatten().filter(|&&n| n < 30).count()),
        "dma_samples":dma.len(), "sample_to_dma_p95_us":p95(&mut dma),
        "sample_to_submit_p95_us":p95(&mut submit), "memory_min":memory,
        "touch_errors":errors, "touch_error_warnings":warnings, "dropped_samples":dropped
    }))
}
