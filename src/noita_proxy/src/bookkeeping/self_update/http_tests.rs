//! Loopback integration tests for the real HTTP client, trust boundary,
//! ZIP handling, partial cache and final pointer publication. The development
//! signing identity is accepted only by the cfg(test) fixture constructor.
use super::{
    cache::Cache,
    fetch::{Progress, transfer},
    github::{API_LIMIT, Client},
    index::{self, Asset, hash},
    stage,
};
use crate::release_manifest::{ARCH, ROOT, Release};
use flate2::{Compression, write::GzEncoder};
use ring::signature::Ed25519KeyPair;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use std::thread;
use zip::{ZipWriter, write::SimpleFileOptions};

fn progress() -> Progress {
    Progress {
        isolated: true,
        ..Default::default()
    }
}
fn sha(data: &[u8]) -> String {
    hash(data).unwrap()
}

struct Response {
    status: u16,
    headers: String,
    data: Vec<u8>,
}
fn ok(data: impl AsRef<[u8]>) -> Response {
    Response {
        status: 200,
        headers: String::new(),
        data: data.as_ref().to_vec(),
    }
}
fn gzip(data: &[u8]) -> Response {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data).unwrap();
    Response {
        status: 200,
        headers: "Content-Encoding: GZip\r\n".into(),
        data: encoder.finish().unwrap(),
    }
}
fn partial(bytes: &[u8], len: usize) -> Response {
    Response {
        status: 200,
        headers: format!("ETag: \"id-1\"\r\nContent-Length: {len}\r\n"),
        data: bytes.to_vec(),
    }
}

struct Server {
    client: Client,
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    task: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start(replies: Vec<Response>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let exit = stop.clone();
        let task = thread::spawn(move || {
            let mut queue = VecDeque::from(replies);
            for s in listener.incoming() {
                if exit.load(Relaxed) {
                    break;
                }
                let mut stream = s.unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") && request.len() < 8192 {
                    if reader.read_line(&mut request).unwrap() == 0 {
                        break;
                    }
                }
                log.lock().unwrap().push(request);
                let mut a = queue.pop_front().unwrap_or(Response {
                    status: 500,
                    headers: String::new(),
                    data: vec![],
                });
                if !a.headers.contains("Content-Length:")
                    && !a.headers.contains("Transfer-Encoding:")
                {
                    a.headers
                        .push_str(&format!("Content-Length: {}\r\n", a.data.len()));
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} Reply\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n{}\r\n",
                    a.status, a.headers
                );
                for block in a.data.chunks(32 * 1024) {
                    if stream.write_all(block).is_err() {
                        break;
                    }
                }
            }
        });
        Self {
            client: Client::fixture(addr),
            addr,
            stop,
            requests,
            task: Some(task),
        }
    }
    fn seen(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(task) = self.task.take() {
            task.join().unwrap()
        }
    }
}
fn sample() -> Release {
    Release::sample(include_bytes!("../../../../update/example.txt")).unwrap()
}
fn test_cache(root: &std::path::Path, bytes: &[u8]) -> Cache {
    Cache::inspect(
        root,
        Asset::new("part-test.zip".to_owned(), bytes.len() as u64, &sha(bytes)).unwrap(),
    )
    .unwrap()
}

#[test]
fn exact_range_resumes_and_wrong_validator_restarts_only_that_component() {
    let bytes = b"abcdefghijk";
    for kind in 0..4 {
        let temp = tempfile::tempdir().unwrap();
        let mut replies = vec![partial(&bytes[..4], bytes.len())];
        let last = if kind == 2 { "id-2" } else { "id-1" };
        if kind != 1 {
            replies.push(Response {
                status: 206,
                headers: format!("ETag: \"{last}\"\r\nContent-Range: bytes 4-10/11\r\n"),
                data: bytes[4..].to_vec(),
            });
        }
        if kind != 0 {
            replies.push(ok(bytes))
        }
        let server = Server::start(replies);
        let at = temp.path();
        let first = progress();
        first.total.store(11, Relaxed);
        assert!(
            test_cache(at, bytes)
                .fetch(&server.client, &sample(), &first)
                .is_err()
        );
        assert_eq!(first.done.load(Relaxed), 4);
        if kind == 3 {
            fs::write(at.join(format!("{}.part", sha(bytes))), b"evil").unwrap();
        }
        let next = progress();
        let file = test_cache(at, bytes);
        assert_eq!(file.left, 7);
        next.total.store(file.left, Relaxed);
        assert_eq!(
            hash(file.fetch(&server.client, &sample(), &next).unwrap()).unwrap(),
            sha(bytes)
        );
        let seen = server.seen();
        let resumed = seen[1].to_ascii_lowercase();
        assert!(resumed.contains("range: bytes=4-") && resumed.contains("if-range: \"id-1\""));
        if kind == 2 || kind == 3 {
            assert_eq!(seen.len(), 3);
            assert!(!seen[2].to_ascii_lowercase().contains("range:"));
        }
        let expected = match kind {
            0 => 7,
            3 => 18,
            _ => 11,
        };
        assert_eq!(next.done.load(Relaxed), expected);
        assert_eq!(next.total.load(Relaxed), expected);
    }
}

#[test]
fn tampered_asset_and_cancellation_leave_the_active_version_alone() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(vec![ok("fake")]);
    let p = progress();
    p.cancel.store(true, Relaxed);
    let at = dir.path();
    let cache = test_cache(at, b"good");
    assert!(cache.fetch(&server.client, &sample(), &p).is_err());
    assert!(server.seen().is_empty());
    assert!(cache.fetch(&server.client, &sample(), &progress()).is_err());
    assert_eq!(fs::read_dir(at).unwrap().count(), 0);
}

#[test]
fn api_channel_and_tag_must_match_the_signed_asset() {
    let record = sample();
    let bytes = &record.signed;
    let valid = r#"[{"tag_name":"v5.0.0-test","draft":false,"prerelease":true}]"#;
    let server = Server::start(vec![
        ok(valid),
        ok(bytes),
        ok(valid.replace("5.0.0", "5.0.1")),
        ok(bytes),
        ok(r#"{"tag_name":"v5.0.0","draft":false,"prerelease":false}"#),
        ok(bytes),
        ok(valid),
        ok(&bytes[..bytes.len() - 1]),
        Response {
            status: 404,
            headers: String::new(),
            data: vec![],
        },
    ]);
    assert_eq!(
        server.client.latest(true, &progress()).unwrap().unwrap(),
        record
    );
    assert!(server.seen()[1].contains("/releases/download/v5.0.0-test/foxy-release-v2.txt "));
    assert!(server.client.latest(true, &progress()).is_err());
    assert!(server.client.latest(false, &progress()).is_err());
    assert!(server.client.latest(true, &progress()).is_err());
    assert!(server.client.latest(false, &progress()).unwrap().is_none());
    assert!(server.seen()[0].contains("/releases?per_page=30 HTTP/"));
    assert!(server.seen()[4].contains("/releases/latest HTTP/"));
}

#[test]
fn full_preview_page_uses_gzip_only_for_json_and_counts_wire_bytes() {
    let assets: Vec<_> = (0..26)
        .map(|i| {
            serde_json::json!({
                "name": format!("component-{i}.zip"), "label": "a".repeat(1750),
            })
        })
        .collect();
    let entries: Vec<_> = (0..30).map(|i| serde_json::json!({
        "tag_name": if i == 29 { "v5.0.0-test".to_owned() } else { format!("v4.0.{i}-test") },
        "draft": false, "prerelease": true, "assets": assets,
    })).collect();
    let json = serde_json::to_vec(&entries).unwrap();
    let compressed = gzip(&json);
    let wire = compressed.data.len();
    assert!(json.len() > 1_300_000 && wire < json.len());
    let record = sample();
    let server = Server::start(vec![
        compressed,
        ok(&record.signed),
        ok(&json),
        ok(&record.signed),
    ]);
    for size in [wire, json.len()] {
        let p = progress();
        assert_eq!(server.client.latest(true, &p).unwrap().unwrap(), record);
        assert_eq!(
            p.metadata.load(Relaxed),
            (size + record.signed.len()) as u64
        );
        assert_eq!(p.done.load(Relaxed), 0);
    }
    let requests = server.seen();
    assert_eq!(requests.len(), 4);
    for pair in requests.chunks_exact(2) {
        assert!(pair[0].contains("/releases?per_page=30 HTTP/"));
        assert!(
            pair[0]
                .to_ascii_lowercase()
                .contains("\r\naccept-encoding: gzip\r\n")
        );
        assert!(
            pair[1]
                .to_ascii_lowercase()
                .contains("\r\naccept-encoding: identity\r\n")
        );
    }
}

#[test]
fn api_rejects_bad_gzip_checksums_truncation_and_trailing_members() {
    let mut bad = Vec::new();
    for offset in [8, 4] {
        let mut response = gzip(b"[]");
        let pos = response.data.len() - offset;
        response.data[pos] ^= 1;
        bad.push(response);
    }
    let mut truncated = gzip(b"[]");
    truncated.data.pop();
    bad.push(truncated);
    for tail in [vec![0], gzip(b"[]").data] {
        let mut response = gzip(b"[]");
        response.data.extend(tail);
        bad.push(response);
    }
    let sizes: Vec<_> = bad.iter().map(|r| r.data.len() as u64).collect();
    let server = Server::start(bad);
    for size in &sizes {
        let p = progress();
        assert!(server.client.latest(true, &p).is_err());
        assert_eq!(p.metadata.load(Relaxed), *size);
    }
    assert_eq!(server.seen().len(), sizes.len());
}

#[test]
fn api_limits_inflated_json_and_release_count_independently() {
    let mut json = b"[]".to_vec();
    json.resize(API_LIMIT as usize, b' ');
    let exact = gzip(&json);
    json.push(b' ');
    let expanded = gzip(&json);
    let many = vec![serde_json::json!({"tag_name":"v1.0.0","draft":true,"prerelease":false}); 31];
    let server = Server::start(vec![
        exact,
        expanded,
        gzip(&serde_json::to_vec(&many).unwrap()),
    ]);
    assert!(server.client.latest(true, &progress()).unwrap().is_none());
    assert!(server.client.latest(true, &progress()).is_err());
    assert!(server.client.latest(true, &progress()).is_err());
    assert_eq!(server.seen().len(), 3);
}

#[test]
fn api_rejects_oversized_content_length_before_reading_any_body() {
    // The client must reject the header alone. Do not have the single-threaded
    // fixture write MiBs to a socket the client has already closed under Wine.
    let server = Server::start(vec![Response {
        status: 200,
        headers: format!(
            "Content-Encoding: gzip\r\nContent-Length: {}\r\n",
            API_LIMIT + 1
        ),
        data: vec![],
    }]);
    let blocked = progress();
    let error = server.client.latest(true, &blocked).unwrap_err();
    assert!(error.to_string().contains("GitHub response exceeds limit"));
    assert_eq!(blocked.metadata.load(Relaxed), 0);
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn api_rejects_oversized_chunked_wire_body() {
    // Without Content-Length the client must enforce the same limit as it reads.
    let mut chunk = format!("{:x}\r\n", API_LIMIT + 1).into_bytes();
    chunk.extend_from_slice(b"[]");
    chunk.resize(chunk.len() + API_LIMIT as usize - 1, b' ');
    chunk.extend_from_slice(b"\r\n0\r\n\r\n");
    let server = Server::start(vec![Response {
        status: 200,
        headers: "Transfer-Encoding: chunked\r\n".into(),
        data: chunk,
    }]);
    let read = progress();
    let error = server.client.latest(true, &read).unwrap_err();
    assert!(error.to_string().contains("GitHub response exceeds limit"));
    assert_eq!(read.metadata.load(Relaxed), API_LIMIT + 1);
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn content_encoding_is_unique_and_assets_always_require_identity() {
    for header in [
        "br",
        "gzip, identity",
        "identity\r\ncontent-encoding: gzip",
        "identity\r\nContent-Encoding: identity",
        "x-gzip",
        "",
    ] {
        let reply = || Response {
            headers: format!("Content-Encoding: {header}\r\n"),
            ..ok(b"[]")
        };
        let server = Server::start(vec![reply(), reply()]);
        assert!(server.client.latest(true, &progress()).is_err());
        assert!(
            server
                .client
                .asset("v1.0.0", "part.zip", None, &progress())
                .is_err()
        );
    }
    let mut identity = ok(b"[]");
    identity.headers = "Content-Encoding: identity\r\n".into();
    let server = Server::start(vec![identity, gzip(b"anything")]);
    assert!(server.client.latest(true, &progress()).unwrap().is_none());
    assert!(
        server
            .client
            .asset("v1.0.0", "part.zip", Some((4, "\"etag\"")), &progress())
            .is_err()
    );
    let resume = server.seen()[1].to_ascii_lowercase();
    assert!(resume.contains("range: bytes=4-") && resume.contains("accept-encoding: identity"));
}

type Data = BTreeMap<String, Vec<u8>>;
fn zip_files(paths: &Data, prefix: &str) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (n, v) in paths {
        z.start_file(
            format!("{prefix}{n}"),
            SimpleFileOptions::default().unix_permissions(0o644),
        )
        .unwrap();
        z.write_all(v).unwrap();
    }
    z.finish().unwrap().into_inner()
}

struct Fixture {
    release: Release,
    files: Data,
    index: Vec<u8>,
    full: Vec<u8>,
    parts: Data,
}

fn signed(index: &[u8], full: &[u8], sums: &[u8]) -> Release {
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let mut body = String::from("FOXY-GITHUB-2 9.0.0 test\n");
    for os in ["Windows-x64", "Linux-x86_64"] {
        body.push_str(&format!(
            "{os} {} {} {} {} {}\n",
            full.len(),
            sha(full),
            sha(sums),
            index.len(),
            sha(index)
        ));
    }
    let sig = key.sign(body.as_bytes());
    for byte in sig.as_ref() {
        body.push_str(&format!("{byte:02x}"));
    }
    body.push('\n');
    Release::sample(body.as_bytes()).unwrap()
}

fn package() -> Fixture {
    let mut files = Data::new();
    for path in [
        crate::release_manifest::STAMP,
        index::START,
        index::PROXY,
        "Noita/mods/quant.ew/ewext.dll",
        "Noita/mods/quant.ew/init.lua",
        "Noita/mods/quant.ew/FOXY-INTEGRITY.sha256",
        "Noita/mods/quant.ew/mod.xml",
        "NOTICE.txt",
        "Licenses/THIRD-PARTY.txt",
    ] {
        files.insert(path.into(), format!("new {path}").into_bytes());
    }
    files.insert(
        "DEPENDENCIES.sha256".into(),
        include_bytes!("../../../../update/dependencies.sha256").to_vec(),
    );
    let mut sums = String::new();
    let mut index = format!("FNC-COMPONENTS-1 {ARCH} 9.0.0 test\n");
    let mut groups = BTreeMap::new();
    for (n, b) in &files {
        sums.push_str(&format!("{}  {n}\n", sha(b)));
        let group = index::group(n).unwrap();
        groups
            .entry(group)
            .or_insert_with(Data::new)
            .insert(n.clone(), b.clone());
    }
    let mut parts = Data::new();
    for (name, items) in &groups {
        let zip = zip_files(items, "");
        index.push_str(&format!("pack {name} {} {}\n", zip.len(), sha(&zip)));
        parts.insert(name.to_string(), zip);
        for (n, b) in items {
            index.push_str(&format!("file {name} {} {} {n}\n", b.len(), sha(b)));
        }
    }
    files.insert("SHA256SUMS".into(), sums.as_bytes().to_vec());
    let mut release = sample();
    release.version = crate::release_manifest::Version([9, 0, 0]);
    let full = zip_files(&files, &(stage::zip_prefix(&release) + "/"));
    Fixture {
        release: signed(index.as_bytes(), &full, sums.as_bytes()),
        files,
        full,
        index: index.into_bytes(),
        parts,
    }
}

fn copy_source(f: &Fixture, base: &std::path::Path) {
    for (name, bytes) in &f.files {
        let path = base.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fs::create_dir_all(base.join("profile")).unwrap();
    fs::write(base.join("profile/keep.ron"), b"user").unwrap();
    fs::write(base.join("Noita/mods/quant.ew/obsolete.lua"), b"before").unwrap();
}

#[test]
fn unchanged_components_cost_zero_and_mixed_damage_downloads_two() {
    let f = package();
    for scenario in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        copy_source(&f, base);
        let mut responses = vec![ok(&f.index)];
        let mut cost = 0;
        if scenario == 1 {
            fs::write(base.join(index::PROXY), b"bad").unwrap();
            fs::remove_file(base.join("Noita/mods/quant.ew/init.lua")).unwrap();
            for part in ["proxy", "version"] {
                let b = &f.parts[part];
                responses.push(ok(b));
                cost += b.len();
            }
        }
        if scenario == 2 {
            responses = vec![ok(&f.full)];
            cost = f.full.len();
        }
        let server = Server::start(responses);
        let p = progress();
        let home = base.join(ROOT);
        transfer(&server.client, &home, &f.release, &p, scenario == 2).unwrap();
        let next = home.join(f.release.folder());
        for (name, data) in &f.files {
            assert_eq!(fs::read(next.join(name)).unwrap(), *data);
        }
        assert_eq!(fs::read(home.join("pending")).unwrap(), f.release.signed);
        assert!(!home.join("active").exists());
        assert_eq!(fs::read(base.join("profile/keep.ron")).unwrap(), b"user");
        assert!(
            !next.join("Noita/mods/quant.ew/obsolete.lua").exists()
                && !next.join("profile").exists()
        );
        assert_eq!(p.done.load(Relaxed), cost as u64);
        assert_eq!(p.total.load(Relaxed), cost as u64);
        assert_eq!(server.seen().len(), if scenario == 1 { 3 } else { 1 });
    }
}

#[test]
fn even_signed_wrong_platform_version_traversal_and_duplicates_never_switch() {
    let f = package();
    let text = String::from_utf8(f.index.clone()).unwrap();
    let init = text
        .lines()
        .find(|line| line.ends_with("/init.lua"))
        .unwrap();
    for raw in [
        text.replace(ARCH, "Unsupported-arm64"),
        text.replace("9.0.0", "9.0.1"),
        text.replace("9.0.0 test", "9.0.0 stable"),
        text.replace("/init.lua", "/../../escape.lua"),
        format!("{text}{init}\n"),
        text.replace("file version ", "file proxy "),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        copy_source(&f, base);
        let server = Server::start(vec![ok(&raw)]);
        let r = signed(raw.as_bytes(), &f.full, &f.files["SHA256SUMS"]);
        assert!(transfer(&server.client, &base.join(ROOT), &r, &progress(), false).is_err());
        assert!(!base.join(ROOT).join("pending").exists());
        assert_eq!(server.seen().len(), 1);
    }
    for forged in [
        "../escape",
        "profile/proxy.ron",
        "./init.lua",
        "Noita/Mods/QUANT.EW/init.lua",
    ] {
        let mut files = f.files.clone();
        files.insert(forged.into(), b"unexpected".to_vec());
        let zip = zip_files(&files, &(stage::zip_prefix(&f.release) + "/"));
        let r = signed(&f.index, &zip, &files["SHA256SUMS"]);
        let server = Server::start(vec![ok(zip)]);
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(ROOT);
        assert!(transfer(&server.client, &home, &r, &progress(), true).is_err());
        assert!(!home.join("pending").exists() && !home.join("escape").exists());
    }
}

#[test]
fn wrong_component_hash_keeps_source_and_never_promotes_a_partial_tree() {
    let f = package();
    let dir = tempfile::tempdir().unwrap();
    copy_source(&f, dir.path());
    fs::write(dir.path().join(index::PROXY), "old").unwrap();
    let mut bad = f.parts["proxy"].clone();
    bad[15] ^= 1;
    let server = Server::start(vec![ok(f.index), ok(bad)]);
    let home = dir.path().join(ROOT);
    assert!(transfer(&server.client, &home, &f.release, &progress(), false).is_err());
    assert_eq!(fs::read(dir.path().join(index::PROXY)).unwrap(), b"old");
    assert!(!home.join("pending").exists() && !home.join(f.release.folder()).exists());
    assert_eq!(server.seen().len(), 2);
}

#[cfg(unix)]
#[test]
fn local_symlink_never_serves_as_the_base_or_as_a_download_target() {
    let f = package();
    let dir = tempfile::tempdir().unwrap();
    copy_source(&f, dir.path());
    let name = dir.path().join(index::PROXY);
    let next = name.with_extension("other");
    fs::rename(&name, &next).unwrap();
    std::os::unix::fs::symlink(&next, &name).unwrap();
    let server = Server::start(vec![ok(&f.index)]);
    let home = dir.path().join(ROOT);
    assert!(transfer(&server.client, &home, &f.release, &progress(), false).is_err());
    assert!(!home.join("pending").exists());
    let clip = home
        .join("downloads")
        .join(format!("{}.part", f.release.sha));
    std::os::unix::fs::symlink(&next, &clip).unwrap();
    assert!(transfer(&server.client, &home, &f.release, &progress(), true).is_err());
    assert_eq!(fs::read(next).unwrap(), f.files[index::PROXY]);
    assert_eq!(server.seen().len(), 1);
}

/// Opt-in release qualification. Never contacts GitHub during ordinary tests.
/// The first publication has no earlier GitHub tag. In that case test the
/// actual downloader against an isolated copy with exactly one damaged file.
/// This does not enable reinstalling an equal version in the application.
#[test]
#[ignore = "requires a published release and an extracted clean Foxy ZIP"]
fn published_release_selective_transfer() -> eyre::Result<()> {
    use crate::release_manifest::{Identity, current};
    use std::{env, fs::File, path::PathBuf, process::Command};

    let original =
        PathBuf::from(env::var_os("FOXY_QA_RELEASE_ROOT").expect("Extract the public ZIP first"))
            .canonicalize()?;
    let installed = Identity::read(&original)?.expect("Signed release required");
    let manifest = fs::read(original.join("SHA256SUMS"))?;
    let client = Client::new();
    let check = Progress::default();
    let release = client
        .latest(true, &check)?
        .expect("Missing published release");
    assert_eq!(release.order(), installed.order());
    assert_eq!(release.order(), current().order());
    assert!(!release.newer());
    assert_eq!(sha(&manifest), release.manifest_sha);
    let events = std::mem::take(&mut *client.responses.lock().unwrap());
    assert_eq!(
        events
            .iter()
            .filter(|e| e.1 == 200)
            .map(|e| e.0.as_str())
            .collect::<Vec<_>>(),
        ["api", "foxy-release-v2.txt"]
    );
    let metadata = check.metadata.load(Relaxed);
    assert!(metadata > 0 && check.done.load(Relaxed) == 0);
    println!(
        "FNC-QA {}",
        serde_json::json!({"platform":ARCH,"case":"current","metadata":metadata,
        "requests":events,"payload":0,"full_zip":release.size,"tag":release.tag()})
    );

    for (scenario, changed, group) in [
        (
            "mod",
            "Noita/mods/quant.ew/files/system/foxy_version/integrity_bridge.lua",
            "version",
        ),
        ("launcher", index::START, "launcher"),
    ] {
        let work = tempfile::tempdir()?;
        let copy = work.path().join("isolated");
        fs::create_dir(&copy)?;
        let mut modified = false;
        for row in std::str::from_utf8(&manifest)?.lines() {
            let (digest, name) = row.split_once("  ").unwrap();
            index::group(name)?;
            let target = copy.join(name);
            let source = original.join(name);
            assert_eq!(hash(File::open(&source)?)?, digest);
            fs::create_dir_all(target.parent().unwrap())?;
            if name == changed {
                fs::write(target, b"incomplete")?;
                modified = true;
            } else {
                fs::copy(source, target)?;
            }
        }
        assert!(modified);
        fs::write(copy.join("SHA256SUMS"), &manifest)?;
        let p = Progress::default();
        let home = copy.join(ROOT);
        transfer(&client, &home, &release, &p, false)?;
        assert_eq!(fs::read(home.join("pending"))?, release.signed);
        assert!(!home.join("active").exists());
        let target = work.path().join("recovered");
        fs::rename(home.join(release.folder()), &target)?;
        assert_eq!(fs::read(target.join("SHA256SUMS"))?, manifest);
        assert_eq!(Identity::read(&target)?, Some(installed.clone()));
        let requests = std::mem::take(&mut *client.responses.lock().unwrap());
        let successful = requests
            .iter()
            .filter(|e| e.1 == 200)
            .map(|e| e.0.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            successful,
            [
                format!("index-{ARCH}.txt"),
                format!("part-{ARCH}-{group}.zip")
            ]
        );
        assert_eq!(p.metadata.load(Relaxed), release.index_size);
        let payload = p.done.load(Relaxed);
        assert!(payload > 0 && payload < release.size && payload == p.total.load(Relaxed));
        let starter = target.join(index::START);
        let result = Command::new(starter)
            .current_dir(&target)
            .arg("--verify-only")
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let output = String::from_utf8(result.stdout)?;
        assert!(
            output.contains(&format!("Launcher component v{}", installed.launcher)),
            "{output}"
        );
        println!(
            "FNC-QA {}",
            serde_json::json!({"platform":ARCH,"case":scenario,"metadata":release.index_size,
            "requests":requests,"payload":payload,"full_zip":release.size,"tag":release.tag(),
            "checked_starter":installed.launcher.to_string()})
        );
    }
    Ok(())
}
