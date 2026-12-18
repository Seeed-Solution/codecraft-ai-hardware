//! Independent, content-addressed transfers for a certified native solution.
//!
//! Authenticate the manifest before calling plan/install. Pack boundaries only
//! affect transport. They never authorize mixing SDKs or changing link order.
//! Each Zstd stream contains the SHA-256 of its ordered file table (ASCII),
//! followed by concatenated file bytes. The signed table owns paths and modes.
//! The cache keeps one materialized SDK per solution and small per-pack donor
//! references, so the first installation needs no second copy of the SDK.
use crate::{
    lite_bundle::{self, names, validate_name, MAX_ARCHIVE, MAX_FILE, MAX_TREE},
    lite_index::valid_hex,
    lite_registry::cache,
    util::{hash, identity},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Member {
    path: String,
    bytes: u64,
    executable: bool,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pack {
    group: String,
    sha256: String,
    bytes: u64,
    raw_bytes: u64,
    files: Vec<Member>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    directories: Vec<String>,
    packs: Vec<Pack>,
    download_bytes: u64,
    raw_bytes: u64,
}

// Keep optional components separate even when their public headers and
// archives come from different parts of the staged IDF tree.
fn group(path: &str) -> &'static str {
    if path.starts_with("compiler/") {
        return "compiler";
    }
    let component = ["idf/components/", "build/esp-idf/", "managed_components/"]
        .iter()
        .find_map(|prefix| path.strip_prefix(prefix))
        .and_then(|s| s.split('/').next())
        .unwrap_or_default();
    // The same public headers can serve several Kconfig families while
    // their compiled runtime archives and generated link scripts differ.
    if path.starts_with("build/esp-idf/") && path.ends_with(".ld") {
        return "generated";
    }
    match component.trim_start_matches("espressif__") {
        "esp_websocket_client" => "websocket",
        "esp_http_server" => "http-server",
        "esp_http_client" => "http-client",
        "http_parser" | "tcp_transport" => "transport",
        "cjson" => "json",
        "esp_lcd_touch_gt911" => "gt911",
        "esp_lcd_touch" => "touch",
        "esp_driver_i2s" => "i2s",
        "esp_driver_ledc" | "esp_hal_ledc" => "ledc",
        "esp_driver_i2c" | "esp_hal_i2c" => "i2c",
        "esp_lcd" | "esp_hal_lcd" => "lcd",
        "esp_wifi" | "esp_phy" | "esp_coex" | "wpa_supplicant" => "wifi",
        "esp_netif" | "lwip" => "ip",
        "mbedtls" if path.starts_with("idf/components/") => "headers",
        "esp-tls" | "mbedtls" => "tls",
        "esp_common" | "esp_hw_support" | "esp_libc" | "esp_stdio" if path.ends_with(".a") => {
            "runtime"
        }
        "nvs_flash" | "nvs_sec_provider" => "nvs",
        "esp_ringbuf" | "esp_event" | "vfs" => "services",
        "driver"
        | "esp_driver_uart"
        | "esp_driver_usb_serial_jtag"
        | "esp_driver_bitscrambler"
        | "esp_driver_parlio"
        | "esp_hal_parlio"
        | "esp_hal_twai" => "peripherals",
        _ if path.starts_with("build/") && component.is_empty() => "generated",
        _ if path.ends_with(".h") || path.ends_with(".hpp") => "headers",
        _ => "system",
    }
}

fn digest(file: &mut impl Read, length: u64) -> Result<String> {
    let mut sha = Sha256::new();
    let bytes = io::copy(&mut file.take(length + 1), &mut sha)?;
    ensure!(bytes == length, "Lite pack input length changed");
    Ok(format!("{:x}", sha.finalize()))
}

fn member(root: &Path, path: &str) -> Result<Member> {
    let mut file = cache::regular(&root.join(path))?;
    let meta = file.metadata()?;
    let bytes = meta.len();
    ensure!(bytes <= MAX_FILE, "Oversized Lite pack member");
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    Ok(Member {
        path: path.to_owned(),
        bytes,
        executable,
        sha256: digest(&mut file, bytes)?,
    })
}

fn table_digest(files: &[Member]) -> Result<String> {
    Ok(hash(&serde_json::to_vec(files)?))
}

fn archive(registry: &Path, pin: &str) -> PathBuf {
    registry.join(format!("{pin}.zst"))
}

// An earlier local production run is an optional compression cache, never a
// source of metadata. Validate the filename digest before inspecting even a
// prefix. Matching streams must subsequently match the fresh SDK byte for byte.
fn candidates(registry: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut roots = vec![registry.to_owned()];
    if let Some(prior) = std::env::var_os("CODECRAFT_SOURCE_REPACK_DIR") {
        let prior = PathBuf::from(prior);
        ensure!(
            prior.is_absolute() && exists(&prior)? && prior.is_dir(),
            "Expected an absolute local source repack directory"
        );
        roots.push(prior);
    }
    let mut candidates = BTreeMap::new();
    for root in roots {
        let mut bytes = 0;
        let mut count = 0;
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "zst") {
                continue;
            }
            let pin = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let mut file = cache::regular(&path)?;
            let len = file.metadata()?.len();
            count += 1;
            ensure!(
                count <= 4096
                    && valid_hex(pin)
                    && (1..=MAX_ARCHIVE).contains(&len)
                    && bytes + len <= MAX_ARCHIVE
                    && digest(&mut file, len)? == pin,
                "Invalid local Lite source repack asset"
            );
            bytes += len;
            file.rewind()?;
            let mut reader = zstd::Decoder::new(file)?.single_frame();
            reader.window_log_max(27)?;
            let mut table = [0; 64];
            reader.read_exact(&mut table)?;
            let key = std::str::from_utf8(&table)?;
            ensure!(valid_hex(key), "Invalid local Lite source repack header");
            candidates.entry(key.to_owned()).or_insert(path);
        }
    }
    Ok(candidates)
}

fn encode(
    sdk: &Path,
    registry: &Path,
    group: &str,
    files: Vec<Member>,
    candidates: &BTreeMap<String, PathBuf>,
) -> Result<Pack> {
    let mut tmp = NamedTempFile::new_in(registry)?;
    let raw_bytes: u64 = files.iter().map(|m| m.bytes).sum();
    let table = table_digest(&files)?;
    let candidate = candidates.get(&table);
    if let Some(path) = candidate {
        let mut previous = cache::regular(path)?.take(MAX_ARCHIVE + 1);
        io::copy(&mut previous, &mut tmp)?;
    } else {
        let compiler = group == "compiler" && raw_bytes >= (1 << 20);
        let mut encoder = zstd::Encoder::new(
            &mut tmp,
            if compiler {
                22
            } else if raw_bytes >= (1 << 20) {
                19
            } else {
                12
            },
        )?;
        encoder.set_pledged_src_size(Some(raw_bytes + 64))?;
        encoder.include_checksum(true)?;
        if compiler {
            encoder.window_log(27)?;
            encoder.long_distance_matching(true)?;
        }
        encoder.write_all(table.as_bytes())?;
        for item in &files {
            let mut file = cache::regular(&sdk.join(&item.path))?.take(item.bytes + 1);
            ensure!(
                io::copy(&mut file, &mut encoder)? == item.bytes,
                "Lite SDK changed during packing"
            );
        }
        encoder.finish()?;
    }
    let file = tmp.as_file_mut();
    let bytes = file.metadata()?.len();
    ensure!(bytes <= MAX_ARCHIVE, "Oversized Lite pack");
    file.rewind()?;
    let sha256 = digest(file, bytes)?;
    if let Some(path) = candidate {
        ensure!(
            path.file_stem().and_then(|s| s.to_str()) == Some(sha256.as_str()),
            "Lite repack input changed"
        );
    }
    file.rewind()?;
    decode(file, &files, None)?;
    let output = archive(registry, &sha256);
    // Existing public assets are immutable, including when multiple solutions
    // are produced into the same directory concurrently.
    if let Err(e) = tmp.persist_noclobber(&output) {
        if e.error.kind() != ErrorKind::AlreadyExists {
            return Err(e.into());
        }
        ensure!(
            digest(&mut cache::regular(&output)?, bytes)? == sha256,
            "Corrupt existing Lite pack {sha256}"
        );
    }
    Ok(Pack {
        group: group.to_owned(),
        sha256,
        bytes,
        raw_bytes,
        files,
    })
}

pub fn pack(sdk: &Path, registry: &Path) -> Result<Value> {
    let entries = names(sdk)?;
    cache::directory(registry)?;
    ensure!(
        !registry.canonicalize()?.starts_with(sdk.canonicalize()?),
        "Lite registry must be outside the SDK"
    );
    let mut groups = BTreeMap::<_, Vec<Member>>::new();
    let mut directories = Vec::new();
    let mut raw_bytes = 0;
    for (path, dir) in entries {
        if dir {
            directories.push(path);
        } else {
            let item = member(sdk, &path)?;
            raw_bytes += item.bytes;
            ensure!(raw_bytes <= MAX_TREE, "Oversized Lite SDK");
            groups.entry(group(&path)).or_default().push(item);
        }
    }
    ensure!(!groups.is_empty(), "Empty Lite SDK");
    let candidates = candidates(registry)?;
    let mut packs = Vec::new();
    for (group, files) in groups {
        packs.push(encode(sdk, registry, group, files, &candidates)?);
    }
    let manifest = Manifest {
        schema: 1,
        directories,
        download_bytes: packs.iter().map(|p| p.bytes).sum(),
        raw_bytes,
        packs,
    };
    manifest.validate()?;
    Ok(serde_json::to_value(manifest)?)
}

impl Manifest {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == 1 && (1..=128).contains(&self.packs.len()),
            "Unsupported Lite pack manifest"
        );
        // Every directory, including a file's parent, must be present with
        // its exact spelling. Reject case aliases across pack boundaries.
        let mut seen = HashSet::new();
        let mut directories = HashSet::new();
        let mut check = |path: &str, dir: bool| -> Result<()> {
            validate_name(path)?;
            ensure!(
                seen.len() < 65_536 && seen.insert(path.to_lowercase()),
                "Duplicate or excessive Lite pack entries"
            );
            if let Some((parent, _)) = path.rsplit_once('/') {
                ensure!(directories.contains(parent), "Missing Lite pack parent");
            }
            if dir {
                directories.insert(path.to_owned());
            }
            Ok(())
        };
        for path in &self.directories {
            check(path, true)?;
        }
        let mut pins = HashSet::new();
        let mut groups = HashSet::new();
        let (mut total, mut download) = (0, 0);
        for pack in &self.packs {
            ensure!(
                valid_hex(&pack.sha256)
                    && pins.insert(&pack.sha256)
                    && groups.insert(&pack.group)
                    && (1..=MAX_ARCHIVE).contains(&pack.bytes)
                    && !pack.files.is_empty(),
                "Invalid Lite pack identity or length"
            );
            let mut bytes = 0;
            for item in &pack.files {
                check(&item.path, false)?;
                ensure!(
                    group(&item.path) == pack.group
                        && valid_hex(&item.sha256)
                        && item.bytes <= MAX_FILE,
                    "Invalid Lite pack member"
                );
                bytes += item.bytes;
            }
            ensure!(bytes == pack.raw_bytes, "Wrong Lite pack size");
            total += bytes;
            download += pack.bytes;
        }
        ensure!(
            total <= MAX_TREE
                && download <= MAX_ARCHIVE
                && total == self.raw_bytes
                && download == self.download_bytes,
            "Invalid Lite pack totals"
        );
        Ok(())
    }
}

fn extract(registry: &Path, stage: &Path, pack: &Pack) -> Result<()> {
    let mut input = cache::regular(&archive(registry, &pack.sha256))?;
    ensure!(
        input.metadata()?.len() == pack.bytes && digest(&mut input, pack.bytes)? == pack.sha256,
        "Lite pack digest or length mismatch for {}",
        pack.group
    );
    input.rewind()?;
    decode(&mut input, &pack.files, Some(stage))
}

fn decode(input: &mut File, files: &[Member], stage: Option<&Path>) -> Result<()> {
    let mut decoder = zstd::Decoder::new(input)?.single_frame();
    decoder.window_log_max(27)?;
    let mut table = [0; 64];
    decoder.read_exact(&mut table)?;
    ensure!(
        table == table_digest(files)?.as_bytes(),
        "Lite pack member table mismatch"
    );
    for item in files {
        let Some(stage) = stage else {
            ensure!(
                digest(&mut decoder.by_ref().take(item.bytes), item.bytes)? == item.sha256,
                "Repacked Lite stream differs from fresh SDK for {}",
                item.path
            );
            continue;
        };
        let mut out = File::create_new(stage.join(&item.path))?;
        ensure!(
            io::copy(&mut decoder.by_ref().take(item.bytes), &mut out)? == item.bytes,
            "Truncated Lite pack member"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if item.executable { 0o500 } else { 0o400 };
            out.set_permissions(fs::Permissions::from_mode(mode))?;
        }
    }
    ensure!(
        decoder.read(&mut [0])? == 0 && decoder.finish().fill_buf()?.is_empty(),
        "Trailing Lite pack data"
    );
    Ok(())
}

fn exists(path: &Path) -> Result<bool> {
    match path.components().as_path().symlink_metadata() {
        Ok(meta) => {
            ensure!(!meta.is_symlink(), "Symlink in Lite pack store");
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn reference(store: &Path, pack: &Pack) -> PathBuf {
    store.join(format!("ref-{}", pack.sha256))
}

fn donor(store: &Path, pack: &Pack) -> Result<Option<PathBuf>> {
    let reference = reference(store, pack);
    if !exists(&reference)? {
        return Ok(None);
    }
    let mut pin = String::new();
    cache::regular(&reference)?
        .take(65)
        .read_to_string(&mut pin)?;
    Ok(valid_hex(&pin).then(|| store.join(format!("sdk-{pin}"))))
}

type Inventory = HashSet<(String, bool)>;

fn inventory(root: &Path) -> Result<Inventory> {
    if exists(root)? {
        return Ok(names(root)?.into_iter().collect());
    }
    Ok(Inventory::new())
}

fn matches(root: &Path, listing: &Inventory, pack: &Pack) -> Result<bool> {
    // Hash every member, even on a warm hit. Spread the largest compiler
    // binaries across workers so small incremental edits do not serialize on
    // reading the entire toolchain. The inventory was checked for links first.
    if pack
        .files
        .iter()
        .any(|file| !listing.contains(&(file.path.clone(), false)))
    {
        return Ok(false);
    }
    let check = |item: &Member| -> Result<bool> { Ok(member(root, &item.path)? == *item) };
    if pack.files.len() < 48 {
        for item in &pack.files {
            if !check(item)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let mut files: Vec<_> = pack.files.iter().collect();
    files.sort_unstable_by_key(|item| std::cmp::Reverse(item.bytes));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let mut jobs = Vec::new();
        for _ in 0..4 {
            jobs.push(scope.spawn(|| -> Result<bool> {
                while let Some(item) =
                    files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    if !check(item)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }));
        }
        let mut valid = true;
        for job in jobs {
            valid &= job
                .join()
                .map_err(|_| anyhow::anyhow!("SDK verification worker failed"))??;
        }
        Ok(valid)
    })
}

// Deposits from different solutions may contain extra files. Only members of
// this authenticated pack can be cloned, after verifying the actual bytes.
// For the SDK passed to GCC, reject any extra files or directories as well.
fn exact(listing: &Inventory, manifest: &Manifest) -> bool {
    listing.len()
        == manifest.directories.len() + manifest.packs.iter().map(|p| p.files.len()).sum::<usize>()
        && manifest
            .directories
            .iter()
            .all(|p| listing.contains(&(p.clone(), true)))
}

struct Plan {
    key: String,
    sdk: PathBuf,
    manifest: Manifest,
    donors: Vec<Option<PathBuf>>,
    complete: bool,
}

impl Plan {
    fn inspect(value: &Value, store: &Path) -> Result<Self> {
        let manifest: Manifest = serde_json::from_value(value.clone())?;
        manifest.validate()?;
        let key = identity(value);
        let store = if exists(store)? {
            ensure!(store.is_dir(), "Invalid Lite pack store");
            store.canonicalize()?
        } else {
            std::path::absolute(store)?
        };
        let sdk = store.join(format!("sdk-{key}"));
        let listing = inventory(&sdk)?;
        let mut complete = exact(&listing, &manifest);
        let mut donors = Vec::new();
        let mut siblings = BTreeMap::new();
        for pack in &manifest.packs {
            if matches(&sdk, &listing, pack)? {
                donors.push(Some(sdk.clone()));
                continue;
            }
            complete = false;
            let mut found = None;
            if let Some(root) = donor(&store, pack)?.filter(|d| d != &sdk) {
                if !siblings.contains_key(&root) {
                    siblings.insert(root.clone(), inventory(&root)?);
                }
                if matches(&root, &siblings[&root], pack)? {
                    found = Some(root);
                }
            }
            donors.push(found);
        }
        Ok(Self {
            key,
            sdk,
            manifest,
            donors,
            complete,
        })
    }

    fn report(&self) -> Value {
        let mut packs = Vec::new();
        let mut hits = Vec::new();
        let mut missing = Vec::new();
        let mut download = 0;
        for (p, donor) in self.manifest.packs.iter().zip(&self.donors) {
            if donor.is_some() {
                hits.push(&p.sha256);
            } else {
                download += p.bytes;
                missing.push(&p.sha256);
            }
            packs.push(
                json!({"group":p.group,"sha256":p.sha256,"hit":donor.is_some(),
                              "bytes":p.bytes,"raw_bytes":p.raw_bytes}),
            );
        }
        json!({"sdk":self.sdk,"paths":[self.sdk],"download_bytes":download,
               "raw_bytes":self.manifest.raw_bytes,"hits":hits,"missing":missing,"packs":packs})
    }

    fn materialize(&self, registry: &Path, store: &Path) -> Result<()> {
        let stage = tempfile::tempdir_in(store)?;
        for dir in &self.manifest.directories {
            fs::create_dir(stage.path().join(dir))?;
        }
        for (pack, donor) in self.manifest.packs.iter().zip(&self.donors) {
            if let Some(root) = donor {
                for item in &pack.files {
                    let path = stage.path().join(&item.path);
                    let file = lite_bundle::reuse_file(&root.join(&item.path), &path, item.bytes)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let mode = if item.executable { 0o500 } else { 0o400 };
                        file.set_permissions(fs::Permissions::from_mode(mode))?;
                    }
                    #[cfg(not(unix))]
                    drop(file);
                }
            } else {
                extract(registry, stage.path(), pack)
                    .with_context(|| format!("Install Lite pack {}", pack.group))?;
            }
        }
        // Re-read the entire stage before publication, including APFS clones.
        let listing = inventory(stage.path())?;
        ensure!(
            exact(&listing, &self.manifest),
            "Invalid installed Lite inventory"
        );
        for p in &self.manifest.packs {
            ensure!(
                matches(stage.path(), &listing, p)?,
                "Bad installed Lite member in {}",
                p.group
            );
        }

        // A damaged solution stays in place until all replacements verify.
        let old = tempfile::tempdir_in(store)?;
        let backup = old.path().join("previous");
        let replacing = exists(&self.sdk)?;
        let source = TempPath::try_from_path(stage.path())?;
        if replacing {
            fs::rename(&self.sdk, &backup)?;
        }
        if let Err(e) = source.persist_noclobber(&self.sdk) {
            if replacing {
                fs::rename(&backup, &self.sdk)?;
            }
            return Err(e.into());
        }
        for p in &self.manifest.packs {
            let mut tmp = NamedTempFile::new_in(store)?;
            tmp.write_all(self.key.as_bytes())?;
            tmp.persist(reference(store, p))?;
        }
        Ok(())
    }
}

/// Inspect cached bytes without contacting the mirror or modifying the store.
pub fn plan(manifest: &Value, store: &Path) -> Result<Value> {
    Ok(Plan::inspect(manifest, store)?.report())
}

/// A store-wide writer lock covers selection, the SDK publication, and donor
/// records. Cache hits need no access to the source mirror, even for repair.
pub fn install(registry: &Path, manifest: &Value, store: &Path, offline: bool) -> Result<Value> {
    cache::directory(store)?;
    let _lock = cache::lock(&store.join("packs.lock"))?;
    let plan = Plan::inspect(manifest, store)?;
    let report = plan.report();
    if plan.donors.iter().any(Option::is_none) {
        ensure!(
            !offline,
            "Offline Lite packs missing {} ({} bytes)",
            report["missing"],
            report["download_bytes"]
        );
        ensure!(
            exists(registry)? && registry.is_dir(),
            "Missing Lite registry"
        );
    }
    if !plan.complete {
        plan.materialize(registry, store)?;
    }
    Ok(report)
}
