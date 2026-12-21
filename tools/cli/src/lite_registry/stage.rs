//! Prepare an unsigned, local release from a pinned, unused kit.
use super::schema::{self, Blob, Index};
use crate::{
    lite_bundle,
    lite_kit::{archive, check, checked_dir, export, project, Entry},
    util::{digest, hash, s, J},
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};
use tempfile::TempPath;

fn stage_profile(
    root: &Path,
    name: &str,
    entry: &Entry,
    stage: &Path,
    blobs: &Path,
) -> Result<(Blob, String)> {
    let work = tempfile::tempdir_in(stage)?;
    let app = work.path().join("app");
    export::copy(&project(root, name), &app)?;
    let template = work.path().join("project.ccl");
    let packed = lite_bundle::pack(&app, &template, None)?;
    let blob = Blob {
        sha256: s(&packed["sha256"])?.to_owned(),
        bytes: packed["archive_bytes"]
            .as_u64()
            .context("Missing Lite project archive size")?,
    };
    let template_blob = blobs.join(format!("{}.ccl", blob.sha256));
    TempPath::try_from_path(template)?.persist_noclobber(&template_blob)?;

    // Inspect the project and SDK reconstructed from the actual release blobs.
    // The lock pin includes its original whitespace and import provenance.
    let restored = work.path().join("restored");
    ensure!(
        lite_bundle::install(&template_blob, &restored, None, &blob.sha256)? == packed
            && digest(&restored.join("codecraft.lock"))? == entry.lock_sha256,
        "Lite registry project archive or lock mismatch"
    );
    let sdk = blobs.join(format!("{}.ccl", entry.archive_sha256));
    let source = lite_bundle::regular(&archive(root, name))?;
    ensure!(
        io::copy(
            &mut source.take(entry.archive_bytes + 1),
            &mut File::create_new(&sdk)?,
        )? == entry.archive_bytes,
        "Lite SDK archive changed size"
    );
    // Keep just the verified base between profiles. Deltas never inherit
    // files from another delta, even across boards with the same example.
    let donor = stage.join("base");
    let delta = work.path().join("delta");
    let (base, unpacked) = if entry.base_sha256.is_some() {
        (Some(donor.as_path()), &delta)
    } else {
        (None, &donor)
    };
    let (toolchain, _) = check::roundtrip(&restored, &sdk, base, unpacked, entry)?;
    work.close()?;
    Ok((blob, toolchain))
}

pub(crate) fn run(
    kit: &Path,
    kit_sha256: &str,
    channel: &str,
    generation: u64,
    output: &Path,
    flat: bool,
) -> Result<J> {
    schema::validate_channel(channel)?;
    ensure!(generation > 0, "Invalid Lite registry generation");
    let root = checked_dir(kit.components().as_path())?;
    let output = lite_bundle::destination(output, &[&root])?;
    output.to_str().context("Expected a UTF-8 registry path")?;
    let kit = check::pristine(&root, kit_sha256)?;

    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(output.parent().context("Missing registry parent")?)?;
    let release = stage.path().join("release");
    let blobs = if flat {
        release.clone()
    } else {
        release.join("blobs")
    };
    fs::create_dir_all(&blobs)?;
    let prepare = |name: &str, entry: &Entry| {
        stage_profile(&root, name, entry, stage.path(), &blobs)
            .with_context(|| format!("Stage Lite registry profile {name}"))
    };
    let (full, toolchain) = prepare(&kit.base, &kit.profiles[&kit.base])?;
    let mut projects = BTreeMap::from([(kit.base.clone(), full)]);
    for (name, entry) in &kit.profiles {
        if name == &kit.base {
            continue;
        }
        let (blob, id) = prepare(name, entry)?;
        ensure!(
            id == toolchain,
            "Mixed Lite kit toolchains for {} and {name}",
            kit.base
        );
        projects.insert(name.clone(), blob);
    }

    let index = Index {
        schema_version: 1,
        channel: channel.to_owned(),
        generation,
        flat,
        kit,
        projects,
    };
    let bytes = serde_json::to_vec_pretty(&index)?;
    schema::parse_index(&bytes)?;
    fs::write(release.join("index.json"), &bytes)?;
    TempPath::try_from_path(release)?.persist_noclobber(&output)?;
    Ok(json!({
        "status": "passed", "output": output, "index_sha256": hash(&bytes),
        "flat": flat, "downloads": index.downloads(None),
        "kit_sha256": kit_sha256, "profile_count": index.projects.len(),
        "channel": channel, "generation": generation, "device_verification": "not_run",
    }))
}
