//! Exercise the same platform implementation shipped in the Rust CLI.
use codecraft::platform::lite_source::{auth, cache, frontend, image, packs, partition, solver};

#[path = "../../platforms/esp-idf/source_cache.rs"]
mod source_cache;

#[path = "../../platforms/esp-idf/source_frontend.rs"]
mod source_frontend;
#[path = "../../platforms/esp-idf/source_image.rs"]
mod source_image;
#[path = "../../platforms/esp-idf/source_partition.rs"]
mod source_partition;
#[path = "../../platforms/esp-idf/source_solver.rs"]
mod source_solver;
#[path = "../../platforms/esp-idf/source_store.rs"]
mod source_store;

#[test]
fn source_build_is_explicit_and_never_falls_back() {
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_codecraft"))
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["build-project", ".", "--backend", "lite"][..],
        &["build-project", ".", "--from-source"][..],
        &["build-project", ".", "--from-source", "--backend", "full"][..],
        &["build-project", ".", "--offline"][..],
    ] {
        assert!(!run(args).status.success());
    }
    assert!(run(&["lite", "plan", "--help"]).status.success());
    assert!(run(&["lite", "source-produce", "--help"]).status.success());
}

/// An external application is never committed or sent to the SDK producer.
/// The signed registry must have been made by this release build of the CLI.
#[test]
#[ignore = "requires a trusted source-only export, matching local catalog and independent Full images"]
fn clean_source_matches_full_with_and_without_native_lock() -> anyhow::Result<()> {
    use anyhow::{ensure, Context};
    use codecraft::util::{digest, parse, s};
    use std::{env, fs, path::PathBuf, process::Command};
    let input = |key| -> anyhow::Result<PathBuf> {
        Ok(
            PathBuf::from(env::var_os(key).with_context(|| format!("Missing {key}"))?)
                .canonicalize()?,
        )
    };
    let root = input("CODECRAFT_SOURCE_FIXTURE")?;
    let registry = input("CODECRAFT_SOURCE_REGISTRY")?;
    let public = env::var("CODECRAFT_SOURCE_PUBLIC_KEY")?;
    let oracle = [
        ("app.bin", digest(&input("CODECRAFT_SOURCE_FULL_APP")?)?),
        (
            "firmware.bin",
            digest(&input("CODECRAFT_SOURCE_FULL_FACTORY")?)?,
        ),
    ];
    let mut lock = None;
    let mut inputs = Vec::new();
    for e in walkdir::WalkDir::new(&root) {
        let e = e?;
        if e.depth() == 0 {
            continue;
        }
        let rel = e.path().strip_prefix(&root)?.to_owned();
        let name = e.file_name().to_str().context("Non-UTF-8 fixture")?;
        ensure!(
            !name.starts_with('.') && !matches!(name, "managed_components" | "build" | "sdkconfig"),
            "Require a clean fixture"
        );
        if e.file_type().is_dir() {
            continue;
        }
        ensure!(
            e.file_type().is_file()
                && (matches!(
                    name,
                    "CMakeLists.txt"
                        | "dependencies.lock"
                        | "sdkconfig.defaults"
                        | "partitions.csv"
                        | "idf_component.yml"
                        | "bsp.cmake"
                ) || matches!(
                    rel.extension().and_then(|e| e.to_str()),
                    Some("c" | "h" | "inc" | "txt")
                )),
            "Unexpected non-source fixture input"
        );
        if name == "dependencies.lock" {
            ensure!(lock.replace(rel.clone()).is_none(), "Multiple native locks");
        }
        inputs.push(rel);
    }
    let lock = lock.context("Expected one original native dependency lock")?;
    let mut selected = None;
    for locked in [true, false] {
        let trial = tempfile::tempdir()?;
        let project = trial.path().join("application");
        let store = trial.path().join("store");
        for rel in &inputs {
            if !locked && rel == &lock {
                continue;
            }
            let to = project.join(rel);
            fs::create_dir_all(to.parent().unwrap())?;
            fs::copy(root.join(rel), to)?;
        }
        for cold in [true, false] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_codecraft"));
            command
                .current_dir(trial.path())
                .env_clear()
                .env("HOME", trial.path())
                .env("PATH", "/usr/bin:/bin")
                .env("TMPDIR", trial.path())
                .arg("build-project")
                .arg(&project)
                .args([
                    "--from-source",
                    "--backend",
                    "lite",
                    "--firmware",
                    "factory",
                    "--store",
                ])
                .arg(&store)
                .arg("--public-key")
                .arg(&public);
            if cold {
                command.arg("--registry").arg(&registry);
            } else {
                command.args(["--offline", "--frozen"]);
            }
            let output = command.output()?;
            let doc = parse(std::str::from_utf8(&output.stdout)?)?;
            ensure!(
                output.status.success() && doc["ok"] == true,
                "Failed source-mode check {:?}",
                doc["error"]
            );
            let data = &doc["data"];
            let execution = &data["execution"];
            assert_eq!(data["backend"], "lite");
            assert_eq!(execution["linked"], cold);
            assert_eq!(
                data["installation"]["download_bytes"].as_u64().unwrap() > 0,
                cold
            );
            assert_eq!(
                execution["compiled"],
                if cold {
                    execution["units"].as_u64().unwrap()
                } else {
                    0
                }
            );
            assert_eq!(
                data["solution"],
                *selected.get_or_insert(data["solution"].clone())
            );
            for (name, sha) in &oracle {
                assert_eq!(
                    &digest(&PathBuf::from(s(&data["output"])?).join(name))?,
                    sha
                );
            }
            assert_eq!(project.join(&lock).exists(), locked);
        }
    }
    Ok(())
}
