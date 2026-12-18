// SPDX-License-Identifier: Apache-2.0
use codecraft::platform::esp_idf::config_schema::{
    advisories, from_image, validate, verify_metadata,
};
use serde_json::{json, Value};

fn schema() -> Value {
    json!({"app_id":"example.demo","schema_version":1,"precheck_fields":[]})
}

fn image(schema: Value) -> Vec<u8> {
    let mut bytes = b"app-segment\xffCODECRAFT_CONFIG_V2\n".to_vec();
    bytes.extend(
        serde_json::to_vec(&json!({"baud_rate":115200,"flash_baud_rate":3000000,"schema":schema}))
            .unwrap(),
    );
    bytes.extend_from_slice(b"\0trailing bytes");
    bytes
}

#[test]
fn release_metadata_is_bound_to_the_compiled_application() {
    let data = image(schema());
    let metadata = from_image(&data).unwrap().unwrap();
    assert_eq!(metadata["flash_baud_rate"], 3000000);
    assert_eq!(metadata["post_flash_config"]["baud_rate"], 115200);
    verify_metadata(Some(&metadata), &metadata).unwrap();
    for key in [
        "post_flash_config",
        "precheck_fields",
        "flash_baud_rate",
        "app_config_sha256",
    ] {
        let mut forged = metadata.clone();
        forged.as_object_mut().unwrap().remove(key);
        assert!(verify_metadata(Some(&metadata), &forged).is_err());
    }
    assert!(from_image(&[data.as_slice(), data.as_slice()].concat()).is_err());
    assert!(from_image(b"CODECRAFT_CONFIG_V2\n{}").is_err());
    assert!(from_image(b"legacy firmware").unwrap().is_none());
    verify_metadata(None, &json!({})).unwrap();
    assert!(verify_metadata(None, &metadata).is_err());
}

#[test]
fn authoring_rejects_invalid_fields_before_packaging() {
    let mut doc = schema();
    for fields in [
        json!([{"key":"a","type":"string","name":"A","secret":true,"default":"literal"}]),
        json!([{"key":"a","type":"integer","name":"A","default": 9007199254740992_u64}]),
        json!([{"key":"a","type":"string","name":"A"},{"key":"a","type":"integer","name":"B"}]),
        json!([{"key":"constructor","type":"string","name":"A"}]),
        json!([{"key":"a","type":"string","name":"A","secret":"yes"}]),
    ] {
        doc["precheck_fields"] = fields;
        assert!(validate(&doc).is_err());
    }
}

#[test]
fn declared_bounds_and_default_record_fit_both_wire_and_storage() {
    let mut doc = schema();
    let validate_field = |doc: &mut Value, field: Value| {
        doc["precheck_fields"] = json!([field]);
        from_image(&image(doc.clone())).is_ok()
    };
    let mut field = json!({"key":"n","name":"Interval","type":"integer","minimum":1,"maximum":3600,"default":3600});
    assert!(validate_field(&mut doc, field.clone()));
    field["default"] = json!(3601);
    assert!(!validate_field(&mut doc, field));
    let mut field =
        json!({"key":"ssid","name":"SSID","type":"string","max_bytes":4,"default":"éé"});
    assert!(validate_field(&mut doc, field.clone()));
    field["max_bytes"] = json!(3);
    assert!(!validate_field(&mut doc, field));
    let record =
        json!({"app_id":doc["app_id"],"schema_version":1,"revision":1,"values":{"ssid":""}});
    let remaining = 8191 - serde_json::to_vec(&record).unwrap().len();
    for (size, expected) in [(remaining, true), (remaining + 1, false)] {
        let field = json!({"key":"ssid","type":"string","name":"SSID","default":"a".repeat(size)});
        assert_eq!(validate_field(&mut doc, field), expected);
    }
}

#[test]
fn optional_secret_credentials_get_an_author_hint_without_blocking() {
    // 缺陷 APPLICA-23：应用必需的第三方密钥被写成可选，用户不填也能烧录。
    let fields = json!([
        {"key":"wifi_ssid","name":"Wi-Fi SSID","type":"string","required":false},
        {"key":"wifi_password","name":"Wi-Fi password","type":"string","secret":true,"required":false},
        {"key":"deepseek_api_key","name":"DeepSeek API key","type":"string","secret":true,"required":false},
        {"key":"weather_token","name":"Weather token","type":"string","secret":true},
        {"key":"deepseek_model","name":"DeepSeek model","type":"string","default":"deepseek-chat","required":false}
    ]);
    let hints = advisories(&fields);
    assert_eq!(hints.len(), 2);
    assert!(hints[0].contains("deepseek_api_key") && hints[1].contains("weather_token"));
    // 提示不影响校验：同一份声明依然合法，作者可以有意保持可选。
    let mut doc = schema();
    doc["precheck_fields"] = fields;
    validate(&doc).unwrap();
}

#[test]
fn required_secrets_and_hub_filled_keys_get_no_hint() {
    let fields = json!([
        {"key":"deepseek_api_key","name":"DeepSeek API key","type":"string","secret":true,"required":true},
        {"key":"api_origin","name":"API origin","type":"string"},
        {"key":"device_eui","name":"Device EUI","type":"string"},
        {"key":"device_key","name":"Device key","type":"string","secret":true},
        {"key":"org_id","name":"Org ID","type":"string","secret":true,"required":false},
        {"key":"wifi_password","name":"Wi-Fi password","type":"string","secret":true}
    ]);
    assert!(advisories(&fields).is_empty());
    assert!(advisories(&json!([])).is_empty());
    assert!(advisories(&json!(null)).is_empty());
}
