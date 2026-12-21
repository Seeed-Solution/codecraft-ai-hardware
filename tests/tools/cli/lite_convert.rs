//! Offline comparison with esptool 5.3.1 for ESP32-S3 application images.
//! All ELF payloads here are synthetic, with no hardware or SDK dependency.
use anyhow::Result;
use codecraft::{
    platform::esp_idf::lite::{binary, convert},
    util::{hash, read, write},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

#[path = "lite_cases/partition_table.rs"]
mod partition_table;

// ESP-IDF 6.0.2 components/esptool_py/Kconfig.projbuild maps both DIO and
// QIO choices to "dio" for elf2image. Size/speed bytes are explicit fixture
// values from components/bootloader_support/include/esp_app_format.h.
#[derive(Clone, Copy, Debug)]
struct Flash {
    mb: u32,
    mhz: u32,
    qio: bool,
    header: u8,
}

const DIO: Flash = Flash {
    mb: 32,
    mhz: 80,
    qio: false,
    header: 0x5f,
};
const QIO: Flash = Flash {
    mb: 8,
    mhz: 80,
    qio: true,
    header: 0x3f,
};
const SDK: &str = "config/sdkconfig.json";
const FLASHER: &str = "flasher_args.json";
const BOOT: &str = "bootloader/bootloader.bin";
const TABLE: &str = "partition_table/partition-table.bin";
const SHA32: &str = "5dcb5d8c3262c5c0b2fc3f5bcb164ef27d45c416b7f1f719e1a1d9ac4d133288";

fn argv(flash: Flash) -> Vec<String> {
    format!(
        "-m esptool --chip esp32s3 elf2image --flash-mode dio --flash-freq {}m \
         --flash-size {}MB --elf-sha256-offset 0xb0 --flash-mmu-page-size 64KB \
         --min-rev-full 0 --max-rev-full 99 -o {{BUILD}}/app.bin {{BUILD}}/app.elf",
        flash.mhz, flash.mb
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

// Synthetic ELF32. Vary DROM size to place the 64 KiB boundary within DRAM
// or IRAM. Unaligned section ends exercise independent word padding.
fn elf(rodata: u32) -> Vec<u8> {
    let mut file = vec![0; 52 + 10 * 40];
    file[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    file[16..20].copy_from_slice(&[2, 0, 94, 0]);
    file[20] = 1;
    file[24..28].copy_from_slice(&0x40378404u32.to_le_bytes());
    file[32] = 52;
    file[40] = 52;
    file[46] = 40;
    file[48] = 10;
    file[50] = 9;
    let mut names = vec![0];
    // SOC ranges from ESP-IDF 6.0.2 components/soc/esp32s3/include/soc/soc.h.
    for (i, (name, addr, size, flags)) in [
        (".flash.appdesc", 0x3c010020, 256, 2),
        (".flash.rodata", 0x3c010120, rodata, 3),
        (".flash.tdata", 0x3c010120 + rodata, 16, 0x403),
        (".dram0.data", 0x3fc98000, 0x3405, 3),
        (".iram0.vectors", 0x40378000, 0x404, 6),
        (".iram0.text", 0x40378404, 0x4003, 6),
        (".flash.text", 0x42000020, 15, 6),
        (".rtc.force_slow", 0x50000000, 36, 3),
        (".shstrtab", 0, 0, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let name_offset = names.len() as u32;
        names.extend_from_slice(name.as_bytes());
        names.push(0);
        let data_offset = file.len();
        let (kind, len) = if name == ".shstrtab" {
            file.extend_from_slice(&names);
            (3, names.len() as u32)
        } else {
            file.resize(data_offset + size as usize, i as u8);
            file.resize(file.len().next_multiple_of(4), 0);
            (1, size)
        };
        let h = 52 + (i + 1) * 40;
        for (slot, value) in [
            name_offset,
            kind,
            flags,
            addr,
            data_offset as u32,
            len,
            0,
            0,
            4,
            0,
        ]
        .into_iter()
        .enumerate()
        {
            let pos = h + slot * 4;
            file[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    // ESP-IDF 6.0.2 components/esp_app_format/include/esp_app_desc.h.
    let desc = &mut file[452..708];
    desc[..4].copy_from_slice(&0xabcd5432u32.to_le_bytes());
    desc[48..51].copy_from_slice(b"app");
    desc[180] = 16;
    file
}

fn layout(build: &Path, flash: Flash, capacity: u32) -> Result<()> {
    let size = format!("{}MB", flash.mb);
    let freq = format!("{}m", flash.mhz);
    write(
        &build.join(SDK),
        &json!({
            "IDF_TARGET":"esp32s3", "PARTITION_TABLE_SINGLE_APP":true, "PARTITION_TABLE_OFFSET":32768,
            "SECURE_BOOT":false, "SECURE_FLASH_ENC_ENABLED":false, "SECURE_SIGNED_APPS_NO_SECURE_BOOT":false,
            "MMU_PAGE_SIZE":65536, "ESP_REV_MIN_FULL":0, "ESP_REV_MAX_FULL":99,
            "BOOTLOADER_OFFSET_IN_FLASH":0,
            "ESPTOOLPY_FLASHSIZE":size, "ESPTOOLPY_FLASHMODE":"dio", "ESPTOOLPY_FLASHFREQ":freq,
            "ESPTOOLPY_FLASHMODE_DIO":!flash.qio, "ESPTOOLPY_FLASHMODE_QIO":flash.qio,
            "ESPTOOLPY_FLASHMODE_QOUT":false, "ESPTOOLPY_FLASHMODE_DOUT":false,
            "ESPTOOLPY_OCT_FLASH":false, "PARTITION_TABLE_MD5":false,
            "ESPTOOLPY_FLASHSIZE_4MB":flash.mb == 4, "ESPTOOLPY_FLASHFREQ_26M":flash.mhz == 26,
            "ESPTOOLPY_FLASHSIZE_8MB":flash.mb == 8, "ESPTOOLPY_FLASHSIZE_16MB":flash.mb == 16,
            "ESPTOOLPY_FLASHSIZE_32MB":flash.mb == 32,
            "ESPTOOLPY_FLASHFREQ_20M":flash.mhz == 20, "ESPTOOLPY_FLASHFREQ_40M":flash.mhz == 40,
            "ESPTOOLPY_FLASHFREQ_80M":flash.mhz == 80, "ESPTOOLPY_FLASHFREQ_120M":false
        }),
    )?;
    write(
        &build.join(FLASHER),
        &json!({
            "extra_esptool_args":{"chip":"esp32s3"},
            "flash_settings":{"flash_mode":"dio", "flash_size":size, "flash_freq":freq},
            "write_flash_args":["--flash-mode","dio","--flash-size",size,"--flash-freq",freq],
            "flash_files":{"0x0":BOOT, "0x8000":TABLE, "0x10000":"app.bin"},
            "bootloader":{"offset":"0x0", "file":BOOT, "encrypted":false},
            "partition-table":{"offset":"0x8000", "file":TABLE, "encrypted":false},
            "app":{"offset":"0x10000", "file":"app.bin", "encrypted":false}
        }),
    )?;
    fs::create_dir_all(build.join("bootloader"))?;
    // Header only, patterned on the 6.0.2 Indicator display_color_bars DX
    // bootloader. The application fixture does not boot or flash this stub.
    let mut boot = [0; 32];
    boot[..8].copy_from_slice(&[0xe9, 3, 2, flash.header, 0x30, 0x89, 0x3c, 0x40]);
    boot[8..24].copy_from_slice(&[0xee, 0, 0, 0, 9, 0, 0, 0, 0, 99, 0, 0, 0, 0, 0, 1]);
    fs::write(build.join(BOOT), boot)?;
    fs::create_dir_all(build.join("partition_table"))?;
    let mut bytes = vec![0xff; 0xc00];
    bytes[..32].fill(0);
    bytes[..2].copy_from_slice(&[0xaa, 0x50]);
    bytes[4..8].copy_from_slice(&0x10000u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&capacity.to_le_bytes());
    bytes[12..19].copy_from_slice(b"factory");
    fs::write(build.join(TABLE), bytes)?;
    Ok(())
}

#[test]
fn compares_both_mmu_splits_against_native_images() -> Result<()> {
    // Reference SHA-256 computed by passing elf(size) to esptool 5.3.1
    // with argv(DIO) and replacing {BUILD} with the fixture directory.
    for (size, expected) in [
        (0xb000, SHA32),
        (
            0xd000,
            "3c3389c76dba7baff1fcb4893873b87fe1b80d47abed430718ea9b17b15a4fe7",
        ),
    ] {
        let tmp = tempfile::tempdir()?;
        let build = tmp.path();
        layout(build, DIO, 0x20000)?;
        fs::write(build.join("app.elf"), elf(size))?;
        convert::convert(build, "app", &argv(DIO))?;
        assert_eq!(hash(&fs::read(build.join("app.bin"))?), expected);
        assert_eq!(binary::verify(build, "app")?["sha256"], expected);
        assert!(convert::convert(build, "app", &argv(DIO)).is_err());
        assert_eq!(hash(&fs::read(build.join("app.bin"))?), expected);
    }
    Ok(())
}

#[test]
fn encodes_native_flash_settings_and_bounds_every_partition() -> Result<()> {
    // Independent reference values for elf(0xb000). Changing byte 3 in the
    // 32 MB esptool image above affects only that byte and the final SHA-256.
    // Recalculate the trailer over all preceding bytes, then hash the full BIN.
    let dio8 = Flash { qio: false, ..QIO };
    let dio16 = Flash {
        mb: 16,
        header: 0x4f,
        ..DIO
    };
    let expected8 = "21db7692664d316e88d7f1030d6f415d6d24e6aaabe87ce0921e79ad265ae751";
    for (flash, expected) in [
        (QIO, expected8),
        (dio8, expected8),
        (
            dio16,
            "122788021ac4d6619806fdece46bc6138c8c67c54f756da4a3b8ba95935f0c06",
        ),
        (DIO, SHA32),
        (
            Flash {
                mhz: 40,
                header: 0x40,
                ..dio16
            },
            "27cbaf0f3ee960552d6cf273ecd05e399ea5443f0d00a31bab7936c80008ba2c",
        ),
        (
            Flash {
                mhz: 20,
                header: 0x32,
                ..dio8
            },
            "904285ba50b1f743093a6aff14262dd799bd417768dca70b47a528ed991786f4",
        ),
    ] {
        let tmp = tempfile::tempdir()?;
        let build = tmp.path();
        let capacity = flash.mb * 1024 * 1024 - 0x10000;
        layout(build, flash, capacity)?;
        fs::write(build.join("app.elf"), elf(0xb000))?;
        let args = argv(flash);
        convert::convert(build, "app", &args)?;
        let path = build.join("app.bin");
        let image = fs::read(&path)?;
        assert_eq!(image[2..4], [2, flash.header], "{flash:?}");
        assert_eq!(hash(&image), expected, "{flash:?}");
        let result = binary::verify(build, "app")?;
        assert_eq!(result["sha256"], expected);
        assert_eq!(result["partition_size"], capacity);
        fs::remove_file(path)?;
        // Exactly at the end of configured flash was legal. Reject a further
        // sector, a wrapping partition end, and an app too big for its slot.
        for bad in [capacity + 4096, 0xffff_0000, 0x10000] {
            layout(build, flash, bad)?;
            reject_layout(build, &args, &image, &format!("{flash:?} size {bad:#x}"))?;
        }
        // The app still fits but a data partition starts at the first
        // address past the end of flash (gen_esp32part.py, ESP-IDF 6.0.2).
        layout(build, flash, capacity)?;
        let mut table = fs::read(build.join(TABLE))?;
        table[32..64].fill(0);
        table[32..36].copy_from_slice(&[0xaa, 0x50, 1, 2]);
        table[36..40].copy_from_slice(&(capacity + 0x10000).to_le_bytes());
        // Keep the label and writable NVS minimum valid to isolate the range error.
        table[40..44].copy_from_slice(&0x3000u32.to_le_bytes());
        table[44..47].copy_from_slice(b"nvs");
        fs::write(build.join(TABLE), table)?;
        reject_layout(build, &args, &image, "data partition beyond flash")?;
    }
    Ok(())
}

#[test]
fn replay_checks_partition_digest_and_selected_app_address() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let build = tmp.path();
    layout(build, DIO, 0x100000)?;
    fs::write(build.join("app.elf"), elf(0xb000))?;
    let table = partition_table::single_app();
    fs::write(build.join(TABLE), &table)?;
    let args = argv(DIO);
    let mut sdk = read(&build.join(SDK))?;
    sdk["PARTITION_TABLE_MD5"] = json!(true);
    write(&build.join(SDK), &sdk)?;
    convert::convert(build, "app", &args)?;
    assert_eq!(binary::verify(build, "app")?["partition_size"], 0x100000);
    let image = fs::read(build.join("app.bin"))?;
    fs::remove_file(build.join("app.bin"))?;
    sdk["PARTITION_TABLE_MD5"] = json!(false);
    write(&build.join(SDK), &sdk)?;
    reject_layout(build, &args, &image, "unexpected table digest")?;
    // Without an explicit Kconfig selection replay must still check a present digest.
    sdk.as_object_mut().unwrap().remove("PARTITION_TABLE_MD5");
    write(&build.join(SDK), &sdk)?;
    convert::convert(build, "app", &args)?;
    binary::verify(build, "app")?;
    fs::remove_file(build.join("app.bin"))?;
    let mut corrupt = table;
    corrupt[12] ^= 1;
    fs::write(build.join(TABLE), corrupt)?;
    reject_layout(build, &args, &image, "invalid table digest")?;
    let shifted =
        partition_table::seal(&[partition_table::row(0, 0, 0x20000, 0x100000, "factory")]);
    fs::write(build.join(TABLE), shifted)?;
    reject_layout(build, &args, &image, "wrong factory address")
}

// Keep the output absent during conversion so create_new cannot mask an
// accepted mutation. Verify the same inputs with a known-good BIN afterwards.
fn reject_layout(build: &Path, args: &[String], image: &[u8], case: &str) -> Result<()> {
    let path = build.join("app.bin");
    assert!(!path.exists());
    assert!(convert::convert(build, "app", args).is_err(), "{case}");
    assert!(!path.exists(), "{case}");
    fs::write(&path, image)?;
    assert!(binary::verify(build, "app").is_err(), "{case}");
    fs::remove_file(path)?;
    Ok(())
}

// Magic, segment count, QIO command mode, size, frequency, chip, maximum
// revision and appended digest flag in an otherwise valid 32 MB header.
const INVALID_HEADER: [(usize, u8); 8] = [
    (0, 0),
    (1, 17),
    (2, 0),
    (3, 0x4f),
    (3, 0x50),
    (12, 0),
    (17, 98),
    (23, 0),
];

#[test]
fn rejects_inconsistent_native_metadata_and_boot_headers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let build = tmp.path();
    layout(build, DIO, 0x20000)?;
    fs::write(build.join("app.elf"), elf(0xb000))?;
    let args = argv(DIO);
    convert::convert(build, "app", &args)?;
    let path = build.join("app.bin");
    let image = fs::read(&path)?;
    fs::remove_file(path)?;

    for (file, pointer, value) in [
        (SDK, "/ESPTOOLPY_FLASHMODE", json!("qio")),
        (SDK, "/ESPTOOLPY_FLASHMODE_QIO", json!(true)),
        (SDK, "/ESPTOOLPY_FLASHMODE_DIO", json!(false)),
        (SDK, "/ESPTOOLPY_FLASHSIZE", json!("16MB")),
        (SDK, "/ESPTOOLPY_FLASHSIZE_8MB", json!(true)),
        (SDK, "/ESPTOOLPY_FLASHFREQ", json!("40m")),
        (SDK, "/ESPTOOLPY_FLASHFREQ_80M", json!("true")),
        (SDK, "/BOOTLOADER_OFFSET_IN_FLASH", json!(4096)),
        (SDK, "/ESPTOOLPY_OCT_FLASH", json!(true)),
        (SDK, "/PARTITION_TABLE_MD5", json!(true)),
        (SDK, "/SECURE_BOOT", json!(true)),
        (SDK, "/SECURE_FLASH_ENC_ENABLED", json!(true)),
        (SDK, "/MMU_PAGE_SIZE", json!(32768)),
        (FLASHER, "/flash_settings/flash_mode", json!("qio")),
        (FLASHER, "/flash_settings/flash_freq", json!("40m")),
        (FLASHER, "/flash_settings/flash_size", json!("8MB")),
        (FLASHER, "/write_flash_args/1", json!("qio")),
        (FLASHER, "/write_flash_args/3", json!("16MB")),
        (FLASHER, "/write_flash_args/5", json!("40m")),
        (FLASHER, "/app/encrypted", json!(true)),
        (FLASHER, "/flash_files/0x10000", json!("other.bin")),
    ] {
        let path = build.join(file);
        let original = read(&path)?;
        let mut changed = original.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        write(&path, &changed)?;
        reject_layout(build, &args, &image, pointer)?;
        write(&path, &original)?;
    }
    let mut flash = read(&build.join(FLASHER))?;
    flash["flash_files"]["0x9000"] = json!("extra.bin");
    write(&build.join(FLASHER), &flash)?;
    reject_layout(build, &args, &image, "extra flash file")?;
    layout(build, DIO, 0x20000)?;
    // QOUT and 120 MHz also resolve to the same strings as DIO and 80 MHz
    // in Kconfig.projbuild. Checking only the derived strings loses the choice.
    let sdk = read(&build.join(SDK))?;
    for (from, to) in [
        ("ESPTOOLPY_FLASHMODE_DIO", "ESPTOOLPY_FLASHMODE_QOUT"),
        ("ESPTOOLPY_FLASHFREQ_80M", "ESPTOOLPY_FLASHFREQ_120M"),
    ] {
        let mut changed = sdk.clone();
        changed[from] = json!(false);
        changed[to] = json!(true);
        write(&build.join(SDK), &changed)?;
        reject_layout(build, &args, &image, to)?;
    }
    write(&build.join(SDK), &sdk)?;
    let boot = fs::read(build.join(BOOT))?;
    for (offset, value) in INVALID_HEADER {
        let mut changed = boot.clone();
        changed[offset] = value;
        fs::write(build.join(BOOT), changed)?;
        reject_layout(build, &args, &image, &format!("boot byte {offset}"))?;
    }
    fs::write(build.join(BOOT), &boot[..23])?;
    reject_layout(build, &args, &image, "truncated boot header")
}

#[test]
fn rejects_unsupported_but_consistent_settings_and_mmu_alignment() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let build = tmp.path();
    fs::write(build.join("app.elf"), elf(0xb000))?;
    // These size and clock codes exist in the file format, but lie outside
    // the accepted ESP32-S3 recipes, even when all input files agree.
    for flash in [
        Flash {
            mb: 4,
            header: 0x2f,
            ..DIO
        },
        Flash {
            mhz: 26,
            header: 0x51,
            ..DIO
        },
    ] {
        layout(build, flash, 0x20000)?;
        assert!(
            convert::convert(build, "app", &argv(flash)).is_err(),
            "{flash:?}"
        );
        assert!(!build.join("app.bin").exists());
    }
    // Post-DROM position 0x10000 needs another page before IROM per
    // esptool 5.3.1 bin_image.py, ESP32FirmwareImage.save. Avoid accepting a
    // shorter image that puts IROM just 32 bytes after this boundary.
    layout(build, DIO, 0x30000)?;
    fs::write(build.join("app.elf"), elf(0xfed0))?;
    let err = convert::convert(build, "app", &argv(DIO)).unwrap_err();
    assert!(err.to_string().contains("Unsupported MMU padding"), "{err}");
    assert!(!build.join("app.bin").exists());
    Ok(())
}

#[test]
fn captures_one_matching_elf2image_command_for_qio() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let build = tmp.path().join("producer build");
    let dest = tmp.path().join("package");
    layout(&build, QIO, 0x20000)?;
    fs::write(build.join("app.elf"), elf(0xb000))?;
    let args = argv(QIO);
    convert::convert(&build, "app", &args)?;
    let cmd = args
        .iter()
        .map(|arg| {
            if arg.starts_with("{BUILD}") {
                format!("\"{}\"", arg.replace("{BUILD}", &build.to_string_lossy()))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let command = format!("  COMMAND = python {cmd}");
    let ninja = build.join("build.ninja");
    for invalid in [
        "  COMMAND = other".to_owned(),
        command.replace(" dio ", " qio "),
        command.replace(" 8MB ", " 16MB "),
        command.replace(" 80m ", " 40m "),
        command.replace("app.elf", "app.bin"),
        command.replace(" -o ", " --flash-size 8MB -o "),
        format!("{command}\n{command}"),
        format!("{command} && python {cmd}"),
    ] {
        fs::write(&ninja, &invalid)?;
        assert!(binary::stage(&build, &dest, "app").is_err(), "{invalid}");
        assert!(!dest.join("build").exists());
    }
    fs::write(&ninja, format!("{command} && cmake -E touch done"))?;
    assert_eq!(binary::stage(&build, &dest, "app")?, args);
    for input in [SDK, FLASHER, BOOT, TABLE] {
        assert_eq!(
            fs::read(dest.join("build").join(input))?,
            fs::read(build.join(input))?
        );
    }
    Ok(())
}

#[test]
fn refuses_bad_elf_or_recipe_before_writing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let build = tmp.path();
    layout(build, DIO, 0x20000)?;
    let file = build.join("app.elf");
    let valid = elf(0xb000);
    fs::write(&file, &valid)?;
    let args = argv(DIO);
    for i in 0..args.len() {
        let mut changed = args.clone();
        changed[i].push('!');
        assert!(convert::convert(build, "app", &changed).is_err());
    }
    for (field, value) in [
        ("--flash-mode", "qio"),
        ("--flash-freq", "40m"),
        ("--flash-size", "8MB"),
    ] {
        let mut changed = args.clone();
        let index = args.iter().position(|arg| arg == field).unwrap();
        changed[index + 1] = value.to_owned();
        assert!(convert::convert(build, "app", &changed).is_err(), "{field}");
    }
    for length in [0, 51, 52, 451, valid.len() - 1] {
        fs::write(&file, &valid[..length])?;
        assert!(convert::convert(build, "app", &args).is_err());
    }
    // ELF identity, architecture, entry point, section table, section VMA,
    // file offset, descriptor magic, project name, ELF hash slot and MMU size.
    for offset in [
        0,
        5,
        18,
        27,
        35,
        92 + 12,
        92 + 19,
        452,
        452 + 48,
        452 + 144,
        452 + 180,
    ] {
        let mut changed = valid.clone();
        changed[offset] ^= 1;
        fs::write(&file, changed)?;
        assert!(
            convert::convert(build, "app", &args).is_err(),
            "byte {offset}"
        );
    }
    assert!(!build.join("app.bin").exists());
    Ok(())
}

#[test]
fn verifies_payload_against_elf_even_with_recomputed_digest() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let build = tmp.path();
    layout(build, DIO, 0x20000)?;
    fs::write(build.join("app.elf"), elf(0xb000))?;
    convert::convert(build, "app", &argv(DIO))?;
    let path = build.join("app.bin");
    let original = fs::read(&path)?;
    for pair in [[4, 5], [24, 25], [176, 177], [300, 301]] {
        let mut bytes = original.clone();
        // Preserve the XOR checksum while altering entry, addresses,
        // descriptor or data, then recompute the appended image digest.
        for offset in pair {
            bytes[offset] ^= 1;
        }
        bytes.truncate(bytes.len() - 32);
        bytes.extend_from_slice(&Sha256::digest(&bytes));
        fs::write(&path, bytes)?;
        assert!(binary::verify(build, "app").is_err(), "mutation {pair:?}");
    }
    for (offset, value) in INVALID_HEADER {
        let mut bytes = original.clone();
        bytes[offset] = value;
        bytes.truncate(bytes.len() - 32);
        bytes.extend_from_slice(&Sha256::digest(&bytes));
        fs::write(&path, bytes)?;
        assert!(
            binary::verify(build, "app").is_err(),
            "header byte {offset}"
        );
    }
    Ok(())
}
