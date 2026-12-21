//! Local fixtures only. Signing on the CLI never needs a network or hardware.
use codecraft::util::digest;
use codecraft::{lite_bundle, lite_index};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

const SYNTHETIC: [u8; 32] = [b'Q'; 32];

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let seed = temp.path().join("seed");
    fs::write(&seed, SYNTHETIC).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(seed, fs::Permissions::from_mode(0o600)).unwrap();
    }
    temp
}

fn document() -> Value {
    json!({
        "schema_version": 1, "generation": 5, "channel": "preview",
        "platform": "esp-idf", "host": "aarch64-macos",
        "profile": "touch_read", "sha256": "a5".repeat(32)
    })
}

fn public_key(seed: [u8; 32]) -> String {
    SigningKey::from_bytes(&seed)
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn run(dir: &Path, args: &[&str], success: bool) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_codecraft"))
        .current_dir(dir)
        .env("PATH", "")
        .arg("lite")
        .args(args)
        .output()
        .unwrap();
    for stream in [&out.stdout, &out.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains(&"Q".repeat(32)) && !text.contains(&"51".repeat(32)));
    }
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(out.status.code(), Some(i32::from(!success)), "{v}");
    assert_eq!(v["ok"], success);
    if !success {
        assert_eq!(v["error"]["type"], "contract");
    }
    v["data"].clone()
}

fn sign(dir: &Path, success: bool) {
    run(
        dir,
        &[
            "sign", "--index", "index", "--key", "seed", "--output", "sig",
        ],
        success,
    );
}

fn verify(dir: &Path, public: &str, floor: &str, success: bool) -> Value {
    run(
        dir,
        &[
            "verify-index",
            "--index",
            "index",
            "--signature",
            "sig",
            "--public-key",
            public,
            "--min-generation",
            floor,
        ],
        success,
    )
}

#[test]
fn installer_uses_the_verified_archive_digest() {
    let tmp = fixture();
    let dir = tmp.path();
    let tree = dir.join("profile");
    fs::create_dir(&tree).unwrap();
    let manifest = tree.join("manifest.json");
    fs::write(&manifest, r#"{"schema_version":1}"#).unwrap();
    let archive = dir.join("archive");
    let packed = lite_bundle::pack(&tree, &archive, None).unwrap();
    let mut value = document();
    value["sha256"] = packed["sha256"].clone();
    value["manifest_sha256"] = json!(digest(&manifest).unwrap());
    let index = dir.join("index");
    let sig = dir.join("sig");
    fs::write(&index, value.to_string()).unwrap();
    lite_index::sign(&index, &dir.join("seed"), &sig).unwrap();
    let verified = lite_index::verify(&index, &sig, &public_key(SYNTHETIC), 5).unwrap();
    let pinned = verified["sha256"].as_str().unwrap();
    let installed = lite_bundle::install(&archive, &dir.join("installed"), None, pinned).unwrap();
    assert_eq!(installed["tree_sha256"], packed["tree_sha256"]);
    assert_eq!(
        digest(&dir.join("installed/manifest.json")).unwrap(),
        verified["manifest_sha256"]
    );
    fs::write(tree.join("sample"), "second").unwrap();
    let other = dir.join("other");
    lite_bundle::pack(&tree, &other, None).unwrap();
    let rejected = dir.join("rejected");
    assert!(lite_bundle::install(&other, &rejected, None, pinned).is_err());
    assert!(!rejected.exists());
}

#[test]
fn full_and_delta_signatures_cover_exact_index_bytes_and_inclusive_floor() {
    let public = public_key(SYNTHETIC);
    for delta in [false, true] {
        let tmp = fixture();
        let dir = tmp.path();
        let mut value = document();
        if delta {
            value["base_sha256"] = json!("cd".repeat(32));
        }
        let raw = serde_json::to_vec_pretty(&value).unwrap();
        fs::write(dir.join("index"), &raw).unwrap();
        sign(dir, true);
        let message = [b"codecraft-lite-index-v1\0".as_slice(), &raw].concat();
        let expected = SigningKey::from_bytes(&SYNTHETIC).sign(&message);
        assert_eq!(fs::read(dir.join("sig")).unwrap(), expected.to_bytes());
        assert_eq!(verify(dir, &public, "5", true), value);
        verify(dir, &public, "6", false);
        verify(dir, &public, "0", false);
        verify(dir, &public_key([3; 32]), "1", false);
        verify(dir, "not-a-public-key", "1", false);
        fs::write(dir.join("index"), value.to_string()).unwrap();
        verify(dir, &public, "1", false);
        value["sha256"] = json!("ab".repeat(32));
        fs::write(
            dir.join("index"),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
        verify(dir, &public, "1", false);
        sign(dir, false);
        assert_eq!(fs::read(dir.join("sig")).unwrap(), expected.to_bytes());
    }
}

#[test]
fn signer_and_verifier_reject_ambiguous_or_invalid_documents() {
    let tmp = fixture();
    let dir = tmp.path();
    let public = public_key(SYNTHETIC);
    let mut invalid = vec![
        document()
            .to_string()
            .replacen('{', "{\"channel\":\"other\",", 1),
        format!("{}{}", document(), " ".repeat(16 * 1024)),
    ];
    for (field, bad) in [
        ("schema_version", json!(2)),
        ("generation", json!(0)),
        ("generation", json!(1.5)),
        ("platform", json!("")),
        ("profile", json!("../wrong")),
        ("host", json!(null)),
        ("sha256", json!("ab")),
        ("base_sha256", json!(null)),
        ("base_sha256", json!("X".repeat(64))),
        ("manifest_sha256", json!("short")),
        ("public_key", json!(public)),
    ] {
        let mut v = document();
        v[field] = bad;
        invalid.push(v.to_string());
    }
    for raw in invalid {
        let index = dir.join("index");
        let path = dir.join("sig");
        fs::write(&index, &raw).unwrap();
        assert!(lite_index::sign(&index, &dir.join("seed"), &path).is_err());
        assert!(!path.exists());
        // Even correctly signed documents must pass schema validation.
        let message = [b"codecraft-lite-index-v1\0".as_slice(), raw.as_bytes()].concat();
        let sig = SigningKey::from_bytes(&SYNTHETIC).sign(&message);
        fs::write(&path, sig.to_bytes()).unwrap();
        assert!(lite_index::verify(&index, &path, &public, 1).is_err());
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn reject_truncated_or_extended_signatures_and_malformed_or_in_tree_seeds() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(dir.join("index"), document().to_string()).unwrap();
    sign(dir, true);
    let sig = fs::read(dir.join("sig")).unwrap();
    for len in [63, 65] {
        let mut changed = sig.clone();
        changed.resize(len, 0);
        fs::write(dir.join("sig"), changed).unwrap();
        verify(dir, &public_key(SYNTHETIC), "1", false);
    }
    fs::remove_file(dir.join("sig")).unwrap();
    for len in [31, 33] {
        fs::write(dir.join("seed"), vec![b'Q'; len]).unwrap();
        sign(dir, false);
    }
    fs::write(dir.join("seed"), SYNTHETIC).unwrap();
    fs::create_dir(dir.join(".git")).unwrap();
    sign(dir, false);
    assert!(!dir.join("sig").exists());
}

#[cfg(unix)]
#[test]
fn refuse_world_readable_hard_linked_and_symlinked_seeds() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(dir.join("index"), document().to_string()).unwrap();
    let seed = dir.join("seed");
    fs::set_permissions(&seed, fs::Permissions::from_mode(0o644)).unwrap();
    sign(dir, false);
    fs::set_permissions(&seed, fs::Permissions::from_mode(0o400)).unwrap();
    fs::hard_link(&seed, dir.join("second")).unwrap();
    sign(dir, false);
    fs::remove_file(&seed).unwrap();
    symlink(dir.join("second"), &seed).unwrap();
    sign(dir, false);
    assert!(!dir.join("sig").exists());
}
