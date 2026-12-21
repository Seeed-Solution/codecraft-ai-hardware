//! Bind the checked application lock to its projected native Target. Never
//! infer a variant from a default, another example or an available build.
use crate::util::*;
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

type ApplicationFiles = Vec<(String, String)>;

pub(super) struct Profile<'a> {
    pub target: J,
    pub example: &'a str,
    pub variant: Option<&'a str>,
    pub source: PathBuf,
    pub fixed: String,
    /// Editable basenames and locked digests, with main.c first.
    pub files: ApplicationFiles,
    pub source_hash: String,
}

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub(super) fn check_declaration(declared: &J, example: &str) -> Result<()> {
    // The replay recipe and Xtensa distribution target ESP32-S3.
    // See compiler.rs and the selected target.json toolchain record.
    if declared["name"] != "esp-idf"
        || declared["version"] != super::IDF_VERSION
        || declared["target"] != "esp32s3"
    {
        return Err(unsupported(&format!(
            "This Lite profile requires an ESP-IDF {} target for ESP32-S3",
            super::IDF_VERSION
        )));
    }
    // Match the application's 32-byte image descriptor field and the
    // linker's restricted filename alphabet (binary.rs and link.rs).
    ensure!(
        example.len() < 32 && identifier(example) && !example.contains('-'),
        "Invalid example"
    );
    Ok(())
}

fn locked_file(root: &Path, lock: &J, name: &str) -> Result<PathBuf> {
    let path = safe(root, name)?;
    ensure!(
        path.canonicalize()? == path
            && path.symlink_metadata()?.is_file()
            && lock["files"][name] == lock["dependency_graph"]["files"][name]
            && digest(&path)? == lock["files"][name],
        "Expected a locked regular file at {name}"
    );
    Ok(path)
}

/// The captured component declares one entry point. Extend its application
/// archive only with explicitly locked, flat translation units and headers.
/// Preserve the exact fixed digest of the original single-source package.
fn application(
    root: &Path,
    lock: &J,
    project: &str,
    main: &Path,
) -> Result<(ApplicationFiles, String)> {
    let prefix = format!("{project}/main/");
    let entry = format!("{prefix}main.c");
    let mut editable = vec![("main.c".to_owned(), s(&lock["files"][&entry])?.to_owned())];
    let mut seen = BTreeSet::from(["main.c".to_owned()]);
    let mut extra = BTreeSet::new();
    for item in fs::read_dir(main)? {
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid Lite application filename"))?;
        ensure!(
            item.file_type()?.is_file(),
            "Expected a regular Lite application file: {name}"
        );
        if matches!(
            name.as_str(),
            "main.c" | "idf_component.yml" | "CMakeLists.txt" | ".DS_Store"
        ) {
            continue;
        }
        ensure!(
            name.len() <= 96
                && !name.starts_with('-')
                && !ignored(&name)
                && name.rsplit_once('.').is_some_and(
                    |(stem, ext)| identifier(stem) && matches!(ext, "c" | "h" | "cpp" | "hpp")
                ),
            "Invalid Lite application filename: {name}"
        );
        ensure!(
            seen.insert(name.to_ascii_lowercase()),
            "Duplicate Lite application filename: {name}"
        );
        let relative = format!("{prefix}{name}");
        locked_file(root, lock, &relative)?;
        editable.push((name, s(&lock["files"][&relative])?.to_owned()));
        extra.insert(relative);
    }
    editable[1..].sort_unstable();

    // The full lock (including all extra files and edges) is still used for
    // project verification, object inputs, final cache keys and receipts.
    let mut graph = lock["dependency_graph"].clone();
    let mut files = lock["files"].clone();
    graph["files"][&entry] = J::Null;
    files[&entry] = J::Null;
    if !extra.is_empty() {
        let edges = graph["edges"]
            .as_object_mut()
            .context("Missing graph edges")?;
        for name in &extra {
            ensure!(
                edges
                    .remove(name)
                    .is_some_and(|v| v.as_array().is_some_and(Vec::is_empty)),
                "Unexpected outgoing edge on Lite source: {name}"
            );
        }
        let members = edges
            .get_mut(project)
            .and_then(J::as_array_mut)
            .context("Missing example edges")?;
        let mut pending = extra.clone();
        members.retain(|v| !v.as_str().is_some_and(|k| pending.remove(k)));
        ensure!(pending.is_empty(), "Missing Lite application edge");
        for map in [&mut files, &mut graph["files"]] {
            map.as_object_mut()
                .context("Missing file inventory")?
                .retain(|k, _| !extra.contains(k));
        }
    }
    Ok((editable, identity(&json!([graph, files]))))
}

impl<'a> Profile<'a> {
    pub fn new(root: &Path, lock: &'a J) -> Result<Self> {
        let device = s(&lock["target"])?
            .strip_prefix("esp-idf/")
            .filter(|v| identifier(v))
            .ok_or_else(|| unsupported("Lite requires an esp-idf/<device> Target"))?;
        let declared = &lock["declared_toolchain"];
        let example = s(&lock["example"])?;
        check_declaration(declared, example)?;
        let variant = match lock.get("variant") {
            Some(J::Null) => None,
            Some(J::String(v)) if identifier(v) => Some(v.as_str()),
            _ => bail!("Invalid or missing locked variant"),
        };
        let root = root.canonicalize()?;
        let base = format!("devices/{device}/targets");
        let target = read(&locked_file(&root, lock, &format!("{base}/target.json"))?)?;
        let variants = obj(&target["variants"])?;
        let selection_matches = match variant {
            Some(v) => {
                variants.len() == 1
                    && variants.contains_key(v)
                    && target["selected_variant"] == v
                    && target["default_variant"] == v
            }
            None => {
                variants.is_empty()
                    && target.get("selected_variant").is_none()
                    && target.get("default_variant").is_none()
            }
        };
        ensure!(
            target["id"] == lock["target"]
                && target["platform"] == "esp-idf"
                && target["device"] == device
                && target["path"] == base
                && target["examples"] == json!([example])
                && &target["toolchain"] == declared
                && selection_matches,
            "Lite Target, example, variant or toolchain differs from lock"
        );
        let project = format!("{base}/examples/{example}");
        let name = format!("{project}/main/main.c");
        let source = locked_file(&root, lock, &name)?;
        let (files, fixed) = application(
            &root,
            lock,
            &project,
            source.parent().context("Missing main")?,
        )?;
        let source_hash = if files.len() == 1 {
            files[0].1.clone()
        } else {
            identity(&json!(files))
        };
        Ok(Self {
            target,
            example,
            variant,
            source,
            files,
            source_hash,
            fixed,
        })
    }

    pub fn project(&self) -> Result<&Path> {
        self.source
            .parent()
            .and_then(Path::parent)
            .context("Missing native project")
    }

    pub fn build_dir(&self, root: &Path) -> Result<PathBuf> {
        // Match EspIdf::build_probed, including the optional variant suffix.
        let mut build = root
            .canonicalize()?
            .join(".codecraft/builds")
            .join(s(&self.target["device"])?)
            .join(self.example);
        if let Some(v) = self.variant {
            build.push(v);
        }
        ensure!(
            build.is_dir() && build.canonicalize()? == build,
            "Missing or redirected native build for the selected Lite profile"
        );
        Ok(build)
    }
}
