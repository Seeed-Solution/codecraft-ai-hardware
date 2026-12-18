//! The shared store is an optional optimization. Use a synthetic package and
//! separate child processes to avoid changing the test runner's environment.
#[path = "lite_cases/profile_fixture.rs"]
mod profile_fixture;

use codecraft::{
    platform::esp_idf::lite::integrity,
    util::{digest, read, write},
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const PAYLOAD: &[u8] = &[0x47; 1 << 16];

fn cli(root: &Path, store: &Path, args: &[&str], success: bool) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codecraft"));
    if store == root.join(".codecraft/store") {
        cmd.env_remove("CODECRAFT_LITE_STORE");
    } else {
        cmd.env("CODECRAFT_LITE_STORE", store);
    }
    let out = cmd
        .current_dir(root)
        .arg("--root")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(args)
        .env_remove("IDF_PATH")
        .env_remove("CODECRAFT_LITE_CONFIG")
        .env("PATH", "")
        .env("HOME", root)
        .output()
        .unwrap();
    let doc: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{args:?} returned {out:?}"));
    assert_eq!(out.status.success(), success, "{args:?}: {doc}");
    assert_eq!(doc["ok"], success, "{args:?}: {doc}");
    doc
}

fn export(root: &Path, store: &Path, app: &str) {
    cli(
        root,
        store,
        &[
            "new",
            "--target",
            "esp-idf/reterminal-sticky",
            "--example",
            "epd_hello",
            "--output",
            app,
        ],
        true,
    );
}

struct Trial {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    store: PathBuf,
    pin: String,
}

impl Trial {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let store = root.join("store");
        export(&root, &store, "one");
        let pkg = root.join("pkg");
        let mut manifest = profile_fixture::profile_for(&root.join("one"), &pkg, "epd_hello");
        fs::write(pkg.join("driver"), PAYLOAD).unwrap();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(pkg.join("driver"), fs::Permissions::from_mode(0o700)).unwrap();
        }
        manifest["tree"] = integrity::tree(&pkg).unwrap();
        write(&pkg.join("manifest.json"), &manifest).unwrap();
        cli(
            &root,
            &store,
            &["lite", "pack", "--input", "pkg", "--output", "sdk.ccl"],
            true,
        );
        let pin = digest(&root.join("sdk.ccl")).unwrap();
        Self {
            _tmp: tmp,
            root,
            store,
            pin,
        }
    }

    fn plan(&self, app: &str) -> String {
        let result = cli(
            &self.root,
            &self.store,
            &[
                "setup",
                app,
                "--backend",
                "lite",
                "--plan",
                "--archive",
                "sdk.ccl",
                "--sha256",
                &self.pin,
            ],
            true,
        );
        result["data"]["plan_sha256"].as_str().unwrap().to_owned()
    }

    fn apply(&self, app: &str, plan: &str, success: bool) -> Value {
        let doc = cli(
            &self.root,
            &self.store,
            &[
                "setup",
                app,
                "--backend",
                "lite",
                "--apply",
                "--plan-sha256",
                plan,
            ],
            success,
        );
        let folder = self.root.join(app).join(".codecraft");
        if !success {
            assert!(doc["error"]["message"].is_string(), "{doc}");
            for name in ["lite-install.json", "lite-store.json"] {
                assert!(!folder.join(name).exists());
            }
            assert!(!self.file(app).exists());
            return Value::Null;
        }
        let receipt = read(&folder.join("lite-install.json")).unwrap();
        assert_eq!(receipt, doc["data"]);
        assert!(receipt.get("store").is_none());
        let stats = read(&folder.join("lite-store.json")).unwrap();
        assert_eq!(stats["manifest_sha256"], receipt["manifest_sha256"]);
        stats
    }

    fn file(&self, app: &str) -> PathBuf {
        self.root
            .join(app)
            .join(".codecraft/lite-sdk")
            .join(&self.pin)
            .join("driver")
    }
}

#[test]
fn disabled_store_keeps_an_independent_verified_installation() {
    let mut t = Trial::new();
    t.store = PathBuf::new();
    let stats = t.apply("one", &t.plan("one"), true);
    assert_eq!(stats["enabled"], false);
    assert_eq!(stats["cloned_bytes"], 0);
    assert_eq!(fs::read(t.file("one")).unwrap(), PAYLOAD);
    assert!(!t.root.join(".codecraft/store").exists());
    cli(
        &t.root,
        &t.store,
        &["lock-project", "one", "--toolchain", "--backend", "lite"],
        true,
    );
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use codecraft::util::hash;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    fn private(path: &Path) {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn same_content_reused_without_sharing_a_writable_inode() {
        let t = Trial::new();
        export(&t.root, &t.store, "two");
        let plan = t.plan("one");
        assert!(!t.store.exists(), "Planning must not publish objects");
        let first = t.apply("one", &plan, true);
        assert_eq!(first["inserted_bytes"], PAYLOAD.len());
        assert_eq!(first["reused_bytes"], 0);
        let second = t.apply("two", &t.plan("two"), true);
        assert_eq!(second["inserted_bytes"], 0);
        assert_eq!(second["reused_bytes"], PAYLOAD.len());
        assert_eq!(second["cloned_bytes"], PAYLOAD.len());
        assert_eq!(second["files"], 1);
        let objects = t.store.join("objects");
        assert_eq!(fs::read_dir(&objects).unwrap().count(), 1);
        let obj = objects.join(hash(PAYLOAD));
        let a = t.file("one");
        let b = t.file("two");
        for path in [&a, &b, &obj] {
            let meta = path.symlink_metadata().unwrap();
            assert!(meta.is_file());
            assert_eq!(meta.nlink(), 1);
            assert_eq!(fs::read(path).unwrap(), PAYLOAD);
        }
        assert_eq!(obj.metadata().unwrap().mode() & 0o777, 0o400);
        for path in [&a, &b] {
            assert_ne!(path.metadata().unwrap().mode() & 0o111, 0);
        }
        fs::set_permissions(&a, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&a, b"edited by one project").unwrap();
        assert_eq!(fs::read(&b).unwrap(), PAYLOAD);
        assert_eq!(fs::read(&obj).unwrap(), PAYLOAD);
        fs::remove_dir_all(&t.store).unwrap();
        // Diagnostics are dispensable and independent of the verified receipt.
        fs::write(t.root.join("two/.codecraft/lite-store.json"), b"invalid").unwrap();
        cli(
            &t.root,
            &t.store,
            &["lock-project", "two", "--toolchain", "--backend", "lite"],
            true,
        );
        assert!(!t.store.exists());
    }

    #[test]
    fn parallel_first_installs_publish_only_one_verified_object() {
        let mut t = Trial::new();
        t.store = t.root.join(".codecraft/store");
        export(&t.root, &t.store, "two");
        let a = t.plan("one");
        let b = t.plan("two");
        let start = std::sync::Barrier::new(2);
        let (one, two) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                start.wait();
                t.apply("one", &a, true)
            });
            start.wait();
            let two = t.apply("two", &b, true);
            (worker.join().unwrap(), two)
        });
        for field in ["inserted_bytes", "reused_bytes"] {
            let bytes = one[field].as_u64().unwrap() + two[field].as_u64().unwrap();
            assert_eq!(bytes, PAYLOAD.len() as u64);
        }
        assert_eq!(fs::read_dir(t.store.join("objects")).unwrap().count(), 1);
        for app in ["one", "two"] {
            assert_eq!(fs::read(t.file(app)).unwrap(), PAYLOAD);
        }
    }

    #[test]
    fn reject_store_overlapping_project_or_using_insecure_permissions() {
        let mut t = Trial::new();
        let plan = t.plan("one");
        t.store = t.root.join("one/.codecraft/store");
        t.apply("one", &plan, false);
        assert!(!t.store.exists());
        if t.root.join("ONE").is_dir() {
            t.store = t.root.join("ONE/.codecraft/store");
            t.apply("one", &plan, false);
            assert!(!t.store.exists());
        }
        t.store = t.root.join("public");
        fs::create_dir(&t.store).unwrap();
        fs::set_permissions(&t.store, fs::Permissions::from_mode(0o755)).unwrap();
        t.apply("one", &plan, false);
        assert_eq!(fs::read_dir(&t.store).unwrap().count(), 0);
    }

    #[test]
    fn store_rejects_redirects_links_and_same_size_poison_without_publishing() {
        let t = Trial::new();
        let plan = t.plan("one");
        let outside = t.root.join("outside");
        private(&outside);
        symlink(&outside, &t.store).unwrap();
        t.apply("one", &plan, false);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(&t.store).unwrap();
        private(&t.store);
        let objects = t.store.join("objects");
        symlink(&outside, &objects).unwrap();
        t.apply("one", &plan, false);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(&objects).unwrap();
        private(&objects);
        let obj = objects.join(hash(PAYLOAD));
        let source = outside.join("payload");
        fs::write(&source, PAYLOAD).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o400)).unwrap();
        symlink(&source, &obj).unwrap();
        t.apply("one", &plan, false);
        fs::remove_file(&obj).unwrap();
        fs::hard_link(&source, &obj).unwrap();
        t.apply("one", &plan, false);
        fs::remove_file(&obj).unwrap();
        assert_eq!(fs::read(&source).unwrap(), PAYLOAD);
        fs::write(&obj, vec![0x46; PAYLOAD.len()]).unwrap();
        fs::set_permissions(&obj, fs::Permissions::from_mode(0o400)).unwrap();
        t.apply("one", &plan, false);
        fs::remove_file(&obj).unwrap();
        assert_eq!(t.apply("one", &plan, true)["inserted_bytes"], PAYLOAD.len());
    }
}
