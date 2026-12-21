//! The synthetic SDK has a deliberately invalid compile option. Creating a
//! project must bind a working installation without dispatching a build.
use super::*;
use kit_fixture::{Profile, COLOR_BARS};
use registry_fixture::Registry;

const WATCHER: Profile<'_> = COLOR_BARS[0];
const DX: Profile<'_> = COLOR_BARS[1];
const GX: Profile<'_> = COLOR_BARS[2];

fn selector((_, target, example, variant): Profile<'_>) -> Vec<&str> {
    let mut args = vec!["--target", target, "--example", example];
    if let Some(id) = variant {
        args.extend(["--variant", id]);
    }
    args
}

fn create<'a>(profile: Profile<'a>, output: &'a str) -> Vec<&'a str> {
    let mut args = vec![
        "new",
        "--backend",
        "lite",
        "--lite-config",
        "trust.json",
        "--output",
        output,
    ];
    args.extend(selector(profile));
    args
}

fn fetch(profile: Profile<'_>) -> Vec<&str> {
    let mut args = vec!["lite", "registry", "fetch", "--config", "trust.json"];
    args.extend(selector(profile));
    args
}

fn denied(dir: &Path, args: &[&str], expected: &str) {
    let result = invoke(dir, args, false);
    assert_eq!(result["error"]["type"], "contract", "{args:?}: {result}");
    let message = result["error"]["message"].as_str().unwrap();
    assert!(
        message.to_lowercase().contains(expected),
        "{args:?}: expected {expected:?}, got {message}"
    );
}

fn assert_bound(dir: &Path, output: &str, profile: Profile<'_>, result: &Value) {
    let (name, target, example, variant) = profile;
    let app = dir.join(output).canonicalize().unwrap();
    let state = app.join(".codecraft");
    let catalog = read(&dir.join("kit/kit.json")).unwrap();
    let entry = &catalog["profiles"][name];
    let mut original = read(&dir.join("kit/examples").join(name).join("codecraft.lock")).unwrap();
    let lock = read(&app.join("codecraft.lock")).unwrap();
    let selected = &lock["resolved_toolchain"];
    let receipt = read(&state.join("lite-install.json")).unwrap();
    let data = &result["data"];
    assert_eq!(data["status"], "passed");
    assert_eq!(data["profile"], name);
    assert_eq!(data["path"], json!(app));
    assert_eq!(data["device_verification"], "not_run");
    assert_eq!(data["toolchain"], *selected);
    assert_eq!(data["source_digest"], original["source_digest"]);
    assert_eq!(
        data["origin_source_digest"],
        original["origin"]["target_source_digest"]
    );
    for record in [data, selected, &receipt] {
        assert_eq!(record["backend"], "lite");
        assert_eq!(record["target"], target);
        assert_eq!(record["example"], example);
        assert_eq!(record.get("variant"), Some(&json!(variant)));
        assert_eq!(record["host"], catalog["host"]);
        assert_eq!(record["manifest_sha256"], entry["manifest_sha256"]);
        assert_eq!(record["archive_sha256"], entry["archive_sha256"]);
    }
    original["resolved_toolchain"] = selected.clone();
    assert_eq!(lock, original, "Only the toolchain binding may change");
    let package = state
        .join("lite-sdk")
        .join(entry["archive_sha256"].as_str().unwrap());
    assert_eq!(receipt["project"], json!(app));
    assert_eq!(receipt["package"], json!(package));
    assert_eq!(receipt["lock_sha256"], entry["lock_sha256"]);
    assert_eq!(receipt["base_sha256"], entry["base_sha256"]);
    assert_eq!(
        digest(&package.join("manifest.json")).unwrap(),
        entry["manifest_sha256"]
    );
    for path in [
        "lite-plan.json",
        "build-attempt.json",
        "lite-receipt.json",
        "build-receipt.json",
        "lite",
    ] {
        assert!(
            !state.join(path).exists(),
            "Unexpected state after new: {path}"
        );
    }
    let verification = invoke(dir, &["verify-project", output], true);
    assert_eq!(verification["data"]["status"], "passed");
    assert_eq!(verification["data"]["cli_changed"], false);
}

#[test]
fn fetch_only_the_selected_delta_then_create_and_rebind_offline() {
    let reg = Registry::new();
    let dir = reg.dir();
    let index = reg.index();
    let mut args = create(GX, "app");
    args.push("--offline");
    invoke(dir, &args, false);
    assert!(!dir.join("app").exists());
    let fetched = invoke(dir, &fetch(GX), true);
    let fetch = &fetched["data"];
    let sdk = &index["kit"]["profiles"];
    let bytes = sdk[WATCHER.0]["archive_bytes"].as_u64().unwrap()
        + sdk[GX.0]["archive_bytes"].as_u64().unwrap()
        + index["projects"][GX.0]["bytes"].as_u64().unwrap();
    assert_eq!(fetch["profile"], GX.0);
    assert_eq!(fetch["cache_hit"], false);
    assert_eq!(fetch["blob_count"], 3);
    assert_eq!(fetch["transferred_bytes"], bytes);
    let cached = |pin: &Value| {
        dir.join("cache/blobs")
            .join(format!("{}.ccl", pin.as_str().unwrap()))
    };
    for &(name, ..) in COLOR_BARS {
        let sdk = &index["kit"]["profiles"][name]["archive_sha256"];
        assert_eq!(cached(sdk).is_file(), name == WATCHER.0 || name == GX.0);
        assert_eq!(
            cached(&index["projects"][name]["sha256"]).is_file(),
            name == GX.0
        );
    }
    assert!(!dir.join("app").exists());
    fs::rename(dir.join("release"), dir.join("unavailable")).unwrap();
    let mut uncached = create(DX, "app");
    uncached.push("--offline");
    invoke(dir, &uncached, false);
    assert!(!dir.join("app").exists());
    let result = invoke(dir, &args, true);
    assert_eq!(result["data"]["index_sha256"], fetch["index_sha256"]);
    assert_eq!(result["data"]["offline"], true);
    assert_eq!(result["data"]["cache_hit"], true);
    assert_eq!(result["data"]["transferred_bytes"], 0);
    assert_bound(dir, "app", GX, &result);

    let base = dir.join("cache/bases").join(
        index["kit"]["profiles"][WATCHER.0]["archive_sha256"]
            .as_str()
            .unwrap(),
    );
    let extra = base.join("untracked");
    let mut repeat = create(GX, "second");
    repeat.push("--offline");
    fs::write(&extra, "unrelated").unwrap();
    denied(dir, &repeat, "base");
    assert!(!dir.join("second").exists());
    fs::remove_file(extra).unwrap();
    let link = dir.join("external.a");
    fs::hard_link(base.join("lib.a"), &link).unwrap();
    denied(dir, &repeat, "hard link");
    assert!(!dir.join("second").exists());
    fs::remove_file(link).unwrap();

    // The committed project and receipt must work without the cache and
    // without any temporary path retained from the installer.
    fs::rename(dir.join("cache"), dir.join("unused-cache")).unwrap();
    let bound = read(&dir.join("app/codecraft.lock")).unwrap();
    let rebound = invoke(
        dir,
        &["lock-project", "app", "--toolchain", "--backend", "lite"],
        true,
    );
    assert_eq!(rebound["data"], bound);
    reject(dir, &["build-project", "app"], "compile option");
    assert_eq!(
        read(&dir.join("app/.codecraft/build-attempt.json")).unwrap()["backend"],
        "lite"
    );
}

#[test]
fn standalone_new_uses_explicit_backend_and_config_environment() {
    let reg = Registry::new();
    let dir = reg.dir();
    let mut args = vec!["new", "--backend", "lite", "--output", "app"];
    args.extend(selector(WATCHER));
    // No --root or checkout on the consumer side, and no inherited SDK.
    let output = Command::new(env!("CARGO_BIN_EXE_codecraft"))
        .current_dir(dir)
        .args(args)
        .env("CODECRAFT_LITE_CONFIG", dir.join("trust.json"))
        .env_remove("IDF_PATH")
        .env("PATH", dir.join("tools"))
        .env("PROBE_LOG", dir.join("probed"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!dir.join("probed").exists());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["data"]["blob_count"], 2);
    assert_eq!(result["data"]["offline"], false);
    assert_bound(dir, "app", WATCHER, &result);

    // An existing output is never a resume request, even for the same profile.
    let app = dir.join("app");
    fs::write(app.join("notes.txt"), "user edits").unwrap();
    let before = integrity::tree(&app).unwrap();
    invoke(dir, &create(WATCHER, "app"), false);
    invoke(dir, &create(DX, "app"), false);
    denied(dir, &create(WATCHER, "app/../escape"), "traversal");
    assert!(!dir.join("escape").exists());
    assert_eq!(integrity::tree(&app).unwrap(), before);
}

#[test]
fn new_rejects_guessed_variants_full_fallback_and_foreign_hosts() {
    let reg = Registry::new();
    let dir = reg.dir();
    let mut bare = vec!["new", "--output", "app"];
    bare.extend(selector(WATCHER));
    for flags in [
        &["--offline"][..],
        &["--lite-config", "trust.json"],
        &["--backend", "lite"], // No explicit or environment trust configuration.
    ] {
        let args = [bare.as_slice(), flags].concat();
        let result = invoke(dir, &args, false);
        assert_eq!(result["error"]["type"], "contract", "{result}");
        assert!(!dir.join("app").exists());
    }
    for (flag, value) in [
        ("--brief", json!({"name":"custom"})),
        ("--skills", json!([])),
    ] {
        write(&dir.join("custom.json"), &value).unwrap();
        let mut args = create(GX, "app");
        args.extend([flag, "custom.json"]);
        denied(dir, &args, flag);
        assert!(!dir.join("app").exists());
    }
    for (target, example, variant) in [
        (GX.1, GX.2, None),
        (GX.1, GX.2, Some("GX")),
        (WATCHER.1, WATCHER.2, DX.3),
        // This example is available in the reference checkout only.
        (WATCHER.1, EXAMPLE, None),
    ] {
        let args = create(("", target, example, variant), "app");
        let result = invoke(dir, &args, false);
        assert_eq!(result["error"]["type"], "contract", "{result}");
        assert!(!dir.join("app").exists());
    }
    let mut index = reg.index();
    index["generation"] = json!(2);
    index["kit"]["host"] = json!("foreign-host");
    write(&dir.join("release/index.json"), &index).unwrap();
    reg.sign_unchecked();
    denied(dir, &create(GX, "app"), "host");
    assert!(!dir.join("app").exists());
    assert!(
        !dir.join("cache/blobs").is_dir()
            || fs::read_dir(dir.join("cache/blobs"))
                .unwrap()
                .next()
                .is_none()
    );
}

// Use real CCL archives and fresh signatures. Each failing case must reach
// template or SDK validation, even with generation checks and caching active.
fn repack(dir: &Path, template: &Path) -> Value {
    let temp = dir.join("template.ccl");
    let record = codecraft::lite_bundle::pack(template, &temp, None).unwrap();
    let pin = record["sha256"].as_str().unwrap();
    fs::rename(&temp, dir.join(format!("release/blobs/{pin}.ccl"))).unwrap();
    json!({"sha256": pin, "bytes": record["archive_bytes"]})
}

#[test]
fn signed_inconsistent_templates_and_sdk_claims_leave_no_partial_project() {
    let reg = Registry::new();
    let dir = reg.dir();
    let original = reg.index();
    let parent = dir.join("out");
    fs::create_dir(&parent).unwrap();
    let output = "out/new/app";
    let args = create(GX, output);
    let publish = |mut index: Value| {
        index["generation"] = json!(reg.index()["generation"].as_u64().unwrap() + 1);
        write(&dir.join("release/index.json"), &index).unwrap();
        reg.sign();
    };
    let check = |index: Value, reason: &str| {
        publish(index);
        denied(dir, &args, reason);
        assert!(
            fs::read_dir(&parent).unwrap().next().is_none(),
            "Left staging or parent directories after {reason}"
        );
    };

    let mut swapped = original.clone();
    for (name, other) in [(GX.0, DX.0), (DX.0, GX.0)] {
        swapped["projects"][name] = original["projects"][other].clone();
        swapped["kit"]["profiles"][name]["lock_sha256"] =
            original["kit"]["profiles"][other]["lock_sha256"].clone();
    }
    check(swapped, "variant");

    let template = dir.join("template");
    let pin = original["projects"][GX.0]["sha256"].as_str().unwrap();
    codecraft::lite_bundle::install(
        &dir.join(format!("release/blobs/{pin}.ccl")),
        &template,
        None,
        pin,
    )
    .unwrap();
    let changed = || {
        let mut index = original.clone();
        index["projects"][GX.0] = repack(dir, &template);
        index
    };
    let lock = template.join("codecraft.lock");
    let bytes = fs::read(&lock).unwrap();
    fs::write(&lock, [bytes.as_slice(), b"\n"].concat()).unwrap();
    check(changed(), "lock digest");
    fs::write(&lock, bytes).unwrap();

    let state = template.join(".codecraft");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("lite-install.json"), b"{}").unwrap();
    check(changed(), "unexpected");
    fs::remove_dir_all(state).unwrap();
    fs::create_dir(template.join("empty")).unwrap();
    check(changed(), "unexpected");
    fs::remove_dir(template.join("empty")).unwrap();

    // main.c may be edited after import. Its initial bytes still have to
    // match the captured manifest, even with a valid, freshly signed lock.
    let source = format!(
        "devices/sensecap-indicator/targets/examples/{}/main/main.c",
        GX.2
    );
    fs::write(template.join(source), "void app_main(void) {}").unwrap();
    invoke(dir, &["lock-project", "template"], true);
    let mut modified = changed();
    modified["kit"]["profiles"][GX.0]["lock_sha256"] = json!(digest(&lock).unwrap());
    check(modified, "source digest");

    for (field, reason) in [
        ("manifest_sha256", "toolchain"),
        ("tree_sha256", "setup plan"),
        ("bin_sha256", "reference bin"),
    ] {
        let mut index = original.clone();
        index["kit"]["profiles"][GX.0][field] = json!(hash(b"another profile"));
        check(index, reason);
    }
    publish(original);
    let result = invoke(dir, &args, true);
    assert_bound(dir, output, GX, &result);
    assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
}
