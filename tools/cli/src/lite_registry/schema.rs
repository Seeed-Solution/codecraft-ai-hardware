//! A registry pairs each supported kit profile with one pinned project archive.
//! Authentication covers the original bytes, never a reserialized index.
use crate::{
    lite_bundle::MAX_ARCHIVE,
    lite_index::valid_hex,
    lite_kit::{schema::validate_document, Kit},
    util::{obj, parse, J},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashSet};

pub(crate) const MAX_INDEX_BYTES: u64 = 256 << 10;

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Blob {
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Index {
    pub schema_version: u32,
    pub channel: String,
    pub generation: u64,
    // The layout is signed. An absent flag retains the directory layout and
    // serializes to the same index bytes as an existing nested release.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flat: bool,
    #[serde(deserialize_with = "decode_kit")]
    pub kit: Kit,
    pub projects: BTreeMap<String, Blob>,
}

// A direct Kit deserialization would lose the distinction between omitted
// and explicitly null fields before the shared v2 checks could inspect them.
fn decode_kit<'de, D: Deserializer<'de>>(input: D) -> Result<Kit, D::Error> {
    validate_document(J::deserialize(input)?).map_err(serde::de::Error::custom)
}

pub(crate) fn validate_channel(channel: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&channel.len())
            && channel.as_bytes()[0].is_ascii_alphanumeric()
            && channel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
        "Invalid Lite registry channel"
    );
    Ok(())
}

pub(crate) fn parse_index(bytes: &[u8]) -> Result<Index> {
    ensure!(
        bytes.len() as u64 <= MAX_INDEX_BYTES,
        "Lite registry index too large"
    );
    let document = parse(std::str::from_utf8(bytes)?)?;
    // Serde also accepts positional arrays for structs. Only JSON objects
    // with named fields are valid registry records.
    ensure!(
        document["schema_version"].as_u64() == Some(1),
        "Unknown Lite registry schema"
    );
    for project in obj(&document["projects"])?.values() {
        ensure!(project.is_object(), "Invalid Lite registry project record");
    }
    let index: Index = serde_json::from_value(document)?;
    validate_channel(&index.channel)?;
    ensure!(index.generation > 0, "Invalid Lite registry generation");
    ensure!(
        index.projects.keys().eq(index.kit.profiles.keys()),
        "Lite registry project keys must match kit profiles"
    );
    // Every template lock and every SDK manifest binds a distinct profile.
    // An archive cannot serve two of these roles at one content address.
    let mut digests = HashSet::new();
    for (name, project) in &index.projects {
        ensure!(
            valid_hex(&project.sha256),
            "Invalid Lite registry project SHA-256 digest for {name}"
        );
        ensure!(
            (1..=MAX_ARCHIVE).contains(&project.bytes),
            "Invalid Lite registry project size for {name}"
        );
        ensure!(
            digests.insert(&project.sha256)
                && digests.insert(&index.kit.profiles[name].archive_sha256),
            "Duplicate Lite registry archive digest for {name}"
        );
    }
    Ok(index)
}
