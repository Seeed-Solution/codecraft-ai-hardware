//! Derive a standalone board or profile distribution from a pinned, pristine
//! kit. The producer reconstructs the original donor, never the consumer.
use super::{archive, check, checked_dir, create, project};
use crate::util::J;
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{fs, path::Path};

pub(super) fn run(
    input: &Path,
    pin: &str,
    target: &str,
    example: Option<&str>,
    variant: Option<&str>,
    output: &Path,
) -> Result<J> {
    let input = checked_dir(input.components().as_path())?;
    let output = create::destination(&input, output)?;
    let kit = check::pristine(&input, pin)?;
    let selected = match example {
        Some(ex) => vec![kit.profile_for(target, ex, variant)?],
        None => {
            ensure!(variant.is_none(), "Specify an example for the variant");
            kit.profiles
                .iter()
                .filter(|(_, entry)| entry.target == target)
                .map(|(name, _)| name.as_str())
                .collect()
        }
    };
    let original = kit.base.as_str();
    let base = if selected.contains(&original) {
        original
    } else {
        *selected.first().context("Unknown Lite kit target")?
    };
    let deltas = selected
        .into_iter()
        .filter(|name| *name != base)
        .map(str::to_owned);

    // The source kit stays read-only. Its donor can belong to another board.
    // Retain it only in private staging, rebuilding one selected SDK at a time.
    let stage = create::stage(&output)?;
    let donor = stage.path().join("source-base");
    let delta = stage.path().join("source-delta");
    let (compiler, _) = check::roundtrip(
        &project(&input, original),
        &archive(&input, original),
        None,
        &donor,
        &kit.profiles[original],
    )?;
    let mut report = create::assemble(&output, base, deltas, |name, root, parent, unpacked| {
        let app = project(&input, name);
        let old = &kit.profiles[name];
        let sdk = if name == original {
            &donor
        } else {
            let (id, _) =
                check::roundtrip(&app, &archive(&input, name), Some(&donor), &delta, old)?;
            ensure!(
                id == compiler,
                "Mixed kit toolchains for {original} and {name}"
            );
            &delta
        };
        let (id, new) = create::pack_profile(&app, sdk, name, root, parent, unpacked)?;
        // Repacking can change archive bytes and base relationships only.
        ensure!(
            id == compiler
                && new.lock_sha256 == old.lock_sha256
                && new.manifest_sha256 == old.manifest_sha256
                && new.tree_sha256 == old.tree_sha256
                && new.installed_bytes == old.installed_bytes
                && new.bin_sha256 == old.bin_sha256,
            "Lite profile changed while selecting {name}"
        );
        if name != original {
            fs::remove_dir_all(&delta)?;
        }
        Ok((id, new))
    })?;
    report["source_kit_sha256"] = json!(pin);
    Ok(report)
}
