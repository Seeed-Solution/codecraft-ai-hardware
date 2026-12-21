//! Capture the application ELF edge. Never execute Ninja's shell text.
use crate::util::{arr, parse, read, s, safe};
use anyhow::{bail, ensure, Context, Result};
use std::{collections::BTreeSet, fs, io::Read, path::Path, process::Command};

const MAIN: &str = "esp-idf/main/libmain.a";
const LD_DIR: &str = "{BUILD}/esp-idf/esp_system/ld";
const SPECS: &str = "{BUILD}/specs/picolibc.specs";

// ESP-IDF v6.0.2 components/{xtensa,esp_phy,esp_wifi}/CMakeLists.txt.
// Keep SDK archives distinct from CMake-built component archives. In
// particular, the Wi-Fi search path does not authorize arbitrary SDK files.
pub(super) fn sdk_archive(relative: &str) -> bool {
    matches!(
        relative,
        "components/xtensa/esp32s3/libxt_hal.a"
            | "components/esp_phy/lib/esp32s3/libbtbb.a"
            | "components/esp_phy/lib/esp32s3/libphy.a"
            | "components/esp_wifi/lib/esp32s3/libcore.a"
            | "components/esp_wifi/lib/esp32s3/libespnow.a"
            | "components/esp_wifi/lib/esp32s3/libmesh.a"
            | "components/esp_wifi/lib/esp32s3/libnet80211.a"
            | "components/esp_wifi/lib/esp32s3/libpp.a"
            | "components/esp_wifi/lib/esp32s3/libsmartconfig.a"
            | "components/esp_wifi/lib/esp32s3/libwapi.a"
    )
}

fn identifier(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// Ninja knows the order of explicit inputs and expands transient CMake response
// files with -x. The two @toolchain files are GCC inputs, expanded separately.
fn command(build: &Path, elf: &str, compiler: &Path) -> Result<Vec<String>> {
    let ninja = fs::read_to_string(safe(build, "build.ninja")?)?;
    let prefix = format!("build {elf}: ");
    let rule = ninja
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .and_then(|tail| tail.split_whitespace().next())
        .context("No ELF link edge")?;
    ensure!(
        rule.starts_with("CXX_EXECUTABLE_LINKER__"),
        "Unsupported ELF link rule"
    );
    let out = Command::new("ninja")
        .args(["-t", "compdb", "-x", rule])
        .current_dir(build)
        .output()
        .context("Inspect native Ninja link edge")?;
    ensure!(
        out.status.success(),
        "Ninja could not inspect the ELF link edge"
    );
    let database = parse(std::str::from_utf8(&out.stdout)?)?;
    let mut rows = arr(&database)?.iter().filter(|row| row["output"] == elf);
    let row = rows.next().context("Missing ELF command")?;
    ensure!(
        rows.next().is_none() && Path::new(s(&row["directory"])?).canonicalize()? == build,
        "Ambiguous or stale ELF command"
    );
    let raw = s(&row["command"])?;
    let cmd = if cfg!(windows) {
        raw.split_once(" /C \"cd . && ")
            .and_then(|(_, rest)| rest.strip_suffix(" && cd .\""))
            .context("Unsupported Ninja command wrapper")?
            .replace('\\', "/")
    } else {
        raw.strip_prefix(": && ")
            .and_then(|rest| rest.strip_suffix(" && :"))
            .context("Unsupported pre/post-link actions")?
            .to_owned()
    };
    let mut words = super::headers::gcc_words(&cmd)
        .context("Invalid ELF command quoting")?
        .into_iter();
    let driver = words.next().context("Missing linker")?;
    let expected = compiler.with_file_name(format!(
        "xtensa-esp32s3-elf-g++{}",
        std::env::consts::EXE_SUFFIX
    ));
    // The invoked basename selects the target, even when GCC drivers share
    // the same executable on disk.
    ensure!(
        Path::new(&driver).file_name() == expected.file_name()
            && Path::new(&driver).canonicalize()? == expected.canonicalize()?,
        "Unexpected linker"
    );
    let mut args = Vec::new();
    for word in words {
        if let Some(file) = word.strip_prefix('@') {
            let path = build.join(file).canonicalize()?;
            ensure!(
                [
                    build.join("toolchain/cxxflags"),
                    build.join("toolchain/ldflags")
                ]
                .contains(&path),
                "Unexpected linker response file"
            );
            args.extend(
                super::headers::gcc_words(&fs::read_to_string(path)?)
                    .context("Invalid linker response file")?,
            );
        } else {
            args.push(word);
        }
    }
    Ok(args)
}

/// Only the known Xtensa C++ link form may reach the driver. Validate the
/// unexpanded recipe again on replay, before substituting local paths.
pub fn validate(args: &[String], example: &str) -> Result<()> {
    ensure!(identifier(example), "Invalid application name");
    let elf = format!("{example}.elf");
    let object = format!("CMakeFiles/{elf}.dir/project_elf_src_esp32s3.c.obj");
    let map = format!("-Wl,--Map={{BUILD}}/{example}.map");
    let archive = regex::Regex::new(r"^esp-idf/(?:[a-zA-Z0-9_-]+/)+lib[a-zA-Z0-9_-]+\.a$")?;
    let mut it = args.iter().map(String::as_str);
    while let Some(arg) = it.next() {
        match arg {
            "-o" => ensure!(it.next() == Some(elf.as_str()), "Unexpected ELF output"),
            "-u" => ensure!(it.next().is_some_and(identifier), "Invalid required symbol"),
            "-T" => {
                let name = it.next().context("Missing linker script")?;
                ensure!(
                    matches!(name, "memory.ld" | "sections.ld" | "rom.wdt.ld")
                        || (name.starts_with("esp32s3.")
                            && name.ends_with(".ld")
                            && name.split('.').all(identifier)),
                    "Unsupported linker script"
                );
            }
            "-L{SDK}/components/soc/esp32s3/ld"
            | "-L{SDK}/components/esp_rom/esp32s3/ld"
            | "-L{SDK}/components/esp_hal_wdt/esp32s3"
            | "-L{SDK}/components/esp_wifi/lib/esp32s3"
            | "-L{BUILD}/esp-idf/esp_system/ld"
            | "-specs={BUILD}/specs/picolibc.specs"
            | "-mdisable-hardware-atomics"
            | "-mlongcalls"
            | "-fno-builtin-memcpy"
            | "-fno-builtin-memset"
            | "-fno-builtin-bzero"
            | "-fno-rtti"
            | "-nostartfiles"
            | "-fno-lto"
            | "-Wl,--cref"
            | "-Wl,--defsym=IDF_TARGET_ESP32S3=0"
            | "-Wl,--no-warn-rwx-segments"
            | "-Wl,--orphan-handling=error"
            | "-Wl,--gc-sections"
            | "-Wl,--warn-common"
            | "-Wl,--start-group"
            | "-Wl,--end-group"
            | "-lc"
            | "-lm"
            | "-lstdc++"
            | "-lgcc" => {}
            _ if arg == map
                || arg == object
                || archive.is_match(arg)
                || arg.strip_prefix("{SDK}/").is_some_and(sdk_archive)
                || arg.strip_prefix("-Wl,--wrap=").is_some_and(identifier)
                || arg.strip_prefix("-Wl,--undefined=").is_some_and(identifier) => {}
            _ => bail!("Unsupported ELF link argument: {arg}"),
        }
    }
    for required in [
        "-o",
        &map,
        &object,
        "memory.ld",
        "sections.ld",
        "-L{BUILD}/esp-idf/esp_system/ld",
        "-specs={BUILD}/specs/picolibc.specs",
    ] {
        ensure!(
            args.iter().filter(|a| *a == required).count() == 1,
            "Expected one {required} in link recipe"
        );
    }
    ensure!(
        args.iter().any(|a| a == MAIN),
        "Missing application archive"
    );
    Ok(())
}

/// Copy distinct immutable inputs only. The returned argv retains every archive
/// occurrence in CMake order. Replay supplies libmain.a and the verified sections.ld.
pub fn stage(build: &Path, sdk: &Path, dest: &Path) -> Result<Vec<String>> {
    let build = build.canonicalize()?;
    let sdk = sdk.canonicalize()?;
    let desc = read(&safe(&build, "project_description.json")?)?;
    let example = s(&desc["project_name"])?;
    let elf = s(&desc["app_elf"])?;
    let root = Path::new(s(&desc["build_dir"])?);
    let idf = Path::new(s(&desc["idf_path"])?);
    ensure!(
        identifier(example)
            && elf == format!("{example}.elf")
            && root.canonicalize()? == build
            && idf.canonicalize()? == sdk,
        "Stale ELF build metadata"
    );
    let mut args = command(&build, elf, Path::new(s(&desc["c_compiler"])?))?;
    let prefix = |p: &Path| format!("{}/", p.to_string_lossy().replace('\\', "/"));
    let (bp, sp) = (prefix(root), prefix(idf));
    for arg in &mut args {
        ensure!(
            !arg.contains(['{', '}']),
            "Unexpected placeholder in producer recipe"
        );
        *arg = arg.replace(&bp, "{BUILD}/").replace(&sp, "{SDK}/");
    }
    validate(&args, example)?;

    let resolve = |input: &str| {
        if let Some(rel) = input.strip_prefix("{SDK}/") {
            (sdk.join(rel), dest.join("sdk").join(rel))
        } else {
            let rel = input.strip_prefix("{BUILD}/").unwrap_or(input);
            (build.join(rel), dest.join("build").join(rel))
        }
    };
    let mut files = BTreeSet::from([SPECS.to_owned()]);
    let mut search = vec!["{BUILD}"];
    for arg in &args {
        if let Some(dir) = arg.strip_prefix("-L") {
            search.push(dir);
        } else if (arg.ends_with(".a") && arg != MAIN) || arg.ends_with(".obj") {
            files.insert(arg.clone());
        }
    }
    // The supported scripts are self-contained. A future nested script or
    // implicit archive requires a new dependency capture rule.
    let indirect = regex::Regex::new(r"\b(INCLUDE|INPUT|GROUP|STARTUP|SEARCH_DIR|OUTPUT)\b")?;
    for pair in args.windows(2).filter(|p| p[0] == "-T") {
        let name = &pair[1];
        let file = search
            .iter()
            .map(|d| format!("{d}/{name}"))
            .find(|p| resolve(p).0.is_file())
            .with_context(|| format!("Missing linker script {name}"))?;
        let src = resolve(&file).0;
        ensure!(
            src.canonicalize()? == src && !indirect.is_match(&fs::read_to_string(src)?),
            "Indirect linker script dependency in {name}"
        );
        if name == "sections.ld" {
            ensure!(
                file == format!("{LD_DIR}/sections.ld"),
                "Unexpected generated script location"
            );
        } else {
            files.insert(file);
        }
    }
    for file in files {
        let (src, to) = resolve(&file);
        ensure!(
            src.is_file() && src.canonicalize()? == src,
            "Missing or redirected link input: {file}"
        );
        if file.ends_with(".a") {
            let mut magic = [0; 8];
            fs::File::open(&src)?.read_exact(&mut magic)?;
            ensure!(&magic == b"!<arch>\n", "Thin or invalid archive: {file}");
        }
        ensure!(!to.is_symlink(), "Redirected link destination: {file}");
        if to.try_exists()? {
            ensure!(
                fs::read(&to)? == fs::read(&src)?,
                "Conflicting link input: {file}"
            );
        } else {
            fs::create_dir_all(to.parent().context("Invalid link destination")?)?;
            fs::copy(&src, to)?;
        }
    }
    Ok(args)
}
