//! Offline registry producer shared by the transport, trust and consumer tests.
use super::*;
use ed25519_dalek::{Signer, SigningKey};
use kit_fixture::COLOR_BARS;
use std::{collections::BTreeMap, io::Write, path::PathBuf};
use walkdir::WalkDir;

// Deliberately public synthetic bytes. Never resolve a real signing key.
pub(super) const SEED: [u8; 32] = [42; 32];

pub(super) struct Registry {
    tmp: tempfile::TempDir,
    pub(super) pin: String,
    pub(super) public_key: String,
}

fn stage(dir: &Path, pin: &str, output: &str, success: bool) {
    let result = invoke(
        dir,
        &[
            "lite",
            "registry",
            "stage",
            "--kit",
            "kit",
            "--kit-sha256",
            pin,
            "--channel",
            "preview",
            "--generation",
            "1",
            "--output",
            output,
        ],
        success,
    );
    if success {
        let release = dir.join(output);
        let data = &result["data"];
        assert_eq!(data["status"], "passed");
        assert_eq!(data["kit_sha256"], pin);
        assert_eq!(
            data["index_sha256"],
            digest(&release.join("index.json")).unwrap()
        );
        assert_eq!(data["profile_count"], COLOR_BARS.len());
        assert_eq!(data["channel"], "preview");
        assert_eq!(data["generation"], 1);
        assert_eq!(data["device_verification"], "not_run");
        assert!(!release.join("index.sig").exists());
    } else {
        assert_eq!(result["error"]["type"], "contract");
    }
}

impl Registry {
    pub(super) fn new() -> Self {
        let tmp = workspace();
        let dir = tmp.path();
        assert!(
            dir.canonicalize()
                .unwrap()
                .ancestors()
                .all(|p| !p.join(".git").try_exists().unwrap()),
            "Registry tests require a temporary directory outside Git checkouts"
        );
        let pin = kit_fixture::create_for(dir, COLOR_BARS[0].0, COLOR_BARS);
        stage(dir, &pin, "release", true);

        let mut key = fs::File::options();
        key.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            key.mode(0o600);
        }
        key.open(dir.join("signing.key"))
            .unwrap()
            .write_all(&SEED)
            .unwrap();
        let public_key: String = SigningKey::from_bytes(&SEED)
            .verifying_key()
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        write(
            &dir.join("trust.json"),
            &json!({
                "schema_version": 1, "source": dir.join("release"), "cache": dir.join("cache"),
                "public_key": public_key, "channel": "preview", "min_generation": 1
            }),
        )
        .unwrap();
        let registry = Self {
            tmp,
            pin,
            public_key,
        };
        registry.sign();
        registry
    }

    pub(super) fn dir(&self) -> &Path {
        self.tmp.path()
    }

    pub(super) fn index(&self) -> Value {
        read(&self.dir().join("release/index.json")).unwrap()
    }

    pub(super) fn source(&self, source: &str) {
        let path = self.dir().join("trust.json");
        let mut config = read(&path).unwrap();
        config["source"] = json!(source);
        write(&path, &config).unwrap();
    }

    pub(super) fn sign(&self) {
        let dir = self.dir();
        let signature = dir.join("release/index.sig");
        if signature.try_exists().unwrap() {
            fs::remove_file(signature).unwrap();
        }
        let result = invoke(
            dir,
            &[
                "lite",
                "registry",
                "sign",
                "--index",
                "release/index.json",
                "--key",
                "signing.key",
                "--output",
                "release/index.sig",
            ],
            true,
        );
        assert_eq!(result["data"]["public_key"], self.public_key);
        assert_eq!(
            result["data"]["index_sha256"],
            digest(&dir.join("release/index.json")).unwrap()
        );
    }

    // Intentionally bypass the producer's schema checks to exercise consumer
    // validation with cryptographically valid, malformed registry documents.
    pub(super) fn sign_unchecked(&self) {
        let release = self.dir().join("release");
        let bytes = fs::read(release.join("index.json")).unwrap();
        let message = [b"codecraft-lite-registry-v1\0".as_slice(), &bytes].concat();
        let signature = SigningKey::from_bytes(&SEED).sign(&message);
        fs::write(release.join("index.sig"), signature.to_bytes()).unwrap();
    }
}

// Include empty directories to catch leaked staging areas on rejection.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<String>> {
    WalkDir::new(dir)
        .min_depth(1)
        .into_iter()
        .map(|entry| {
            let entry = entry.unwrap();
            let kind = entry.file_type();
            assert!(kind.is_dir() || kind.is_file(), "{entry:?}");
            let path = entry.path().strip_prefix(dir).unwrap().to_owned();
            (path, kind.is_file().then(|| digest(entry.path()).unwrap()))
        })
        .collect()
}

#[test]
fn stage_is_reproducible_and_contains_only_the_index_and_pinned_archives() {
    let registry = Registry::new();
    let dir = registry.dir();
    let kit = dir.join("kit");
    let before = snapshot(&kit);
    stage(dir, &registry.pin, "repeat", true);
    assert_eq!(snapshot(&kit), before);

    let index = registry.index();
    assert_eq!(index["kit"], read(&kit.join("kit.json")).unwrap());
    let mut unsigned = snapshot(&dir.join("release"));
    assert!(unsigned.remove(Path::new("index.sig")).unwrap().is_some());
    assert_eq!(snapshot(&dir.join("repeat")), unsigned);
    assert!(unsigned.remove(Path::new("index.json")).unwrap().is_some());
    assert_eq!(unsigned.remove(Path::new("blobs")), Some(None));
    for &(name, ..) in COLOR_BARS {
        let sdk = &index["kit"]["profiles"][name];
        let project = &index["projects"][name];
        for (pin, bytes) in [
            (&sdk["archive_sha256"], &sdk["archive_bytes"]),
            (&project["sha256"], &project["bytes"]),
        ] {
            let hash = pin.as_str().unwrap();
            let path = PathBuf::from("blobs").join(format!("{hash}.ccl"));
            assert_eq!(unsigned.remove(&path).unwrap().as_deref(), Some(hash));
            assert_eq!(
                dir.join("repeat").join(path).metadata().unwrap().len(),
                bytes.as_u64().unwrap()
            );
        }
        let pin = project["sha256"].as_str().unwrap();
        let blob = format!("repeat/blobs/{pin}.ccl");
        invoke(
            dir,
            &[
                "lite", "install", "--input", &blob, "--output", name, "--sha256", pin,
            ],
            true,
        );
        assert_eq!(
            snapshot(&dir.join(name)),
            snapshot(&kit.join("examples").join(name))
        );
    }
    assert!(
        unsigned.is_empty(),
        "Unexpected release files: {unsigned:?}"
    );
}

#[test]
fn stage_rejects_unsafe_destinations_bad_pins_and_untracked_inputs_without_writes() {
    let registry = Registry::new();
    let dir = registry.dir();
    let mut before = snapshot(dir);
    stage(dir, &registry.pin, "release", false);
    stage(dir, &registry.pin, "kit/nested", false);
    stage(dir, &hash(b"wrong pin"), "untrusted", false);
    assert_eq!(snapshot(dir), before);

    let extra = dir.join("kit/examples").join(COLOR_BARS[2].0).join(".env");
    fs::write(&extra, b"not for distribution").unwrap();
    stage(dir, &registry.pin, "untracked", false);
    assert_eq!(fs::read(&extra).unwrap(), b"not for distribution");
    fs::remove_file(extra).unwrap();

    // A validly pinned final profile with a divergent reference must discard
    // all previously staged project and SDK blobs.
    let catalog = dir.join("kit/kit.json");
    assert_eq!(digest(&catalog).unwrap(), registry.pin);
    let mut changed = read(&catalog).unwrap();
    changed["profiles"][COLOR_BARS[2].0]["bin_sha256"] = json!(hash(b"other image"));
    write(&catalog, &changed).unwrap();
    let pin = digest(&catalog).unwrap();
    before.insert("kit/kit.json".into(), Some(pin.clone()));
    stage(dir, &pin, "mismatch", false);
    assert_eq!(snapshot(dir), before);
}

#[test]
fn signed_flat_assets_fetch_only_the_selected_project_and_its_sdk_chain() {
    let registry = Registry::new();
    let dir = registry.dir();
    let nested = registry.index();
    assert!(nested.get("flat").is_none());
    let release = dir.join("release");
    fs::rename(&release, dir.join("nested")).unwrap();
    let result = invoke(
        dir,
        &[
            "lite",
            "registry",
            "stage",
            "--kit",
            "kit",
            "--kit-sha256",
            &registry.pin,
            "--channel",
            "preview",
            "--generation",
            "2",
            "--flat",
            "--output",
            "release",
        ],
        true,
    );
    let data = &result["data"];
    assert_eq!(data["flat"], true);
    let index = registry.index();
    assert_eq!(index["flat"], true);
    assert_eq!(index["kit"], nested["kit"]);
    assert_eq!(index["projects"], nested["projects"]);
    assert!(!release.join("blobs").exists());
    registry.sign();

    let (name, target, example, variant) = COLOR_BARS[1];
    let base = COLOR_BARS[0].0;
    let plan = &data["downloads"][name];
    assert!(data["downloads"][base]["base"].is_null());
    assert_eq!(plan["base"], data["downloads"][base]["sdk"]);
    let list = [
        "lite",
        "registry",
        "list",
        "--config",
        "trust.json",
        "--target",
        target,
    ];
    // Changing the storage layout must invalidate the detached signature.
    let file = release.join("index.json");
    let original = fs::read(&file).unwrap();
    let mut changed = index.clone();
    changed["flat"] = json!(false);
    write(&file, &changed).unwrap();
    let rejected = invoke(dir, &list, false);
    assert!(rejected["error"]["message"]
        .as_str()
        .unwrap()
        .contains("signature"));
    fs::write(file, original).unwrap();
    let listed = invoke(dir, &list, true);
    assert_eq!(listed["data"]["downloads"][name], *plan);
    assert!(listed["data"]["downloads"].get(base).is_none());
    assert!(!dir.join("cache/blobs").exists());

    // Model a partial local release download. No other board or variant can
    // be used to satisfy the selected delta, including its donor's template.
    let partial = dir.join("partial");
    fs::create_dir(&partial).unwrap();
    for leaf in ["index.json", "index.sig"] {
        fs::copy(release.join(leaf), partial.join(leaf)).unwrap();
    }
    let mut expected = 0u64;
    for role in ["project", "base", "sdk"] {
        let leaf = plan[role].as_str().unwrap();
        assert!(!leaf.contains('/'));
        let asset = release.join(leaf);
        assert_eq!(format!("{}.ccl", digest(&asset).unwrap()), leaf);
        expected += fs::copy(asset, partial.join(leaf)).unwrap();
    }
    assert_eq!(plan["bytes"], expected);
    registry.source(partial.to_str().unwrap());
    let mut fetch = vec![
        "lite",
        "registry",
        "fetch",
        "--config",
        "trust.json",
        "--target",
        target,
        "--example",
        example,
        "--variant",
        variant.unwrap(),
    ];
    let fetched = invoke(dir, &fetch, true);
    assert_eq!(fetched["data"]["blob_count"], 3);
    assert_eq!(fetched["data"]["transferred_bytes"], expected);
    fs::rename(partial, dir.join("disconnected")).unwrap();
    fetch.push("--offline");
    let offline = invoke(dir, &fetch, true);
    assert_eq!(offline["data"]["cache_hit"], true);
    assert_eq!(offline["data"]["transferred_bytes"], 0);
}
