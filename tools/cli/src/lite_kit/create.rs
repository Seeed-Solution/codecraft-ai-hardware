//! Build a local kit without running any of the supplied SDK tools.
use super::{
    archive, check_name, checked_dir, export, host, project, schema, Entry, Kit, SCHEMA_VERSION,
};
use crate::{
    lite, lite_bundle,
    util::{digest, hash, identity, s, J},
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(super) fn destination(input: &Path, output: &Path) -> Result<PathBuf> {
    let name = output.file_name().context("Expected a new kit path")?;
    let parent = checked_dir(
        output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    ensure!(!parent.starts_with(input), "Kit output inside input");
    let path = parent.join(name);
    path.to_str().context("Expected a UTF-8 kit path")?;
    ensure!(
        matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound),
        "Kit output already exists or is unavailable"
    );
    Ok(path)
}

fn delta_profiles(input: &Path, base: &str) -> Result<impl Iterator<Item = String>> {
    let mut names = BTreeMap::new();
    for entry in fs::read_dir(input)? {
        ensure!(names.len() < 64, "Too many kit profiles");
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid kit profile name"))?;
        check_name(&name)?;
        ensure!(
            names
                .insert(name.to_ascii_lowercase(), name.clone())
                .is_none(),
            "Ambiguous kit profile name: {name}"
        );
        let dir = checked_dir(&entry.path())?;
        for child in fs::read_dir(&dir)? {
            ensure!(
                matches!(child?.file_name().to_str(), Some("project" | "package")),
                "Unexpected entry in kit profile {name}"
            );
        }
    }
    ensure!(
        names.remove(&base.to_ascii_lowercase()).as_deref() == Some(base),
        "Missing kit base profile"
    );
    Ok(names.into_values())
}

pub(super) fn pack_profile(
    source: &Path,
    package: &Path,
    name: &str,
    root: &Path,
    base: Option<&Path>,
    unpacked: &Path,
) -> Result<(String, Entry)> {
    let source = checked_dir(source)?;
    let package = checked_dir(package)?;
    let app = project(root, name);
    let lock = export::copy(&source, &app)?;
    let target = s(&lock["target"])?;
    let example = s(&lock["example"])?;
    let variant = lock["variant"].as_str();
    // The final catalog check restricts short names to single-target kits.
    schema::check_identity(name, target, example, variant, true)?;
    let toolchain = &lock["resolved_toolchain"];
    ensure!(
        toolchain["status"] == "not_run" && toolchain.get("backend").is_none(),
        "Kit examples require a fresh project without a selected toolchain"
    );

    let mut bytes = Vec::new();
    lite_bundle::regular(&package.join("manifest.json"))?
        .take((16 << 20) + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 16 << 20, "Oversized Lite manifest");
    let manifest_sha256 = hash(&bytes);
    let inspected = lite::inspect_original(&source, &package, &manifest_sha256)?;
    lite::check_profile(&inspected, &lock)?;
    // The same version string can describe different compiler files. Bind
    // both the native toolchain record and the platform's compiler inventory.
    let toolchain_id = identity(&json!([
        inspected["toolchain"],
        s(&inspected["compiler_sha256"])?,
    ]));
    let path = archive(root, name);
    let packed = lite_bundle::pack(&package, &path, base)?;
    let pin = s(&packed["sha256"])?;
    // Check the exact source and SDK a consumer will see. A delta must
    // reconstruct against the unpacked full archive from this same kit.
    ensure!(
        lite_bundle::install(&path, unpacked, base, pin)? == packed
            && lite::inspect_original(&app, unpacked, &manifest_sha256)? == inspected,
        "Kit archive or project differs from the inspected inputs"
    );
    let entry = Entry {
        target: target.to_owned(),
        example: example.to_owned(),
        variant: variant.map(str::to_owned),
        archive_sha256: pin.to_owned(),
        manifest_sha256,
        tree_sha256: s(&packed["tree_sha256"])?.to_owned(),
        base_sha256: serde_json::from_value(packed["base_sha256"].clone())?,
        lock_sha256: digest(&app.join("codecraft.lock"))?,
        archive_bytes: packed["archive_bytes"]
            .as_u64()
            .context("Missing archive size")?,
        installed_bytes: packed["installed_bytes"]
            .as_u64()
            .context("Missing installed size")?,
        bin_sha256: s(&inspected["bin_sha256"])?.to_owned(),
    };
    Ok((toolchain_id, entry))
}

pub(super) fn run(input: &Path, base: &str, output: &Path) -> Result<J> {
    check_name(base)?;
    let input = checked_dir(input)?;
    let output = destination(&input, output)?;
    let deltas = delta_profiles(&input, base)?;
    assemble(&output, base, deltas, |name, root, parent, unpacked| {
        let dir = input.join(name);
        pack_profile(
            &dir.join("project"),
            &dir.join("package"),
            name,
            root,
            parent,
            unpacked,
        )
    })
}

pub(super) fn stage(output: &Path) -> Result<tempfile::TempDir> {
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir_in(output.parent().context("Missing kit parent")?)
        .context("Create private Lite kit staging directory")
}

/// Share the kit writer between captured SDKs and repacked selections.
/// Reuse the same output verification directory for every delta.
pub(super) fn assemble(
    output: &Path,
    base: &str,
    deltas: impl Iterator<Item = String>,
    pack: impl Fn(&str, &Path, Option<&Path>, &Path) -> Result<(String, Entry)>,
) -> Result<J> {
    let stage = stage(output)?;
    let root = stage.path().join("kit");
    fs::create_dir_all(root.join("packages"))?;
    fs::create_dir(root.join("examples"))?;
    let cli = root.join(format!("codecraft{}", env::consts::EXE_SUFFIX));
    fs::copy(env::current_exe()?, &cli)?;
    let donor = stage.path().join("base");
    let (toolchain_id, full) =
        pack(base, &root, None, &donor).with_context(|| format!("Prepare kit base {base}"))?;
    let mut profiles = BTreeMap::from([(base.to_owned(), full)]);
    let delta = stage.path().join("delta");
    for name in deltas {
        let (id, entry) = pack(&name, &root, Some(&donor), &delta)
            .with_context(|| format!("Prepare kit profile {name}"))?;
        ensure!(
            id == toolchain_id,
            "Mixed kit toolchains for {base} and {name}"
        );
        fs::remove_dir_all(&delta)?;
        profiles.insert(name, entry);
    }
    let kit = Kit {
        schema_version: SCHEMA_VERSION,
        host: host(),
        target: schema::common_target(&profiles),
        cli_sha256: digest(&cli)?,
        base: base.to_owned(),
        profiles,
    };
    let catalog = serde_json::to_vec_pretty(&kit)?;
    let kit_sha256 = hash(&catalog);
    fs::write(root.join("kit.json"), catalog)?;
    schema::load(&root, &kit_sha256)?;
    // Only the finished kit moves. The private staging guard owns all
    // verification trees and cleans up the entire attempt on failure.
    tempfile::TempPath::try_from_path(root)?.persist_noclobber(output)?;
    Ok(
        json!({"status":"passed","kit_sha256":kit_sha256,"profile_count":kit.profiles.len(),
        "target":kit.target,"base":kit.base,
        "archive_bytes":kit.profiles.values().map(|p| p.archive_bytes).sum::<u64>(),
        "installed_bytes":kit.profiles.values().map(|p| p.installed_bytes).sum::<u64>(),
        "output":output,"device_verification":"not_run"}),
    )
}
