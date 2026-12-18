//! The production CLI talks to a short-lived, loopback-only release mirror.
use super::{
    invoke,
    kit_fixture::{Profile, COLOR_BARS},
    registry_fixture::Registry,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const WATCHER: Profile<'_> = COLOR_BARS[0];
const DX: Profile<'_> = COLOR_BARS[1];
const GX: Profile<'_> = COLOR_BARS[2];
const LIST: &[&str] = &["lite", "registry", "list", "--config", "trust.json"];

#[derive(Clone, Copy, Debug)]
enum Reply {
    Normal,
    Disconnect,
    IgnoreRange,
    WrongRange,
    Redirect,
    DuplicateLength,
    Encoded,
}

#[derive(Debug, PartialEq)]
struct Get {
    path: String,
    offset: Option<usize>,
}

struct Mirror {
    listener: TcpListener,
    files: BTreeMap<String, Vec<u8>>,
}

impl Mirror {
    fn new(reg: &Registry) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        reg.source(&format!(
            "http://{}/preview",
            listener.local_addr().unwrap()
        ));
        // Serve only staged objects. Never resolve a request path on disk.
        let release = reg.dir().join("release");
        let blobs = fs::read_dir(release.join("blobs"))
            .unwrap()
            .map(|entry| format!("blobs/{}", entry.unwrap().file_name().to_str().unwrap()));
        let files = ["index.json".to_owned(), "index.sig".to_owned()]
            .into_iter()
            .chain(blobs)
            .map(|name| {
                let data = fs::read(release.join(&name)).unwrap();
                (name, data)
            })
            .collect();
        Self { listener, files }
    }

    // Keep the same origin for every invocation, including --offline. Record
    // each GET so a cache hit cannot be simulated by a failed network attempt.
    fn run(&self, path: &str, reply: Reply, action: impl FnOnce() + Send) -> Vec<Get> {
        thread::scope(|scope| {
            let client = scope.spawn(action);
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut gets = Vec::new();
            while !client.is_finished() {
                assert!(Instant::now() < deadline && gets.len() < 32);
                match self.listener.accept() {
                    Ok((stream, _)) => gets.push(self.serve(stream, path, reply)),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("loopback accept: {e}"),
                }
            }
            client.join().unwrap();
            gets
        })
    }

    fn serve(&self, mut stream: TcpStream, target: &str, reply: Reply) -> Get {
        let timeout = Some(Duration::from_secs(5));
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(timeout).unwrap();
        stream.set_write_timeout(timeout).unwrap();
        let mut lines = BufReader::new((&stream).take(8192))
            .lines()
            .map(Result::unwrap);
        let request = lines.next().unwrap();
        let path = request
            .strip_prefix("GET /preview/")
            .unwrap()
            .split_once(' ')
            .unwrap()
            .0;
        let mut offset = None;
        for line in lines.take_while(|line| !line.is_empty()) {
            let (name, value) = line.split_once(':').unwrap();
            if name.eq_ignore_ascii_case("range") {
                assert!(offset.is_none());
                offset = Some(
                    value
                        .trim()
                        .strip_prefix("bytes=")
                        .unwrap()
                        .strip_suffix('-')
                        .unwrap()
                        .parse()
                        .unwrap(),
                );
            }
        }
        let data = &self.files[path];
        let len = data.len();
        let mut body = data.as_slice();
        let mut status = "200 OK";
        let mut headers = String::new();
        let reply = if path == target { reply } else { Reply::Normal };
        if let Some(start) = offset {
            if !matches!(reply, Reply::IgnoreRange) {
                body = &data[start..];
                status = "206 Partial Content";
                let reported = start + usize::from(matches!(reply, Reply::WrongRange));
                headers = format!("Content-Range: bytes {reported}-{}/{len}\r\n", len - 1);
            }
        }
        let length = body.len();
        match reply {
            Reply::Disconnect => body = &body[..length / 2],
            Reply::Redirect => {
                status = "307 Temporary Redirect";
                headers.push_str("Location: /preview/index.sig\r\n");
            }
            Reply::DuplicateLength => headers.push_str(&format!("Content-Length: {length}\r\n")),
            Reply::Encoded => headers.push_str("Content-Encoding: gzip\r\n"),
            _ => {}
        }
        let mut output = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {length}\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        output.extend_from_slice(body);
        // The client may close on receipt of a deliberately rejected header.
        let sent = stream.write_all(&output);
        if matches!(reply, Reply::Normal | Reply::Disconnect) {
            sent.unwrap();
        }
        Get {
            path: path.to_owned(),
            offset,
        }
    }
}

fn fetch(dir: &Path, profile: Profile<'_>, offline: bool, success: bool) -> Value {
    let (name, target, example, variant) = profile;
    let mut args = vec![
        "lite",
        "registry",
        "fetch",
        "--config",
        "trust.json",
        "--target",
        target,
        "--example",
        example,
    ];
    if let Some(variant) = variant {
        args.extend(["--variant", variant]);
    }
    if offline {
        args.push("--offline");
    }
    let mut result = invoke(dir, &args, success);
    if !success {
        assert_eq!(result["error"]["type"], "contract", "{result}");
        return result["error"].take();
    }
    let data = result["data"].take();
    assert_eq!(data["profile"], name);
    assert_eq!(data["offline"], offline);
    let blobs = data["blobs"].as_array().unwrap();
    assert_eq!(blobs.len(), if profile == WATCHER { 2 } else { 3 });
    assert_eq!(data["blob_count"], blobs.len());
    assert_eq!(
        data["cache_hit"],
        blobs.iter().all(|b| b["cache_hit"] == true)
    );
    let total: u64 = blobs
        .iter()
        .map(|b| b["transferred_bytes"].as_u64().unwrap())
        .sum();
    assert_eq!(data["transferred_bytes"], total);
    data
}

fn blobs(index: &Value, profile: Profile<'_>) -> [String; 2] {
    let name = profile.0;
    [
        &index["kit"]["profiles"][name]["archive_sha256"],
        &index["projects"][name]["sha256"],
    ]
    .map(|pin| format!("blobs/{}.ccl", pin.as_str().unwrap()))
}

#[test]
fn only_an_exact_range_can_complete_an_interrupted_transfer() {
    let reg = Registry::new();
    let mirror = Mirror::new(&reg);
    let dir = reg.dir();
    let [_, project] = blobs(&reg.index(), WATCHER);
    let data = &mirror.files[&project];
    let cached = dir.join("cache").join(&project);
    let partial = cached.with_extension("part");
    let mut offset = None;
    for reply in [
        Reply::Disconnect,
        Reply::IgnoreRange,
        Reply::WrongRange,
        Reply::Normal,
    ] {
        let success = matches!(reply, Reply::Normal);
        let gets = mirror.run(&project, reply, || {
            let result = fetch(dir, WATCHER, false, success);
            if success {
                let details = result["blobs"].as_array().unwrap();
                let blob = details.iter().find(|b| b["role"] == "project").unwrap();
                assert_eq!(blob["bytes"], data.len());
                assert_eq!(blob["transferred_bytes"], data.len() - data.len() / 2);
                assert_eq!(blob["cache_hit"], false);
            }
        });
        let requests: Vec<_> = gets
            .iter()
            .filter(|get| get.path == project)
            .map(|get| get.offset)
            .collect();
        assert_eq!(requests, [offset], "{reply:?}: {gets:?}");
        if !success {
            assert!(!cached.exists());
            let prefix = fs::read(&partial).unwrap();
            assert_eq!(prefix, data[..data.len() / 2], "{reply:?}");
            offset = Some(prefix.len());
        }
    }
    assert_eq!(&fs::read(cached).unwrap(), data);
    assert!(!partial.exists());
}

#[test]
fn rejects_redirects_ambiguous_lengths_and_encoded_metadata() {
    let reg = Registry::new();
    let mirror = Mirror::new(&reg);
    for reply in [Reply::Redirect, Reply::DuplicateLength, Reply::Encoded] {
        let gets = mirror.run("index.json", reply, || {
            invoke(reg.dir(), LIST, false);
        });
        assert_eq!(
            gets,
            [Get {
                path: "index.json".to_owned(),
                offset: None
            }],
            "{reply:?}"
        );
    }
}

#[test]
fn malformed_sources_are_rejected_before_connecting_without_echoing_secrets() {
    let reg = Registry::new();
    let mirror = Mirror::new(&reg);
    let addr = mirror.listener.local_addr().unwrap();
    for source in [
        format!("http://user:synthetic-secret@{addr}/preview"),
        format!("http://{addr}/preview?token=synthetic-secret"),
        format!("http://{addr}/preview#synthetic-secret"),
        format!("http://127.1:{}/preview", addr.port()),
        format!("ftp://{addr}/preview"),
    ] {
        reg.source(&source);
        let requests = mirror.run("", Reply::Normal, || {
            let result = invoke(reg.dir(), LIST, false);
            assert_eq!(result["error"]["type"], "contract");
            assert!(!result.to_string().contains("synthetic-secret"));
        });
        assert!(requests.is_empty());
    }
}

fn downloads(gets: Vec<Get>) -> Vec<String> {
    let mut paths: Vec<_> = gets
        .into_iter()
        .filter(|get| get.path.starts_with("blobs/"))
        .map(|get| {
            assert_eq!(get.offset, None);
            get.path
        })
        .collect();
    paths.sort();
    paths
}

#[test]
fn concurrent_fetches_share_verified_objects_and_offline_never_contacts_the_mirror() {
    let reg = Registry::new();
    let mirror = Mirror::new(&reg);
    let dir = reg.dir();
    let index = reg.index();
    let [base, _] = blobs(&index, WATCHER);
    let [dx, template] = blobs(&index, DX);
    let [gx, other] = blobs(&index, GX);
    let cold = mirror.run("", Reply::Normal, || {
        fetch(dir, DX, true, false);
    });
    assert!(cold.is_empty());
    let mut expected = [base, dx, template.clone()];
    expected.sort();
    let bytes: u64 = expected
        .iter()
        .map(|path| mirror.files[path].len() as u64)
        .sum();
    let concurrent = mirror.run("", Reply::Normal, || {
        thread::scope(|scope| {
            let peer = scope.spawn(|| fetch(dir, DX, false, true));
            let first = fetch(dir, DX, false, true);
            let second = peer.join().unwrap();
            assert_eq!(
                first["transferred_bytes"].as_u64().unwrap()
                    + second["transferred_bytes"].as_u64().unwrap(),
                bytes
            );
        });
    });
    assert_eq!(downloads(concurrent), expected);
    let offline = mirror.run("", Reply::Normal, || {
        let hit = fetch(dir, DX, true, true);
        assert_eq!(hit["transferred_bytes"], 0);
        assert_eq!(hit["cache_hit"], true);
        fetch(dir, GX, true, false);
    });
    assert!(offline.is_empty());
    let next = mirror.run("", Reply::Normal, || {
        let result = fetch(dir, GX, false, true);
        let blobs = result["blobs"].as_array().unwrap();
        let base = blobs.iter().find(|b| b["role"] == "base").unwrap();
        assert_eq!(base["cache_hit"], true);
        assert_eq!(base["transferred_bytes"], 0);
    });
    let mut expected = [gx, other];
    expected.sort();
    assert_eq!(downloads(next), expected);

    let cached = dir.join("cache").join(template);
    let mut bytes = fs::read(&cached).unwrap();
    bytes[0] ^= 1;
    fs::write(&cached, &bytes).unwrap();
    for offline in [true, false] {
        let gets = mirror.run("", Reply::Normal, || {
            fetch(dir, DX, offline, false);
        });
        assert!(!offline || gets.is_empty());
        assert!(downloads(gets).is_empty());
        assert_eq!(fs::read(&cached).unwrap(), bytes);
    }
}

#[test]
fn partial_links_cannot_overwrite_a_file_and_a_bad_prefix_cannot_be_promoted() {
    let reg = Registry::new();
    let dir = reg.dir();
    let [_, project] = blobs(&reg.index(), WATCHER);
    let cached = dir.join("cache").join(&project);
    let partial = cached.with_extension("part");
    let external = dir.join("unrelated");
    invoke(dir, LIST, true);
    fs::create_dir_all(partial.parent().unwrap()).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&external, &partial).unwrap();
        fetch(dir, WATCHER, false, false);
        assert!(!external.exists());
        fs::remove_file(&partial).unwrap();
    }
    fs::write(&external, b"unrelated").unwrap();
    fs::hard_link(&external, &partial).unwrap();
    fetch(dir, WATCHER, false, false);
    assert_eq!(fs::read(&external).unwrap(), b"unrelated");
    fs::remove_file(&partial).unwrap();
    fs::write(&partial, b"wrong prefix").unwrap();
    fetch(dir, WATCHER, false, false);
    assert!(!partial.exists() && !cached.exists());
    fetch(dir, WATCHER, false, true);
    assert_eq!(
        fs::read(cached).unwrap(),
        fs::read(dir.join("release").join(project)).unwrap()
    );
}
