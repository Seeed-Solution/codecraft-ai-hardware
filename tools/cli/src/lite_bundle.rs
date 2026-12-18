//! Local Lite packages. The fixed header binds the base and reconstructed tree.
//! One Zstd frame encodes sorted (u32 name length, UTF-8 name, u8 kind, u64
//! content length, bytes) records in little endian, ending in a zero name length.
//! Kinds 0, 1 and 2 mean directory, file and executable file. In a delta only,
//! a file kind with bit 0x80 set carries no bytes. Its contents are copied from
//! the identical relative path in the authenticated base. Hash expanded records
//! without this flag, so a full archive and a delta bind the same target tree.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{digest::Output, Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

const MAGIC: &[u8; 8] = b"CCLITE01";
const MAX_NAME: usize = 1024;
const MAX_ENTRIES: usize = 65_536;
pub(crate) const MAX_FILE: u64 = 256 << 20;
pub(crate) const MAX_TREE: u64 = 1 << 30;
pub(crate) const MAX_ARCHIVE: u64 = MAX_TREE + (128 << 20);
const PREFIX: usize = 64 << 20;
const WINDOW_LOG: u32 = 27;
const REUSE: u8 = 0x80;
type Hash = Output<Sha256>;

pub(crate) fn validate_name(name: &str) -> Result<()> {
    ensure!(name.len() <= MAX_NAME, "Lite path too long");
    for part in name.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        let numbered = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n));
        ensure!(
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part
                    .chars()
                    .any(|c| c.is_control() || r#"\:*?"<>|"#.contains(c))
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !numbered,
            "Invalid Lite path: {name}"
        );
    }
    Ok(())
}

pub(crate) fn destination(path: &Path, sources: &[&Path]) -> Result<PathBuf> {
    let name = path
        .file_name()
        .context("Expected a new Lite output path")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .context("Create the Lite output parent first")?;
    for root in sources {
        ensure!(
            !parent.starts_with(root.canonicalize()?),
            "Output inside Lite input"
        );
    }
    let out = parent.join(name);
    ensure!(
        matches!(out.symlink_metadata(), Err(ref e) if e.kind() == io::ErrorKind::NotFound),
        "Lite output already exists or is unavailable: {}",
        out.display()
    );
    Ok(out)
}

#[cfg(windows)]
fn reject_reparse(meta: &fs::Metadata) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    // A junction can be reported as a plain directory by file_type().
    ensure!(meta.file_attributes() & 0x400 == 0, "Lite reparse point");
    Ok(())
}

pub(crate) fn regular(path: &Path) -> Result<File> {
    #[cfg(windows)]
    reject_reparse(&path.symlink_metadata()?)?;
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a regular Lite file"
    );
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular Lite file");
    Ok(file)
}

#[derive(Default)]
struct Tree {
    digest: Hash,
    bytes: u64,
    files: usize,
    // Logical payload omitted from the stream, independent of disk allocation.
    reuse_bytes: u64,
}

impl Tree {
    fn add(&mut self, kind: u8, len: u64) -> Result<()> {
        ensure!(kind <= 2 && (kind != 0 || len == 0), "Invalid Lite entry");
        ensure!(
            len <= MAX_FILE && self.bytes + len <= MAX_TREE,
            "Lite size limit exceeded"
        );
        self.bytes += len;
        self.files += usize::from(kind != 0);
        Ok(())
    }

    fn receipt(&self, base: Hash, archive: Hash, bytes: u64) -> Value {
        json!({
            "status": "passed", "sha256": format!("{archive:x}"),
            "base_sha256": (base != Hash::default()).then(|| format!("{base:x}")),
            "tree_sha256": format!("{:x}", self.digest), "files": self.files,
            "archive_bytes": bytes, "installed_bytes": self.bytes, "reuse_bytes": self.reuse_bytes,
        })
    }
}

/// Canonical relative names with a directory flag. Include even empty
/// directories, but never the root, a special file or a link.
pub(crate) fn names(root: &Path) -> Result<Vec<(String, bool)>> {
    // A trailing slash can make lstat follow a symlink to a directory.
    let root = root.components().as_path();
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "Expected a Lite directory"
    );
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for e in WalkDir::new(root).follow_root_links(false) {
        let e = e?;
        #[cfg(windows)]
        reject_reparse(&e.metadata()?)?;
        if e.depth() == 0 {
            continue;
        }
        ensure!(names.len() < MAX_ENTRIES, "Too many Lite entries");
        ensure!(
            e.file_type().is_file() || e.file_type().is_dir(),
            "Links and special files are forbidden"
        );
        let name = e
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("Non-UTF-8 Lite path")?;
        let name = name.replace(std::path::MAIN_SEPARATOR, "/");
        validate_name(&name)?;
        ensure!(
            seen.insert(name.to_lowercase()),
            "Ambiguous Lite path: {name}"
        );
        names.push((name, e.file_type().is_dir()));
    }
    names.sort_unstable();
    Ok(names)
}

struct Source<'a> {
    root: &'a Path,
    entries: Vec<(String, bool)>,
}

impl<'a> Source<'a> {
    fn new(root: &'a Path) -> Result<Self> {
        Ok(Self {
            root,
            entries: names(root)?,
        })
    }

    // A case-insensitive volume can open a differently spelled donor. Reuse
    // only the exact file name in the sorted entries hashed for this base.
    fn file(&self, name: &str) -> Option<PathBuf> {
        let index = self
            .entries
            .binary_search_by(|(path, _)| path.as_str().cmp(name))
            .ok()?;
        (!self.entries[index].1).then(|| self.root.join(name))
    }
}

// The compiler may exceed the prefix window. Compare bytes across the whole
// tree, and never use timestamps, hardlinks or an external patch command.
fn unchanged(path: &Path, base: &Path, len: u64, hash: &mut Sha256) -> Result<bool> {
    if len < 4096
        || !base
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == len)
    {
        return Ok(false);
    }
    let mut left = regular(path)?;
    let mut right = regular(base)?;
    let mut candidate = hash.clone();
    let mut a = vec![0; 128 << 10];
    let mut b = vec![0; a.len()];
    let mut remaining = len;
    while remaining != 0 {
        let n = a.len().min(remaining as usize);
        left.read_exact(&mut a[..n])?;
        right.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
        candidate.update(&a[..n]);
        remaining -= n as u64;
    }
    ensure!(
        left.read(&mut [0])? == 0 && right.read(&mut [0])? == 0,
        "Lite entry changed size"
    );
    *hash = candidate;
    Ok(true)
}

fn encode_tree(
    source: &Source<'_>,
    base: Option<&Source<'_>>,
    mut write: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<Tree> {
    let mut hash = Sha256::new();
    let mut tree = Tree::default();
    let mut header = Vec::new();
    let mut buf = vec![0; 128 << 10];
    for (name, dir) in &source.entries {
        let path = source.root.join(name);
        let meta = path.symlink_metadata()?;
        ensure!(*dir == meta.is_dir(), "Lite entry changed type: {name}");
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        let (kind, len) = if meta.is_dir() {
            (0, 0)
        } else {
            (if executable { 2 } else { 1 }, meta.len())
        };
        tree.add(kind, len)?;
        header.clear();
        header.extend_from_slice(&(name.len() as u32).to_le_bytes());
        header.extend_from_slice(name.as_bytes());
        let kind_offset = header.len();
        header.push(kind);
        header.extend_from_slice(&len.to_le_bytes());
        hash.update(&header);
        let reuse = match base.and_then(|b| b.file(name)) {
            Some(donor) => unchanged(&path, &donor, len, &mut hash)?,
            None => false,
        };
        if reuse {
            header[kind_offset] |= REUSE;
            tree.reuse_bytes += len;
        }
        write(&header)?;
        if kind != 0 && !reuse {
            let mut file = regular(&path)?.take(len + 1);
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
                write(&buf[..n])?;
            }
            ensure!(file.limit() == 1, "Lite input changed while reading {name}");
        }
    }
    hash.update(0u32.to_le_bytes());
    write(&0u32.to_le_bytes())?;
    tree.digest = hash.finalize();
    Ok(tree)
}

/// Recheck a cached SDK with the same encoding and size limits as installation.
/// The cache can impose stricter file ownership rules than a pack input.
pub(crate) fn verify_tree(
    root: &Path,
    digest: &str,
    bytes: u64,
    check_file: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let source = Source::new(root)?;
    for (name, dir) in &source.entries {
        if !dir {
            check_file(&root.join(name))?;
        }
    }
    let tree = encode_tree(&source, None, |_| Ok(()))?;
    ensure!(
        tree.bytes == bytes && format!("{:x}", tree.digest) == digest,
        "Cached Lite base tree digest or size mismatch"
    );
    Ok(())
}

// The entire base is authenticated. Only a bounded prefix is retained in RAM,
// so larger trees need neither a second copy on disk nor unbounded allocations.
fn dictionary(base: Option<&Source<'_>>) -> Result<(Hash, Vec<u8>)> {
    let Some(root) = base else {
        return Ok((Hash::default(), Vec::new()));
    };
    let mut prefix = Vec::new();
    let tree = encode_tree(root, None, |bytes| {
        prefix.extend_from_slice(&bytes[..bytes.len().min(PREFIX - prefix.len())]);
        Ok(())
    })?;
    Ok((tree.digest, prefix))
}

// Retain the exact header that was hashed, even if the file changes later.
fn inspect(file: &mut File) -> Result<([u8; 72], Hash, u64)> {
    let mut header = [0; 72];
    file.rewind()?;
    file.read_exact(&mut header)?;
    ensure!(&header[..8] == MAGIC, "Unknown Lite archive format");
    let mut hash = Sha256::new();
    hash.update(header);
    let len = io::copy(&mut file.take(MAX_ARCHIVE + 1), &mut hash)? + header.len() as u64;
    ensure!(len <= MAX_ARCHIVE, "Lite archive too large");
    file.seek(SeekFrom::Start(header.len() as u64))?;
    Ok((header, hash.finalize(), len))
}

pub fn pack(input: &Path, output: &Path, base: Option<&Path>) -> Result<Value> {
    let sources = std::iter::once(input).chain(base).collect::<Vec<_>>();
    let out = destination(output, &sources)?;
    let base = base.map(Source::new).transpose()?;
    let (base_hash, prefix) = dictionary(base.as_ref())?;
    let mut staged = NamedTempFile::new_in(out.parent().unwrap())?;
    let file = staged.as_file_mut();
    file.write_all(MAGIC)?;
    file.write_all(&base_hash)?;
    file.write_all(&[0; 32])?;
    let mut encoder =
        zstd::Encoder::with_ref_prefix(&mut *file, if base.is_some() { 9 } else { 16 }, &prefix)?;
    encoder.include_checksum(true)?;
    encoder.window_log(WINDOW_LOG)?;
    encoder.long_distance_matching(true)?;
    let tree = encode_tree(&Source::new(input)?, base.as_ref(), |bytes| {
        encoder.write_all(bytes)
    })?;
    let file = encoder.finish()?;
    file.seek(SeekFrom::Start(40))?;
    file.write_all(&tree.digest)?;
    file.sync_all()?;
    let (_, archive, size) = inspect(file)?;
    staged.persist_noclobber(out)?;
    Ok(tree.receipt(base_hash, archive, size))
}

fn read_array<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}

// Both clone APIs use a checked, open donor and create independent files.
// Never link into the base, even when the destination mode is identical.
pub(crate) fn reuse_file(source: &Path, path: &Path, size: u64) -> Result<File> {
    let donor = regular(source)?;
    let meta = donor.metadata()?;
    ensure!(meta.len() == size, "Incorrect Lite base file length");

    #[cfg(target_os = "macos")]
    {
        use std::os::{fd::AsRawFd, macos::fs::MetadataExt};
        // clonefile also copies extended attributes and file flags, which the
        // tree digest does not authenticate. Stream such files instead.
        let fd = donor.as_raw_fd();
        // SAFETY: the donor remains open and a null buffer requests only the size.
        let attrs = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0, 0) };
        if attrs == 0 && meta.st_flags() == 0 {
            let dst = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
            // Darwin sys/clonefile.h
            const CLONE_NOOWNERCOPY: u32 = 0x0002;
            // SAFETY: fd and the NUL-terminated path are live throughout the
            // call. fclonefileat requires a new destination in our private stage.
            let result =
                unsafe { libc::fclonefileat(fd, libc::AT_FDCWD, dst.as_ptr(), CLONE_NOOWNERCOPY) };
            if result == 0 {
                return regular(path);
            }
        }
    }

    let mut output = File::create_new(path)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: FICLONE takes the source fd by value. Both descriptors are
        // live and the destination was opened exclusively for this record.
        if unsafe { libc::ioctl(output.as_raw_fd(), libc::FICLONE, donor.as_raw_fd()) } == 0 {
            return Ok(output);
        }
    }
    // Unsupported or cross-volume clones use the same bounded stream.
    let copied = io::copy(&mut donor.take(size + 1), &mut output)?;
    ensure!(copied == size, "Incorrect Lite base file length");
    Ok(output)
}

fn extract(r: &mut impl Read, root: &Path, base: Option<&Source<'_>>) -> Result<Tree> {
    let mut tree = Tree::default();
    let mut last = String::new();
    for i in 0..=MAX_ENTRIES {
        let len = u32::from_le_bytes(read_array(r)?) as usize;
        if len == 0 {
            ensure!(r.read(&mut [0])? == 0, "Trailing Lite records");
            return Ok(tree);
        }
        ensure!(
            i < MAX_ENTRIES && len <= MAX_NAME,
            "Invalid Lite record count or name length"
        );
        let mut bytes = vec![0; len];
        r.read_exact(&mut bytes)?;
        let name = String::from_utf8(bytes)?;
        validate_name(&name)?;
        ensure!(name > last, "Duplicate or unordered Lite entry");
        let path = root.join(&name);
        last = name;
        let [flags] = read_array(r)?;
        let kind = flags & !REUSE;
        let size = u64::from_le_bytes(read_array(r)?);
        tree.add(kind, size)?;
        if kind == 0 {
            ensure!(flags == 0, "Invalid Lite directory flags");
            fs::create_dir(path)?;
        } else {
            let file = if flags & REUSE != 0 {
                let source = base
                    .and_then(|b| b.file(&last))
                    .context("Missing Lite base file")?;
                tree.reuse_bytes += size;
                reuse_file(&source, &path, size)?
            } else {
                let mut file = File::create_new(path)?;
                io::copy(&mut r.take(size), &mut file)?;
                file
            };
            ensure!(file.metadata()?.len() == size, "Incorrect Lite file length");
            #[cfg(unix)]
            if kind == 2 || flags & REUSE != 0 {
                use std::os::unix::fs::PermissionsExt;
                // The target record owns the mode, including removal of execute bits.
                let mode = if kind == 2 { 0o755 } else { 0o644 };
                file.set_permissions(fs::Permissions::from_mode(mode))?;
            }
        }
    }
    anyhow::bail!("Unterminated Lite tree")
}

pub fn install(input: &Path, output: &Path, base: Option<&Path>, sha256: &str) -> Result<Value> {
    let out = destination(output, base.as_slice())?;
    let mut file = regular(input)?;
    let (header, archive, size) = inspect(&mut file)?;
    ensure!(
        sha256 == format!("{archive:x}"),
        "Lite archive digest mismatch"
    );
    ensure!(
        (header[8..40] != [0; 32]) == base.is_some(),
        "Wrong Lite base selection"
    );
    let base = base.map(Source::new).transpose()?;
    let (base_hash, prefix) = dictionary(base.as_ref())?;
    ensure!(header[8..40] == base_hash[..], "Lite base digest mismatch");
    let mut decoder = zstd::Decoder::with_ref_prefix(BufReader::new(file), &prefix)?.single_frame();
    decoder.window_log_max(WINDOW_LOG)?;
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o700));
    let stage = builder.tempdir_in(out.parent().unwrap())?;
    let mut tree = extract(&mut decoder, stage.path(), base.as_ref())?;
    ensure!(
        decoder.finish().fill_buf()?.is_empty(),
        "Trailing Lite frame or data"
    );
    let actual = encode_tree(&Source::new(stage.path())?, None, |_| Ok(()))?;
    ensure!(
        actual.digest[..] == header[40..]
            && actual.bytes == tree.bytes
            && actual.files == tree.files,
        "Lite target tree digest mismatch"
    );
    tree.digest = actual.digest;
    // Same-filesystem, exclusive publication. Keep the TempDir guard for
    // recursive cleanup on failure. No files from a partial tree are exposed.
    tempfile::TempPath::try_from_path(stage.path())?.persist_noclobber(out)?;
    Ok(tree.receipt(base_hash, archive, size))
}
