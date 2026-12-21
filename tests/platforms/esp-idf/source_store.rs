//! Isolated source-registry and pack tests. All keys and SDK bytes are synthetic.
use super::{auth, packs};
use anyhow::Result;
use codecraft::platform::lite_source::remote;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Barrier,
    thread,
};

const TOOL: &str = "compiler/bin/sample";
const WEBSOCKET: &str = "build/esp-idf/espressif__esp_websocket_client/libw.a";
const DOMAIN: &[u8] = b"codecraft-lite-source-v1\0";

fn key(root: &Path) -> Result<PathBuf> {
    let path = root.join("synthetic.key");
    fs::write(&path, "2a".repeat(32))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(path)
}

fn sign(root: &Path, name: &str, generation: u64, payload: &Value) -> Result<(PathBuf, String)> {
    let registry = root.join(name);
    fs::create_dir_all(&registry)?;
    let signed = auth::sign(&registry, &key(root)?, payload, generation)?;
    let public_key = signed["public_key"].as_str().unwrap().to_owned();
    Ok((registry, public_key))
}

#[test]
fn source_catalog_keeps_last_good_generation_across_tampering_and_replay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let store = root.join("store");
    let first = json!({"solutions":[{"id":"first"}]});
    let second = json!({"solutions":[{"id":"second"}]});
    let (old, pin) = sign(&root, "old", 1, &first)?;
    let (new, _) = sign(&root, "new", 2, &second)?;
    let (different, _) = sign(&root, "other", 2, &first)?;
    assert!(auth::cached(&pin, &store).is_err());
    assert_eq!(auth::verify(&old, &pin, &store)?, first);
    // A valid, unrelated Ed25519 point.
    let other = "5866666666666666666666666666666666666666666666666666666666666666";
    assert!(auth::verify(&new, other, &store).is_err());

    let index_path = new.join("index.json");
    let original = fs::read(&index_path)?;
    fs::write(&index_path, [original.as_slice(), b" "].concat())?;
    assert!(auth::verify(&new, &pin, &store).is_err());
    assert_eq!(auth::cached(&pin, &store)?, first);
    fs::write(index_path, original)?;
    assert_eq!(auth::verify(&new, &pin, &store)?, second);
    assert_eq!(auth::verify(&new, &pin, &store)?, second);
    assert!(auth::verify(&old, &pin, &store).is_err());
    assert!(auth::verify(&different, &pin, &store).is_err());
    fs::remove_dir_all(new)?;
    assert_eq!(auth::cached(&pin, &store)?, second);

    let record = fs::read_dir(store.join("source-auth-v1"))?
        .map(|entry| entry.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "signed"))
        .unwrap();
    let mut cached = fs::read(&record)?;
    cached[0] ^= 1;
    fs::write(record, cached)?;
    assert!(auth::cached(&pin, &store).is_err());
    assert!(auth::verify(&old, &pin, &store).is_err());
    Ok(())
}

#[test]
fn source_catalog_checks_domain_and_signed_constraints_independently_of_producer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let store = root.join("cache");
    let payload = json!({"solutions":[{"id":"sample"}]});
    let (registry, pin) = sign(&root, "release", 1, &payload)?;
    let path = registry.join("index.json");
    let valid: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let resign = |index: &Value, domain: &[u8]| -> Result<()> {
        let raw = serde_json::to_vec(index)?;
        let signature = SigningKey::from_bytes(&[42; 32]).sign(&[domain, &raw].concat());
        fs::write(&path, raw)?;
        fs::write(registry.join("index.sig"), signature.to_bytes())?;
        Ok(())
    };
    resign(&valid, b"codecraft-lite-index-v1\0")?;
    assert!(auth::verify(&registry, &pin, &store).is_err());
    for (field, invalid) in [
        ("host", json!("unqualified-host")),
        ("channel", json!("production")),
        ("cli_sha256", json!("00".repeat(32))),
        ("generation", json!(0)),
        ("schema_version", json!(99)),
    ] {
        let mut bad = valid.clone();
        bad[field] = invalid;
        resign(&bad, DOMAIN)?;
        assert!(auth::verify(&registry, &pin, &store).is_err(), "{field}");
    }
    let mut expired = valid.clone();
    expired["issued_at"] = json!(1_600_000_000);
    expired["expires_at"] = json!(1_600_003_600);
    resign(&expired, DOMAIN)?;
    assert!(auth::verify(&registry, &pin, &store).is_err());
    assert!(auth::cached(&pin, &store).is_err());
    resign(&valid, DOMAIN)?;
    assert_eq!(auth::verify(&registry, &pin, &store)?, payload);
    Ok(())
}

#[cfg(unix)]
#[test]
fn source_signer_rejects_publicly_readable_and_redirected_keys() -> Result<()> {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let key = key(&root)?;
    let registry = root.join("registry");
    fs::create_dir(&registry)?;
    let payload = json!({"solutions":[{"id":"sample"}]});
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
    assert!(auth::sign(&registry, &key, &payload, 1).is_err());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let alias = root.join("alias");
    symlink(&key, &alias)?;
    assert!(auth::sign(&registry, &alias, &payload, 1).is_err());
    assert!(!registry.join("index.sig").exists());
    auth::sign(&registry, &key, &payload, 1)?;
    Ok(())
}

fn fixture(root: &Path, websocket: bool) -> Result<(PathBuf, Value)> {
    let name = if websocket { "network" } else { "base" };
    let sdk = root.join(format!("{name}-sdk"));
    let registry = root.join(name);
    fs::create_dir(&registry)?;
    let mut inputs = vec![(TOOL, "mock tool"), ("include/test.h", "header")];
    if websocket {
        inputs.push((WEBSOCKET, "socket"));
    }
    for (name, bytes) in inputs {
        let file = sdk.join(name);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, bytes)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(sdk.join(TOOL), fs::Permissions::from_mode(0o700))?;
    }
    let manifest = packs::pack(&sdk, &registry)?;
    Ok((registry, manifest))
}

fn sdk(receipt: &Value) -> &Path {
    Path::new(receipt["sdk"].as_str().unwrap())
}

#[test]
fn source_repack_compares_existing_streams_with_fresh_sdk_inputs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let (release, original) = fixture(&root, false)?;
    let sdk = root.join("base-sdk");
    assert_eq!(packs::pack(&sdk, &release)?, original);

    // Preserve the file table and give the changed stream a valid outer hash.
    // Trusting just these two hints would sign bytes outside the staged SDK.
    let pin = original["packs"][0]["sha256"].as_str().unwrap();
    let blob = release.join(format!("{pin}.zst"));
    let mut raw = zstd::decode_all(fs::File::open(&blob)?)?;
    assert!(raw.len() > 64);
    *raw.last_mut().unwrap() ^= 1;
    let forged = zstd::encode_all(raw.as_slice(), 1)?;
    let forged_pin = codecraft::util::hash(&forged);
    fs::remove_file(&blob)?;
    fs::write(release.join(format!("{forged_pin}.zst")), forged)?;
    assert!(packs::pack(&sdk, &release).is_err());
    assert!(!blob.exists());
    Ok(())
}

#[test]
fn source_install_fetches_only_missing_packs_and_replays_offline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let store = root.join("store");
    let (base, first) = fixture(&root, false)?;
    let (network, second) = fixture(&root, true)?;
    let cold = packs::plan(&first, &store)?;
    assert_eq!(cold["download_bytes"], first["download_bytes"]);
    assert!(packs::install(&base, &first, &store, true).is_err());
    let installed = packs::install(&base, &first, &store, false)?;
    assert_eq!(installed["download_bytes"], cold["download_bytes"]);
    assert_eq!(fs::read(sdk(&installed).join(TOOL))?, b"mock tool");
    assert!(!sdk(&installed).join(WEBSOCKET).exists());

    let delta = packs::plan(&second, &store)?;
    assert_eq!(delta["missing"].as_array().unwrap().len(), 1);
    assert_eq!(
        delta["hits"].as_array().unwrap().len(),
        first["packs"].as_array().unwrap().len()
    );
    let expected =
        second["download_bytes"].as_u64().unwrap() - first["download_bytes"].as_u64().unwrap();
    assert!(expected > 0);
    assert_eq!(delta["download_bytes"], expected);
    assert!(packs::install(&network, &second, &store, true).is_err());
    let upgraded = packs::install(&network, &second, &store, false)?;
    assert_eq!(upgraded["download_bytes"], expected);
    assert_eq!(fs::read(sdk(&upgraded).join(WEBSOCKET))?, b"socket");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |name: &str| -> Result<u32> {
            Ok(fs::metadata(sdk(&upgraded).join(name))?
                .permissions()
                .mode())
        };
        assert_ne!(mode(TOOL)? & 0o100, 0);
        assert_eq!(mode(WEBSOCKET)? & 0o111, 0);
    }
    assert!(!sdk(&installed).join(WEBSOCKET).exists());
    fs::remove_dir_all(&base)?;
    fs::remove_dir_all(&network)?;
    for (source, manifest) in [(&base, &first), (&network, &second)] {
        let replay = packs::install(source, manifest, &store, true)?;
        assert_eq!(replay["download_bytes"], 0);
        assert_eq!(fs::read(sdk(&replay).join("include/test.h"))?, b"header");
    }
    Ok(())
}

#[test]
fn source_pack_rejects_corruption_and_recovers_with_valid_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let store = root.join("store");
    let (registry, manifest) = fixture(&root, false)?;
    let hash = manifest["packs"][0]["sha256"].as_str().unwrap();
    let blob = registry.join(format!("{hash}.zst"));
    let correct = fs::read(&blob)?;
    let mut changed = correct.clone();
    changed[0] ^= 1;
    for bytes in [&changed[..], &correct[..correct.len() - 1]] {
        fs::write(&blob, bytes)?;
        assert!(packs::install(&registry, &manifest, &store, false).is_err());
        assert!(packs::install(&registry, &manifest, &store, true).is_err());
    }
    // Even a content hash and size matching two complete concatenated frames
    // cannot authorize consuming just the first and ignoring trailing data.
    let mut extra = manifest.clone();
    let double = correct.repeat(2);
    let doubled_pin = codecraft::util::hash(&double);
    fs::write(registry.join(format!("{doubled_pin}.zst")), &double)?;
    extra["packs"][0]["sha256"] = json!(doubled_pin);
    extra["packs"][0]["bytes"] = json!(double.len());
    extra["download_bytes"] =
        json!(manifest["download_bytes"].as_u64().unwrap() + correct.len() as u64);
    packs::plan(&extra, &store)?;
    assert!(packs::install(&registry, &extra, &store, false).is_err());
    fs::write(&blob, correct)?;
    let result = packs::install(&registry, &manifest, &store, false)?;
    let header = sdk(&result).join("include/test.h");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&header, fs::Permissions::from_mode(0o600))?;
    }
    fs::write(&header, "broken")?;
    assert!(packs::install(&registry, &manifest, &store, true).is_err());
    let repaired = packs::install(&registry, &manifest, &store, false)?;
    assert_eq!(fs::read(sdk(&repaired).join("include/test.h"))?, b"header");
    Ok(())
}

#[test]
fn source_pack_rejects_unsafe_paths_and_false_lengths() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let (registry, manifest) = fixture(&root, false)?;
    let store = root.join("store");
    let marker = root.join("outside");
    fs::write(&marker, "untouched")?;
    for invalid in [
        json!("../outside"),
        json!("a/../../outside"),
        json!("..\\outside"),
        json!(marker),
    ] {
        let mut modified = manifest.clone();
        modified["packs"][0]["files"][0]["path"] = invalid;
        assert!(packs::plan(&modified, &store).is_err());
        assert!(packs::install(&registry, &modified, &store, false).is_err());
    }
    assert_eq!(fs::read(&marker)?, b"untouched");
    let mut oversized = manifest.clone();
    oversized["packs"][0]["files"][0]["bytes"] = json!(u64::MAX);
    assert!(packs::install(&registry, &oversized, &store, false).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn source_pack_never_follows_sdk_or_transport_links() -> Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let (registry, manifest) = fixture(&root, false)?;
    let linked_sdk = root.join("linked");
    let rejected = root.join("rejected");
    fs::create_dir(&linked_sdk)?;
    fs::create_dir(&rejected)?;
    symlink(root.join("base-sdk").join(TOOL), linked_sdk.join("tool"))?;
    assert!(packs::pack(&linked_sdk, &rejected).is_err());
    let hash = manifest["packs"][0]["sha256"].as_str().unwrap();
    let blob = registry.join(format!("{hash}.zst"));
    let external = root.join("external");
    fs::rename(&blob, &external)?;
    symlink(&external, &blob)?;
    assert!(packs::install(&registry, &manifest, &root.join("store"), false).is_err());
    Ok(())
}

#[test]
fn concurrent_source_installs_publish_one_complete_sdk() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let store = root.join("store");
    let (registry, manifest) = fixture(&root, true)?;
    let barrier = Barrier::new(2);
    let install = || {
        barrier.wait();
        packs::install(&registry, &manifest, &store, false)
    };
    let (a, b) = thread::scope(|scope| {
        let first = scope.spawn(install);
        let second = install();
        (first.join().unwrap(), second)
    });
    let (a, b) = (a?, b?);
    assert_eq!(sdk(&a), sdk(&b));
    assert_eq!(fs::read(sdk(&a).join(WEBSOCKET))?, b"socket");
    assert_eq!(
        a["download_bytes"].as_u64().unwrap() + b["download_bytes"].as_u64().unwrap(),
        manifest["download_bytes"].as_u64().unwrap()
    );
    Ok(())
}

#[test]
fn source_mirror_resumes_only_the_missing_suffix_before_installation() -> Result<()> {
    use std::{
        io::{BufRead, BufReader, ErrorKind, Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let sdk_root = root.join("input");
    let store = root.join("store");
    let release = root.join("release");
    fs::create_dir(&sdk_root)?;
    fs::write(sdk_root.join("sample.h"), "header")?;
    let manifest = packs::pack(&sdk_root, &release)?;
    let payload = json!({"solutions": [{"manifest": manifest}]});
    let (_, pin) = sign(&root, "release", 1, &payload)?;
    let hash = manifest["packs"][0]["sha256"].as_str().unwrap();
    let asset = format!("{hash}.zst");
    let pack = fs::read(release.join(&asset))?;
    let midpoint = pack.len() / 2;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let url = format!("http://{}/preview", listener.local_addr()?);

    thread::scope(|scope| -> Result<()> {
        let client = scope.spawn(|| -> Result<()> {
            let signed = remote::catalog(&url, &pin, &store)?;
            assert_eq!(signed, payload);
            let manifest = &signed["solutions"][0]["manifest"];
            let _lock = remote::lock(&store)?;
            let plan = packs::plan(manifest, &store)?;
            assert!(remote::fetch(&url, &plan, &store).is_err());
            assert!(packs::install(&release, manifest, &store, true).is_err());
            let downloaded = remote::fetch(&url, &plan, &store)?;
            let installed = packs::install(&downloaded, manifest, &store, false)?;
            remote::cleanup(&downloaded)?;
            assert_eq!(fs::read(sdk(&installed).join("sample.h"))?, b"header");
            assert_eq!(packs::plan(manifest, &store)?["download_bytes"], 0);
            Ok(())
        });

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut requests = Vec::new();
        let mut interrupted = false;
        while !client.is_finished() {
            anyhow::ensure!(Instant::now() < deadline, "Mirror test exceeded deadline");
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.set_write_timeout(Some(Duration::from_secs(5)))?;
            let mut lines = BufReader::new((&stream).take(8192)).lines();
            let request = lines.next().unwrap()?;
            let name = request
                .strip_prefix("GET /preview/")
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            let mut range = None;
            for line in lines {
                let line = line?;
                if line.is_empty() {
                    break;
                }
                let (key, value) = line.split_once(':').unwrap();
                if key.eq_ignore_ascii_case("Range") {
                    assert!(range.replace(value.trim().to_owned()).is_none());
                }
            }
            requests.push((name.to_owned(), range));
            // Only serve explicitly prepared assets, regardless of request path.
            let data = match name {
                "index.sig" | "index.json" => fs::read(release.join(name))?,
                _ if name == asset => pack.clone(),
                _ => anyhow::bail!("Unexpected local request {name}"),
            };
            let size = data.len();
            if name == asset && interrupted {
                write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {midpoint}-{}/{size}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", size - 1, size - midpoint)?;
                stream.write_all(&data[midpoint..])?;
            } else {
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                )?;
                interrupted = name == asset;
                stream.write_all(if interrupted {
                    &data[..midpoint]
                } else {
                    &data
                })?;
            }
        }
        client.join().unwrap()?;
        assert_eq!(
            requests,
            vec![
                ("index.sig".into(), None),
                ("index.json".into(), None),
                (asset.clone(), None),
                (asset.clone(), Some(format!("bytes={midpoint}-"))),
            ]
        );
        Ok(())
    })
}
