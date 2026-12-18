//! No shell, PATH lookup, Python, CMake or network on the consumer.
use super::{binary, convert, headers, ldgen, link, object_cache::Cache, Profile};
use crate::util::*;
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Instant,
};

fn path_text(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .context("Expected UTF-8 path")?
        .replace('\\', "/");
    #[cfg(windows)]
    let path = path.strip_prefix("//?/").unwrap_or(&path).to_owned();
    ensure!(
        !path.contains(['{', '}', ',', '\n', '\r', '=']),
        "Ambiguous compiler path: {path}"
    );
    Ok(path)
}

fn tool(compiler: &Path, build: &Path, name: &str, args: &[String]) -> Result<()> {
    let bin = compiler.join("bin");
    let mut cmd = Command::new(bin.join(format!(
        "xtensa-esp32s3-elf-{name}{}",
        env::consts::EXE_SUFFIX
    )));
    cmd.current_dir(build)
        .env_clear()
        .env("PATH", &bin)
        .env("LC_ALL", "C");
    for key in ["SystemRoot", "WINDIR", "TMPDIR", "TEMP", "TMP"] {
        if let Some(v) = env::var_os(key) {
            cmd.env(key, v);
        }
    }
    // In a multi-profile installation, repeated absolute SDK paths can
    // exceed the Windows CreateProcess command-line limit. Give the GCC
    // driver a private response file, also for the link step. Keep it
    // alive through the child and use distinct files for parallel units.
    #[cfg(windows)]
    let _response = if matches!(name, "gcc" | "g++") {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(build)?;
        file.write_all(headers::gcc_response(args)?.as_bytes())?;
        let relative = file
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid response filename")?;
        cmd.arg(format!("@{relative}"));
        Some(file)
    } else {
        cmd.args(args);
        None
    };
    #[cfg(not(windows))]
    cmd.args(args);
    let out = cmd.output().with_context(|| format!("Run staged {name}"))?;
    ensure!(
        out.status.success(),
        "Lite {name} failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr[..out.stderr.len().min(8192)])
    );
    Ok(())
}

// GCC writes a Make rule. Read all actual includes, including system headers,
// and require them to be part of the locked package or staged headers.
// Including a sibling TU would hide dependencies from the object cache.
fn dependencies(
    build: &Path,
    package: &Path,
    source: &Path,
    depfile: &str,
    local: &BTreeSet<PathBuf>,
) -> Result<()> {
    let dep = fs::read_to_string(build.join(depfile))?
        .replace("\\\r\n", " ")
        .replace("\\\n", " ");
    let rule = dep
        .strip_prefix("main:")
        .context("Invalid GCC dependency rule")?;
    let mut seen = false;
    for file in headers::gcc_words(rule).context("Invalid include path")? {
        let actual = build
            .join(&file)
            .canonicalize()
            .with_context(|| format!("Missing included file {file}"))?;
        if actual == source {
            seen = true;
            continue;
        }
        ensure!(
            local.contains(&actual)
                || actual.starts_with(package)
                || actual.starts_with(build.join("config")),
            "Header outside the Lite profile: {file}"
        );
    }
    ensure!(seen, "Missing source in compiler dependency list");
    Ok(())
}

// Only derive paths from checked, flat application filenames. The order of
// objects in libmain.a must not depend on parallel job completion order.
fn parallel(units: &[&str], compile: impl Fn(&str) -> Result<()> + Sync) -> Result<()> {
    if let [one] = units {
        return compile(one);
    }
    let workers = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4)
        .min(units.len());
    thread::scope(|scope| {
        let compile = &compile;
        let tasks = (0..workers)
            .map(|i| {
                thread::Builder::new().spawn_scoped(scope, move || {
                    for name in units[i..].iter().step_by(workers) {
                        compile(name)?;
                    }
                    Ok::<_, anyhow::Error>(())
                })
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        for task in tasks {
            task.join()
                .map_err(|_| anyhow::anyhow!("Lite compile worker panicked"))??;
        }
        Ok(())
    })
}

pub(super) fn compile(
    profile: &Profile,
    package: &Path,
    manifest: &J,
    work: &Path,
    timings: &mut J,
    project: Option<(&Path, &J)>,
) -> Result<J> {
    let t = Instant::now();
    let ex = profile.example;
    let work = work.canonicalize()?;
    let package = package.canonicalize()?;
    let compiler = package.join("compiler");
    let build = work.join("build");
    let single = profile.files.len() == 1;
    let sources = if single {
        work.clone()
    } else {
        work.join("main")
    };
    let recipe = &manifest["recipe"];
    let compile = strings(&recipe["compile"])?;
    let link = strings(&recipe["link"])?;
    let image = strings(&recipe["image"])?;
    headers::validate(&compile)?;
    link::validate(&link, ex)?;
    let cpp = profile
        .files
        .iter()
        .any(|(name, _)| name.ends_with(".cpp"))
        .then(|| headers::cpp_args(&compile, &package))
        .transpose()?;
    let vars = [
        ("{BUILD}", path_text(&build)?),
        ("{SDK}", path_text(&package.join("sdk"))?),
        ("{PROJECT}", path_text(&package.join("project"))?),
        ("{TOOLCHAIN}", path_text(&compiler)?),
    ];
    let expand = |arg: &str| {
        vars.iter()
            .fold(arg.to_owned(), |a, (key, value)| a.replace(key, value))
    };
    fs::create_dir_all(build.join("esp-idf/main"))?;
    for (path, record) in obj(&manifest["tree"])? {
        if !path.starts_with("build/") {
            continue;
        }
        let input = safe(&package, path)?;
        let out = work.join(path);
        fs::create_dir_all(out.parent().context("Missing destination")?)?;
        fs::copy(input, &out)?;
        ensure!(
            digest(&out)? == record["sha256"],
            "Staged input changed: {path}"
        );
    }
    let mut local = BTreeSet::new();
    let mut units = Vec::new();
    if !single {
        fs::create_dir(&sources)?;
    }
    for (name, hash) in &profile.files {
        let src = profile.source.with_file_name(name);
        let staged = sources.join(name);
        let mut input = crate::lite_bundle::regular(&src)?;
        std::io::copy(&mut input, &mut fs::File::create_new(&staged)?)?;
        ensure!(
            digest(&staged)? == *hash,
            "Staged application differs from lock: {name}"
        );
        if name.ends_with(".h") || name.ends_with(".hpp") {
            local.insert(staged);
        } else {
            units.push(name.as_str());
        }
    }
    // Reject inconsistent image settings before running any staged tools.
    // Conversion rechecks the layout after linking, before creating the BIN.
    binary::check_build(&build, ex, &image)?;
    let cache = Cache::new(project, manifest, &profile.fixed, &profile.files)?;
    let dir = path_text(&sources)?;
    timings["stage"] = json!(t.elapsed().as_millis());
    let t = Instant::now();
    parallel(&units, |name| {
        let object = build.join(format!("{name}.obj"));
        if cache.restore(name, &object)? {
            return Ok(());
        }
        let (driver, flags) = if name.ends_with(".cpp") {
            ("g++", cpp.as_ref().context("Missing C++ recipe")?)
        } else {
            ("gcc", &compile)
        };
        let source = sources.join(name);
        let dep = format!("{name}.d");
        // Retain the original one-file replay exactly. When files are
        // added, extend __FILE__ and DWARF maps to the entire main/ directory.
        let mut args = Vec::with_capacity(flags.len() + 5);
        for arg in flags {
            args.push(match arg.as_str() {
                "{OBJECT}" => path_text(&object)?,
                "{SOURCE}" => path_text(&source)?,
                _ if single && arg.contains("={SOURCE}=") => {
                    arg.replace("{SOURCE}", &path_text(&source)?)
                }
                _ if arg.contains("={SOURCE}=") => {
                    let map = arg
                        .strip_suffix("/main.c")
                        .context("Invalid application prefix map")?;
                    map.replace("{SOURCE}", &dir)
                }
                _ => expand(arg),
            });
        }
        args.extend(["-MD", "-MT", "main", "-MF", &dep].map(str::to_owned));
        tool(&compiler, &build, driver, &args).with_context(|| format!("Compile {name}"))?;
        dependencies(&build, &package, &source, &dep, &local)?;
        cache.save(name, &object)
    })?;
    cache.report(timings);
    let archive = "esp-idf/main/libmain.a";
    ensure!(
        !build.join(archive).try_exists()?,
        "Unexpected captured main archive"
    );
    let mut ar = vec!["qc".to_owned(), archive.to_owned()];
    ar.extend(units.iter().map(|name| format!("{name}.obj")));
    tool(&compiler, &build, "ar", &ar)?;
    tool(&compiler, &build, "ranlib", &[archive.to_owned()])?;
    timings["compile"] = json!(t.elapsed().as_millis());
    let t = Instant::now();
    ldgen::generate(&package, &build, &compiler, &ar[2..])?;
    timings["ldgen"] = json!(t.elapsed().as_millis());
    let t = Instant::now();
    let link: Vec<_> = link.iter().map(|arg| expand(arg)).collect();
    tool(&compiler, &build, "g++", &link)?;
    timings["link"] = json!(t.elapsed().as_millis());
    let t = Instant::now();
    convert::convert(&build, ex, &image)?;
    let result = binary::verify(&build, ex)?;
    timings["image"] = json!(t.elapsed().as_millis());
    Ok(result)
}
