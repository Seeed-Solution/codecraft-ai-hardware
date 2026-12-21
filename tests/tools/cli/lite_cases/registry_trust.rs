//! Public CLI trust checks use only a temporary local release and synthetic keys.
use super::{
    kit_fixture::COLOR_BARS,
    registry_fixture::{Registry, SEED},
    *,
};
use ed25519_dalek::{Signer, SigningKey};

const INDEX: &str = "release/index.json";
const SIGNATURE: &str = "release/index.sig";
// A different valid Ed25519 point.
const OTHER_KEY: &str = "5866666666666666666666666666666666666666666666666666666666666666";
const LIST: &[&str] = &["lite", "registry", "list", "--config", "trust.json"];
const OFFLINE: &[&str] = &[
    "lite",
    "registry",
    "list",
    "--config",
    "trust.json",
    "--offline",
];

fn verify(reg: &Registry, key: &str, channel: &str, floor: &str, success: bool) {
    let result = invoke(
        reg.dir(),
        &[
            "lite",
            "registry",
            "verify",
            "--index",
            INDEX,
            "--signature",
            SIGNATURE,
            "--public-key",
            key,
            "--channel",
            channel,
            "--min-generation",
            floor,
        ],
        success,
    );
    if !success {
        assert_eq!(result["error"]["type"], "contract", "{result}");
    }
}

fn sign(dir: &Path, output: &str, pin: Option<&str>, success: bool) {
    let mut args = vec![
        "lite",
        "registry",
        "sign",
        "--index",
        INDEX,
        "--key",
        "signing.key",
        "--output",
        output,
    ];
    if let Some(pin) = pin {
        args.extend(["--index-sha256", pin]);
    }
    let path = dir.join(output);
    let before = fs::read(&path).ok();
    let result = invoke(dir, &args, success);
    if success {
        assert_eq!(
            result["data"]["index_sha256"],
            digest(&dir.join(INDEX)).unwrap()
        );
    } else {
        assert_eq!(result["error"]["type"], "contract", "{result}");
        assert_eq!(fs::read(path).ok(), before);
    }
}

#[test]
fn detached_signature_binds_raw_bytes_domain_key_channel_and_floor() {
    let reg = Registry::new();
    let dir = reg.dir();
    let index = dir.join(INDEX);
    let sig = dir.join(SIGNATURE);
    let raw = fs::read(&index).unwrap();
    let signed = fs::read(&sig).unwrap();
    let key = &reg.public_key;
    verify(&reg, key, "preview", "1", true);
    reg.sign_unchecked();
    assert_eq!(fs::read(&sig).unwrap(), signed);

    for other in [OTHER_KEY, &key.to_uppercase(), "ff"] {
        verify(&reg, other, "preview", "1", false);
    }
    verify(&reg, key, "stable", "1", false);
    verify(&reg, key, "preview", "2", false);
    verify(&reg, key, "preview", "0", false);

    let pin = hash(&raw);
    fs::write(&index, [raw.as_slice(), b" "].concat()).unwrap();
    verify(&reg, key, "preview", "1", false);
    sign(dir, "pinned.sig", Some(&pin), false);
    fs::write(&index, &raw).unwrap();
    sign(dir, "pinned.sig", Some(&pin), true);
    assert_eq!(fs::read(dir.join("pinned.sig")).unwrap(), signed);
    let legacy = [b"codecraft-lite-index-v1\0".as_slice(), &raw].concat();
    let wrong_domain = SigningKey::from_bytes(&SEED).sign(&legacy);
    fs::write(&sig, wrong_domain.to_bytes()).unwrap();
    verify(&reg, key, "preview", "1", false);
    sign(dir, SIGNATURE, None, false);
    for len in [63, 65] {
        let mut truncated_or_extended = signed.clone();
        truncated_or_extended.resize(len, 0);
        fs::write(&sig, truncated_or_extended).unwrap();
        verify(&reg, key, "preview", "1", false);
    }

    let seed = dir.join("signing.key");
    for len in [31, 33] {
        fs::write(&seed, vec![42; len]).unwrap();
        sign(dir, "unexpected.sig", None, false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&seed, SEED).unwrap();
        fs::set_permissions(seed, fs::Permissions::from_mode(0o644)).unwrap();
        sign(dir, "unexpected.sig", None, false);
    }
}

#[test]
fn even_a_valid_signature_cannot_authorize_an_invalid_registry_document() {
    let reg = Registry::new();
    let dir = reg.dir();
    let original = reg.index();
    let base = COLOR_BARS[0].0;
    let check = |bytes: &[u8], channel: &str| {
        fs::write(dir.join(INDEX), bytes).unwrap();
        sign(dir, "unexpected.sig", None, false);
        // Bypass the signer's schema checks to exercise the consumer independently.
        reg.sign_unchecked();
        verify(&reg, &reg.public_key, channel, "1", false);
    };
    for channel in [".preview", "a/b", "a b", "aé", &"a".repeat(65)] {
        let mut doc = original.clone();
        doc["channel"] = json!(channel);
        check(doc.to_string().as_bytes(), channel);
    }
    let project = &original["projects"][base];
    for (path, invalid) in [
        ("/schema_version", json!(2)),
        ("/generation", json!(0)),
        ("/kit/cli_sha256", json!(hash(b"another CLI"))),
        ("/kit/schema_version", json!(1)),
        (&format!("/projects/{base}/bytes"), json!(0)),
        (&format!("/projects/{base}/bytes"), json!(u64::MAX)),
        (&format!("/projects/{base}/sha256"), json!("AB".repeat(32))),
        (
            &format!("/projects/{base}/sha256"),
            original["kit"]["profiles"][base]["archive_sha256"].clone(),
        ),
        (
            &format!("/projects/{base}"),
            json!([project["sha256"], project["bytes"]]),
        ),
    ] {
        let mut doc = original.clone();
        *doc.pointer_mut(path).unwrap() = invalid;
        check(doc.to_string().as_bytes(), "preview");
    }
    let mut doc = original.clone();
    doc["public_key"] = json!(reg.public_key);
    check(doc.to_string().as_bytes(), "preview");
    let mut doc = original.clone();
    doc["projects"][base]["path"] = json!("../file.ccl");
    check(doc.to_string().as_bytes(), "preview");
    let mut doc = original.clone();
    let projects = doc["projects"].as_object_mut().unwrap();
    let blob = projects.remove(base).unwrap();
    projects.insert("unrelated".into(), blob);
    check(doc.to_string().as_bytes(), "preview");
    // Serde's Option fields must be explicitly null in a kit v2 document.
    for field in ["base_sha256", "variant"] {
        let mut doc = original.clone();
        let profile = doc["kit"]["profiles"][base].as_object_mut().unwrap();
        assert_eq!(profile.remove(field), Some(Value::Null));
        check(doc.to_string().as_bytes(), "preview");
    }
    let nested_duplicate = original
        .to_string()
        .replacen("\"bytes\":", "\"bytes\":1,\"bytes\":", 1);
    check(nested_duplicate.as_bytes(), "preview");
    let channel = format!("A.B_C-0{}", "x".repeat(57));
    let mut boundary = original;
    boundary["channel"] = json!(channel);
    let mut padded = boundary.to_string().into_bytes();
    padded.resize(256 * 1024, b' ');
    fs::write(dir.join(INDEX), &padded).unwrap();
    reg.sign_unchecked();
    verify(&reg, &reg.public_key, &channel, "1", true);
    padded.push(b' ');
    check(&padded, &channel);
}

#[test]
fn list_rejects_signed_rollback_and_equivocation_without_replacing_the_cached_index() {
    let reg = Registry::new();
    let dir = reg.dir();
    let path = dir.join(INDEX);
    let first = reg.index();
    invoke(dir, OFFLINE, false);
    invoke(dir, LIST, true);
    let mut current = first.clone();
    current["generation"] = json!(2);
    write(&path, &current).unwrap();
    // Failure to authenticate new bytes must not silently serve a stale index.
    invoke(dir, LIST, false);
    assert_eq!(invoke(dir, OFFLINE, true)["data"]["generation"], 1);
    reg.sign();
    let pin = digest(&path).unwrap();
    for args in [LIST, LIST, OFFLINE] {
        let listing = invoke(dir, args, true);
        assert_eq!(listing["data"]["generation"], 2);
        assert_eq!(listing["data"]["index_sha256"], pin);
    }

    let mut conflict = current.clone();
    conflict["projects"][COLOR_BARS[0].0]["sha256"] = json!(hash(b"other template"));
    for other in [first, conflict] {
        write(&path, &other).unwrap();
        reg.sign();
        verify(&reg, &reg.public_key, "preview", "1", true);
        invoke(dir, LIST, false);
        let cached = invoke(dir, OFFLINE, true);
        assert_eq!(cached["data"]["index_sha256"], pin);
        assert_eq!(cached["data"]["generation"], 2);
    }

    current["generation"] = json!(3);
    write(&path, &current).unwrap();
    reg.sign();
    assert_eq!(invoke(dir, LIST, true)["data"]["generation"], 3);

    // The cached document remains untrusted. Even when the source is present,
    // silently overwriting a broken state could reset the anti-rollback floor.
    let states: Vec<_> = fs::read_dir(dir.join("cache/registries"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("state.json"))
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(states.len(), 1);
    let state = &states[0];
    let good = read(state).unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert_eq!(good["index"], text);
    for (field, invalid) in [
        ("index", format!("{text} ")),
        ("signature", "00".repeat(64)),
    ] {
        let mut changed = good.clone();
        changed[field] = json!(invalid);
        write(state, &changed).unwrap();
        invoke(dir, OFFLINE, false);
        invoke(dir, LIST, false);
        assert_eq!(read(state).unwrap(), changed);
    }
    write(state, &good).unwrap();
    fs::rename(dir.join("release"), dir.join("removed")).unwrap();
    assert_eq!(invoke(dir, OFFLINE, true)["data"]["generation"], 3);
}

#[test]
fn strict_trust_config_and_exact_selection_precede_archive_fetches() {
    let reg = Registry::new();
    let dir = reg.dir();
    let path = dir.join("trust.json");
    let trust = read(&path).unwrap();
    invoke(dir, LIST, true);
    let ambiguous = trust
        .to_string()
        .replacen('{', "{\"channel\":\"preview\",", 1);
    fs::write(&path, ambiguous).unwrap();
    invoke(dir, LIST, false);
    write(
        &path,
        &json!([
            1,
            trust["source"],
            trust["cache"],
            trust["public_key"],
            trust["channel"],
            1
        ]),
    )
    .unwrap();
    invoke(dir, LIST, false);
    invoke(dir, OFFLINE, false);
    for (field, value) in [
        ("schema_version", json!(2)),
        ("extra", json!(true)),
        ("cache", json!("cache")),
        ("source", json!("release")),
        ("channel", json!("../preview")),
        ("channel", json!("stable")),
        ("min_generation", json!(0)),
        ("min_generation", json!(2)),
        ("public_key", json!(reg.public_key.to_uppercase())),
        ("public_key", json!(OTHER_KEY)),
    ] {
        let mut invalid = trust.clone();
        invalid[field] = value;
        write(&path, &invalid).unwrap();
        invoke(dir, LIST, false);
        invoke(dir, OFFLINE, false);
    }
    write(&path, &trust).unwrap();
    invoke(dir, OFFLINE, true);

    let (_, watcher, bars, _) = COLOR_BARS[0];
    let indicator = COLOR_BARS[1].1;
    let filtered = invoke(dir, &[OFFLINE, &["--target", indicator]].concat(), true);
    let profiles = filtered["data"]["profiles"].as_object().unwrap();
    assert_eq!(profiles.len(), 2);
    for &(name, target, example, variant) in &COLOR_BARS[1..] {
        assert_eq!(profiles[name]["target"], target);
        assert_eq!(profiles[name]["example"], example);
        assert_eq!(profiles[name]["variant"], json!(variant));
    }
    for (target, example, variant) in [
        (watcher, bars, Some("dx")),
        (watcher, EXAMPLE, None),
        (indicator, bars, None),
        (indicator, bars, Some("unknown")),
        ("esp-idf/unknown", bars, None),
    ] {
        let mut args = vec![
            "lite",
            "registry",
            "fetch",
            "--config",
            "trust.json",
            "--target",
            target,
            "--example",
            example,
        ];
        if let Some(variant) = variant {
            args.extend(["--variant", variant]);
        }
        let result = invoke(dir, &args, false);
        let message = result["error"]["message"].as_str().unwrap();
        assert!(message.contains("profile"), "{result}");
    }
    let blobs = dir.join("cache/blobs");
    if blobs.exists() {
        assert!(fs::read_dir(blobs).unwrap().next().is_none());
    }
}
