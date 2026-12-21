//! Registry signatures cover the exact index bytes in a separate domain from
//! single-archive Lite indexes. The trusted key and policy always come from the caller.
use super::schema::{parse_index, Index, MAX_INDEX_BYTES};
use crate::{
    lite_bundle::regular,
    lite_index::{signing_key, verifying_key, write_signature},
    util::{hash, J},
};
use anyhow::{ensure, Context, Result};
use ed25519_dalek::{Signature, Signer};
use serde_json::json;
use std::{io::Read, path::Path};

const DOMAIN: &[u8] = b"codecraft-lite-registry-v1\0";

fn message(bytes: &[u8]) -> Vec<u8> {
    [DOMAIN, bytes].concat()
}

pub(crate) fn sign(index: &Path, key: &Path, output: &Path) -> Result<J> {
    sign_checked(index, key, output, None)
}

pub(crate) fn sign_pinned(index: &Path, key: &Path, output: &Path, pin: &str) -> Result<J> {
    sign_checked(index, key, output, Some(pin))
}

fn sign_checked(index: &Path, key: &Path, output: &Path, pin: Option<&str>) -> Result<J> {
    let mut bytes = Vec::new();
    regular(index)?
        .take(MAX_INDEX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    // Validate the same bounded snapshot we sign before opening the seed.
    let index_sha256 = hash(&bytes);
    if let Some(expected) = pin {
        ensure!(
            expected == index_sha256,
            "Lite registry index SHA-256 mismatch"
        );
    }
    let index = parse_index(&bytes)?;
    let (signature, public) = {
        let signer = signing_key(key)?;
        (signer.sign(&message(&bytes)), signer.verifying_key())
    };
    write_signature(&signature, output)?;
    let public_key: String = public
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(json!({
        "status": "passed",
        "public_key": public_key,
        "index_sha256": index_sha256,
        "channel": index.channel,
        "generation": index.generation,
    }))
}

pub(crate) fn verify(
    bytes: &[u8],
    signature: &[u8],
    public_key: &str,
    channel: &str,
    min_generation: u64,
) -> Result<Index> {
    ensure!(min_generation > 0, "Generation floor must be positive");
    ensure!(
        bytes.len() as u64 <= MAX_INDEX_BYTES,
        "Lite registry index too large"
    );
    let signature =
        Signature::from_slice(signature).context("Invalid Lite registry signature length")?;
    verifying_key(public_key)?
        .verify_strict(&message(bytes), &signature)
        .context("Invalid Lite registry signature")?;
    let index = parse_index(bytes)?;
    ensure!(index.channel == channel, "Lite registry channel mismatch");
    ensure!(
        index.generation >= min_generation,
        "Lite registry generation below minimum"
    );
    Ok(index)
}
