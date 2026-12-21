//! Offline application encoder for captured, unsigned ESP32-S3 profiles.
//! Each capture must reproduce the producer's native elf2image output.
use super::binary::{self, ImageParams};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, ops::Range, path::Path};

pub(super) struct Section<'a> {
    name: &'a str,
    pub addr: u32,
    pub data: &'a [u8],
    pub executable: bool,
}

// Operate on complete ELF32 headers only. Check every file range before use,
// including string table offsets from an independently supplied ELF.
fn word(header: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap())
}

fn contents<'a>(elf: &'a [u8], header: &[u8]) -> Result<&'a [u8]> {
    elf.get(word(header, 16) as usize..)
        .and_then(|tail| tail.get(..word(header, 20) as usize))
        .context("Truncated ELF section")
}

pub(super) fn sections(elf: &[u8]) -> Result<(u32, Vec<Section<'_>>)> {
    // System V ELF32, ET_EXEC, EM_XTENSA, little-endian, standard section table.
    ensure!(
        elf.len() >= 52
            && &elf[..7] == b"\x7fELF\x01\x01\x01"
            && elf[16..20] == [2, 0, 94, 0]
            && word(elf, 20) == 1
            && elf[40..42] == [52, 0]
            && elf[46..48] == [40, 0],
        "Expected an ELF32 Xtensa executable"
    );
    let count = u16::from_le_bytes([elf[48], elf[49]]) as usize;
    let strings = u16::from_le_bytes([elf[50], elf[51]]) as usize;
    ensure!(strings > 0 && strings < count, "Missing section names");
    let headers = elf
        .get(word(elf, 32) as usize..)
        .and_then(|tail| tail.get(..count * 40))
        .context("Truncated ELF section headers")?;
    let names_header = &headers[strings * 40..][..40];
    ensure!(word(names_header, 4) == 3, "Invalid ELF string table");
    let names = contents(elf, names_header)?;
    let mut result = Vec::new();
    for h in headers.chunks_exact(40) {
        let (kind, flags, addr, size) = (word(h, 4), word(h, 8), word(h, 12), word(h, 20));
        if size == 0 || kind == 8 || (addr == 0 && flags & 2 == 0) {
            continue; // SHT_NOBITS occupies memory only. Debug sections have no load address.
        }
        ensure!(
            kind == 1
                && flags & 2 != 0
                && addr != 0
                && addr % 4 == 0
                && addr.checked_add(size).is_some(),
            "Unsupported ELF section at {addr:#x}"
        );
        let name = names
            .get(word(h, 0) as usize..)
            .and_then(|tail| tail.iter().position(|&b| b == 0).map(|end| &tail[..end]))
            .context("Invalid ELF section name")?;
        result.push(Section {
            name: std::str::from_utf8(name)?,
            addr,
            data: contents(elf, h)?,
            executable: flags & 4 != 0,
        });
    }
    result.sort_unstable_by_key(|s| s.addr);
    ensure!(
        result
            .windows(2)
            .all(|s| s[0].addr + s[0].data.len() as u32 <= s[1].addr),
        "Overlapping ELF sections"
    );
    Ok((word(elf, 24), result))
}

struct Segment {
    addr: u32,
    bytes: Vec<u8>,
}

impl Segment {
    fn new(parts: &[Section<'_>], range: Range<u32>) -> Result<Self> {
        let addr = parts[0].addr;
        let mut bytes = Vec::new();
        for part in parts {
            ensure!(
                range.contains(&part.addr)
                    && part.addr + part.data.len() as u32 <= range.end
                    && part.addr == addr + bytes.len() as u32,
                "Unsupported memory layout for {}",
                part.name
            );
            bytes.extend_from_slice(part.data);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        Ok(Self { addr, bytes })
    }
}

pub(super) fn encode(elf: &[u8], name: &str, params: &ImageParams) -> Result<Vec<u8>> {
    encode_profile(elf, name, params, false)
}

pub(super) fn encode_source(elf: &[u8], name: &str, params: &ImageParams) -> Result<Vec<u8>> {
    encode_profile(elf, name, params, true)
}

fn encode_profile(
    elf: &[u8],
    name: &str,
    params: &ImageParams,
    allow_rtc_fast: bool,
) -> Result<Vec<u8>> {
    let (entry, parts) = sections(elf)?;
    let names = [
        ".flash.appdesc",
        ".flash.rodata",
        ".flash.tdata",
        ".dram0.data",
        ".iram0.vectors",
        ".iram0.text",
        ".flash.text",
        ".rtc.force_slow",
    ];
    let fast = allow_rtc_fast && parts.len() == names.len() + 2;
    let extra = fast.then_some([".rtc.text", ".rtc.force_fast"]);
    ensure!(
        parts
            .iter()
            .map(|s| s.name)
            .eq(names.into_iter().chain(extra.into_iter().flatten())),
        "Unsupported application ELF layout"
    );
    ensure!(
        parts
            .iter()
            .any(|s| s.executable && (s.addr..s.addr + s.data.len() as u32).contains(&entry)),
        "ELF entry point outside executable sections"
    );

    // ESP-IDF v6.0.2 components/soc/esp32s3/include/soc/soc.h, SOC_*_LOW/HIGH.
    let mut drom = Segment::new(&parts[..3], 0x3c000000..0x3e000000)?;
    let dram = Segment::new(&parts[3..4], 0x3fc88000..0x3fd00000)?;
    let iram = Segment::new(&parts[4..6], 0x40370000..0x403e0000)?;
    let irom = Segment::new(&parts[6..7], 0x42000000..0x44000000)?;
    let rtc = Segment::new(&parts[7..8], 0x50000000..0x50002000)?;
    // ESP-IDF v6.0.2 components/soc/esp32s3/include/soc/soc.h,
    // SOC_RTC_IRAM_LOW/HIGH. esptool 5 combines contiguous RTC fast
    // sections into a separate segment following SOC_RTC_DATA.
    let rtc_fast = fast
        .then(|| Segment::new(&parts[8..], 0x600fe000..0x60100000))
        .transpose()?;

    // ESP-IDF v6.0.2 components/esp_app_format/include/esp_app_desc.h.
    // The descriptor starts after the 24-byte image and 8-byte segment headers.
    let desc = parts[0].data;
    ensure!(
        desc.len() == 256
            && word(desc, 0) == 0xabcd5432
            && desc[48..80].split(|&b| b == 0).next() == Some(name.as_bytes())
            && desc[144..176] == [0; 32]
            && desc[180] == 16,
        "Unexpected ESP-IDF application descriptor"
    );
    drom.bytes[144..176].copy_from_slice(&Sha256::digest(elf));

    // ESP-IDF v6.0.2 components/bootloader_support/include/esp_app_format.h
    // and esptool 5.3.1 bin_image.py, write_common_header / save_extended_header.
    let [mode, size_freq] = params.header();
    let mut image = vec![0xe9, 0, mode, size_freq];
    image.extend_from_slice(&entry.to_le_bytes());
    image.extend_from_slice(&ImageParams::EXTENDED_HEADER);
    let mut checksum = 0xef;
    let mut emit = |image: &mut Vec<u8>, addr: u32, data: &[u8]| -> Result<()> {
        ensure!(
            !data.is_empty() && data.len() < 1 << 24,
            "Invalid image segment length"
        );
        image[1] += 1;
        image.extend_from_slice(&addr.to_le_bytes());
        image.extend_from_slice(&(data.len() as u32).to_le_bytes());
        image.extend_from_slice(data);
        checksum = data.iter().fold(checksum, |sum, b| sum ^ b);
        Ok(())
    };

    // Both mapped regions begin 32 bytes into an MMU page. Fill the interval
    // before IROM with the leading RAM bytes, accounting for each segment header.
    const PAGE: usize = 64 * 1024;
    ensure!(
        drom.addr as usize % PAGE == 32 && irom.addr as usize % PAGE == 32,
        "Unexpected flash mapping alignment"
    );
    emit(&mut image, drom.addr, &drom.bytes)?;
    let irom_header = (image.len() - 24).next_multiple_of(PAGE) + 24;
    let mut placed = false;
    for ram in [dram, iram, rtc].into_iter().chain(rtc_fast) {
        let mut used = 0;
        if !placed {
            let remaining = irom_header - image.len();
            if remaining != 0 {
                // For offsets below 24, esptool 5.3.1 bin_image.py
                // (get_alignment_data_needed) pads to the following page.
                // Our fixed IROM position would be a page early.
                ensure!(remaining > 24, "Unsupported MMU padding");
                used = (remaining - 8).min(ram.bytes.len());
                emit(&mut image, ram.addr, &ram.bytes[..used])?;
            }
            if image.len() == irom_header {
                emit(&mut image, irom.addr, &irom.bytes)?;
                placed = true;
            }
        }
        if used < ram.bytes.len() {
            emit(&mut image, ram.addr + used as u32, &ram.bytes[used..])?;
        }
    }
    ensure!(placed, "Insufficient RAM payload for IROM placement");
    image.resize((image.len() + 1).next_multiple_of(16) - 1, 0);
    image.push(checksum);
    image.extend_from_slice(&Sha256::digest(&image));
    Ok(image)
}

pub fn convert(build: &Path, name: &str, argv: &[String]) -> Result<()> {
    let (params, capacity) = binary::check_build(build, name, argv)?;
    let input = build.join(format!("{name}.elf"));
    let meta = input.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 256 * 1024 * 1024,
        "Invalid application ELF"
    );
    let image = encode(&fs::read(input)?, name, &params)?;
    ensure!(
        image.len() <= capacity as usize,
        "Application image exceeds partition capacity"
    );
    fs::File::create_new(build.join(format!("{name}.bin")))?.write_all(&image)?;
    Ok(())
}
