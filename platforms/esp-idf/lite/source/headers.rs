//! Stage the immutable includes and archives selected by a neutral Full build.
//! The caller retains link and search order, including repeated archives.
use anyhow::{ensure, Context, Result};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

// ESP-IDF v6.0.2 components/mbedtls/CMakeLists.txt. These are nested CMake
// targets, distinct from the IDF wrapper archive esp-idf/mbedtls/libmbedtls.a.
const TLS_LIBS: [&str; 3] = [
    "esp-idf/mbedtls/mbedtls/library/libmbedtls.a",
    "esp-idf/mbedtls/mbedtls/library/libmbedx509.a",
    "esp-idf/mbedtls/mbedtls/tf-psa-crypto/core/libtfpsacrypto.a",
];

struct Inputs {
    components: BTreeSet<PathBuf>,
    libraries: BTreeSet<PathBuf>,
}

impl Inputs {
    fn from_build(project: &Path, build: &Path, idf: &Path) -> Result<Self> {
        let description = crate::util::read(&build.join("project_description.json"))?;
        let mut inputs = Self {
            components: BTreeSet::new(),
            libraries: BTreeSet::new(),
        };
        let entries = description["build_component_info"]
            .as_object()
            .context("Missing IDF component metadata")?;
        for (name, entry) in entries {
            // The consumer supplies the local application and BSP.
            if matches!(name.as_str(), "main" | "bsp") {
                continue;
            }
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "Unsupported component name {name}"
            );
            let dir = PathBuf::from(crate::util::s(&entry["dir"])?);
            ensure!(
                (dir == idf.join("components").join(name)
                    || dir == project.join("managed_components").join(name))
                    && dir.is_dir()
                    && dir.canonicalize()? == dir,
                "External or redirected component {name}"
            );
            inputs.components.insert(dir);
            // esp_app_format provides public headers. Its descriptor archive
            // must be rebuilt with the actual application's identity.
            if entry["type"] == "LIBRARY" && name != "esp_app_format" {
                let lib = build.join(format!("esp-idf/{name}/lib{name}.a"));
                ensure!(
                    Path::new(crate::util::s(&entry["file"])?) == lib,
                    "Unexpected IDF library path for {name}"
                );
                inputs.libraries.insert(lib);
            }
        }
        Ok(inputs)
    }
}

fn copy_file(src: &Path, sdk: &Path, relative: &Path) -> Result<()> {
    let dst = sdk.join(relative);
    let parent = dst.parent().context("Missing staging parent")?;
    fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()? == parent,
        "Redirected staging directory"
    );
    let mut input = fs::File::open(src)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dst)
        .with_context(|| format!("Cannot stage {}", relative.display()))?;
    io::copy(&mut input, &mut output)?;
    Ok(())
}

/// Accept paths from compiler and linker edges only. Never walk the whole
/// project, build tree or IDF checkout looking for candidate libraries.
pub fn stage(
    project: &Path,
    build: &Path,
    idf: &Path,
    sdk: &Path,
    dirs: &[PathBuf],
    libs: &[PathBuf],
) -> Result<()> {
    let inputs = Inputs::from_build(project, build, idf)?;
    let sdk = sdk.canonicalize()?;
    let mut headers = BTreeSet::new();
    for dir in dirs {
        // The recipe stages SDK settings separately.
        if dir == &build.join("config") {
            continue;
        }
        let generated = build.join("esp-idf/mbedtls/mbedtls/tf-psa-crypto/include");
        ensure!(
            dir == &generated || dir.ancestors().any(|p| inputs.components.contains(p)),
            "Unexpected IDF include root {}",
            dir.display()
        );
        // v6.0.2 declares an optional S3 tuning directory even when absent.
        if dir == &idf.join("components/esp_hw_support/mspi_timing_tuning/port/esp32s3/include")
            && !dir.try_exists()?
            && !dir.is_symlink()
        {
            continue;
        }
        ensure!(
            dir.is_dir() && dir.canonicalize()? == *dir,
            "Missing or redirected include {}",
            dir.display()
        );
        for item in WalkDir::new(dir).into_iter().filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !name.starts_with('.') && !matches!(name.as_ref(), "tests" | "test" | "fuzzing")
        }) {
            let entry = item?;
            ensure!(
                !entry.path_is_symlink(),
                "Redirected header: {}",
                entry.path().display()
            );
            if entry.file_type().is_file()
                && matches!(
                    entry.path().extension().and_then(|x| x.to_str()),
                    Some("h" | "hh" | "hpp" | "hxx" | "inc" | "inl")
                )
            {
                headers.insert(entry.into_path());
            }
        }
    }
    // The TF-PSA driver wrapper includes this sibling via ../drivers.
    let psa = idf.join("components/mbedtls/mbedtls/tf-psa-crypto");
    if headers.contains(&psa.join("core/psa_crypto_driver_wrappers.h")) {
        let driver = psa.join("drivers/p256-m/p256-m_driver_entrypoints.h");
        ensure!(
            driver.canonicalize()? == driver,
            "Redirected PSA driver header"
        );
        headers.insert(driver);
    }
    for path in &headers {
        let relative = if let Ok(suffix) = path.strip_prefix(idf) {
            Path::new("idf").join(suffix)
        } else if let Ok(suffix) = path.strip_prefix(build) {
            Path::new("build").join(suffix)
        } else {
            path.strip_prefix(project)?.to_owned()
        };
        copy_file(path, &sdk, &relative)?;
    }

    let linked: BTreeSet<_> = libs.iter().cloned().collect();
    ensure!(
        inputs.libraries.is_subset(&linked),
        "Link edge omits IDF component libraries"
    );
    for path in &linked {
        ensure!(
            path.is_file() && path.canonicalize()? == *path,
            "Missing or redirected archive {}",
            path.display()
        );
        let relative = if let Ok(suffix) = path.strip_prefix(idf) {
            ensure!(
                super::super::link::sdk_archive(&suffix.to_string_lossy().replace('\\', "/")),
                "Unrecognized chip archive {}",
                suffix.display()
            );
            Path::new("idf").join(suffix)
        } else {
            let suffix = path.strip_prefix(build)?;
            ensure!(
                inputs.libraries.contains(path)
                    || (inputs.components.contains(&idf.join("components/mbedtls"))
                        && TLS_LIBS.iter().any(|lib| suffix == Path::new(lib))),
                "Unrecognized build archive {}",
                suffix.display()
            );
            Path::new("build").join(suffix)
        };
        let mut magic = [0; 8];
        fs::File::open(path)?.read_exact(&mut magic)?;
        ensure!(
            &magic == b"!<arch>\n",
            "Thin or invalid archive {}",
            path.display()
        );
        copy_file(path, &sdk, &relative)?;
    }
    Ok(())
}
