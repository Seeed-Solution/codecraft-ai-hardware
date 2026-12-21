//! Copy a reviewed application into the kit producer's private staging directory.
use crate::{
    lite, lite_bundle,
    util::{obj, parse, J},
};
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

pub(crate) fn copy(source: &Path, dest: &Path) -> Result<J> {
    let source = super::checked_dir(source)?;
    let parent = super::checked_dir(dest.parent().context("Missing kit examples directory")?)?;
    ensure!(
        !parent.starts_with(&source),
        "Kit output inside application"
    );

    // Preserve the original bytes, including whitespace covered by the kit pin.
    let mut original = String::new();
    lite_bundle::regular(&source.join("codecraft.lock"))?.read_to_string(&mut original)?;
    let lock = parse(&original)?;
    let files = obj(&lock["files"])?;
    // Project verification reads the profile and explicit graph inputs too.
    // Check those paths before allowing the verifier to open them.
    ensure!(
        files.contains_key("project.yaml")
            && !files.contains_key("codecraft.lock")
            && obj(&lock["dependency_graph"]["files"])?
                .keys()
                .all(|name| files.contains_key(name)),
        "Incomplete or invalid application inventory"
    );
    for name in files.keys() {
        lite_bundle::validate_name(name)?;
        let path = source.join(name);
        ensure!(
            path.canonicalize()? == path && path.symlink_metadata()?.is_file(),
            "Redirected or non-regular kit input: {name}"
        );
    }
    ensure!(
        lite::checked_lock(&source)? == lock,
        "Application lock changed"
    );

    fs::create_dir(dest)?;
    File::create_new(dest.join("codecraft.lock"))?.write_all(original.as_bytes())?;
    for name in files.keys() {
        let output = dest.join(name);
        fs::create_dir_all(output.parent().context("Missing application file parent")?)?;
        let mut input = lite_bundle::regular(&source.join(name))?;
        io::copy(&mut input, &mut File::create_new(output)?)?;
    }
    ensure!(
        lite::checked_lock(dest)? == lock,
        "Exported application lock changed"
    );
    Ok(lock)
}
