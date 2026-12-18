//! A pinned synthetic profile with no executable toolchain.
use codecraft::util::{hash, identity, read};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub(crate) fn profile_for(project: &Path, package: &Path, example: &str) -> Value {
    let mut lock = read(&project.join("codecraft.lock")).unwrap();
    let board = lock["target"]
        .as_str()
        .unwrap()
        .strip_prefix("esp-idf/")
        .unwrap();
    let file = format!("devices/{board}/targets/examples/{example}/main/main.c");
    let source_sha256 = lock["files"][&file].clone();
    assert!(source_sha256.is_string(), "unlocked source {file}");
    lock["dependency_graph"]["files"][&file] = Value::Null;
    lock["files"][&file] = Value::Null;
    let fixed = identity(&json!([lock["dependency_graph"], lock["files"]]));
    fs::create_dir(package).unwrap();
    fs::write(package.join("lib.a"), b"library").unwrap();
    json!({
        "schema_version": 2, "target": lock["target"], "variant": lock["variant"],
        "example": example, "source_sha256": source_sha256,
        "host": format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        "cli": lock["cli"], "toolchain": {
            "status": "passed", "version": "ESP-IDF v6.0.2",
            "compiler": "xtensa-esp-elf-gcc (crosstool-NG esp-15.2.0_20251204) 15.2.0"
        },
        "sdkconfig_sha256": hash(b"reviewed"),
        "tree": {"lib.a": {"sha256": hash(b"library"), "bytes": 7, "executable": false}},
        "fixed_digest": fixed, "recipe": {}
    })
}
