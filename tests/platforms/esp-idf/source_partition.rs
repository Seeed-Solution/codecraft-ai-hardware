//! Source-side checks independent of a consumer ESP-IDF installation.
use super::partition;
use anyhow::Result;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;

pub(super) const CSV: &str = "# Name, Type, SubType, Offset, Size, Flags
nvs, data, nvs, 0x9000, 0x6000,
phy_init, data, phy, 0xf000, 0x1000,
factory, app, factory, 0x10000, 0x600000,";

pub(super) fn cfg() -> Value {
    json!({
        "PARTITION_TABLE_CUSTOM": true,
        "PARTITION_TABLE_CUSTOM_FILENAME": "partitions.csv",
        "PARTITION_TABLE_FILENAME": "partitions.csv",
        "PARTITION_TABLE_MD5": true,
        "PARTITION_TABLE_OFFSET": 0x8000,
        "BOOTLOADER_OFFSET_IN_FLASH": 0,
        "ESPTOOLPY_FLASHSIZE": "16MB"
    })
}

#[test]
fn source_csv_matches_idf_602_and_normalizes_supported_numeric_forms() -> Result<()> {
    let project = tempfile::tempdir()?;
    let path = project.path().join("partitions.csv");
    fs::write(&path, CSV)?;
    let layout = partition::generate(project.path(), &cfg())?;
    assert_eq!(layout.table_offset, 0x8000);
    assert_eq!(layout.app_offset, 0x10000);
    assert_eq!(layout.app_size, 6 << 20);
    assert_eq!(layout.flash_size, 16 << 20);
    assert_eq!(layout.table.len(), 0xc00);
    // IDF v6.0.2 components/partition_table/gen_esp32part.py on CSV above,
    // partition table offset 0x8000, MD5 enabled, flash size 16MB.
    assert_eq!(
        format!("{:x}", Sha256::digest(&layout.table)),
        "fabcbebf733457e9706b46544b2a1cb9672a8e1ce626f5dc7d7e6fb4738d5b0e"
    );
    let equivalent = CSV
        .replace("0x600000,", "6M")
        .replace("0x9000", "36864")
        .replace("0x6000", "24k")
        .replace('\n', "\r\n");
    fs::write(&path, format!("\u{feff}{equivalent}"))?;
    assert_eq!(
        layout.table,
        partition::generate(project.path(), &cfg())?.table
    );
    Ok(())
}

#[test]
fn source_csv_accepts_exact_capacity_and_derives_offsets_from_metadata() -> Result<()> {
    let project = tempfile::tempdir()?;
    let mut config = cfg();
    config["PARTITION_TABLE_OFFSET"] = json!(0x9000);
    let csv = CSV
        .replace("0x9000", "0xa000")
        .replace("0xf000", "0x10000")
        .replace("0x10000, 0x600000", "0x20000, 0xfe0000");
    fs::write(project.path().join("partitions.csv"), csv)?;
    let layout = partition::generate(project.path(), &config)?;
    assert_eq!(layout.table_offset, 0x9000);
    assert_eq!(layout.app_offset, 0x20000);
    assert_eq!(layout.app_offset + layout.app_size, layout.flash_size);
    Ok(())
}

#[test]
fn source_csv_rejects_unsupported_roles_flags_and_unsafe_ranges() -> Result<()> {
    let project = tempfile::tempdir()?;
    let path = project.path().join("partitions.csv");
    for (from, to) in [
        ("0x9000", "0x8000"),
        ("0x9000", "0x9001"),
        ("0x6000,", "0x2000,"),
        ("0x6000,", "0x7000,"),
        ("0x1000,", "0,"),
        ("0x10000", "0x11000"),
        ("0x600000", "0xff1000"),
        ("0x600000", "0xfffff000"),
        ("0x600000", "4096M"),
        ("0x600000", "0x600001"),
        ("0x600000", ""),
        ("0x600000", "$SIZE"),
        ("0x600000", "-1"),
        ("0x600000", "0x100000000"),
        ("0x600000", "0100000"),
        ("0x600000,", "0x600000, encrypted"),
        ("0x600000,", "0x600000,,readonly"),
        ("phy_init", "nvs"),
        ("data, phy", "data, ota"),
        ("app, factory", "app, ota_0"),
        ("app, factory", "data, factory"),
        ("factory, app", "# factory, app"),
        ("0x600000,", "6M,\nextra,data,nvs,0x610000,0x3000"),
    ] {
        fs::write(&path, CSV.replace(from, to))?;
        assert!(
            partition::generate(project.path(), &cfg()).is_err(),
            "accepted replacement {from} => {to}"
        );
    }
    Ok(())
}

#[test]
fn source_csv_rejects_conflicting_metadata_and_invalid_input_files() -> Result<()> {
    let project = tempfile::tempdir()?;
    let path = project.path().join("partitions.csv");
    assert!(partition::generate(project.path(), &cfg()).is_err());
    fs::write(&path, CSV)?;
    for (field, value) in [
        ("PARTITION_TABLE_CUSTOM", json!(false)),
        (
            "PARTITION_TABLE_CUSTOM_FILENAME",
            json!("../partitions.csv"),
        ),
        ("PARTITION_TABLE_FILENAME", json!("wrong.csv")),
        ("PARTITION_TABLE_SINGLE_APP", json!(true)),
        ("PARTITION_TABLE_TWO_OTA", json!(true)),
        ("PARTITION_TABLE_MD5", json!(false)),
        ("PARTITION_TABLE_OFFSET", json!(0x8001)),
        ("PARTITION_TABLE_OFFSET", json!(0xfffff000u32)),
        ("PARTITION_TABLE_OFFSET", json!(0x100000000u64)),
        ("BOOTLOADER_OFFSET_IN_FLASH", json!(0x8000)),
        ("ESPTOOLPY_FLASHSIZE", json!("4MB")),
        ("ESPTOOLPY_FLASHSIZE", json!("999999MB")),
    ] {
        let mut config = cfg();
        config[field] = value;
        assert!(
            partition::generate(project.path(), &config).is_err(),
            "accepted {field}"
        );
    }
    fs::write(&path, format!("#{}\n{CSV}", "a".repeat(65536)))?;
    assert!(partition::generate(project.path(), &cfg()).is_err());
    fs::write(&path, format!("# bad\0comment\n{CSV}"))?;
    assert!(partition::generate(project.path(), &cfg()).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&path)?;
        let other = project.path().join("other.csv");
        fs::write(&other, CSV)?;
        std::os::unix::fs::symlink(other, &path)?;
        assert!(partition::generate(project.path(), &cfg()).is_err());
    }
    Ok(())
}
