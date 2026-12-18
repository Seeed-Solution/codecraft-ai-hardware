//! Exercise every eligible exported selection with a synthetic SDK. Only the deliberately
//! invalid recipe may stop a matching project before any compiler is launched.
use super::*;
use codecraft::{
    firmware::selection,
    util::{arr, obj, s, Unavailable},
};
use std::collections::BTreeMap;

fn targets(dir: &Path) -> Vec<Value> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let result = invoke(dir, &["discover", "--platform", "esp-idf"], true);
    let candidates = arr(&result["data"]["candidates"]).unwrap();
    let targets: Vec<_> = candidates
        .iter()
        .map(|candidate| {
            let id = s(&candidate["target"]).unwrap();
            let board = id.strip_prefix("esp-idf/").unwrap();
            let manifest =
                read(&repo.join(format!("devices/{board}/targets/target.json"))).unwrap();
            assert_eq!(manifest["id"], id);
            manifest
        })
        .filter(|manifest| manifest["toolchain"]["target"] == "esp32s3")
        .collect();
    assert_eq!(targets.len(), 8);
    targets
}

fn check_variants(project: &Path, target: &Value, lock: &Value) {
    for (variant, spec) in obj(&target["variants"]).unwrap() {
        let profile = s(&spec["configuration"]["profile"]).unwrap();
        let selected = lock["variant"] == *variant;
        assert_eq!(project.join(profile).is_file(), selected, "{profile}");
        for scope in [&lock["files"], &lock["dependency_graph"]["files"]] {
            assert_eq!(scope[profile].is_string(), selected, "{profile}");
        }
    }
}

fn check_dispatch(dir: &Path, name: &str, project: &Path, package: &Path, pin: &str) {
    let lock = project.join("codecraft.lock");
    let before = digest(&lock).unwrap();
    let result = invoke(
        dir,
        &[
            "lite",
            "build",
            project.to_str().unwrap(),
            "--package",
            package.to_str().unwrap(),
            "--sha256",
            pin,
        ],
        false,
    );
    assert!(
        result["error"]["message"]
            .as_str()
            .is_some_and(|reason| reason.contains("compile option: -fplugin=fixture")),
        "{name}: {result}"
    );
    let state = project.join(".codecraft");
    let attempt = read(&state.join("build-attempt.json")).unwrap();
    assert_eq!(attempt["backend"], "lite", "{name}");
    assert_eq!(
        read(&state.join("lite-receipt.json")).unwrap()["status"],
        "not_run",
        "{name}"
    );
    assert!(!state.join("build-receipt.json").exists(), "{name}");
    assert!(!state.join("builds").exists(), "{name}");
    assert_eq!(digest(&lock).unwrap(), before, "Implicit relock of {name}");
}

#[test]
fn all_esp32s3_exports_enter_lite_and_reject_namesake_packages() {
    let tmp = export();
    let dir = tmp.path();
    let manifests = targets(dir);
    let mut examples = 0;
    let mut cases = BTreeMap::new();
    for target in &manifests {
        let board = s(&target["device"]).unwrap();
        examples += arr(&target["examples"]).unwrap().len();
        for (example, variant) in selection(target).unwrap() {
            let name = match &variant {
                Some(v) => format!("{board}--{v}--{example}"),
                None => format!("{board}--{example}"),
            };
            assert!(cases.insert(name, (target, example, variant)).is_none());
        }
    }
    assert_eq!((examples, cases.len()), (30, 33));
    let profiles: Vec<_> = cases
        .iter()
        .map(|(name, (target, example, variant))| {
            let id = s(&target["id"]).unwrap();
            (name.as_str(), id, example.as_str(), variant.as_deref())
        })
        .collect();
    kit_fixture::input_for(dir, &profiles);

    // Inspect every same-name package in both directions without another CLI
    // export or toolchain probe. Always use the actual digest of the donor.
    let adapter = codecraft::platform::adapter("esp-idf").unwrap();
    let mut cross_board = 0;
    let mut cross_variant = 0;
    for &(name, target, example, variant) in &profiles {
        let project = dir.join("input").join(name).join("project");
        let lock = read(&project.join("codecraft.lock")).unwrap();
        assert_eq!(lock["target"], target, "{name}");
        assert_eq!(lock["example"], example, "{name}");
        assert_eq!(lock["variant"], json!(variant), "{name}");
        assert_eq!(lock["resolved_toolchain"]["status"], "not_run", "{name}");
        check_variants(&project, cases[name].0, &lock);
        for &(donor, other_target, other_example, other_variant) in &profiles {
            if other_example != example {
                continue;
            }
            let package = dir.join("input").join(donor).join("package");
            let pin = digest(&package.join("manifest.json")).unwrap();
            let inspected = adapter.lite_inspect(&project, &lock, &package, &pin, true);
            if donor == name {
                let selected = inspected.unwrap_or_else(|e| panic!("{name}: {e:#}"));
                assert_eq!(selected["backend"], "lite", "{name}");
                assert_eq!(selected["status"], "passed", "{name}");
                assert_eq!(selected["manifest_sha256"], pin, "{name}");
                for field in ["target", "example", "variant"] {
                    assert_eq!(selected.get(field), Some(&lock[field]), "{name}: {field}");
                }
                assert_eq!(selected["bin_sha256"], hash(name.as_bytes()), "{name}");
                check_dispatch(dir, name, &project, &package, &pin);
                continue;
            }
            let Err(error) = inspected else {
                panic!("{name} accepted {donor}");
            };
            assert!(
                matches!(
                    error.downcast_ref::<Unavailable>(),
                    Some(Unavailable("not_supported", reason)) if reason.contains("matching profile")
                ),
                "{name} with {donor}: {error:#}"
            );
            if other_target == target {
                assert_eq!(target, "esp-idf/sensecap-indicator");
                assert!(matches!(
                    (variant, other_variant),
                    (Some("dx"), Some("gx")) | (Some("gx"), Some("dx"))
                ));
                cross_variant += 1;
            } else {
                cross_board += 1;
            }
        }
    }
    assert_eq!((cross_board, cross_variant), (30, 6));
}
