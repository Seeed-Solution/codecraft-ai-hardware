//! A selected board kit must work without its source or an external base.
use super::*;
use kit_fixture::COLOR_BARS;
use std::collections::BTreeSet;

fn select(dir: &Path, pin: &str, filter: &[&str], out: &str, success: bool) -> Value {
    let mut args = vec!["lite", "kit", "select", "--kit", "kit", "--sha256", pin];
    args.extend_from_slice(filter);
    args.extend(["--output", out]);
    invoke(dir, &args, success)
}

fn children(path: &Path) -> BTreeSet<String> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn rebases_board_and_exact_variant_into_independent_kits() {
    let tmp = workspace();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, COLOR_BARS[0].0, COLOR_BARS);
    let source = dir.join("kit");
    let before = read(&source.join("kit.json")).unwrap();
    let (dx, board, example, _) = COLOR_BARS[1];
    let gx = COLOR_BARS[2].0;
    let mut filter = vec!["--target", board];
    let all = select(dir, &pin, &filter, "board", true);
    filter.extend(["--example", example, "--variant", "gx"]);
    let exact = select(dir, &pin, &filter, "variant", true);
    assert_eq!(digest(&source.join("kit.json")).unwrap(), pin);
    // Remove the input kit and producer pairs from the consumer's search path.
    fs::rename(&source, dir.join("original")).unwrap();
    fs::rename(dir.join("input"), dir.join("pairs")).unwrap();
    for (out, result, expected) in [("board", all, vec![dx, gx]), ("variant", exact, vec![gx])] {
        let data = &result["data"];
        let selected = dir.join(out);
        let new_pin = digest(&selected.join("kit.json")).unwrap();
        assert_eq!(data["status"], "passed");
        assert_eq!(data["source_kit_sha256"], pin);
        assert_eq!(data["kit_sha256"], new_pin);
        assert_eq!(data["device_verification"], "not_run");
        assert_eq!(data["target"], board);
        assert_eq!(data["base"], expected[0]);
        assert_eq!(data["profile_count"], expected.len());
        assert_eq!(
            children(&selected.join("examples")),
            expected.iter().map(|name| name.to_string()).collect()
        );
        let check = invoke(
            dir,
            &["lite", "kit", "check", "--kit", out, "--sha256", &new_pin],
            true,
        );
        let checked = &check["data"];
        let mut archive_bytes = 0;
        let mut installed_bytes = 0;
        for name in expected {
            let entry = &checked["profiles"][name];
            let original = &before["profiles"][name];
            for key in [
                "target",
                "variant",
                "example",
                "lock_sha256",
                "manifest_sha256",
                "tree_sha256",
                "bin_sha256",
                "installed_bytes",
            ] {
                assert_eq!(entry[key], original[key], "{name}/{key}");
            }
            assert!(original["base_sha256"].is_string());
            if data["base"] == name {
                assert!(entry["base_sha256"].is_null());
            } else {
                assert_eq!(entry["base_sha256"], checked["profiles"][dx]["tree_sha256"]);
                assert_eq!(entry["reuse_bytes"], 4096);
            }
            let package = selected.join(format!("packages/{name}.ccl"));
            archive_bytes += fs::metadata(package).unwrap().len();
            installed_bytes += original["installed_bytes"].as_u64().unwrap();
        }
        assert_eq!(data["archive_bytes"], archive_bytes);
        assert_eq!(data["installed_bytes"], installed_bytes);
    }
}

#[test]
fn preserves_the_selected_donor_even_when_it_sorts_last() {
    let tmp = workspace();
    let dir = tmp.path();
    let pin = kit_fixture::create(dir);
    // display_color_bars sorts before touch_read. Keeping both should leave
    // content-addressed archives and all catalog pins intact.
    let result = select(dir, &pin, &["--target", TARGET], "board", true);
    assert_eq!(result["data"]["base"], EXAMPLE);
    assert_eq!(digest(&dir.join("board/kit.json")).unwrap(), pin);
    assert_eq!(
        integrity::tree(&dir.join("board/packages")).unwrap(),
        integrity::tree(&dir.join("kit/packages")).unwrap()
    );
}

fn rejected(dir: &Path, pin: &str, filter: &[&str], out: &str) -> String {
    let before = children(dir);
    let result = select(dir, pin, filter, out, false);
    assert_eq!(
        children(dir),
        before,
        "Left a partial destination or staging tree"
    );
    result["error"]["message"]
        .as_str()
        .or_else(|| result["data"]["reason"].as_str())
        .unwrap_or_else(|| panic!("Missing selection diagnostic: {result}"))
        .to_owned()
}

#[test]
fn rejects_untrusted_or_ambiguous_selection_without_publishing() {
    let tmp = workspace();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, COLOR_BARS[0].0, COLOR_BARS);
    let (_, board, example, _) = COLOR_BARS[1];
    let filter = ["--target", board];
    let bad_pin = rejected(dir, &hash(b"wrong pin"), &filter, "out");
    assert!(bad_pin.contains("digest mismatch"), "{bad_pin}");
    for bad in [
        vec!["--target", "esp-idf/unknown"],
        vec!["--target", board, "--example", "unknown"],
        vec!["--target", board, "--example", example],
        vec![
            "--target",
            board,
            "--example",
            example,
            "--variant",
            "unknown",
        ],
        vec!["--target", TARGET, "--example", example, "--variant", "dx"],
    ] {
        rejected(dir, &pin, &bad, "out");
    }
    rejected(dir, &pin, &filter, "kit/subset");
    assert!(!dir.join("kit/subset").exists());
    fs::create_dir(dir.join("out")).unwrap();
    fs::write(dir.join("out/kit.json"), b"keep").unwrap();
    rejected(dir, &pin, &filter, "out");
    assert_eq!(fs::read(dir.join("out/kit.json")).unwrap(), b"keep");

    let path = dir.join("kit/kit.json");
    let mut catalog = read(&path).unwrap();
    catalog["host"] = json!("foreign-host");
    write(&path, &catalog).unwrap();
    let reason = rejected(dir, &digest(&path).unwrap(), &filter, "foreign");
    assert!(reason.contains("host mismatch"), "{reason}");
}

#[test]
fn rejects_changed_donor_and_rechecks_selected_profiles() {
    let tmp = workspace();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, COLOR_BARS[0].0, COLOR_BARS);
    let filter = ["--target", COLOR_BARS[1].1];
    let root = dir.join("kit");
    let extra = root.join("unexpected");
    fs::write(&extra, b"not part of the distribution").unwrap();
    rejected(dir, &pin, &filter, "out");
    fs::remove_file(extra).unwrap();
    for file in [
        format!("packages/{}.ccl", COLOR_BARS[0].0),
        format!("packages/{}.ccl", COLOR_BARS[2].0),
        format!("examples/{}/project.yaml", COLOR_BARS[1].0),
    ] {
        let path = root.join(file);
        let original = fs::read(&path).unwrap();
        let mut damaged = original.clone();
        damaged[0] ^= 1;
        fs::write(&path, &damaged).unwrap();
        rejected(dir, &pin, &filter, "out");
        assert_eq!(fs::read(&path).unwrap(), damaged);
        fs::write(path, original).unwrap();
    }
    // A valid catalog digest is insufficient if its reference is inconsistent
    // with the actual second archive. No earlier selection may be published.
    let path = root.join("kit.json");
    let mut catalog = read(&path).unwrap();
    catalog["profiles"][COLOR_BARS[2].0]["bin_sha256"] = json!(hash(b"wrong image"));
    write(&path, &catalog).unwrap();
    rejected(dir, &digest(&path).unwrap(), &filter, "out");
}
