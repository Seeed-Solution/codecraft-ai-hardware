//! Host recipe checks and opt-in native multi-source acceptance. Set
//! CODECRAFT_TEST_KIT and CODECRAFT_TEST_KIT_SHA256 to a trusted, pristine
//! Sticky kit and its pinned kit.json digest, then run --test lite_multi -- --ignored.
use anyhow::{ensure, Result};
use codecraft::{
    platform::esp_idf::lite::headers,
    util::{digest, hash, read, s, J},
};
use std::{env, fs, path::Path, process::Command};
use walkdir::WalkDir;

#[cfg(unix)]
#[test]
fn linker_requires_exact_ordered_main_archive_members() -> Result<()> {
    use codecraft::platform::esp_idf::lite::ldgen;
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let build = root.join("build");
    fs::create_dir_all(build.join("esp-idf/main"))?;
    fs::write(build.join("esp-idf/main/libmain.a"), b"!<arch>\n")?;
    fs::create_dir(root.join("ldgen"))?;
    fs::write(root.join("ldgen/sections.ld"), b"fixture")?;
    let script = build.join("esp-idf/esp_system/ld/sections.ld");
    fs::create_dir(root.join("bin"))?;
    let ar = root.join("bin/xtensa-esp-elf-ar");
    fs::write(
        &ar,
        "#!/bin/sh\n[ \"$1\" = t ] || exit 1\nprintf '%s\\n' main.c.obj helper.cpp.obj\n",
    )?;
    fs::set_permissions(ar, fs::Permissions::from_mode(0o755))?;
    let generate = |names: &[&str]| {
        let objects = names.iter().copied().map(String::from).collect::<Vec<_>>();
        ldgen::generate(root, &build, root, &objects)
    };
    for expected in [
        &["main.c.obj"][..],
        &["helper.cpp.obj", "main.c.obj"],
        &["main.c.obj", "helper.cpp.obj", "extra.c.obj"],
    ] {
        let error = generate(expected).unwrap_err();
        assert!(error.to_string().contains("libmain.a members"), "{error}");
        assert!(!script.exists());
    }
    generate(&["main.c.obj", "helper.cpp.obj"])?;
    assert_eq!(fs::read(script)?, b"fixture");
    Ok(())
}

#[test]
fn cpp_recipe_requires_the_packaged_frontend_and_filters_c_only_options() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let package = tmp.path();
    let compile = [
        "-specs={BUILD}/specs/picolibc.specs",
        "-std=gnu23",
        "-Wno-old-style-declaration",
        "-fzero-init-padding-bits=all",
        "-fno-malloc-dce",
        "-o",
        "{OBJECT}",
        "-c",
        "{SOURCE}",
    ]
    .map(String::from);
    assert!(headers::cpp_args(&compile, package).is_err());
    let frontend = package
        .join("compiler/libexec/gcc/xtensa-esp-elf/15.2.0")
        .join(format!("cc1plus{}", env::consts::EXE_SUFFIX));
    fs::create_dir_all(frontend.parent().unwrap())?;
    fs::write(&frontend, "fixture")?;
    assert!(headers::cpp_args(&compile, package).is_err());
    let array = package.join("compiler/xtensa-esp-elf/include/c++/15.2.0/array");
    fs::create_dir_all(array.parent().unwrap())?;
    fs::write(array, "fixture")?;
    let args = headers::cpp_args(&compile, package)?;
    for option in [
        "-std=gnu++26",
        "-fno-rtti",
        "-fno-exceptions",
        "-fuse-cxa-atexit",
        "{OBJECT}",
        "{SOURCE}",
    ] {
        assert!(
            args.iter().any(|v| v == option),
            "missing {option} in {args:?}"
        );
    }
    for option in &compile[1..5] {
        assert!(!args.contains(option), "unexpected {option} in {args:?}");
    }
    fs::remove_file(frontend)?;
    assert!(headers::cpp_args(&compile, package).is_err());
    Ok(())
}

fn copy_kit(kit: &Path, pin: &str, cli: &Path) -> Result<()> {
    let source = fs::canonicalize(env::var("CODECRAFT_TEST_KIT")?)?;
    ensure!(!kit.starts_with(&source));
    for entry in WalkDir::new(&source) {
        let entry = entry?;
        let dest = kit.join(entry.path().strip_prefix(&source)?);
        if entry.file_type().is_dir() {
            fs::create_dir(dest)?;
        } else {
            ensure!(entry.file_type().is_file(), "Unexpected kit entry");
            fs::copy(entry.path(), dest)?;
        }
    }
    let index = kit.join("kit.json");
    ensure!(digest(&index)? == pin, "Untrusted kit manifest");
    ensure!(
        read(&index)?["cli_sha256"] == digest(cli)?,
        "Untrusted kit CLI"
    );
    Ok(())
}

fn build_report(
    app: &Path,
    report: &J,
    counts: Option<(u64, u64)>,
    marker: &[u8],
) -> Result<String> {
    let lock = read(&app.join("codecraft.lock"))?;
    ensure!(
        report["backend"] == "lite"
            && report["results"][0]["status"] == "passed"
            && report["cache_hit"] == counts.is_none()
            && report["project_source_digest"] == lock["source_digest"]
            && report["resolved_toolchain"] == lock["resolved_toolchain"],
        "Unexpected Lite build: {report}"
    );
    if let Some((hits, misses)) = counts {
        let times = &report["timings_ms"];
        ensure!(
            times["object_hits"] == hits && times["object_misses"] == misses,
            "Expected {hits} object hits and {misses} misses, got {times}"
        );
    }
    let bin = fs::canonicalize(s(&report["bin"])?)?;
    ensure!(bin.starts_with(app));
    let bytes = fs::read(bin)?;
    let sha = hash(&bytes);
    ensure!(
        report["image"]["sha256"] == sha && bytes.windows(marker.len()).any(|w| w == marker),
        "BIN does not match the locked sources"
    );
    Ok(sha)
}

#[test]
#[ignore = "requires a trusted local Sticky Lite kit with the native compiler"]
fn sticky_replays_only_unchanged_objects_and_rejects_corrupt_cache() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let kit = root.join("kit");
    let cli = kit.join(format!("codecraft{}", env::consts::EXE_SUFFIX));
    let pin = env::var("CODECRAFT_TEST_KIT_SHA256")?;
    copy_kit(&kit, &pin, &cli)?;
    let run = |cwd: &Path, args: &[&str], success: bool| -> Result<J> {
        let mut cmd = Command::new(&cli);
        cmd.current_dir(cwd)
            .env_clear()
            .env("PATH", "")
            .env("HOME", &root)
            .env("CODECRAFT_LITE_STORE", root.join("store"))
            .args(args);
        for key in [
            "SYSTEMROOT",
            "WINDIR",
            "COMSPEC",
            "PATHEXT",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let output = cmd.output()?;
        let result: J = serde_json::from_slice(&output.stdout)?;
        ensure!(
            output.status.success() == success
                && result["schema_version"] == 2
                && result["ok"] == success,
            "{args:?}: {result}"
        );
        Ok(result)
    };
    let start = run(
        &kit,
        &[
            "lite",
            "kit",
            "start",
            "--kit",
            ".",
            "--sha256",
            &pin,
            "--target",
            "esp-idf/reterminal-sticky",
            "--example",
            "epd_hello",
        ],
        true,
    )?;
    let app = kit.join("examples").join(s(&start["data"]["profile"])?);
    let main = app.join("devices/reterminal-sticky/targets/examples/epd_hello/main");
    let header = main.join("helper.h");
    let helper = main.join("helper.c");
    fs::write(
        main.join("main.c"),
        concat!(
            "#include \"helper.h\"\n",
            "const char *volatile output;\n",
            "void app_main(void) { output = marker(); }\n"
        ),
    )?;
    let write_header = |label: &str| {
        fs::write(
            &header,
            format!("#define LABEL \"{label}\"\nconst char *marker(void);\n"),
        )
    };
    let write_helper = |suffix: &str| {
        let source = format!(
            "#include \"helper.h\"\nconst char *marker(void) {{ return LABEL \"{suffix}\"; }}\n"
        );
        fs::write(&helper, source)
    };
    write_header("sticky-one")?;
    write_helper("-A")?;
    let build = ["build-project", "."];
    let review = ["lock-project", "."];
    let stale = run(&app, &build, false)?;
    ensure!(
        s(&stale["error"]["message"])?.contains("Source differs from lock"),
        "{stale}"
    );
    let rebuild = |counts, marker: &[u8]| {
        run(&app, &review, true)?;
        build_report(
            &app,
            &run(&app, &build, true)?["data"],
            Some(counts),
            marker,
        )
    };
    let initial = rebuild((0, 2), b"sticky-one-A")?;
    let cached = build_report(
        &app,
        &run(&app, &build, true)?["data"],
        None,
        b"sticky-one-A",
    )?;
    assert_eq!(cached, initial);
    write_helper("-B")?;
    let edited = rebuild((1, 1), b"sticky-one-B")?;
    assert_ne!(edited, initial);
    write_header("sticky-two")?;
    assert_ne!(rebuild((0, 2), b"sticky-two-B")?, edited);

    // A source edit bypasses the whole-image cache. The unchanged main.c
    // would otherwise reuse its object, so damage both slots in place.
    let mut damaged = 0;
    for entry in fs::read_dir(app.join(".codecraft/lite-objects"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "obj") {
            let mut bytes = fs::read(&path)?;
            bytes[0] ^= 1;
            fs::write(path, bytes)?;
            damaged += 1;
        }
    }
    assert_eq!(damaged, 2);
    write_helper("-C")?;
    run(&app, &review, true)?;
    let failed = run(&app, &build, false)?;
    ensure!(
        s(&failed["error"]["message"])?.contains("Cached Lite object integrity failure: main.c"),
        "{failed}"
    );
    assert_eq!(
        read(&app.join(".codecraft/lite-receipt.json"))?["status"],
        "not_run"
    );
    Ok(())
}
