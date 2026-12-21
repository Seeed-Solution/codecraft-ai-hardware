//! Local factory delivery for a source build. The signed record binds native
//! flash settings and a bootloader to a particular generated table digest.
//! The consumer regenerates that table and builds both images locally.
use super::super::super::{image as native, lite_partitions};
use super::super::{binary, convert};
use super::partition::{self, Layout};
use crate::util::{hash, identity, obj, read, s, safe, strings};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

const BOOT: &str = "image/bootloader.bin";
const ELF_LIMIT: u64 = 256 * 1024 * 1024;

fn load(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = crate::lite_bundle::regular(path)?;
    let size = file.metadata()?.len();
    ensure!(size > 0 && size <= limit, "Invalid image input length");
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == size, "Image input changed");
    Ok(bytes)
}

fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    File::create_new(path)?.write_all(bytes)?;
    ensure!(
        load(path, bytes.len() as u64)? == bytes,
        "Image readback mismatch"
    );
    Ok(())
}

/// Capture only the native imaging choices. The producer's application,
/// partition table, SDK paths and full Kconfig values stay out of the packs.
pub fn capture(project: &Path, build: &Path, sdk: &Path) -> Result<Value> {
    let description = read(&safe(build, "project_description.json")?)?;
    let name = s(&description["project_name"])?;
    let cfg = read(&safe(build, "config/sdkconfig.json")?)?;
    let flash = read(&safe(build, "flasher_args.json")?)?;
    ensure!(
        cfg["APP_REPRODUCIBLE_BUILD"] == true
            && description["app_elf"] == format!("{name}.elf")
            && description["app_bin"] == format!("{name}.bin")
            && Path::new(s(&description["project_path"])?).canonicalize()?
                == project.canonicalize()?,
        "Image capture requires a matching reproducible Full project"
    );
    let argv = binary::elf2image_args(build, name)?;
    let (params, _) = binary::custom_flash_inputs(&cfg, &flash, name, &argv)?;
    let table = partition::generate(project, &cfg)?;
    ensure!(
        load(&safe(build, binary::TABLE)?, table.table.len() as u64)? == table.table,
        "Generated CSV differs from Full partition table"
    );
    let elf = load(&safe(build, &format!("{name}.elf"))?, ELF_LIMIT)?;
    let mut bin = load(&safe(build, &format!("{name}.bin"))?, table.app_size.into())?;
    ensure!(
        convert::encode_source(&elf, name, &params)? == bin,
        "Source image encoder differs from native elf2image"
    );
    binary::verify_application(
        &mut bin,
        &elf,
        name,
        &params,
        table.app_offset,
        table.app_size,
    )?;
    let boot = load(&safe(build, binary::BOOT)?, table.table_offset.into())?;
    let mut settings = obj(&cfg)?.clone();
    settings.retain(|key, _| {
        [
            "SECURE_",
            "ESPTOOLPY_",
            "BOOTLOADER_",
            "PARTITION_TABLE_",
            "MMU_PAGE_",
            "ESP_REV_",
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
            || key == "IDF_TARGET"
    });
    let recipe = json!({
        "schema": 1, "producer":name, "config":settings, "flash":flash, "argv":argv,
        "table_sha256":hash(&table.table), "boot_sha256":hash(&boot)
    });
    checked_layout(project, &recipe)?;
    verify_boot(&recipe, &boot, &table)?;
    fs::create_dir(sdk.join("image"))?;
    create(&sdk.join(BOOT), &boot)?;
    Ok(recipe)
}

fn checked_layout(project: &Path, recipe: &Value) -> Result<(binary::ImageParams, Layout)> {
    ensure!(recipe["schema"] == 1, "Unexpected source image schema");
    let cfg = &recipe["config"];
    let (params, [boot, table, app]) = binary::custom_flash_inputs(
        cfg,
        &recipe["flash"],
        s(&recipe["producer"])?,
        &strings(&recipe["argv"])?,
    )?;
    let layout = partition::generate(project, cfg)?;
    // esptool 5 targets/esp32s3.py BOOTLOADER_FLASH_OFFSET. The actual
    // placement is taken from the captured native roles and checked above.
    ensure!(
        boot == 0
            && table == layout.table_offset
            && app == layout.app_offset
            && hash(&layout.table) == recipe["table_sha256"],
        "Custom partition layout differs from signed Full build"
    );
    Ok((params, layout))
}

pub fn preflight(project: &Path, recipe: &Value) -> Result<()> {
    checked_layout(project, recipe).map(|_| ())
}

fn verify_boot(recipe: &Value, boot: &[u8], layout: &Layout) -> Result<()> {
    ensure!(
        boot.len() <= layout.table_offset as usize && hash(boot) == recipe["boot_sha256"],
        "Bootloader changed or exceeds its reserved range"
    );
    binary::verify_factory_bin(
        boot,
        &recipe["flash"]["flash_settings"],
        layout.flash_size.into(),
        None,
        None,
    )
}

/// The caller publishes this private staging directory only after all checks
/// succeed. No generic Hub manifest is asserted for an arbitrary source app.
pub fn generate(
    project: &Path,
    name: &str,
    recipe: &Value,
    sdk: &Path,
    elf: &Path,
    output: &Path,
) -> Result<Value> {
    let (params, layout) = checked_layout(project, recipe)?;
    let boot = load(&safe(sdk, BOOT)?, layout.table_offset.into())?;
    verify_boot(recipe, &boot, &layout)?;
    let elf = load(elf, ELF_LIMIT)?;
    let mut app = convert::encode_source(&elf, name, &params)?;
    let image = binary::verify_application(
        &mut app,
        &elf,
        name,
        &params,
        layout.app_offset,
        layout.app_size,
    )?;
    let parts = lite_partitions::parse(
        &layout.table,
        layout.table_offset.into(),
        layout.flash_size.into(),
    )?;
    let base = recipe["config"]["BOOTLOADER_OFFSET_IN_FLASH"]
        .as_u64()
        .context("Missing bootloader offset")?;
    let inputs = [
        ("bootloader", base, boot.as_slice()),
        (
            "partition-table",
            layout.table_offset.into(),
            layout.table.as_slice(),
        ),
        ("app", layout.app_offset.into(), app.as_slice()),
    ];
    let segments: Vec<_> = inputs.iter().map(|(role, offset, bytes)| {
        json!({"role":role,"offset":offset,"size":bytes.len(),"sha256":hash(bytes)})
    }).collect();
    let end = u64::from(layout.app_offset) + app.len() as u64;
    let document = json!({
        "schema_version":1, "chip":recipe["config"]["IDF_TARGET"],
        "address_space":"flash", "purpose":"factory", "format":"bin", "fill":255,
        "base_address":base, "flash_capacity":layout.flash_size,
        "partition_table_offset":layout.table_offset,
        "flash_settings":recipe["flash"]["flash_settings"],
        "partitions":parts, "segments":segments,
        "write_range":{"start":base,"end":end}
    });
    native::validate(&document)?;
    let mut merged = Vec::with_capacity((end - base) as usize);
    for (_, offset, bytes) in inputs {
        merged.resize((offset - base) as usize, 0xff);
        merged.extend_from_slice(bytes);
    }
    ensure!(merged.len() as u64 == end - base, "Invalid merged size");
    let mut position = 0;
    for (_, offset, bytes) in inputs {
        let start = (offset - base) as usize;
        ensure!(
            merged[position..start].iter().all(|b| *b == 0xff)
                && &merged[start..start + bytes.len()] == bytes,
            "Invalid merged region or padding"
        );
        position = start + bytes.len();
    }
    let firmware = json!({
        "status":"passed", "file":"firmware.bin", "path":".",
        "manifest":"flash-manifest.json", "size":merged.len(), "sha256":hash(&merged),
        "write_range":document["write_range"]
    });
    let receipt = json!({
        "schema_version":1, "status":"passed", "backend":"lite", "project":name,
        "image_recipe_sha256":identity(recipe), "layout":document, "bin":"app.bin",
        "image":image, "firmware":firmware
    });
    fs::create_dir_all(output)?;
    ensure!(
        output.symlink_metadata()?.is_dir() && fs::read_dir(output)?.next().is_none(),
        "Expected an empty image staging directory"
    );
    let manifest = serde_json::to_vec_pretty(&receipt)?;
    create(&output.join("app.bin"), &app)?;
    create(&output.join("firmware.bin"), &merged)?;
    create(&output.join("flash-manifest.json"), &manifest)?;
    let sums = format!(
        "{}  app.bin\n{}  firmware.bin\n{}  flash-manifest.json\n",
        s(&image["sha256"])?,
        s(&firmware["sha256"])?,
        hash(&manifest)
    );
    create(&output.join("SHA256SUMS"), sums.as_bytes())?;
    Ok(receipt)
}
