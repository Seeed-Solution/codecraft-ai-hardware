pub mod composition;
pub mod config_schema;
#[path = "image.rs"]
pub mod image;
#[path = "lite/mod.rs"]
pub mod lite;
pub mod lite_partitions;
// ESP-IDF command selection and identity. No SDK is needed until probe/build.
use crate::{
    platform::{command_with_env, Adapter, BUILD_TIMEOUT},
    util::*,
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::Path,
    process::Command,
};
use tempfile::{NamedTempFile, TempPath};
pub struct EspIdf;
pub fn version_matches(actual: &str, required: &str) -> bool {
    actual == format!("ESP-IDF v{required}") || actual == format!("ESP-IDF v{required}-dirty")
}
impl Adapter for EspIdf {
    fn lite_candidate(&self, target: &J, inputs: &Graph) -> Result<()> {
        lite::candidate(target, inputs)
    }
    fn lite_inspect(
        &self,
        root: &Path,
        lock: &J,
        package: &Path,
        pin: &str,
        original: bool,
    ) -> Result<J> {
        lite::inspect(root, lock, package, pin, original)
    }
    fn lite_capture(&self, root: &Path, lock: &J, dest: &Path) -> Result<J> {
        lite::capture(root, lock, dest)
    }
    fn lite_build(
        &self,
        root: &Path,
        lock: &J,
        package: &Path,
        pin: &str,
        previous: &J,
    ) -> Result<J> {
        lite::build(root, lock, package, pin, previous)
    }
    fn lite_image_layout(
        &self,
        root: &Path,
        target: &J,
        device: &J,
        package: &Path,
        receipt: &J,
    ) -> Result<J> {
        image::lite_layout(root, target, device, package, receipt)
    }
    fn image_layout(
        &self,
        root: &Path,
        target: &J,
        device: &J,
        example: &str,
        variant: Option<&str>,
    ) -> Result<J> {
        image::layout(root, target, device, example, variant)
    }
    fn image_merge(&self, root: &Path, layout: &J, stage: &Path) -> Result<J> {
        image::merge(root, layout, stage)
    }
    fn image_verify(&self, bundle: &Path, manifest: &J) -> Result<J> {
        image::verify(bundle, manifest)
    }
    fn probe(&self, _root: &Path, t: &J) -> Result<J> {
        // Both checks are read-only. On a full SDK checkout the recursive Git
        // walk and idf.py startup are the two longest parts of each probe.
        let sdk = env::var("IDF_PATH").ok();
        let (version, source) = std::thread::scope(|scope| {
            let version = scope.spawn(|| {
                let argv = idf_prefix(cfg!(windows), sdk.as_deref())?;
                output(Command::new(&argv[0]).args(&argv[1..]).arg("--version"))
            });
            let source = sdk.as_deref().map(|sdk| -> Result<J> {
                let git = |args: &[&str]| output(Command::new("git").arg("-C").arg(sdk).args(args));
                Ok(json!({
                    "sdk_commit": git(&["rev-parse", "HEAD"])?,
                    "sdk_submodules": git(&["submodule", "status", "--recursive"])?,
                    "sdk_changes_sha256": identity(&json!(git(&["diff", "HEAD", "--submodule=diff"])?))
                }))
            });
            (version.join(), source)
        });
        let actual = match version.map_err(|_| anyhow::anyhow!("SDK version probe panicked"))? {
            Ok(v) => v,
            Err(e) => {
                return Ok(
                    json!({"status":"not_run","reason":format!("Activate the declared ESP-IDF SDK: {e}")}),
                )
            }
        };
        if !version_matches(&actual, s(&t["toolchain"]["version"])?) {
            return Ok(
                json!({"status":"not_run","reason":format!("Expected ESP-IDF {}; got {actual}",t["toolchain"]["version"])}),
            );
        }
        let mut toolchain = match source {
            Some(v) => v?,
            None => {
                return Ok(
                    json!({"status":"not_run","reason":"IDF_PATH is required for SDK provenance."}),
                )
            }
        };
        let compiler = output(Command::new("xtensa-esp-elf-gcc").arg("--version"))?;
        let python = output(
            Command::new("python").args(["-c", "import sys; print(sys.version.split()[0])"]),
        )?;
        toolchain["status"] = json!("passed");
        toolchain["version"] = json!(actual);
        toolchain["compiler"] = json!(compiler.lines().next());
        toolchain["python"] = json!(python);
        Ok(toolchain)
    }
    fn build_probed(&self, root: &Path, t: &J, tc: &J) -> Result<Vec<J>> {
        let ccache_available = tc["status"] == "passed"
            && Command::new("ccache")
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success());
        let auto_ccache = ccache_available && env::var_os("IDF_CCACHE_ENABLE").is_none();
        let unset = |variable: &str, option: &str| {
            ccache_available
                && env::var_os(variable).is_none()
                && output(Command::new("ccache").args(["--get-config", option]))
                    .is_ok_and(|value| value.is_empty())
        };
        let use_build_dir = unset("CCACHE_BASEDIR", "base_dir");
        let collect_stats = unset("CCACHE_STATSLOG", "stats_log");
        let mut checks = vec![];
        let variants: Vec<Option<String>> = if obj(&t["variants"])?.is_empty() {
            vec![None]
        } else {
            obj(&t["variants"])?.keys().cloned().map(Some).collect()
        };
        for ex in strings(&t["examples"])? {
            for variant in &variants {
                let name = format!(
                    "{}/{}{}",
                    s(&t["id"])?,
                    ex,
                    variant
                        .as_ref()
                        .map(|v| format!("/{v}"))
                        .unwrap_or_default()
                );
                if tc["status"] != "passed" {
                    checks.push(json!({"name":name,"status":"not_run","reason":tc["reason"],"toolchain":tc}));
                    continue;
                }
                let base = safe(root, s(&t["path"])?)?;
                let mut build = root
                    .join(".codecraft/builds")
                    .join(s(&t["device"])?)
                    .join(&ex);
                if let Some(v) = variant {
                    build = build.join(v);
                }
                let mut argv = idf_prefix(cfg!(windows), env::var("IDF_PATH").ok().as_deref())?;
                argv.extend([
                    "-C".into(),
                    idf_directory(cfg!(windows), &base.join("examples").join(&ex))?,
                    "-B".into(),
                    idf_directory(cfg!(windows), &build)?,
                ]);
                if auto_ccache {
                    argv.push("--ccache".into());
                }
                if let Some(v) = variant {
                    argv.extend(["-D".into(), format!("CODECRAFT_HARDWARE_VARIANT={v}")]);
                }
                argv.push("build".into());
                // Keep counters specific to this case even when builds share one cache.
                let stats = if collect_stats {
                    NamedTempFile::new().ok().map(NamedTempFile::into_temp_path)
                } else {
                    None
                };
                let mut child_env: Vec<_> = stats
                    .iter()
                    .map(|path| ("CCACHE_STATSLOG", path.as_os_str()))
                    .collect();
                // The output tree contains generated configuration and component
                // headers. Keep authored sources and the installed SDK outside the base.
                if use_build_dir {
                    child_env.push(("CCACHE_BASEDIR", build.as_os_str()));
                }
                let mut row = command_with_env(root, &name, &argv, tc, BUILD_TIMEOUT, &child_env)?;
                let log = root.join(s(&row["log"])?);
                row["build_metrics"] = build_metrics(&build, &log, stats.as_ref());
                if row["status"] == "passed" {
                    match verify_composition(root, t, &ex, variant.as_deref(), &build) {
                        Ok(v) => row["composition"] = v,
                        Err(e) => {
                            row["status"] = json!("failed");
                            row["reason"] =
                                json!(format!("Native composition verification failed: {e}"));
                        }
                    }
                }
                checks.push(row);
            }
        }
        Ok(checks)
    }
}
// Rust canonical paths can carry the verbatim drive prefix on Windows.
// Keep the canonical form for all file and containment checks. CMake consumes
// ordinary drive paths, so change only the spelling passed to idf.py.
fn idf_directory(windows: bool, path: &Path) -> Result<String> {
    if !windows {
        return Ok(path.to_string_lossy().into_owned());
    }
    let text = path.to_str().context("Non-UTF-8 ESP-IDF directory")?;
    if let Some(drive) = text.strip_prefix(r"\\?\") {
        if matches!(
            drive.as_bytes(),
            [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]
        ) {
            return Ok(drive.to_owned());
        }
    }
    Ok(text.to_owned())
}

fn idf_prefix(windows: bool, sdk: Option<&str>) -> Result<Vec<String>> {
    if !windows {
        return Ok(vec!["idf.py".into()]);
    }
    // Match ESP-IDF's PowerShell export. Rust won't append .exe to idf.py,
    // and explicit idf.py.exe --version reports the wrapper's own version.
    let sdk = Path::new(sdk.context("IDF_PATH is required to invoke idf.py")?);
    ensure!(sdk.is_absolute(), "IDF_PATH must be absolute");
    let script = sdk.join("tools").join("idf.py");
    ensure!(script.is_file(), "Missing IDF_PATH/tools/idf.py");
    Ok(vec!["python".into(), script.to_string_lossy().into_owned()])
}

#[cfg(test)]
#[path = "../../tests/tools/cli/lite_cases/windows_idf.rs"]
mod windows_idf;

fn build_metrics(build: &Path, log: &Path, stats: Option<&TempPath>) -> J {
    let compile_steps = fs::File::open(log).ok().and_then(|file| {
        BufReader::new(file)
            .lines()
            .try_fold(0u64, |count, line| {
                let line = line?;
                let compile = [
                    "Building C object ",
                    "Building CXX object ",
                    "Building ASM object ",
                ]
                .iter()
                .any(|step| line.contains(step));
                Ok::<_, std::io::Error>(count + u64::from(compile))
            })
            .ok()
    });
    let configured = fs::read_to_string(build.join("CMakeCache.txt"))
        .ok()
        .and_then(|cache| {
            let requested = cache
                .lines()
                .find(|line| line.starts_with("CCACHE_ENABLE:"))?
                .split_once('=')?
                .1;
            Some(
                ["1", "TRUE", "ON", "YES"].contains(&requested.to_ascii_uppercase().as_str())
                    && cache.lines().any(|line| {
                        line.starts_with("CCACHE_FOUND:FILEPATH=") && !line.ends_with("-NOTFOUND")
                    }),
            )
        });
    let counts = stats.filter(|_| configured == Some(true)).and_then(|path| {
        // Ccache writes one statistic ID per line, including on versions
        // without a machine-readable log summary (e.g. Debian's 4.7).
        BufReader::new(fs::File::open(path).ok()?)
            .lines()
            .try_fold((0u64, 0u64), |(hits, misses), line| {
                Ok::<_, std::io::Error>(match line?.as_str() {
                    "direct_cache_hit" | "preprocessed_cache_hit" => (hits + 1, misses),
                    "cache_miss" => (hits, misses + 1),
                    _ => (hits, misses),
                })
            })
            .ok()
    });
    json!({"logged_compile_steps":compile_steps,"ccache":{"configured":configured,
        "hits":counts.map(|n|n.0),"misses":counts.map(|n|n.1)}})
}
fn settings(text: &str, key: &str) -> Result<Vec<String>> {
    let clean = regex::Regex::new(r"(?m)#[^\n]*")?.replace_all(text, "");
    let pattern = regex::Regex::new(&format!(r"set\({key}\s+([^)]*)\)"))?;
    let body = pattern
        .captures(&clean)
        .context("Missing native composition setting")?;
    shlex::split(&body[1]).context("Invalid native setting")
}
// CMakeCache.txt uses native newlines. Compare exactly one selection,
// excluding only the line ending (not spaces or other characters).
fn verify_cached_variant(cache: &str, expected: &str) -> Result<()> {
    let key = regex::Regex::new(r"^CODECRAFT_HARDWARE_VARIANT(?::[^=]+)?=(.*)$")?;
    let mut variants = cache.lines().filter_map(|line| key.captures(line));
    ensure!(
        variants.next().is_some_and(|m| &m[1] == expected) && variants.next().is_none(),
        "Built variant differs from selection"
    );
    Ok(())
}

pub fn verify_composition(
    root: &Path,
    t: &J,
    ex: &str,
    variant: Option<&str>,
    build: &Path,
) -> Result<J> {
    let base = safe(root, s(&t["path"])?)?;
    let text = fs::read_to_string(base.join("examples").join(ex).join("bsp.cmake"))?;
    let sources = settings(&text, "CODECRAFT_BSP_SOURCES")?;
    let requirements = settings(&text, "CODECRAFT_BSP_REQUIRES")?;
    let data = read(&build.join("project_description.json"))?;
    let bsp = &data["build_component_info"]["bsp"];
    let components = strings(&data["build_components"])?;
    ensure!(
        components.contains(&"main".into()) && components.contains(&"bsp".into()),
        "Missing native application/BSP component"
    );
    let expected: std::collections::BTreeSet<_> = sources
        .iter()
        .map(|p| base.join("bsp").join(p).canonicalize())
        .collect::<std::io::Result<_>>()?;
    let actual: std::collections::BTreeSet<_> = strings(&bsp["sources"])?
        .iter()
        .map(|p| Path::new(p).canonicalize())
        .collect::<std::io::Result<_>>()?;
    ensure!(expected == actual, "Built BSP source selection differs");
    let normal = |values: Vec<String>| {
        values
            .into_iter()
            .map(|s| s.trim_start_matches("espressif__").to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    ensure!(
        normal(requirements) == normal(strings(&bsp["reqs"])?),
        "Built BSP requirements differ"
    );
    if let Some(v) = variant {
        let cache = fs::read_to_string(build.join("CMakeCache.txt"))?;
        verify_cached_variant(&cache, v)?;
        let profile = s(&t["variants"][v]["configuration"]["profile"])?;
        let defs = settings(
            &fs::read_to_string(safe(root, profile)?)?,
            "CODECRAFT_VARIANT_DEFINES",
        )?;
        let commands = read(&build.join("compile_commands.json"))?;
        let mut seen = std::collections::BTreeSet::new();
        for cmd in arr(&commands)? {
            let path = Path::new(s(&cmd["file"])?);
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                Path::new(s(&cmd["directory"])?).join(path)
            }
            .canonicalize()?;
            if !expected.contains(&path) {
                continue;
            }
            let tokens = if cmd["arguments"].is_array() {
                strings(&cmd["arguments"])?
            } else {
                shlex::split(s(&cmd["command"])?).context("Invalid compile command")?
            };
            for def in &defs {
                let name = def.split('=').next().unwrap();
                let actual: Vec<_> = tokens
                    .iter()
                    .filter_map(|x| x.strip_prefix("-D"))
                    .filter(|x| x.split('=').next() == Some(name))
                    .collect();
                ensure!(actual == [def], "Variant compile definition mismatch");
            }
            seen.insert(path);
        }
        ensure!(seen == expected, "Missing BSP compile commands");
    }
    Ok(
        json!({"bsp_sources":sources,"bsp_requirements":bsp["reqs"],"build_components":data["build_components"],"variant":variant}),
    )
}
