//! Local source catalogs have their own signing domain and trust history.
//! Only the caller supplies a trusted key. A mirror or application cannot
//! change the signer, host, channel or executable binding.
use crate::{
    lite_bundle, lite_index, lite_kit,
    lite_registry::cache,
    util::{hash, identity, parse},
};
use anyhow::{ensure, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"codecraft-lite-source-v1\0";
const CHANNEL: &str = "source-preview";
const MAX_INDEX: u64 = 32 << 20;
const MAX_AGE: u64 = 90 * 24 * 60 * 60;
const MIN_GENERATION: u64 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema_version: u32,
    channel: String,
    host: String,
    cli_sha256: String,
    generation: u64,
    issued_at: u64,
    expires_at: u64,
    payload: Value,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn cli_digest() -> Result<String> {
    let file = lite_bundle::regular(&env::current_exe()?)?;
    let len = file.metadata()?.len();
    ensure!((1..=512 << 20).contains(&len), "Invalid CLI size");
    let mut digest = Sha256::new();
    ensure!(
        io::copy(&mut file.take(len + 1), &mut digest)? == len,
        "CLI changed while hashing"
    );
    Ok(format!("{:x}", digest.finalize()))
}

fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = cache::regular(path)?;
    let len = file.metadata()?.len();
    ensure!(len <= limit, "Oversized Lite source catalog record");
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == len, "Catalog changed while reading");
    Ok(bytes)
}

// Accept a single hex seed. Neither validation errors nor receipts include
// any bytes from the secret file, including invalid or trailing characters.
fn signer(path: &Path, registry: &Path) -> Result<SigningKey> {
    let mut file = cache::regular(path)?;
    let absolute = path.canonicalize()?;
    ensure!(
        !absolute.starts_with(registry),
        "Keep the signing seed outside the source registry"
    );
    for dir in absolute.ancestors().skip(1) {
        ensure!(
            !dir.join(".git").try_exists()?,
            "Keep the signing seed outside Git checkouts"
        );
    }
    let meta = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            matches!(meta.mode() & 0o777, 0o400 | 0o600),
            "Use a private seed file with mode 0400 or 0600"
        );
    }
    ensure!(
        (64..=66).contains(&meta.len()),
        "Expected a 32-byte hex seed"
    );
    let mut buf = Zeroizing::new([0u8; 66]);
    let raw = &mut buf[..meta.len() as usize];
    file.read_exact(raw)?;
    ensure!(
        file.read(&mut [0])? == 0
            && matches!(&raw[64..], b"" | b"\n" | b"\r\n")
            && raw[..64].iter().all(u8::is_ascii_hexdigit),
        "Invalid hex seed"
    );
    let mut seed = Zeroizing::new([0u8; 32]);
    for (digit, pair) in seed.iter_mut().zip(raw[..64].chunks_exact(2)) {
        *digit = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
    }
    Ok(SigningKey::from_bytes(&seed))
}

fn decode(bytes: &[u8], cli: &str) -> Result<Catalog> {
    ensure!(bytes.len() as u64 <= MAX_INDEX, "Oversized source catalog");
    // Reject duplicate keys even inside the solver and pack records.
    let catalog: Catalog = serde_json::from_value(parse(std::str::from_utf8(bytes)?)?)?;
    ensure!(
        catalog.schema_version == 1 && catalog.channel == CHANNEL,
        "Unsupported Lite source catalog schema or channel"
    );
    ensure!(
        catalog.host == lite_kit::host(),
        "Lite source host mismatch"
    );
    ensure!(catalog.cli_sha256 == cli, "Lite source CLI digest mismatch");
    ensure!(
        catalog.generation >= MIN_GENERATION,
        "Lite source generation below minimum"
    );
    ensure!(
        catalog.expires_at > catalog.issued_at && catalog.expires_at - catalog.issued_at <= MAX_AGE,
        "Invalid Lite source catalog lifetime"
    );
    ensure!(
        catalog.payload["solutions"]
            .as_array()
            .is_some_and(|items| { !items.is_empty() && items.iter().all(Value::is_object) }),
        "Expected Lite source solutions"
    );
    Ok(catalog)
}

/// Sign a fresh local release. Only the public key leaves the signer.
pub fn sign(registry: &Path, key: &Path, payload: &Value, generation: u64) -> Result<Value> {
    fs::create_dir_all(registry)?;
    let registry = lite_kit::checked_dir(registry)?;
    let index = lite_bundle::destination(&registry.join("index.json"), &[])?;
    let detached = lite_bundle::destination(&registry.join("index.sig"), &[])?;
    let issued_at = now()?;
    let cli = cli_digest()?;
    let bytes = serde_json::to_vec(&json!({
        "schema_version": 1, "channel": CHANNEL, "host": lite_kit::host(),
        "cli_sha256": cli, "generation": generation, "issued_at": issued_at,
        "expires_at": issued_at + MAX_AGE, "payload": payload,
    }))?;
    decode(&bytes, &cli)?;
    let (signature, public) = {
        let signer = signer(key, &registry)?;
        (
            signer.sign(&[DOMAIN, &bytes].concat()),
            signer.verifying_key(),
        )
    };
    let mut file = NamedTempFile::new_in(&registry)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(index)?;
    lite_index::write_signature(&signature, &detached)?;
    let public_key: String = public
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(json!({
        "status": "passed", "public_key": public_key, "index_sha256": hash(&bytes),
        "channel": CHANNEL, "generation": generation, "host": lite_kit::host(),
        "cli_sha256": cli, "expires_at": issued_at + MAX_AGE,
    }))
}

fn authenticate(key: &VerifyingKey, cli: &str, record: &[u8]) -> Result<Catalog> {
    ensure!(record.len() > 64, "Truncated Lite source catalog");
    let (signature, bytes) = record.split_at(64);
    key.verify_strict(
        &[DOMAIN, bytes].concat(),
        &Signature::from_slice(signature)?,
    )
    .context("Invalid Lite source catalog signature")?;
    decode(bytes, cli)
}

// Resolve the existing prefix before adding private cache directories.
// Offline reads must work without the original release volume mounted.
fn directory(store: &Path, registry: Option<&Path>) -> Result<PathBuf> {
    let store = env::current_dir()?.join(store);
    ensure!(
        store.parent().is_some() && !store.components().any(|p| p == Component::ParentDir),
        "Invalid Lite source store path"
    );
    if let Some(registry) = registry {
        let prefix = store
            .ancestors()
            .find(|d| d.exists())
            .context("Missing root")?;
        let location = prefix.canonicalize()?.join(store.strip_prefix(prefix)?);
        ensure!(
            !location.starts_with(registry) && !registry.starts_with(&location),
            "Separate the source registry and store"
        );
        for dir in store
            .ancestors()
            .take_while(|d| !d.exists())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            cache::directory(dir)?;
        }
    }
    let dir = lite_kit::checked_dir(&store)?.join("source-auth-v1");
    if registry.is_some() {
        cache::directory(&dir)?;
    }
    lite_kit::checked_dir(&dir)
}

fn load(registry: Option<&Path>, public: &str, store: &Path) -> Result<Value> {
    let key = lite_index::verifying_key(public)?;
    let cli = cli_digest()?;
    let registry = registry.map(lite_kit::checked_dir).transpose()?;
    let dir = directory(store, registry.as_deref())?;
    let id = identity(&json!([public, CHANNEL, lite_kit::host(), cli]));
    let _guard = cache::lock(&dir.join(format!("{id}.lock")))?;
    let path = dir.join(format!("{id}.signed"));
    ensure!(!path.is_symlink(), "Redirected Lite source trust record");
    let previous = path
        .try_exists()?
        .then(|| bounded(&path, MAX_INDEX + 64))
        .transpose()?;
    let incoming = if let Some(registry) = registry {
        let mut record = bounded(&registry.join("index.sig"), 64)?;
        ensure!(record.len() == 64, "Invalid Lite source signature length");
        record.extend(bounded(&registry.join("index.json"), MAX_INDEX)?);
        Some(record)
    } else {
        None
    };
    let record = incoming
        .as_ref()
        .or(previous.as_ref())
        .context("No cached Lite source catalog")?;
    let current = authenticate(&key, &cli, record)?;
    let time = now()?;
    ensure!(
        current.issued_at <= time && time < current.expires_at,
        "Lite source catalog expired or not yet valid"
    );
    if previous.as_ref() != Some(record) {
        if let Some(old) = &previous {
            // An expired but authentic cache still establishes a generation
            // floor. Only a higher generation may replace different bytes.
            let floor = authenticate(&key, &cli, old)?.generation;
            ensure!(
                current.generation >= floor,
                "Lite source catalog rollback detected"
            );
            ensure!(
                current.generation > floor,
                "Conflicting Lite source catalog at this generation"
            );
        }
        let mut staged = NamedTempFile::new_in(&dir)?;
        staged.write_all(record)?;
        staged.as_file().sync_all()?;
        staged.persist(&path)?;
    }
    Ok(current.payload)
}

/// Reuse the same signed cache across mirrors. Never weaken the floor.
pub fn verify(registry: &Path, public_key_hex: &str, store: &Path) -> Result<Value> {
    load(Some(registry), public_key_hex, store)
}

/// Offline replay reauthenticates the exact bytes stored by verify.
pub fn cached(public_key_hex: &str, store: &Path) -> Result<Value> {
    load(None, public_key_hex, store)
}
