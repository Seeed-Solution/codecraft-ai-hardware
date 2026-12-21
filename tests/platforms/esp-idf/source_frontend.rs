//! Source discovery and declaration parsing must work with no SDK or generated files.
use super::frontend;
use anyhow::Result;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

const TARGET: &str = "devices/reterminal-sticky/targets";
const HELPER: &str = "platforms/esp-idf/cmake/bsp.cmake";
const PROJECT: &str = r#"cmake_minimum_required(VERSION 3.22)
set(EXTRA_COMPONENT_DIRS "${CMAKE_CURRENT_SOURCE_DIR}/../../bsp")
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
idf_build_set_property(MINIMAL_BUILD ON)
project(sample)
"#;
const MAIN: &str = r#"# Ignore this comment with a closing parenthesis )
idf_component_register(
    SRCS "main.c" "screen.c"
    INCLUDE_DIRS "."
    REQUIRES bsp esp_psram
)
"#;
const BSP: &str = r#"include("${CMAKE_CURRENT_LIST_DIR}/../../../../platforms/esp-idf/cmake/bsp.cmake")
idf_component_register(
    SRCS ${CODECRAFT_BSP_SOURCES}
    INCLUDE_DIRS "include"
    PRIV_INCLUDE_DIRS "src"
    REQUIRES ${CODECRAFT_BSP_REQUIRES}
)
"#;
const SELECTION: &str = r#"set(CODECRAFT_BSP_SOURCES "src/panel.c")
set(CODECRAFT_BSP_REQUIRES esp_driver_spi log)
"#;

fn project(root: &Path, folder: &str) -> Result<PathBuf> {
    let target = root.join(TARGET);
    let app = target.join("examples").join(folder);
    let bsp = target.join("bsp");
    let helper = root.join(HELPER);
    fs::create_dir_all(helper.parent().unwrap())?;
    fs::write(
        helper,
        include_bytes!("../../../platforms/esp-idf/cmake/bsp.cmake"),
    )?;
    fs::create_dir_all(bsp.join("include"))?;
    fs::create_dir_all(bsp.join("src"))?;
    fs::write(bsp.join("CMakeLists.txt"), BSP)?;
    fs::write(bsp.join("src/panel.c"), "void panel(void) {}")?;
    fs::create_dir_all(app.join("main"))?;
    fs::write(app.join("CMakeLists.txt"), PROJECT)?;
    fs::write(app.join("bsp.cmake"), SELECTION)?;
    fs::write(app.join("main/CMakeLists.txt"), MAIN)?;
    fs::write(app.join("main/main.c"), "void app_main(void) {}")?;
    fs::write(app.join("main/screen.c"), "void screen(void) {}")?;
    Ok(app)
}

#[test]
fn native_and_export_roots_select_only_declared_sources() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = project(&root, "renamed")?;
    fs::write(app.join("main/other.c"), "#error not selected")?;
    fs::write(
        root.join(TARGET).join("bsp/src/other.c"),
        "#error not selected",
    )?;

    let source = frontend::scan(&app)?;
    assert_eq!(source["target"], "esp-idf/reterminal-sticky");
    assert_eq!(source["project"], json!(app));
    assert_eq!(source["name"], "sample");
    assert_eq!(source["main"], json!(["main.c", "screen.c"]));
    assert_eq!(source["includes"], json!(["."]));
    assert_eq!(source["requires"], json!(["bsp", "esp_psram"]));
    assert_eq!(source["bsp"], json!(root.join(TARGET).join("bsp")));
    assert_eq!(source["bsp_sources"], json!(["src/panel.c"]));
    assert_eq!(source["bsp_requires"], json!(["esp_driver_spi", "log"]));
    assert_eq!(frontend::scan(&root)?, source);

    // Stale locks and generated trees must never displace the source graph.
    let legacy = r#"{"schema_version":3,"project":"decoy"}"#;
    fs::write(root.join("codecraft.lock"), legacy)?;
    project(&root.join(".private"), "hidden")?;
    project(&root.join("build"), "stale")?;
    assert_eq!(frontend::scan(&root)?, source);
    assert_eq!(fs::read_to_string(root.join("codecraft.lock"))?, legacy);
    assert!(!app.join("dependencies.lock").exists());
    assert!(!app.join("build").exists());
    Ok(())
}

#[test]
fn root_ambiguity_requires_explicit_selection_and_respects_project_name() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    project(&root, "one")?;
    let second = project(&root, "two")?;
    fs::write(
        second.join("CMakeLists.txt"),
        PROJECT.replace("sample", "clock"),
    )?;
    assert!(frontend::scan(&root).is_err());
    let selected = frontend::scan(&second)?;
    assert_eq!(selected["name"], "clock");
    assert_eq!(selected["project"], json!(second));
    Ok(())
}

#[test]
fn standalone_local_bsp_and_reordered_fields_keep_the_correct_sources() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = project(&root, "sample")?;
    fs::rename(root.join(TARGET).join("bsp"), root.join("bsp"))?;
    for entry in ["main", "bsp.cmake"] {
        fs::rename(app.join(entry), root.join(entry))?;
    }
    fs::remove_dir_all(root.join("devices"))?;
    fs::write(
        root.join("CMakeLists.txt"),
        PROJECT.replace("/../../bsp", "/bsp"),
    )?;
    fs::write(
        root.join("bsp/CMakeLists.txt"),
        BSP.replace("../../../../platforms", "../platforms"),
    )?;
    fs::write(
        root.join("main/CMakeLists.txt"),
        r#"IDF_COMPONENT_REGISTER(REQUIRES bsp esp_psram
             INCLUDE_DIRS "." SRCS "screen.c" "main.c"
             PRIV_REQUIRES log)"#,
    )?;
    let source = frontend::scan(&root)?;
    assert!(source["target"].is_null());
    assert_eq!(source["bsp"], json!(root.join("bsp")));
    assert_eq!(source["main"], json!(["screen.c", "main.c"]));
    assert_eq!(source["requires"], json!(["bsp", "esp_psram"]));
    assert_eq!(source["priv_requires"], json!(["log"]));
    assert_eq!(source["bsp_sources"], json!(["src/panel.c"]));
    Ok(())
}

#[test]
fn unsupported_cmake_and_modified_helpers_fail_without_execution() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = project(&root, "sample")?;
    let marker = root.join("should_not_exist");
    let action = format!("\nfile(WRITE \"{}\" \"unexpected\")\n", marker.display());
    for path in [
        app.join("CMakeLists.txt"),
        app.join("main/CMakeLists.txt"),
        app.join("bsp.cmake"),
        root.join(TARGET).join("bsp/CMakeLists.txt"),
        root.join(HELPER),
    ] {
        let original = fs::read_to_string(&path)?;
        fs::write(&path, format!("{original}{action}"))?;
        assert!(frontend::scan(&app).is_err(), "accepted {}", path.display());
        assert!(!marker.exists());
        fs::write(path, original)?;
    }
    frontend::scan(&app)?;
    Ok(())
}

#[test]
fn native_hooks_cannot_change_the_graph_behind_a_valid_registration() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = project(&root, "sample")?;
    frontend::scan(&app)?;
    for path in [
        app.join("main/Kconfig"),
        app.join("main/Kconfig.projbuild"),
        root.join(TARGET).join("bsp/project_include.cmake"),
    ] {
        fs::write(&path, "# Unqualified native hook\n")?;
        assert!(frontend::scan(&app).is_err(), "ignored {}", path.display());
        fs::remove_file(path)?;
    }
    let component = app.join("components/other");
    fs::create_dir_all(&component)?;
    fs::write(component.join("CMakeLists.txt"), "idf_component_register()")?;
    assert!(frontend::scan(&app).is_err());
    Ok(())
}

#[test]
fn reject_dynamic_aliasing_and_escaping_source_declarations() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = project(&tmp.path().canonicalize()?, "sample")?;
    // The traversal destination exists, so a missing-file check cannot pass this test.
    fs::write(app.join("outside.c"), "void outside(void) {}")?;
    for bad in [
        "${FILES}",
        "$ENV{FILES}",
        "$<CONFIG:Debug>",
        "../outside.c",
        "main.c",
        "MAIN.c",
        "./main.c",
    ] {
        fs::write(
            app.join("main/CMakeLists.txt"),
            MAIN.replace("screen.c", bad),
        )?;
        assert!(frontend::scan(&app).is_err(), "accepted {bad}");
    }
    for bad in [
        MAIN.replace("REQUIRES", "INCLUDE_DIRS \".\" REQUIRES"),
        MAIN.replace("REQUIRES", "PRIV_REQUIRES esp_psram REQUIRES"),
        MAIN.replace("REQUIRES", "EMBED_FILES \"screen.c\" REQUIRES"),
        MAIN.replace("REQUIRES bsp", "REQUIRES"),
        MAIN.replace("INCLUDE_DIRS \".\"", "INCLUDE_DIRS \"..\""),
        format!("if(ON)\n{MAIN}\nendif()"),
    ] {
        fs::write(app.join("main/CMakeLists.txt"), &bad)?;
        assert!(frontend::scan(&app).is_err(), "accepted {bad}");
    }
    Ok(())
}

#[test]
fn hidden_directories_are_ignored_and_cannot_be_include_roots() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = project(&tmp.path().canonicalize()?, "sample")?;
    let main = app.join("main");
    let private = main.join(".private");
    fs::create_dir(&private)?;
    // This invalid header would break source discovery if the private tree were read.
    fs::write(private.join("ignored.h"), [0xff])?;
    fs::write(main.join("main.c"), "#include \"screen.h\"\n")?;
    let header = main.join("screen.h");
    fs::write(&header, "#include <driver/gpio.h>\n")?;
    frontend::scan(&app)?;
    for input in [
        r#"#include ".private/ignored.h""#,
        r#"#include "../outside.h""#,
        r#"#include "/outside.h""#,
        "#include DYNAMIC_HEADER",
        "#include_next <screen.h>",
        r#"#embed "payload.bin""#,
    ] {
        fs::write(&header, input)?;
        assert!(frontend::scan(&app).is_err(), "accepted {input}");
    }
    Ok(())
}

#[test]
fn missing_application_bsp_and_helper_inputs_block_discovery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = project(&root, "sample")?;
    for path in [
        app.join("main/screen.c"),
        app.join("main/CMakeLists.txt"),
        app.join("bsp.cmake"),
        root.join(TARGET).join("bsp/src/panel.c"),
        root.join(HELPER),
    ] {
        let original = fs::read(&path)?;
        fs::remove_file(&path)?;
        assert!(
            frontend::scan(&app).is_err(),
            "ignored missing {}",
            path.display()
        );
        fs::write(path, original)?;
    }
    frontend::scan(&app)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn source_and_helper_symlinks_cannot_escape_the_export() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("export");
    let app = project(&root, "sample")?;
    for path in [
        app.join("main/screen.c"),
        root.join(TARGET).join("bsp/src/panel.c"),
        root.join(HELPER),
    ] {
        let external = root.parent().unwrap().join("external");
        fs::rename(&path, &external)?;
        std::os::unix::fs::symlink(&external, &path)?;
        assert!(frontend::scan(&app).is_err(), "followed {}", path.display());
        fs::remove_file(&path)?;
        fs::rename(external, path)?;
    }
    frontend::scan(&app)?;
    Ok(())
}
