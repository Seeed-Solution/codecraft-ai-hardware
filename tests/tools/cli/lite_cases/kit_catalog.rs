use super::*;

const BARS: &str = "display_color_bars";

fn list(dir: &Path, pin: &str, success: bool) -> Value {
    invoke(
        dir,
        &["lite", "kit", "list", "--kit", "kit", "--sha256", pin],
        success,
    )
}

fn blocked(dir: &Path, pin: &str, expected: &str) {
    let result = list(dir, pin, false);
    assert_eq!(result["error"]["type"], "contract");
    let message = result["error"]["message"].as_str().unwrap();
    assert!(
        message.to_lowercase().contains(expected),
        "Expected {expected:?}: {message}"
    );
}

fn reject_bytes(dir: &Path, bytes: &[u8], reason: &str) {
    fs::write(dir.join("kit/kit.json"), bytes).unwrap();
    blocked(dir, &hash(bytes), reason);
}

fn repinned(dir: &Path, catalog: &Value, reason: &str) {
    reject_bytes(dir, &serde_json::to_vec(catalog).unwrap(), reason);
}

#[test]
fn list_binds_exact_catalog_bytes_host_and_both_cli_copies() {
    let tmp = export();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    let path = dir.join("kit/kit.json");
    let catalog = read(&path).unwrap();
    let result = list(dir, &pin, true);
    let data = &result["data"];
    assert_eq!(data["status"], "passed");
    assert_eq!(data["kit_sha256"], pin);
    assert_eq!(data["schema_version"], 2);
    assert_eq!(data["target"], TARGET);
    assert_eq!(data["profiles"], catalog["profiles"]);
    for example in [EXAMPLE, BARS] {
        let entry = &data["profiles"][example];
        assert_eq!(entry["target"], TARGET);
        assert_eq!(entry["example"], example);
        assert_eq!(entry.get("variant"), Some(&Value::Null));
    }

    // Equivalent JSON still needs a new pin.
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b' ');
    fs::write(&path, bytes).unwrap();
    blocked(dir, &pin, "digest mismatch");
    let mut changed = catalog.clone();
    changed["host"] = json!("other-host");
    write(&path, &changed).unwrap();
    blocked(dir, &digest(&path).unwrap(), "host mismatch");

    write(&path, &catalog).unwrap();
    let bundled = dir.join(format!("kit/codecraft{}", std::env::consts::EXE_SUFFIX));
    fs::remove_file(&bundled).unwrap();
    fs::write(&bundled, b"other executable").unwrap();
    blocked(dir, &digest(&path).unwrap(), "bundled");

    // Matching the replacement bundled executable cannot authorize the running one.
    let mut changed = catalog;
    changed["cli_sha256"] = json!(digest(&bundled).unwrap());
    write(&path, &changed).unwrap();
    blocked(dir, &digest(&path).unwrap(), "cli digest mismatch");
}

#[test]
fn list_distinguishes_the_same_example_across_boards_and_variants() {
    let tmp = export();
    let dir = tmp.path();
    let profiles = kit_fixture::COLOR_BARS;
    let watcher = profiles[0].0;
    let dx = profiles[1].0;
    let gx = profiles[2].0;
    let pin = kit_fixture::create_for(dir, dx, profiles);
    let path = dir.join("kit/kit.json");
    let catalog = read(&path).unwrap();
    let result = list(dir, &pin, true);
    let data = &result["data"];
    assert_eq!(data["base"], dx);
    assert_eq!(data.get("target"), Some(&Value::Null));
    assert_eq!(data["profiles"], catalog["profiles"]);
    assert_eq!(data["profiles"].as_object().unwrap().len(), profiles.len());
    for &(name, target, example, variant) in profiles {
        let entry = &data["profiles"][name];
        assert_eq!(entry["target"], target);
        assert_eq!(entry["example"], example);
        assert_eq!(entry["variant"], json!(variant));
    }

    let mut changed = catalog.clone();
    changed["profiles"][dx]["variant"] = json!("different");
    write(&path, &changed).unwrap();
    blocked(dir, &pin, "digest mismatch");
    repinned(dir, &changed, "invalid");

    let mut changed = catalog.clone();
    changed["target"] = json!(TARGET);
    repinned(dir, &changed, "target mismatch");
    changed.as_object_mut().unwrap().remove("target");
    repinned(dir, &changed, "missing lite kit target");

    for (target, reason) in [
        ("other/sensecap-watcher", "invalid lite kit stack"),
        ("esp-idf/../sensecap-watcher", "invalid lite kit target"),
    ] {
        let mut changed = catalog.clone();
        changed["profiles"][watcher]["target"] = json!(target);
        repinned(dir, &changed, reason);
    }

    // Watcher has no variant but still needs its board prefix in a mixed kit.
    let mut changed = catalog.clone();
    let entries = changed["profiles"].as_object_mut().unwrap();
    let entry = entries.remove(watcher).unwrap();
    entries.insert(BARS.into(), entry);
    repinned(dir, &changed, "invalid");

    // Removing Watcher leaves one target with two distinct variants.
    let mut indicator = catalog;
    indicator["profiles"]
        .as_object_mut()
        .unwrap()
        .remove(watcher);
    indicator["target"] = json!(profiles[1].1);
    write(&path, &indicator).unwrap();
    let result = list(dir, &digest(&path).unwrap(), true);
    assert_eq!(result["data"]["target"], indicator["target"]);
    assert_eq!(result["data"]["profiles"], indicator["profiles"]);
    let entries = indicator["profiles"].as_object_mut().unwrap();
    let entry = entries.remove(gx).unwrap();
    entries.insert(BARS.into(), entry);
    repinned(dir, &indicator, "invalid");
}

#[test]
fn list_requires_schema_two_and_explicit_identity_fields() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::create(dir);
    let catalog = read(&dir.join("kit/kit.json")).unwrap();
    let mut old = catalog.clone();
    old["schema_version"] = json!(1);
    repinned(dir, &old, "unknown lite kit schema");
    for entry in old["profiles"].as_object_mut().unwrap().values_mut() {
        for key in ["target", "example", "variant"] {
            entry.as_object_mut().unwrap().remove(key);
        }
    }
    repinned(dir, &old, "unknown lite kit schema");

    let mut changed = catalog.clone();
    changed["target"] = Value::Null;
    repinned(dir, &changed, "target mismatch");
    for (field, reason) in [
        ("target", "missing field"),
        ("example", "missing field"),
        ("variant", "missing lite kit variant"),
        ("base_sha256", "missing lite kit base_sha256"),
    ] {
        let mut changed = catalog.clone();
        changed["profiles"][EXAMPLE]
            .as_object_mut()
            .unwrap()
            .remove(field);
        repinned(dir, &changed, reason);
    }
}

#[test]
fn list_rejects_unsafe_names_ambiguous_aliases_and_inconsistent_identities() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::create(dir);
    let catalog = read(&dir.join("kit/kit.json")).unwrap();
    let delta = &catalog["profiles"][BARS];
    let mut changed = catalog.clone();
    changed["profiles"]["sensecap-watcher--display_color_bars"] = delta.clone();
    repinned(dir, &changed, "duplicate lite kit profile identity");
    let mut changed = catalog.clone();
    let mut entry = delta.clone();
    entry["example"] = json!("TOUCH_READ");
    changed["profiles"]["TOUCH_READ"] = entry;
    repinned(dir, &changed, "ambiguous");

    // Make the example agree with the ID to isolate component validation.
    for name in [
        "../escape",
        r"..\escape",
        "/outside",
        "NUL",
        "-name",
        "name-",
        "a--b",
    ] {
        let mut changed = catalog.clone();
        let mut entry = delta.clone();
        entry["example"] = json!(name);
        changed["profiles"][name] = entry;
        repinned(dir, &changed, "invalid");
    }
    for (field, value, reason) in [
        (
            "example",
            "different_example",
            "invalid lite kit profile identity",
        ),
        ("variant", "../escape", "invalid lite kit variant"),
        ("variant", "", "invalid lite kit variant"),
        ("variant", "DX", "invalid lite kit variant"),
    ] {
        let mut changed = catalog.clone();
        changed["profiles"][BARS][field] = json!(value);
        repinned(dir, &changed, reason);
    }

    let mut changed = catalog.clone();
    let entries = changed["profiles"].as_object_mut().unwrap();
    let mut entry = entries.remove(BARS).unwrap();
    entry["variant"] = json!("v1");
    entries.insert("sensecap-watcher--v1--display_color_bars".into(), entry);
    repinned(dir, &changed, "inconsistent lite kit variant");
}

#[test]
fn list_rejects_invalid_profiles_even_when_repinned() {
    let tmp = export();
    let dir = tmp.path();
    kit_fixture::create(dir);
    let catalog = read(&dir.join("kit/kit.json")).unwrap();
    let base = &catalog["profiles"][EXAMPLE];
    let mut changed = catalog.clone();
    changed["base"] = json!("absent");
    repinned(dir, &changed, "missing lite kit base");
    for (name, field, replacement, reason) in [
        (EXAMPLE, "base_sha256", base["tree_sha256"].clone(), "base"),
        (BARS, "base_sha256", Value::Null, "base"),
        (BARS, "base_sha256", json!(hash(b"other base")), "base"),
        (EXAMPLE, "bin_sha256", json!("invalid"), "invalid sha-256"),
        (EXAMPLE, "archive_bytes", json!(0), "sizes"),
        (EXAMPLE, "installed_bytes", json!(u64::MAX), "sizes"),
        (EXAMPLE, "archive", json!("../other.ccl"), "unknown field"),
    ] {
        let mut changed = catalog.clone();
        changed["profiles"][name][field] = replacement;
        repinned(dir, &changed, reason);
    }
    let mut changed = catalog.clone();
    for i in 0..63 {
        let name = format!("extra_{i}");
        let mut entry = catalog["profiles"][BARS].clone();
        entry["example"] = json!(name);
        changed["profiles"][name] = entry;
    }
    repinned(dir, &changed, "64 profiles");

    // A repeated profile name must fail before conversion to a map.
    let duplicate = catalog.to_string().replacen(
        r#""touch_read":"#,
        &format!(r#""touch_read":{base},"touch_read":"#),
        1,
    );
    reject_bytes(dir, duplicate.as_bytes(), "duplicate key");
    let mut oversized = serde_json::to_vec(&catalog).unwrap();
    oversized.resize((64 << 10) + 1, b' ');
    reject_bytes(dir, &oversized, "too large");
}
