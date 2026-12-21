//! Synthetic native declarations and signed solution records, without an SDK or registry.
use super::solver;
use anyhow::Result;
use serde_json::{json, Value};
use std::fs;

const CONFIG: &str = "CONFIG_IDF_TARGET=\"esp32s3\"\nCONFIG_FREERTOS_HZ=100\n";
const MANIFEST: &str = "dependencies:\n  demo/widget: \"^1.7.19\"\n";
const LOCK: &str = r#"dependencies:
  demo/base:
    component_hash: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
    dependencies:
    - name: idf
      require: private
      version: '>=5.0'
    source:
      registry_url: https://components.espressif.com/
      type: service
    version: 1.2.1
  demo/widget:
    component_hash: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
    dependencies:
    - name: demo/base
      registry_url: https://components.espressif.com
      require: public
      version: ^1.2.0
    - name: idf
      require: private
      version: '>=5.0'
    source:
      registry_url: https://components.espressif.com/
      type: service
    version: 1.7.19~2
  idf:
    source:
      type: idf
    version: 6.0.2
direct_dependencies:
- demo/widget
manifest_hash: cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
target: esp32s3
version: 3.0.0
"#;

fn read(config: &str, manifest: &str, lock: Option<&str>) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().canonicalize()?;
    let bsp = project.join("bsp");
    fs::create_dir(project.join("main"))?;
    fs::create_dir(&bsp)?;
    fs::write(project.join("sdkconfig.defaults"), config)?;
    fs::write(project.join("main/idf_component.yml"), manifest)?;
    fs::write(bsp.join("idf_component.yml"), "dependencies: {}\n")?;
    let path = project.join("dependencies.lock");
    if let Some(lock) = lock {
        fs::write(&path, lock)?;
    }
    let result = solver::requirements(&json!({
        "project": project, "bsp": bsp, "name": "sample",
        "target": "esp-idf/reterminal-sticky", "requires": ["bsp", "widget"],
        "bsp_requires": ["log"], "priv_requires": ["esp_timer"]
    }));
    match lock {
        Some(expected) => assert_eq!(fs::read_to_string(path)?, expected),
        None => assert!(!path.try_exists()?),
    }
    result
}

fn solution(lock: &str) -> Value {
    let req = read(CONFIG, MANIFEST, Some(lock)).unwrap();
    json!({"requirements": req, "id": "fixture"})
}

#[test]
fn native_and_unlocked_projects_reuse_the_same_qualified_solution() {
    let qualified = solution(LOCK);
    let candidates = json!([qualified]);
    for lock in [Some(LOCK), None] {
        let req = read(
            "# local settings\nCONFIG_FREERTOS_HZ=100\nCONFIG_IDF_TARGET=\"esp32s3\"\n",
            MANIFEST,
            lock,
        )
        .unwrap();
        assert_eq!(req["lock"].is_null(), lock.is_none());
        assert_eq!(req["config"]["CONFIG_FREERTOS_HZ"], "100");
        assert_eq!(req["managed"]["demo/widget"], "^1.7.19");
        let selected = solver::resolve(&req, &candidates).unwrap();
        assert_eq!(selected, qualified);
        assert_eq!(
            selected["requirements"]["lock"]["dependencies"]["demo/widget"]["version"],
            "1.7.19~2"
        );
    }
}

#[test]
fn unlocked_version_order_is_numeric_and_native_lock_wins_over_newer_revisions() {
    let old = solution(LOCK);
    let new = solution(
        &LOCK
            .replace("1.7.19~2", "1.7.19~10")
            .replace("bbbbbbbb", "dddddddd"),
    );
    let unlocked = read(CONFIG, MANIFEST, None).unwrap();
    for choices in [json!([old, new]), json!([new, old])] {
        assert_eq!(solver::resolve(&unlocked, &choices).unwrap(), new);
        assert_eq!(
            solver::resolve(&old["requirements"], &choices).unwrap(),
            old
        );
    }
}

#[test]
fn consumer_lock_mutations_cannot_trigger_an_unlocked_fallback() {
    let candidates = json!([solution(LOCK)]);
    for (from, to) in [
        ("aaaaaaaa", "ffffffff"),
        ("bbbbbbbb", "ffffffff"),
        ("cccccccc", "ffffffff"),
        ("1.7.19~2", "1.7.19~3"),
        ("1.2.1", "1.3.1"),
        ("name: demo/base", "name: demo/absent"),
        ("require: public", "require: private"),
        ("- demo/widget", "- demo/base"),
        ("6.0.2", "6.0.1"),
        ("target: esp32s3", "target: esp32"),
    ] {
        let mutated = LOCK.replace(from, to);
        assert_ne!(mutated, LOCK);
        let result = read(CONFIG, MANIFEST, Some(&mutated))
            .and_then(|req| solver::resolve(&req, &candidates));
        assert!(result.is_err(), "accepted {from} -> {to}");
    }
}

#[test]
fn unlocked_resolution_requires_matching_interfaces_config_and_version_range() {
    let candidates = json!([solution(LOCK)]);
    let req = read(CONFIG, MANIFEST, None).unwrap();
    for (field, replacement) in [
        ("target", json!("esp-idf/other")),
        ("requires", json!(["bsp", "widget", "esp_wifi"])),
        ("priv_requires", json!([])),
        ("bsp_requires", json!(["log", "esp_timer"])),
    ] {
        let mut changed = req.clone();
        changed[field] = replacement;
        assert!(solver::resolve(&changed, &candidates).is_err(), "{field}");
    }
    let config = read(&CONFIG.replace("100", "200"), MANIFEST, None).unwrap();
    assert!(solver::resolve(&config, &candidates).is_err());
    for version in ["^2.0.0", "1.7.19~3", "^1.8.0"] {
        let req = read(CONFIG, &MANIFEST.replace("^1.7.19", version), None).unwrap();
        assert!(solver::resolve(&req, &candidates).is_err(), "{version}");
    }
    assert!(solver::resolve(&req, &json!([])).is_err());
    assert!(solver::resolve(&req, &json!([{"requirements": req}])).is_err());
}

#[test]
fn unlocked_project_rejects_a_candidate_with_an_incoherent_dependency_graph() {
    let unlocked = read(CONFIG, MANIFEST, None).unwrap();
    for (field, replacement) in [
        ("/dependencies/demo~1base/version", "2.0.0"),
        ("/dependencies/demo~1base/component_hash", "truncated"),
        (
            "/dependencies/demo~1widget/dependencies/0/name",
            "demo/missing",
        ),
        ("/dependencies/idf/version", "6.0.3"),
        ("/direct_dependencies/0", "demo/base"),
        ("/target", "esp32"),
    ] {
        let mut candidate = solution(LOCK);
        let actual = candidate["requirements"]["lock"]
            .pointer_mut(field)
            .unwrap();
        assert_ne!(actual.as_str(), Some(replacement));
        *actual = json!(replacement);
        assert!(
            solver::resolve(&unlocked, &json!([candidate])).is_err(),
            "accepted inconsistent {field}"
        );
    }
}

#[test]
fn ambiguous_or_unsupported_native_declarations_fail_before_resolution() {
    for manifest in [
        "dependencies:\n  demo/widget:\n    path: ../outside\n",
        "dependencies:\n  demo/widget: \"1.2.3\"\n  demo/widget: \"1.2.4\"\n",
        "dependencies:\n  demo/widget:\n",
    ] {
        assert!(read(CONFIG, manifest, None).is_err(), "{manifest}");
    }
    assert!(read(&format!("{CONFIG}CONFIG_FREERTOS_HZ=200\n"), MANIFEST, None).is_err());
    for bad in [
        LOCK.replace("components.espressif.com", "mirror.invalid"),
        LOCK.replace("bbbbbbbb", "zzzzzzzz"),
        LOCK.replace("    version: 1.7.19~2\n", ""),
    ] {
        assert!(read(CONFIG, MANIFEST, Some(&bad)).is_err());
    }
}

#[test]
fn idf_only_lock_without_direct_list_can_qualify_a_bare_manifest() {
    let lock = format!(
        "dependencies:\n  idf:{}",
        LOCK.split_once("\n  idf:").unwrap().1
    )
    .replace("direct_dependencies:\n- demo/widget\n", "");
    let empty = "dependencies: {}\n";
    let witness = read(CONFIG, empty, Some(&lock)).unwrap();
    assert_eq!(witness["lock"]["direct_dependencies"], json!([]));
    let req = read(CONFIG, empty, None).unwrap();
    let expected = json!({"requirements":witness});
    let selected = solver::resolve(&req, &json!([solution(LOCK), expected])).unwrap();
    assert_eq!(selected, expected);
    assert!(read(CONFIG, MANIFEST, Some(&lock)).is_err());
}

#[test]
fn producer_checks_effective_typed_settings_and_reproducible_mode() {
    let config = format!("{CONFIG}CONFIG_SAMPLE=y\n# CONFIG_TRACE is not set\nCONFIG_LIMIT=0x40\n");
    let req = read(&config, MANIFEST, Some(LOCK)).unwrap();
    let actual = json!({
        "APP_REPRODUCIBLE_BUILD":true, "IDF_TARGET":"esp32s3", "FREERTOS_HZ":100,
        "SAMPLE":true, "TRACE":false, "LIMIT":64, "UNRELATED":true
    });
    solver::verify_config(&req, &actual).unwrap();
    for (name, value) in [
        ("APP_REPRODUCIBLE_BUILD", json!(false)),
        ("IDF_TARGET", json!("esp32")),
        ("SAMPLE", json!(null)),
        ("TRACE", json!(true)),
        ("LIMIT", json!("64")),
        ("FREERTOS_HZ", json!(1000)),
    ] {
        let mut stale = actual.clone();
        stale[name] = value;
        assert!(solver::verify_config(&req, &stale).is_err(), "{name}");
    }
}

#[test]
fn producer_requires_current_native_edges_aliases_order_and_visibility() {
    let req = read(CONFIG, MANIFEST, Some(LOCK)).unwrap();
    let leaf = json!({"reqs":[],"priv_reqs":[],"managed_reqs":[],"managed_priv_reqs":[]});
    let mut graph = json!({
        "bsp":leaf, "main":leaf, "log":leaf, "esp_timer":leaf,
        "demo__base":leaf, "demo__widget":leaf
    });
    graph["bsp"]["reqs"] = json!(["log"]);
    graph["main"]["reqs"] = json!(["bsp", "demo__widget"]);
    graph["main"]["priv_reqs"] = json!(["esp_timer", "demo__widget"]);
    graph["main"]["managed_priv_reqs"] = json!(["demo__widget"]);
    graph["demo__widget"]["reqs"] = json!(["demo__base"]);
    graph["demo__widget"]["managed_reqs"] = json!(["demo__base"]);
    solver::verify_graph(&req, &graph).unwrap();
    for (path, value) in [
        ("/main/reqs", json!(["demo__widget", "bsp"])),
        ("/main/priv_reqs", json!(["demo__widget"])),
        ("/main/managed_priv_reqs", json!([])),
        ("/demo__widget/managed_reqs", json!([])),
        ("/demo__widget/reqs", json!(["absent"])),
        ("/bsp/reqs", json!([])),
        ("/bsp/priv_reqs", json!(["log"])),
    ] {
        let mut stale = graph.clone();
        *stale.pointer_mut(path).unwrap() = value;
        assert!(solver::verify_graph(&req, &stale).is_err(), "{path}");
    }
    for name in ["widget", "other__widget", "extra__pkg"] {
        let mut stale = graph.clone();
        stale[name] = leaf.clone();
        assert!(solver::verify_graph(&req, &stale).is_err(), "{name}");
    }
}
