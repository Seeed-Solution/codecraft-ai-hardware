//! Exercise the partition and native image contract before any SDK is fetched.
use super::{image, partition, source_partition};
use anyhow::Result;
use codecraft::util::hash;
use serde_json::{json, Value};
use std::{fs, path::Path};

// The native manifest and command match ESP-IDF v6.0.2
// components/esptool_py/{flasher_args.json.in,project_include.cmake}.
// "neutral" names the public producer. Consumer project names are independent.
fn recipe(root: &Path) -> Result<Value> {
    fs::write(root.join("partitions.csv"), source_partition::CSV)?;
    let mut cfg = source_partition::cfg();
    cfg.as_object_mut().unwrap().extend(
        json!({
            "IDF_TARGET":"esp32s3","PARTITION_TABLE_SINGLE_APP":false,
            "MMU_PAGE_SIZE":65536,"ESP_REV_MIN_FULL":0,"ESP_REV_MAX_FULL":99,
            "SECURE_BOOT":false,"SECURE_FLASH_ENC_ENABLED":false,
            "SECURE_SIGNED_APPS_NO_SECURE_BOOT":false,
            "ESPTOOLPY_FLASHMODE":"dio","ESPTOOLPY_FLASHFREQ":"80m",
            "ESPTOOLPY_FLASHMODE_DIO":true,"ESPTOOLPY_FLASHSIZE_16MB":true,
            "ESPTOOLPY_FLASHFREQ_80M":true
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let table = partition::generate(root, &cfg)?;
    let argv = "-m esptool --chip esp32s3 elf2image --flash-mode dio --flash-freq 80m \
        --flash-size 16MB --elf-sha256-offset 0xb0 --flash-mmu-page-size 64KB \
        --min-rev-full 0 --max-rev-full 99 -o {BUILD}/neutral.bin {BUILD}/neutral.elf";
    Ok(json!({
        "schema":1, "producer":"neutral", "config":cfg, "table_sha256":hash(&table.table),
        "argv":argv.split_whitespace().collect::<Vec<_>>(),
        "flash":{
            "extra_esptool_args":{"chip":"esp32s3"},
            "flash_settings":{"flash_mode":"dio","flash_size":"16MB","flash_freq":"80m"},
            "write_flash_args":["--flash-mode","dio","--flash-size","16MB","--flash-freq","80m"],
            "flash_files":{"0x0":"bootloader/bootloader.bin","0x8000":"partition_table/partition-table.bin","0x10000":"neutral.bin"},
            "bootloader":{"offset":"0x0","file":"bootloader/bootloader.bin","encrypted":false},
            "partition-table":{"offset":"0x8000","file":"partition_table/partition-table.bin","encrypted":false},
            "app":{"offset":"0x10000","file":"neutral.bin","encrypted":false}
        }
    }))
}

#[test]
fn source_image_rejects_changed_layout_before_package_fetch() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let witness = recipe(root)?;
    image::preflight(root, &witness)?;
    let csv = root.join("partitions.csv");
    fs::write(&csv, source_partition::CSV.replace("0x600000", "6M"))?;
    image::preflight(root, &witness)?;
    // This is still valid CSV, but differs from the producer's approved layout.
    fs::write(&csv, source_partition::CSV.replace("0x600000", "7M"))?;
    partition::generate(root, &witness["config"])?;
    assert!(image::preflight(root, &witness).is_err());
    Ok(())
}

#[test]
fn source_image_requires_exact_signed_flash_roles_and_elf_conversion() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let witness = recipe(root)?;
    image::preflight(root, &witness)?;
    for (key, changed) in [
        ("/schema", json!(2)),
        ("/config/SECURE_BOOT", json!(true)),
        ("/config/SECURE_FLASH_ENC_ENABLED", json!(true)),
        ("/config/PARTITION_TABLE_SINGLE_APP", json!(true)),
        ("/config/PARTITION_TABLE_CUSTOM", json!(false)),
        ("/config/MMU_PAGE_SIZE", json!(32768)),
        ("/config/PARTITION_TABLE_MD5", json!(false)),
        ("/config/ESP_REV_MIN_FULL", json!(3)),
        ("/flash/extra_esptool_args/chip", json!("esp32")),
        ("/flash/flash_settings/flash_size", json!("8MB")),
        ("/flash/app/encrypted", json!("true")),
        ("/flash/bootloader/offset", json!("0x1000")),
        ("/flash/app/file", json!("foreign.bin")),
        ("/flash/flash_files/0x8000", json!("replacement.bin")),
        ("/argv/4", json!("run")),
        ("/producer", json!("other")),
        ("/table_sha256", json!("bad")),
    ] {
        let mut altered = witness.clone();
        *altered.pointer_mut(key).unwrap() = changed;
        assert!(image::preflight(root, &altered).is_err(), "{key}");
    }
    Ok(())
}
