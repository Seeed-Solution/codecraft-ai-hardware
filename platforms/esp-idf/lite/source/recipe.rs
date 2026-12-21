//! Producer side of the source-oriented S3 recipe. Inspect a qualified neutral
//! Full build. Never evaluate shell commands from its compiler database.
use super::super::{compiler as toolchain, headers as compile, ldgen, link};
use crate::util::{arr, digest, output, read, s, strings};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

const IDF_REV: &str = "7101770dc6db2667b3c477cc31365dd1acd6db4e";
const DRIVER: &str = "@SDK@/compiler/bin/xtensa-esp32s3-elf-";
const ENTRY: &str = "project_elf_src_esp32s3.c";
const DESCRIPTOR: &str = "components/esp_app_format/esp_app_desc.c";
const REBUILT: [&str; 3] = [
    "esp-idf/main/libmain.a",
    "esp-idf/bsp/libbsp.a",
    "esp-idf/esp_app_format/libesp_app_format.a",
];

struct Native<'a> {
    project: &'a Path,
    build: &'a Path,
    bsp: &'a Path,
    idf: &'a Path,
    gcc: &'a Path,
    name: &'a str,
}

fn copy(src: &Path, dst: &Path) -> Result<()> {
    ensure!(
        src.is_file() && src.canonicalize()? == src && !dst.try_exists()?,
        "Invalid or overlapping native input {}",
        src.display()
    );
    fs::create_dir_all(dst.parent().context("Missing SDK parent")?)?;
    fs::copy(src, dst)?;
    Ok(())
}

impl Native<'_> {
    fn relocate(&self, absolute: &Path) -> Result<String> {
        let tools = self
            .gcc
            .parent()
            .and_then(Path::parent)
            .context("GCC root")?;
        for (base, replace) in [
            (self.build, "@SDK@/build"),
            (self.idf, "@SDK@/idf"),
            (tools, "@SDK@/compiler"),
            (self.bsp, "@BSP@"),
            (
                &self.project.join("managed_components"),
                "@SDK@/managed_components",
            ),
            (self.project, "@PROJECT@"),
        ] {
            if let Ok(rel) = absolute.strip_prefix(base) {
                ensure!(
                    rel.components()
                        .all(|part| matches!(part, Component::Normal(_))),
                    "Non-canonical recipe path"
                );
                let tail = rel.to_str().context("Non-UTF8 native path")?;
                ensure!(
                    tail.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_./+-".contains(&b)),
                    "Invalid SDK-relative path"
                );
                return Ok(if tail.is_empty() {
                    replace.to_owned()
                } else {
                    format!("{replace}/{tail}")
                });
            }
        }
        bail!("Unqualified native input {}", absolute.display())
    }

    fn compile(
        &self,
        db: &[Value],
        source: &Path,
        includes: &mut BTreeSet<PathBuf>,
    ) -> Result<Vec<String>> {
        let mut matches = db.iter().filter(|r| {
            r["file"]
                .as_str()
                .is_some_and(|p| self.build.join(p) == source)
        });
        let row = matches
            .next()
            .with_context(|| format!("No compile recipe for {}", source.display()))?;
        ensure!(
            matches.next().is_none()
                && Path::new(s(&row["directory"])?).canonicalize()? == self.build,
            "Duplicate or stale compile recipe"
        );
        let tokens = if row["arguments"].is_array() {
            strings(&row["arguments"])?
        } else {
            shlex::split(s(&row["command"])?).context("Malformed compile recipe")?
        };
        let mut words = tokens.into_iter();
        let driver = words.next().context("Compiler required")?;
        ensure!(
            Path::new(&driver) == self.gcc && self.gcc.ends_with("xtensa-esp32s3-elf-gcc"),
            "Expected producer's Xtensa S3 compiler"
        );
        let mut expanded = Vec::new();
        for word in words {
            if let Some(rsp) = word.strip_prefix('@') {
                let file = self.build.join(rsp).canonicalize()?;
                ensure!(
                    file == self.build.join("toolchain/cflags"),
                    "Unexpected compiler response"
                );
                expanded
                    .extend(shlex::split(&fs::read_to_string(file)?).context("Malformed cflags")?);
            } else {
                expanded.push(word);
            }
        }

        let descriptor = source == self.idf.join(DESCRIPTOR);
        let mut options = vec![format!("{DRIVER}gcc")];
        // The existing compiler validator checks the fixed flag vocabulary
        // and argument counts. Validate path and define slots separately.
        let mut fixed = Vec::new();
        let mut it = expanded.into_iter();
        while let Some(mut arg) = it.next() {
            if arg == "-D" {
                arg.push_str(&it.next().context("Missing compiler definition")?);
            }
            if arg == "-o" {
                let output = it.next().context("Missing compiler output")?;
                ensure!(
                    row["output"].is_null() || row["output"] == output,
                    "Mismatched compiler output"
                );
                fixed.extend(["-o".to_owned(), "{OBJECT}".to_owned()]);
                options.extend(["-o".to_owned(), "@OBJ@".to_owned()]);
            } else if let Some(def) = arg.strip_prefix("-D") {
                ensure!(
                    !def.is_empty()
                        && def
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_=\"./-".contains(&c))
                        && !def.contains(".."),
                    "Unexpected compiler definition"
                );
                if def.starts_with("PROJECT_NAME=") {
                    ensure!(
                        descriptor && def == format!("PROJECT_NAME=\"{}\"", self.name),
                        "Descriptor name does not match project"
                    );
                    options.push("-DPROJECT_NAME=\"@NAME@\"".to_owned());
                } else {
                    options.push(arg);
                }
            } else if let Some(dir) = arg.strip_prefix("-I") {
                let path = self.build.join(dir);
                let path = if path.try_exists()? {
                    path.canonicalize()?
                } else {
                    path
                };
                let path_arg = self.relocate(&path)?;
                if !matches!(
                    path_arg.as_str(),
                    "@PROJECT@/main" | "@BSP@/include" | "@BSP@/src"
                ) {
                    includes.insert(path);
                }
                options.push(format!("-I{path_arg}"));
            } else if let Some(path) = arg.strip_prefix("-specs=") {
                ensure!(
                    self.build.join(path).canonicalize()?
                        == self.build.join("specs/picolibc.specs"),
                    "Unexpected specs"
                );
                options.push("-specs=@SDK@/build/specs/picolibc.specs".into());
                fixed.push("-specs={BUILD}/specs/picolibc.specs".into());
            } else if arg.starts_with("-fmacro-prefix-map=")
                || arg.starts_with("-fdebug-prefix-map=")
            {
                let (flag, pair) = arg.split_once('=').context("Missing prefix map")?;
                let (from, to) = pair
                    .rsplit_once('=')
                    .context("Missing prefix replacement")?;
                ensure!(
                    to == "."
                        || (to.starts_with('/')
                            && to
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))),
                    "Unexpected mapped prefix"
                );
                let from = Path::new(from).canonicalize()?;
                let base = self.relocate(&from)?;
                options.push(format!("{flag}={base}={to}"));
                if from == self.build {
                    options.push(format!("{flag}=@OUT@={to}"));
                }
                if from == self.project && flag == "-fmacro-prefix-map" {
                    options.push(format!(
                        "{flag}=@SDK@/managed_components=./managed_components"
                    ));
                }
            } else if !arg.starts_with('-') && self.build.join(&arg) == source {
                options.push("@SRC@".into());
                fixed.push("{SOURCE}".into());
            } else {
                fixed.push(arg.clone());
                options.push(arg);
            }
        }
        compile::validate(&fixed)?;
        if descriptor {
            ensure!(
                options
                    .iter()
                    .filter(|s| *s == "-DPROJECT_NAME=\"@NAME@\"")
                    .count()
                    == 1
                    && options.iter().any(|s| s == "-DPROJECT_VER=\"1\""),
                "Missing application descriptor identity"
            );
        }
        Ok(options)
    }

    fn linker(&self, sdk: &Path) -> Result<(Vec<String>, Vec<PathBuf>)> {
        // Use the same Ninja edge and linker allowlist as exact-template
        // capture. Only verified scripts and specs leave this scratch space.
        let scratch = tempfile::tempdir()?;
        let tmp = &scratch.path().canonicalize()?;
        let args = link::stage(self.build, self.idf, tmp)?;
        ldgen::stage(self.build, self.idf, self.project, tmp)?;
        let sections = tmp.join("ldgen/sections.ld");
        let text = fs::read_to_string(&sections)?;
        for name in ["libmain.a", "libbsp.a", "libesp_app_format.a"] {
            ensure!(
                !text.contains(name),
                "Unsupported local ldgen mapping for {name}"
            );
        }
        copy(
            &sections,
            &sdk.join("build/esp-idf/esp_system/ld/sections.ld"),
        )?;
        let mut command = vec![format!("{DRIVER}g++")];
        let mut libs = Vec::new();
        for local in REBUILT {
            ensure!(
                args.iter().any(|a| a == local),
                "Missing local archive {local}"
            );
        }
        for arg in args {
            // Full emits a diagnostic cross-reference map. It has no role in
            // replay or image verification. Preserve every linking argument.
            if arg == "-Wl,--cref" || arg.starts_with("-Wl,--Map=") {
                continue;
            }
            let stage = arg
                .replace("{SDK}", "@SDK@/idf")
                .replace("{BUILD}", "@SDK@/build");
            command.push(if REBUILT.contains(&arg.as_str()) {
                arg.rsplit('/')
                    .next()
                    .context("Missing archive")?
                    .to_owned()
            } else if let Some(path) = arg.strip_prefix("{SDK}/") {
                ensure!(path.ends_with(".a"), "Unexpected SDK link input");
                libs.push(self.idf.join(path));
                stage
            } else if arg.ends_with(".a") {
                libs.push(self.build.join(&arg));
                format!("@SDK@/build/{arg}")
            } else if arg == format!("CMakeFiles/{}.elf.dir/{ENTRY}.obj", self.name) {
                format!("{ENTRY}.obj")
            } else if arg == format!("{}.elf", self.name) {
                "@NAME@.elf".to_owned()
            } else {
                stage
            });
        }
        for (input, output) in [("sdk", "idf"), ("build", "build")] {
            let dir = tmp.join(input);
            for item in walkdir::WalkDir::new(&dir) {
                let item = item?;
                let src = item.path();
                if src.extension().is_some_and(|e| e == "ld" || e == "specs") {
                    copy(src, &sdk.join(output).join(src.strip_prefix(&dir)?))?;
                }
            }
        }
        Ok((command, libs))
    }
}

/// Create the file closure and recipes for a signed source solution. No
/// application sources or local archive members are exported from this build.
pub fn capture(project: &Path, build: &Path, sdk: &Path, compiler: &Path) -> Result<Value> {
    let project = project.canonicalize()?;
    let build = build.canonicalize()?;
    let declared = super::frontend::scan(&project)?;
    fs::create_dir_all(sdk)?;
    let sdk = sdk.canonicalize()?;
    ensure!(
        fs::read_dir(&sdk)?.next().is_none(),
        "Expected an empty staging directory"
    );
    let desc = read(&build.join("project_description.json"))?;
    let idf = Path::new(s(&desc["idf_path"])?).canonicalize()?;
    let cfg = read(&build.join("config/sdkconfig.json"))?;
    let name = s(&desc["project_name"])?;
    ensure!(
        declared["name"] == name
            && desc["target"] == "esp32s3"
            && desc["git_revision"] == "v6.0.2"
            && desc["project_version"] == "1"
            && desc["project_path"] == project.to_str().context("Project path")?
            && desc["build_dir"] == build.to_str().context("Build path")?
            && desc["config_file"] == project.join("sdkconfig").to_str().context("Config path")?
            && desc["build_type"] == "flash_app"
            && cfg["APP_REPRODUCIBLE_BUILD"] == true
            && build.join(format!("{name}.elf")).is_file()
            && build.join(format!("{name}.bin")).is_file(),
        "Expected completed reproducible ESP32-S3 Full build, IDF v6.0.2 and PROJECT_VER=1"
    );
    let revision = output(
        Command::new("git")
            .current_dir(&idf)
            .args(["rev-parse", "HEAD"]),
    )?;
    let dirty = output(Command::new("git").current_dir(&idf).args([
        "status",
        "--porcelain",
        "--untracked-files=no",
    ]))?;
    ensure!(
        revision == IDF_REV && dirty.is_empty(),
        "Expected clean pinned IDF sources"
    );

    let gcc = Path::new(s(&desc["c_compiler"])?);
    ensure!(
        compiler.canonicalize()?.join("bin/xtensa-esp32s3-elf-gcc") == gcc
            && gcc.canonicalize()? == gcc,
        "Compiler identity differs from native build"
    );
    let meta = &desc["build_component_info"];
    let bsp = Path::new(s(&meta["bsp"]["dir"])?).canonicalize()?;
    ensure!(
        Path::new(s(&declared["bsp"])?) == bsp,
        "Wrong BSP root in native build"
    );
    // Compare in declaration order. Archive order can affect the final ELF.
    for (component, field, root) in [
        ("main", "main", project.join("main")),
        ("bsp", "bsp_sources", bsp.clone()),
    ] {
        let expected = strings(&declared[field])?.into_iter().map(|p| root.join(p));
        let native_sources = strings(&meta[component]["sources"])?
            .into_iter()
            .map(PathBuf::from);
        ensure!(
            native_sources.eq(expected),
            "Stale {component} sources in native build"
        );
    }
    let native = Native {
        project: &project,
        build: &build,
        bsp: &bsp,
        idf: &idf,
        gcc,
        name,
    };
    let database = read(&build.join("compile_commands.json"))?;
    let mut includes = BTreeSet::new();
    let mut commands = json!({});
    for (role, component, root) in [
        ("main", "main", project.join("main")),
        ("bsp", "bsp", bsp.clone()),
        (
            "descriptor",
            "esp_app_format",
            idf.join("components/esp_app_format"),
        ),
        ("entry", "", build.clone()),
    ] {
        let sources = if component.is_empty() {
            vec![build.join(ENTRY)]
        } else {
            strings(&meta[component]["sources"])?
                .into_iter()
                .map(PathBuf::from)
                .collect()
        };
        ensure!(
            !sources.is_empty() && (role != "descriptor" || sources == [idf.join(DESCRIPTOR)]),
            "Expected native sources for {role}"
        );
        for source in sources {
            ensure!(
                source.starts_with(&root)
                    && source.canonicalize()? == source
                    && source.extension().is_some_and(|ext| ext == "c"),
                "Expected a local C source for {role}"
            );
            let options = native
                .compile(arr(&database)?, &source, &mut includes)
                .with_context(|| format!("Capture {role} compile flags"))?;
            ensure!(
                commands[role].is_null() || commands[role] == json!(options),
                "Per-source flags cannot be represented for {role}"
            );
            commands[role] = json!(options);
        }
    }

    ensure!(
        fs::read(build.join(ENTRY))?.is_empty(),
        "Expected empty IDF entry unit"
    );
    copy(&build.join(ENTRY), &sdk.join("build").join(ENTRY))?;
    copy(&idf.join(DESCRIPTOR), &sdk.join("idf").join(DESCRIPTOR))?;
    copy(
        &build.join("config/sdkconfig.h"),
        &sdk.join("build/config/sdkconfig.h"),
    )?;
    let (link, libraries) = native
        .linker(&sdk)
        .context("Capture neutral linker recipe")?;
    super::headers::stage(
        &project,
        &build,
        &idf,
        &sdk,
        &includes.into_iter().collect::<Vec<_>>(),
        &libraries,
    )?;
    toolchain::stage(gcc, &sdk.join("compiler"))?;
    commands["link"] = json!(link);
    commands["idf_revision"] = json!(revision);
    commands["sdkconfig_sha256"] = json!(digest(&build.join("config/sdkconfig.h"))?);
    Ok(commands)
}
