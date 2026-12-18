//! ESP32-S3 application image contract. The producer's full build receipt has
//! already verified the bootloader and partition table (including its MD5)
//! through image.rs. Only immutable inputs cross into the replay directory.
use super::convert;
use crate::util::{hash, obj, read, s, safe};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

pub(crate) const TABLE: &str = "partition_table/partition-table.bin";
pub(crate) const BOOT: &str = "bootloader/bootloader.bin";

// Generated Kconfig choices and their derived strings must agree. In
// particular, the derived "dio" string alone cannot distinguish QIO and QOUT.
fn choice<'a>(cfg: &'a Value, prefix: &str) -> Result<&'a str> {
    let mut selected = None;
    for (key, value) in obj(cfg)? {
        if let Some(option) = key.strip_prefix(prefix) {
            if value.as_bool().context("Invalid sdkconfig choice")? {
                ensure!(selected.is_none(), "Conflicting {prefix} choices");
                selected = Some(option);
            }
        }
    }
    selected.with_context(|| format!("Missing {prefix} choice"))
}

pub(crate) struct ImageParams {
    header: [u8; 2],
    flash_bytes: u32,
}

impl ImageParams {
    // ESP-IDF v6.0.2 components/bootloader_support/include/esp_app_format.h,
    // esp_image_header_t bytes 8..24. ESP32-S3, revisions 0..99, digest appended.
    pub(super) const EXTENDED_HEADER: [u8; 16] =
        [0xee, 0, 0, 0, 9, 0, 0, 0, 0, 99, 0, 0, 0, 0, 0, 1];

    pub(super) fn header(&self) -> [u8; 2] {
        self.header
    }

    fn matches(&self, image: &[u8]) -> bool {
        image.len() >= 24
            && image[0] == 0xe9
            && (1..=16).contains(&image[1])
            && image[2..4] == self.header()
            && image[8..24] == Self::EXTENDED_HEADER
    }

    fn from_build(cfg: &Value, flash: &Value, name: &str, argv: Option<&[String]>) -> Result<Self> {
        // ESP-IDF v6.0.2 components/esptool_py/Kconfig.projbuild and
        // components/spi_flash/esp32s3/Kconfig.flash_freq. The bootloader
        // switches to quad mode after ROM boot, so QIO also emits DIO.
        let mode = match choice(cfg, "ESPTOOLPY_FLASHMODE_")? {
            "DIO" | "QIO" => "dio",
            _ => bail!("Unsupported ESP32-S3 flash mode"),
        };
        let size = choice(cfg, "ESPTOOLPY_FLASHSIZE_")?;
        let freq = choice(cfg, "ESPTOOLPY_FLASHFREQ_")?;
        ensure!(freq.ends_with('M'), "Unsupported ESP32-S3 flash frequency");
        let freq = freq.to_ascii_lowercase();
        // ESP-IDF v6.0.2 components/esptool_py/flasher_args.json.in and
        // project_include.cmake, __esptool_py_setup_esptool_py_args.
        ensure!(
            cfg["ESPTOOLPY_FLASHMODE"] == mode
                && cfg["ESPTOOLPY_FLASHSIZE"] == size
                && cfg["ESPTOOLPY_FLASHFREQ"] == freq
                && flash["flash_settings"]
                    == json!({"flash_mode":mode,"flash_size":size,"flash_freq":freq})
                && flash["write_flash_args"]
                    == json!([
                        "--flash-mode",
                        mode,
                        "--flash-size",
                        size,
                        "--flash-freq",
                        freq
                    ]),
            "Inconsistent native flash settings"
        );
        if let Some(argv) = argv {
            let expected = format!(
                "-m esptool --chip esp32s3 elf2image --flash-mode {mode} --flash-freq {freq} \
                 --flash-size {size} --elf-sha256-offset 0xb0 --flash-mmu-page-size 64KB \
                 --min-rev-full 0 --max-rev-full 99 -o {{BUILD}}/{name}.bin {{BUILD}}/{name}.elf"
            );
            ensure!(
                argv.iter()
                    .map(String::as_str)
                    .eq(expected.split_whitespace()),
                "Unsupported elf2image recipe"
            );
        }
        Self::from_settings(&flash["flash_settings"])
    }

    fn from_settings(settings: &Value) -> Result<Self> {
        ensure!(
            settings["flash_mode"] == "dio" && obj(settings)?.len() == 3,
            "Unsupported ESP32-S3 flash settings"
        );
        // esptool 5.3.1 targets/esp32s3.py inherits FLASH_SIZES and
        // FLASH_FREQUENCY from targets/esp32.py. cmds.py FLASH_MODES maps
        // DIO to 2. The size nibble is log2(capacity in MiB).
        let size = s(&settings["flash_size"])?;
        let exponent = match size {
            "8MB" => 3,
            "16MB" => 4,
            "32MB" => 5,
            _ => bail!("Unsupported ESP32-S3 flash size"),
        };
        let speed = match s(&settings["flash_freq"])? {
            "80m" => 0xf,
            "40m" => 0,
            "20m" => 2,
            _ => bail!("Unsupported ESP32-S3 flash frequency"),
        };
        Ok(Self {
            header: [2, (exponent << 4) | speed],
            flash_bytes: (1024 * 1024) << exponent,
        })
    }
}

pub(super) fn check_name(name: &str) -> Result<()> {
    ensure!(
        (1..32).contains(&name.len())
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "Invalid ESP-IDF application name"
    );
    Ok(())
}

pub(super) fn elf2image_args(build: &Path, name: &str) -> Result<Vec<String>> {
    check_name(name)?;
    let ninja = fs::read_to_string(safe(build, "build.ninja")?)?;
    // Never pass a Ninja shell command to the consumer. Capture only the
    // argument list between the Python interpreter and CMake's post-step.
    let mut commands = ninja
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("COMMAND = "))
        .flat_map(|line| line.split(" && "))
        .filter_map(|part| part.split_once(" -m esptool ").map(|(_, args)| args))
        .filter(|args| args.contains(" elf2image "));
    let args = commands.next().context("Missing elf2image command")?;
    ensure!(commands.next().is_none(), "Ambiguous elf2image command");
    #[cfg(windows)]
    let args = &args.replace('\\', "/");
    let mut argv =
        shlex::split(&format!("-m esptool {args}")).context("Malformed elf2image recipe")?;
    for (arg, ext) in argv.iter_mut().rev().zip(["elf", "bin"]) {
        let expected = build.join(format!("{name}.{ext}"));
        ensure!(
            Path::new(arg).canonicalize()? == expected.canonicalize()?,
            "Unexpected elf2image path"
        );
        *arg = format!("{{BUILD}}/{name}.{ext}");
    }
    Ok(argv)
}

pub fn stage(build: &Path, dest: &Path, name: &str) -> Result<Vec<String>> {
    let argv = elf2image_args(build, name)?;
    verify_image(build, name, Some(&argv))?;
    for input in ["flasher_args.json", "config/sdkconfig.json", TABLE, BOOT] {
        let from = safe(build, input)?;
        ensure!(!from.is_symlink(), "Symlinked flash input");
        let to = dest.join("build").join(input);
        fs::create_dir_all(to.parent().context("Missing output directory")?)?;
        fs::copy(from, to)?;
    }
    Ok(argv)
}

fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .context("Truncated image field")?
            .try_into()?,
    ))
}

/// Bind the captured command to the immutable native inputs before replay.
/// The converter must fit the resulting image into the factory partition.
pub(super) fn check_build(build: &Path, name: &str, argv: &[String]) -> Result<(ImageParams, u32)> {
    let (params, _, capacity) = app_partition(build, name, Some(argv))?;
    Ok((params, capacity))
}

/// Bind the generated SDK settings to the command and the three image offsets.
/// Factory planning uses the exact same checks on its hash-verified buffers.
pub(crate) fn flash_inputs(
    cfg: &Value,
    flash: &Value,
    name: &str,
    argv: Option<&[String]>,
) -> Result<(ImageParams, [u32; 3])> {
    ensure!(
        cfg["PARTITION_TABLE_SINGLE_APP"] == true
            && cfg.get("PARTITION_TABLE_CUSTOM").is_none_or(|v| v == false),
        "Expected unsigned, unencrypted ESP32-S3 single app"
    );
    flash_roles(cfg, flash, name, argv)
}

/// Source-only callers separately regenerate the custom CSV and require an
/// exact match with the producer's single-factory table. Stock captures
/// still require the built-in SINGLE_APP choice above.
pub(super) fn custom_flash_inputs(
    cfg: &Value,
    flash: &Value,
    name: &str,
    argv: &[String],
) -> Result<(ImageParams, [u32; 3])> {
    ensure!(
        cfg["PARTITION_TABLE_SINGLE_APP"] == false
            && cfg["PARTITION_TABLE_CUSTOM"] == true
            && cfg["PARTITION_TABLE_MD5"] == true,
        "Expected a custom partition table with MD5"
    );
    flash_roles(cfg, flash, name, Some(argv))
}

fn flash_roles(
    cfg: &Value,
    flash: &Value,
    name: &str,
    argv: Option<&[String]>,
) -> Result<(ImageParams, [u32; 3])> {
    check_name(name)?;
    ensure!(
        flash["extra_esptool_args"]["chip"] == "esp32s3"
            && cfg["IDF_TARGET"] == "esp32s3"
            && cfg["MMU_PAGE_SIZE"] == 65536
            && cfg.get("MMU_PAGE_MODE").is_none_or(|v| v == "64KB")
            && cfg["ESP_REV_MIN_FULL"] == 0
            && cfg["ESP_REV_MAX_FULL"] == 99
            && cfg["SECURE_BOOT"] == false
            && cfg["SECURE_FLASH_ENC_ENABLED"] == false
            && cfg["SECURE_SIGNED_APPS_NO_SECURE_BOOT"] == false,
        "Expected unsigned, unencrypted ESP32-S3 single app"
    );
    for flag in [
        "SECURE_SIGNED_ON_BOOT_NO_SECURE_BOOT",
        "SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT",
        "SECURE_SIGNED_APPS_RSA_SCHEME",
        "SECURE_SIGNED_APPS_ECDSA_SCHEME",
        "SECURE_SIGNED_APPS_ECDSA_V2_SCHEME",
        "SECURE_BOOT_V2_ENABLED",
        "ESPTOOLPY_HEADER_FLASHSIZE_UPDATE",
        "ESPTOOLPY_OCT_FLASH",
        "BOOTLOADER_FLASH_DC_AWARE",
        "PARTITION_TABLE_SINGLE_APP_LARGE",
        "PARTITION_TABLE_TWO_OTA",
        "PARTITION_TABLE_TWO_OTA_LARGE",
    ] {
        ensure!(
            cfg.get(flag).is_none_or(|v| v == false),
            "Unsupported sdkconfig flag: {flag}"
        );
    }
    let params = ImageParams::from_build(cfg, flash, name, argv)?;
    ensure!(
        obj(&flash["flash_files"])?.len() == 3,
        "Unexpected flash inputs"
    );
    let address = |role: &str, file: &str| -> Result<u32> {
        let entry = &flash[role];
        let offset = s(&entry["offset"])?;
        ensure!(
            entry["file"] == file
                && flash["flash_files"][offset] == file
                && (entry["encrypted"] == false || entry["encrypted"] == "false"),
            "Flash role mismatch: {role}"
        );
        Ok(u32::from_str_radix(
            offset.strip_prefix("0x").context("Missing flash offset")?,
            16,
        )?)
    };
    let offset = address("app", &format!("{name}.bin"))?;
    let table_at = address("partition-table", TABLE)?;
    let boot_at = address("bootloader", BOOT)?;
    ensure!(
        cfg["BOOTLOADER_OFFSET_IN_FLASH"] == boot_at
            && cfg["PARTITION_TABLE_OFFSET"] == table_at
            && boot_at % 4096 == 0
            && table_at % 4096 == 0,
        "Invalid bootloader or partition table placement"
    );
    Ok((params, [boot_at, table_at, offset]))
}

fn app_partition(
    build: &Path,
    name: &str,
    argv: Option<&[String]>,
) -> Result<(ImageParams, u32, u32)> {
    let input = |file: &str| -> Result<_> {
        let path = safe(build, file)?;
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Invalid flash input: {file}"
        );
        Ok(path)
    };
    let flash = read(&input("flasher_args.json")?)?;
    let cfg = read(&input("config/sdkconfig.json")?)?;
    let (params, [boot_at, table_at, offset]) = flash_inputs(&cfg, &flash, name, argv)?;
    let mut boot = fs::File::open(input(BOOT)?)?;
    let mut header = [0; 24];
    boot.read_exact(&mut header)?;
    ensure!(
        boot.metadata()?.len() <= u64::from(table_at.saturating_sub(boot_at))
            && params.matches(&header),
        "Invalid bootloader header or partition table placement"
    );

    let mut table = [0; 0xc00];
    let mut file = fs::File::open(input(TABLE)?)?;
    ensure!(
        file.metadata()?.len() == table.len() as u64,
        "Invalid partition table length"
    );
    file.read_exact(&mut table)?;
    let capacity = super::super::lite_partitions::replay_capacity(
        &table,
        cfg.get("PARTITION_TABLE_MD5")
            .map(|v| v.as_bool().context("Invalid partition MD5 flag"))
            .transpose()?,
        table_at,
        offset,
        params.flash_bytes,
    )?;
    Ok((params, offset, capacity))
}

/// Check the application in a fresh attempt directory, independently of
/// whether it was produced by esptool or the restricted native converter.
pub fn verify(build: &Path, name: &str) -> Result<Value> {
    verify_image(build, name, None)
}

fn verify_image(build: &Path, name: &str, capture: Option<&[String]>) -> Result<Value> {
    let (params, offset, capacity) = app_partition(build, name, capture)?;
    let load = |ext: &str, limit: u64| -> Result<Vec<u8>> {
        let path = safe(build, &format!("{name}.{ext}"))?;
        ensure!(
            !path.is_symlink() && path.is_file() && path.metadata()?.len() <= limit,
            "Invalid or oversized application {ext}"
        );
        Ok(fs::read(path)?)
    };
    let mut bin = load("bin", capacity.into())?;
    let elf = load("elf", 256 * 1024 * 1024)?;
    // At capture, compare the encoder against precisely the same bytes used
    // for independent verification. Never stage a merely plausible recipe.
    if capture.is_some() {
        ensure!(
            convert::encode(&elf, name, &params)? == bin,
            "Offline encoder differs from the producer image"
        );
    }
    verify_application(&mut bin, &elf, name, &params, offset, capacity)
}

/// Validate the exact encoded bytes against the linked ELF and the partition
/// capacity. A successful in-memory verification restores the ELF digest slot.
pub(super) fn verify_application(
    bin: &mut [u8],
    elf: &[u8],
    name: &str,
    params: &ImageParams,
    offset: u32,
    capacity: u32,
) -> Result<Value> {
    ensure!(
        bin.len() <= capacity as usize,
        "Application image exceeds partition capacity"
    );
    let (entry, sections) = convert::sections(elf)?;
    let elf_hash = Sha256::digest(elf);
    // ESP-IDF v6.0.2 components/bootloader_support/include/esp_app_format.h
    // and components/esp_app_format/include/esp_app_desc.h. Chip ID 9 is
    // ESP32-S3. The app descriptor starts in the first segment at byte 32.
    ensure!(
        bin.len() >= 32 + 256
            && params.matches(bin)
            && word(bin, 28)? >= 256
            && word(bin, 32)? == 0xabcd5432
            && bin[80..112].split(|&b| b == 0).next() == Some(name.as_bytes()),
        "Unexpected ESP32-S3 application header or descriptor"
    );
    ensure!(bin[0xb0..0xd0] == elf_hash[..], "ELF SHA-256 mismatch");
    ensure!(
        word(bin, 4)? == entry
            && sections.iter().any(|sec| sec.executable
                && entry >= sec.addr
                && ((entry - sec.addr) as usize) < sec.data.len()),
        "Application ELF entry mismatch"
    );

    let Payload {
        segments,
        mut ranges,
    } = payload(bin)?;
    let bin_hash = hash(bin);
    // Undo the digest patch, then compare every ELF byte by load address.
    // esptool may split RAM sections to align flash and merge adjacent ones.
    bin[0xb0..0xd0].fill(0);
    ranges.sort_unstable_by_key(|(addr, _)| *addr);
    let mut ranges = ranges.into_iter();
    let mut current = ranges.next();
    for sec in sections {
        let mut addr = sec.addr;
        let mut bytes = sec.data;
        while !bytes.is_empty() {
            let (base, span) = current.as_mut().context("Missing ELF section")?;
            ensure!(addr == *base, "ELF load address mismatch");
            let count = bytes.len().min(span.len());
            ensure!(
                bytes[..count] == bin[span.start..span.start + count],
                "ELF data mismatch"
            );
            let padded = count.next_multiple_of(4);
            ensure!(
                padded <= span.len()
                    && bin[span.start + count..span.start + padded]
                        .iter()
                        .all(|&b| b == 0),
                "Invalid ELF alignment padding"
            );
            bytes = &bytes[count..];
            addr = addr
                .checked_add(padded as u32)
                .context("ELF load overflow")?;
            *base = addr;
            span.start += padded;
            if span.start == span.end {
                current = ranges.next();
            }
        }
    }
    ensure!(current.is_none(), "Extra image segment data");
    bin[0xb0..0xd0].copy_from_slice(&elf_hash);
    Ok(json!({
        "size": bin.len(), "sha256": bin_hash, "elf_sha256": format!("{elf_hash:x}"),
        "entry": entry, "segments": segments, "partition_offset": offset, "partition_size": capacity
    }))
}

struct Payload {
    segments: Vec<Value>,
    ranges: Vec<(u32, std::ops::Range<usize>)>,
}

// Caller has already validated the fixed ESP32-S3 header including count.
fn payload(bin: &[u8]) -> Result<Payload> {
    // esptool 5 bin_image.py, ESP32FirmwareImage.save and loader.py,
    // ESPLoader.checksum. Each payload is word-aligned. The footer has
    // a final XOR byte at a 16-byte boundary followed by a SHA-256 digest.
    let mut pos = 24;
    let mut checksum = 0xef;
    let mut segments = vec![];
    let mut ranges = vec![];
    for _ in 0..bin[1] {
        let addr = word(bin, pos)?;
        let len = word(bin, pos + 4)?;
        pos += 8;
        ensure!(
            len != 0 && len % 4 == 0 && len < 1 << 24,
            "Invalid segment size"
        );
        let end = pos + len as usize;
        let payload = bin.get(pos..end).context("Truncated segment")?;
        checksum = payload.iter().fold(checksum, |acc, b| acc ^ b);
        if addr == 0 {
            ensure!(payload.iter().all(|&b| b == 0), "Nonzero alignment block");
        } else {
            addr.checked_add(len).context("Segment overflow")?;
            // ESP-IDF v6.0.2 components/soc/esp32s3/include/soc/soc.h
            // SOC_DROM_*, SOC_IROM_* and esptool 5's flash alignment rule.
            if matches!(addr, 0x3c000000..0x3e000000 | 0x42000000..0x44000000) {
                ensure!(
                    addr as usize % 65536 == pos % 65536,
                    "Misaligned flash segment"
                );
            }
            ranges.push((addr, pos..end));
        }
        segments.push(json!({"address":addr, "offset":pos, "size":len}));
        pos = end;
    }
    let footer = (pos + 1).next_multiple_of(16);
    ensure!(
        bin.len() == footer + 32
            && bin[pos..footer - 1].iter().all(|&b| b == 0)
            && bin[footer - 1] == checksum
            && Sha256::digest(&bin[..footer])[..] == bin[footer..],
        "Invalid image checksum, length or digest"
    );
    Ok(Payload { segments, ranges })
}

/// Standalone release verification has the checked BIN, but no SDK or ELF.
/// At build time verify_image additionally checks every ELF load section.
pub(crate) fn verify_factory_bin(
    bin: &[u8],
    settings: &Value,
    capacity: u64,
    app: Option<&str>,
    receipt: Option<&Value>,
) -> Result<()> {
    let params = ImageParams::from_settings(settings)?;
    ensure!(
        u64::from(params.flash_bytes) == capacity && params.matches(bin),
        "Invalid ESP32-S3 image header or flash settings"
    );
    if let Some(name) = app {
        check_name(name)?;
        ensure!(
            bin.len() >= 32 + 256
                && word(bin, 28)? >= 256
                && word(bin, 32)? == 0xabcd5432
                && bin[80..112].split(|&b| b == 0).next() == Some(name.as_bytes()),
            "Unexpected ESP32-S3 application descriptor"
        );
    } else {
        ensure!(
            word(bin, 32)? != 0xabcd5432,
            "Application used as bootloader"
        );
    }
    let segments = payload(bin)?;
    let entry = word(bin, 4)?;
    if let Some(image) = receipt {
        let elf_hash = sha2::digest::Output::<Sha256>::from(<[u8; 32]>::try_from(
            bin.get(0xb0..0xd0).context("Missing ELF digest")?,
        )?);
        ensure!(
            image["entry"] == entry
                && image["segments"].as_array() == Some(&segments.segments)
                && image["elf_sha256"] == format!("{elf_hash:x}"),
            "Lite application receipt metadata mismatch"
        );
    }
    ensure!(
        segments
            .ranges
            .iter()
            .any(|(addr, r)| entry >= *addr && ((entry - *addr) as usize) < r.len()),
        "Image entry is outside load segments"
    );
    Ok(())
}
