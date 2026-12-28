//! Validate the application declaration and derive release metadata from the bytes in the application.
use crate::util::{arr, identity, obj, parse, s, J};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::collections::BTreeSet;

const MAX_INTEGER: i64 = 9_007_199_254_740_991;
const MAX_RECORD_BYTES: usize = 8192;
const MARKER: &[u8] = b"CODECRAFT_CONFIG_V2\n";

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

/// 有意保持可选的 key：Wi-Fi 可能稍后配网或是开放网络；官方 Device API 的四个 key
/// 由 Hub 在烧录后自动写入，不需要安装者手填。
const OPTIONAL_KEYS: &[&str] = &[
    "wifi_ssid",
    "wifi_password",
    "api_origin",
    "device_eui",
    "device_key",
    "org_id",
];

/// 给应用作者的提示：声明合法，但烧出来的固件很可能不能用。
///
/// 背景（缺陷 APPLICA-23）：Hub 烧录弹窗允许安装者把“非必填”字段留空。应用缺了它就
/// 工作不了的参数（第三方 API key、私有服务地址、城市名等）一旦被写成可选，就会出现
/// “烧录成功、运行时才失败”。工具无法判断应用逻辑，所以只按可观察的条件提示：
/// 字段既不是必填、又没有可用的 `default`、也不在上面的白名单里。
/// 这里不区分是否为密钥：测试要求“不填就用不了的参数都必须必填”，不能只管某一类字段。
/// 显式写了 `"required": false` 的字段同样提示，因为 AI 容易把所有字段都写成可选。
///
/// 只返回提示、绝不拒绝声明：确实有些可选功能参数可以留空，需要作者自己确认。
/// 返回值：每个可疑字段一条消息，按声明顺序排列。
/// 官方 Device API 完整路径。只用完整路径，避免把私有 OpenAI 兼容接口误判成官方服务。
const OFFICIAL_DEVICE_API_PATHS: &[(&str, &str)] = &[
    ("/deviceapi/ai-services/v1/chat/completions", "LLM"),
    ("/deviceapi/ai-services/v1/audio/transcriptions", "ASR"),
    ("/deviceapi/ai-services/v1/audio/speech", "TTS"),
    ("/deviceapi/ai-services/v1/images/generations", "Image generation"),
];

/// 官方 Hub 写参必须声明的 4 个 key。缺任何一个，烧录后都写不齐官方凭证。
const OFFICIAL_CREDENTIAL_KEYS: &[&str] = &["api_origin", "device_eui", "device_key", "org_id"];

/// 从固件字节里找出官方 Device API 能力。找不到时返回空，表示这不是官方服务固件。
pub fn detect_official_capabilities(firmware: &[u8]) -> Vec<&'static str> {
    let blob = String::from_utf8_lossy(firmware);
    let mut out = Vec::new();
    for (path, id) in OFFICIAL_DEVICE_API_PATHS {
        if blob.contains(path) && !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

/// 官方固件必须在 precheck_fields 里声明 4 个官方 key。
///
/// 背景（缺陷 APPLICA-93）：AI 按设备运行时只配了 EUI/DeviceKey，漏了 api_origin/org_id。
/// Hub 因此不认官方应用，弹窗让用户手填官方参数，而用户无处查找这些值。
/// 这里在 merge 阶段直接拒绝，避免再生成一份缺键发布包。
pub fn assert_official_firmware_contract(firmware: &[u8], precheck_fields: &J) -> Result<()> {
    let caps = detect_official_capabilities(firmware);
    if caps.is_empty() {
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    if let Some(fields) = precheck_fields.as_array() {
        for field in fields {
            if let Some(key) = field.get("key").and_then(J::as_str) {
                seen.insert(key);
            }
        }
    }
    let missing: Vec<&str> = OFFICIAL_CREDENTIAL_KEYS
        .iter()
        .copied()
        .filter(|key| !seen.contains(key))
        .collect();
    ensure!(
        missing.is_empty(),
        "Official Device API firmware ({}) is missing precheck_fields: {}. \
         Declare api_origin, device_eui, device_key and org_id as optional Hub-filled keys.",
        caps.join(", "),
        missing.join(", ")
    );
    Ok(())
}

pub fn advisories(precheck_fields: &J) -> Vec<String> {
    let Some(fields) = precheck_fields.as_array() else {
        return vec![];
    };
    fields
        .iter()
        // 必填字段安装者必须填写；有 default 的字段留空也有可用值，二者都不会烧出“缺参数”的固件。
        .filter(|f| f["required"] != true && f.get("default").is_none())
        .filter_map(|f| f["key"].as_str())
        .filter(|key| !OPTIONAL_KEYS.contains(key))
        .map(|key| {
            format!(
                "Field `{key}` is not required and has no default, so the firmware can be flashed with it empty. \
                 Set `\"required\": true` in app-config.json if the application cannot work without it; \
                 keep it optional only when running without a value is acceptable."
            )
        })
        .collect()
}

pub fn from_image(bytes: &[u8]) -> Result<Option<J>> {
    let mut markers = bytes
        .windows(MARKER.len())
        .enumerate()
        .filter(|(_, w)| *w == MARKER);
    let Some((start, _)) = markers.next() else {
        return Ok(None);
    };
    ensure!(
        markers.next().is_none(),
        "Ambiguous application configuration descriptor"
    );
    let data = &bytes[start + MARKER.len()..];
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
