//! Offline preflight and recipe tests. No active SDK or native tool runs here.
use codecraft::{
    platform::esp_idf::lite::{headers, integrity, ldgen, link},
    util::{digest, hash, identity, read, write},
};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

#[path = "lite_cases/cli.rs"]
mod cli;
#[path = "lite_cases/composition.rs"]
mod composition;
#[path = "lite_cases/fleet.rs"]
mod fleet;
#[path = "lite_cases/kit_catalog.rs"]
mod kit_catalog;
#[path = "lite_cases/kit_create.rs"]
mod kit_create;
#[path = "lite_cases/kit_fixture.rs"]
mod kit_fixture;
#[path = "lite_cases/kit_select.rs"]
mod kit_select;
#[path = "lite_cases/kit_start.rs"]
mod kit_start;
#[path = "lite_cases/multiboard.rs"]
mod multiboard;
#[path = "lite_cases/object_cache.rs"]
mod object_cache;
#[path = "lite_cases/profile_fixture.rs"]
mod profile_fixture;
#[path = "lite_cases/registry_fixture.rs"]
mod registry_fixture;
#[path = "lite_cases/registry_install.rs"]
mod registry_install;
#[path = "lite_cases/registry_package.rs"]
mod registry_package;
#[path = "lite_cases/registry_transport.rs"]
mod registry_transport;
#[path = "lite_cases/registry_trust.rs"]
mod registry_trust;
#[path = "lite_cases/signed_setup.rs"]
mod signed_setup;
#[path = "lite_cases/workflow.rs"]
mod workflow;

use profile_fixture::profile_for;

const TARGET: &str = "esp-idf/sensecap-watcher";
const EXAMPLE: &str = "touch_read";
const APP: &str = "devices/sensecap-watcher/targets/examples/touch_read";

fn invoke(dir: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codecraft"))
        .current_dir(dir)
        .arg("--root")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(args)
        .env_remove("IDF_PATH")
        .env_remove("CODECRAFT_LITE_CONFIG")
        .env(
            "CODECRAFT_LITE_STORE",
            dir.canonicalize().unwrap().join("isolated-store"),
        )
        .env("PATH", dir.join("tools"))
        .env("PROBE_LOG", dir.join("probed"))
        .output()
        .unwrap();
    let body: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{args:?} returned {output:?}"));
    assert_eq!(output.status.success(), success, "{args:?}: {body}");
    assert_eq!(body["ok"], success, "{args:?}: {body}");
    assert_eq!(body["schema_version"], 2);
    assert!(
        !dir.join("probed").exists(),
        "Unexpected native tool: {args:?}"
    );
    body
}

fn export() -> tempfile::TempDir {
    export_for(TARGET, EXAMPLE, None)
}

fn workspace() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("tools")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["idf.py", "python", "ninja", "xtensa-esp32s3-elf-gcc"] {
            let path = dir.join("tools").join(name);
            fs::write(&path, "#!/bin/sh\necho invoked > \"$PROBE_LOG\"\nexit 1\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    tmp
}

fn export_for(target: &str, example: &str, variant: Option<&str>) -> tempfile::TempDir {
    let tmp = workspace();
    let dir = tmp.path();
    let mut args = vec![
        "new",
        "--target",
        target,
        "--example",
        example,
        "--output",
        "app",
    ];
    if let Some(variant) = variant {
        args.extend(["--variant", variant]);
    }
    invoke(dir, &args, true);
    tmp
}

fn reject(dir: &Path, args: &[&str], expected: &str) -> Value {
    let lock = dir.join("app/codecraft.lock");
    let before = digest(&lock).unwrap();
    let result = invoke(dir, args, false);
    let reason = result["error"]["message"]
        .as_str()
        .or_else(|| result["data"]["reason"].as_str())
        .unwrap_or_else(|| panic!("Expected a diagnostic: {result}"));
    assert!(
        reason.to_lowercase().contains(expected),
        "Expected {expected:?}: {result}"
    );
    assert_eq!(digest(&lock).unwrap(), before, "Implicit relock");
    result
}

#[test]
fn capture_rejects_missing_and_unrelated_full_build_receipts() {
    let tmp = export();
    let dir = tmp.path();
    let capture = ["lite", "capture", "app", "--output", "package"];
    reject(dir, &capture, "successful native build receipt required");
    assert!(!dir.join("package").exists());
    let receipt = dir.join("app/.codecraft/build-receipt.json");
    let lock = read(&dir.join("app/codecraft.lock")).unwrap();
    write(
        &receipt,
        &json!({
            "schema_version": 2, "target": TARGET, "operation": "build", "ok": true,
            "resolved_toolchain": lock["resolved_toolchain"],
            "project_source_digest": "unrelated",
            "results": [{"name": format!("{TARGET}/{EXAMPLE}"), "status":"passed"}]
        }),
    )
    .unwrap();
    reject(dir, &capture, "stale or unsuccessful native build receipt");
    assert!(!dir.join("package").exists());
}

// One payload, a synthetic tree and no executable toolchain. Every rejection
// below must name the failed check, even though compilation cannot succeed.
fn profile(dir: &Path) -> Value {
    profile_for(&dir.join("app"), &dir.join("package"), EXAMPLE)
}

#[test]
fn setup_requires_the_pinned_archive_and_the_reviewed_plan_before_locking() {
    let tmp = export();
    let dir = tmp.path();
    let pin = archive(dir, false);
    let lock = dir.join("app/codecraft.lock");
    let original = digest(&lock).unwrap();
    let lock_lite = ["lock-project", "app", "--toolchain", "--backend", "lite"];
    reject(dir, &lock_lite, "setup");
    reject(dir, &plan_args(&hash(b"unrelated")), "archive");
    let reviewed = invoke(dir, &plan_args(&pin), true);
    let reviewed_pin = reviewed["data"]["plan_sha256"].as_str().unwrap();
    assert_eq!(reviewed_pin.len(), 64);
    assert_eq!(digest(&lock).unwrap(), original);
    reject(dir, &lock_lite, "setup");
    reject(dir, &apply_args(&hash(b"different plan")), "plan");
    // Keep both header and length intact. The archive must be rehashed on apply.
    let archive = dir.join("profile.bundle");
    let mut bytes = fs::read(&archive).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&archive, bytes).unwrap();
    reject(dir, &apply_args(reviewed_pin), "archive");
    reject(dir, &lock_lite, "setup");
    assert_eq!(digest(&lock).unwrap(), original);
}

fn archive(dir: &Path, delta: bool) -> String {
    write(&dir.join("package/manifest.json"), &profile(dir)).unwrap();
    let mut args = vec![
        "lite",
        "pack",
        "--input",
        "package",
        "--output",
        "profile.bundle",
    ];
    if delta {
        fs::create_dir(dir.join("base")).unwrap();
        fs::write(dir.join("base/lib.a"), b"library").unwrap();
        args.extend(["--base", "base"]);
    }
    let packed = invoke(dir, &args, true);
    let pin = digest(&dir.join("profile.bundle")).unwrap();
    assert_eq!(packed["data"]["sha256"], pin);
    pin
}

fn plan_args(pin: &str) -> Vec<&str> {
    vec![
        "setup",
        "app",
        "--backend",
        "lite",
        "--plan",
        "--archive",
        "profile.bundle",
        "--sha256",
        pin,
    ]
}

fn apply_args(plan: &str) -> [&str; 7] {
    [
        "setup",
        "app",
        "--backend",
        "lite",
        "--apply",
        "--plan-sha256",
        plan,
    ]
}

#[test]
fn setup_plans_expire_even_when_the_digest_matches() {
    let tmp = export();
    let dir = tmp.path();
    let pin = archive(dir, false);
    let mut plan = invoke(dir, &plan_args(&pin), true)["data"].take();
    plan.as_object_mut().unwrap().remove("plan_sha256");
    let ttl = plan["expires_at_ms"].as_u64().unwrap() - plan["issued_at_ms"].as_u64().unwrap();
    plan["issued_at_ms"] = json!(0);
    plan["expires_at_ms"] = json!(ttl);
    let expired = identity(&plan);
    plan["plan_sha256"] = json!(expired);
    write(&dir.join("app/.codecraft/lite-plan.json"), &plan).unwrap();
    reject(dir, &apply_args(&expired), "expired");
    assert!(!dir.join("app/.codecraft/lite-install.json").exists());
}

#[test]
fn setup_applies_full_and_delta_once_then_rechecks_the_installed_tree() {
    for delta in [false, true] {
        let tmp = export();
        let dir = tmp.path();
        let pin = archive(dir, delta);
        let mut args = plan_args(&pin);
        if delta {
            args.extend(["--base", "base"]);
        }
        let plan = invoke(dir, &args, true);
        let review = &plan["data"];
        let package = Path::new(review["package"].as_str().unwrap());
        assert!(!package.exists());
        assert_eq!(review["cache_hit"], false);
        assert_eq!(review["base_sha256"].is_string(), delta);
        let approved = apply_args(review["plan_sha256"].as_str().unwrap());
        let result = invoke(dir, &approved, true);
        assert_eq!(result["data"]["status"], "passed");
        assert_eq!(
            result["data"]["manifest_sha256"],
            digest(&package.join("manifest.json")).unwrap()
        );
        assert_eq!(fs::read(package.join("lib.a")).unwrap(), b"library");
        assert!(!dir.join("app/.codecraft/lite-plan.json").exists());
        let hit = invoke(dir, &args, true);
        assert_eq!(hit["data"]["cache_hit"], true);
        assert_eq!(hit["data"]["additional_bytes"], 0);
        fs::write(package.join("lib.a"), b"corrupt").unwrap();
        reject(
            dir,
            &apply_args(hit["data"]["plan_sha256"].as_str().unwrap()),
            "lib.a",
        );
    }
}

#[test]
fn project_lock_preserves_reviewed_backend_and_rejects_modified_install_receipt() {
    let tmp = export();
    let dir = tmp.path();
    let pin = archive(dir, false);
    let plan = invoke(dir, &plan_args(&pin), true);
    invoke(
        dir,
        &apply_args(plan["data"]["plan_sha256"].as_str().unwrap()),
        true,
    );
    let lock = &["lock-project", "app", "--toolchain", "--backend", "lite"];
    let original = read(&dir.join("app/codecraft.lock")).unwrap();
    let record = dir.join("app/.codecraft/lite-install.json");
    let applied = read(&record).unwrap();
    let mut changed = applied.clone();
    changed["archive_sha256"] = json!(hash(b"unapproved"));
    write(&record, &changed).unwrap();
    reject(dir, lock, "reviewed setup plan");
    write(&record, &applied).unwrap();
    let bound = invoke(dir, lock, true);
    let resolved = &bound["data"]["resolved_toolchain"];
    assert_eq!(resolved["archive_sha256"], pin);
    assert_eq!(resolved["backend"], "lite");
    assert_eq!(resolved["manifest_sha256"], applied["manifest_sha256"]);
    fs::write(
        dir.join("app").join(APP).join("main/main.c"),
        "void app_main(void) {}",
    )
    .unwrap();
    let after = invoke(dir, &["lock-project", "app"], true);
    assert_eq!(after["data"]["origin"], original["origin"]);
    assert_eq!(after["data"]["resolved_toolchain"], *resolved);
    let package = Path::new(applied["package"].as_str().unwrap());
    fs::write(package.join("lib.a"), b"altered").unwrap();
    reject(dir, &["build-project", "app"], "integrity");
}

fn reject_build(dir: &Path, manifest: &Value, expected: &str) -> Value {
    let path = dir.join("package/manifest.json");
    write(&path, manifest).unwrap();
    let pin = digest(&path).unwrap();
    let receipts = ["lite-receipt.json", "build-receipt.json"]
        .map(|path| dir.join("app/.codecraft").join(path));
    for path in &receipts {
        write(
            path,
            &json!({"ok": true, "status": "passed", "sha256": "stale"}),
        )
        .unwrap();
    }
    let result = reject(
        dir,
        &[
            "lite",
            "build",
            "app",
            "--package",
            "package",
            "--sha256",
            &pin,
        ],
        expected,
    );
    for path in &receipts {
        let current = read(path).unwrap();
        assert_eq!(current["status"], "not_run");
        assert_ne!(current["ok"], true);
    }
    assert_eq!(
        read(&dir.join("app/.codecraft/build-attempt.json")).unwrap()["backend"],
        "lite"
    );
    result
}

#[test]
fn build_rejects_project_drift_and_relocked_fixed_inputs() {
    let tmp = export();
    let dir = tmp.path();
    let manifest = profile(dir);
    let app = dir.join("app").join(APP);
    fs::write(app.join("main/main.c"), "void app_main(void) {}").unwrap();
    reject_build(dir, &manifest, "source differs from lock");
    invoke(dir, &["lock-project", "app"], true);
    // sdkconfig is generated and normally excluded from the source lock.
    // A reviewed main.c edit must reach this separate profile check.
    fs::write(app.join("sdkconfig"), b"divergent").unwrap();
    reject_build(dir, &manifest, "generated sdkconfig");
    fs::remove_file(app.join("sdkconfig")).unwrap();
    fs::write(app.join("sdkconfig.defaults"), "# Changed profile\n").unwrap();
    invoke(dir, &["lock-project", "app"], true);
    reject_build(dir, &manifest, "matching profile");
}

#[test]
fn build_rejects_cli_and_selection_drift() {
    let tmp = export();
    let dir = tmp.path();
    let manifest = profile(dir);
    let path = dir.join("app/codecraft.lock");
    let mut lock = read(&path).unwrap();
    lock["cli"]["sha256"] = json!(hash(b"another CLI"));
    write(&path, &lock).unwrap();
    reject_build(dir, &manifest, "cli changed");
    invoke(dir, &["lock-project", "app"], true);
    let path = dir.join("app/project.yaml");
    let mut project = read(&path).unwrap();
    project["example"] = json!("display_color_bars");
    write(&path, &project).unwrap();
    reject_build(dir, &manifest, "profile/lock");
}

#[test]
fn build_rejects_unpinned_manifest_wrong_host_and_tampered_payload() {
    let tmp = export();
    let dir = tmp.path();
    let manifest = profile(dir);
    write(&dir.join("package/manifest.json"), &manifest).unwrap();
    reject(
        dir,
        &[
            "lite",
            "build",
            "app",
            "--package",
            "package",
            "--sha256",
            &hash(b"changed"),
        ],
        "manifest",
    );
    let mut other = manifest.clone();
    other["host"] = json!("unsupported-host");
    reject_build(dir, &other, "host");
    // Preserve file length. Size checks alone cannot establish integrity.
    fs::write(dir.join("package/lib.a"), b"corrupt").unwrap();
    reject_build(dir, &manifest, "lib.a");
}

#[test]
fn cache_requires_a_current_lite_attempt_even_when_the_key_and_bin_digest_match() {
    let tmp = export();
    let dir = tmp.path();
    let root = dir.join("app").canonicalize().unwrap();
    let state = root.join(".codecraft");
    let lock = read(&root.join("codecraft.lock")).unwrap();
    let mut manifest = profile(dir);
    // A cache miss reaches recipe validation and stops before tool dispatch.
    manifest["recipe"] = json!({"compile":["-fplugin=fixture"], "link":[], "image":[]});
    let path = dir.join("package/manifest.json");
    write(&path, &manifest).unwrap();
    let pin = digest(&path).unwrap();
    let bin = state.join("lite").join(format!("{pin}.bin"));
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::write(&bin, b"unrelated").unwrap();
    let receipt = state.join("lite-receipt.json");
    let mut previous = json!({
        "schema_version":1, "status":"passed", "backend":"lite", "target": TARGET,
        "example":EXAMPLE, "variant":null, "host":manifest["host"], "cli":lock["cli"],
        "source_digest":lock["source_digest"], "manifest_sha256":pin, "toolchain":manifest["toolchain"],
        "key":identity(&json!([root, pin, lock])), "bin":bin,
        "image":{"sha256":digest(&bin).unwrap()}
    });
    let args = [
        "lite",
        "build",
        "app",
        "--package",
        "package",
        "--sha256",
        &pin,
    ];
    // Losing both copies of an attempt cannot turn the absence into a match.
    write(&receipt, &previous).unwrap();
    reject(dir, &args, "compile option");
    // A successful full build cannot authorize a Lite cache hit.
    let native = json!({"pid": 1, "time": "100"});
    previous["attempt"] = native.clone();
    write(&state.join("build-attempt.json"), &native).unwrap();
    write(&receipt, &previous).unwrap();
    reject(dir, &args, "compile option");
}

#[test]
fn inventory_covers_nested_manifests_ignored_build_inputs_and_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("build")).unwrap();
    let nested = dir.join("build/manifest.json");
    fs::write(dir.join("manifest.json"), b"not self-hashed").unwrap();
    fs::write(&nested, b"profile").unwrap();
    let tree = integrity::tree(dir).unwrap();
    assert_eq!(tree["build/manifest.json"]["sha256"], hash(b"profile"));
    assert!(tree.get("manifest.json").is_none());
    integrity::verify(dir, &tree).unwrap();
    let extra = dir.join("build/unexpected.bin");
    fs::write(&extra, b"extra").unwrap();
    assert!(integrity::verify(dir, &tree).is_err());
    fs::remove_file(&extra).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(integrity::verify(dir, &tree).is_err());
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o644)).unwrap();
        integrity::verify(dir, &tree).unwrap();
        symlink(&nested, &extra).unwrap();
        assert!(integrity::tree(dir).is_err());
        fs::remove_file(&extra).unwrap();
    }
    fs::remove_file(&nested).unwrap();
    assert!(integrity::verify(dir, &tree).is_err());
}

#[test]
fn linker_accepts_repeated_libraries_and_rejects_untrusted_paths_and_options() {
    let valid = [
        "-specs={BUILD}/specs/picolibc.specs",
        "-Wl,--Map={BUILD}/touch_read.map",
        "-T",
        "memory.ld",
        "-T",
        "sections.ld",
        "CMakeFiles/touch_read.elf.dir/project_elf_src_esp32s3.c.obj",
        "-o",
        "touch_read.elf",
        "-L{BUILD}/esp-idf/esp_system/ld",
        "esp-idf/main/libmain.a",
        "{SDK}/components/xtensa/esp32s3/libxt_hal.a",
        "esp-idf/main/libmain.a",
        "-u",
        "app_main",
        "-lc",
    ]
    .map(str::to_owned);
    link::validate(&valid, EXAMPLE).unwrap();
    for flag in [
        "-L{BUILD}/../outside",
        "-L/tmp/lib",
        "-specs=external",
        "-Wl,--plugin=other",
        "-oextra.elf",
        "@args",
        "-lc;true",
    ] {
        let mut bad = valid.to_vec();
        bad.push(flag.into());
        assert!(link::validate(&bad, EXAMPLE).is_err(), "Accepted {flag}");
    }
    let mut bad = valid;
    bad[3] = "../memory.ld".into();
    assert!(link::validate(&bad, EXAMPLE).is_err());
}

#[test]
fn compiler_capture_only_accepts_the_selected_source_and_declared_include_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let build = dir.join("build");
    let sdk = dir.join("sdk");
    let project = dir.join("project");
    let dest = dir.join("package");
    let example = project.join(APP);
    let source = example.join("main/main.c");
    let driver = dir.join("gcc/bin/xtensa-esp32s3-elf-gcc");
    let include = sdk.join("components/api");
    for path in [
        &build.join("specs"),
        &include,
        driver.parent().unwrap(),
        source.parent().unwrap(),
    ] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(&driver, "").unwrap();
    fs::write(&source, "").unwrap();
    fs::write(build.join("specs/picolibc.specs"), "").unwrap();
    fs::write(include.join("api.h"), "#define API 1").unwrap();
    let desc = build.join("project_description.json");
    let mut description = json!({
        "project_path": example, "c_compiler": driver,
        "build_component_info": {"main": {"sources": [source]}}
    });
    write(&desc, &description).unwrap();
    let stage = |flag: &str| {
        write(&build.join("compile_commands.json"), &json!([{
            "file": source, "directory": build,
            "arguments": [driver, flag, "-specs=specs/picolibc.specs", "-c", source, "-o", "main.c.obj"]
        }])).unwrap();
        headers::stage(&build, &sdk, &project, &dest)
    };
    let args = stage(&format!("-I{}", include.display())).unwrap();
    assert_eq!(
        args,
        [
            "-I{SDK}/components/api",
            "-specs={BUILD}/specs/picolibc.specs",
            "-c",
            "{SOURCE}",
            "-o",
            "{OBJECT}"
        ]
    );
    assert!(dest.join("sdk/components/api/api.h").is_file());
    for flag in [
        "-I{SDK}/components/api/../../..",
        "-I/tmp/include",
        "-fplugin=external",
        "@args",
    ] {
        let mut bad = args.clone();
        bad.push(flag.into());
        assert!(headers::validate(&bad).is_err(), "Accepted {flag}");
    }
    fs::write(build.join("untrusted"), "-O2").unwrap();
    for flag in ["@untrusted", "-I..", "-fplugin=external"] {
        assert!(stage(flag).is_err(), "Accepted {flag}");
    }
    description["build_component_info"]["main"]["sources"] = json!([source, source]);
    write(&desc, &description).unwrap();
    assert!(stage("-O2").is_err());
}

#[test]
fn ldgen_rejects_uncertified_generator_and_thin_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let build = dir.join("build");
    let package = dir.join("package");
    let tools = dir.join("tools/ldgen");
    fs::create_dir_all(tools.join("ldgen")).unwrap();
    for name in [
        "ldgen.py",
        "ldgen/__init__.py",
        "ldgen/entity.py",
        "ldgen/fragments.py",
        "ldgen/generation.py",
        "ldgen/ldgen_common.py",
        "ldgen/linker_script.py",
        "ldgen/output_commands.py",
        "ldgen/sdkconfig.py",
    ] {
        fs::write(tools.join(name), "# Unreviewed generator").unwrap();
    }
    fs::create_dir_all(build.join("esp-idf/main")).unwrap();
    let error = ldgen::stage(&build, dir, dir, &package).unwrap_err();
    assert!(error.to_string().contains("ldgen revision"), "{error}");
    fs::write(build.join("esp-idf/main/libmain.a"), b"!<thin>\n").unwrap();
    let error = ldgen::generate(&package, &build, dir, &["main.c.obj".to_owned()]).unwrap_err();
    assert!(
        error.to_string().contains("regular application archive"),
        "{error}"
    );
}

#[test]
fn bound_profile_accepts_reviewed_flat_sources_but_not_a_different_component() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let project = "kit/examples/touch_read";
    let app = dir.join(project);
    let main = app.join(APP).join("main");
    // A forbidden compiler option serves as a sentinel after all metadata
    // checks. No native compiler may run in this test.
    let start = [
        "lite",
        "kit",
        "start",
        "--kit",
        "kit",
        "--sha256",
        &pin,
        "--profile",
        EXAMPLE,
    ];
    let first = invoke(dir, &start, false);
    assert!(
        first["error"]["message"]
            .as_str()
            .unwrap()
            .contains("compile option"),
        "{first}"
    );
    let lock = app.join("codecraft.lock");
    let bound = read(&lock).unwrap();
    for file in ["helper.c", "helper.h", "words.cpp", "words-2.hpp"] {
        fs::write(main.join(file), "/* local */\n").unwrap();
    }
    let drift = invoke(dir, &["build-project", project], false);
    assert!(
        drift["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Source differs from lock"),
        "{drift}"
    );
    assert_eq!(read(&lock).unwrap(), bound);
    let relock = ["lock-project", project];
    invoke(dir, &relock, true);
    let updated = read(&lock).unwrap();
    assert_eq!(updated["origin"], bound["origin"]);
    assert_eq!(updated["resolved_toolchain"], bound["resolved_toolchain"]);
    assert_ne!(updated["source_digest"], bound["source_digest"]);
    invoke(dir, &["verify-project", project], true);
    let resumed = invoke(dir, &start, false);
    assert!(
        resumed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("compile option"),
        "{resumed}"
    );
    let cmake = main.join("CMakeLists.txt");
    let mut original = fs::read(&cmake).unwrap();
    original.extend_from_slice(b"\n# changed component registration\n");
    fs::write(cmake, original).unwrap();
    invoke(dir, &relock, true);
    let result = invoke(dir, &start, false);
    assert_eq!(result["data"]["status"], "not_supported", "{result}");
    assert!(
        result["data"]["reason"]
            .as_str()
            .unwrap()
            .contains("matching profile"),
        "{result}"
    );
    assert_eq!(
        read(&app.join(".codecraft/lite-receipt.json")).unwrap()["status"],
        "not_run"
    );
}

#[test]
fn lite_rejects_ambiguous_or_redirected_extra_sources() {
    let tmp = export();
    let dir = tmp.path();
    let mut manifest = profile(dir);
    manifest["recipe"] = json!({"compile":["-fplugin=fixture"], "link":[], "image":[]});
    let main = dir.join("app").join(APP).join("main");
    for name in ["-bad.c", "two words.c", "build-ignore.c"] {
        let path = main.join(name);
        fs::write(&path, b"/* unsupported */").unwrap();
        invoke(dir, &["lock-project", "app"], true);
        reject_build(dir, &manifest, "invalid lite application filename");
        fs::remove_file(path).unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("main.c", main.join("alias.c")).unwrap();
        invoke(dir, &["lock-project", "app"], true);
        reject_build(dir, &manifest, "regular lite application file");
    }
}
