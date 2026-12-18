use super::*;

/// Directory name, target, example and optional variant. Keep the directory
/// independent so tests can also exercise mismatched kit names.
pub(super) type Profile<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

const BARS: &str = "display_color_bars";
const INDICATOR: &str = "esp-idf/sensecap-indicator";
pub(super) const WATCHER: &[Profile<'_>] =
    &[(EXAMPLE, TARGET, EXAMPLE, None), (BARS, TARGET, BARS, None)];

// The two Target manifests declare this example. Indicator has both variants.
pub(super) const COLOR_BARS: &[Profile<'_>] = &[
    ("sensecap-watcher--display_color_bars", TARGET, BARS, None),
    (
        "sensecap-indicator--dx--display_color_bars",
        INDICATOR,
        BARS,
        Some("dx"),
    ),
    (
        "sensecap-indicator--gx--display_color_bars",
        INDICATOR,
        BARS,
        Some("gx"),
    ),
];

pub(super) fn input(dir: &Path) {
    input_for(dir, WATCHER);
}

pub(super) fn input_for(dir: &Path, profiles: &[Profile<'_>]) {
    let app = dir.join("app");
    for &(name, target, example, variant) in profiles {
        let pair = dir.join("input").join(name);
        let project = pair.join("project");
        let package = pair.join("package");
        fs::create_dir_all(&pair).unwrap();
        // Reuse export() only when the entire Watcher selection matches.
        if (target, example, variant) == (TARGET, EXAMPLE, None) && app.is_dir() {
            fs::rename(&app, &project).unwrap();
        } else {
            let mut args = vec![
                "new",
                "--target",
                target,
                "--example",
                example,
                "--output",
                project.to_str().unwrap(),
            ];
            if let Some(variant) = variant {
                args.extend(["--variant", variant]);
            }
            invoke(dir, &args, true);
        }
        let mut manifest = profile_for(&project, &package, example);
        // The archive only reuses identical files of at least 4 KiB.
        fs::write(package.join("lib.a"), [0x5a; 4096]).unwrap();
        manifest["tree"] = integrity::tree(&package).unwrap();
        manifest["reference"] = json!({"sha256": hash(name.as_bytes())});
        // Setup can finish, but recipe validation must stop before tool dispatch.
        manifest["recipe"] = json!({"compile":["-fplugin=fixture"], "link":[], "image":[]});
        write(&package.join("manifest.json"), &manifest).unwrap();
    }
}

pub(super) fn create(dir: &Path) -> String {
    create_for(dir, EXAMPLE, WATCHER)
}

pub(super) fn create_for(dir: &Path, base: &str, profiles: &[Profile<'_>]) -> String {
    input_for(dir, profiles);
    let result = invoke(
        dir,
        &[
            "lite", "kit", "create", "--input", "input", "--base", base, "--output", "kit",
        ],
        true,
    );
    let pin = digest(&dir.join("kit/kit.json")).unwrap();
    assert_eq!(result["data"]["kit_sha256"], pin);
    pin
}
