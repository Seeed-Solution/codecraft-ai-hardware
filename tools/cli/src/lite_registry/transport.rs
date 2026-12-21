//! Only the configured origin and fixed registry object names reach the transport.
//! The cache authenticates the entire file, including any resumed prefix.
use crate::{lite_bundle, lite_index::valid_hex, lite_kit::checked_dir};
use anyhow::{anyhow, ensure, Context, Result};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path},
    time::Duration,
};

enum Source<'a> {
    Local(&'a Path),
    Remote(ureq::Agent),
}

fn parse(source: &str) -> Result<Source<'_>> {
    ensure!(
        !source.chars().any(char::is_control),
        "Invalid registry source"
    );
    let path = Path::new(source);
    if path.is_absolute() {
        ensure!(
            !source.starts_with("//") && !path.components().any(|c| c == Component::ParentDir),
            "Expected an absolute local registry directory"
        );
        #[cfg(windows)]
        {
            use std::path::Prefix;
            ensure!(
                matches!(path.components().next(), Some(Component::Prefix(p))
                    if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
                "Expected a local registry drive"
            );
        }
        return Ok(Source::Local(path.components().as_path()));
    }

    let (scheme, rest) = source
        .split_once("://")
        .context("Registry source must be an absolute local directory or HTTPS URL")?;
    let authority = rest.split('/').next().unwrap_or_default();
    ensure!(
        !authority.is_empty()
            && !authority.ends_with(':')
            && !authority.contains('@')
            && !source.contains(['?', '#', '\\'])
            && !source.chars().any(char::is_whitespace),
        "Invalid registry URL or forbidden credentials, query or fragment"
    );
    // Check the literal authority before URL parsing can normalize alternative
    // spellings of an IPv4 address. Plain HTTP is reserved for local fixtures.
    let loopback = scheme == "http"
        && authority
            .strip_prefix("127.0.0.1:")
            .is_some_and(|port| port.bytes().all(|c| c.is_ascii_digit()));
    ensure!(
        scheme == "https" || loopback,
        "Registry requires HTTPS or http://127.0.0.1:PORT"
    );
    let agent = ureq::builder()
        .redirects(0)
        .try_proxy_from_env(false)
        .https_only(!loopback)
        .timeout_connect(Duration::from_secs(10))
        .build();
    let parsed = agent
        .get(source)
        .request_url()
        .map_err(|_| anyhow!("Invalid registry URL"))?;
    ensure!(parsed.port() != Some(0), "Invalid registry URL port");
    Ok(Source::Remote(agent))
}

/// Offline checks must not stat the source, resolve DNS or issue a request.
pub(crate) fn validate_source(source: &str) -> Result<()> {
    parse(source).map(drop)
}

fn response_length(response: &ureq::Response, offset: u64) -> Result<u64> {
    let status = response.status();
    ensure!(
        status == if offset == 0 { 200 } else { 206 },
        "Unexpected registry HTTP {status} for offset {offset}"
    );

    // ureq omits non-text values in header(). Count raw names too so that a
    // malformed duplicate cannot change how the response is framed.
    let names = response.headers_names();
    let header = |name: &str| -> Result<Option<&str>> {
        let value = response.header(name);
        ensure!(
            names
                .iter()
                .filter(|n| n.eq_ignore_ascii_case(name))
                .count()
                == usize::from(value.is_some()),
            "Invalid or duplicate registry {name}"
        );
        Ok(value)
    };
    ensure!(
        header("Transfer-Encoding")?.is_none()
            && header("Content-Encoding")?.is_none_or(|v| v.eq_ignore_ascii_case("identity")),
        "Expected an unencoded registry response"
    );
    let raw = header("Content-Length")?.context("Missing registry Content-Length")?;
    ensure!(
        raw.bytes().all(|c| c.is_ascii_digit()),
        "Invalid registry Content-Length"
    );
    let length = raw
        .parse::<u64>()
        .context("Invalid registry Content-Length")?;
    let range = header("Content-Range")?;
    if offset == 0 {
        ensure!(range.is_none(), "Unexpected registry Content-Range");
    } else {
        let total = offset
            .checked_add(length)
            .context("Registry length overflow")?;
        let expected = format!("bytes {offset}-{}/{total}", total - 1);
        ensure!(
            range == Some(expected.as_str()),
            "Invalid registry Content-Range"
        );
    }
    Ok(length)
}

fn open(source: &str, relative: &str, offset: u64) -> Result<(Box<dyn Read>, u64)> {
    match parse(source)? {
        Source::Local(root) => {
            let root = checked_dir(root)?;
            let path = match relative.strip_prefix("blobs/") {
                Some(name) => checked_dir(&root.join("blobs"))?.join(name),
                None => root.join(relative),
            };
            let mut input = lite_bundle::regular(&path)?;
            let length = input
                .metadata()?
                .len()
                .checked_sub(offset)
                .context("Registry object too short")?;
            input.seek(SeekFrom::Start(offset))?;
            Ok((Box::new(input), length))
        }
        Source::Remote(agent) => {
            let url = format!("{}/{relative}", source.trim_end_matches('/'));
            let timeout = if relative.ends_with(".ccl") || relative.ends_with(".zst") {
                1800
            } else {
                30
            };
            let mut request = agent
                .get(&url)
                .timeout(Duration::from_secs(timeout))
                .set("Accept-Encoding", "identity");
            if offset != 0 {
                request = request.set("Range", &format!("bytes={offset}-"));
            }
            // Do not include a server's response text or the configured URL in diagnostics.
            let response = request.call().map_err(|error| match error {
                ureq::Error::Status(status, _) => anyhow!("Registry HTTP {status}"),
                ureq::Error::Transport(e) => anyhow!("Registry request failed ({:?})", e.kind()),
            })?;
            let length = response_length(&response, offset)?;
            Ok((response.into_reader(), length))
        }
    }
}

pub(crate) fn read(source: &str, relative: &str, max: u64) -> Result<Vec<u8>> {
    ensure!(
        matches!(relative, "index.json" | "index.sig"),
        "Invalid registry metadata path"
    );
    let (input, length) = open(source, relative, 0)?;
    ensure!(length <= max, "Oversized registry metadata");
    let mut bytes = Vec::new();
    input
        .take(length.saturating_add(1))
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == length,
        "Registry metadata length mismatch"
    );
    Ok(bytes)
}

/// Append only a correctly framed suffix. An interrupted stream leaves its
/// prefix in the caller's private partial file for the next invocation.
pub(crate) fn download(
    source: &str,
    relative: &str,
    file: &mut File,
    expected: u64,
) -> Result<u64> {
    let digest = relative
        .strip_prefix("blobs/")
        .unwrap_or(relative)
        .strip_suffix(".ccl");
    ensure!(digest.is_some_and(valid_hex), "Invalid registry blob path");
    download_exact(source, relative, file, expected)
}

/// Source packs are flat assets. Do not widen the legacy blob path grammar.
pub(crate) fn download_pack(
    source: &str,
    digest: &str,
    file: &mut File,
    expected: u64,
) -> Result<u64> {
    ensure!(valid_hex(digest), "Invalid registry pack digest");
    download_exact(source, &format!("{digest}.zst"), file, expected)
}

fn download_exact(source: &str, relative: &str, file: &mut File, expected: u64) -> Result<u64> {
    let offset = file.seek(SeekFrom::End(0))?;
    ensure!(
        offset < expected && expected <= lite_bundle::MAX_ARCHIVE,
        "Invalid registry partial length"
    );
    let (mut input, length) = open(source, relative, offset)?;
    ensure!(length == expected - offset, "Registry blob length mismatch");
    let transferred = io::copy(&mut input.by_ref().take(length), file)?;
    ensure!(
        transferred == length && input.read(&mut [0])? == 0,
        "Registry blob length mismatch"
    );
    Ok(transferred)
}
