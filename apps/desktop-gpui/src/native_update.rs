//! Native archive selection and transactional pointers. Electron owns a sibling install.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub const RELEASE_FEED: &str =
    "https://github.com/strnadchristopher/hermes-agent/releases/latest/download/latest.json";
pub const RELEASE_PAGE: &str = "https://github.com/strnadchristopher/hermes-agent/releases/latest";
type Result<T> = std::result::Result<T, String>;
#[cfg(test)]
#[path = "native_update_tests.rs"]
mod tests;
const MAX_ARCHIVE: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuildIdentity {
    pub build_id: String,
    pub commit: String,
}

pub fn valid_build(build: &str, commit: &str) -> bool {
    let Some((date, revision)) = build.split_once('-') else {
        return false;
    };
    if date.len() != 13
        || date.as_bytes()[8] != b'.'
        || !date
            .bytes()
            .enumerate()
            .all(|(i, c)| i == 8 || c.is_ascii_digit())
        || !(7..=40).contains(&revision.len())
        || commit.len() != 40
        || !commit
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        || !commit.starts_with(revision)
    {
        return false;
    }
    let n = |start, end| date[start..end].parse::<u32>().unwrap_or(u32::MAX);
    let (year, month, day) = (n(0, 4), n(4, 6), n(6, 8));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    year > 0 && day > 0 && day <= days && n(9, 11) < 24 && n(11, 13) < 60
}

pub fn newer(candidate: &str, installed: Option<&str>) -> bool {
    installed.is_none_or(|old| candidate != old && candidate.get(..13) >= old.get(..13))
}

#[derive(Clone, Copy, Debug)]
pub enum Platform {
    Windows,
    Linux,
}
impl Platform {
    pub fn key(self) -> &'static str {
        match self {
            Self::Windows => "win32-x64-gpui",
            Self::Linux => "linux-x64-gpui",
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Self::Windows => "win32-x64.zip",
            Self::Linux => "linux-x64.tar.gz",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Clone, Debug)]
pub struct Release {
    pub identity: BuildIdentity,
    pub asset: Asset,
}

impl Release {
    pub fn parse(body: &[u8], platform: Platform) -> Result<Self> {
        #[derive(Deserialize)]
        struct Manifest {
            #[serde(flatten)]
            identity: BuildIdentity,
            assets: BTreeMap<String, serde_json::Value>,
        }
        if body.len() > 65536 {
            return Err("Release manifest too large".into());
        }
        let manifest: Manifest =
            serde_json::from_slice(body).map_err(|_| "Invalid release manifest")?;
        if !valid_build(&manifest.identity.build_id, &manifest.identity.commit) {
            return Err("Invalid release identity".into());
        }
        let asset: Asset = serde_json::from_value(
            manifest
                .assets
                .get(platform.key())
                .cloned()
                .ok_or("No native archive for this platform")?,
        )
        .map_err(|_| "Invalid native archive")?;
        if asset.name
            != format!(
                "Hermes-gpui-{}-{}",
                manifest.identity.build_id,
                platform.suffix()
            )
            || !asset.url.starts_with("https://")
            || asset.sha256.len() != 64
            || !asset
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || asset.size == 0
            || asset.size > MAX_ARCHIVE
        {
            return Err("Invalid native archive".into());
        }
        Ok(Self {
            identity: manifest.identity,
            asset,
        })
    }
}

fn agent(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .into()
}

pub fn check(feed: &str, platform: Platform, installed: Option<&str>) -> Result<Option<Release>> {
    let body = agent(20)
        .get(feed)
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|_| "Could not check native updates")?
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_vec()
        .map_err(|_| "Could not read native update manifest")?;
    let release = Release::parse(&body, platform)?;
    Ok(newer(&release.identity.build_id, installed).then_some(release))
}

pub fn verify_download(mut input: impl Read, mut output: impl Write, asset: &Asset) -> Result<()> {
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0; 65536];
    loop {
        let n = input
            .read(&mut buffer)
            .map_err(|_| "Archive download failed")?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > asset.size {
            return Err("Archive size mismatch".into());
        }
        hash.update(&buffer[..n]);
        output
            .write_all(&buffer[..n])
            .map_err(|_| "Could not save archive")?;
    }
    if size != asset.size || format!("{:x}", hash.finalize()) != asset.sha256 {
        return Err("Archive checksum or size mismatch".into());
    }
    Ok(())
}

pub fn extract_zip(archive: &Path, destination: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if zip.len() > 4096 {
        return Err("Too many archive members".into());
    }
    let mut names = BTreeSet::new();
    let mut total = 0_u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.enclosed_name().ok_or("Unsafe archive path")?;
        // Windows also treats backslashes, colons and trailing dots as path syntax.
        if name
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
            || entry.name().contains(['\\', ':'])
            || name
                .iter()
                .any(|part| part.to_string_lossy().ends_with(['.', ' ']))
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            || !names.insert(name.to_string_lossy().to_lowercase())
        {
            return Err("Unsafe archive member".into());
        }
        total = total.checked_add(entry.size()).ok_or("Archive too large")?;
        if total > MAX_ARCHIVE {
            return Err("Extracted archive too large".into());
        }
        let path = destination.join(name);
        if entry.is_dir() {
            fs::create_dir_all(path).map_err(|e| e.to_string())?;
        } else {
            fs::create_dir_all(path.parent().ok_or("Invalid archive path")?)
                .map_err(|e| e.to_string())?;
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)
                .map_err(|e| e.to_string())?;
            io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Replacing a pointer must be atomic. Refuse ordinary directories before writes.
pub trait Pointers {
    fn read(&mut self, name: &str) -> Result<Option<PathBuf>>;
    fn set(&mut self, name: &str, target: Option<&Path>) -> Result<()>;
}

pub fn activate(
    io: &mut impl Pointers,
    destination: &Path,
    after: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let current = io.read("current")?;
    let previous = io.read("previous")?;
    if current.as_deref() == Some(destination) {
        return after();
    }
    let result = (|| {
        if let Some(current) = &current {
            io.set("previous", Some(current))?;
        }
        io.set("current", Some(destination))?;
        after()
    })();
    if let Err(error) = result {
        // Both restores are attempted even if one fails. Leave all release trees intact.
        let restore_current = io.set("current", current.as_deref());
        let restore_previous = io.set("previous", previous.as_deref());
        if restore_current.is_err() || restore_previous.is_err() {
            return Err(format!(
                "{error}; rollback failed; use the retained previous release"
            ));
        }
        return Err(error);
    }
    Ok(())
}

pub struct PreparedUpdate {
    pub directory: PathBuf,
    stage: PathBuf,
    lock: PathBuf,
    stage_created: bool,
}
impl Drop for PreparedUpdate {
    fn drop(&mut self) {
        if self.stage_created {
            let _ = fs::remove_dir_all(&self.stage);
        }
        let _ = fs::remove_file(&self.lock);
    }
}

pub fn windows_root() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Hermes-Fork/gpui"))
        .ok_or_else(|| "LOCALAPPDATA is unavailable".into())
}

pub fn prepare_windows(root: &Path, release: &Release) -> Result<PreparedUpdate> {
    // Validate again at the filesystem boundary, even for callers constructing Release.
    if !valid_build(&release.identity.build_id, &release.identity.commit)
        || release.asset.name != format!("Hermes-gpui-{}-win32-x64.zip", release.identity.build_id)
    {
        return Err("Invalid Windows native release".into());
    }
    fs::create_dir_all(root.join("releases")).map_err(|e| e.to_string())?;
    let lock = root.join(".update-lock");
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .map_err(|_| "Another native install is in progress (.update-lock)")?;
    let mut prepared = PreparedUpdate {
        directory: root.join("releases").join(&release.identity.build_id),
        stage: root.join(format!(".stage-{}", std::process::id())),
        lock,
        stage_created: false,
    };
    fs::create_dir(&prepared.stage).map_err(|e| e.to_string())?;
    prepared.stage_created = true;
    let archive = prepared.stage.join("download.zip");
    let mut output = fs::File::create(&archive).map_err(|e| e.to_string())?;
    let mut response = agent(600)
        .get(&release.asset.url)
        .call()
        .map_err(|_| "Native archive download failed")?;
    verify_download(response.body_mut().as_reader(), &mut output, &release.asset)?;
    output.sync_all().map_err(|e| e.to_string())?;
    drop(output);
    let unpacked = prepared.stage.join("unpacked");
    fs::create_dir(&unpacked).map_err(|e| e.to_string())?;
    extract_zip(&archive, &unpacked)?;
    verify_tree(&unpacked, &release.identity)?;
    if prepared.directory.exists() {
        return Err("Release directory already exists; use its shortcut or remove the unused release before retrying".into());
    } else {
        fs::rename(&unpacked, &prepared.directory).map_err(|e| e.to_string())?;
    }
    Ok(prepared)
}

fn verify_tree(directory: &Path, expected: &BuildIdentity) -> Result<()> {
    let build: BuildIdentity = serde_json::from_slice(
        &fs::read(directory.join("fork-build.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|_| "Archive build identity missing")?;
    if &build != expected
        || !["hermes-desktop-gpui.exe", "fork-junction.exe"]
            .iter()
            .all(|name| directory.join(name).is_file())
    {
        return Err("Native archive is incomplete or has the wrong build identity".into());
    }
    Ok(())
}

#[cfg(windows)]
pub mod windows {
    use super::*;
    use crate::local_runtime::command;

    pub struct Junctions<'a> {
        pub root: &'a Path,
        pub helper: &'a Path,
        pub stage: &'a Path,
    }
    impl Pointers for Junctions<'_> {
        fn read(&mut self, name: &str) -> Result<Option<PathBuf>> {
            let pointer = self.root.join(name);
            match fs::read_link(&pointer) {
                Ok(target) => {
                    // PowerShell junction creation uses normal Win32 path spelling.
                    let normalized = target.to_str().and_then(|path| path.strip_prefix(r"\\?\"));
                    let target = match normalized {
                        Some(path) if path.starts_with("UNC\\") => {
                            PathBuf::from(format!(r"\\{}", &path[4..]))
                        }
                        Some(path) => PathBuf::from(path),
                        None => target,
                    };
                    Ok(Some(target))
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("Refusing non-junction {}: {e}", pointer.display())),
            }
        }
        fn set(&mut self, name: &str, target: Option<&Path>) -> Result<()> {
            let exists = self.read(name)?.is_some();
            let pointer = self.root.join(name);
            let Some(target) = target else {
                if exists {
                    fs::remove_dir(pointer).map_err(|e| e.to_string())?;
                }
                return Ok(());
            };
            let candidate = self.stage.join(format!("next-{name}"));
            if candidate.exists() {
                fs::remove_dir(&candidate).map_err(|e| e.to_string())?;
            }
            let output = command("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:PANTHEON_LINK -Target $env:PANTHEON_TARGET | Out-Null"])
                .env("PANTHEON_LINK", &candidate).env("PANTHEON_TARGET", target).output().map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err("Could not create native junction".into());
            }
            if exists {
                if !command(self.helper)
                    .args([&candidate, &pointer])
                    .status()
                    .map_err(|e| e.to_string())?
                    .success()
                {
                    return Err("Could not switch native junction".into());
                }
                fs::remove_dir(candidate).map_err(|e| e.to_string())?;
            } else {
                fs::rename(candidate, pointer).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }

    pub fn restart(prepared: &PreparedUpdate) -> Result<()> {
        let root = windows_root()?;
        let helper = prepared.directory.join("fork-junction.exe");
        let mut pointers = Junctions {
            root: &root,
            helper: &helper,
            stage: &prepared.stage,
        };
        activate(&mut pointers, &prepared.directory, || {
            let output = command("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    include_str!("../packaging/shortcut.ps1"),
                ])
                .env("PANTHEON_GPUI_ROOT", &root)
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err("Could not create Pantheon shortcut".into());
            }
            command(root.join("current/hermes-desktop-gpui.exe"))
                .args(std::env::args_os().skip(1))
                .spawn()
                .map_err(|e| format!("Could not restart Pantheon: {e}"))?;
            Ok(())
        })
    }
}
