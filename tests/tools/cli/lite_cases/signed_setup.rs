//! End-to-end signed setup, using a synthetic test key solely in memory.
use super::*;
use ed25519_dalek::{Signer, SigningKey};

fn index(dir: &Path, delta: bool) -> Value {
    let pin = archive(dir, delta);
    let manifest = dir.join("package/manifest.json");
    json!({
        "schema_version": 1, "generation": 5, "channel": "preview",
        "platform": "esp-idf", "host": read(&manifest).unwrap()["host"],
        "profile": EXAMPLE, "sha256": pin, "manifest_sha256": digest(&manifest).unwrap()
    })
}

fn sign(dir: &Path, index: &Value) -> String {
    let key = SigningKey::from_bytes(&[b'Q'; 32]);
    let bytes = serde_json::to_vec(index).unwrap();
    let message = [b"codecraft-lite-index-v1\0".as_slice(), &bytes].concat();
    fs::write(dir.join("index.json"), bytes).unwrap();
    fs::write(dir.join("index.sig"), key.sign(&message).to_bytes()).unwrap();
    key.verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn signed_args(public: &str) -> Vec<&str> {
    vec![
        "setup",
        "app",
        "--backend",
        "lite",
        "--plan",
        "--archive",
        "profile.bundle",
        "--index",
        "index.json",
        "--signature",
        "index.sig",
        "--public-key",
        public,
        "--channel",
        "preview",
        "--min-generation",
        "5",
    ]
}

#[test]
fn signed_setup_requires_explicit_binding_and_rejects_downgrade() {
    let tmp = export();
    let dir = tmp.path();
    let mut release = index(dir, false);
    let public = sign(dir, &release);
    let args = signed_args(&public);
    let lock = dir.join("app/codecraft.lock");
    let original = digest(&lock).unwrap();
    let plan = invoke(dir, &args, true);
    let review = &plan["data"];
    assert_eq!(review["signed_index"], release);
    assert_eq!(
        review["auth"],
        json!({
            "index": dir.join("index.json").canonicalize().unwrap(),
            "signature": dir.join("index.sig").canonicalize().unwrap(),
            "public_key": public, "channel": "preview", "min_generation": 5
        })
    );
    assert_eq!(digest(&lock).unwrap(), original);
    let apply = apply_args(review["plan_sha256"].as_str().unwrap());
    let applied = invoke(dir, &apply, true);
    assert_eq!(applied["data"]["signed_index"], release);
    assert_eq!(applied["data"]["auth"], review["auth"]);
    assert_eq!(digest(&lock).unwrap(), original);
    invoke(
        dir,
        &["lock-project", "app", "--toolchain", "--backend", "lite"],
        true,
    );
    let selected = &read(&lock).unwrap()["resolved_toolchain"];
    assert_eq!(selected["backend"], "lite");
    assert_eq!(selected["archive_sha256"], release["sha256"]);
    assert_eq!(selected["manifest_sha256"], release["manifest_sha256"]);

    // The caller supplies the floor on each plan. Even a valid older signature
    // cannot replace the installed selection or the explicitly bound lock.
    let receipt = dir.join("app/.codecraft/lite-install.json");
    let previous = digest(&receipt).unwrap();
    release["generation"] = json!(4);
    sign(dir, &release);
    reject(dir, &args, "generation");
    assert_eq!(digest(&receipt).unwrap(), previous);
    assert!(!dir.join("app/.codecraft/lite-plan.json").exists());
}

#[test]
fn signed_setup_checks_each_release_claim_even_with_a_valid_signature() {
    let tmp = export();
    let dir = tmp.path();
    let release = index(dir, false);
    for (field, value) in [
        ("channel", json!("stable")),
        ("platform", json!("arduino")),
        ("host", json!("other-host")),
        ("profile", json!("display_color_bars")),
        ("sha256", json!(hash(b"other archive"))),
        ("manifest_sha256", json!(hash(b"other manifest"))),
        ("base_sha256", json!(hash(b"unexpected base"))),
    ] {
        let mut altered = release.clone();
        altered[field] = value;
        let public = sign(dir, &altered);
        let diagnostic = if field == "sha256" { "archive" } else { field };
        reject(dir, &signed_args(&public), diagnostic);
    }
    let mut incomplete = release;
    incomplete
        .as_object_mut()
        .unwrap()
        .remove("manifest_sha256");
    let public = sign(dir, &incomplete);
    reject(dir, &signed_args(&public), "manifest_sha256");
    assert!(!dir.join("app/.codecraft/lite-plan.json").exists());
    assert!(!dir.join("app/.codecraft/lite-install.json").exists());
}

#[test]
fn signed_delta_requires_the_exact_base_tree() {
    let tmp = export();
    let dir = tmp.path();
    let mut release = index(dir, true);
    let public = sign(dir, &release);
    let mut args = signed_args(&public);
    args.extend(["--base", "base"]);
    reject(dir, &args, "base_sha256");
    release["base_sha256"] = json!(hash(b"wrong tree"));
    sign(dir, &release);
    reject(dir, &args, "base_sha256");
    let base =
        codecraft::lite_bundle::pack(&dir.join("base"), &dir.join("base.bundle"), None).unwrap();
    release["base_sha256"] = base["tree_sha256"].clone();
    sign(dir, &release);
    let plan = invoke(dir, &args, true);
    let applied = invoke(
        dir,
        &apply_args(plan["data"]["plan_sha256"].as_str().unwrap()),
        true,
    );
    assert_eq!(applied["data"]["base_sha256"], release["base_sha256"]);
}

#[test]
fn apply_reauthenticates_and_rejects_even_a_valid_replacement_index() {
    let tmp = export();
    let dir = tmp.path();
    let mut release = index(dir, false);
    let public = sign(dir, &release);
    let plan = invoke(dir, &signed_args(&public), true);
    let apply = apply_args(plan["data"]["plan_sha256"].as_str().unwrap());
    fs::write(dir.join("index.sig"), [0u8; 64]).unwrap();
    reject(dir, &apply, "signature");
    release["generation"] = json!(6);
    sign(dir, &release);
    reject(dir, &apply, "changed");
    assert!(!Path::new(plan["data"]["package"].as_str().unwrap()).exists());
    assert!(!dir.join("app/.codecraft/lite-install.json").exists());
}
