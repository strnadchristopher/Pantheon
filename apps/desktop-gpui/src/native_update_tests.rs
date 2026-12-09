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
    assert!(windows.asset.name.ends_with("win32-x64.zip"));
    let linux = Release::parse(&serde_json::to_vec(&value).unwrap(), Platform::Linux).unwrap();
    assert!(linux.asset.name.ends_with("linux-x64.tar.gz"));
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
    let mut io = windows::Junctions {
        root: &root,
        helper: &helper,
        stage: &stage,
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
    // Explicitly remove junctions before recursive cleanup, preserving both targets.
    fs::remove_dir(root.join("current")).unwrap();
    fs::remove_dir(root.join("previous")).unwrap();
    fs::remove_dir_all(root).unwrap();
}
