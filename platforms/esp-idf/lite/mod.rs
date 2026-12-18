//! ESP-IDF Lite profiles bind fixed SDK inputs to editable application sources.
//! Native IDF remains the reference. Never fall back after an integrity error.
pub mod binary;
mod compiler;
pub mod convert;
pub mod diagnostics;
pub mod headers;
pub mod integrity;
pub mod ldgen;
pub mod link;
pub mod object_cache;
mod profile;
mod replay;
pub mod source;

use crate::util::*;
use anyhow::{ensure, Context, Result};
use profile::Profile;
use serde_json::json;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    time::Instant,
};

// V2 binds the selected variant explicitly, including null for targets
// without variants. An absent field must never match a null selection.
const MANIFEST_SCHEMA: u64 = 2;
// Compiler staging and ldgen both depend on this specific SDK release.
const IDF_VERSION: &str = "6.0.2";

fn host() -> String {
    format!("{}-{}", env::consts::ARCH, env::consts::OS)
}

fn supported_toolchain(tc: &J) -> bool {
    tc["status"] == "passed"
        && tc["version"]
            .as_str()
            .is_some_and(|v| super::version_matches(v, IDF_VERSION))
        && tc["compiler"].as_str().is_some_and(|line| {
            line.split([' ', '(', ')'])
                .any(|part| part == "esp-15.2.0_20251204")
        })
}

/// Check only what the selected export declares. Capture still has to verify
/// the real toolchain, single-source compile recipe, image and replay.
pub(super) fn candidate(target: &J, inputs: &Graph) -> Result<()> {
    let example = s(&target["examples"][0])?;
    profile::check_declaration(&target["toolchain"], example)?;
    // Capture checks a full native factory BIN receipt before staging.
    ensure!(
        target["firmware"]["formats"] == json!(["bin"]),
        "Missing factory BIN profile for Lite capture"
    );
    let base = format!("{}/examples/{example}", s(&target["path"])?);
    for file in [
        "CMakeLists.txt",
        "main/CMakeLists.txt",
        "main/main.c",
        "sdkconfig.defaults",
    ] {
        ensure!(
            inputs.files.contains_key(&format!("{base}/{file}")),
            "Missing Lite example input: {file}"
        );
    }
    if let Some(variant) = target["selected_variant"].as_str() {
        let profile = &target["variants"][variant]["configuration"]["profile"];
        ensure!(
            profile
                .as_str()
                .is_some_and(|path| inputs.files.contains_key(path)),
            "Missing Lite variant profile for {variant}"
        );
    }
    Ok(())
}

pub(super) fn capture(root: &Path, lock: &J, dest: &Path) -> Result<J> {
    let profile = Profile::new(root, lock)?;
    ensure!(
        profile.files.len() == 1,
        "Lite capture requires the original single-source profile"
    );
    let ex = profile.example;
    let build = profile.build_dir(root)?;
    let desc = read(&safe(&build, "project_description.json")?)?;
    let sdk = PathBuf::from(env::var_os("IDF_PATH").context("Activate ESP-IDF")?).canonicalize()?;
    let tc = &lock["resolved_toolchain"];
    let config = profile.project()?.join("sdkconfig");
    ensure!(
        supported_toolchain(tc)
            && desc["target"] == profile.target["toolchain"]["target"]
            && desc["project_name"] == ex
            && Path::new(s(&desc["project_path"])?).canonicalize()? == profile.project()?
            && Path::new(s(&desc["build_dir"])?).canonicalize()? == build
            && Path::new(s(&desc["idf_path"])?).canonicalize()? == sdk
            && Path::new(s(&desc["config_file"])?).canonicalize()? == config
            && read(&safe(&build, "config/sdkconfig.json")?)?["APP_REPRODUCIBLE_BUILD"] == true,
        "Expected the selected ESP-IDF project with the pinned compiler and CONFIG_APP_REPRODUCIBLE_BUILD=y"
    );
    // Check actual BSP compile definitions and the CMake variant again. A
    // valid receipt does not bind every file in the working build directory.
    super::verify_composition(root, &profile.target, ex, profile.variant, &build)?;
    let gcc = Path::new(s(&desc["c_compiler"])?);
    compiler::stage(gcc, &dest.join("compiler")).context("Stage Xtensa toolchain")?;
    let compile = headers::stage(&build, &sdk, root, dest).context("Capture compile recipe")?;
    let link = link::stage(&build, &sdk, dest).context("Capture link recipe")?;
    let image = binary::stage(&build, dest, ex).context("Capture application image")?;
    ldgen::stage(&build, &sdk, root, dest).context("Prove linker script invariance")?;
    let tree = integrity::tree(dest)?;
    let reference = binary::verify(&build, ex)?;
    let manifest = json!({"schema_version":MANIFEST_SCHEMA,"target":lock["target"],"example":ex,"variant":profile.variant,
        "fixed_digest":profile.fixed,
        "host":host(),"toolchain":tc,"cli":lock["cli"],"sdkconfig_sha256":digest(&config)?,
        "source_sha256":profile.source_hash,"reference":reference,
        "recipe":{"compile":compile,"link":link,"image":image},"tree":tree});
    write(&dest.join("manifest.json"), &manifest)?;
    // A successful full receipt alone cannot prove the staged link recipe.
    // Rebuild from staged files only and reject any byte of divergence.
    let trial = tempfile::tempdir()?;
    let mut timings = object();
    let actual = replay::compile(&profile, dest, &manifest, trial.path(), &mut timings, None)?;
    ensure!(
        actual == reference,
        "Native replay differs from reference for {ex}. Full ELF {} BIN {}, Lite ELF {} BIN {}",
        reference["elf_sha256"],
        reference["sha256"],
        actual["elf_sha256"],
        actual["sha256"]
    );
    integrity::verify(dest, &tree)?;
    Ok(
        json!({"status":"passed","target":lock["target"],"example":ex,"variant":profile.variant,
        "host":host(),"sha256":digest(&dest.join("manifest.json"))?,
        "fixed_digest":profile.fixed,"image":reference,"timings_ms":timings,"device_verification":"not_run"}),
    )
}

pub(super) fn pinned(package: &Path, pin: &str) -> Result<J> {
    let path = package.join("manifest.json");
    ensure!(
        path.symlink_metadata()?.is_file() && fs::metadata(&path)?.len() <= 16 * 1024 * 1024,
        "Invalid Lite manifest"
    );
    let mut bytes = Vec::new();
    crate::lite_bundle::regular(&path)?
        .take((16 << 20) + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 16 << 20, "Oversized Lite manifest");
    ensure!(hash(&bytes) == pin, "Lite manifest SHA-256 mismatch");
    parse(std::str::from_utf8(&bytes)?)
}

fn validated(profile: &Profile, lock: &J, package: &Path, pin: &str) -> Result<(PathBuf, J)> {
    let ex = profile.example;
    ensure!(!package.is_symlink(), "Invalid Lite package directory");
    let package = package.canonicalize().context("Missing Lite package")?;
    let manifest = pinned(&package, pin)?;
    ensure!(
        manifest["schema_version"] == MANIFEST_SCHEMA && manifest["host"] == host(),
        "Incompatible Lite host or schema"
    );
    if manifest["target"] != lock["target"]
        || manifest["example"] != ex
        || manifest.get("variant") != lock.get("variant")
        || manifest["fixed_digest"] != profile.fixed
    {
        return Err(unsupported(
            "The Target, example, variant and fixed inputs outside editable application sources require a matching profile or explicit full build",
        ));
    }
    integrity::verify(&package, &manifest["tree"]).context("Lite package integrity failure")?;
    ensure!(
        manifest["cli"] == lock["cli"] && supported_toolchain(&manifest["toolchain"]),
        "Incompatible producer CLI or compiler"
    );
    let config = profile.project()?.join("sdkconfig");
    ensure!(
        !config.is_symlink(),
        "Generated sdkconfig must not be a symlink"
    );
    if config.try_exists()? {
        ensure!(
            config.is_file() && digest(&config)? == manifest["sdkconfig_sha256"],
            "Generated sdkconfig differs from Lite profile"
        );
    }
    Ok((package, manifest))
}

fn selection(lock: &J, manifest: &J, pin: &str) -> J {
    json!({"status":"passed","backend":"lite","host":host(),"example":lock["example"],"target":lock["target"],
        "variant":lock["variant"],
        "manifest_sha256":pin,"fixed_digest":manifest["fixed_digest"],"toolchain":manifest["toolchain"],"cli":lock["cli"]})
}

pub(super) fn inspect(
    root: &Path,
    lock: &J,
    package: &Path,
    pin: &str,
    original: bool,
) -> Result<J> {
    let profile = Profile::new(root, lock)?;
    let (_, manifest) = validated(&profile, lock, package, pin)?;
    let mut selected = selection(lock, &manifest, pin);
    if manifest["source_sha256"] == profile.source_hash {
        // Also bind an unedited application to the producer's authenticated
        // image at factory delivery, independently of the local build cache.
        selected["reference_image"] = manifest["reference"].clone();
    }
    if original {
        ensure!(
            manifest["source_sha256"] == profile.source_hash,
            "Original Lite source digest mismatch"
        );
        selected["bin_sha256"] = json!(s(&manifest["reference"]["sha256"])?);
        // Kit creation compares the verified compiler contents across
        // profiles, including executable permissions and runtime libraries.
        let mut compiler = object();
        for (path, record) in obj(&manifest["tree"])? {
            if path.starts_with("compiler/") {
                compiler[path] = record.clone();
            }
        }
        selected["compiler_sha256"] = json!(identity(&compiler));
    }
    Ok(selected)
}

pub(super) fn build(root: &Path, lock: &J, package: &Path, pin: &str, previous: &J) -> Result<J> {
    let start = Instant::now();
    let profile = Profile::new(root, lock)?;
    let ex = profile.example;
    let (package, manifest) = validated(&profile, lock, package, pin)?;
    let bound = &lock["resolved_toolchain"];
    if bound["backend"] == "lite" {
        let mut expected = selection(lock, &manifest, pin);
        expected["archive_sha256"] = bound["archive_sha256"].clone();
        ensure!(bound == &expected, "Lite toolchain differs from lock");
    }
    let mut timings = json!({"preflight":start.elapsed().as_millis()});
    let key = crate::lite::build_key(root, pin, lock);
    let cache = root.join(".codecraft/lite");
    ensure!(!cache.is_symlink(), "Invalid Lite cache");
    fs::create_dir_all(&cache)?;
    // Keep a single BIN per pinned profile, even after thousands of edits.
    let bin = cache.join(format!("{pin}.bin"));
    let hit = crate::lite::matches_build(previous, lock, &manifest["toolchain"], pin, &key, &bin)
        && bin.try_exists()?;
    let verify_reference = |image: &J| -> Result<()> {
        if profile.source_hash == manifest["source_sha256"] {
            ensure!(image == &manifest["reference"], "Reference image mismatch");
        }
        Ok(())
    };
    let image = if hit {
        ensure!(
            !bin.is_symlink() && digest(&bin)? == previous["image"]["sha256"],
            "Cached image integrity failure"
        );
        verify_reference(&previous["image"])?;
        previous["image"].clone()
    } else {
        let work = tempfile::tempdir_in(&cache)?;
        let prior = if previous["manifest_sha256"] == pin {
            previous
        } else {
            &J::Null
        };
        let image = replay::compile(
            &profile,
            &package,
            &manifest,
            work.path(),
            &mut timings,
            Some((root, prior)),
        )?;
        verify_reference(&image)?;
        integrity::verify(&package, &manifest["tree"])
            .context("Lite package changed during compilation")?;
        ensure!(
            pinned(&package, pin)? == manifest,
            "Lite manifest changed during compilation"
        );
        let ready = work.path().join("build").join(format!("{ex}.bin"));
        fs::rename(ready, &bin)?;
        image
    };
    ensure!(
        digest(&bin)? == image["sha256"],
        "Published image digest mismatch"
    );
    let objects = if hit {
        previous["objects"].clone()
    } else {
        timings
            .as_object_mut()
            .and_then(|t| t.remove("objects"))
            .unwrap_or_default()
    };
    Ok(
        json!({"schema_version":1,"backend":"lite","status":"passed","target":lock["target"],"example":ex,
        "variant":profile.variant,
        "host":host(),"cli":lock["cli"],"source_digest":lock["source_digest"],"manifest_sha256":pin,
        "toolchain":manifest["toolchain"],"key":key,"cache_hit":hit,"bin":bin,"image":image,"timings_ms":timings,"objects":objects,
        "device_verification":"not_run"}),
    )
}
