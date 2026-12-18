//! Optional local content sharing. Setup authenticates a complete private
//! extraction first. No CAS object is a source of trust or a runtime dependency.
//! Every workspace retains independent files, including their execute bits.
use crate::{lite_bundle, util::J};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

pub(crate) const RECORD: &str = ".codecraft/lite-store.json";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stats {
    manifest_sha256: String,
    enabled: bool,
    files: u64,
    inserted_bytes: u64,
    reused_bytes: u64,
    cloned_bytes: u64,
}

/// Display-only, never used to select an SDK or skip verification.
pub(crate) fn telemetry(root: &Path, manifest_sha256: &str) -> Option<J> {
    let file = lite_bundle::regular(&root.join(RECORD)).ok()?;
    if file.metadata().ok()?.len() > 1024 {
        return None;
    }
    let stats: Stats = serde_json::from_reader(file.take(1025)).ok()?;
    if stats.manifest_sha256 != manifest_sha256
        || stats.cloned_bytes > lite_bundle::MAX_TREE
        || stats.reused_bytes.checked_add(stats.inserted_bytes)? != stats.cloned_bytes
    {
        return None;
    }
    serde_json::to_value(stats).ok()
}

pub(crate) fn share(
    root: &Path,
    stage: &Path,
    manifest_sha256: &str,
    base: Option<&Path>,
) -> anyhow::Result<J> {
    let stats = Stats {
        manifest_sha256: manifest_sha256.into(),
        ..Stats::default()
    };
    #[cfg(target_os = "macos")]
    let stats = mac::share(stats, root, stage, base)?;
    #[cfg(not(target_os = "macos"))]
    let _ = (root, stage, base);
    Ok(serde_json::to_value(stats)?)
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Stats;
    use crate::{
        lite_bundle, lite_index,
        util::{hash, obj, parse, s},
    };
    use anyhow::{ensure, Context, Result};
    use sha2::{Digest, Sha256};
    use std::{
        env,
        ffi::CString,
        fs::{self, File, Permissions},
        io::{self, Read},
        os::{
            fd::AsRawFd,
            macos::fs::MetadataExt as _,
            unix::fs::{DirBuilderExt, MetadataExt as _, OpenOptionsExt, PermissionsExt},
        },
        path::{Component, Path, PathBuf},
    };
    use tempfile::TempPath;

    // Avoid thousands of filesystem transactions for tiny headers. Includes
    // the compiler, link tools and large static libraries across profiles.
    const MIN_FILE: u64 = 64 * 1024;

    fn location() -> Option<PathBuf> {
        match env::var_os("CODECRAFT_LITE_STORE") {
            Some(v) => (!v.is_empty()).then(|| v.into()),
            None => env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join(".codecraft/store")),
        }
    }

    fn objects(path: &Path, app: &Path, base: Option<&Path>) -> Result<(PathBuf, File)> {
        ensure!(
            path.is_absolute()
                && path.parent().is_some()
                && !path.components().any(|v| v == Component::ParentDir),
            "Expected an absolute Lite store path"
        );
        let path = path.components().as_path();
        for other in [Some(app), base].into_iter().flatten() {
            ensure!(
                !other.starts_with(path) && !path.starts_with(other),
                "Lite store must be separate from project and base"
            );
        }
        let dir = path.join("objects");
        let mut cursor = PathBuf::new();
        for component in dir.components() {
            cursor.push(component);
            if !matches!(component, Component::Normal(_)) {
                continue;
            }
            if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&cursor) {
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e.into());
                }
            }
            let meta = cursor.symlink_metadata()?;
            // Reject aliases before creating any child under them, including
            // differently cased references to an app on case-insensitive APFS.
            ensure!(
                meta.is_dir() && cursor.canonicalize()? == cursor,
                "Redirected or invalid directory in Lite store"
            );
            if cursor == path || cursor == dir {
                // SAFETY: geteuid takes no arguments and cannot fail.
                ensure!(
                    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
                    "Expected private, user-owned Lite store directories"
                );
            }
        }
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_DIRECTORY)
            .open(&dir)?;
        // No lock file or stale lock cleanup. The descriptor outlives all
        // installs below, including when two processes publish the same hash.
        fs2::FileExt::lock_exclusive(&handle)?;
        Ok((dir, handle))
    }

    fn regular(path: &Path, size: u64) -> Result<File> {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Symlink or invalid file in Lite store"
        );
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
            .open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() == size && meta.nlink() == 1,
            "Invalid Lite store size or hard link"
        );
        Ok(file)
    }

    // Only clone between local files on a supporting volume. Never emulate
    // sharing by linking project files to each other or to a writable cache.
    fn clone_to(source: &File, target: &Path) -> Result<bool> {
        let fd = source.as_raw_fd();
        // SAFETY: size-only xattr query on an open file descriptor.
        let attrs = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0, 0) };
        if attrs != 0 || source.metadata()?.st_flags() != 0 {
            return Ok(false);
        }
        let dst = CString::new(target.as_os_str().as_encoded_bytes())?;
        // Darwin sys/clonefile.h
        const CLONE_NOOWNERCOPY: u32 = 0x0002;
        const CLONE_NOFOLLOW_ANY: u32 = 0x0008;
        // SAFETY: live source and NUL-terminated path under a private tempdir.
        let rc = unsafe {
            libc::fclonefileat(
                fd,
                libc::AT_FDCWD,
                dst.as_ptr(),
                CLONE_NOOWNERCOPY | CLONE_NOFOLLOW_ANY,
            )
        };
        if rc == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error();
        if matches!(
            e.raw_os_error(),
            Some(libc::EXDEV | libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL)
        ) {
            return Ok(false);
        }
        Err(e.into())
    }

    pub(super) fn share(
        mut stats: Stats,
        app: &Path,
        stage: &Path,
        base: Option<&Path>,
    ) -> Result<Stats> {
        let Some(path) = location() else {
            return Ok(stats);
        };
        let mut raw = Vec::new();
        lite_bundle::regular(&stage.join("manifest.json"))?
            .take((16 << 20) + 1)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() <= 16 << 20 && hash(&raw) == stats.manifest_sha256,
            "Lite store manifest changed"
        );
        let manifest = parse(std::str::from_utf8(&raw)?)?;
        let tree = obj(&manifest["tree"])?;
        if !tree
            .values()
            .any(|v| v["bytes"].as_u64().unwrap_or_default() >= MIN_FILE)
        {
            return Ok(stats);
        }
        let (dir, _guard) = objects(&path, app, base).context("Open private Lite store")?;
        let tmp = tempfile::tempdir_in(&dir)?;
        let local = tempfile::tempdir_in(stage.parent().context("Missing Lite staging parent")?)?;
        stats.enabled = true;
        for (name, record) in tree {
            let size = record["bytes"]
                .as_u64()
                .context("Missing Lite object size")?;
            if size < MIN_FILE {
                continue;
            }
            lite_bundle::validate_name(name)?;
            let digest = s(&record["sha256"])?;
            ensure!(
                size <= lite_bundle::MAX_FILE && lite_index::valid_hex(digest),
                "Invalid Lite store key"
            );
            let source = stage.join(name);
            let object = dir.join(digest);
            let original = regular(&source, size)?;
            let hit = match object.symlink_metadata() {
                Ok(_) => true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            let (donor, dest, mode) = if hit {
                let cached = regular(&object, size)?;
                let meta = cached.metadata()?;
                // SAFETY: geteuid takes no arguments and cannot fail.
                ensure!(
                    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o7777 == 0o400,
                    "Invalid Lite store permissions"
                );
                (
                    cached,
                    local.path().join("clone"),
                    original.metadata()?.mode() & 0o777,
                )
            } else {
                (original, tmp.path().join("clone"), 0o400)
            };
            if !clone_to(&donor, &dest)? {
                continue;
            }
            // Hash the clone, not the donor, so a raced cache replacement
            // can never put unverified bytes into a project or the store.
            let copy = regular(&dest, size)?;
            let mut sha = Sha256::new();
            let n = io::copy(&mut (&copy).take(size + 1), &mut sha)?;
            ensure!(
                n == size && format!("{:x}", sha.finalize()) == digest,
                "Lite store content digest mismatch"
            );
            copy.set_permissions(Permissions::from_mode(mode))?;
            if hit {
                fs::rename(&dest, &source)?;
                stats.reused_bytes += size;
            } else {
                TempPath::try_from_path(dest)?.persist_noclobber(&object)?;
                stats.inserted_bytes += size;
            }
            stats.files += 1;
            stats.cloned_bytes += size;
        }
        Ok(stats)
    }
}
