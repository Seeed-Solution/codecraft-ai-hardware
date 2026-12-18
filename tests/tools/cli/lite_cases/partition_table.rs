//! Host-only fixtures for the ESP-IDF v6.0.2 partition format.
//! Format source: components/partition_table/gen_esp32part.py.
use md5::{Digest, Md5};

pub fn row(kind: u8, subtype: u8, start: u32, size: u32, name: &str) -> [u8; 32] {
    let mut row = [0; 32];
    row[..4].copy_from_slice(&[0xaa, 0x50, kind, subtype]);
    row[4..8].copy_from_slice(&start.to_le_bytes());
    row[8..12].copy_from_slice(&size.to_le_bytes());
    row[12..12 + name.len()].copy_from_slice(name.as_bytes());
    row
}

// Seal even invalid layouts so a stale checksum cannot mask a parser bug.
pub fn seal(rows: &[[u8; 32]]) -> Vec<u8> {
    let mut bytes = rows.concat();
    let digest = Md5::digest(&bytes);
    bytes.extend([0xeb, 0xeb]);
    bytes.extend([0xff; 14]);
    bytes.extend(digest);
    bytes.resize(0xc00, 0xff);
    bytes
}

// ESP-IDF v6.0.2 components/partition_table/partitions_singleapp.csv.
pub fn single_app() -> Vec<u8> {
    seal(&[
        row(1, 2, 0x9000, 0x6000, "nvs"),
        row(1, 1, 0xf000, 0x1000, "phy_init"),
        row(0, 0, 0x10000, 0x100000, "factory"),
    ])
}
