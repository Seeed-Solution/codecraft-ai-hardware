//! Public trust inputs and release selection for offline Lite setup.
use crate::{
    lite_index, lite_setup,
    util::{s, J},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    pub index: PathBuf,
    pub signature: PathBuf,
    pub public_key: String,
    pub channel: String,
    pub min_generation: u64,
}

/// The v1 profile label is the example name. Its signed manifest digest
/// binds the complete target, example and variant checked against the lock.
pub(crate) fn manifest_pin(index: &J) -> Result<&str> {
    s(&index["manifest_sha256"]).context("Signed Lite setup requires manifest_sha256")
}

/// Resolve the files before verification so apply can run from a different directory.
pub fn authenticate(auth: &Auth) -> Result<(Auth, J)> {
    let auth = Auth {
        index: lite_setup::absolute(&auth.index)?,
        signature: lite_setup::absolute(&auth.signature)?,
        ..auth.clone()
    };
    let index = lite_index::verify(
        &auth.index,
        &auth.signature,
        &auth.public_key,
        auth.min_generation,
    )?;
    ensure!(
        index["channel"] == auth.channel,
        "Lite index channel mismatch"
    );
    manifest_pin(&index)?;
    Ok((auth, index))
}

/// Match the authenticated release to the inspected project and unpacked bundle.
pub fn check(index: &J, details: &J) -> Result<()> {
    let (platform, _) = s(&details["target"])?
        .split_once('/')
        .context("Invalid Lite setup target")?;
    ensure!(
        index["platform"] == platform,
        "Lite index platform mismatch"
    );
    ensure!(
        index["host"] == s(&details["host"])?,
        "Lite index host mismatch"
    );
    ensure!(
        index["profile"] == s(&details["example"])?,
        "Lite index profile mismatch"
    );
    ensure!(
        index["sha256"] == s(&details["archive_sha256"])?,
        "Lite index archive_sha256 mismatch"
    );
    ensure!(
        manifest_pin(index)? == s(&details["manifest_sha256"])?,
        "Lite index manifest_sha256 mismatch"
    );
    // Full archives omit the signed base. The bundle reports an explicit null.
    ensure!(
        details.get("base_sha256") == Some(&index["base_sha256"]),
        "Lite index base_sha256 mismatch"
    );
    Ok(())
}
