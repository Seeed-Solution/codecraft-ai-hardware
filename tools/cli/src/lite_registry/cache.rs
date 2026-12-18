//! Content-addressed objects below the caller's private cache directory.
//! Keep lock files separate from the objects they guard. A successful rename
//! must not let a second process acquire a lock on a different inode.
use super::{schema::Blob, transport};
use crate::{
    lite_bundle,
    lite_index::valid_hex,
    lite_kit::{check_base_manifest, Kit},
};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
};
use tempfile::TempPath;

pub(crate) struct Fetched {
    pub path: PathBuf,
    pub transferred: u64,
    pub hit: bool,
}

fn check_redirect(meta: &Metadata) -> Result<()> {
    ensure!(!meta.is_symlink(), "Symlink in Lite cache");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Reparse point in Lite cache"
        );
    }
    Ok(())
}

fn existing(path: &Path) -> Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => {
            check_redirect(&meta)?;
            Ok(Some(meta))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
/// Create one child at a time, including when another process races to do so.
#[cfg_attr(not(unix), expect(unused_mut))]
pub(crate) fn directory(path: &Path) -> Result<()> {
    let path = path.components().as_path();
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
        _ => {}
    }
    ensure!(
        existing(path)?.is_some_and(|m| m.is_dir()),
        "Invalid Lite cache directory"
    );
    Ok(())
}

fn check_file(file: &File) -> Result<()> {
    let meta = file.metadata()?;
    check_redirect(&meta)?;
    ensure!(meta.is_file(), "Expected a regular Lite cache file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "Hard link in Lite cache");
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FileStandardInfo, GetFileInformationByHandleEx, FILE_STANDARD_INFO,
        };
        // Rust 1.85 does not expose the link count on Windows. Query the
        // actual open handle before any write, including a resumed download.
        let mut info = FILE_STANDARD_INFO::default();
        // SAFETY: file owns the live handle. The output buffer is the exact
        // type and size required for the FileStandardInfo information class.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStandardInfo,
                std::ptr::from_mut(&mut info).cast(),
                std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(info.NumberOfLinks == 1, "Hard link in Lite cache");
    }
    Ok(())
}

pub(crate) fn regular(path: &Path) -> Result<File> {
    let file = lite_bundle::regular(path)?;
    check_file(&file)?;
    Ok(file)
}

fn writable(path: &Path) -> Result<File> {
    ensure!(
        existing(path)?.is_none_or(|m| m.is_file()),
        "Expected a regular Lite cache file"
    );
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    check_file(&file)?;
    Ok(file)
}

/// Dropping the file releases the OS lock even after cancellation or a crash.
pub(crate) fn lock(path: &Path) -> Result<File> {
    let file = writable(path)?;
    fs2::FileExt::lock_exclusive(&file).context("Cannot lock Lite cache")?;
    Ok(file)
}

fn matches_blob(path: &Path, blob: &Blob) -> Result<bool> {
    let file = regular(path)?;
    if file.metadata()?.len() != blob.bytes {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    let count = io::copy(&mut file.take(blob.bytes + 1), &mut hash)?;
    Ok(count == blob.bytes && format!("{:x}", hash.finalize()) == blob.sha256)
}

pub(crate) fn fetch(
    cache: &Path,
    source: &str,
    relative: &str,
    blob: &Blob,
    offline: bool,
) -> Result<Fetched> {
    let pin = &blob.sha256;
    ensure!(
        valid_hex(pin) && (1..=lite_bundle::MAX_ARCHIVE).contains(&blob.bytes),
        "Invalid Lite cache blob identity"
    );
    let dir = cache.join("blobs");
    directory(&dir)?;
    let _guard = lock(&dir.join(format!("{pin}.lock")))?;
    let path = dir.join(format!("{pin}.ccl"));
    if existing(&path)?.is_some() {
        ensure!(
            matches_blob(&path, blob)?,
            "Lite cache blob digest or size mismatch: {pin}"
        );
        return Ok(Fetched {
            path,
            transferred: 0,
            hit: true,
        });
    }
    ensure!(!offline, "Offline Lite cache miss: {pin}");

    let part = dir.join(format!("{pin}.part"));
    let mut file = writable(&part)?;
    let start = file.metadata()?.len();
    ensure!(start <= blob.bytes, "Oversized partial Lite blob: {pin}");
    // Interrupted streams retain their prefix. A crash between sync and
    // publication can also leave a complete file, requiring only verification.
    let transferred = if start == blob.bytes {
        0
    } else {
        transport::download(source, relative, &mut file, blob.bytes)?
    };
    file.sync_all()?;
    drop(file);
    // Reopen and check the name being published, even after a long transfer.
    if !matches_blob(&part, blob)? {
        // A bad prefix cannot be repaired by requesting the same suffix.
        fs::remove_file(&part)?;
        bail!("Downloaded Lite blob digest or size mismatch: {pin}");
    }
    TempPath::try_from_path(part)?.persist_noclobber(&path)?;
    Ok(Fetched {
        path,
        transferred,
        hit: false,
    })
}

/// Cache the full SDK once for all single-hop deltas. The caller has already
/// fetched the signed base archive. No installed project is used as a donor.
pub(crate) fn base(cache: &Path, archive: &Path, kit: &Kit) -> Result<PathBuf> {
    let entry = kit
        .profiles
        .get(&kit.base)
        .context("Missing Lite kit base")?;
    let pin = &entry.archive_sha256;
    ensure!(
        entry.base_sha256.is_none() && valid_hex(pin),
        "Invalid Lite cache base"
    );
    let dir = cache.join("bases");
    directory(&dir)?;
    let _guard = lock(&dir.join(format!("{pin}.lock")))?;
    let path = dir.join(pin);
    if let Some(meta) = existing(&path)? {
        ensure!(meta.is_dir(), "Invalid cached Lite base directory");
        lite_bundle::verify_tree(&path, &entry.tree_sha256, entry.installed_bytes, |file| {
            regular(file).map(drop)
        })?;
        check_base_manifest(&path, kit, entry)?;
        return Ok(path);
    }
    let stage = tempfile::tempdir_in(&dir)?;
    let unpacked = stage.path().join("sdk");
    let receipt = lite_bundle::install(archive, &unpacked, None, pin)?;
    ensure!(
        receipt["tree_sha256"] == entry.tree_sha256
            && receipt["archive_bytes"] == entry.archive_bytes
            && receipt["installed_bytes"] == entry.installed_bytes,
        "Lite base archive differs from registry"
    );
    check_base_manifest(&unpacked, kit, entry)?;
    TempPath::try_from_path(unpacked)?.persist_noclobber(&path)?;
    Ok(path)
}
