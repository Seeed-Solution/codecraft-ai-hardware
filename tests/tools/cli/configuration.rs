// SPDX-License-Identifier: Apache-2.0
use codecraft::platform::esp_idf::config_schema::{from_image, validate, verify_metadata};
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
