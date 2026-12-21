use super::*;
use kit_fixture::{Profile, COLOR_BARS, WATCHER};

const DELTA: &str = "display_color_bars";

fn create(dir: &Path, base: &str, success: bool) -> Value {
    let args = [
        "lite", "kit", "create", "--input", "input", "--base", base, "--output", "kit",
    ];
    invoke(dir, &args, success)
}

#[test]
fn exports_only_locked_files_and_pins_the_full_and_delta_archives() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input(dir);
    let project = dir.join("input/touch_read/project");
    for extra in [".env", ".codecraft/state", "build/old.bin", "secrets/local"] {
        write(&project.join(extra), &json!("private")).unwrap();
    }
    // A reserialized lock is semantically equivalent but has a different pin.
    let lock = project.join("codecraft.lock");
    fs::write(&lock, fs::read_to_string(&lock).unwrap() + "\n").unwrap();
    check_kit(dir, WATCHER, Some(TARGET));
}

// Install the first profile as the full archive. Every other profile must
// reconstruct from that one donor, regardless of board or example ordering.
fn check_kit(dir: &Path, cases: &[Profile<'_>], target: Option<&str>) {
    let base = cases[0].0;
    let inputs = integrity::tree(&dir.join("input")).unwrap();
    let result = create(dir, base, true)["data"].take();
    assert_eq!(integrity::tree(&dir.join("input")).unwrap(), inputs);
    let root = dir.join("kit");
    let path = root.join("kit.json");
    assert_eq!(result["status"], "passed");
    assert_eq!(result["profile_count"], cases.len());
    assert_eq!(result["kit_sha256"], digest(&path).unwrap());
    let kit = read(&path).unwrap();
    assert_eq!(kit["schema_version"], 2);
    assert_eq!(kit["base"], base);
    assert_eq!(kit.get("target"), Some(&json!(target)));
    let cli = Path::new(env!("CARGO_BIN_EXE_codecraft"));
    assert_eq!(kit["cli_sha256"], digest(cli).unwrap());
    assert_eq!(
        kit["cli_sha256"],
        digest(&root.join(cli.file_name().unwrap())).unwrap()
    );

    let profiles = &kit["profiles"];
    assert_eq!(profiles.as_object().unwrap().len(), cases.len());
    assert_eq!(profiles[base].get("base_sha256"), Some(&Value::Null));
    for &(name, target, example, variant) in cases {
        let entry = &profiles[name];
        assert_eq!(entry["target"], target, "{name}");
        assert_eq!(entry["example"], example, "{name}");
        assert_eq!(entry.get("variant"), Some(&json!(variant)), "{name}");
        let input = dir.join("input").join(name);
        let lock = input.join("project/codecraft.lock");
        let mut expected = read(&lock).unwrap()["files"].take();
        expected["codecraft.lock"] = json!(digest(&lock).unwrap());
        assert_eq!(entry["lock_sha256"], expected["codecraft.lock"]);
        let copied = integrity::tree(&root.join("examples").join(name)).unwrap();
        assert_eq!(
            copied.as_object().unwrap().len(),
            expected.as_object().unwrap().len()
        );
        for (file, sha) in expected.as_object().unwrap() {
            assert_eq!(&copied[file]["sha256"], sha, "{name}/{file}");
        }

        let archive = format!("kit/packages/{name}.ccl");
        let pin = digest(&dir.join(&archive)).unwrap();
        assert_eq!(entry["archive_sha256"], pin);
        let mut args = vec![
            "lite", "install", "--input", &archive, "--output", name, "--sha256", &pin,
        ];
        if name != base {
            assert_eq!(entry["base_sha256"], profiles[base]["tree_sha256"]);
            args.extend(["--base", base]);
        }
        let installed = invoke(dir, &args, true)["data"].take();
        assert_eq!(
            installed["reuse_bytes"],
            if name == base { 0 } else { 4096 }
        );
        for key in [
            "base_sha256",
            "tree_sha256",
            "archive_bytes",
            "installed_bytes",
        ] {
            assert_eq!(entry[key], installed[key], "{name}/{key}");
        }
        let path = input.join("package/manifest.json");
        let manifest = read(&path).unwrap();
        assert_eq!(entry["manifest_sha256"], digest(&path).unwrap());
        assert_eq!(
            entry["manifest_sha256"],
            digest(&dir.join(name).join("manifest.json")).unwrap()
        );
        assert_eq!(entry["bin_sha256"], manifest["reference"]["sha256"]);
        integrity::verify(&dir.join(name), &manifest["tree"]).unwrap();
    }
}

fn reject_unchanged(dir: &Path, base: &str) -> Value {
    let before = integrity::tree(dir).unwrap();
    let names = || {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let existing = names();
    let result = create(dir, base, false);
    assert_eq!(
        names(),
        existing,
        "Changed destination or leaked staging directory"
    );
    assert_eq!(integrity::tree(dir).unwrap(), before);
    result
}

fn reject_with(dir: &Path, base: &str, expected: &str) {
    let result = reject_unchanged(dir, base);
    let reason = result["error"]["message"]
        .as_str()
        .or_else(|| result["data"]["reason"].as_str())
        .unwrap();
    assert!(reason.contains(expected), "Expected {expected:?}: {result}");
}

fn set_payload(package: &Path, file: &str, bytes: &[u8]) {
    let file = package.join(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
    let path = package.join("manifest.json");
    let mut manifest = read(&path).unwrap();
    manifest["tree"] = integrity::tree(package).unwrap();
    write(&path, &manifest).unwrap();
}

#[test]
fn same_example_on_watcher_and_both_indicator_variants_shares_one_base() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input_for(dir, COLOR_BARS);
    for &(name, ..) in COLOR_BARS {
        // lib.a is shared. Each profile also needs its own distinct payload.
        let package = dir.join("input").join(name).join("package");
        set_payload(&package, "board.a", name.as_bytes());
    }
    check_kit(dir, COLOR_BARS, None);
}

#[test]
fn single_target_variants_require_complete_names_and_preserve_the_target() {
    let tmp = export();
    let dir = tmp.path();
    let variants = &COLOR_BARS[1..];
    kit_fixture::input_for(dir, variants);
    let input = dir.join("input");
    let gx = input.join(variants[1].0);
    for alias in [
        DELTA,
        "sensecap-indicator--display_color_bars",
        "sensecap-indicator--gx--touch_read",
        "sensecap-watcher--gx--display_color_bars",
    ] {
        let wrong = input.join(alias);
        fs::rename(&gx, &wrong).unwrap();
        reject_with(dir, variants[0].0, "Invalid Lite kit profile identity");
        fs::rename(wrong, &gx).unwrap();
    }
    check_kit(dir, variants, Some(variants[0].1));
}

#[test]
fn rejects_bare_names_across_targets_and_duplicate_single_target_selections() {
    let tmp = export();
    let dir = tmp.path();
    let bare = (DELTA, TARGET, DELTA, None);
    kit_fixture::input_for(dir, &[bare, COLOR_BARS[1]]);
    reject_with(dir, DELTA, "Invalid Lite kit profile identity");
    reject_with(dir, COLOR_BARS[1].0, "Invalid Lite kit profile identity");

    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input_for(dir, &[bare, COLOR_BARS[0]]);
    reject_with(dir, DELTA, "Duplicate Lite kit profile identity");
}

#[test]
fn rejects_mismatched_package_identity_without_publishing_earlier_profiles() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input_for(dir, COLOR_BARS);
    let base = COLOR_BARS[0].0;
    // GX sorts after DX. Change one field at a time, keeping all file pins intact.
    let path = dir
        .join("input")
        .join(COLOR_BARS[2].0)
        .join("package/manifest.json");
    let original = read(&path).unwrap();
    for (field, wrong) in [("target", TARGET), ("example", EXAMPLE), ("variant", "dx")] {
        let mut changed = original.clone();
        changed[field] = json!(wrong);
        write(&path, &changed).unwrap();
        reject_with(dir, base, "matching profile");
    }
    let mut implicit = original;
    implicit.as_object_mut().unwrap().remove("variant").unwrap();
    write(&path, &implicit).unwrap();
    reject_with(dir, base, "matching profile");
}

#[test]
fn rejects_different_toolchain_metadata_or_compiler_bytes_across_boards() {
    let tmp = export();
    let dir = tmp.path();
    let cases = &COLOR_BARS[..2];
    kit_fixture::input_for(dir, cases);
    let base = cases[0].0;
    let donor = dir.join("input").join(base).join("package");
    let delta = dir.join("input").join(cases[1].0).join("package");
    let path = delta.join("manifest.json");
    let original = read(&path).unwrap();
    let mut changed = original.clone();
    changed["toolchain"]["revision"] = json!("different");
    write(&path, &changed).unwrap();
    reject_with(dir, base, "Mixed kit toolchains");
    write(&path, &original).unwrap();

    // Equal toolchain declarations and file sizes still require equal contents.
    let compiler = "compiler/bin/fixture";
    set_payload(&donor, compiler, b"one");
    set_payload(&delta, compiler, b"two");
    reject_with(dir, base, "Mixed kit toolchains");
    set_payload(&delta, compiler, b"one");
    check_kit(dir, cases, None);
}

#[test]
fn refuses_missing_base_and_existing_destination_without_overwriting() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input(dir);
    reject_unchanged(dir, "missing");
    fs::create_dir(dir.join("kit")).unwrap();
    reject_unchanged(dir, EXAMPLE);
    fs::write(dir.join("kit/kit.json"), "existing kit").unwrap();
    reject_unchanged(dir, EXAMPLE);
}

#[test]
fn rejects_drift_without_relocking_or_leaving_partial_kits() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input(dir);
    let delta = dir.join("input").join(DELTA);
    let manifest = delta.join("package/manifest.json");
    let original = read(&manifest).unwrap();
    // Fail once after staging a valid base, then exercise earlier rejections.
    for (field, base) in [("source_sha256", EXAMPLE), ("fixed_digest", DELTA)] {
        let mut changed = original.clone();
        changed[field] = json!(hash(b"different"));
        write(&manifest, &changed).unwrap();
        reject_unchanged(dir, base);
    }
    write(&manifest, &original).unwrap();
    for file in [
        "package/lib.a",
        "project/codecraft.lock",
        "project/project.yaml",
    ] {
        let path = delta.join(file);
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, b"corrupt").unwrap();
        reject_unchanged(dir, DELTA);
        fs::write(path, bytes).unwrap();
    }
    let project = "input/display_color_bars/project";
    let source = dir
        .join(project)
        .join("devices/sensecap-watcher/targets/examples/display_color_bars/main/main.c");
    fs::write(source, "void app_main(void) {}").unwrap();
    reject_unchanged(dir, DELTA);
    // Relocking permits local edits but cannot change the captured reference.
    invoke(dir, &["lock-project", project], true);
    reject_unchanged(dir, DELTA);
}

#[cfg(unix)]
#[test]
fn rejects_internal_symlink_even_when_locked_bytes_match() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::input(dir);
    let project = dir.join("input/touch_read/project");
    let file = project.join("README.md");
    fs::rename(&file, project.join(".env")).unwrap();
    std::os::unix::fs::symlink(".env", &file).unwrap();
    create(dir, EXAMPLE, false);
    assert!(file.is_symlink());
    assert!(!dir.join("kit").exists());
}
