use super::*;
use serde_json::json;

const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BUILD: &str = "20261208.1200-aaaaaaaaaaaa";

fn manifest() -> serde_json::Value {
    let asset = |suffix: &str| json!({"name":format!("Hermes-gpui-{BUILD}-{suffix}"),"url":"https://example.invalid/native.zip","sha256":"a".repeat(64),"size":7});
    json!({"buildId":BUILD,"commit":COMMIT,"publishedAt":"2026-12-08T12:00:00Z","assets":{
        "win32-x64":null,"linux-x64":{"unrelated":true},
        "win32-x64-gpui":asset("win32-x64.zip"),"linux-x64-gpui":asset("linux-x64.tar.gz")}})
}

#[test]
fn selects_only_native_platform_keys_and_ignores_other_clients() {
    let value = manifest();
    let windows = Release::parse(&serde_json::to_vec(&value).unwrap(), Platform::Windows).unwrap();
    assert!(windows.asset.unwrap().name.ends_with("win32-x64.zip"));
    let linux = Release::parse(&serde_json::to_vec(&value).unwrap(), Platform::Linux).unwrap();
    assert!(linux.asset.unwrap().name.ends_with("linux-x64.tar.gz"));
    let mut missing = value;
    missing["assets"]
        .as_object_mut()
        .unwrap()
        .remove("win32-x64-gpui");
    assert!(Release::parse(&serde_json::to_vec(&missing).unwrap(), Platform::Windows).is_err());
}

#[test]
fn rejects_wrong_names_dates_identity_hash_size_and_non_https_assets() {
    for (key, bad) in [
        ("name", json!("Hermes.exe")),
        ("url", json!("file:///C:/x")),
        ("sha256", json!("0")),
        ("size", json!(0)),
        ("size", json!(MAX_ARCHIVE + 1)),
    ] {
        let mut value = manifest();
        value["assets"]["win32-x64-gpui"][key] = bad;
        assert!(
            Release::parse(&serde_json::to_vec(&value).unwrap(), Platform::Windows).is_err(),
            "{key}"
        );
    }
    for bad in [
        "../current",
        "20260230.1200-aaaaaaaaaaaa",
        "20261208.2460-aaaaaaaaaaaa",
        "20261208.1200-bbbbbbbbbbbb",
        "ééééééé-aaaaaaaaaaaa",
    ] {
        assert!(!valid_build(bad, COMMIT));
    }
    assert!(valid_build("20240229.1200-aaaaaaa", COMMIT));
    assert!(!valid_build("20230229.1200-aaaaaaa", COMMIT));
}

#[test]
fn current_older_and_same_minute_build_selection() {
    assert!(!newer(BUILD, Some(BUILD)));
    assert!(!newer(BUILD, Some("20261208.1201-aaaaaaa")));
    assert!(newer(BUILD, Some("20261208.1159-aaaaaaa")));
    assert!(newer(BUILD, Some("20261208.1200-bbbbbbb")));
    assert!(newer(BUILD, None));
}

#[test]
fn verifies_stream_bytes_before_an_archive_can_be_installed() {
    let bytes = b"native fixture";
    let mut asset = Asset {
        name: "fixture".into(),
        url: "https://example.invalid".into(),
        sha256: format!("{:x}", Sha256::digest(bytes)),
        size: bytes.len() as u64,
    };
    let mut output = Vec::new();
    verify_download(bytes.as_slice(), &mut output, &asset).unwrap();
    assert_eq!(output, bytes);
    asset.sha256 = "a".repeat(64);
    assert!(verify_download(bytes.as_slice(), io::sink(), &asset).is_err());
    asset.size -= 1;
    assert!(verify_download(bytes.as_slice(), io::sink(), &asset).is_err());
    asset.size += 2;
    assert!(verify_download(bytes.as_slice(), io::sink(), &asset).is_err());
}

#[derive(Clone, Default, Debug)]
struct MemoryPointers {
    values: BTreeMap<String, PathBuf>,
    fail: Option<String>,
    writes: usize,
}
impl Pointers for MemoryPointers {
    fn read(&mut self, name: &str) -> Result<Option<PathBuf>> {
        if self.fail.as_deref() == Some("read") {
            return Err("ordinary directory".into());
        }
        Ok(self.values.get(name).cloned())
    }
    fn set(&mut self, name: &str, target: Option<&Path>) -> Result<()> {
        self.writes += 1;
        if self.fail.as_deref() == Some(name) {
            self.fail = None;
            return Err("injected pointer failure".into());
        }
        if let Some(target) = target {
            self.values.insert(name.into(), target.into());
        } else {
            self.values.remove(name);
        }
        Ok(())
    }
}

fn installed() -> MemoryPointers {
    MemoryPointers {
        values: BTreeMap::from([
            ("current".into(), "old".into()),
            ("previous".into(), "older".into()),
        ]),
        ..Default::default()
    }
}

#[test]
fn keeps_previous_when_switching_and_leaves_sibling_electron_pointers_alone() {
    let mut io = installed();
    io.values
        .insert("electron/current".into(), "electron-release".into());
    activate(&mut io, Path::new("new"), || Ok(())).unwrap();
    assert_eq!(io.values["current"], Path::new("new"));
    assert_eq!(io.values["previous"], Path::new("old"));
    assert_eq!(io.values["electron/current"], Path::new("electron-release"));
}

#[test]
fn pointer_and_restart_failures_restore_both_previous_values() {
    for fail in ["previous", "current", "restart"] {
        let mut io = installed();
        let before = io.values.clone();
        io.fail = (fail != "restart").then(|| fail.into());
        assert!(
            activate(&mut io, Path::new("new"), || if fail == "restart" {
                Err("launch failed".into())
            } else {
                Ok(())
            })
            .is_err()
        );
        assert_eq!(io.values, before, "{fail}");
    }
}

#[test]
fn first_install_failure_removes_the_new_pointer_and_same_build_is_idempotent() {
    let mut io = MemoryPointers::default();
    assert!(activate(&mut io, Path::new("new"), || Err("shortcut failed".into())).is_err());
    assert!(io.values.is_empty());
    let mut io = installed();
    let before = io.values.clone();
    activate(&mut io, Path::new("old"), || Ok(())).unwrap();
    assert_eq!(io.writes, 0);
    assert_eq!(io.values, before);
}

#[test]
fn ordinary_directory_is_refused_before_any_mutation() {
    let mut io = installed();
    io.fail = Some("read".into());
    assert!(activate(&mut io, Path::new("new"), || Ok(())).is_err());
    assert_eq!(io.writes, 0);
}

#[test]
fn zip_paths_cannot_escape_the_new_release_tree() {
    let root = std::env::temp_dir().join(format!("gpui-zip-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    for (i, name) in [
        "../outside",
        "C:/outside",
        "folder\\outside",
        "file.",
        "FILE",
        "good.txt",
    ]
    .iter()
    .enumerate()
    {
        let archive = root.join(format!("{i}.zip"));
        let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        writer
            .start_file(name.to_string(), zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"fixture").unwrap();
        writer.finish().unwrap();
        let destination = root.join(format!("out-{i}"));
        fs::create_dir(&destination).unwrap();
        let result = extract_zip(&archive, &destination);
        if i < 4 {
            assert!(result.is_err(), "{name}");
        } else {
            result.unwrap();
        }
    }
    assert!(!root.join("outside").exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_junctions_switch_and_rollback_with_the_bundled_helper() {
    let root = std::env::temp_dir().join(format!("gpui-real-junction-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let old = root.join("releases/old");
    let new = root.join("releases/new");
    let stage = root.join("stage");
    for path in [&old, &new, &stage] {
        fs::create_dir_all(path).unwrap();
    }
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/fork-junction.exe");
    assert!(
        helper.is_file(),
        "compile scripts/desktop-fork/fork-junction.cs to target/fork-junction.exe first"
    );
    let lock = UpdateLock::acquire(&root).unwrap();
    let mut io = windows::Junctions {
        root: &root,
        helper: &helper,
        stage: &stage,
        lock: Some(&lock),
    };
    activate(&mut io, &old, || Ok(())).unwrap();
    activate(&mut io, &new, || Ok(())).unwrap();
    activate(&mut io, &new, || Ok(())).unwrap();
    assert_eq!(
        root.join("current").canonicalize().unwrap(),
        new.canonicalize().unwrap()
    );
    assert_eq!(
        root.join("previous").canonicalize().unwrap(),
        old.canonicalize().unwrap()
    );
    assert!(activate(&mut io, &old, || Err("injected restart failure".into())).is_err());
    assert_eq!(
        root.join("current").canonicalize().unwrap(),
        new.canonicalize().unwrap()
    );
    assert_eq!(
        root.join("previous").canonicalize().unwrap(),
        old.canonicalize().unwrap()
    );
    drop(io);
    drop(lock);
    // Explicitly remove junctions before recursive cleanup, preserving both targets.
    fs::remove_dir(root.join("current")).unwrap();
    fs::remove_dir(root.join("previous")).unwrap();
    fs::remove_dir_all(root).unwrap();
}

fn tar_gz(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_cksum();
        // append_data refuses `..`; write the raw name for hostile fixtures.
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        builder.append(&header, *data).unwrap();
    }
    let raw = builder.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&raw).unwrap();
    gz.finish().unwrap()
}

fn temp(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gpui-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn tar_paths_and_links_cannot_escape_the_new_release_tree() {
    let root = temp("tar");
    for (i, name) in [
        "../outside",
        "/abs/outside",
        "dir/../../outside",
        "good.txt",
        "./also-good",
    ]
    .iter()
    .enumerate()
    {
        let archive = root.join(format!("{i}.tar.gz"));
        fs::write(&archive, tar_gz(&[(name, b"fixture", 0o644)])).unwrap();
        let destination = root.join(format!("out-{i}"));
        fs::create_dir(&destination).unwrap();
        let result = extract_tar_gz(&archive, &destination);
        assert_eq!(result.is_err(), i < 3, "{name}: {result:?}");
    }
    assert!(!root.join("outside").exists());
    // A symlink member is refused outright.
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    builder
        .append_link(&mut header, "link", "/etc/passwd")
        .unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&builder.into_inner().unwrap()).unwrap();
    fs::write(root.join("link.tar.gz"), gz.finish().unwrap()).unwrap();
    fs::create_dir(root.join("out-link")).unwrap();
    assert!(extract_tar_gz(&root.join("link.tar.gz"), &root.join("out-link")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn linux_symlink_pointers_switch_roll_back_and_refuse_real_directories() {
    let root = temp("links");
    let (old, new) = (root.join("releases/old"), root.join("releases/new"));
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    let mut io = unix::Symlinks { root: &root };
    activate(&mut io, &old, || Ok(())).unwrap();
    activate(&mut io, &new, || Ok(())).unwrap();
    assert_eq!(fs::read_link(root.join("current")).unwrap(), new);
    assert_eq!(fs::read_link(root.join("previous")).unwrap(), old);
    assert!(activate(&mut io, &old, || Err("launch failed".into())).is_err());
    assert_eq!(fs::read_link(root.join("current")).unwrap(), new);
    assert_eq!(fs::read_link(root.join("previous")).unwrap(), old);
    swap_pointers(&mut io).unwrap();
    assert_eq!(fs::read_link(root.join("current")).unwrap(), old);
    assert_eq!(fs::read_link(root.join("previous")).unwrap(), new);
    fs::remove_file(root.join("current")).unwrap();
    fs::create_dir(root.join("current")).unwrap();
    assert!(activate(&mut io, &new, || Ok(())).is_err());
    assert!(root.join("current").is_dir());
    fs::remove_dir_all(root).unwrap();
}

/// Serve `body` once per connection on a loopback port; returns the base URL.
fn serve(body: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = [0; 2048];
            let _ = stream.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    format!("http://127.0.0.1:{port}/native.tar.gz")
}

fn linux_release(
    build: &str,
    commit: &str,
    files: &[(&'static str, Vec<u8>, u32)],
    corrupt: bool,
) -> Release {
    let refs: Vec<(&str, &[u8], u32)> = files
        .iter()
        .map(|(n, d, m)| (*n, d.as_slice(), *m))
        .collect();
    let mut archive = tar_gz(&refs);
    let sha256 = format!("{:x}", Sha256::digest(&archive));
    let size = archive.len() as u64;
    if corrupt {
        let last = archive.len() - 1;
        archive[last] ^= 0xff;
    }
    Release {
        identity: BuildIdentity {
            build_id: build.into(),
            commit: commit.into(),
        },
        asset: Some(Asset {
            name: format!("Hermes-gpui-{build}-linux-x64.tar.gz"),
            url: serve(archive),
            sha256,
            size,
        }),
    }
}

fn payload(build: &str, commit: &str, binary: &'static [u8]) -> Vec<(&'static str, Vec<u8>, u32)> {
    let identity = format!(r#"{{"buildId":"{build}","commit":"{commit}","builtAt":"x"}}"#);
    vec![
        ("fork-build.json", identity.into_bytes(), 0o644),
        ("hermes-desktop-gpui", binary.to_vec(), 0o755),
    ]
}

#[cfg(unix)]
#[test]
fn linux_apply_installs_verifies_hash_and_keeps_previous_on_failure() {
    let root = temp("apply");
    let (b1, c1) = ("20261208.1200-aaaaaaaaaaaa", COMMIT);
    let (b2, c2) = (
        "20261209.0900-bbbbbbbbbbbb",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    );
    let files = payload;
    let first = files(b1, c1, b"one");
    let one = linux_release(b1, c1, &first, false);
    apply_in(&root, Platform::Linux, &one).unwrap();
    assert_eq!(
        fs::read_link(root.join("current")).unwrap(),
        root.join("releases").join(b1)
    );
    let second = files(b2, c2, b"two");
    // Corrupted download: checksum fails before anything is switched.
    let bad = linux_release(b2, c2, &second, true);
    assert!(
        apply_in(&root, Platform::Linux, &bad)
            .unwrap_err()
            .contains("mismatch")
    );
    assert_eq!(
        fs::read_link(root.join("current")).unwrap(),
        root.join("releases").join(b1)
    );
    assert!(!root.join("releases").join(b2).exists());
    // Archive whose identity disagrees with the feed is refused too.
    let wrong = files(b1, c1, b"two");
    let liar = linux_release(b2, c2, &wrong, false);
    assert!(apply_in(&root, Platform::Linux, &liar).is_err());
    assert_eq!(
        fs::read_link(root.join("current")).unwrap(),
        root.join("releases").join(b1)
    );
    assert!(root.join(lock::FILE_NAME).is_file());
    // Good update: pointer switches, previous retained, binary is executable and changed.
    let good = linux_release(b2, c2, &second, false);
    let prepared = apply_in(&root, Platform::Linux, &good).unwrap();
    assert_eq!(
        fs::read_link(root.join("current")).unwrap(),
        root.join("releases").join(b2)
    );
    assert_eq!(
        fs::read_link(root.join("previous")).unwrap(),
        root.join("releases").join(b1)
    );
    assert_eq!(
        fs::read(root.join("current/hermes-desktop-gpui")).unwrap(),
        b"two"
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(root.join("current/hermes-desktop-gpui"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0o111
    );
    drop(prepared);
    fs::remove_dir_all(root).unwrap();
}

/// Answer connection `n` with `reply(n, range offset)`: a head, a body, and whether to then hold
/// the connection open without sending the rest.
fn serve_with(
    reply: impl Fn(usize, Option<usize>) -> (String, Vec<u8>, bool) + Send + 'static,
) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for (n, stream) in listener.incoming().flatten().enumerate() {
            let mut stream = stream;
            let mut request = [0; 2048];
            let read = stream.read(&mut request).unwrap_or(0);
            let offset = String::from_utf8_lossy(&request[..read])
                .to_lowercase()
                .split_once("range: bytes=")
                .and_then(|(_, rest)| rest.split_once('-')?.0.parse().ok());
            let (head, body, hold) = reply(n, offset);
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
            if hold {
                held.push(stream);
            }
        }
    });
    format!("http://127.0.0.1:{port}/native.tar.gz")
}

/// One bad connection used to hold the updater at Downloading for up to ten minutes.
#[cfg(unix)]
#[test]
fn a_stalled_download_reconnects_and_a_dead_one_fails() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Server {
        Resumes,
        IgnoresRange,
        NeverMoves,
    }
    let (build, commit) = ("20261208.1200-aaaaaaaaaaaa", COMMIT);
    let files = payload(build, commit, b"one");
    let refs: Vec<(&str, &[u8], u32)> = files
        .iter()
        .map(|(n, d, m)| (*n, d.as_slice(), *m))
        .collect();
    let archive = tar_gz(&refs);
    for server in [Server::Resumes, Server::IgnoresRange, Server::NeverMoves] {
        let root = temp("stalled");
        let mut release = linux_release(build, commit, &files, false);
        let body = archive.clone();
        release.asset.as_mut().unwrap().url = serve_with(move |n, offset| {
            let total = body.len();
            let whole = format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n\r\n");
            match (server, offset) {
                (Server::NeverMoves, _) => (whole, Vec::new(), true),
                _ if n == 0 => (whole, body[..total / 2].to_vec(), true),
                (Server::Resumes, Some(from)) => (
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{total}\r\n\r\n",
                        total - from,
                        total - 1
                    ),
                    body[from..].to_vec(),
                    false,
                ),
                (Server::Resumes, None) => panic!("the retry must resume"),
                (Server::IgnoresRange, _) => (whole, body.clone(), false),
            }
        });
        // The caller must hear back; before, it sat on the first connection.
        let (done, result) = std::sync::mpsc::channel();
        let target = root.clone();
        std::thread::spawn(move || {
            let _ = done.send(apply_in(&target, Platform::Linux, &release).map(drop));
        });
        let result = result
            .recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("{server:?}: still downloading"));
        if server == Server::NeverMoves {
            assert_eq!(result.unwrap_err(), download::STALLED);
            assert!(!root.join("current").exists());
        } else {
            result.unwrap_or_else(|error| panic!("{server:?}: {error}"));
            assert_eq!(
                fs::read(root.join("current/hermes-desktop-gpui")).unwrap(),
                b"one"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}

/// The Updates bar shows only stages that really started, and a failed preparation leaves no
/// staging tree and no held lock behind.
#[cfg(unix)]
#[test]
fn preparation_reports_real_stages_and_cleans_up_after_failure() {
    use std::sync::Mutex;
    let root = temp("phases");
    let (build, commit) = ("20261208.1200-aaaaaaaaaaaa", COMMIT);
    let files = payload(build, commit, b"one");
    let stage = |release: &Release, seen: &Mutex<Vec<Phase>>| {
        let report = |phase: Phase| seen.lock().unwrap().push(phase);
        report(Phase::Downloading);
        prepare_staged_with(&root, Platform::Linux, release, |r, p, s, u, release| {
            prepare_payload(r, p, s, u, release, &report, &|_| {})
        })
    };
    let stages = |root: &Path| {
        fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".stage-"))
            .count()
    };

    // A corrupt download fails while downloading: it never reports Installing.
    let seen = Mutex::new(Vec::new());
    let corrupt = linux_release(build, commit, &files, true);
    assert!(stage(&corrupt, &seen).unwrap_err().contains("mismatch"));
    assert_eq!(*seen.lock().unwrap(), [Phase::Downloading]);
    assert_eq!(stages(&root), 0);
    assert!(!root.join("releases").join(build).exists());

    // The failed attempt released its OS lock, so the retry proceeds through both stages.
    let seen = Mutex::new(Vec::new());
    let good = linux_release(build, commit, &files, false);
    let mut prepared = stage(&good, &seen).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [Phase::Downloading, Phase::Installing]
    );
    // Ready to restart: the preparation lock is released while the button waits.
    prepared.release_preparation_lock().unwrap();
    let other = UpdateLock::acquire(&root).expect("ready update must not hold the lock");
    drop(other);
    drop(prepared);
    assert_eq!(stages(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn b942_build_is_offered_the_afa6_release_and_retries_quickly_on_failure() {
    let (old, new) = ("20261209.1636-b942c66385a1", "20261209.1719-afa6f5b48716");
    assert!(newer(new, Some(old)));
    assert!(!newer(old, Some(new)));
    for channel in [Channel::Stable, Channel::Beta] {
        assert_eq!(next_check_delay(channel, true), Duration::from_secs(60));
    }
    assert_eq!(
        next_check_delay(Channel::Beta, false),
        Duration::from_secs(60)
    );
    assert_eq!(
        next_check_delay(Channel::Stable, false),
        Duration::from_secs(600)
    );
}

#[test]
fn beta_follows_the_prebuilt_feed_by_commit() {
    assert_eq!(Channel::Beta.feed(), BETA_FEED);
    let mut value = manifest();
    value["channel"] = json!("beta");
    let body = serde_json::to_vec(&value).unwrap();
    let offer = |installed: Option<&str>| {
        beta_offer(Release::parse(&body, Platform::Windows).unwrap(), installed)
    };
    // Source-built beta ids (beta-<sha>) and other commits are replaced by the archive.
    let release = offer(Some(&"b".repeat(40))).unwrap();
    assert_eq!(release.identity.build_id, BUILD);
    assert!(release.asset.is_some());
    assert!(offer(None).is_some());
    assert!(offer(Some(COMMIT)).is_none());
    // The served feed takes the same path the app does.
    let url = serve(body.clone());
    assert!(
        check_beta_feed(&url, Platform::Linux, Some(COMMIT))
            .unwrap()
            .is_none()
    );
    let release = check_beta_feed(&url, Platform::Linux, Some(&"c".repeat(40))).unwrap();
    assert_eq!(release.unwrap().identity.commit, COMMIT);
}

#[test]
fn beta_git_discovery_requires_the_exact_branch_and_full_sha() {
    let sha = "a".repeat(40);
    let refs = format!("003d{sha} refs/heads/main\n003d{sha} refs/heads/beta\n0000");
    assert_eq!(
        beta::git_offer(refs.as_bytes(), None)
            .unwrap()
            .unwrap()
            .identity
            .commit,
        sha
    );
    assert!(
        beta::git_offer(refs.as_bytes(), Some(&sha))
            .unwrap()
            .is_none()
    );
    for bad in [
        refs.replace("beta", "test"),
        refs.replace("003d", "0000"),
        refs.replace(&sha, &"z".repeat(40)),
    ] {
        assert!(beta::git_offer(bad.as_bytes(), None).is_err());
    }
}

#[test]
fn installed_build_id_prefers_sibling_fork_build_json_and_falls_back_to_env() {
    let root = temp("build-id");
    let build = "20261211.0715-aaaaaaaaaaaa";
    let identity = format!(r#"{{"buildId":"{build}","commit":"{COMMIT}","builtAt":"x"}}"#);
    fs::write(root.join("fork-build.json"), identity).unwrap();
    assert_eq!(
        read_installed_build_id(Some(&root), Some("20261210.0000-bbbbbbbbbbbb")).as_deref(),
        Some(build)
    );
    fs::write(root.join("fork-build.json"), "{invalid json").unwrap();
    assert_eq!(
        read_installed_build_id(Some(&root), Some("20261210.0000-bbbbbbbbbbbb")).as_deref(),
        Some("20261210.0000-bbbbbbbbbbbb")
    );
    fs::remove_file(root.join("fork-build.json")).unwrap();
    assert_eq!(read_installed_build_id(Some(&root), None), None);
    assert_eq!(read_installed_build_id(Some(&root), Some("   ")), None);
    fs::remove_dir_all(root).unwrap();
}

fn beta_tip(sha: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "ref": "refs/heads/beta",
        "object": {"type": "commit", "sha": sha}
    }))
    .unwrap()
}

#[test]
fn beta_compares_the_full_checked_commit() {
    let sha = format!("{}{}", "a".repeat(12), "b".repeat(28));
    let other = "a".repeat(40);
    let available = beta::offer(&beta_tip(&sha), Some(&other)).unwrap().unwrap();
    assert_eq!(available.identity.commit, sha);
    assert!(available.asset.is_none());
    assert!(beta::offer(&beta_tip(&sha), Some(&sha)).unwrap().is_none());
    assert!(beta::offer(&beta_tip(&sha[..12]), None).is_err());
    assert!(beta::offer(&beta_tip(&sha), None).is_ok());
    assert!(beta::verify_checkout(true, other.as_bytes(), &sha).is_err());
}

#[cfg(unix)]
#[test]
fn beta_build_failure_keeps_current_and_verified_build_can_roll_back() {
    let root = temp("beta-transaction");
    let old_sha = "a".repeat(40);
    let old = root.join("releases/20261211.1210-aaaaaaaaaaaa");
    fs::create_dir_all(&old).unwrap();
    let old_id = old.file_name().unwrap().to_str().unwrap();
    for (name, bytes, _) in payload(old_id, &old_sha, b"old") {
        fs::write(old.join(name), bytes).unwrap();
    }
    let relative = old.strip_prefix(&root).unwrap();
    std::os::unix::fs::symlink(relative, root.join("current")).unwrap();
    let sha = "b".repeat(40);
    let release = beta::offer(&beta_tip(&sha), Some(&old_sha))
        .unwrap()
        .unwrap();

    let failed = prepare_staged_with(&root, Platform::Linux, &release, |_, _, _, _, _| {
        Err("synthetic compiler failure".into())
    });
    assert!(failed.is_err());
    assert_eq!(fs::read_link(root.join("current")).unwrap(), relative);
    assert!(!root.join("previous").exists());
    assert!(root.join(lock::FILE_NAME).is_file());

    let mut prepared = prepare_staged_with(
        &root,
        Platform::Linux,
        &release,
        |_, _, _, dest, release| {
            let identity = &release.identity;
            for (name, bytes, _) in payload(&identity.build_id, &identity.commit, b"new") {
                fs::write(dest.join(name), bytes).unwrap();
            }
            Ok(())
        },
    )
    .unwrap();
    let older = root.join("releases/older");
    fs::create_dir(&older).unwrap();
    std::os::unix::fs::symlink(&older, root.join("previous")).unwrap();
    assert_eq!(
        rollback_in(&root, Platform::Linux).unwrap_err(),
        UPDATE_BUSY
    );
    prepared.switch(None).unwrap();
    prepared.restore(None).unwrap();
    assert_eq!(fs::read_link(root.join("current")).unwrap(), relative);
    assert_eq!(fs::read_link(root.join("previous")).unwrap(), older);
    prepared.switch(None).unwrap();
    prune_releases(&root);
    assert_eq!(read_identity(&root.join("current")).unwrap().commit, sha);
    drop(prepared);
    rollback_in(&root, Platform::Linux).unwrap();
    assert_eq!(fs::read_link(root.join("current")).unwrap(), relative);
    assert_eq!(
        fs::read(root.join("current/hermes-desktop-gpui")).unwrap(),
        b"old"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn startup_preparation_yields_to_other_updates_and_retries_restart() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let root = temp("startup-preparation");
    let old = root.join("releases/old");
    let older = root.join("releases/older");
    for dir in [&old, &older] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(Platform::Linux.binary()), b"old").unwrap();
    }
    symlink(&old, root.join("current")).unwrap();
    symlink(&older, root.join("previous")).unwrap();
    let offer = beta::offer(&beta_tip(&"b".repeat(40)), None)
        .unwrap()
        .unwrap();
    let mut prepared =
        prepare_staged_with(&root, Platform::Linux, &offer, |_, _, _, dest, release| {
            let identity = &release.identity;
            for (name, bytes, _) in
                payload(&identity.build_id, &identity.commit, b"#!/bin/sh\nexit 0\n")
            {
                fs::write(dest.join(name), bytes).unwrap();
            }
            Ok(())
        })
        .unwrap();
    prepared.release_preparation_lock().unwrap();
    assert!(!prepared.directory.exists());

    rollback_in(&root, Platform::Linux).unwrap();
    assert_eq!(
        install_and_restart(&mut prepared).unwrap_err(),
        PREPARED_UPDATE_EXPIRED
    );
    assert!(!prepared.directory.exists());
    assert_eq!(fs::read_link(root.join("current")).unwrap(), older);
    rollback_in(&root, Platform::Linux).unwrap();

    let lock = UpdateLock::acquire(&root).unwrap();
    assert_eq!(install_and_restart(&mut prepared).unwrap_err(), UPDATE_BUSY);
    assert_eq!(fs::read_link(root.join("current")).unwrap(), old);
    drop(lock);

    // A verified file without its executable bit makes spawn fail after activation.
    let error = install_and_restart(&mut prepared).unwrap_err();
    assert!(error.contains("Restored the previous install"), "{error}");
    assert_eq!(fs::read_link(root.join("current")).unwrap(), old);
    assert_eq!(fs::read_link(root.join("previous")).unwrap(), older);

    let binary = prepared.directory.join(Platform::Linux.binary());
    fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
    install_and_restart(&mut prepared).unwrap();
    assert_eq!(
        read_identity(&root.join("current")).unwrap(),
        offer.identity
    );
    assert_eq!(fs::read_link(root.join("previous")).unwrap(), old);
    drop(UpdateLock::acquire(&root).unwrap());
    drop(prepared);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn stable_retry_preserves_rollback_after_another_installer_selects_the_offer() {
    let root = temp("stable-retry");
    let platform = Platform::Linux;
    let old_build = "20261207.1200-aaaaaaaaaaaa";
    let current = root.join("current");
    let previous = root.join("previous");
    let baseline = || stable_baseline(Some(&current), Channel::Stable, Some(old_build));
    assert_eq!(baseline().as_deref(), Some(old_build));

    let write_tree = |dir: &Path, build: &str, commit: &str, binary: &'static [u8]| {
        for (name, bytes, _) in payload(build, commit, binary) {
            fs::write(dir.join(name), bytes).unwrap();
        }
    };
    let old = root.join("releases").join(old_build);
    fs::create_dir_all(&old).unwrap();
    write_tree(&old, old_build, COMMIT, b"old");
    std::os::unix::fs::symlink(&old, &current).unwrap();

    let offer = Release::parse(&serde_json::to_vec(&manifest()).unwrap(), platform).unwrap();
    assert!(newer(&offer.identity.build_id, baseline().as_deref()));
    let mut prepared = prepare_staged_with(&root, platform, &offer, |_, _, _, dest, release| {
        let identity = &release.identity;
        write_tree(dest, &identity.build_id, &identity.commit, b"staged");
        Ok(())
    })
    .unwrap();
    prepared.release_preparation_lock().unwrap();

    let installed = root.join("releases").join(format!("{BUILD}-external"));
    {
        let _lock = UpdateLock::acquire(&root).unwrap();
        fs::create_dir(&installed).unwrap();
        write_tree(&installed, BUILD, COMMIT, b"installed");
        activate(&mut unix::Symlinks { root: &root }, &installed, || Ok(())).unwrap();
    }

    assert_eq!(
        install_and_restart(&mut prepared).unwrap_err(),
        PREPARED_UPDATE_EXPIRED
    );
    drop(prepared);
    assert!(!newer(&offer.identity.build_id, baseline().as_deref()));
    assert_eq!(
        stable_baseline(Some(&current), Channel::Beta, None).as_deref(),
        Some(BUILD)
    );

    // An offer already in flight must also be rejected before staging starts.
    let retry = prepare_staged_with(&root, platform, &offer, |_, _, _, _, _| {
        panic!("the current release must not be staged again")
    });
    assert_eq!(
        retry.unwrap_err(),
        "This native release is already current."
    );
    assert_eq!(fs::read_link(&current).unwrap(), installed);
    assert_eq!(fs::read_link(&previous).unwrap(), old);
    assert_eq!(fs::read_dir(root.join("releases")).unwrap().count(), 2);
    rollback_in(&root, platform).unwrap();
    assert_eq!(fs::read_link(&current).unwrap(), old);
    assert_eq!(fs::read_link(&previous).unwrap(), installed);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_launch_from_an_unselected_release_redirects_to_current() {
    let root = temp("stale-launch");
    let platform = Platform::Linux;
    let release = |build: &str, commit: &str| {
        let dir = root.join("releases").join(build);
        fs::create_dir_all(&dir).unwrap();
        for (name, bytes, _) in payload(build, commit, b"bin") {
            fs::write(dir.join(name), bytes).unwrap();
        }
        dir.join(platform.binary())
    };
    let old = release("20261211.0715-aaaaaaaaaaaa", COMMIT);
    let new = release("20261216.1632-bbbbbbbbbbbb", &"b".repeat(40));
    std::os::unix::fs::symlink("releases/20261216.1632-bbbbbbbbbbbb", root.join("current"))
        .unwrap();

    // A pin to the old release tree starts the selected build instead.
    assert_eq!(
        stale_launch_target(&root, &old, platform),
        Some(root.join("current").join(platform.binary()))
    );
    // The selected release, reached directly or through `current`, runs as is.
    assert_eq!(stale_launch_target(&root, &new, platform), None);
    let via_current = root.join("current").join(platform.binary());
    assert_eq!(stale_launch_target(&root, &via_current, platform), None);
    // Development builds outside the install root are never redirected.
    let dev = root.join("target/release");
    fs::create_dir_all(&dev).unwrap();
    assert_eq!(
        stale_launch_target(&root, &dev.join(platform.binary()), platform),
        None
    );
    // A `current` without a valid identity is not trusted as a redirect target.
    fs::remove_file(root.join("releases/20261216.1632-bbbbbbbbbbbb/fork-build.json")).unwrap();
    assert_eq!(stale_launch_target(&root, &old, platform), None);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_root_is_retired_only_after_this_install_runs_from_the_new_root() {
    let base = std::env::temp_dir().join(format!("gpui-retire-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (root, legacy) = (base.join("Pantheon/gpui"), base.join("Hermes-Fork/gpui"));
    let binary = Platform::Linux.binary();
    for dir in [&root, &legacy] {
        fs::create_dir_all(dir.join("current")).unwrap();
        fs::write(dir.join("current").join(binary), "x").unwrap();
    }
    let new_exe = root.join("current").join(binary);
    let old_exe = legacy.join("current").join(binary);
    // Still running from the legacy tree, or from an unrelated place: nothing is touched.
    assert!(!retire_legacy_root(
        &root,
        &legacy,
        &old_exe,
        Platform::Linux
    ));
    assert!(!retire_legacy_root(
        &root,
        &legacy,
        &base.join("elsewhere"),
        Platform::Linux
    ));
    assert!(old_exe.is_file());
    // New root has no usable current yet.
    fs::remove_file(&new_exe).unwrap();
    assert!(!retire_legacy_root(
        &root,
        &legacy,
        &new_exe,
        Platform::Linux
    ));
    fs::write(&new_exe, "x").unwrap();
    // Running from the new root: the legacy tree goes, the new one stays, Electron's sibling too.
    fs::create_dir_all(base.join("Hermes-Fork/current")).unwrap();
    assert!(retire_legacy_root(
        &root,
        &legacy,
        &new_exe,
        Platform::Linux
    ));
    assert!(!legacy.exists() && new_exe.is_file() && base.join("Hermes-Fork/current").is_dir());
    // Idempotent once gone.
    assert!(!retire_legacy_root(
        &root,
        &legacy,
        &new_exe,
        Platform::Linux
    ));
    let _ = fs::remove_dir_all(&base);
}
