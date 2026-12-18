//! Replay the signed component interface in a leased, private build directory.
//! Application inputs supply only data and source paths, never shell commands.
use super::cache;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
    thread,
    time::Instant,
};

// The producer and Full reference build use the same date for time macros.
const EPOCH: &str = "1735689600";
const ENTRY: &str = "project_elf_src_esp32s3.c";

fn path_text(path: &Path) -> Result<&str> {
    let p = path.to_str().context("Expected UTF-8 Lite path")?;
    // The linker splits -Wl arguments at commas. Prefix maps split at '='.
    ensure!(
        !p.contains(['@', ',', '=', '\\', '\n', '\r', '\0']),
        "Ambiguous compiler path"
    );
    Ok(p)
}

fn directory(p: &Path) -> Result<PathBuf> {
    ensure!(
        p.is_dir() && !p.is_symlink() && p.canonicalize()? == p,
        "Expected canonical directory without aliases"
    );
    Ok(p.to_owned())
}

// Never let ar append to a previous archive or follow a stale output symlink.
fn clear(p: &Path) -> Result<()> {
    match p.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_file(), "Invalid Lite action output");
            fs::remove_file(p)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

struct Build<'a> {
    recipe: &'a Value,
    project: &'a Path,
    bsp: &'a Path,
    name: &'a str,
    sdk: &'a Path,
    work: &'a Path,
    identity: String,
}

struct Unit {
    role: &'static str,
    src: PathBuf,
    obj: PathBuf,
}

impl Build<'_> {
    fn bin(&self, tool: &str) -> PathBuf {
        self.sdk
            .join("compiler/bin")
            .join(format!("xtensa-esp32s3-elf-{tool}"))
    }

    fn command(&self, kind: &str, src: &Path, output: &Path) -> Result<Vec<String>> {
        let vars = [
            ("@SDK@", path_text(self.sdk)?),
            ("@PROJECT@", path_text(self.project)?),
            ("@BSP@", path_text(self.bsp)?),
            ("@NAME@", self.name),
            ("@OUT@", path_text(self.work)?),
            ("@SRC@", path_text(src)?),
            ("@OBJ@", path_text(output)?),
        ];
        let argv = self.recipe[kind]
            .as_array()
            .context("Missing Lite command")?
            .iter()
            .map(|arg| {
                let mut s = arg.as_str().context("Expected argument string")?.to_owned();
                for (token, value) in vars {
                    s = s.replace(token, value);
                }
                ensure!(
                    !s.contains(['@', '\0', '\r', '\n']),
                    "Invalid or unexpanded Lite argument"
                );
                Ok(s)
            })
            .collect::<Result<Vec<_>>>()?;
        let outputs: Vec<_> = argv.windows(2).filter(|v| v[0] == "-o").collect();
        ensure!(
            outputs.len() == 1 && self.work.join(&outputs[0][1]) == output,
            "Unexpected Lite command output"
        );
        if kind != "link" {
            ensure!(
                argv.iter().any(|arg| arg == "-c") && argv.iter().any(|arg| Path::new(arg) == src),
                "Missing Lite compilation input"
            );
        }
        Ok(argv)
    }

    fn run(&self, tool: &str, argv: &[String]) -> Result<()> {
        let bin = self.bin(tool);
        ensure!(
            argv.first().is_some_and(|cmd| Path::new(cmd) == bin)
                && bin.is_file()
                && bin.canonicalize()? == bin,
            "Expected staged Lite {tool}"
        );
        let out = Command::new(&bin)
            .args(&argv[1..])
            .current_dir(self.work)
            .env_clear()
            .env("PATH", self.sdk.join("compiler/bin"))
            .env("HOME", self.work)
            .env("TMPDIR", self.work)
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", EPOCH)
            .output()
            .with_context(|| format!("Run staged Lite {tool}"))?;
        if !out.status.success() {
            // Keep the first diagnostic, without source lines or the environment.
            let stderr = String::from_utf8_lossy(&out.stderr);
            let message = stderr
                .lines()
                .find(|line| {
                    line.contains("error:")
                        || line.contains("undefined reference")
                        || line.contains("cannot find")
                })
                .or_else(|| stderr.lines().next())
                .unwrap_or("no diagnostic")
                .chars()
                .filter(|c| !c.is_control())
                .take(512)
                .collect::<String>();
            anyhow::bail!("Lite {tool} failed ({}): {message}", out.status);
        }
        Ok(())
    }

    fn compile(&self, unit: &Unit, headers: &cache::Headers) -> Result<bool> {
        let mut argv = self.command(unit.role, &unit.src, &unit.obj)?;
        let dep = unit.obj.with_extension("obj.d");
        argv.extend(
            [
                "-MD",
                "-MF",
                path_text(&dep)?,
                "-MT",
                "cache",
                "-fdiagnostics-color=never",
            ]
            .map(str::to_owned),
        );
        let mut inputs = argv.clone();
        inputs.push(self.identity.clone());
        let key = || cache::compile_key(&inputs, &unit.src, headers, &dep, self.work);
        if cache::hit(&unit.obj, &key()?)? {
            return Ok(false);
        }
        clear(&dep)?;
        clear(&unit.obj)?;
        self.run("gcc", &argv)?;
        // Read the new dependency rule, including any newly visible headers.
        cache::record(&unit.obj, &key()?)?;
        Ok(true)
    }

    fn archive(&self, archive: &Path, members: &[PathBuf]) -> Result<bool> {
        let mut argv = vec![
            path_text(&self.bin("ar"))?.to_owned(),
            "qc".to_owned(),
            path_text(archive)?.to_owned(),
        ];
        for member in members {
            argv.push(path_text(member)?.to_owned());
        }
        let index = vec![
            path_text(&self.bin("ranlib"))?.to_owned(),
            path_text(archive)?.to_owned(),
        ];
        let mut actions = argv.clone();
        actions.extend_from_slice(&index);
        actions.push(self.identity.clone());
        let key = cache::key(&actions, members)?;
        if cache::hit(archive, &key)? {
            return Ok(false);
        }
        clear(archive)?;
        self.run("ar", &argv)?;
        self.run("ranlib", &index)?;
        cache::record(archive, &key)?;
        Ok(true)
    }

    fn link(&self, elf: &Path, artifacts: &[PathBuf]) -> Result<bool> {
        let argv = self.command("link", Path::new(""), elf)?;
        for artifact in artifacts {
            ensure!(
                argv.iter().any(|a| self.work.join(a) == *artifact),
                "Missing local input in Lite link recipe"
            );
        }
        // Preserve the signed argument order, repeats, groups and linker flags.
        let mut inputs = argv.clone();
        inputs.push(self.identity.clone());
        let key = cache::key(&inputs, artifacts)?;
        if cache::hit(elf, &key)? {
            return Ok(false);
        }
        clear(elf)?;
        clear(&self.work.join(format!("{}.map", self.name)))?;
        self.run("g++", &argv)?;
        cache::record(elf, &key)?;
        Ok(true)
    }
}

fn local_units(
    units: &mut Vec<Unit>,
    role: &'static str,
    sources: &Value,
    base: &Path,
    work: &Path,
) -> Result<()> {
    let out = work.join(role);
    fs::create_dir_all(&out)?;
    directory(&out)?;
    let list = sources.as_array().context("Expected local source list")?;
    ensure!(!list.is_empty(), "Empty {role} source list");
    let mut names = BTreeSet::new();
    for item in list {
        let relative = Path::new(item.as_str().context("Expected local source path")?);
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
                && relative.extension().is_some_and(|e| e == "c"),
            "Expected relative C source"
        );
        let src = base.join(relative);
        ensure!(
            src.is_file() && src.canonicalize()? == src,
            "Invalid Lite source path"
        );
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .context("Expected source basename")?;
        ensure!(
            names.insert(name.to_lowercase()),
            "Ambiguous archive member: {name}"
        );
        // IDF linker fragments can select archive members by their native name.
        let obj = out.join(format!("{name}.obj"));
        units.push(Unit { role, src, obj });
    }
    Ok(())
}

fn parallel(build: &Build<'_>, units: &[Unit], headers: &cache::Headers) -> Result<Vec<usize>> {
    let workers = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(6)
        .min(units.len());
    thread::scope(|scope| {
        let handles = (0..workers)
            .map(|i| {
                thread::Builder::new().spawn_scoped(scope, move || {
                    let mut compiled = Vec::new();
                    for idx in (i..units.len()).step_by(workers) {
                        let unit = &units[idx];
                        if build.compile(unit, headers).with_context(|| {
                            format!(
                                "Compile {}",
                                unit.src.file_name().unwrap_or_default().to_string_lossy()
                            )
                        })? {
                            compiled.push(idx);
                        }
                    }
                    Ok::<_, anyhow::Error>(compiled)
                })
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut compiled = Vec::new();
        for job in handles {
            compiled.extend(
                job.join()
                    .map_err(|_| anyhow::anyhow!("Lite compiler worker panicked"))??,
            );
        }
        compiled.sort_unstable();
        Ok(compiled)
    })
}

/// The caller authenticates the SDK, whose directory identity binds its file
/// hashes, and holds the workspace lease through image generation.
pub fn build(scan: &Value, recipe: &Value, sdk: &Path, work: &Path) -> Result<Value> {
    let start = Instant::now();
    fs::create_dir_all(work)?;
    ensure!(
        !work.is_symlink() && !sdk.is_symlink(),
        "Redirected Lite directory"
    );
    let work = directory(&work.canonicalize()?)?;
    let sdk = directory(&sdk.canonicalize()?)?;
    let project = directory(Path::new(
        scan["project"].as_str().context("Missing project")?,
    ))?;
    let bsp = directory(Path::new(scan["bsp"].as_str().context("Missing BSP")?))?;
    let main = directory(&project.join("main"))?;
    let name = scan["name"].as_str().context("Missing project name")?;
    ensure!(
        name.as_bytes()
            .first()
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            && name.len() < 32
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
        "Invalid Lite project name"
    );
    let identity = cache::key(
        &[
            path_text(&work)?.into(),
            path_text(&sdk)?.into(),
            EPOCH.into(),
            recipe.to_string(),
        ],
        &[],
    )?;
    let build = Build {
        recipe,
        project: &project,
        bsp: &bsp,
        name,
        sdk: &sdk,
        work: &work,
        identity,
    };
    let headers = cache::headers(
        &[
            main.clone(),
            directory(&bsp.join("include"))?,
            directory(&bsp.join("src"))?,
        ],
        &sdk,
    )?;
    let mut units = Vec::new();
    local_units(&mut units, "main", &scan["main"], &main, &work)?;
    local_units(&mut units, "bsp", &scan["bsp_sources"], &bsp, &work)?;
    for (role, dir, file) in [
        ("entry", "build", ENTRY),
        (
            "descriptor",
            "idf/components/esp_app_format",
            "esp_app_desc.c",
        ),
    ] {
        let src = sdk.join(dir).join(file);
        ensure!(
            src.is_file() && src.canonicalize()? == src,
            "Missing staged {role} source"
        );
        units.push(Unit {
            role,
            src,
            obj: work.join(format!("{file}.obj")),
        });
    }

    let compiled = parallel(&build, &units, &headers)?;
    let compile_seconds = start.elapsed().as_secs_f64();
    let archive_start = Instant::now();
    let mut artifacts = vec![work.join(format!("{ENTRY}.obj"))];
    let mut archived = 0;
    for (role, file) in [
        ("main", "libmain.a"),
        ("bsp", "libbsp.a"),
        ("descriptor", "libesp_app_format.a"),
    ] {
        // Filter in declaration order regardless of which worker finished first.
        let members = units
            .iter()
            .filter(|u| u.role == role)
            .map(|u| u.obj.clone())
            .collect::<Vec<_>>();
        let archive = work.join(file);
        archived += usize::from(build.archive(&archive, &members)?);
        artifacts.push(archive);
    }
    let archive_seconds = archive_start.elapsed().as_secs_f64();
    let elf = work.join(format!("{name}.elf"));
    let link_start = Instant::now();
    let linked = build.link(&elf, &artifacts)?;
    let link_seconds = link_start.elapsed().as_secs_f64();
    cache::verify(&headers)?;
    let compiled_sources = compiled
        .iter()
        .map(|i| {
            units[*i]
                .src
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "elf": elf, "compiled": compiled.len(), "compiled_sources": compiled_sources,
        "cache_hits": units.len() - compiled.len(), "units": units.len(),
        "archived": archived, "linked": linked,
        "compile_seconds": compile_seconds, "archive_seconds": archive_seconds,
        "link_seconds": link_seconds, "total_seconds": start.elapsed().as_secs_f64()
    }))
}
