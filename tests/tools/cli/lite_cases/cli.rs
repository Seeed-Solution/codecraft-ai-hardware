//! Keep parser failures distinct from errors returned by the setup operation.
use super::*;

const PLAN: [&str; 7] = [
    "setup",
    "app",
    "--backend",
    "lite",
    "--plan",
    "--archive",
    "profile.bundle",
];
const SIGNED: [[&str; 2]; 5] = [
    ["--index", "index.json"],
    ["--signature", "index.sig"],
    [
        "--public-key",
        "5866666666666666666666666666666666666666666666666666666666666666",
    ],
    ["--channel", "preview"],
    ["--min-generation", "1"],
];

// Help and syntax errors bypass the JSON envelope consumed by invoke().
pub(super) fn raw(dir: &Path, args: &[&str], exit: i32) -> std::process::Output {
    let output = Command::new(env!("CARGO_BIN_EXE_codecraft"))
        .current_dir(dir)
        .args(args)
        .env_remove("IDF_PATH")
        .env_remove("CODECRAFT_LITE_CONFIG")
        .env("CODECRAFT_LITE_STORE", dir.join("isolated-store"))
        .env("PATH", dir.join("tools"))
        .env("PROBE_LOG", dir.join("probed"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(exit), "{args:?}: {output:?}");
    assert!(!dir.join("probed").exists(), "Unexpected tool: {args:?}");
    output
}

pub(super) fn usage_error(dir: &Path, args: &[&str]) {
    let output = raw(dir, args, 2);
    assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Usage:"),
        "{args:?}: {output:?}"
    );
}

// Include empty directories and generated setup records outside the source lock.
fn snapshot(dir: &Path) -> Vec<(std::path::PathBuf, Option<String>)> {
    walkdir::WalkDir::new(dir.join("app"))
        .sort_by_file_name()
        .into_iter()
        .map(|entry| {
            let entry = entry.unwrap();
            assert!(!entry.file_type().is_symlink());
            let hash = entry
                .file_type()
                .is_file()
                .then(|| digest(entry.path()).unwrap());
            (entry.into_path(), hash)
        })
        .collect()
}

#[test]
fn setup_plan_requires_exactly_one_complete_verification_mode() {
    let tmp = export();
    let dir = tmp.path();
    let pin = archive(dir, false);
    fs::write(dir.join("index.json"), b"{}").unwrap();
    fs::write(dir.join("index.sig"), b"truncated").unwrap();
    let before = snapshot(dir);
    let pinned = plan_args(&pin);
    usage_error(dir, &PLAN);
    usage_error(dir, &[&PLAN[..5], SIGNED.as_flattened()].concat());
    usage_error(dir, &[pinned.as_slice(), SIGNED.as_flattened()].concat());
    usage_error(
        dir,
        &[pinned.as_slice(), SIGNED[1..].as_flattened()].concat(),
    );
    for pair in SIGNED {
        let mut incomplete = PLAN.to_vec();
        incomplete.extend(SIGNED.into_iter().filter(|other| *other != pair).flatten());
        usage_error(dir, &incomplete);
        usage_error(dir, &[pinned.as_slice(), &pair].concat());
    }
    assert_eq!(snapshot(dir), before);

    // The complete group must reach signature verification before project writes.
    let signed = [PLAN.as_slice(), SIGNED.as_flattened()].concat();
    let output = raw(dir, &signed, 1);
    let body: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["schema_version"], 2);
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"]["type"], "contract");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("signature"),
        "{body}"
    );
    assert_eq!(snapshot(dir), before);
}

#[test]
fn setup_apply_rejects_plan_inputs_without_consuming_the_reviewed_plan() {
    let tmp = export();
    let dir = tmp.path();
    let pin = archive(dir, false);
    let plan = invoke(dir, &plan_args(&pin), true);
    let apply = apply_args(plan["data"]["plan_sha256"].as_str().unwrap());
    let before = snapshot(dir);
    let plan_only = [
        ["--archive", "profile.bundle"],
        ["--sha256", pin.as_str()],
        ["--base", "package"],
    ];
    for pair in plan_only.into_iter().chain(SIGNED) {
        usage_error(dir, &[apply.as_slice(), &pair].concat());
    }
    usage_error(dir, &[apply.as_slice(), SIGNED.as_flattened()].concat());
    assert_eq!(snapshot(dir), before);
}

#[test]
fn lite_kit_help_lists_commands_and_options() {
    let tmp = tempfile::tempdir().unwrap();
    for (command, expected) in [
        (None, &["create", "list", "start"][..]),
        (Some("create"), &["--input", "--base", "--output"]),
        (Some("list"), &["--kit", "--sha256"]),
        (Some("start"), &["--kit", "--sha256", "--profile"]),
    ] {
        let mut args = vec!["lite", "kit"];
        args.extend(command);
        args.push("--help");
        let output = raw(tmp.path(), &args, 0);
        let help = String::from_utf8(output.stdout).unwrap();
        for name in expected {
            assert!(
                help.split_whitespace().any(|word| word == *name),
                "{args:?} missing {name}: {help}"
            );
        }
    }
}
