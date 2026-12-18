//! Offline ESP-IDF Lite partition checks for single-app, unencrypted builds.
//! Format and limits: ESP-IDF v6.0.2 components/partition_table/gen_esp32part.py,
//! PartitionDefinition.STRUCT_FORMAT, ALIGNMENT and PartitionTable.to_binary.
use anyhow::{ensure, Context, Result};
use md5::{Digest, Md5};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

const ENTRY: usize = 32;
const TABLE_LEN: usize = 0xc00;
const SECTOR: u64 = 0x1000;
const APP_ALIGNMENT: u64 = 0x10000;

#[derive(Serialize)]
struct Partition<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    kind: u8,
    subtype: u8,
    offset: u32,
    size: u32,
}

/// Require the native checksum for factory delivery. The package and image
/// SHA-256 checks are independent of this format-level corruption check.
pub fn parse(data: &[u8], table_offset: u64, capacity: u64) -> Result<Value> {
    let rows = checked(data, Some(true), table_offset, capacity)?;
    Ok(serde_json::to_value(rows)?)
}

/// Application replay follows the producer's PARTITION_TABLE_MD5 setting.
pub(super) fn replay_capacity(
    data: &[u8],
    verify_md5: Option<bool>,
    table_offset: u32,
    app_offset: u32,
    capacity: u32,
) -> Result<u32> {
    checked(data, verify_md5, table_offset.into(), capacity.into())?
        .into_iter()
        .find(|p| p.kind == 0 && p.offset == app_offset)
        .map(|p| p.size)
        .context("Application partition mismatch")
}

fn checked(
    data: &[u8],
    verify_md5: Option<bool>,
    table_offset: u64,
    capacity: u64,
) -> Result<Vec<Partition<'_>>> {
    ensure!(
        data.len() == TABLE_LEN && data.ends_with(&[0xff; ENTRY]),
        "Invalid partition table length or missing end marker"
    );
    ensure!(
        capacity <= 256 * 1024 * 1024
            && capacity % SECTOR == 0
            && table_offset > 0
            && table_offset < capacity
            && table_offset % SECTOR == 0,
        "Invalid partition table placement or flash capacity"
    );
    let mut end = table_offset + SECTOR;
    let mut partitions = Vec::new();
    let mut names = BTreeSet::new();
    let mut factory = false;
    for (index, row) in data.chunks_exact(ENTRY).enumerate() {
        let md5 = row.starts_with(&[0xeb, 0xeb]);
        if md5 || row == [0xff; ENTRY] {
            let start = index * ENTRY;
            ensure!(
                verify_md5.is_none_or(|enabled| enabled == md5)
                    && row[2..16] == [0xff; 14]
                    && data[start + ENTRY..].iter().all(|&b| b == 0xff),
                "Invalid partition table trailer"
            );
            if md5 {
                ensure!(
                    Md5::digest(&data[..start])[..] == row[16..],
                    "Partition table MD5 mismatch"
                );
            }
            break;
        }

        // gen_esp32part.py also supports OTA, explicit bootloader/table
        // records and flags. Lite captures only a single factory app layout.
        ensure!(
            row.starts_with(&[0xaa, 0x50]) && row[28..] == [0; 4],
            "Invalid partition magic or unsupported flags"
        );
        let name = std::str::from_utf8(&row[12..28])?.trim_end_matches('\0');
        ensure!(
            !name.trim().is_empty() && !name.chars().any(char::is_control) && names.insert(name),
            "Invalid or duplicate partition name"
        );
        let (kind, subtype) = (row[2], row[3]);
        let offset = u32::from_le_bytes(row[4..8].try_into()?);
        let size = u32::from_le_bytes(row[8..12].try_into()?);
        let start = u64::from(offset);
        ensure!(
            start >= end && start % SECTOR == 0 && size > 0,
            "Invalid or overlapping partition"
        );
        end = start + u64::from(size);
        ensure!(end <= capacity, "Partition exceeds configured flash");
        if kind == 0 {
            ensure!(
                !factory
                    && subtype == 0
                    && start % APP_ALIGNMENT == 0
                    && u64::from(size) % SECTOR == 0,
                "Invalid factory application partition"
            );
            factory = true;
        } else {
            // PartitionDefinition.verify enforces 3 sectors for writable NVS.
            ensure!(
                kind == 1
                    && !matches!(subtype, 0 | 0x90)
                    && (subtype != 2 || u64::from(size) >= 3 * SECTOR),
                "Unsupported or invalid data partition"
            );
        }
        partitions.push(Partition {
            name,
            kind,
            subtype,
            offset,
            size,
        });
    }
    ensure!(factory, "Missing factory partition");
    Ok(partitions)
}
