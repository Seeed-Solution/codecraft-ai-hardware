//! Validate the application declaration and derive release metadata from the bytes in the application.
use crate::util::{arr, identity, obj, parse, s, J};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::collections::BTreeSet;

const MAX_INTEGER: i64 = 9_007_199_254_740_991;
const MAX_RECORD_BYTES: usize = 8192;
const MARKER: &[u8] = b"CODECRAFT_CONFIG_V2";

fn only_keys(value: &J, allowed: &[&str]) -> Result<()> {
    ensure!(
        obj(value)?
            .keys()
            .all(|key| allowed.contains(&key.as_str())),
        "Unknown application configuration property"
    );
    Ok(())
}

fn integer_bound(field: &J, key: &str, kind: &str) -> Result<Option<i64>> {
    let Some(value) = field.get(key) else {
        return Ok(None);
    };
    let bound = value.as_i64().context("Invalid integer bound")?;
    ensure!(
        kind == "integer" && (-MAX_INTEGER..=MAX_INTEGER).contains(&bound),
        "Invalid {key} bound"
    );
    Ok(Some(bound))
}

pub fn validate(schema: &J) -> Result<()> {
    only_keys(schema, &["app_id", "schema_version", "precheck_fields"])?;
    let id = s(&schema["app_id"])?;
    ensure!(
        (1..=96).contains(&id.len())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c)),
        "Invalid application ID"
    );
    ensure!(
        matches!(schema["schema_version"].as_u64(), Some(1..=65535)),
        "Invalid application schema version"
    );
    let fields = arr(&schema["precheck_fields"])?;
    ensure!(fields.len() <= 64, "Too many configuration fields");
    let mut keys = BTreeSet::new();
    let mut defaults = serde_json::Map::new();
    for field in fields {
        only_keys(
            field,
            &[
                "key",
                "name",
                "type",
                "required",
                "secret",
                "default",
                "minimum",
                "maximum",
                "max_bytes",
            ],
        )?;
        let key = s(&field["key"])?;
        ensure!(
            (1..=64).contains(&key.len())
                && key.as_bytes()[0].is_ascii_alphabetic()
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && !matches!(key, "prototype" | "constructor")
                && keys.insert(key),
            "Invalid or duplicate configuration key"
        );
        let kind = s(&field["type"])?;
        let label = s(&field["name"])?;
        ensure!(
            matches!(kind, "string" | "integer")
                && !label.trim().is_empty()
                && !label.contains('\0'),
            "Invalid configuration field type or name"
        );
        for flag in ["required", "secret"] {
            ensure!(
                field.get(flag).is_none_or(J::is_boolean),
                "Invalid {flag} flag"
            );
        }
        let lower = integer_bound(field, "minimum", kind)?.unwrap_or(-MAX_INTEGER);
        let upper = integer_bound(field, "maximum", kind)?.unwrap_or(MAX_INTEGER);
        ensure!(lower <= upper, "Inverted integer bounds");
        let max_bytes = match field.get("max_bytes") {
            Some(value) => {
                let length = value.as_u64().context("Invalid max_bytes")?;
                ensure!(
                    kind == "string" && (1..=8192).contains(&length),
                    "Invalid max_bytes"
                );
                Some(length as usize)
            }
            None => None,
        };
        if let Some(default) = field.get("default") {
            ensure!(
                field["secret"] != true
                    && match kind {
                        "integer" => default
                            .as_i64()
                            .is_some_and(|n| (lower..=upper).contains(&n)),
                        _ => default.as_str().is_some_and(|v| !v.contains('\0')
                            && max_bytes.is_none_or(|limit| v.len() <= limit)
                            && (!v.is_empty() || field["required"] != true)),
                    },
                "Invalid configuration default"
            );
            defaults.insert(key.to_owned(), default.clone());
        }
    }
    let record = json!({"app_id":id,"schema_version":schema["schema_version"],"revision":1,"values":defaults});
    ensure!(
        serde_json::to_vec(&record)?.len() < MAX_RECORD_BYTES,
        "Configuration defaults exceed the NVS record size"
    );
    Ok(())
}

pub fn from_image(bytes: &[u8]) -> Result<Option<J>> {
    // CMake configure_file emits native newlines. The device reads the
    // payload after LF in either encoding. Count both forms together so a
    // mixed-ending image cannot hide a second descriptor.
    let mut markers = bytes
        .windows(MARKER.len())
        .enumerate()
        .filter(|(_, w)| *w == MARKER)
        .filter_map(|(start, _)| {
            let tail = &bytes[start + MARKER.len()..];
            tail.strip_prefix(b"\n")
                .or_else(|| tail.strip_prefix(b"\r\n"))
        });
    let Some(data) = markers.next() else {
        return Ok(None);
    };
    ensure!(
        markers.next().is_none(),
        "Ambiguous application configuration descriptor"
    );
    let end = data
        .iter()
        .take(32769)
        .position(|b| *b == 0)
        .context("Unterminated or oversized configuration descriptor")?;
    let envelope = parse(std::str::from_utf8(&data[..end])?)?;
    only_keys(&envelope, &["flash_baud_rate", "baud_rate", "schema"])?;
    let schema = &envelope["schema"];
    validate(schema)?;
    ensure!(
        matches!(envelope["baud_rate"].as_u64(), Some(9600..=921600))
            && matches!(envelope["flash_baud_rate"].as_u64(), Some(1..=4_000_000)),
        "Invalid declared serial rates"
    );
    Ok(Some(json!({
        "post_flash_config":{"protocol":"serial-json-v2","app_id":schema["app_id"],"schema_version":schema["schema_version"],"baud_rate":envelope["baud_rate"]},
        "precheck_fields":schema["precheck_fields"],
        "flash_baud_rate":envelope["flash_baud_rate"],
        "app_config_sha256":identity(schema)
    })))
}

pub fn verify_metadata(metadata: Option<&J>, manifest: &J) -> Result<()> {
    for key in [
        "post_flash_config",
        "precheck_fields",
        "flash_baud_rate",
        "app_config_sha256",
    ] {
        ensure!(
            manifest.get(key) == metadata.and_then(|m| m.get(key)),
            "Firmware configuration metadata mismatch: {key}"
        );
    }
    Ok(())
}
