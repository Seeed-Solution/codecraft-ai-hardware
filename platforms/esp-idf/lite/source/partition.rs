//! Produce the IDF partition table from a source-only custom factory layout.
//! The caller compares these bytes with Full at capture and with the signed
//! witness at replay. Placement comes from sdkconfig and the local CSV.
use anyhow::{ensure, Context, Result};
use md5::{Digest, Md5};
use serde_json::Value;
use std::{fs, io::Read, path::Path};

// ESP-IDF v6.0.2 components/partition_table/gen_esp32part.py, ALIGNMENT,
// PARTITION_TABLE_SIZE, MAX_PARTITION_LENGTH and NVS_RW_MIN_PARTITION_SIZE.
const SECTOR: u32 = 4096;
const APP_ALIGNMENT: u32 = 65536;
const TABLE_BYTES: usize = 0xc00;
const MAX_CSV_BYTES: u64 = 64 * 1024;
const CSV: &str = "partitions.csv";

#[derive(Debug)]
pub struct Layout {
    pub table: Vec<u8>,
    pub table_offset: u32,
    pub app_offset: u32,
    pub app_size: u32,
    pub flash_size: u32,
}

fn read_csv(project: &Path) -> Result<String> {
    let path = project.join(CSV);
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a regular {CSV}"
    );
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let input = options.open(path)?;
    ensure!(input.metadata()?.is_file(), "Invalid {CSV} input");
    let mut csv = String::new();
    input.take(MAX_CSV_BYTES + 1).read_to_string(&mut csv)?;
    ensure!(
        csv.len() <= MAX_CSV_BYTES as usize && !csv.contains('\0'),
        "Oversized or invalid {CSV}"
    );
    Ok(csv)
}

// Explicit offsets only. This subset of gen_esp32part.py parse_int excludes
// expansion, implicit bases and signed values, and checks suffix overflow.
fn number(value: &str) -> Result<u32> {
    let (digits, scale) = match value.strip_suffix(['K', 'k']) {
        Some(digits) => (digits, 1024),
        None => value
            .strip_suffix(['M', 'm'])
            .map_or((value, 1), |s| (s, 1 << 20)),
    };
    let n = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        ensure!(
            hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid hex value"
        );
        u32::from_str_radix(hex, 16)?
    } else {
        ensure!(
            digits.bytes().all(|b| b.is_ascii_digit())
                && (digits.len() == 1 || !digits.starts_with('0')),
            "Invalid decimal value"
        );
        digits.parse::<u32>()?
    };
    n.checked_mul(scale).context("Partition number overflow")
}

pub fn generate(project: &Path, cfg: &Value) -> Result<Layout> {
    ensure!(
        cfg["PARTITION_TABLE_CUSTOM"] == true
            && cfg["PARTITION_TABLE_CUSTOM_FILENAME"] == CSV
            && cfg["PARTITION_TABLE_FILENAME"] == CSV
            && cfg["PARTITION_TABLE_MD5"] == true
            && [
                "PARTITION_TABLE_SINGLE_APP",
                "PARTITION_TABLE_SINGLE_APP_LARGE",
                "PARTITION_TABLE_TWO_OTA",
                "PARTITION_TABLE_TWO_OTA_LARGE"
            ]
            .iter()
            .all(|key| cfg.get(key).is_none_or(|v| v == false)),
        "Expected a custom factory {CSV} with MD5"
    );
    let offset = |key: &str| -> Result<u32> {
        cfg[key]
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .with_context(|| format!("Invalid {key}"))
    };
    let table_offset = offset("PARTITION_TABLE_OFFSET")?;
    let boot = offset("BOOTLOADER_OFFSET_IN_FLASH")?;
    let flash_mb = cfg["ESPTOOLPY_FLASHSIZE"]
        .as_str()
        .and_then(|s| s.strip_suffix("MB"))
        .context("Missing configured flash size")?
        .parse::<u32>()?;
    ensure!(
        flash_mb.is_power_of_two()
            && flash_mb <= 128
            && boot < table_offset
            && boot % SECTOR == 0
            && table_offset % SECTOR == 0,
        "Invalid bootloader, partition table or flash configuration"
    );
    let flash_size = flash_mb << 20;
    let mut end = table_offset
        .checked_add(SECTOR)
        .context("Partition table overflow")?;
    let csv = read_csv(project).context("Read custom partitions.csv")?;
    let mut rows = csv
        .strip_prefix('\u{feff}')
        .unwrap_or(&csv)
        .lines()
        .enumerate()
        .map(|(i, s)| (i + 1, s.trim()))
        .filter(|(_, s)| !s.is_empty() && !s.starts_with('#'));
    let mut table = Vec::with_capacity(TABLE_BYTES);
    let mut app = None;
    // IDF v6.0.2 gen_esp32part.py TYPES, SUBTYPES and PartitionDefinition
    // STRUCT_FORMAT. Only these roles, in order, with no partition flags.
    for (name, kind, subtype, type_id, subtype_id) in [
        ("nvs", "data", "nvs", 1, 2),
        ("phy_init", "data", "phy", 1, 1),
        ("factory", "app", "factory", 0, 0),
    ] {
        let (line, row) = rows
            .next()
            .with_context(|| format!("Missing {name} in {CSV}"))?;
        let mut fields = row.split(',').map(str::trim);
        ensure!(
            fields.next() == Some(name)
                && fields.next() == Some(kind)
                && fields.next() == Some(subtype),
            "{CSV}:{line} expected {name}, {kind}, {subtype}"
        );
        let start = number(fields.next().unwrap_or_default())
            .with_context(|| format!("{CSV}:{line} invalid offset"))?;
        let size = number(fields.next().unwrap_or_default())
            .with_context(|| format!("{CSV}:{line} invalid size"))?;
        ensure!(
            fields.next().unwrap_or_default().is_empty() && fields.next().is_none(),
            "{CSV}:{line} unsupported flags or extra columns"
        );
        ensure!(
            start >= end && start % SECTOR == 0 && size > 0 && size % SECTOR == 0,
            "{CSV}:{line} overlapping, misaligned or empty partition"
        );
        end = start.checked_add(size).context("Partition end overflow")?;
        ensure!(end <= flash_size, "{CSV}:{line} partition exceeds flash");
        match name {
            "nvs" => ensure!(size >= 3 * SECTOR, "Writable NVS requires three sectors"),
            "phy_init" => ensure!(size == SECTOR, "Expected one PHY sector"),
            _ => {
                ensure!(start % APP_ALIGNMENT == 0, "Invalid app alignment");
                app = Some((start, size));
            }
        }
        let mut entry = [0u8; 32];
        entry[..4].copy_from_slice(&[0xaa, 0x50, type_id, subtype_id]);
        entry[4..8].copy_from_slice(&start.to_le_bytes());
        entry[8..12].copy_from_slice(&size.to_le_bytes());
        entry[12..12 + name.len()].copy_from_slice(name.as_bytes());
        table.extend_from_slice(&entry);
    }
    ensure!(rows.next().is_none(), "Extra partition after factory");
    let (app_offset, app_size) = app.context("Missing factory slot")?;
    // IDF PartitionTable.to_binary uses MD5 over entries only, followed by
    // erased flash bytes. The signed catalog separately authenticates SHA-256.
    let checksum = Md5::digest(&table);
    table.extend_from_slice(&[0xeb, 0xeb]);
    table.extend_from_slice(&[0xff; 14]);
    table.extend_from_slice(&checksum);
    table.resize(TABLE_BYTES, 0xff);
    Ok(Layout {
        table,
        table_offset,
        app_offset,
        app_size,
        flash_size,
    })
}
