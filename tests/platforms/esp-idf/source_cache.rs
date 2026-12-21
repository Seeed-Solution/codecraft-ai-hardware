//! Exercise native action receipts without a toolchain or an application.
use super::cache;
use anyhow::Result;
use std::{fs, path::Path};

fn compilation(root: &Path, flags: &[String]) -> Result<String> {
    let headers = cache::headers(&[root.join("main")], &root.join("sdk"))?;
    cache::compile_key(
        flags,
        &root.join("main/ui.c"),
        &headers,
        &root.join("unit.d"),
        root,
    )
}

#[test]
fn source_actions_track_only_included_contents_and_all_shadow_names() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::create_dir(root.join("sdk"))?;
    let local = root.join("main");
    fs::create_dir(&local)?;
    fs::write(local.join("ui.c"), "one")?;
    fs::write(local.join("font_data.c"), "unrelated")?;
    fs::write(local.join("ui #$.h"), "on")?;
    fs::write(root.join("sdk/widget.h"), "sdk header")?;
    fs::write(
        root.join("unit.d"),
        "cache: main/ui.c \\\n main/ui\\ \\#$$.h sdk/widget.h\n",
    )?;
    let flags = ["gcc".into(), "sdk-and-flags-A".into()];
    let key = || compilation(&root, &flags);
    let first = key()?;
    assert!(!first.is_empty());
    fs::write(local.join("font_data.c"), "new font")?;
    assert_eq!(first, key()?);
    assert_ne!(first, compilation(&root, &["gcc".into(), "sdk-B".into()])?);
    fs::write(local.join("ui #$.h"), "no")?;
    let second = key()?;
    assert_ne!(first, second);
    fs::write(local.join("ui.c"), "two")?;
    let third = key()?;
    assert_ne!(second, third);
    fs::write(local.join("widget.h"), "shadows sdk/widget.h")?;
    assert_ne!(third, key()?);
    Ok(())
}

#[test]
fn source_actions_require_a_fresh_complete_dependency_rule() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::create_dir(root.join("sdk"))?;
    let main = root.join("main");
    fs::create_dir(&main)?;
    fs::write(main.join("ui.c"), "")?;
    fs::create_dir(main.join(".private"))?;
    fs::write(main.join(".private/value.h"), "synthetic")?;
    let out = root.join("ui.obj");
    fs::write(&out, "compiler output")?;
    let key = || compilation(&root, &[]);
    assert!(key()?.is_empty());
    for invalid in [
        "corrupt",
        "cache: main/ui.c\nother: header",
        "cache: main/ui.c main/missing.h",
        "cache: main/ui.c main/.private/value.h",
        "cache: main/ui.c outside.h",
        "cache: sdk/header.h",
    ] {
        fs::write(root.join("unit.d"), invalid)?;
        let miss = key()?;
        assert!(miss.is_empty());
        assert!(!cache::hit(&out, &miss)?);
        assert!(cache::record(&out, &miss).is_err());
    }
    let snapshot = cache::headers(std::slice::from_ref(&main), &root.join("sdk"))?;
    cache::verify(&snapshot)?;
    fs::remove_file(main.join("ui.c"))?;
    assert!(cache::verify(&snapshot).is_err());
    Ok(())
}

#[test]
fn source_archive_and_link_bind_order_and_recheck_actual_output_bytes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let a = root.join("a.obj");
    let b = root.join("b.obj");
    let out = root.join("app.elf");
    fs::write(&a, "a")?;
    fs::write(&b, "b")?;
    let inputs = [a.clone(), b.clone()];
    let argv = ["link".into(), "a".into(), "b".into(), "a".into()];
    let first = cache::key(&argv, &inputs)?;
    assert_ne!(first, cache::key(&argv, &[b, a.clone()])?);
    assert_ne!(first, cache::key(&argv[..3], &inputs)?);
    fs::write(a, "A")?;
    assert_ne!(first, cache::key(&argv, &inputs)?);
    assert!(!cache::hit(&out, &first)?);
    fs::write(&out, "good")?;
    cache::record(&out, &first)?;
    assert!(cache::hit(&out, &first)?);
    fs::write(&out, "fake")?;
    assert!(!cache::hit(&out, &first)?);
    fs::write(&out, "good")?;
    fs::write(root.join("app.elf.action"), "invalid receipt")?;
    assert!(!cache::hit(&out, &first)?);
    Ok(())
}

#[cfg(unix)]
#[test]
fn source_actions_reject_redirected_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let sdk = root.join("sdk");
    let main = root.join("main");
    fs::create_dir(&sdk)?;
    fs::create_dir(&main)?;
    let real = root.join("original");
    fs::write(&real, "protected")?;
    let alias = main.join("alias.h");
    std::os::unix::fs::symlink(&real, &alias)?;
    assert!(cache::headers(&[main], &sdk).is_err());
    assert!(cache::hit(&alias, "fake").is_err());
    fs::remove_file(&alias)?;
    fs::hard_link(&real, &alias)?;
    assert!(cache::record(&alias, "fake").is_err());
    assert_eq!(fs::read_to_string(real)?, "protected");
    Ok(())
}
