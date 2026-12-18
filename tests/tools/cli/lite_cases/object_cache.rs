use codecraft::{platform::esp_idf::lite::object_cache::Cache, util::hash};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn files() -> Vec<(String, String)> {
    [
        ("main.c", "main c"),
        ("helper.cpp", "helper c++"),
        ("helper.hpp", "header"),
    ]
    .map(|(name, bytes)| (name.into(), hash(bytes.as_bytes())))
    .into()
}

fn manifest() -> Value {
    json!({
        "cli":{"sha256":"cli"}, "host":"fixture", "target":"fixture",
        "toolchain":{"compiler":"fixture"}, "example":"test", "variant":null,
        "recipe":{"compile":["-Os"]}, "tree":{"compiler/gcc":{"sha256":"gcc"}}
    })
}

fn populate(root: &Path) -> Value {
    fs::create_dir(root.join(".codecraft")).unwrap();
    let mut receipt = manifest();
    let cache = Cache::new(Some((root, &Value::Null)), &receipt, "fixed", &files()).unwrap();
    std::thread::scope(|scope| {
        for name in ["main.c", "helper.cpp"] {
            let shared = &cache;
            scope.spawn(move || {
                let object = root.join(format!("{name}.obj"));
                assert!(!shared.restore(name, &object).unwrap());
                fs::write(&object, name).unwrap();
                shared.save(name, &object).unwrap();
            });
        }
    });
    cache.report(&mut receipt);
    assert_eq!(receipt["object_misses"], 2);
    assert_eq!(receipt["object_hits"], 0);
    receipt["schema_version"] = json!(1);
    receipt["backend"] = json!("lite");
    receipt["status"] = json!("passed");
    receipt
}

#[test]
fn source_edits_reuse_verified_siblings_but_recapture_and_header_changes_do_not() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let receipt = populate(root);
    let package = manifest();
    let mut changed = files();
    changed[0].1 = hash(b"changed");
    let output = root.join("other.obj");
    let cache = Cache::new(Some((root, &receipt)), &package, "fixed", &changed).unwrap();
    assert!(!cache.restore("main.c", &output).unwrap());
    assert!(cache.restore("helper.cpp", &output).unwrap());
    assert_eq!(fs::read_to_string(&output).unwrap(), "helper.cpp");
    let mut stats = json!({});
    cache.report(&mut stats);
    assert_eq!(stats["object_hits"], 1);
    assert_eq!(stats["object_misses"], 1);
    assert_eq!(
        stats["objects"]["helper.cpp"],
        receipt["objects"]["helper.cpp"]
    );

    let invalidated =
        |previous: &Value, package: &Value, fixed: &str, files: &[(String, String)]| {
            let c = Cache::new(Some((root, previous)), package, fixed, files).unwrap();
            assert!(!c.restore("helper.cpp", &output).unwrap());
        };
    changed[2].1 = hash(b"new header");
    invalidated(&receipt, &package, "fixed", &changed);
    let mut extra = files();
    extra.push(("optional.h".into(), hash(b"")));
    invalidated(&receipt, &package, "fixed", &extra);
    invalidated(&receipt, &package, "other", &files());
    for (key, value) in [
        ("recipe", json!(["-g"])),
        ("tree", json!({})),
        ("cli", json!("other")),
    ] {
        let mut other = package.clone();
        other[key] = value;
        invalidated(&receipt, &other, "fixed", &files());
    }
    let mut failed = receipt.clone();
    failed["status"] = json!("failed");
    invalidated(&failed, &package, "fixed", &files());
    let capture = Cache::new(None, &package, "fixed", &files()).unwrap();
    assert!(!capture.restore("main.c", &output).unwrap());
}

#[test]
fn missing_object_is_a_miss_but_tampering_cannot_reach_the_linker() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let receipt = populate(root);
    let cache = Cache::new(Some((root, &receipt)), &manifest(), "fixed", &files()).unwrap();
    let output = root.join("output.obj");
    let dir = root.join(".codecraft/lite-objects");
    fs::remove_file(dir.join("0.obj")).unwrap();
    assert!(!cache.restore("helper.cpp", &output).unwrap());
    fs::write(dir.join("1.obj"), "forged").unwrap();
    assert!(cache.restore("main.c", &output).is_err());
    assert!(!output.exists());
}

#[cfg(unix)]
#[test]
fn redirected_object_cache_is_rejected() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let receipt = populate(root);
    let live = Cache::new(Some((root, &receipt)), &manifest(), "fixed", &files()).unwrap();
    let dir = root.join(".codecraft/lite-objects");
    let parked = root.join("elsewhere");
    fs::rename(&dir, &parked).unwrap();
    std::os::unix::fs::symlink(&parked, &dir).unwrap();
    assert!(Cache::new(Some((root, &receipt)), &manifest(), "fixed", &files()).is_err());
    assert!(live.restore("main.c", &root.join("other.obj")).is_err());
    assert!(live.save("main.c", &root.join("helper.cpp.obj")).is_err());
    assert_eq!(fs::read(parked.join("1.obj")).unwrap(), b"main.c");
}
