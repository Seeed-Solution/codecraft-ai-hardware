//! A delta may borrow a sibling's SDK, but must never install into that project.
use super::{archive, checked_dir, Entry, Kit};
use crate::{
    lite_bundle,
    util::{hash, parse, J},
};
use anyhow::{ensure, Context, Result};
use std::{
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

fn installed(root: &Path, name: &str, pin: &str) -> Result<Option<PathBuf>> {
    let mut path = root.to_owned();
    for part in ["examples", name, ".codecraft", "lite-sdk", pin] {
        path.push(part);
        // Only an absent component permits a private unpack. In particular a
        // dangling symlink must fail even when the final SDK does not exist.
        match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(_) => checked_dir(&path)?,
        };
    }
    Ok(Some(path))
}

// The donor can belong to another board or variant. Validate it against its
// own entry without opening the sibling's project lock or running its tools.
pub(crate) fn check_manifest(path: &Path, kit: &Kit, base: &Entry) -> Result<()> {
    const LIMIT: u64 = 16 << 20;
    let mut bytes = Vec::new();
    lite_bundle::regular(&path.join("manifest.json"))?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT && hash(&bytes) == base.manifest_sha256,
        "Lite kit base manifest mismatch"
    );
    let manifest = parse(std::str::from_utf8(&bytes)?)?;
    base.check_profile(&manifest)
        .context("Lite kit base profile mismatch")?;
    ensure!(
        manifest["host"] == kit.host && manifest["cli"]["sha256"] == kit.cli_sha256,
        "Lite kit base host or CLI mismatch"
    );
    Ok(())
}

pub(crate) fn with_base(
    root: &Path,
    kit: &Kit,
    name: &str,
    action: impl FnOnce(Option<&Path>) -> Result<J>,
) -> Result<J> {
    let entry = kit.profiles.get(name).context("Unknown Lite kit profile")?;
    if name == kit.base {
        return action(None);
    }
    let base = kit
        .profiles
        .get(&kit.base)
        .context("Missing Lite kit base")?;
    ensure!(
        base.base_sha256.is_none() && entry.base_sha256.as_ref() == Some(&base.tree_sha256),
        "Lite kit base tree mismatch"
    );

    let use_base = |path: &Path| {
        check_manifest(path, kit, base)?;
        // Setup authenticates the entire tree against the pinned delta header
        // during both plan and apply, including on a cache hit.
        action(Some(path))
    };
    if let Some(path) = installed(root, &kit.base, &base.archive_sha256)? {
        return use_base(&path);
    }

    checked_dir(&root.join("packages"))?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".codecraft-base-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let temp = builder.tempdir_in(root)?;
    let path = temp.path().join("package");
    let receipt =
        lite_bundle::install(&archive(root, &kit.base), &path, None, &base.archive_sha256)?;
    ensure!(
        receipt["tree_sha256"] == base.tree_sha256
            && receipt["archive_bytes"] == base.archive_bytes
            && receipt["installed_bytes"] == base.installed_bytes,
        "Lite kit base archive differs from catalog"
    );
    let result = use_base(&path);
    temp.close()?;
    result
}
