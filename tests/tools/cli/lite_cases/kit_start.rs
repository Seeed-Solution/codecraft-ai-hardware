//! The fixture's invalid compile option stops a correctly bound start before
//! dispatch. Earlier rejections must identify their own preflight failure.
use super::*;
use kit_fixture::COLOR_BARS;

const BARS: &str = "display_color_bars";
const BARS_PROJECT: &str = "kit/examples/display_color_bars";
const TOUCH_PROJECT: &str = "kit/examples/touch_read";
const INDICATOR: &str = COLOR_BARS[1].1;
const GX: &str = COLOR_BARS[2].0;

fn start_args<'a>(pin: &'a str, selector: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["lite", "kit", "start", "--kit", "kit", "--sha256", pin];
    args.extend_from_slice(selector);
    args
}

// Until the exact selection and its existing records pass preflight, no
// project may change. Even an accepted start can only touch its own project.
fn start_with(
    dir: &Path,
    pin: &str,
    selector: &[&str],
    writable: Option<&str>,
    success: bool,
) -> Value {
    let kit = dir.join("kit");
    let snapshot = || {
        let mut projects = json!({});
        for entry in fs::read_dir(kit.join("examples")).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if Some(name.as_str()) != writable {
                projects[&name] = json!([
                    integrity::tree(&entry.path()).unwrap(),
                    entry.path().join(".codecraft").exists()
                ]);
            }
        }
        (projects, fs::read_dir(&kit).unwrap().count())
    };
    let before = snapshot();
    let result = invoke(dir, &start_args(pin, selector), success);
    assert_eq!(snapshot(), before, "Unexpected kit writes for {selector:?}");
    result
}

fn diagnostic(result: &Value, expected: &str) {
    let reason = result["error"]["message"]
        .as_str()
        .or_else(|| result["data"]["reason"].as_str())
        .unwrap_or_else(|| panic!("Expected a diagnostic: {result}"));
    assert!(
        reason.to_lowercase().contains(expected),
        "Expected {expected:?}: {result}"
    );
}

fn start(dir: &Path, pin: &str, name: &str, expected: &str) {
    let result = start_with(dir, pin, &["--profile", name], Some(name), false);
    diagnostic(&result, expected);
}

fn reject_selection(dir: &Path, pin: &str, selector: &[&str], expected: &str) {
    let result = start_with(dir, pin, selector, None, false);
    assert_eq!(result["error"]["type"], "contract", "{result}");
    diagnostic(&result, expected);
}

fn reject_unbound(dir: &Path, pin: &str, name: &str, expected: &str) {
    let project = dir.join("kit/examples").join(name);
    let lock = project.join("codecraft.lock");
    let original = digest(&lock).unwrap();
    start(dir, pin, name, expected);
    assert_eq!(
        digest(&lock).unwrap(),
        original,
        "Implicit relock or binding"
    );
    assert!(!project.join(".codecraft/lite-install.json").exists());
    assert!(!project.join(".codecraft/build-attempt.json").exists());
}

fn plan_full(dir: &Path, name: &str) -> Value {
    let archive = format!("kit/packages/{name}.ccl");
    let pin = digest(&dir.join(&archive)).unwrap();
    invoke(
        dir,
        &[
            "setup",
            &format!("kit/examples/{name}"),
            "--backend",
            "lite",
            "--plan",
            "--archive",
            &archive,
            "--sha256",
            &pin,
        ],
        true,
    )["data"]
        .take()
}

// Recompute the review digest so the test reaches the profile checks. Applied
// receipts add a manifest alias outside the hashed plan.
fn edit_review(path: &Path, original: &Value, field: &str, value: Value) {
    let mut changed = original.clone();
    let fields = changed.as_object_mut().unwrap();
    fields.remove("plan_sha256").unwrap();
    let alias = fields.remove("sha256");
    changed[field] = value;
    changed["plan_sha256"] = json!(identity(&changed));
    if let Some(sha) = alias {
        changed["sha256"] = sha;
    }
    write(path, &changed).unwrap();
}

#[test]
fn first_start_requires_exact_lock_bytes_and_unchanged_sources() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let project = dir.join(TOUCH_PROJECT);
    let lock = project.join("codecraft.lock");
    let original = fs::read(&lock).unwrap();
    // The same parsed JSON no longer has the producer's byte identity.
    let mut changed = original.clone();
    changed.push(b'\n');
    fs::write(&lock, changed).unwrap();
    reject_unbound(dir, &pin, EXAMPLE, "kit lock");
    fs::write(&lock, original).unwrap();

    let source = project.join(APP).join("main/main.c");
    fs::write(&source, "void app_main(void) {}").unwrap();
    reject_unbound(dir, &pin, EXAMPLE, "source");
    assert_eq!(
        fs::read_to_string(source).unwrap(),
        "void app_main(void) {}"
    );
    invoke(dir, &["lock-project", TOUCH_PROJECT], true);
    reject_unbound(dir, &pin, EXAMPLE, "kit lock");
}

#[test]
fn start_preserves_other_toolchains_and_pending_setup() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let project = dir.join(TOUCH_PROJECT);
    let lock = project.join("codecraft.lock");
    let original = fs::read(&lock).unwrap();
    let mut changed = read(&lock).unwrap();
    for selection in [
        json!({"status":"passed","compiler":"different full SDK"}),
        json!({"status":"passed","backend":"lite","archive_sha256":hash(b"another archive"),
            "manifest_sha256":hash(b"another manifest")}),
    ] {
        changed["resolved_toolchain"] = selection;
        write(&lock, &changed).unwrap();
        reject_unbound(dir, &pin, EXAMPLE, "toolchain");
    }
    fs::write(&lock, original).unwrap();
    let plan = project.join(".codecraft/lite-plan.json");
    let other = plan_full(dir, EXAMPLE);
    edit_review(
        &plan,
        &other,
        "archive_sha256",
        json!(hash(b"another archive")),
    );
    let pending = digest(&plan).unwrap();
    reject_unbound(dir, &pin, EXAMPLE, "toolchain");
    assert_eq!(digest(&plan).unwrap(), pending);

    // A valid catalog pin cannot make another profile's manifest a match.
    let path = dir.join("kit/kit.json");
    let mut catalog = read(&path).unwrap();
    catalog["profiles"][BARS]["manifest_sha256"] =
        catalog["profiles"][EXAMPLE]["manifest_sha256"].clone();
    write(&path, &catalog).unwrap();
    reject_unbound(dir, &digest(&path).unwrap(), BARS, "toolchain");
    assert!(!dir
        .join(BARS_PROJECT)
        .join(".codecraft/lite-plan.json")
        .exists());
}

#[test]
fn start_resumes_matching_setup_before_or_after_apply() {
    for applied in [false, true] {
        let tmp = export();
        let dir = tmp.path();
        let pin = kit_fixture::create(dir);
        let project = dir.join(TOUCH_PROJECT);
        let lock = project.join("codecraft.lock");
        let mut original = read(&lock).unwrap();
        let plan = plan_full(dir, EXAMPLE);
        if applied {
            invoke(
                dir,
                &[
                    "setup",
                    TOUCH_PROJECT,
                    "--backend",
                    "lite",
                    "--apply",
                    "--plan-sha256",
                    plan["plan_sha256"].as_str().unwrap(),
                ],
                true,
            );
        }
        start(dir, &pin, EXAMPLE, "compile option");
        let bound = read(&lock).unwrap();
        assert_eq!(
            bound["resolved_toolchain"]["archive_sha256"],
            plan["archive_sha256"]
        );
        original["resolved_toolchain"] = bound["resolved_toolchain"].clone();
        assert_eq!(bound, original);
        assert!(!project.join(".codecraft/lite-plan.json").exists());
        if applied {
            let receipt = read(&project.join(".codecraft/lite-install.json")).unwrap();
            assert_eq!(receipt["plan_sha256"], plan["plan_sha256"]);
        }
    }
}

#[test]
fn delta_authenticates_both_archives_and_reuses_only_an_intact_installed_base() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    for name in [EXAMPLE, BARS] {
        let archive = dir.join(format!("kit/packages/{name}.ccl"));
        let mut bytes = fs::read(&archive).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&archive, &bytes).unwrap();
        reject_unbound(dir, &pin, BARS, "archive");
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&archive, bytes).unwrap();
    }

    start(dir, &pin, EXAMPLE, "compile option");
    let receipt = read(&dir.join(TOUCH_PROJECT).join(".codecraft/lite-install.json")).unwrap();
    let base = Path::new(receipt["package"].as_str().unwrap());
    // A damaged installation must block the delta even with a valid archive.
    let extra = base.join("extra.bin");
    fs::write(&extra, b"unexpected").unwrap();
    reject_unbound(dir, &pin, BARS, "base");
    fs::remove_file(extra).unwrap();
    start(dir, &pin, BARS, "compile option");
    let delta = read(&dir.join(BARS_PROJECT).join(".codecraft/lite-install.json")).unwrap();
    assert_eq!(delta["base"], receipt["package"]);
}

#[test]
fn delta_binds_only_its_profile_and_accepts_reviewed_main_edits_after_binding() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let project = dir.join(BARS_PROJECT);
    let lock = project.join("codecraft.lock");
    let mut original = read(&lock).unwrap();
    let catalog = read(&dir.join("kit/kit.json")).unwrap();
    let entry = &catalog["profiles"][BARS];
    start(dir, &pin, BARS, "compile option");
    let bound = read(&lock).unwrap();
    let selected = &bound["resolved_toolchain"];
    assert_eq!(selected["backend"], "lite");
    assert_eq!(selected["example"], BARS);
    assert_eq!(selected["archive_sha256"], entry["archive_sha256"]);
    assert_eq!(selected["manifest_sha256"], entry["manifest_sha256"]);
    original["resolved_toolchain"] = selected.clone();
    assert_eq!(bound, original);
    let installed = project.join(".codecraft/lite-install.json");
    let receipt = read(&installed).unwrap();
    assert_eq!(receipt["base_sha256"], entry["base_sha256"]);
    assert!(
        !Path::new(receipt["base"].as_str().unwrap()).exists(),
        "Leaked temporary base"
    );

    let source = project.join(format!(
        "devices/sensecap-watcher/targets/examples/{BARS}/main/main.c"
    ));
    fs::write(source, "void app_main(void) {}").unwrap();
    start(dir, &pin, BARS, "source");
    assert_eq!(read(&lock).unwrap(), bound);
    invoke(dir, &["lock-project", BARS_PROJECT], true);
    let reviewed = read(&lock).unwrap();
    assert_ne!(reviewed["source_digest"], bound["source_digest"]);
    assert_eq!(reviewed["resolved_toolchain"], *selected);
    start(dir, &pin, BARS, "compile option");
    assert_eq!(read(&lock).unwrap(), reviewed);
    assert_eq!(
        read(&installed).unwrap(),
        receipt,
        "Replaced existing setup"
    );
}

// Simulate a prior build using the same attempt and locked profile. A cache
// miss would reach the fixture's forbidden compile option.
fn seed_cache(app: &Path, lock: &Value, bytes: &[u8]) {
    let app = app.canonicalize().unwrap();
    let selected = &lock["resolved_toolchain"];
    let manifest = selected["manifest_sha256"].as_str().unwrap();
    let state = app.join(".codecraft");
    let bin = state.join("lite").join(format!("{manifest}.bin"));
    let attempt = read(&state.join("build-attempt.json")).unwrap();
    fs::write(&bin, bytes).unwrap();
    write(
        &state.join("lite-receipt.json"),
        &json!({
            "schema_version":1, "backend":"lite", "status":"passed",
            "host":selected["host"], "cli":lock["cli"], "target":lock["target"],
            "example":lock["example"], "variant":lock["variant"],
            "manifest_sha256":manifest, "source_digest":lock["source_digest"],
            "toolchain":selected["toolchain"], "key":identity(&json!([app, manifest, lock])),
            "attempt":attempt, "bin":bin, "image":{"sha256":digest(&bin).unwrap()}
        }),
    )
    .unwrap();
}

#[test]
fn unedited_kit_checks_the_reference_even_on_a_matching_cache_hit() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    // The tuple also locates a single-target kit's short example ID.
    let selector = ["--target", TARGET, "--example", EXAMPLE];
    let result = start_with(dir, &pin, &selector, Some(EXAMPLE), false);
    diagnostic(&result, "compile option");
    let app = dir.join(TOUCH_PROJECT);
    let lock = read(&app.join("codecraft.lock")).unwrap();
    // A consistent local BIN and receipt must still match the authenticated
    // reference for the original, unedited source.
    seed_cache(&app, &lock, b"unexpected cached image");
    let receipt = app.join(".codecraft/lite-receipt.json");
    start(dir, &pin, EXAMPLE, "reference image mismatch");
    assert_eq!(read(&receipt).unwrap()["status"], "not_run");
    assert_eq!(read(&app.join("codecraft.lock")).unwrap(), lock);
}

#[test]
fn start_requires_one_complete_selector_and_never_guesses_a_variant() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, GX, COLOR_BARS);
    for selector in [
        &[][..],
        &["--target", INDICATOR],
        &["--example", BARS],
        &["--variant", "gx"],
        &["--profile", GX, "--variant", "gx"],
        &["--profile", GX, "--target", TARGET, "--example", BARS],
    ] {
        cli::usage_error(dir, &start_args(&pin, selector));
    }
    for selector in [
        &["--profile", BARS][..],
        &["--target", INDICATOR, "--example", BARS],
        &["--target", INDICATOR, "--example", BARS, "--variant", "GX"],
        &[
            "--target",
            INDICATOR,
            "--example",
            EXAMPLE,
            "--variant",
            "dx",
        ],
        &["--target", TARGET, "--example", BARS, "--variant", "dx"],
        &["--target", "esp-idf/absent", "--example", BARS],
    ] {
        reject_selection(dir, &pin, selector, "unknown lite kit profile");
    }
    for &(name, ..) in COLOR_BARS {
        assert!(!dir
            .join("kit/examples")
            .join(name)
            .join(".codecraft")
            .exists());
    }
}

#[test]
fn even_a_single_variant_requires_an_exact_selection_and_cache_receipt() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, GX, &[COLOR_BARS[2]]);
    reject_selection(
        dir,
        &pin,
        &["--target", INDICATOR, "--example", BARS],
        "unknown lite kit profile",
    );
    start(dir, &pin, GX, "compile option");
    let app = dir.join("kit/examples").join(GX);
    let lock = read(&app.join("codecraft.lock")).unwrap();
    seed_cache(&app, &lock, GX.as_bytes());
    // Leave the key, BIN, attempt and manifest intact. A DX receipt cannot
    // authorize a GX cache hit and must cause a new build attempt.
    let receipt = app.join(".codecraft/lite-receipt.json");
    let mut other = read(&receipt).unwrap();
    other["variant"] = json!("dx");
    write(&receipt, &other).unwrap();
    start(dir, &pin, GX, "compile option");
    assert_eq!(read(&receipt).unwrap()["status"], "not_run");
    assert_eq!(read(&app.join("codecraft.lock")).unwrap(), lock);
}

#[test]
fn same_example_starts_by_exact_board_and_variant_then_by_profile_id() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, GX, COLOR_BARS);
    let catalog = read(&dir.join("kit/kit.json")).unwrap();
    // DX borrows an unpacked GX archive. Watcher can later reuse the installed
    // GX tree. Neither delta may bind or rebuild its donor.
    let mut installed_base = None;
    for (name, target, example, variant) in [COLOR_BARS[1], COLOR_BARS[2], COLOR_BARS[0]] {
        let mut selector = vec!["--target", target, "--example", example];
        if let Some(v) = variant {
            selector.extend(["--variant", v]);
        }
        let first = start_with(dir, &pin, &selector, Some(name), false);
        diagnostic(&first, "compile option");
        let app = dir.join("kit/examples").join(name);
        let lock = read(&app.join("codecraft.lock")).unwrap();
        let install = read(&app.join(".codecraft/lite-install.json")).unwrap();
        let entry = &catalog["profiles"][name];
        assert_eq!(install["base_sha256"], entry["base_sha256"]);
        if name == GX {
            assert_eq!(install.get("base"), Some(&Value::Null));
            installed_base = Some(install["package"].clone());
        } else if let Some(base) = &installed_base {
            assert_eq!(&install["base"], base);
        } else {
            assert!(!Path::new(install["base"].as_str().unwrap()).exists());
        }
        for record in [&install, &lock["resolved_toolchain"]] {
            assert_eq!(record["archive_sha256"], entry["archive_sha256"]);
            assert_eq!(record["manifest_sha256"], entry["manifest_sha256"]);
        }

        seed_cache(&app, &lock, name.as_bytes());
        let result = start_with(dir, &pin, &["--profile", name], Some(name), true);
        let data = &result["data"];
        assert_eq!(data["profile"], name);
        assert_eq!(data["cache_hit"], true);
        assert_eq!(data["image"]["sha256"], entry["bin_sha256"]);
        assert_eq!(data["device_verification"], "not_run");
        assert_eq!(data["resolved_toolchain"], lock["resolved_toolchain"]);
        let mut case = format!("{target}/{example}");
        if let Some(v) = variant {
            case.push('/');
            case.push_str(v);
        }
        assert_eq!(data["results"][0]["name"], case);
        for record in [
            &lock,
            &install,
            &lock["resolved_toolchain"],
            data,
            &data["results"][0],
        ] {
            assert_eq!(record["target"], target);
            assert_eq!(record["example"], example);
            assert_eq!(record.get("variant"), Some(&json!(variant)));
        }
    }
}

#[test]
fn start_rejects_wrong_board_or_variant_in_existing_records_before_any_writes() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, GX, COLOR_BARS);
    let app = dir.join("kit/examples").join(GX);
    let selector = ["--profile", GX];
    let plan = plan_full(dir, GX);
    let pending = app.join(".codecraft/lite-plan.json");
    edit_review(&pending, &plan, "variant", json!("dx"));
    reject_selection(dir, &pin, &selector, "toolchain");
    write(&pending, &plan).unwrap();
    start(dir, &pin, GX, "compile option");

    // A bound project may have a reviewed source edit, so the initial lock
    // digest cannot be used to detect a changed selection on this path.
    let path = app.join("codecraft.lock");
    let bound = read(&path).unwrap();
    for (field, other) in [("target", TARGET), ("variant", "dx")] {
        let mut changed = bound.clone();
        changed[field] = json!(other);
        write(&path, &changed).unwrap();
        reject_selection(dir, &pin, &selector, "kit lock");
        let mut changed = bound.clone();
        changed["resolved_toolchain"][field] = json!(other);
        write(&path, &changed).unwrap();
        reject_selection(dir, &pin, &selector, "toolchain");
    }
    write(&path, &bound).unwrap();
    let receipt = app.join(".codecraft/lite-install.json");
    let applied = read(&receipt).unwrap();
    for (field, other) in [
        ("variant", json!("dx")),
        ("toolchain", json!({"status":"passed","compiler":"other"})),
    ] {
        edit_review(&receipt, &applied, field, other);
        reject_selection(dir, &pin, &selector, "toolchain");
    }
}

#[test]
fn a_repinned_donor_manifest_still_has_to_match_its_own_variant() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, GX, COLOR_BARS);
    start(dir, &pin, GX, "compile option");
    let app = dir.join("kit/examples").join(GX);
    let receipt = read(&app.join(".codecraft/lite-install.json")).unwrap();
    let path = Path::new(receipt["package"].as_str().unwrap()).join("manifest.json");
    let mut manifest = read(&path).unwrap();
    manifest["variant"] = json!("dx");
    write(&path, &manifest).unwrap();
    let catalog = dir.join("kit/kit.json");
    let mut changed = read(&catalog).unwrap();
    changed["profiles"][GX]["manifest_sha256"] = json!(digest(&path).unwrap());
    write(&catalog, &changed).unwrap();
    reject_selection(
        dir,
        &digest(&catalog).unwrap(),
        &["--profile", COLOR_BARS[1].0],
        "base profile mismatch",
    );
}

#[test]
fn replacing_hard_linked_build_records_preserves_the_sibling_project() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    start(dir, &pin, EXAMPLE, "compile option");
    let state = dir.join(TOUCH_PROJECT).join(".codecraft");
    let sibling = dir.join(BARS_PROJECT).join("codecraft.lock");
    for file in [
        "build-attempt.json",
        "lite-receipt.json",
        "build-receipt.json",
    ] {
        let path = state.join(file);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        fs::hard_link(&sibling, &path).unwrap();
    }
    start(dir, &pin, EXAMPLE, "compile option");
    assert_eq!(
        read(&state.join("build-attempt.json")).unwrap()["backend"],
        "lite"
    );
    for file in ["lite-receipt.json", "build-receipt.json"] {
        assert_eq!(read(&state.join(file)).unwrap()["status"], "not_run");
    }
}
