//! Narrow ESP32-S3 single-factory-app image codec. The SDK carries immutable
//! flash inputs. Only the application comes from the current Lite build.
use super::super::{config_schema, lite, lite::binary, lite_partitions};
use super::{check_config, flash_capacity, record, validate};
use crate::util::*;
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

const ROLES: [&str; 3] = ["bootloader", "partition-table", "app"];
const CODEC: &str = "esp32s3-v1";

fn checked(root: &Path, r: &J) -> Result<Vec<u8>> {
    let path = safe(root, s(&r["path"])?)?;
    let size = r["size"].as_u64().context("Missing flash input size")?;
    let mut data = vec![];
    crate::lite_bundle::regular(&path)?
        .take(size + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == size && hash(&data) == r["sha256"],
        "Lite flash input changed"
    );
    Ok(data)
}

pub fn layout(root: &Path, t: &J, device: &J, package: &Path, receipt: &J) -> Result<J> {
    let pin = s(&receipt["manifest_sha256"])?;
    let sdk = lite::pinned(package, pin)?;
    let ex = s(&receipt["example"])?;
    ensure!(
        t["toolchain"]["target"] == "esp32s3"
            && t["firmware"]["security"] == "unsigned-unencrypted"
            && t["firmware"]["purpose"] == "factory"
            && t["id"] == receipt["target"]
            && ["target", "example", "variant"]
                .iter()
                .all(|&k| sdk[k] == receipt[k]),
        "Lite factory profile mismatch"
    );
    let build = package.join("build");
    let sdk_input = |file: &str| -> Result<J> {
        let r = record(root, &build.join(file))?;
        let expected = &sdk["tree"][format!("build/{file}")];
        ensure!(
            r["size"] == expected["bytes"] && r["sha256"] == expected["sha256"],
            "Lite SDK flash input changed: {file}"
        );
        Ok(r)
    };
    let manifest = record(root, &package.join("manifest.json"))?;
    ensure!(manifest["sha256"] == pin, "Lite factory manifest changed");
    let flash = sdk_input("flasher_args.json")?;
    let config = sdk_input("config/sdkconfig.json")?;
    let meta = parse(std::str::from_utf8(&checked(root, &flash)?)?)?;
    let settings = &meta["flash_settings"];
    let (capacity, physical) = flash_capacity(settings, device)?;
    let cfg = parse(std::str::from_utf8(&checked(root, &config)?)?)?;
    ensure!(
        cfg["PARTITION_TABLE_MD5"] == true,
        "Lite factory requires partition MD5"
    );
    let (_, offsets) =
        binary::flash_inputs(&cfg, &meta, ex, Some(&strings(&sdk["recipe"]["image"])?))?;
    let mut segments = [
        sdk_input(binary::BOOT)?,
        sdk_input(binary::TABLE)?,
        record(root, Path::new(s(&receipt["bin"])?))?,
    ];
    for ((seg, role), offset) in segments.iter_mut().zip(ROLES).zip(offsets) {
        seg["offset"] = json!(offset);
        seg["role"] = json!(role);
    }
    let boot = &segments[0];
    let table = &segments[1];
    let app = &segments[2];
    let table_at = table["offset"]
        .as_u64()
        .context("Missing partition table offset")?;
    let parts = lite_partitions::parse(&checked(root, table)?, table_at, capacity)?;
    let app_partition = arr(&parts)?
        .iter()
        .find(|p| p["type"] == 0)
        .context("Missing factory partition")?;
    let image = &receipt["image"];
    ensure!(
        app["size"] == image["size"]
            && app["sha256"] == image["sha256"]
            && app["offset"] == image["partition_offset"]
            && app_partition["size"] == image["partition_size"],
        "Lite application receipt mismatch"
    );
    let app_bytes = checked(root, app)?;
    binary::verify_factory_bin(&app_bytes, settings, capacity, Some(ex), Some(image))?;
    check_config(root, t, ex, &app_bytes)?;
    binary::verify_factory_bin(&checked(root, boot)?, settings, capacity, None, None)?;
    let end = app["offset"]
        .as_u64()
        .context("Missing app offset")?
        .checked_add(app_bytes.len() as u64)
        .context("App offset overflow")?;
    let document = json!({
        "schema_version":1, "chip":"esp32s3", "address_space":"flash",
        "format":"bin", "purpose":"factory", "base_address":boot["offset"],
        "flash_capacity":capacity, "partition_table_offset":table_at,
        "flash_settings":settings, "physical_flash":physical, "fill":255,
        "segments":segments, "partitions":parts, "metadata":[manifest, flash, config],
        "tools":{"backend":"lite", "codec":CODEC, "manifest_sha256":pin,
            "target":receipt["target"], "example":ex, "variant":receipt["variant"]},
        "write_range":{"start":boot["offset"],"end":end}
    });
    validate(&document)?;
    profile(&document)?;
    Ok(document)
}

// Call only after common validation of offsets, sizes, partition fit and range.
fn profile(d: &J) -> Result<()> {
    let physical = &d["physical_flash"];
    let capacity = d["flash_capacity"]
        .as_u64()
        .context("Missing flash capacity")?;
    let metadata = arr(&d["metadata"])?;
    ensure!(
        metadata.len() == 3
            && metadata[0]["sha256"] == d["tools"]["manifest_sha256"]
            && [
                "manifest.json",
                "build/flasher_args.json",
                "build/config/sdkconfig.json"
            ]
            .iter()
            .zip(metadata)
            .all(|(name, r)| r["path"]
                .as_str()
                .is_some_and(|p| Path::new(p).ends_with(name))
                && r["size"].as_u64().is_some_and(|n| n > 0)
                && r["sha256"]
                    .as_str()
                    .is_some_and(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))),
        "Invalid Lite factory metadata"
    );
    // esptool 5.3.1 targets/esp32s3.py BOOTLOADER_FLASH_OFFSET.
    ensure!(
        d["chip"] == "esp32s3"
            && d["base_address"] == 0
            && d["tools"]["backend"] == "lite"
            && d["tools"]["codec"] == CODEC
            && (physical["status"] == "unknown"
                || physical["bytes"].as_u64().is_some_and(|n| n >= capacity))
            && arr(&d["segments"])?
                .iter()
                .map(|seg| seg["role"].as_str())
                .eq(ROLES.map(Some)),
        "Invalid Lite factory layout"
    );
    Ok(())
}

pub(super) fn validate_region(d: &J, seg: &J, data: &[u8]) -> Result<()> {
    let capacity = d["flash_capacity"]
        .as_u64()
        .context("Missing flash capacity")?;
    if seg["role"] == "partition-table" {
        let offset = d["partition_table_offset"]
            .as_u64()
            .context("Missing table offset")?;
        ensure!(
            lite_partitions::parse(data, offset, capacity)? == d["partitions"],
            "Lite partition mismatch"
        );
    } else {
        let app = if seg["role"] == "app" {
            Some(s(&d["tools"]["example"])?)
        } else {
            None
        };
        binary::verify_factory_bin(data, &d["flash_settings"], capacity, app, None)?;
    }
    Ok(())
}

pub(super) fn merge(root: &Path, layout: &J, stage: &Path) -> Result<J> {
    profile(layout)?;
    let mut bytes = vec![];
    let mut regions = vec![];
    let mut result = object();
    for seg in arr(&layout["segments"])? {
        let data = checked(root, seg)?;
        validate_region(layout, seg, &data)?;
        if seg["role"] == "app" {
            result = config_schema::from_image(&data)?
                .context("Application configuration missing from release")?;
        }
        // The pinned bootloader must already have the requested header and
        // digest. No implicit esptool parameter rewrite is needed or allowed.
        bytes.resize(
            seg["offset"].as_u64().context("Missing offset")? as usize,
            0xff,
        );
        bytes.extend_from_slice(&data);
        regions.push(json!({"offset":seg["offset"], "role":seg["role"], "size":seg["size"], "sha256":seg["sha256"]}));
    }
    result["regions"] = json!(regions);
    result["image"] = json!({"file":"firmware.bin", "size":bytes.len(), "sha256":hash(&bytes)});
    File::create_new(stage.join("firmware.bin"))?.write_all(&bytes)?;
    Ok(result)
}

pub(super) fn verify(manifest: &J) -> Result<()> {
    let d = &manifest["layout"];
    profile(d)?;
    let tools = &d["tools"];
    ensure!(
        ["backend", "target", "example", "variant"]
            .iter()
            .all(|&key| tools[key] == manifest[key])
            && tools["manifest_sha256"] == manifest["source"]["sdk_manifest_sha256"],
        "Lite release tools mismatch"
    );
    Ok(())
}
