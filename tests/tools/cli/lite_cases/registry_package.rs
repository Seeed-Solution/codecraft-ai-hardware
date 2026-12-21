//! Local distribution checks must not install or dispatch the synthetic SDK.
use super::*;
use kit_fixture::COLOR_BARS;
use std::{collections::BTreeSet, env::consts::EXE_SUFFIX};

fn check(dir: &Path, kit: &str, pin: &str, limits: &[&str], ok: bool) -> Value {
    let mut args = vec!["lite", "kit", "check", "--kit", kit, "--sha256", pin];
    args.extend_from_slice(limits);
    invoke(dir, &args, ok)
}

fn package(dir: &Path, kit: &str, pin: &str, output: &str, ok: bool) -> Value {
    invoke(
        dir,
        &[
            "lite", "kit", "zip", "--kit", kit, "--sha256", pin, "--output", output,
        ],
        ok,
    )
}

#[test]
fn check_round_trips_every_profile_and_enforces_inclusive_per_archive_limits() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, COLOR_BARS[0].0, COLOR_BARS);
    let root = dir.join("kit");
    let before = integrity::tree(&root).unwrap();
    let kit = read(&root.join("kit.json")).unwrap();
    let result = check(dir, "kit", &pin, &[], true);
    let data = &result["data"];
    assert_eq!(data["status"], "passed");
    assert_eq!(data["device_verification"], "not_run");
    assert_eq!(data["kit_sha256"], pin);
    assert_eq!(data["target_count"], 2);
    assert_eq!(data["example_count"], 2);
    assert_eq!(data.get("target"), Some(&Value::Null));
    assert_eq!(data["base"], COLOR_BARS[0].0);
    assert_eq!(data["profile_count"], COLOR_BARS.len());
    assert_eq!(
        data["profiles"].as_object().unwrap().len(),
        COLOR_BARS.len()
    );

    let mut sizes = Vec::new();
    let mut installed = 0u64;
    for &(name, ..) in COLOR_BARS {
        let profile = &data["profiles"][name];
        for (key, value) in kit["profiles"][name].as_object().unwrap() {
            assert_eq!(profile.get(key), Some(value), "{name}/{key}");
        }
        let bytes = root
            .join(format!("packages/{name}.ccl"))
            .metadata()
            .unwrap()
            .len();
        assert_eq!(profile["archive_bytes"], bytes);
        sizes.push(bytes);
        installed += profile["installed_bytes"].as_u64().unwrap();
        // kit_fixture supplies one identical 4 KiB library in each delta.
        assert_eq!(
            profile["reuse_bytes"],
            if name == COLOR_BARS[0].0 { 0 } else { 4096 }
        );
    }
    assert_eq!(data["archive_bytes"], sizes.iter().sum::<u64>());
    assert_eq!(data["installed_bytes"], installed);
    assert_eq!(data["reuse_bytes"], 2 * 4096);

    for (flag, values) in [
        ("--max-archive-bytes", &sizes[..]),
        ("--max-delta-bytes", &sizes[1..]),
    ] {
        let limit = *values.iter().max().unwrap();
        check(dir, "kit", &pin, &[flag, &limit.to_string()], true);
        let failure = check(dir, "kit", &pin, &[flag, &(limit - 1).to_string()], false);
        assert!(
            failure["error"]["message"].as_str().unwrap().contains(flag),
            "{failure}"
        );
    }
    assert_eq!(integrity::tree(&root).unwrap(), before);
}

#[test]
fn zip_contains_exact_locked_files_and_reproduces_after_extraction() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let root = dir.join("kit");
    let before = integrity::tree(&root).unwrap();
    let cli = format!("codecraft{EXE_SUFFIX}");
    let mut files = BTreeSet::from(["kit.json".to_owned(), cli.clone()]);
    for &(name, ..) in kit_fixture::WATCHER {
        files.insert(format!("packages/{name}.ccl"));
        files.insert(format!("examples/{name}/codecraft.lock"));
        let lock = read(&root.join(format!("examples/{name}/codecraft.lock"))).unwrap();
        for path in lock["files"].as_object().unwrap().keys() {
            files.insert(format!("examples/{name}/{path}"));
        }
    }

    let result = package(dir, "kit", &pin, "first.zip", true);
    let data = &result["data"];
    let first = dir.join("first.zip");
    assert_eq!(data["status"], "passed");
    assert_eq!(data["device_verification"], "not_run");
    assert_eq!(data["kit_sha256"], pin);
    assert_eq!(data["sha256"], digest(&first).unwrap());
    assert_eq!(data["archive_bytes"], first.metadata().unwrap().len());
    assert_eq!(data["profile_count"], kit_fixture::WATCHER.len());
    assert_eq!(data["files"], files.len());
    assert_eq!(integrity::tree(&root).unwrap(), before);

    let mut archive = zip::ZipArchive::new(fs::File::open(&first).unwrap()).unwrap();
    assert_eq!(archive.len(), files.len());
    for (index, path) in files.into_iter().enumerate() {
        let file = archive.by_index(index).unwrap();
        assert_eq!(file.name(), path);
        assert!(file.is_file());
        let mode = if path == cli { 0o755 } else { 0o644 };
        assert_eq!(file.unix_mode().unwrap() & 0o7777, mode, "{path}");
    }
    let extracted = dir.join("extracted");
    archive.extract(&extracted).unwrap();
    assert_eq!(digest(&extracted.join("kit.json")).unwrap(), pin);
    assert_eq!(integrity::tree(&extracted).unwrap(), before);
    check(dir, "extracted", &pin, &[], true);
    // Paths and local file timestamps must not affect ZIP bytes, even when
    // both packages are created within the same DOS timestamp interval.
    fs::File::options()
        .write(true)
        .open(extracted.join("kit.json"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
        .unwrap();
    let second = package(dir, "extracted", &pin, "second.zip", true);
    assert_eq!(second["data"]["sha256"], data["sha256"]);
    assert_eq!(digest(&dir.join("second.zip")).unwrap(), data["sha256"]);
}

#[test]
fn distribution_rejects_unpinned_or_dirty_kits_without_publishing_partial_archives() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let root = dir.join("kit");
    let reject = |pin: &str| {
        check(dir, "kit", pin, &[], false);
        package(dir, "kit", pin, "rejected.zip", false);
        assert!(!dir.join("rejected.zip").exists());
    };
    reject(&hash(b"unreviewed"));
    let extra = root.join(".env");
    fs::write(&extra, b"outside inventory").unwrap();
    reject(&pin);
    fs::remove_file(extra).unwrap();
    let project = root.join("examples").join(EXAMPLE);
    let ignored = project.join(".codecraft");
    fs::create_dir(&ignored).unwrap();
    reject(&pin);
    fs::remove_dir(ignored).unwrap();
    let lock = project.join("codecraft.lock");
    let original = fs::read(&lock).unwrap();
    let mut changed = original.clone();
    changed.push(b' ');
    fs::write(&lock, changed).unwrap();
    reject(&pin);
    fs::write(&lock, original).unwrap();

    let archive = root.join(format!("packages/{}.ccl", kit_fixture::WATCHER[1].0));
    let mut bytes = fs::read(&archive).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&archive, &bytes).unwrap();
    reject(&pin);
    assert_eq!(fs::read(&archive).unwrap(), bytes);
}

#[test]
fn repinning_a_catalog_cannot_change_the_underlying_delta_identity_or_sizes() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::create(dir);
    let path = dir.join("kit/kit.json");
    let kit = read(&path).unwrap();
    let delta = kit_fixture::WATCHER[1].0;
    for key in [
        "bin_sha256",
        "manifest_sha256",
        "tree_sha256",
        "installed_bytes",
        "archive_bytes",
    ] {
        let mut changed = kit.clone();
        let field = &mut changed["profiles"][delta][key];
        *field = match field.as_u64() {
            Some(bytes) => json!(bytes + 1),
            None => json!(hash(b"other profile")),
        };
        write(&path, &changed).unwrap();
        let pin = digest(&path).unwrap();
        // Structurally valid and correctly pinned. A complete check must
        // unpack and compare the actual SDK, including the reference BIN.
        invoke(
            dir,
            &["lite", "kit", "list", "--kit", "kit", "--sha256", &pin],
            true,
        );
        check(dir, "kit", &pin, &[], false);
    }
}

#[test]
fn a_fresh_lock_and_pin_do_not_authorize_unrelated_files_for_distribution() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::create_for(dir, EXAMPLE, &kit_fixture::WATCHER[..1]);
    let project = dir.join("kit/examples").join(EXAMPLE);
    let extra = project.join("local-notes.txt");
    fs::write(&extra, b"private").unwrap();
    invoke(dir, &["lock-project", project.to_str().unwrap()], true);
    let lock = project.join("codecraft.lock");
    let snapshot = read(&lock).unwrap();
    assert_eq!(
        snapshot["files"]["local-notes.txt"],
        digest(&extra).unwrap()
    );
    assert!(snapshot["dependency_graph"]["files"]
        .get("local-notes.txt")
        .is_none());
    let catalog = dir.join("kit/kit.json");
    let mut kit = read(&catalog).unwrap();
    kit["profiles"][EXAMPLE]["lock_sha256"] = json!(digest(&lock).unwrap());
    write(&catalog, &kit).unwrap();
    let pin = digest(&catalog).unwrap();
    let error = check(dir, "kit", &pin, &[], false);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("inventory"),
        "{error}"
    );
    package(dir, "kit", &pin, "unexpected.zip", false);
    assert!(!dir.join("unexpected.zip").exists());
    assert_eq!(fs::read(&extra).unwrap(), b"private");
}

#[test]
fn zip_preserves_existing_destinations_and_cannot_write_inside_the_kit() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, EXAMPLE, &kit_fixture::WATCHER[..1]);
    check(dir, "kit", &pin, &["--max-delta-bytes", "0"], true);
    fs::write(dir.join("existing.zip"), b"preserve").unwrap();
    for output in ["existing.zip", "kit/packages/leak.zip", "missing/out.zip"] {
        package(dir, "kit", &pin, output, false);
    }
    assert_eq!(fs::read(dir.join("existing.zip")).unwrap(), b"preserve");
    assert!(!dir.join("kit/packages/leak.zip").exists());
    assert!(!dir.join("missing").exists());
}

#[cfg(unix)]
#[test]
fn links_to_otherwise_identical_packages_are_not_distribution_inputs() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let packages = dir.join("kit/packages");
    let external = dir.join("outside");
    fs::rename(&packages, &external).unwrap();
    std::os::unix::fs::symlink(&external, &packages).unwrap();
    check(dir, "kit", &pin, &[], false);
    package(dir, "kit", &pin, "redirected.zip", false);
    assert!(!dir.join("redirected.zip").exists());
    assert!(packages.is_symlink());
}

#[test]
fn candidates_list_declared_cases_with_stable_names_and_exact_target_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let catalog = codecraft::catalog::Catalog::load(&repo).unwrap();
    let mut expected = vec![];
    for (id, manifest) in &catalog.targets {
        let Some(board) = id.strip_prefix("esp-idf/") else {
            continue;
        };
        if manifest["toolchain"]["target"] != "esp32s3" {
            continue;
        }
        for (example, variant) in codecraft::firmware::selection(manifest).unwrap() {
            let profile = match &variant {
                Some(v) => format!("{board}--{v}--{example}"),
                None => format!("{board}--{example}"),
            };
            expected.push(json!({
                "target": id, "example": example, "variant": variant, "profile": profile
            }));
        }
    }
    let result = invoke(dir, &["lite", "candidates"], true);
    let data = &result["data"];
    assert_eq!(data["status"], "passed");
    assert_eq!(data["device_verification"], "not_run");
    assert_eq!(data["profiles"], json!(expected));
    for &(name, target, example, variant) in COLOR_BARS {
        assert!(expected.contains(&json!({
            "target": target, "example": example, "variant": variant, "profile": name
        })));
    }
    let rejected = data["rejected"].as_array().unwrap();
    assert!(rejected
        .iter()
        .any(|row| row["target"] == "esp-idf/reterminal-d1001"
            && row["example"] == "button_hello"
            && row["reason"].as_str().unwrap().contains("ESP32-S3")));
    for row in rejected {
        if row["target"].as_str().unwrap().starts_with("esp-idf/") {
            assert_ne!(
                catalog.targets[row["target"].as_str().unwrap()]["toolchain"]["target"],
                "esp32s3"
            );
        }
        assert!(!row["reason"].as_str().unwrap().is_empty());
    }
    for target in [TARGET, COLOR_BARS[1].1] {
        let result = invoke(dir, &["lite", "candidates", "--target", target], true);
        let filtered: Vec<_> = expected
            .iter()
            .filter(|row| row["target"] == target)
            .collect();
        assert_eq!(result["data"]["profiles"], json!(filtered));
        assert_eq!(result["data"]["rejected"], json!([]));
    }
    let error = invoke(
        dir,
        &["lite", "candidates", "--target", "esp-idf/missing"],
        false,
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown Target"));
}

#[test]
fn candidates_use_the_selected_catalog_and_report_ineligible_toolchains() {
    let tmp = export();
    let dir = tmp.path();
    let candidates = || {
        let output = Command::new(env!("CARGO_BIN_EXE_codecraft"))
            .current_dir(dir)
            .args(["--root", "app", "lite", "candidates"])
            .env_remove("IDF_PATH")
            .env("PATH", dir.join("tools"))
            .env("PROBE_LOG", dir.join("probed"))
            .output()
            .unwrap();
        let body: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{body}");
        assert!(!dir.join("probed").exists());
        body["data"].clone()
    };
    let data = candidates();
    assert_eq!(
        data["profiles"],
        json!([{
            "target": TARGET, "example": EXAMPLE, "variant": null,
            "profile": format!("sensecap-watcher--{EXAMPLE}")
        }])
    );
    assert_eq!(data["rejected"], json!([]));

    // Only the disposable export is changed. The same selection must drop
    // out of the eligible set when the declared SDK no longer matches.
    let path = dir.join("app/devices/sensecap-watcher/targets/target.json");
    let mut manifest = read(&path).unwrap();
    manifest["toolchain"]["target"] = json!("esp32c3");
    write(&path, &manifest).unwrap();
    let data = candidates();
    assert_eq!(data["profiles"], json!([]));
    let rejected = data["rejected"].as_array().unwrap();
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0]["target"], TARGET);
    assert_eq!(rejected[0]["example"], EXAMPLE);
    assert_eq!(rejected[0].get("variant"), Some(&Value::Null));
    assert!(rejected[0]["reason"].as_str().unwrap().contains("ESP32-S3"));
}

#[test]
fn candidates_require_one_matching_interface_set() {
    let tmp = tempfile::tempdir().unwrap();
    let mut args = vec![
        "lite",
        "candidates",
        "--target",
        "esp-idf/reterminal-sticky",
        "--interface",
        "display",
    ];
    let result = invoke(tmp.path(), &args, true);
    let profiles = result["data"]["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["example"], "epd_hello");
    assert_eq!(profiles[0]["interfaces"], json!(["display"]));

    args.extend(["--interface", "environment"]);
    let result = invoke(tmp.path(), &args, true);
    assert_eq!(result["data"]["profiles"], json!([]));
    let rejected = result["data"]["rejected"].as_array().unwrap();
    assert!(rejected
        .iter()
        .any(|p| p["example"] == "epd_hello" && p["missing_interfaces"] == json!(["environment"])));
    assert!(rejected
        .iter()
        .any(|p| p["example"] == "sht4x" && p["missing_interfaces"] == json!(["display"])));
}
