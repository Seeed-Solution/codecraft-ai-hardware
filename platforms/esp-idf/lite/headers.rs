//! Capture the reference C translation unit. Preserve GCC argument order,
//! including response-file options and IDF's reproducible-build prefix maps.
use crate::util::{arr, read, s, safe, strings};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

struct Inputs<'a> {
    build: PathBuf,
    sdk: PathBuf,
    project: PathBuf,
    dest: &'a Path,
    copied: HashSet<PathBuf>,
}

impl Inputs<'_> {
    // Match build before project: an export keeps its build tree under the
    // application root, but replay creates a separate writable build directory.
    fn relocate(&self, path: &Path) -> Result<(String, PathBuf)> {
        for (base, token, name) in [
            (&self.build, "{BUILD}", "build"),
            (&self.sdk, "{SDK}", "sdk"),
            (&self.project, "{PROJECT}", "project"),
        ] {
            if let Ok(relative) = path.strip_prefix(base) {
                let suffix = relative
                    .to_str()
                    .context("Non-UTF-8 input")?
                    .replace('\\', "/");
                ensure!(!suffix.contains(['{', '}', '\n', '\r']), "Ambiguous path");
                let arg = if suffix.is_empty() {
                    token.to_owned()
                } else {
                    format!("{token}/{suffix}")
                };
                return Ok((arg, self.dest.join(name).join(relative)));
            }
        }
        bail!(
            "Compiler input outside the SDK, build or application: {}",
            path.display()
        )
    }

    fn include(&mut self, value: &str) -> Result<String> {
        let input = self.build.join(value);
        // ESP-IDF can declare an optional, absent final include directory.
        // Preserve its search position without resolving an absent SDK tree.
        if !input.try_exists()? && !input.is_symlink() {
            let parent = input
                .parent()
                .context("Missing include parent")?
                .canonicalize()?;
            ensure!(
                parent.starts_with(self.sdk.join("components")),
                "Missing include: {value}"
            );
            return Ok(self
                .relocate(&parent.join(input.file_name().context("Missing include name")?))?
                .0);
        }
        let dir = input.canonicalize()?;
        let (arg, output) = self.relocate(&dir)?;
        ensure!(
            dir.is_dir()
                && (dir.starts_with(self.sdk.join("components"))
                    || dir.starts_with(self.build.join("config"))
                    || dir.starts_with(self.project.join("devices"))
                    || dir.starts_with(self.project.join("platforms/esp-idf/components"))),
            "Unsupported include tree: {value}"
        );
        for entry in WalkDir::new(&dir)
            .into_iter()
            .filter_entry(|e| !e.file_name().to_string_lossy().starts_with('.'))
        {
            let entry = entry?;
            ensure!(
                !entry.path_is_symlink(),
                "Symlink in include tree: {}",
                entry.path().display()
            );
            let file = entry.path();
            if !entry.file_type().is_file()
                || !matches!(
                    file.extension().and_then(|e| e.to_str()),
                    Some("h" | "hh" | "hpp" | "hxx" | "inc" | "inl")
                )
                || !self.copied.insert(file.to_owned())
            {
                continue;
            }
            let to = output.join(file.strip_prefix(&dir)?);
            fs::create_dir_all(to.parent().context("Missing header directory")?)?;
            fs::copy(file, to)?;
        }
        Ok(arg)
    }

    fn flags(&self, value: &str) -> Result<Vec<String>> {
        let path = self.build.join(value).canonicalize()?;
        ensure!(
            path == self.build.join("toolchain/cflags"),
            "Unexpected GCC response file"
        );
        gcc_words(&fs::read_to_string(path)?).context("Malformed GCC response file")
    }
}

// CMake writes toolchain response files with native line endings. shlex
// treats a carriage return as part of the argument, unlike GCC. Normalize
// CRLF only, before splitting, so quoting and escapes stay intact.
pub(crate) fn gcc_words(text: &str) -> Option<Vec<String>> {
    shlex::split(&text.replace("\r\n", "\n"))
}

// GCC @file arguments use backslash escaping inside double quotes. Quote
// every argument independently. Never let a supplied argument introduce
// another response file. The caller has already validated the recipe.
#[cfg(any(windows, test))]
pub(crate) fn gcc_response(args: &[String]) -> Result<String> {
    let mut text = String::new();
    for arg in args {
        ensure!(
            !arg.starts_with('@') && !arg.contains(['\0', '\r', '\n']),
            "Invalid GCC response argument"
        );
        text.push('"');
        for ch in arg.chars() {
            if matches!(ch, '\\' | '"') {
                text.push('\\');
            }
            text.push(ch);
        }
        text.push_str("\"\n");
    }
    Ok(text)
}

// Ninja emits native separators in Windows compile_commands.json. A
// POSIX shell lexer would consume them as escapes. Preserve the escaped
// quotes around values such as IDF_VER. The result is still validated
// against the producer compiler, source, include roots and flag allowlist.
pub(crate) fn compile_tokens(command: &str, windows: bool) -> Result<Vec<String>> {
    let normalized;
    let command = if windows {
        let mut chars = command.chars().peekable();
        let mut text = String::with_capacity(command.len());
        while let Some(ch) = chars.next() {
            if ch == '\\' && chars.peek() != Some(&'"') {
                text.push('/');
            } else {
                text.push(ch);
            }
        }
        normalized = text;
        &normalized
    } else {
        command
    };
    shlex::split(command).context("Malformed application compile command")
}

/// Extract the CMake recipe from a successful, locked full build. Only the
/// options used by the supported C profiles are eligible for direct execution.
pub fn stage(build: &Path, sdk: &Path, project: &Path, dest: &Path) -> Result<Vec<String>> {
    let mut inputs = Inputs {
        build: build.canonicalize()?,
        sdk: sdk.canonicalize()?,
        project: project.canonicalize()?,
        dest,
        copied: HashSet::new(),
    };
    let description = read(&safe(build, "project_description.json")?)?;
    let main = &description["build_component_info"]["main"];
    let source = Path::new(s(&description["project_path"])?)
        .join("main/main.c")
        .canonicalize()?;
    let sources = strings(&main["sources"])?;
    ensure!(
        source.starts_with(inputs.project.join("devices"))
            && sources.len() == 1
            && Path::new(&sources[0])
                .canonicalize()
                .context("Resolve main component source")?
                == source,
        "Lite requires exactly one application source, main/main.c"
    );
    let database = read(&safe(build, "compile_commands.json")?)?;
    let mut entries = arr(&database)?.iter().filter(|e| {
        e["file"]
            .as_str()
            .is_some_and(|f| Path::new(f).ends_with("main/main.c"))
    });
    let entry = entries.next().context("Missing main/main.c compilation")?;
    ensure!(
        entries.next().is_none()
            && Path::new(s(&entry["directory"])?)
                .canonicalize()
                .context("Resolve compilation directory")?
                == inputs.build
            && inputs
                .build
                .join(s(&entry["file"])?)
                .canonicalize()
                .context("Resolve compilation database input")?
                == source,
        "Ambiguous or stale application compile command"
    );
    let tokens = if entry["arguments"].is_array() {
        strings(&entry["arguments"])?
    } else {
        compile_tokens(s(&entry["command"])?, cfg!(windows))?
    };
    let mut tokens = tokens.into_iter().peekable();
    if tokens
        .peek()
        .is_some_and(|v| Path::new(v).file_stem().is_some_and(|s| s == "ccache"))
    {
        tokens.next();
    }
    let driver = PathBuf::from(tokens.next().context("Missing compiler")?);
    ensure!(
        driver
            .file_stem()
            .is_some_and(|v| v == "xtensa-esp32s3-elf-gcc")
            && driver.canonicalize().context("Resolve compiler driver")?
                == Path::new(s(&description["c_compiler"])?).canonicalize()?,
        "Unexpected application compiler"
    );
    let toolchain = driver
        .parent()
        .and_then(Path::parent)
        .context("Missing compiler root")?
        .canonicalize()?;
    let mut expanded = vec![];
    for token in tokens {
        if let Some(file) = token.strip_prefix('@') {
            expanded.extend(
                inputs
                    .flags(file)
                    .with_context(|| format!("Read compiler response {file}"))?,
            );
        } else {
            expanded.push(token);
        }
    }
    let mut args = Vec::new();
    let mut tokens = expanded.into_iter();
    while let Some(token) = tokens.next() {
        if token == "-o" {
            let output = tokens.next().context("Missing compiler output")?;
            ensure!(
                entry["output"].is_null()
                    || entry["output"] == output
                    || (cfg!(windows) && s(&entry["output"])?.replace('\\', "/") == output),
                "Inconsistent compiler output"
            );
            args.extend([token, "{OBJECT}".into()]);
        } else if let Some(dir) = token.strip_prefix("-I") {
            let dir = if dir.is_empty() {
                tokens.next().context("Missing include path")?
            } else {
                dir.to_owned()
            };
            args.push(format!(
                "-I{}",
                inputs
                    .include(&dir)
                    .with_context(|| format!("Stage compiler include {dir}"))?
            ));
        } else if let Some(path) = token.strip_prefix("-specs=") {
            let specs = inputs
                .build
                .join(path)
                .canonicalize()
                .with_context(|| format!("Resolve compiler specs {path}"))?;
            ensure!(
                specs == inputs.build.join("specs/picolibc.specs"),
                "Unexpected GCC specs"
            );
            let (arg, to) = inputs.relocate(&specs)?;
            if to.try_exists()? {
                ensure!(
                    !to.is_symlink() && fs::read(&to)? == fs::read(&specs)?,
                    "Conflicting GCC specs"
                );
            } else {
                fs::create_dir_all(dest.join("build/specs"))?;
                fs::copy(specs, to)?;
            }
            args.push(format!("-specs={arg}"));
        } else if token.starts_with("-fdebug-prefix-map=")
            || token.starts_with("-fmacro-prefix-map=")
        {
            let (flag, map) = token.split_once('=').context("Invalid prefix map")?;
            let (old, new) = map.rsplit_once('=').context("Missing replacement prefix")?;
            let old = Path::new(old)
                .canonicalize()
                .with_context(|| format!("Resolve prefix map {old}"))?;
            let mapped = if old == toolchain {
                "{TOOLCHAIN}".into()
            } else {
                inputs.relocate(&old)?.0
            };
            args.push(format!("{flag}={mapped}={new}"));
            // The editable source can be staged away from the packaged headers.
            // Match the native spelling of __FILE__ and DWARF paths in that case.
            if let Ok(relative) = source.strip_prefix(&old) {
                let relative = relative
                    .to_str()
                    .context("Non-UTF-8 source")?
                    .replace('\\', "/");
                args.push(format!("{flag}={{SOURCE}}={new}/{relative}"));
            }
        } else if !token.starts_with('-')
            && inputs
                .build
                .join(&token)
                .canonicalize()
                .with_context(|| format!("Resolve source argument {token}"))?
                == source
        {
            args.push("{SOURCE}".into());
        } else {
            args.push(token);
        }
    }
    validate(&args)?;
    if super::compiler::has_cxx(dest) {
        // The optional frontend must agree with the ABI of the captured
        // libraries. Do not propagate arbitrary flags from a producer file.
        let config = read(&safe(build, "config/sdkconfig.json")?)?;
        let mut flags = inputs.flags("toolchain/cflags")?;
        flags.push("-fno-rtti".to_owned());
        let cxx_flags = fs::read_to_string(safe(build, "toolchain/cxxflags")?)?;
        ensure!(
            config["COMPILER_CXX_EXCEPTIONS"] == false
                && config["COMPILER_CXX_RTTI"] == false
                && gcc_words(&cxx_flags).as_ref() == Some(&flags),
            "Lite C++ requires the IDF S3 toolchain with exceptions and RTTI disabled"
        );
        cpp_args(&args, dest)?;
    }
    Ok(args)
}

/// Derive the ESP-IDF v6.0.2 C++ dialect from the already validated C
/// recipe (tools/cmake/build.cmake, root CMakeLists.txt, Kconfig and
/// the generated toolchain/cxxflags). No caller-supplied extra flags.
pub fn cpp_args(compile: &[String], package: &Path) -> Result<Vec<String>> {
    validate(compile)?;
    if !super::compiler::has_cxx(package) {
        return Err(crate::util::unsupported(
            "The selected Lite profile is C-only. Use a matching package captured with CODECRAFT_LITE_CXX=1 or explicitly select Full.",
        ));
    }
    ensure!(
        compile.iter().filter(|arg| *arg == "-std=gnu23").count() == 1,
        "Expected the ESP-IDF v6.0.2 C dialect for Lite C++"
    );
    let mut args = Vec::with_capacity(compile.len() + 3);
    for arg in compile {
        match arg.as_str() {
            "-specs={BUILD}/specs/picolibc.specs" => {
                args.push(arg.clone());
                args.push("-fno-rtti".to_owned());
            }
            "-std=gnu23" => args
                .extend(["-std=gnu++26", "-fno-exceptions", "-fuse-cxa-atexit"].map(str::to_owned)),
            "-Wno-old-style-declaration" | "-fzero-init-padding-bits=all" | "-fno-malloc-dce" => {}
            _ => args.push(arg.clone()),
        }
    }
    Ok(args)
}

fn relative(path: &str) -> bool {
    path.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._- ".contains(&c))
    })
}

fn include_path(path: &str) -> bool {
    path == "{BUILD}/config"
        || [
            "{SDK}/components/",
            "{PROJECT}/devices/",
            "{PROJECT}/platforms/esp-idf/components/",
        ]
        .iter()
        .any(|prefix| path.strip_prefix(prefix).is_some_and(relative))
}

/// Recheck the serialized recipe before inserting local paths on the consumer.
/// An unexpected flag must never reach the compiler driver or a subprocess.
pub fn validate(args: &[String]) -> Result<()> {
    let mut words = args.iter().map(String::as_str);
    while let Some(arg) = words.next() {
        if arg == "-o" {
            ensure!(words.next() == Some("{OBJECT}"), "Invalid compiler output");
        } else if let Some(path) = arg.strip_prefix("-I") {
            ensure!(include_path(path), "Invalid include path: {path}");
        } else if let Some(map) = arg
            .strip_prefix("-fdebug-prefix-map=")
            .or_else(|| arg.strip_prefix("-fmacro-prefix-map="))
        {
            let (old, new) = map.split_once('=').context("Invalid compiler prefix map")?;
            ensure!(
                (matches!(old, "{SOURCE}" | "{SDK}" | "{BUILD}" | "{TOOLCHAIN}")
                    || include_path(old))
                    && (new == "."
                        || new
                            .strip_prefix('/')
                            .or_else(|| new.strip_prefix("./"))
                            .is_some_and(relative)),
                "Invalid compiler prefix map: {map}"
            );
        } else {
            ensure!(supported(arg), "Unsupported Lite compile option: {arg}");
        }
    }
    for marker in [
        "{SOURCE}",
        "-o",
        "-c",
        "-specs={BUILD}/specs/picolibc.specs",
    ] {
        ensure!(
            args.iter().filter(|arg| *arg == marker).count() == 1,
            "Missing or repeated {marker}"
        );
    }
    Ok(())
}

fn supported(flag: &str) -> bool {
    if flag.starts_with("-D") || flag.starts_with("-Wno-") {
        return flag.len() > 2 && !flag.contains(['/', '\\', '{', '}', '@', '\n', '\r']);
    }
    matches!(
        flag,
        "{SOURCE}"
            | "-specs={BUILD}/specs/picolibc.specs"
            | "-c"
            | "-Wall"
            | "-Wextra"
            | "-Werror"
            | "-mlongcalls"
            | "-mdisable-hardware-atomics"
            | "-fno-builtin-memcpy"
            | "-fno-builtin-memset"
            | "-fno-builtin-bzero"
            | "-fdiagnostics-color=always"
            | "-ffunction-sections"
            | "-fdata-sections"
            | "-gdwarf-4"
            | "-ggdb"
            | "-Og"
            | "-O0"
            | "-O1"
            | "-O2"
            | "-Os"
            | "-fno-shrink-wrap"
            | "-fstrict-volatile-bitfields"
            | "-fno-jump-tables"
            | "-fno-tree-switch-conversion"
            | "-std=gnu23"
            | "-fzero-init-padding-bits=all"
            | "-fno-malloc-dce"
    )
}
