//! Relocatable C compiler, optional C++ frontend and C++ link driver for ESP-IDF v6.0.2.
//! The pinned Xtensa distribution comes from that release's tools/tools.json.
//! Keep the upstream notices. Staging is local only. Distribution also needs
//! a reviewed source offer for the tools covered by the GPL.
use anyhow::{ensure, Context, Result};
use std::{env::consts::EXE_SUFFIX, fs, path::Path};
use walkdir::WalkDir;

const CC1PLUS: &str = "libexec/gcc/xtensa-esp-elf/15.2.0/cc1plus";
const CXX_INCLUDE: &str = "xtensa-esp-elf/include/c++/15.2.0";

/// Capture is the only place where an environment variable selects tools.
/// At replay time the pinned, verified package determines language support.
fn capture_cxx() -> Result<bool> {
    match std::env::var("CODECRAFT_LITE_CXX") {
        Ok(value) if value == "1" => Ok(true),
        Ok(value) if value == "0" => Ok(false),
        Err(std::env::VarError::NotPresent) => Ok(false),
        _ => anyhow::bail!("Expected CODECRAFT_LITE_CXX=0 or 1"),
    }
}

pub(super) fn has_cxx(package: &Path) -> bool {
    let compiler = package.join("compiler");
    [
        format!("{CC1PLUS}{EXE_SUFFIX}"),
        format!("{CXX_INCLUDE}/array"),
    ]
    .iter()
    .all(|path| {
        compiler
            .join(path)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    })
}

/// Stage into a private directory owned by the caller's package transaction.
/// Only the ESP32-S3, non-LTO, -fno-rtti link profile is supported.
pub fn stage(gcc: &Path, dest: &Path) -> Result<()> {
    let gcc = gcc.canonicalize().context("Resolve Xtensa GCC")?;
    let bin = gcc.parent().context("Missing Xtensa bin directory")?;
    let root = bin.parent().context("Missing Xtensa installation root")?;
    ensure!(
        bin.ends_with("bin")
            && ["xtensa-esp-elf", "xtensa-esp32s3-elf"]
                .iter()
                .any(|prefix| gcc == bin.join(format!("{prefix}-gcc{EXE_SUFFIX}"))),
        "Expected an Espressif Xtensa GCC driver"
    );
    let metadata = crate::util::read(&root.join("package.json"))?;
    ensure!(
        metadata["name"] == "xtensa-esp-elf" && metadata["version"] == "15.2.0_20251204",
        "Expected xtensa-esp-elf esp-15.2.0_20251204"
    );
    fs::create_dir_all(dest)?;
    ensure!(
        !dest.is_symlink()
            && !dest.canonicalize()?.starts_with(root)
            && fs::read_dir(dest)?.next().is_none(),
        "Expected an empty compiler staging directory outside the toolchain"
    );

    // The S3 wrappers inject -mdynconfig and invoke the generic tools.
    // GCC locates its own assembler and linker under the target triple.
    let copy = |name: &str| copy_file(root, dest, Path::new(name));
    let cxx = capture_cxx()?;
    if cxx {
        copy(&format!("{CC1PLUS}{EXE_SUFFIX}"))?;
    }
    for tool in ["gcc", "g++", "ar", "ranlib", "nm"] {
        for prefix in ["xtensa-esp-elf", "xtensa-esp32s3-elf"] {
            copy(&format!("bin/{prefix}-{tool}{EXE_SUFFIX}"))?;
        }
    }
    for tool in ["as", "ld", "nm"] {
        copy(&format!("xtensa-esp-elf/bin/{tool}{EXE_SUFFIX}"))?;
    }
    for tool in ["cc1", "collect2", "lto-wrapper"] {
        copy(&format!(
            "libexec/gcc/xtensa-esp-elf/15.2.0/{tool}{EXE_SUFFIX}"
        ))?;
    }
    // The Windows archive in ESP-IDF v6.0.2 tools/tools.json has MinGW
    // runtime DLLs and a DLL plugin. The S3 dynamic configuration still
    // uses the .so suffix on that host.
    #[cfg(windows)]
    for dll in ["bin/libgcc_s_seh-1.dll", "bin/libstdc++-6.dll"] {
        copy(dll)?;
    }
    for name in [
        "package.json",
        "share/xtensa-esp-elf-ct-ng.config.bz2",
        "lib/xtensa_esp32s3.so",
        #[cfg(not(windows))]
        "libexec/gcc/xtensa-esp-elf/15.2.0/liblto_plugin.so",
        #[cfg(windows)]
        "libexec/gcc/xtensa-esp-elf/15.2.0/liblto_plugin.dll",
        "xtensa-esp-elf/lib/picolibc.specs",
        "xtensa-esp-elf/lib/esp32s3/no-rtti/default.specs",
    ] {
        copy(name)?;
    }
    for prefix in ["", "picolibc/"] {
        for file in ["crtbegin.o", "crtend.o", "crti.o", "crtn.o", "libgcc.a"] {
            copy(&format!(
                "{prefix}lib/gcc/xtensa-esp-elf/15.2.0/esp32s3/no-rtti/{file}"
            ))?;
        }
        for file in [
            "crt0.o",
            "libc.a",
            "libm.a",
            "libnosys.a",
            "libstdc++.a",
            "libsupc++.a",
        ] {
            copy(&format!(
                "{prefix}xtensa-esp-elf/lib/esp32s3/no-rtti/{file}"
            ))?;
        }
    }

    // The picolibc specs add the target-specific C++ include directory
    // even when compiling C. G++ also searches the generic libstdc++ tree.
    let cxx_target = root.join(CXX_INCLUDE).join("xtensa-esp-elf");
    for tree in [
        "share/licenses",
        "lib/gcc/xtensa-esp-elf/15.2.0/include",
        "lib/gcc/xtensa-esp-elf/15.2.0/include-fixed",
        "xtensa-esp-elf/include",
        "picolibc/include",
        "picolibc/xtensa-esp-elf/include/c++/15.2.0/xtensa-esp-elf/esp32s3",
    ]
    .into_iter()
    .chain(cxx.then_some(CXX_INCLUDE))
    {
        for entry in WalkDir::new(root.join(tree))
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.file_name() != "c++"
                    && (e.path().parent() != Some(cxx_target.as_path())
                        || e.file_name() == "esp32s3")
            })
        {
            let entry = entry?;
            if !entry.file_type().is_dir() {
                copy_file(root, dest, entry.path().strip_prefix(root)?)?;
            }
        }
    }
    ensure!(
        !cxx || dest.join(CXX_INCLUDE).join("array").is_file(),
        "Missing Xtensa libstdc++ headers"
    );
    Ok(())
}

fn copy_file(root: &Path, dest: &Path, relative: &Path) -> Result<()> {
    let source = root.join(relative);
    // Some license files are symlinks. Materialize only in-tree regular files.
    let resolved = source
        .canonicalize()
        .with_context(|| format!("Missing compiler input {}", relative.display()))?;
    ensure!(
        resolved.starts_with(root) && resolved.is_file(),
        "Unsafe compiler input {}",
        relative.display()
    );
    let out = dest.join(relative);
    fs::create_dir_all(out.parent().context("Missing compiler output parent")?)?;
    fs::copy(resolved, out)?;
    Ok(())
}
