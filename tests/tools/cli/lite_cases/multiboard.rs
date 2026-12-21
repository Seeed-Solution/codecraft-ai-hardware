//! Exercise selection through real exports, pinned packages and the public CLI.
//! The payload is synthetic and contains no compiler or firmware.
use super::*;

const E1001: &str = "esp-idf/reterminal-e1001";
const E1002: &str = "esp-idf/reterminal-e1002";
const INDICATOR: &str = "esp-idf/sensecap-indicator";
const BARS: &str = "display_color_bars";
const EPD: &str = "epd_hello";
const BIND: [&str; 5] = ["lock-project", "app", "--toolchain", "--backend", "lite"];

fn install(dir: &Path, example: &str) -> Value {
    let package = dir.join("package");
    let manifest = profile_for(&dir.join("app"), &package, example);
    write(&package.join("manifest.json"), &manifest).unwrap();
    invoke(
        dir,
        &[
            "lite",
            "pack",
            "--input",
            "package",
            "--output",
            "profile.bundle",
        ],
        true,
    );
    let pin = digest(&dir.join("profile.bundle")).unwrap();
    let plan = invoke(dir, &plan_args(&pin), true);
    let applied = invoke(
        dir,
        &apply_args(plan["data"]["plan_sha256"].as_str().unwrap()),
        true,
    );
    let receipt = read(&dir.join("app/.codecraft/lite-install.json")).unwrap();
    assert_eq!(receipt, applied["data"]);
    for key in ["target", "example", "variant"] {
        assert_eq!(plan["data"].get(key), receipt.get(key));
    }
    receipt
}

#[test]
fn setup_and_binding_keep_the_exact_target_example_and_explicit_variant() {
    for (target, example, variant) in [
        (E1001, EPD, None),
        (E1002, EPD, None),
        (INDICATOR, BARS, Some("gx")),
        (INDICATOR, BARS, Some("dx")),
    ] {
        let tmp = export_for(target, example, variant);
        let dir = tmp.path();
        let lock = dir.join("app/codecraft.lock");
        let mut original = read(&lock).unwrap();
        let receipt = install(dir, example);
        assert_eq!(read(&lock).unwrap(), original);
        let bound = invoke(dir, &BIND, true);
        let selected = &bound["data"]["resolved_toolchain"];
        for data in [&receipt, selected] {
            assert_eq!(data["backend"], "lite");
            assert_eq!(data["target"], target);
            assert_eq!(data["example"], example);
            // Indexing with [] would silently accept an absent null field.
            assert_eq!(data.get("variant"), Some(&json!(variant)));
        }
        original["resolved_toolchain"] = selected.clone();
        assert_eq!(read(&lock).unwrap(), original);
    }
}

#[test]
fn binding_rechecks_install_selection_even_with_a_recomputed_plan_digest() {
    let tmp = export_for(INDICATOR, BARS, Some("dx"));
    let dir = tmp.path();
    let receipt = install(dir, BARS);
    let path = dir.join("app/.codecraft/lite-install.json");
    for (field, value) in [
        ("target", Some(TARGET)),
        ("example", Some("touch_read")),
        ("variant", Some("gx")),
        ("variant", None),
    ] {
        let mut altered = receipt.clone();
        if let Some(value) = value {
            altered[field] = json!(value);
        } else {
            altered.as_object_mut().unwrap().remove(field);
        }
        let mut reviewed = altered.clone();
        let fields = reviewed.as_object_mut().unwrap();
        fields.remove("sha256");
        fields.remove("plan_sha256");
        altered["plan_sha256"] = json!(identity(&reviewed));
        write(&path, &altered).unwrap();
        reject(dir, &BIND, field);
    }
}

#[test]
fn capture_requires_a_single_native_result_for_the_locked_variant() {
    let tmp = export_for(INDICATOR, BARS, Some("gx"));
    let dir = tmp.path();
    let lock = read(&dir.join("app/codecraft.lock")).unwrap();
    let name = format!("{INDICATOR}/{BARS}");
    let row = |case: &str| json!({"name": case, "status": "passed"});
    let gx = row(&format!("{name}/gx"));
    let dx = row(&format!("{name}/dx"));
    for results in [json!([dx]), json!([row(&name)]), json!([gx, dx])] {
        write(
            &dir.join("app/.codecraft/build-receipt.json"),
            &json!({
                "schema_version": 2, "target": INDICATOR, "operation": "build", "ok": true,
                "resolved_toolchain": lock["resolved_toolchain"],
                "project_source_digest": lock["source_digest"], "results": results
            }),
        )
        .unwrap();
        reject(
            dir,
            &["lite", "capture", "app", "--output", "package"],
            "stale or unsuccessful native build receipt",
        );
        assert!(!dir.join("package").exists());
    }
}

#[test]
fn manifests_require_matching_identity_even_when_fixed_inputs_match() {
    // Keep the source and fixed digests intact so each identity check must
    // independently reject the freshly pinned manifest.
    for (target, example, variant, field, wrong) in [
        (E1001, EPD, None, "target", E1002),
        (INDICATOR, BARS, Some("dx"), "variant", "gx"),
        (INDICATOR, BARS, Some("gx"), "example", "touch_read"),
    ] {
        let tmp = export_for(target, example, variant);
        let dir = tmp.path();
        let mut manifest = profile_for(&dir.join("app"), &dir.join("package"), example);
        let mut other = manifest.clone();
        other[field] = json!(wrong);
        let mismatch = reject_build(dir, &other, "matching profile");
        assert_eq!(mismatch["data"]["status"], "not_supported");
        manifest.as_object_mut().unwrap().remove("variant");
        let missing = reject_build(dir, &manifest, "matching profile");
        assert_eq!(missing["data"]["status"], "not_supported");
    }
}

#[test]
fn targets_without_variants_require_explicit_null_and_the_current_manifest_schema() {
    let tmp = export_for(E1001, EPD, None);
    let dir = tmp.path();
    let manifest = profile_for(&dir.join("app"), &dir.join("package"), EPD);
    let mut old = manifest.clone();
    old["schema_version"] = json!(1);
    reject_build(dir, &old, "incompatible lite host or schema");
    let path = dir.join("app/codecraft.lock");
    let mut lock = read(&path).unwrap();
    assert_eq!(
        lock.as_object_mut().unwrap().remove("variant"),
        Some(Value::Null)
    );
    write(&path, &lock).unwrap();
    reject_build(dir, &manifest, "variant");
}

#[test]
fn reviewed_non_s3_or_other_sdk_requirements_are_still_unsupported() {
    for (key, wrong) in [("target", "esp32c3"), ("version", "6.0.20")] {
        let tmp = export_for(E1001, EPD, None);
        let dir = tmp.path();
        let app = dir.join("app");
        // Change only the temporary export. Rebuild its lock and profile so
        // neither source drift nor a stale fixed digest masks the SDK check.
        for name in [
            "devices/reterminal-e1001/targets/target.json",
            "project.yaml",
        ] {
            let path = app.join(name);
            let mut data = read(&path).unwrap();
            data["toolchain"][key] = json!(wrong);
            write(&path, &data).unwrap();
        }
        let lock = invoke(dir, &["lock-project", "app"], true);
        assert_eq!(lock["data"]["declared_toolchain"][key], wrong);
        let manifest = profile_for(&app, &dir.join("package"), EPD);
        let rejected = reject_build(dir, &manifest, "esp-idf 6.0.2");
        assert_eq!(rejected["data"]["status"], "not_supported");
    }
}

#[test]
fn passed_producer_status_cannot_hide_a_different_sdk_or_compiler() {
    let tmp = export_for(INDICATOR, BARS, Some("dx"));
    let dir = tmp.path();
    let manifest = profile_for(&dir.join("app"), &dir.join("package"), BARS);
    for (key, wrong) in [
        ("version", "ESP-IDF v6.0.20"),
        ("compiler", "xtensa-esp32s3-elf-gcc (esp-15.2.0_202512040)"),
    ] {
        let mut other = manifest.clone();
        other["toolchain"][key] = json!(wrong);
        let rejected = reject_build(dir, &other, "incompatible producer");
        assert_eq!(rejected["error"]["type"], "contract");
    }
}

#[test]
fn only_the_selected_main_source_can_change_after_relocking() {
    let tmp = export_for(INDICATOR, BARS, Some("dx"));
    let dir = tmp.path();
    let app = dir.join("app");
    let mut manifest = profile_for(&app, &dir.join("package"), BARS);
    // Stop at recipe validation after the reviewed main edit passes preflight.
    manifest["recipe"] = json!({"compile":["-fplugin=fixture"], "link":[], "image":[]});
    let source =
        app.join("devices/sensecap-indicator/targets/examples/display_color_bars/main/main.c");
    fs::write(&source, "void app_main(void) {}").unwrap();
    invoke(dir, &["lock-project", "app"], true);
    reject_build(dir, &manifest, "compile option");

    let other = app.join("unrelated/main/main.c");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::copy(source, other).unwrap();
    invoke(dir, &["lock-project", "app"], true);
    let rejected = reject_build(dir, &manifest, "matching profile");
    assert_eq!(rejected["data"]["status"], "not_supported");
}
