//! Exercise the agent-facing CLI in disposable projects, with no native SDK.
use super::*;

const STICKY: &str = "esp-idf/reterminal-sticky";
const DISPLAY: &str = "epd_hello";
// This is the private export, outside the kit. Its lock is byte-for-byte
// identical to the template's until the first reviewed toolchain binding.
const PROJECT: &str = "input/epd_hello/project";
const TEMPLATE: &str = "kit/examples/epd_hello";

fn pinned(pin: &str) -> [&str; 8] {
    [
        "setup",
        "--project",
        PROJECT,
        "--auto",
        "--kit",
        "kit",
        "--sha256",
        pin,
    ]
}

#[test]
fn auto_setup_and_factory_flags_reject_ambiguous_requests() {
    let tmp = workspace();
    let dir = tmp.path();
    for options in [
        &["app", "--project", "other"][..],
        &["--kit", "kit"],
        &["--sha256", "unpaired"],
        &["--backend", "lite"],
        &["--apply", "--plan-sha256", "unexpected"],
        &["--plan", "--archive", "a", "--sha256", "b"],
        &["--plan-sha256", "unexpected"],
        &["--kit", "kit", "--sha256", "pin", "--base", "donor"],
        &["--archive", "archive", "--sha256", "pin"],
        &["--base", "unexpected"],
    ] {
        cli::usage_error(dir, &[&["setup", "--auto"][..], options].concat());
    }
    let manual = ["setup", "--backend", "lite"];
    cli::usage_error(
        dir,
        &[
            manual.as_slice(),
            &["--apply", "--plan-sha256", "pin", "--kit", "kit"],
        ]
        .concat(),
    );
    cli::usage_error(
        dir,
        &[
            manual.as_slice(),
            &[
                "--plan",
                "--archive",
                "a",
                "--sha256",
                "pin",
                "--plan-sha256",
                "pin",
            ],
        ]
        .concat(),
    );
    cli::usage_error(dir, &["build-project", "app", "--output", "release"]);
    let invalid = cli::raw(dir, &["build-project", "app", "--firmware", "ota"], 2);
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid value"));
    assert!(!dir.join("release").exists());
}

#[test]
fn auto_setup_requires_pinned_matching_project_and_keeps_full_selection() {
    let tmp = workspace();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, DISPLAY, &[(DISPLAY, STICKY, DISPLAY, None)]);
    let project = dir.join(PROJECT);
    let lock = project.join("codecraft.lock");
    let pristine = integrity::tree(&project).unwrap();
    let missing = invoke(dir, &["setup", PROJECT, "--auto"], false);
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--kit"),
        "{missing}"
    );
    let rejected = invoke(dir, &pinned(&hash(b"wrong kit")), false);
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("digest"),
        "{rejected}"
    );
    assert_eq!(integrity::tree(&project).unwrap(), pristine);
    assert!(!project.join(".codecraft").exists());

    // Semantically equivalent JSON cannot bypass the template's byte pin.
    let mut changed = fs::read(&lock).unwrap();
    changed.push(b'\n');
    fs::write(&lock, &changed).unwrap();
    let mismatch = invoke(dir, &pinned(&pin), false);
    assert!(
        mismatch["error"]["message"]
            .as_str()
            .unwrap()
            .contains("lock digest"),
        "{mismatch}"
    );
    assert_eq!(fs::read(&lock).unwrap(), changed);
    assert!(!project.join(".codecraft").exists());

    let mut selected = read(&lock).unwrap();
    selected["resolved_toolchain"] = json!({"status":"passed", "compiler":"selected Full SDK"});
    write(&lock, &selected).unwrap();
    let before = digest(&lock).unwrap();
    for args in [&pinned(&pin)[..], &["setup", PROJECT, "--auto"]] {
        let refused = invoke(dir, args, false);
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Full"),
            "{refused}"
        );
        assert_eq!(digest(&lock).unwrap(), before);
        assert!(!project.join(".codecraft").exists());
    }
}

#[test]
fn auto_setup_binds_checks_and_restores_sticky_without_compiling() {
    let tmp = workspace();
    let dir = tmp.path();
    let pin = kit_fixture::create_for(dir, DISPLAY, &[(DISPLAY, STICKY, DISPLAY, None)]);
    let project = dir.join(PROJECT);
    let lock = project.join("codecraft.lock");
    let template = dir.join(TEMPLATE);
    let template_before = integrity::tree(&template).unwrap();
    let state = project.join(".codecraft");
    let pristine_lock = fs::read(&lock).unwrap();
    let first = invoke(dir, &pinned(&pin), true);
    let result = &first["data"];
    assert_eq!(result["status"], "passed");
    assert_eq!(result["backend"], "lite");
    assert_eq!(result["target"], STICKY);
    assert_eq!(result["example"], DISPLAY);
    assert_eq!(result.get("variant"), Some(&Value::Null));
    assert_eq!(result["profile"], DISPLAY);
    assert_eq!(result["cache_hit"], false);
    assert_eq!(result["restored"], false);
    assert_eq!(result["additional_bytes"], result["installed_bytes"]);
    assert_eq!(result["download_bytes"], 0);
    assert_eq!(result["device_verification"], "not_run");
    assert!(result["installed_bytes"].as_u64().unwrap() > 0);
    assert_eq!(
        read(&lock).unwrap()["resolved_toolchain"]["backend"],
        "lite"
    );
    let bound = digest(&lock).unwrap();
    // Simulate an interruption between SDK installation and binding.
    fs::write(&lock, pristine_lock).unwrap();
    let resumed = invoke(dir, &pinned(&pin), true);
    assert_eq!(resumed["data"]["cache_hit"], true);
    assert_eq!(resumed["data"]["additional_bytes"], 0);
    assert_eq!(digest(&lock).unwrap(), bound);
    let warm = invoke(dir, &["setup", PROJECT, "--auto"], true);
    assert_eq!(warm["data"]["cache_hit"], true);
    assert_eq!(warm["data"]["restored"], false);
    assert_eq!(warm["data"]["profile"], Value::Null);
    assert_eq!(warm["data"]["additional_bytes"], 0);
    assert_eq!(warm["data"]["installed_bytes"], result["installed_bytes"]);
    assert_eq!(digest(&lock).unwrap(), bound);
    assert!(!state.join("build-attempt.json").exists());

    // A cached project cannot bypass a supplied bad pin or silently rebind.
    invoke(dir, &pinned(&hash(b"wrong kit")), false);
    fs::rename(&state, dir.join("previous-install")).unwrap();
    invoke(dir, &["setup", PROJECT, "--auto"], false);
    assert_eq!(digest(&lock).unwrap(), bound);
    let restored = invoke(dir, &pinned(&pin), true);
    assert_eq!(restored["data"]["cache_hit"], false);
    assert_eq!(restored["data"]["restored"], true);
    assert_eq!(
        restored["data"]["additional_bytes"],
        result["installed_bytes"]
    );
    assert_eq!(digest(&lock).unwrap(), bound);
    assert!(state.join("lite-install.json").is_file());
    assert!(!state.join("build-attempt.json").exists());

    // The fixture deliberately rejects compilation. Factory delivery must
    // stop before publishing anything or trying the Full toolchain.
    let failed = invoke(
        dir,
        &[
            "build-project",
            PROJECT,
            "--firmware",
            "factory",
            "--output",
            "release",
        ],
        false,
    );
    assert!(failed["data"].get("firmware").is_none(), "{failed}");
    assert_eq!(
        read(&state.join("build-attempt.json")).unwrap()["backend"],
        "lite"
    );
    assert!(!dir.join("release").exists());
    assert_eq!(digest(&lock).unwrap(), bound);

    // The verified lock and receipt must not conceal changed installed bytes.
    let installed = read(&state.join("lite-install.json")).unwrap();
    let archive = Path::new(installed["package"].as_str().unwrap()).join("lib.a");
    fs::write(&archive, b"corrupt").unwrap();
    invoke(dir, &["setup", PROJECT, "--auto"], false);
    invoke(dir, &pinned(&pin), false);
    assert_eq!(fs::read(&archive).unwrap(), b"corrupt");
    assert_eq!(digest(&lock).unwrap(), bound);
    assert_eq!(integrity::tree(&template).unwrap(), template_before);
    assert!(!template.join(".codecraft").exists());
}

#[test]
fn factory_refuses_existing_output_before_starting_a_build() {
    let tmp = workspace();
    let dir = tmp.path();
    let output = dir.join("existing");
    fs::create_dir(&output).unwrap();
    fs::create_dir(dir.join("app")).unwrap();
    fs::write(output.join("firmware.bin"), b"previous").unwrap();
    let before = integrity::tree(&output).unwrap();
    let rejected = invoke(
        dir,
        &[
            "build-project",
            "app",
            "--firmware",
            "factory",
            "--output",
            "existing",
        ],
        false,
    );
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Output must be new"),
        "{rejected}"
    );
    assert!(!dir.join("app/.codecraft").exists());
    assert_eq!(integrity::tree(&output).unwrap(), before);
}
