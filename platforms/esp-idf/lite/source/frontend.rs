//! Read a small, declarative IDF grammar. Never source a project, run a
//! generator, evaluate a CMake expression, or consult a previous build.
use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use walkdir::WalkDir;

const CMAKE: &str = "CMakeLists.txt";
const HELPER: &str = "platforms/esp-idf/cmake/bsp.cmake";
const EXAMPLES: &str = "devices/reterminal-sticky/targets/examples";

fn regular(path: &Path) -> Result<fs::Metadata> {
    let meta = path
        .symlink_metadata()
        .with_context(|| format!("Missing source input {}", path.display()))?;
    ensure!(
        meta.is_file() && path.canonicalize()? == path,
        "Redirected or irregular source input {}",
        path.display()
    );
    Ok(meta)
}

fn declaration(path: &Path) -> Result<String> {
    ensure!(
        regular(path)?.len() <= 131072,
        "Oversized declaration {}",
        path.display()
    );
    Ok(fs::read_to_string(path)?)
}

fn directory(path: &Path) -> Result<()> {
    ensure!(
        path.is_dir() && path.canonicalize()? == path && !path.is_symlink(),
        "Missing or redirected source directory {}",
        path.display()
    );
    Ok(())
}

// Discover only at a native root or the public export location. In particular,
// a nested cache, managed component or private directory is never a candidate.
fn discover(root: &Path) -> Result<PathBuf> {
    ensure!(!root.is_symlink(), "Refusing a symlink as source root");
    let root = root.canonicalize()?;
    directory(&root)?;
    let mut candidates = vec![];
    if root.join(CMAKE).exists() {
        candidates.push(root.clone());
    }
    let examples = root.join(EXAMPLES);
    if examples.try_exists()? {
        directory(&examples)?;
        for entry in fs::read_dir(examples)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().context("Non-UTF-8 example name")?;
            if !ignored(name) {
                ensure!(
                    !entry.file_type()?.is_symlink(),
                    "Redirected example {name}"
                );
                if entry.file_type()?.is_dir() && entry.path().join(CMAKE).try_exists()? {
                    candidates.push(entry.path());
                }
            }
        }
    }
    ensure!(
        candidates.len() == 1,
        "Expected one native project, found {}. Select its CMake root explicitly",
        candidates.len()
    );
    Ok(candidates.remove(0))
}

pub(super) fn ignored(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with("build-")
        || matches!(
            name,
            "build" | "managed_components" | "secrets" | "node_modules"
        )
}

pub(super) fn source_input(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ["c", "h", "inc"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
}

struct Call {
    name: String,
    args: Vec<String>,
    line: usize,
}

// Match complete calls, checking *all* text between them. Limit arguments to
// single literal words and the exact variable references checked by callers.
fn calls(path: &Path, expected: &[&str]) -> Result<Vec<Call>> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^[ \t]*([A-Za-z_][A-Za-z_0-9]*)[ \t]*\(([^()]*)\)[ \t]*$").unwrap()
    });
    let raw = declaration(path)?;
    let file = path.display();
    let mut text = String::new();
    for (n, line) in raw.lines().enumerate() {
        ensure!(
            !line.contains("#[") && !line.contains('\\'),
            "{file}:{}: unsupported bracket or escape syntax",
            n + 1
        );
        text.push_str(line.split('#').next().unwrap());
        text.push('\n');
    }
    let mut result = vec![];
    let mut end = 0;
    for cap in CALL.captures_iter(&text) {
        let span = cap.get(0).unwrap();
        let line = text[..span.start()].lines().count() + 1;
        ensure!(
            text[end..span.start()].trim().is_empty(),
            "{file}: unsupported CMake syntax before line {line}"
        );
        let name = cap[1].to_ascii_lowercase();
        ensure!(
            expected.get(result.len()).copied() == Some(name.as_str()),
            "{file}:{line}: unexpected {name}(), use only the supported declarative IDF calls"
        );
        let mut args = Vec::new();
        for arg in cap[2].split_ascii_whitespace() {
            let word = arg
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(arg);
            ensure!(
                !word.is_empty()
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_./-${}".contains(&b)),
                "{file}:{line}: expected literal CMake arguments"
            );
            args.push(word.to_owned());
        }
        result.push(Call { name, args, line });
        end = span.end();
    }
    ensure!(
        text[end..].trim().is_empty() && result.len() == expected.len(),
        "{file}: incomplete or unsupported CMake declaration after line {}",
        text[..end].lines().count()
    );
    Ok(result)
}

type Fields = BTreeMap<String, Vec<String>>;

fn registration(call: &Call, fields: &[&str]) -> Result<Fields> {
    let mut data = Fields::new();
    let mut args = call.args.iter().peekable();
    while let Some(key) = args.next() {
        let mut values = Vec::new();
        while let Some(value) = args.next_if(|a| !fields.contains(&a.as_str())) {
            values.push(value.clone());
        }
        ensure!(
            fields.contains(&key.as_str())
                && !values.is_empty()
                && data.insert(key.clone(), values).is_none(),
            "Line {}: unsupported, duplicate or empty {} field",
            call.line,
            call.name
        );
    }
    Ok(data)
}

fn identifier(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn requirements<'a>(values: impl Iterator<Item = &'a String>) -> Result<()> {
    let mut unique = BTreeSet::new();
    for name in values {
        ensure!(
            identifier(name) && name == &name.to_ascii_lowercase() && unique.insert(name),
            "Expected unique, literal component requirements"
        );
    }
    Ok(())
}

fn sources(base: &Path, names: &[String], bsp: bool) -> Result<()> {
    let mut members = BTreeSet::new();
    for name in names {
        let mut path = name.split('/');
        let file = path.next_back().unwrap();
        ensure!(
            (!bsp || name.starts_with("src/"))
                && path.all(|p| identifier(p) && !ignored(p))
                && file.strip_suffix(".c").is_some_and(identifier)
                && members.insert(file.to_ascii_lowercase()),
            "Expected unique, contained C source names under {}",
            base.display()
        );
        regular(&base.join(name))?;
    }
    Ok(())
}

// Treat dynamic includes as unsupported rather than trying to resolve them
// from the host. These diagnostics do not replace compiler sandboxing.
fn check_includes(path: &Path) -> Result<()> {
    static CONTINUATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:\\|\?\?/)[ \t]*\r?\n").unwrap());
    static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
        // Skip comments and C literals. Reject a comment between the directive
        // marker and its name rather than ignoring a potentially hidden include.
        Regex::new(concat!(
            r#"(?s:/\*.*?\*/)|//[^\n]*|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|"#,
            r"(?:#|%:|\?\?=)[ \t\x0b\x0c]*(/\*|(?:include_next|include|embed|import)\b)"
        ))
        .unwrap()
    });
    let text = fs::read_to_string(path)?;
    let text = CONTINUATION.replace_all(&text, "");
    for cap in DIRECTIVE.captures_iter(&text) {
        let Some(directive) = cap.get(1) else {
            continue;
        };
        let span = cap.get(0).unwrap();
        let token = text[span.end()..].lines().next().unwrap_or("").trim_start();
        let literal = token
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .or_else(|| token.strip_prefix('<').and_then(|s| s.split_once('>')));
        ensure!(
            directive.as_str() == "include"
                && literal.is_some_and(|(name, _)| source_input(Path::new(name))
                    && name.split('/').all(|s| {
                        !s.is_empty()
                            && !ignored(s)
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    })),
            "{}:{}: only literal, contained #include paths are supported",
            path.display(),
            text[..span.start()].lines().count() + 1
        );
    }
    Ok(())
}

fn check_inputs(base: &Path) -> Result<()> {
    directory(base)?;
    let mut names = BTreeSet::new();
    for entry in WalkDir::new(base)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| !ignored(&e.file_name().to_string_lossy()))
    {
        let entry = entry?;
        let path = entry.path();
        ensure!(
            (entry.file_type().is_dir() || entry.file_type().is_file())
                && names.insert(path.to_string_lossy().to_lowercase()),
            "Symlink, non-regular or ambiguous source input {}",
            path.display()
        );
        if entry.file_type().is_file() && source_input(path) {
            check_includes(path)?;
        }
    }
    Ok(())
}

fn composition(
    project: &Path,
    bsp: &Path,
    helper: &Path,
    include: &str,
) -> Result<(Fields, String)> {
    let text = declaration(helper)?;
    // platforms/esp-idf/cmake/bsp.cmake in c6c071e and 2f100dc, before
    // and after the ccache block. Recognize either checkout line ending
    // while recording the original byte digest in the local source graph.
    let digest = format!(
        "{:x}",
        Sha256::digest(text.replace("\r\n", "\n").as_bytes())
    );
    ensure!(
        matches!(
            digest.as_str(),
            "c7ddbc204cb3cb0cf57632dbb0488d1bbf3adc0cc9d923b3f71a9ee8c3d9ca68"
                | "dc387f725e7535c5ceac2e1bca581119162e388aef3a3cd11256da48e36d277d"
        ),
        "Unrecognized ESP-IDF BSP helper {}",
        helper.display()
    );
    let cmake = calls(&bsp.join(CMAKE), &["include", "idf_component_register"])?;
    let reg = registration(
        &cmake[1],
        &["SRCS", "INCLUDE_DIRS", "PRIV_INCLUDE_DIRS", "REQUIRES"],
    )?;
    for (key, value) in [
        ("SRCS", "${CODECRAFT_BSP_SOURCES}"),
        ("INCLUDE_DIRS", "include"),
        ("PRIV_INCLUDE_DIRS", "src"),
        ("REQUIRES", "${CODECRAFT_BSP_REQUIRES}"),
    ] {
        ensure!(
            reg.get(key).is_some_and(|v| v.as_slice() == [value]),
            "Invalid BSP registration for {key}"
        );
    }
    ensure!(
        cmake[0].args == [include],
        "Expected the reviewed BSP helper path"
    );
    let mut data = Fields::new();
    for call in calls(&project.join("bsp.cmake"), &["set", "set"])? {
        let (key, values) = call.args.split_first().context("Empty BSP setting")?;
        ensure!(
            matches!(
                key.as_str(),
                "CODECRAFT_BSP_SOURCES" | "CODECRAFT_BSP_REQUIRES"
            ) && !values.is_empty()
                && data.insert(key.clone(), values.to_vec()).is_none(),
            "bsp.cmake:{}: expected one BSP source list and one requirements list",
            call.line
        );
    }
    requirements(data["CODECRAFT_BSP_REQUIRES"].iter())?;
    sources(bsp, &data["CODECRAFT_BSP_SOURCES"], true)?;
    Ok((data, format!("{:x}", Sha256::digest(text.as_bytes()))))
}

/// Use a known export layout to recover its board and referenced sibling BSP.
/// A standalone project has no inferred board and requires an explicit target.
pub fn scan(root: &Path) -> Result<Value> {
    let project = discover(root)?;
    let main = project.join("main");
    directory(&main)?;
    let top = calls(
        &project.join(CMAKE),
        &[
            "cmake_minimum_required",
            "set",
            "include",
            "idf_build_set_property",
            "project",
        ],
    )?;
    ensure!(
        top[0].args == ["VERSION", "3.22"]
            && top[2].args == ["$ENV{IDF_PATH}/tools/cmake/project.cmake"]
            && top[3].args == ["MINIMAL_BUILD", "ON"]
            && top[4].args.len() == 1
            && identifier(&top[4].args[0])
            && top[4].args[0].len() < 32,
        "CMakeLists.txt: expected CMake 3.22, IDF MINIMAL_BUILD and a literal project name"
    );
    let (bsp, helper, include, target) = if top[1].args
        == [
            "EXTRA_COMPONENT_DIRS",
            "${CMAKE_CURRENT_SOURCE_DIR}/../../bsp",
        ] {
        let examples = project.parent().context("Missing export")?;
        ensure!(
            examples.ends_with(EXAMPLES),
            "Sibling BSP requires a recognized device export"
        );
        (
            examples.parent().unwrap().join("bsp"),
            examples.ancestors().nth(4).unwrap().join(HELPER),
            "${CMAKE_CURRENT_LIST_DIR}/../../../../platforms/esp-idf/cmake/bsp.cmake",
            Some("esp-idf/reterminal-sticky"),
        )
    } else if top[1].args == ["EXTRA_COMPONENT_DIRS", "${CMAKE_CURRENT_SOURCE_DIR}/bsp"] {
        (
            project.join("bsp"),
            project.join(HELPER),
            "${CMAKE_CURRENT_LIST_DIR}/../platforms/esp-idf/cmake/bsp.cmake",
            None,
        )
    } else {
        bail!(
            "CMakeLists.txt:{}: unsupported EXTRA_COMPONENT_DIRS",
            top[1].line
        )
    };
    directory(&bsp)?;
    // IDF discovers local components and component hooks implicitly even when
    // the top-level project spells out EXTRA_COMPONENT_DIRS.
    ensure!(
        !project.join("components").try_exists()? && !project.join("components").is_symlink(),
        "Unqualified local components directory"
    );
    for dir in [&main, &bsp] {
        for name in [
            "Kconfig",
            "Kconfig.projbuild",
            "project_include.cmake",
            "sdkconfig.rename",
            "sdkconfig.rename.esp32s3",
        ] {
            let path = dir.join(name);
            ensure!(
                !path.try_exists()? && !path.is_symlink(),
                "Unsupported native build hook {}",
                path.display()
            );
        }
    }
    let (board, helper_hash) = composition(&project, &bsp, &helper, include)?;
    let cmake = calls(&main.join(CMAKE), &["idf_component_register"])?;
    let mut app = registration(
        &cmake[0],
        &["SRCS", "INCLUDE_DIRS", "REQUIRES", "PRIV_REQUIRES"],
    )?;
    let private = app.remove("PRIV_REQUIRES").unwrap_or_default();
    let requires = app.get("REQUIRES").context("Expected main REQUIRES")?;
    ensure!(
        requires.iter().any(|r| r == "bsp")
            && app
                .get("INCLUDE_DIRS")
                .is_some_and(|v| v.as_slice() == ["."]),
        "main/CMakeLists.txt: require bsp and use INCLUDE_DIRS ."
    );
    requirements(requires.iter().chain(&private))?;
    sources(&main, app.get("SRCS").context("Expected main SRCS")?, false)?;
    for path in [
        project.join("sdkconfig.defaults"),
        project.join("partitions.csv"),
        project.join("dependencies.lock"),
        main.join("idf_component.yml"),
        bsp.join("idf_component.yml"),
    ] {
        if path.try_exists()? || path.is_symlink() {
            regular(&path)?;
        }
    }
    for root in [main, bsp.join("include"), bsp.join("src")] {
        check_inputs(&root)?;
    }
    Ok(json!({
        "project": project, "name": top[4].args[0], "target": target,
        "main": app["SRCS"], "includes": app["INCLUDE_DIRS"],
        "requires": requires, "priv_requires": private,
        "bsp": bsp, "bsp_sources": board["CODECRAFT_BSP_SOURCES"],
        "bsp_requires": board["CODECRAFT_BSP_REQUIRES"],
        "helper": helper, "helper_sha256": helper_hash
    }))
}
