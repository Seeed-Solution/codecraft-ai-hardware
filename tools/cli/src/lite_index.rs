//! One offline release index authenticates one archive. The caller owns the
//! trusted key, the generation floor and the intended channel/target selection.
//! Sign exact bytes to avoid interpreting two serializations as the same index.
use crate::{
    lite_bundle::regular,
    util::{obj, parse, s, J},
};
use anyhow::{ensure, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"codecraft-lite-index-v1\0";
const MAX_INDEX_BYTES: u64 = 16 * 1024;

fn message(index: &Path) -> Result<Vec<u8>> {
    let file = regular(index)?;
    let mut bytes = DOMAIN.to_vec();
    let n = file.take(MAX_INDEX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(n as u64 <= MAX_INDEX_BYTES, "Lite index too large");
    Ok(bytes)
}

pub(crate) fn valid_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validated(message: &[u8], min_generation: u64) -> Result<J> {
    let index = parse(std::str::from_utf8(&message[DOMAIN.len()..])?)?;
    let fields = obj(&index)?;
    ensure!(
        index["schema_version"].as_u64() == Some(1),
        "Unknown Lite index version"
    );
    let generation = index["generation"]
        .as_u64()
        .context("Missing or invalid generation")?;
    ensure!(
        generation > 0 && generation >= min_generation,
        "Unacceptable Lite index generation"
    );
    for field in ["channel", "platform", "host", "profile"] {
        let id = s(&index[field])?;
        ensure!(
            (1..=128).contains(&id.len())
                && id.as_bytes()[0].is_ascii_alphanumeric()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
            "Invalid Lite index {field}"
        );
    }
    ensure!(valid_hex(s(&index["sha256"])?), "Invalid archive digest");
    for field in ["base_sha256", "manifest_sha256"] {
        if let Some(value) = fields.get(field) {
            ensure!(valid_hex(s(value)?), "Invalid Lite index {field}");
        }
    }
    ensure!(
        fields.keys().all(|key| matches!(
            key.as_str(),
            "schema_version"
                | "generation"
                | "channel"
                | "platform"
                | "host"
                | "profile"
                | "sha256"
                | "manifest_sha256"
                | "base_sha256"
        )),
        "Unknown Lite index field"
    );
    Ok(index)
}

fn read_fixed(file: &mut File, bytes: &mut [u8]) -> Result<()> {
    file.read_exact(bytes)?;
    ensure!(file.read(&mut [0])? == 0, "Unexpected trailing bytes");
    Ok(())
}

pub(crate) fn signing_key(path: &Path) -> Result<SigningKey> {
    let mut key = regular(path)?;
    for dir in path.canonicalize()?.ancestors().skip(1) {
        ensure!(
            !dir.join(".git").try_exists()?,
            "Keep the signing seed outside Git checkouts"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = key.metadata()?;
        ensure!(
            meta.nlink() == 1 && matches!(meta.mode() & 0o777, 0o400 | 0o600),
            "Use a private seed file without hard links, with mode 0400 or 0600"
        );
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    read_fixed(&mut key, &mut seed[..]).context("Expected a raw 32-byte Ed25519 seed")?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Publish a raw 64-byte detached signature without overwriting an existing file.
pub(crate) fn write_signature(signature: &Signature, output: &Path) -> Result<()> {
    let mut staged = NamedTempFile::new_in(output.parent().context("Invalid signature path")?)?;
    staged.write_all(&signature.to_bytes())?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(output)?;
    Ok(())
}

pub fn sign(index: &Path, key: &Path, output: &Path) -> Result<J> {
    let bytes = message(index)?;
    let index = validated(&bytes, 1)?;
    let signature = signing_key(key)?.sign(&bytes);
    write_signature(&signature, output)?;
    Ok(index)
}

pub(crate) fn verifying_key(public_key: &str) -> Result<VerifyingKey> {
    ensure!(
        valid_hex(public_key),
        "Expected a lowercase hex Ed25519 public key"
    );
    let mut key = [0; 32];
    for (i, octet) in key.iter_mut().enumerate() {
        *octet = u8::from_str_radix(&public_key[2 * i..2 * i + 2], 16)?;
    }
    Ok(VerifyingKey::from_bytes(&key)?)
}

/// Verify before parsing any fields. The key must come from outside the index.
pub fn verify(index: &Path, signature: &Path, public_key: &str, min_generation: u64) -> Result<J> {
    ensure!(min_generation > 0, "Generation floor must be positive");
    let verifier = verifying_key(public_key)?;
    let mut sig = [0; 64];
    read_fixed(&mut regular(signature)?, &mut sig).context("Invalid signature file")?;
    let bytes = message(index)?;
    verifier
        .verify_strict(&bytes, &Signature::from_bytes(&sig))
        .context("Invalid Lite index signature")?;
    validated(&bytes, min_generation)
}
