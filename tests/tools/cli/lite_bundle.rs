//! Offline tests for portable full bundles and single-base updates.
use codecraft::util::digest;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn lite(op: &str, input: &Path, output: &Path, base: Option<&Path>) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codecraft"));
    cmd.current_dir(input.parent().unwrap())
        .env("PATH", "")
        .env_remove("IDF_PATH")
        .args(["lite", op, "--input"])
        .arg(input)
        .arg("--output")
        .arg(output);
    if let Some(base) = base {
        cmd.arg("--base").arg(base);
    }
    cmd
}

fn run(mut cmd: Command, success: bool) -> Value {
    let result = cmd.output().unwrap();
    let envelope: Value = serde_json::from_slice(&result.stdout)
        .unwrap_or_else(|err| panic!("{cmd:?}: {err}: {result:?}"));
    assert_eq!(
        result.status.code(),
        Some(i32::from(!success)),
        "{cmd:?}: {envelope}"
    );
    assert_eq!(envelope["ok"], success);
    if success {
        assert_eq!(envelope["data"]["status"], "passed");
    } else {
        assert_eq!(envelope["error"]["type"], "contract");
    }
    envelope["data"].clone()
}

fn pack(input: &Path, archive: &Path, base: Option<&Path>) -> Value {
    let receipt = run(lite("pack", input, archive, base), true);
    assert_eq!(receipt["sha256"], digest(archive).unwrap());
    assert_eq!(
        receipt["archive_bytes"],
        fs::metadata(archive).unwrap().len()
    );
    receipt
}

fn install(archive: &Path, output: &Path, base: Option<&Path>, success: bool) -> Value {
    let mut cmd = lite("install", archive, output, base);
    cmd.arg("--sha256").arg(digest(archive).unwrap());
    run(cmd, success)
}

#[test]
fn full_pack_is_reproducible_relocatable_and_preserves_execution_bits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = dir.join("profile source");
    let archive = dir.join("full");
    let restored = dir.join("installed profile");
    fs::create_dir_all(input.join("bin")).unwrap();
    fs::create_dir_all(input.join("empty")).unwrap();
    fs::write(input.join("bin/tool"), [0, 1, 255, 5]).unwrap();
    fs::write(input.join("sdk config"), b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(input.join("bin/tool"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let full = pack(&input, &archive, None);
    assert!(full["base_sha256"].is_null());
    assert_eq!(full["reuse_bytes"], 0);
    fs::remove_dir_all(input).unwrap();
    let receipt = install(&archive, &restored, None, true);
    assert_eq!(receipt["reuse_bytes"], 0);
    assert_eq!(receipt["tree_sha256"], full["tree_sha256"]);
    assert_eq!(fs::read(restored.join("bin/tool")).unwrap(), [0, 1, 255, 5]);
    assert!(restored.join("empty").is_dir());
    assert_eq!(fs::metadata(restored.join("sdk config")).unwrap().len(), 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exec = |path| {
            fs::metadata(restored.join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o111
        };
        assert_ne!(exec("bin/tool"), 0);
        assert_eq!(exec("sdk config"), 0);
    }
    let repacked = pack(&restored, &dir.join("second"), None);
    assert_eq!(repacked["sha256"], full["sha256"]);
}

#[test]
fn delta_requires_the_exact_base_and_restores_the_same_tree_as_a_full_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let base = dir.join("base");
    let target = dir.join("target");
    let output = dir.join("installed");
    let delta = dir.join("delta");
    // Non-repeating bytes make a delta that accidentally includes the entire base observable.
    let lib: Vec<u8> = (0..32_769u32)
        .flat_map(|n| Sha256::digest(n.to_le_bytes()))
        .collect();
    for root in [&base, &target] {
        fs::create_dir(root).unwrap();
        fs::write(root.join("lib.a"), &lib).unwrap();
    }
    fs::write(base.join("obsolete"), "old").unwrap();
    fs::write(target.join("feature"), "new").unwrap();
    let original = pack(&base, &dir.join("original"), None);
    let full = pack(&target, &dir.join("full"), None);
    let patch = pack(&target, &delta, Some(&base));
    assert_eq!(full["reuse_bytes"], 0);
    assert_eq!(patch["reuse_bytes"], lib.len());
    assert_eq!(patch["base_sha256"], original["tree_sha256"]);
    assert_eq!(patch["tree_sha256"], full["tree_sha256"]);
    assert!(patch["archive_bytes"].as_u64().unwrap() < full["archive_bytes"].as_u64().unwrap());
    // Exact reuse must work independently of Zstd's bounded prefix. Inspect
    // the uncompressed records, not just the size of the compressed archive.
    use std::io::Read;
    let original = fs::read(dir.join("original")).unwrap();
    let prefix = zstd::decode_all(&original[72..]).unwrap();
    let patch_bytes = fs::read(&delta).unwrap();
    let mut records = Vec::new();
    zstd::Decoder::with_ref_prefix(&patch_bytes[72..], &prefix)
        .unwrap()
        .read_to_end(&mut records)
        .unwrap();
    assert!(records.windows(6).any(|w| w == b"lib.a\x81"));
    assert!(records.len() < 128);

    install(&delta, &output, None, false);
    assert!(!output.exists());
    fs::write(base.join("obsolete"), "bad").unwrap();
    install(&delta, &output, Some(&base), false);
    assert!(!output.exists());
    fs::write(base.join("obsolete"), "old").unwrap();
    // A same-length edit to the last block of the reused file also invalidates the base.
    let donor = base.join("lib.a");
    let mut changed = lib.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&donor, &changed).unwrap();
    install(&delta, &output, Some(&base), false);
    assert!(!output.exists());
    fs::write(&donor, &lib).unwrap();

    let receipt = install(&delta, &output, Some(&base), true);
    assert_eq!(receipt["tree_sha256"], full["tree_sha256"]);
    assert_eq!(receipt["reuse_bytes"], lib.len());
    assert_eq!(receipt["installed_bytes"], lib.len() + b"new".len());
    let installed = output.join("lib.a");
    let expected = digest(&target.join("lib.a")).unwrap();
    assert_eq!(digest(&installed).unwrap(), expected);
    assert_eq!(fs::read(output.join("feature")).unwrap(), b"new");
    assert!(!output.join("obsolete").exists());
    assert_eq!(fs::read(base.join("obsolete")).unwrap(), b"old");
    fs::write(&donor, &changed).unwrap();
    assert_eq!(digest(&installed).unwrap(), expected);
    fs::remove_file(&donor).unwrap();
    assert_eq!(digest(&installed).unwrap(), expected);
}

#[test]
fn delta_counts_only_eligible_payloads_and_keeps_reused_files_independent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let base = dir.join("base");
    let target = dir.join("target");
    let delta = dir.join("delta");
    let output = dir.join("installed");
    for root in [&base, &target] {
        fs::create_dir(root).unwrap();
        fs::write(root.join("small"), [1; 4095]).unwrap();
        fs::write(root.join("tool"), [2; 4096]).unwrap();
        fs::write(root.join("data"), [3; 4097]).unwrap();
    }
    fs::write(base.join("changed"), [4; 4096]).unwrap();
    fs::write(target.join("changed"), [5; 4096]).unwrap();
    #[cfg(unix)]
    let modes = [("tool", 0o644, 0o755), ("data", 0o755, 0o644)];
    #[cfg(unix)]
    for (name, from, to) in modes {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(base.join(name), fs::Permissions::from_mode(from)).unwrap();
        fs::set_permissions(target.join(name), fs::Permissions::from_mode(to)).unwrap();
    }

    let patch = pack(&target, &delta, Some(&base));
    fs::remove_dir_all(&target).unwrap();
    let receipt = install(&delta, &output, Some(&base), true);
    for report in [&patch, &receipt] {
        assert_eq!(report["reuse_bytes"], 4096 + 4097);
        assert_eq!(report["installed_bytes"], 4095 + 4096 + 4097 + 4096);
    }
    assert_eq!(fs::read(output.join("changed")).unwrap(), [5; 4096]);
    #[cfg(unix)]
    for (name, from, to) in modes {
        use std::os::unix::fs::MetadataExt;
        let donor = fs::metadata(base.join(name)).unwrap();
        let restored = fs::metadata(output.join(name)).unwrap();
        assert_eq!(donor.mode() & 0o777, from);
        assert_eq!(restored.mode() & 0o111, to & 0o111);
        assert_ne!((restored.dev(), restored.ino()), (donor.dev(), donor.ino()));
    }
    fs::write(output.join("tool"), b"local edit").unwrap();
    assert_eq!(fs::read(base.join("tool")).unwrap(), [2; 4096]);
}

#[test]
fn two_device_deltas_share_one_watcher_base_without_sharing_compiler_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let source = dir.join("sensecap-watcher");
    let base = dir.join("installed-watcher");
    let archive = dir.join("watcher.ccl");
    // Synthetic compiler and library payloads, never executed. Both devices use
    // the same paths and lengths. Only one has an identical compiler driver.
    let gcc = "compiler/bin/xtensa-esp-elf-gcc";
    let nm = "compiler/bin/xtensa-esp-elf-nm";
    let package = |root: &Path, device: &str, version: u8, board: u8| {
        fs::create_dir_all(root.join("compiler/bin")).unwrap();
        let mut compiler = vec![1; (128 << 10) + 1];
        *compiler.last_mut().unwrap() = version;
        fs::write(root.join(gcc), compiler).unwrap();
        fs::write(root.join(nm), [2; 4096]).unwrap();
        fs::write(root.join("libbsp.a"), [board; 8192]).unwrap();
        let manifest = serde_json::json!({
            "target": format!("esp-idf/{device}"), "toolchain": {"compiler": version}
        });
        fs::write(root.join("manifest.json"), manifest.to_string()).unwrap();
    };
    package(&source, "sensecap-watcher", 1, 0);
    let watcher = pack(&source, &archive, None);
    install(&archive, &base, None, true);

    for (device, version, board) in [("reterminal-e1001", 1, 1), ("reterminal-e1002", 2, 2)] {
        let target = dir.join(device);
        let output = dir.join(format!("installed-{device}"));
        let delta = dir.join(format!("{device}.ccl"));
        package(&target, device, version, board);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target.join(nm), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let full = pack(&target, &dir.join(format!("full-{device}")), None);
        let patch = pack(&target, &delta, Some(&base));
        assert_eq!(patch["base_sha256"], watcher["tree_sha256"]);
        assert_eq!(patch["tree_sha256"], full["tree_sha256"]);
        let driver_bytes = fs::metadata(target.join(gcc)).unwrap().len();
        let reused = if version == 1 {
            4096 + driver_bytes
        } else {
            4096
        };
        assert_eq!(patch["reuse_bytes"], reused);
        // An installed sibling has matching paths, but cannot replace the donor.
        if board == 2 {
            let sibling = dir.join("installed-reterminal-e1001");
            install(&delta, &output, Some(&sibling), false);
            assert!(!output.exists());
        }
        assert_eq!(install(&delta, &output, Some(&base), true), patch);
        for path in [gcc, nm, "libbsp.a", "manifest.json"] {
            assert_eq!(
                digest(&output.join(path)).unwrap(),
                digest(&target.join(path)).unwrap(),
                "{device}/{path}"
            );
        }
    }
    fs::write(dir.join("installed-reterminal-e1001").join(nm), b"edit").unwrap();
    assert_eq!(
        fs::read(dir.join("installed-reterminal-e1002").join(nm)).unwrap(),
        [2; 4096]
    );
    assert_eq!(pack(&base, &dir.join("unchanged"), None), watcher);
}

#[test]
fn delta_requires_exact_record_names_even_on_case_insensitive_volumes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let base = dir.join("base");
    let target = dir.join("target");
    let delta = dir.join("delta");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(base.join("GCC"), [7; 4096]).unwrap();
    fs::write(target.join("gcc"), [7; 4096]).unwrap();
    let patch = pack(&target, &delta, Some(&base));
    assert_eq!(patch["reuse_bytes"], 0);
    assert_eq!(install(&delta, &dir.join("out"), Some(&base), true), patch);

    // Keep the real base and target hashes and re-pin a forged reuse record.
    // A case-folding filesystem alone would resolve this to the wrong name.
    let mut alias = framed_record("gcc", 0x81, 4096);
    alias[8..72].copy_from_slice(&fs::read(&delta).unwrap()[8..72]);
    fs::write(&delta, alias).unwrap();
    let invalid = dir.join("invalid");
    install(&delta, &invalid, Some(&base), false);
    assert!(!invalid.exists());
}

#[test]
fn rejects_wrong_pin_corrupt_or_truncated_bundles_and_preserves_existing_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let source = dir.join("source");
    let archive = dir.join("full");
    let output = dir.join("output");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("file"), b"contents").unwrap();
    pack(&source, &archive, None);
    let original = fs::read(&archive).unwrap();
    let mut wrong_pin = lite("install", &archive, &output, None);
    wrong_pin.arg("--sha256").arg("0".repeat(64));
    run(wrong_pin, false);
    assert!(!output.exists());

    // Re-pin every malformed input, so these exercise the decoder after outer verification.
    let mut corrupt_tree = original.clone();
    corrupt_tree[40] ^= 1;
    let mut trailing = original.clone();
    trailing.extend(zstd::encode_all(&b"extra"[..], 1).unwrap());
    for malformed in [
        &corrupt_tree[..],
        &original[..original.len() - 1],
        &trailing[..],
    ] {
        fs::write(&archive, malformed).unwrap();
        install(&archive, &output, None, false);
        assert!(!output.exists());
        assert_eq!(
            fs::read_dir(dir).unwrap().count(),
            2,
            "leaked a staged tree"
        );
    }
    fs::write(&archive, &original).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(output.join("file"), b"local").unwrap();
    install(&archive, &output, None, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"local");
    fs::write(source.join("file"), b"changed").unwrap();
    run(lite("pack", &source, &archive, None), false);
    assert_eq!(fs::read(&archive).unwrap(), original);
}

// Build a pinned, internally consistent full frame independently from the packer's path checks.
fn framed_record(path: &str, kind: u8, size: u64) -> Vec<u8> {
    let mut stream = (path.len() as u32).to_le_bytes().to_vec();
    stream.extend(path.as_bytes());
    stream.push(kind);
    stream.extend(size.to_le_bytes());
    stream.extend(0u32.to_le_bytes());
    let mut archive = b"CCLITE01".to_vec();
    archive.extend([0; 32]);
    archive.extend(Sha256::digest(&stream));
    archive.extend(zstd::encode_all(stream.as_slice(), 1).unwrap());
    archive
}

#[test]
fn rejects_nonportable_paths_invalid_file_kinds_and_oversized_records() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("frame");
    let output = tmp.path().join("installed");
    fs::write(&archive, framed_record("ok", 1, 0)).unwrap();
    install(&archive, &output, None, true);
    assert!(output.join("ok").is_file());
    fs::remove_dir_all(&output).unwrap();
    for name in [
        "../escaped",
        r"..\escaped",
        "C:escaped",
        "./alias",
        "foo//bar",
        &"a".repeat(1025),
    ] {
        fs::write(&archive, framed_record(name, 1, 0)).unwrap();
        install(&archive, &output, None, false);
        assert!(!output.exists(), "{name:?}");
        assert!(!tmp.path().join("escaped").exists());
    }
    for record in [
        framed_record("kind", 3, 0),
        framed_record("bad-reuse", 0x81, 0),
        framed_record("bad-dir", 0x80, 0),
        framed_record("oversized", 1, u64::MAX),
    ] {
        fs::write(&archive, record).unwrap();
        install(&archive, &output, None, false);
        assert!(!output.exists());
    }
}

#[cfg(unix)]
#[test]
fn delta_rejects_donor_mode_changes_links_and_output_inside_the_base() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let base = dir.join("base");
    let target = dir.join("target");
    let delta = dir.join("delta");
    let output = dir.join("output");
    for tree in [&base, &target] {
        fs::create_dir_all(tree.join("compiler")).unwrap();
        fs::write(tree.join("compiler/tool"), [4; 4096]).unwrap();
    }
    let patch = pack(&target, &delta, Some(&base));
    assert_eq!(patch["reuse_bytes"], 4096);
    // A donor's execution bit is authenticated even when all bytes match.
    let tool = base.join("compiler/tool");
    let mode = fs::metadata(&tool).unwrap().permissions();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    install(&delta, &output, Some(&base), false);
    assert!(!output.exists());
    fs::set_permissions(&tool, mode).unwrap();
    let alias = dir.join("alias");
    symlink(&base, &alias).unwrap();
    install(&delta, &alias.join("out"), Some(&base), false);
    assert!(!base.join("out").exists());
    for root in [alias.clone(), alias.join("")] {
        install(&delta, &output, Some(&root), false);
        assert!(!output.exists());
    }
    // Redirect an entire subtree without changing any file bytes.
    fs::rename(base.join("compiler"), dir.join("external")).unwrap();
    symlink("../external", base.join("compiler")).unwrap();
    install(&delta, &output, Some(&base), false);
    assert!(!output.exists());
    let bad = dir.join("bad.ccl");
    run(lite("pack", &target, &bad, Some(&base)), false);
    assert!(!bad.exists());
    assert_eq!(fs::read(dir.join("external/tool")).unwrap(), [4; 4096]);
}

#[cfg(unix)]
#[test]
fn refuses_input_symlinks_and_dangling_destination_links() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = dir.join("input");
    let archive = dir.join("full");
    let output = dir.join("output");
    fs::create_dir(&input).unwrap();
    fs::write(dir.join("private"), b"outside").unwrap();
    symlink("../private", input.join("link")).unwrap();
    run(lite("pack", &input, &archive, None), false);
    assert!(!archive.exists());
    fs::remove_file(input.join("link")).unwrap();
    fs::write(input.join("data"), b"inside").unwrap();
    pack(&input, &archive, None);
    symlink("absent", &output).unwrap();
    install(&archive, &output, None, false);
    assert!(output.is_symlink());
    assert!(!dir.join("absent").exists());
    assert_eq!(fs::read(dir.join("private")).unwrap(), b"outside");
}
