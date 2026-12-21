//! Prove that the generated linker script is independent of libmain.a before
//! caching it. Unknown ldgen revisions and application-specific mappings need
//! a full build. The consumer needs neither Kconfig nor a Python ldgen runtime.
use crate::util::{hash, output};
use anyhow::{ensure, Context, Result};
use std::{
    env::consts::EXE_SUFFIX,
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};

const SCRIPT: &str = "esp-idf/esp_system/ld/sections.ld";
const MAIN: &str = "esp-idf/main/libmain.a";

// ESP-IDF v6.0.2 tools/ldgen. In ldgen/generation.py, the only section
// expansion is ObjectNode.child_placement's get_sections(archive, object).
// Mapping.ARCHIVE in fragments.py is a literal token. Entity.__init__ rejects
// a wildcard archive with a specific object/symbol. Thus an application whose
// archive is absent from every fragment cannot influence section expansion.
// Re-audit these properties before accepting any other generator revision.
fn audited_generator(sdk: &Path, scratch: &Path) -> Result<()> {
    let mut sources = Vec::new();
    fs::create_dir(scratch.join("ldgen"))?;
    for name in [
        "ldgen.py",
        "ldgen/__init__.py",
        "ldgen/entity.py",
        "ldgen/fragments.py",
        "ldgen/generation.py",
        "ldgen/ldgen_common.py",
        "ldgen/linker_script.py",
        "ldgen/output_commands.py",
        "ldgen/sdkconfig.py",
    ] {
        let text = fs::read_to_string(sdk.join("tools/ldgen").join(name))?.replace("\r\n", "\n");
        sources.extend_from_slice(name.as_bytes());
        sources.push(0);
        sources.extend_from_slice(text.as_bytes());
        sources.push(0);
        fs::write(scratch.join(name), text)?;
    }
    ensure!(
        hash(&sources) == "167988b31edf58574907309d2745865d15ef12e92795a951b9f22b70ed044ae4",
        "Unsupported ldgen revision. Use the full ESP-IDF build."
    );
    Ok(())
}

pub fn stage(build: &Path, sdk: &Path, project: &Path, dest: &Path) -> Result<()> {
    let build = build.canonicalize()?;
    let project = project.canonicalize()?;
    let sdk = sdk.canonicalize()?;
    let temp = tempfile::tempdir()?;
    let scratch = temp.path();
    audited_generator(&sdk, scratch)?;

    // Ask Ninja to expand only the direct producer edge, without executing it.
    let command = output(
        Command::new("ninja")
            .current_dir(&build)
            .args(["-t", "commands", "-s", SCRIPT]),
    )?;
    let command = if cfg!(windows) {
        command
            .split_once(" /C \"")
            .and_then(|(_, rest)| rest.strip_suffix('"'))
            .context("Unsupported Ninja command wrapper")?
            .replace('\\', "/")
    } else {
        command
    };
    let args = shlex::split(&command).context("Malformed ldgen command")?;
    let cd = if cfg!(windows) {
        &["cd", "/D"][..]
    } else {
        &["cd"][..]
    };
    let index = cd.len() + 3;
    ensure!(
        args.len() > index
            && args
                .iter()
                .take(cd.len())
                .map(String::as_str)
                .eq(cd.iter().copied())
            && Path::new(&args[cd.len()]).canonicalize()? == build
            && args[cd.len() + 1] == "&&"
            && Path::new(&args[index - 1]).ends_with(format!("python{EXE_SUFFIX}"))
            && Path::new(&args[index]).canonicalize()? == sdk.join("tools/ldgen/ldgen.py"),
        "Unexpected ldgen command"
    );
    let options = &args[index + 1..];
    let flags = [
        "--config",
        "--fragments-list",
        "--input",
        "--output",
        "--kconfig",
        "--env-file",
        "--libraries-file",
        "--objdump",
    ];
    ensure!(
        options.len() == flags.len() * 2 && options.iter().step_by(2).map(String::as_str).eq(flags),
        "Unsupported ldgen recipe. Use the full ESP-IDF build."
    );
    let config = Path::new(&options[1]).canonicalize()?;
    ensure!(
        config.starts_with(&project) && config.ends_with("sdkconfig"),
        "Unexpected ldgen sdkconfig"
    );
    for (arg, expected) in [
        (&options[5], build.join(format!("{SCRIPT}.in"))),
        (&options[7], build.join(SCRIPT)),
        (&options[9], sdk.join("Kconfig")),
        (&options[11], build.join("config.env")),
        (&options[13], build.join("ldgen_libraries")),
    ] {
        ensure!(
            Path::new(arg).canonicalize()? == expected,
            "Unexpected ldgen input: {arg}"
        );
    }

    for fragment in options[3].split(';') {
        let path = Path::new(fragment).canonicalize()?;
        ensure!(
            path.starts_with(sdk.join("components")) && path.extension().is_some_and(|x| x == "lf"),
            "Unsupported ldgen fragment: {fragment}"
        );
        ensure!(
            !fs::read_to_string(&path)?.contains("libmain.a"),
            "Application archive referenced by {fragment}. Use the full ESP-IDF build."
        );
    }

    // Independently regenerate without libmain.a. Keep the original order,
    // including duplicate archives. Refuse a stale or unproven script.
    let mut libraries = fs::File::create(scratch.join("libraries"))?;
    let mut found_main = false;
    for library in fs::read_to_string(build.join("ldgen_libraries"))?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let path = Path::new(library).canonicalize()?;
        if path == build.join(MAIN) {
            found_main = true;
        } else {
            let sdk_archive = path
                .strip_prefix(&sdk)
                .ok()
                .and_then(Path::to_str)
                .is_some_and(|p| {
                    super::link::sdk_archive(&p.replace(std::path::MAIN_SEPARATOR, "/"))
                });
            ensure!(
                (path.starts_with(build.join("esp-idf")) || sdk_archive)
                    && path.extension().is_some_and(|x| x == "a")
                    && !path.ends_with("libmain.a"),
                "Unexpected ldgen library: {library}"
            );
            writeln!(libraries, "{library}")?;
        }
    }
    ensure!(found_main, "ldgen library list lacks libmain.a");
    drop(libraries);
    let generated = scratch.join("sections.ld");
    output(
        Command::new("python")
            .current_dir(&build)
            .args(["-E", "-s", "-B"])
            .arg(scratch.join("ldgen.py"))
            .args(&options[..7])
            .arg(&generated)
            .args(&options[8..13])
            .arg(scratch.join("libraries"))
            .args(["--objdump", "xtensa-esp32s3-elf-objdump"]),
    )
    .context("Verify ldgen independence from libmain.a")?;
    let script = fs::read_to_string(&generated)?;
    ensure!(
        script == fs::read_to_string(build.join(SCRIPT))?,
        "ldgen output differs without libmain.a. Use the full ESP-IDF build."
    );

    // ldgen/linker_script.py writes the producer's absolute template path in
    // its third comment line. Remove only that comment, retaining all rules.
    let header = script
        .lines()
        .nth(2)
        .context("Missing ldgen template comment")?;
    ensure!(
        header.starts_with("/* Generated from: ") && header.ends_with("sections.ld.in */"),
        "Unexpected ldgen header"
    );
    let relocated = script.replacen(header, "/* Generated from: sections.ld.in */", 1);
    fs::create_dir_all(dest.join("ldgen"))?;
    fs::write(dest.join("ldgen/sections.ld"), relocated)?;
    Ok(())
}

pub fn generate(package: &Path, build: &Path, compiler: &Path, objects: &[String]) -> Result<()> {
    // Verify the current, non-thin application archive against the exact
    // ordered objects chosen from the lock. The package contains no libmain.a.
    let mut magic = [0; 8];
    fs::File::open(build.join(MAIN))?.read_exact(&mut magic)?;
    ensure!(
        &magic == b"!<arch>\n",
        "Expected a regular application archive"
    );
    let ar = compiler
        .join(format!("bin/xtensa-esp-elf-ar{EXE_SUFFIX}"))
        .canonicalize()?;
    let mut cmd = Command::new(ar);
    cmd.env_clear().env("PATH", compiler.join("bin"));
    if let Some(system) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", system);
    }
    let members = output(cmd.current_dir(build).args(["t", MAIN]))?;
    ensure!(
        objects.first().is_some_and(|name| name == "main.c.obj")
            && members.lines().eq(objects.iter().map(String::as_str)),
        "Unexpected libmain.a members"
    );
    let target = build.join(SCRIPT);
    fs::create_dir_all(target.parent().context("Missing linker script directory")?)?;
    fs::File::create_new(target)?.write_all(&fs::read(package.join("ldgen/sections.ld"))?)?;
    Ok(())
}
