//! Off-device factory delivery from a synthetic cache hit. The temporary
//! package contains no executables. No IDF, compiler, serial port or network.
use anyhow::Result;
use codecraft::{
    lite_bundle,
    platform::esp_idf::lite::integrity,
    util::{digest, hash, identity, read, s, write, J},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

#[path = "lite_cases/partition_table.rs"]
mod partition_table;
#[path = "lite_cases/profile_fixture.rs"]
mod profile_fixture;

const TARGET: &str = "esp-idf/reterminal-sticky";
const EX: &str = "epd_hello";
const APP: &str = "devices/reterminal-sticky/targets/examples/epd_hello";
const BOOT: &str = "bootloader/bootloader.bin";
const TABLE: &str = "partition_table/partition-table.bin";
const PLAN: &[&str] = &[
    "firmware",
    "plan",
    "--project",
    "app",
    "--output",
    "plan.json",
];
const MERGE: &[&str] = &[
    "firmware",
    "merge",
    "--plan",
    "plan.json",
    "--output",
    "release",
];
const VERIFY: &[&str] = &["firmware", "verify", "release"];

fn executable(dir: &Path) -> std::path::PathBuf {
    dir.join(format!("codecraft{}", std::env::consts::EXE_SUFFIX))
}

fn cli(dir: &Path, args: &[&str], error: Option<&str>) -> J {
    let output = Command::new(executable(dir))
        .current_dir(dir)
        .arg("--root")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(args)
        .env_remove("IDF_PATH")
        .env_remove("CODECRAFT_LITE_CONFIG")
        .env("CODECRAFT_LITE_STORE", dir.join("store"))
        .env("PATH", dir.join("no-tools"))
        .output()
        .unwrap();
    let mut body: J = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{args:?} returned {output:?}"));
    assert_eq!(
        output.status.success(),
        error.is_none(),
        "{args:?} expected error {error:?}: {body}"
    );
    assert_eq!(body["ok"], error.is_none(), "{args:?}: {body}");
    if let Some(expected) = error {
        let reason = body["error"]["message"]
            .as_str()
            .or_else(|| body["data"]["reason"].as_str())
            .unwrap();
        assert!(
            reason.contains(expected),
            "expected {expected:?}, got {body}"
        );
    }
    body["data"].take()
}

// ESP-IDF v6.0.2 esp_app_format.h and esptool 5 bin_image.py. Deliberately
// construct the bytes independently of the production encoder.
const ENTRY: u32 = 0x40378000;
fn image(payload: &[u8]) -> Vec<u8> {
    let mut bin = vec![0xe9, 1, 2, 0x4f];
    bin.extend(ENTRY.to_le_bytes());
    bin.extend([0xee, 0, 0, 0, 9, 0, 0, 0, 0, 99, 0, 0, 0, 0, 0, 1]);
    bin.extend(ENTRY.to_le_bytes());
    bin.extend((payload.len() as u32).to_le_bytes());
    bin.extend(payload);
    bin.resize((bin.len() + 1).next_multiple_of(16) - 1, 0);
    bin.push(payload.iter().fold(0xef, |a, b| a ^ b));
    bin.extend_from_slice(&Sha256::digest(&bin));
    bin
}

fn package_build(build: &Path) -> Result<()> {
    for (name, bytes) in [
        (BOOT, image(&[1; 32])),
        (TABLE, partition_table::single_app()),
    ] {
        let file = build.join(name);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, bytes)?;
    }
    // Stand-in for ESP-IDF 6.0.2 generated config and flasher_args.json.
    write(
        &build.join("config/sdkconfig.json"),
        &json!({
            "IDF_TARGET":"esp32s3", "PARTITION_TABLE_SINGLE_APP":true,
            "BOOTLOADER_OFFSET_IN_FLASH":0, "PARTITION_TABLE_OFFSET":32768, "PARTITION_TABLE_MD5":true,
            "SECURE_BOOT":false, "SECURE_FLASH_ENC_ENABLED":false, "SECURE_SIGNED_APPS_NO_SECURE_BOOT":false,
            "MMU_PAGE_SIZE":65536, "ESP_REV_MIN_FULL":0, "ESP_REV_MAX_FULL":99,
            "ESPTOOLPY_FLASHSIZE":"16MB", "ESPTOOLPY_FLASHMODE":"dio", "ESPTOOLPY_FLASHFREQ":"80m",
            "ESPTOOLPY_FLASHMODE_DIO":true, "ESPTOOLPY_FLASHSIZE_16MB":true, "ESPTOOLPY_FLASHFREQ_80M":true
        }),
    )?;
    write(
        &build.join("flasher_args.json"),
        &json!({
            "extra_esptool_args":{"chip":"esp32s3"},
            "flash_settings":{"flash_mode":"dio","flash_size":"16MB","flash_freq":"80m"},
            "write_flash_args":["--flash-mode","dio","--flash-size","16MB","--flash-freq","80m"],
            "flash_files":{"0x0":BOOT,"0x8000":TABLE,"0x10000":"epd_hello.bin"},
            "bootloader":{"offset":"0x0","file":BOOT,"encrypted":false},
            "partition-table":{"offset":"0x8000","file":TABLE,"encrypted":false},
            "app":{"offset":"0x10000","file":"epd_hello.bin","encrypted":false}
        }),
    )
}

fn fixture(dir: &Path) -> Result<()> {
    // A concurrent Cargo invocation can replace the shared binary between
    // commands. Keep exactly the CLI whose digest the project lock records.
    fs::copy(env!("CARGO_BIN_EXE_codecraft"), executable(dir))?;
    cli(
        dir,
        &[
            "new",
            "--target",
            TARGET,
            "--example",
            EX,
            "--output",
            "app",
        ],
        None,
    );
    let project = dir.join("app");
    let package = dir.join("package");
    let mut profile = profile_fixture::profile_for(&project, &package, EX);
    package_build(&package.join("build"))?;
    // ESP-IDF 6.0.2 esp_app_desc.h, followed by the exported app declaration.
    let mut payload = vec![0; 256];
    payload[..4].copy_from_slice(&0xabcd5432u32.to_le_bytes());
    payload[48..48 + EX.len()].copy_from_slice(EX.as_bytes());
    payload[144..176].copy_from_slice(&Sha256::digest(b"synthetic"));
    payload[180] = 16;
    payload.extend(b"CODECRAFT_CONFIG_V2\n");
    let schema = read(&project.join(APP).join("app-config.json"))?;
    payload.extend(serde_json::to_vec(
        &json!({"baud_rate":115200,"flash_baud_rate":115200,"schema":schema}),
    )?);
    payload.push(0);
    payload.resize(payload.len().next_multiple_of(4), 0);
    let bytes = image(&payload);
    let record = json!({
        "size":bytes.len(), "sha256":hash(&bytes), "elf_sha256":hash(b"synthetic"),
        "entry":ENTRY, "segments":[{"address":ENTRY,"offset":32,"size":payload.len()}],
        "partition_offset":65536, "partition_size":1048576
    });
    profile["reference"] = record.clone();
    profile["tree"] = integrity::tree(&package)?;
    profile["recipe"]["image"] = json!("-m esptool --chip esp32s3 elf2image --flash-mode dio \
        --flash-freq 80m --flash-size 16MB --elf-sha256-offset 0xb0 --flash-mmu-page-size 64KB \
        --min-rev-full 0 --max-rev-full 99 -o {BUILD}/epd_hello.bin {BUILD}/epd_hello.elf"
        .split_whitespace()
        .collect::<Vec<_>>());
    write(&package.join("manifest.json"), &profile)?;
    let archive = dir.join("profile.bundle");
    lite_bundle::pack(&package, &archive, None)?;
    let plan = cli(
        dir,
        &[
            "setup",
            "app",
            "--backend",
            "lite",
            "--plan",
            "--archive",
            "profile.bundle",
            "--sha256",
            &digest(&archive)?,
        ],
        None,
    );
    cli(
        dir,
        &[
            "setup",
            "app",
            "--backend",
            "lite",
            "--apply",
            "--plan-sha256",
            s(&plan["plan_sha256"])?,
        ],
        None,
    );
    cli(
        dir,
        &["lock-project", "app", "--toolchain", "--backend", "lite"],
        None,
    );
    let lock = read(&project.join("codecraft.lock"))?;
    let state = project.join(".codecraft");
    let selected = &lock["resolved_toolchain"];
    let pin = s(&selected["manifest_sha256"])?;
    let bin = state.join("lite").join(format!("{pin}.bin"));
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, bytes)?;
    let attempt = json!({"backend":"lite", "pid":123, "time":"123"});
    write(&state.join("build-attempt.json"), &attempt)?;
    let mut hit = selected.clone();
    hit["schema_version"] = json!(1);
    hit["attempt"] = attempt;
    hit["key"] = json!(identity(&json!([project, pin, lock])));
    hit["bin"] = json!(bin);
    hit["image"] = record;
    hit["source_digest"] = lock["source_digest"].clone();
    write(&state.join("lite-receipt.json"), &hit)?;
    // Let the public build path create the actual passing receipt under test.
    let build = cli(dir, &["build-project", "app"], None);
    assert_eq!(build["cache_hit"], true);
    Ok(())
}

#[test]
fn offline_factory_round_trip_and_one_shot() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = &tmp.path().canonicalize()?;
    fixture(dir)?;
    let state = dir.join("app/.codecraft");
    let receipt = read(&state.join("lite-receipt.json"))?;
    let plan = cli(dir, PLAN, None);
    let merge = cli(dir, MERGE, None);
    let verified = cli(dir, VERIFY, None);
    let manifest = read(&dir.join("release/manifest.json"))?;
    assert_eq!(manifest, merge["manifest"]);
    assert_eq!(manifest["backend"], "lite");
    assert_eq!(manifest["example"], EX);
    assert_eq!(
        manifest["source"]["lite_receipt_sha256"],
        identity(&receipt)
    );
    assert_eq!(
        manifest["source"]["sdk_manifest_sha256"],
        receipt["manifest_sha256"]
    );
    assert_eq!(manifest["plan_sha256"], plan["plan"]["plan_sha256"]);
    assert_eq!(verified["device_verification"], "not_run");
    let mut expected = vec![0xff; 65536];
    for (offset, name) in [(0, BOOT), (32768, TABLE)] {
        let bytes = fs::read(dir.join("package/build").join(name))?;
        expected[offset..offset + bytes.len()].copy_from_slice(&bytes);
    }
    expected.extend(fs::read(s(&receipt["bin"])?)?);
    assert_eq!(verified["sha256"], hash(&expected));
    assert_eq!(fs::read(dir.join("release/firmware.bin"))?, expected);
    let built = cli(
        dir,
        &[
            "build-project",
            "app",
            "--firmware",
            "factory",
            "--output",
            "second",
        ],
        None,
    );
    assert_eq!(built["cache_hit"], true);
    assert_eq!(built["firmware"]["sha256"], verified["sha256"]);
    assert_eq!(fs::read(dir.join("second/firmware.bin"))?, expected);
    assert!(!state.join("build-receipt.json").exists());
    Ok(())
}

#[test]
fn planning_and_merging_share_the_build_lock_and_preserve_outputs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = &tmp.path().canonicalize()?;
    fixture(dir)?;
    let guard = dir
        .join("app/.codecraft/firmware/locks")
        .join(identity(&json!(TARGET)));
    let plan = dir.join("plan.json");
    let release = dir.join("release");
    fs::create_dir(&guard)?;
    cli(dir, PLAN, Some("Another firmware operation"));
    assert!(!plan.exists());
    fs::remove_dir(&guard)?;
    cli(dir, PLAN, None);
    let pin = digest(&plan)?;
    fs::create_dir(&guard)?;
    cli(dir, MERGE, Some("Another firmware operation"));
    assert!(!release.exists());
    fs::remove_dir(&guard)?;
    cli(dir, PLAN, Some("Output must be new"));
    assert_eq!(digest(&plan)?, pin);
    for args in [PLAN, MERGE] {
        let mut changed = args.to_owned();
        *changed.last_mut().unwrap() = "app/unsafe";
        cli(dir, &changed, Some("belong under .codecraft"));
        assert!(!dir.join("app/unsafe").exists());
    }
    fs::create_dir(&release)?;
    fs::write(release.join("firmware.bin"), b"existing")?;
    cli(dir, MERGE, Some("Output must be new"));
    assert_eq!(fs::read(release.join("firmware.bin"))?, b"existing");
    assert!(!release.join("manifest.json").exists());
    Ok(())
}

#[test]
fn merge_rechecks_source_lock_receipt_attempt_and_all_binary_inputs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = &tmp.path().canonicalize()?;
    fixture(dir)?;
    let project = dir.join("app");
    let state = project.join(".codecraft");
    let row = state.join("lite-receipt.json");
    let receipt = read(&row)?;
    let plan = cli(dir, PLAN, None);
    let layout = &plan["plan"]["build"]["layout"];
    let reject = |message| {
        cli(dir, MERGE, Some(message));
        assert!(!dir.join("release").exists());
    };
    let mut corrupt = plan["plan"].clone();
    corrupt["build"]["backend"] = json!("full");
    write(&dir.join("plan.json"), &corrupt)?;
    reject("Invalid firmware plan");
    corrupt.as_object_mut().unwrap().remove("plan_sha256");
    corrupt["plan_sha256"] = json!(identity(&corrupt));
    write(&dir.join("plan.json"), &corrupt)?;
    reject("Build changed after planning");
    write(&dir.join("plan.json"), &plan["plan"])?;
    let attempt = state.join("build-attempt.json");
    let old_attempt = fs::read(&attempt)?;
    write(&attempt, &json!({"backend":"lite","pid":12,"time":"new"}))?;
    reject("Stale Lite build attempt");
    fs::write(&attempt, old_attempt)?;
    for key in [
        "lock_sha256",
        "source_digest",
        "manifest_sha256",
        "key",
        "bin",
    ] {
        let mut changed = receipt.clone();
        changed[key] = json!(hash(b"other"));
        write(&row, &changed)?;
        reject("Stale Lite build receipt");
    }
    write(&row, &json!({"status":"not_run"}))?;
    reject("No current passing Lite build receipt");
    write(&row, &receipt)?;
    for segment in layout["segments"].as_array().unwrap() {
        let path = project.join(s(&segment["path"])?);
        let mut bytes = fs::read(&path)?;
        bytes[0] ^= 1;
        fs::write(&path, &bytes)?;
        reject(if segment["role"] == "app" {
            "Lite application image differs"
        } else {
            "Lite package integrity failure"
        });
        bytes[0] ^= 1;
        fs::write(&path, &bytes)?;
    }
    let src = project.join(APP).join("main/main.c");
    let original = fs::read(&src)?;
    fs::write(&src, b"// changed source\n")?;
    reject("Source differs from lock");
    fs::write(&src, original)?;
    // Restoring the exact inputs permits a merge of the same plan.
    cli(dir, MERGE, None);
    Ok(())
}

fn seal(m: &mut J) {
    m.as_object_mut().unwrap().remove("manifest_sha256");
    m["manifest_sha256"] = json!(identity(m));
}

#[test]
fn offline_verification_checks_native_integrity_beyond_inventory_hashes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = &tmp.path().canonicalize()?;
    fixture(dir)?;
    cli(dir, PLAN, None);
    cli(dir, MERGE, None);
    // Demonstrate standalone verification without the project, SDK or cache.
    fs::rename(dir.join("app"), dir.join("moved"))?;
    cli(dir, VERIFY, None);
    let manifest = dir.join("release/manifest.json");
    let path = dir.join("release/firmware.bin");
    let pristine = read(&manifest)?;
    let original = fs::read(&path)?;
    let mut changed = pristine.clone();
    changed["device_verification"] = json!("passed");
    write(&manifest, &changed)?;
    cli(dir, VERIFY, Some("Lite release checksum mismatch"));
    seal(&mut changed);
    write(&manifest, &changed)?;
    cli(dir, VERIFY, Some("Lite release profile mismatch"));
    let mut changed = pristine.clone();
    changed["layout"]["flash_settings"]["flash_freq"] = json!("40m");
    seal(&mut changed);
    write(&manifest, &changed)?;
    cli(dir, VERIFY, Some("image header or flash settings"));
    write(&manifest, &pristine)?;
    fs::write(&path, &original[..original.len() - 1])?;
    cli(dir, VERIFY, Some("Image range mismatch"));
    // Corrupt each layer, updating every outer inventory value to isolate the
    // byte-level checks. The single_app fixture has three 32-byte entries.
    for (offset, reason) in [
        (32, "Invalid image checksum"),
        (4096, "Padding mismatch"),
        (32768 + 3 * 32 + 16, "Partition table MD5 mismatch"),
        (65536 + 80, "application descriptor"),
        (original.len() - 1, "Invalid image checksum"),
    ] {
        let mut bytes = original.clone();
        bytes[offset] ^= 1;
        let mut changed = pristine.clone();
        changed["image"]["sha256"] = json!(hash(&bytes));
        for (i, region) in pristine["regions"].as_array().unwrap().iter().enumerate() {
            let start = region["offset"].as_u64().unwrap() as usize;
            let end = start + region["size"].as_u64().unwrap() as usize;
            let pin = json!(hash(&bytes[start..end]));
            changed["regions"][i]["sha256"] = pin.clone();
            changed["layout"]["segments"][i]["sha256"] = pin;
        }
        seal(&mut changed);
        write(&manifest, &changed)?;
        fs::write(&path, &bytes)?;
        cli(dir, VERIFY, Some(reason));
    }
    fs::write(&path, original)?;
    let mut changed = pristine;
    changed["layout"]["metadata"][0]["sha256"] = json!(hash(b"moved"));
    seal(&mut changed);
    write(&manifest, &changed)?;
    cli(dir, VERIFY, Some("Invalid Lite factory metadata"));
    Ok(())
}
