//! The catalog pin authenticates the exact bytes consumed by list and start.
use super::{check_name, host, Entry, Kit, SCHEMA_VERSION};
use crate::{
    lite_bundle::{regular, MAX_ARCHIVE, MAX_TREE},
    lite_index::valid_hex,
    project::cli_identity,
    util::{hash, obj, parse, J},
};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env,
    io::{self, Read},
    path::Path,
};

const MAX_CATALOG_BYTES: u64 = 64 << 10;

pub(super) fn common_target(profiles: &BTreeMap<String, Entry>) -> Option<String> {
    let mut entries = profiles.values();
    let first = &entries.next()?.target;
    entries
        .all(|entry| entry.target == *first)
        .then(|| first.clone())
}

fn component(value: &str) -> Result<()> {
    check_name(value)?;
    // Keep the separator unambiguous even at the boundary of two components.
    ensure!(
        !value.contains("--") && !value.starts_with('-') && !value.ends_with('-'),
        "Invalid Lite kit profile component"
    );
    Ok(())
}

pub(crate) fn check_identity(
    name: &str,
    target: &str,
    example: &str,
    variant: Option<&str>,
    single_target: bool,
) -> Result<()> {
    check_name(name)?;
    let (stack, board) = target.split_once('/').context("Invalid Lite kit target")?;
    component(stack).context("Invalid Lite kit stack")?;
    component(board).context("Invalid Lite kit target")?;
    component(example).context("Invalid Lite kit example")?;
    let qualified = if let Some(id) = variant {
        component(id).context("Invalid Lite kit variant")?;
        // Match the Target manifest's lowercase variant IDs.
        ensure!(
            id.as_bytes()[0].is_ascii_lowercase() && !id.bytes().any(|b| b.is_ascii_uppercase()),
            "Invalid Lite kit variant"
        );
        format!("{board}--{id}--{example}")
    } else {
        format!("{board}--{example}")
    };
    ensure!(
        name == qualified || (single_target && variant.is_none() && name == example),
        "Invalid Lite kit profile identity for {name}, expected {qualified}"
    );
    Ok(())
}

fn validate_identities(kit: &Kit, base: &Entry) -> Result<()> {
    let mut names = HashSet::new();
    for name in kit.profiles.keys() {
        ensure!(
            names.insert(name.to_ascii_lowercase()),
            "Ambiguous Lite kit profile name: {name}"
        );
    }

    let target = common_target(&kit.profiles);
    let mut identities = HashSet::new();
    let mut variants = HashMap::new();
    let stack = base.target.split('/').next();
    for (name, entry) in &kit.profiles {
        check_identity(
            name,
            &entry.target,
            &entry.example,
            entry.variant.as_deref(),
            target.is_some(),
        )?;
        ensure!(
            entry.target.split('/').next() == stack,
            "Invalid Lite kit stack for profile {name}"
        );
        ensure!(
            identities.insert((
                entry.target.to_ascii_lowercase(),
                entry.example.to_ascii_lowercase(),
                entry.variant.as_deref()
            )),
            "Duplicate Lite kit profile identity for {name}"
        );
        let has_variant = entry.variant.is_some();
        ensure!(
            variants
                .insert(&entry.target, has_variant)
                .is_none_or(|prior| prior == has_variant),
            "Inconsistent Lite kit variant selection for {}",
            entry.target
        );
    }
    ensure!(kit.target == target, "Lite kit target mismatch");
    Ok(())
}

fn validate(kit: &Kit) -> Result<()> {
    ensure!(kit.host == host(), "Lite kit host mismatch");
    ensure!(
        (1..=64).contains(&kit.profiles.len()),
        "A Lite kit requires 1 to 64 profiles"
    );
    let base = kit
        .profiles
        .get(&kit.base)
        .context("Missing Lite kit base")?;
    validate_identities(kit, base)?;
    for (name, entry) in &kit.profiles {
        for digest in [
            &entry.archive_sha256,
            &entry.manifest_sha256,
            &entry.tree_sha256,
            &entry.lock_sha256,
            &entry.bin_sha256,
        ] {
            ensure!(
                valid_hex(digest),
                "Invalid SHA-256 digest for Lite kit profile {name}"
            );
        }
        let expected = (name != &kit.base).then_some(&base.tree_sha256);
        ensure!(
            entry.base_sha256.as_ref() == expected && expected != Some(&entry.tree_sha256),
            "Invalid Lite kit base for profile {name}"
        );
        ensure!(
            (1..=MAX_ARCHIVE).contains(&entry.archive_bytes)
                && (1..=MAX_TREE).contains(&entry.installed_bytes),
            "Invalid Lite kit sizes for profile {name}"
        );
    }
    ensure!(
        cli_identity()?["sha256"] == kit.cli_sha256,
        "Lite kit CLI digest mismatch"
    );
    Ok(())
}

/// Both local kits and signed registries must pass a duplicate-free document
/// from util::parse. Serde alone would silently accept omitted Option fields.
pub(crate) fn validate_document(document: J) -> Result<Kit> {
    ensure!(
        document["schema_version"] == SCHEMA_VERSION,
        "Unknown Lite kit schema"
    );
    ensure!(document.get("target").is_some(), "Missing Lite kit target");
    for entry in obj(&document["profiles"])?.values() {
        for field in ["base_sha256", "variant"] {
            ensure!(entry.get(field).is_some(), "Missing Lite kit {field}");
        }
    }
    let kit: Kit = serde_json::from_value(document)?;
    validate(&kit)?;
    Ok(kit)
}

pub(crate) fn load(root: &Path, pin: &str) -> Result<Kit> {
    let mut bytes = Vec::new();
    regular(&root.join("kit.json"))?
        .take(MAX_CATALOG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_CATALOG_BYTES,
        "Lite kit catalog too large"
    );
    ensure!(hash(&bytes) == pin, "Lite kit catalog digest mismatch");
    let kit = validate_document(parse(std::str::from_utf8(&bytes)?)?)?;

    // The user can invoke a trusted CLI outside the kit. Check the supplied
    // copy as well, bounding its read by the size of the running executable.
    let size = env::current_exe()?.metadata()?.len();
    let bundled = regular(&root.join(format!("codecraft{}", env::consts::EXE_SUFFIX)))?;
    let mut digest = Sha256::new();
    let count = io::copy(&mut bundled.take(size + 1), &mut digest)?;
    ensure!(
        count == size && format!("{:x}", digest.finalize()) == kit.cli_sha256,
        "Bundled Lite kit CLI digest mismatch"
    );
    Ok(kit)
}
