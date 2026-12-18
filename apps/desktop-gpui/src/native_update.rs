//! Native archive selection and transactional pointers. Electron owns a sibling install.
//!
//! UI-facing API (same on Linux and Windows):
//! * [`check_latest`] -> `Result<Option<Release>>`: is a newer native build published?
//! * [`apply`] -> `Result<PreparedUpdate>`: download, verify size + SHA-256, unpack into
//!   `releases/<buildId>` and switch `current`/`previous` pointers. Any failure leaves the
//!   running install and the previous release untouched.
//! * [`restart`]: launch the new `current` build; if it cannot be spawned the pointers are
//!   rolled back. The caller quits the old process once this returns `Ok`.
//!
//! Layout under the install root (`~/.local/share/pantheon-gpui` on Linux with symlinks,
//! `%LOCALAPPDATA%\Pantheon\gpui` on Windows with junctions):
//! `releases/<buildId>/`, `current -> releases/<buildId>`, `previous -> releases/<older>`.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

pub const RELEASE_FEED: &str =
    "https://github.com/strnadchristopher/Pantheon/releases/latest/download/latest.json";
pub const RELEASE_PAGE: &str = "https://github.com/strnadchristopher/Pantheon/releases/latest";
/// Rolling beta feed: CI rebuilds and republishes it on every push to `beta`.
pub const BETA_FEED: &str =
    "https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/latest.json";
/// Stable follows versioned releases from main. Beta follows the prebuilt `channel-beta` feed,
/// which CI publishes for every push to the beta branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Beta,
    /// Unknown future values fall back to stable.
    #[default]
    #[serde(other)]
    Stable,
}

impl Channel {
    pub const ALL: [Channel; 2] = [Self::Stable, Self::Beta];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
        }
    }
    pub fn feed(self) -> &'static str {
        match self {
            Self::Stable => RELEASE_FEED,
            Self::Beta => BETA_FEED,
        }
    }
}
type Result<T> = std::result::Result<T, String>;
#[path = "native_update_beta.rs"]
mod beta;
#[path = "native_update_lock.rs"]
mod lock;
use lock::UpdateLock;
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

fn valid_sha(commit: &str) -> bool {
    commit.len() == 40
        && commit
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl BuildIdentity {
    fn is_beta(&self) -> bool {
        self.build_id.strip_prefix("beta-") == Some(self.commit.as_str()) && valid_sha(&self.commit)
    }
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
        || !valid_sha(commit)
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

/// How long to wait before the next release check. A failed check (offline at launch, DNS not
/// ready, captive portal) is retried quickly instead of hiding a new release for a full poll.
pub fn next_check_delay(channel: Channel, failed: bool) -> Duration {
    match (channel, failed) {
        (Channel::Stable, false) => Duration::from_secs(10 * 60),
        _ => Duration::from_secs(60),
    }
}

pub fn newer(candidate: &str, installed: Option<&str>) -> bool {
    installed.is_none_or(|old| candidate != old && candidate.get(..13) >= old.get(..13))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// The platform this binary runs on, when native updates support it.
    pub fn current() -> Option<Self> {
        if !cfg!(target_arch = "x86_64") {
            None
        } else if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else {
            None
        }
    }
    pub fn binary(self) -> &'static str {
        match self {
            Self::Windows => "hermes-desktop-gpui.exe",
            Self::Linux => "hermes-desktop-gpui",
        }
    }
    fn required_files(self) -> &'static [&'static str] {
        match self {
            Self::Windows => &["hermes-desktop-gpui.exe", "fork-junction.exe"],
            Self::Linux => &["hermes-desktop-gpui"],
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
    pub asset: Option<Asset>,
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
            || !(asset.url.starts_with("https://") || asset.url.starts_with("http://127.0.0.1:"))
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
            asset: Some(asset),
        })
    }
}

fn agent(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .into()
}

fn fetch_manifest(feed: &str) -> Result<Vec<u8>> {
    agent(20)
        .get(feed)
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|_| "Could not check native updates")?
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_vec()
        .map_err(|_| "Could not read native update manifest".into())
}

pub fn check(feed: &str, platform: Platform, installed: Option<&str>) -> Result<Option<Release>> {
    let release = Release::parse(&fetch_manifest(feed)?, platform)?;
    Ok(newer(&release.identity.build_id, installed).then_some(release))
}

/// The beta feed is the authority: offer its build whenever the installed commit differs.
/// Build ids cannot be compared here, since a source-built beta install has `beta-<sha>`.
pub fn beta_offer(release: Release, installed_commit: Option<&str>) -> Option<Release> {
    (installed_commit != Some(release.identity.commit.as_str())).then_some(release)
}

/// Check the prebuilt beta feed (`HERMES_FORK_BETA_FEED` overrides it) against a commit.
pub fn check_beta_feed(
    feed: &str,
    platform: Platform,
    installed_commit: Option<&str>,
) -> Result<Option<Release>> {
    let release = Release::parse(&fetch_manifest(feed)?, platform)?;
    Ok(beta_offer(release, installed_commit))
}

pub fn beta_feed() -> String {
    std::env::var("HERMES_FORK_BETA_FEED").unwrap_or_else(|_| BETA_FEED.into())
}

/// Read the installed build identity from `fork-build.json` beside the executable,
/// falling back to a runtime `HERMES_FORK_BUILD_ID` override.
/// Reading identity at runtime instead of baking `option_env!("HERMES_FORK_BUILD_ID")`
/// keeps the compiled binary reusable across commits that do not change Rust code.
pub fn read_installed_build_id(
    exe_dir: Option<&Path>,
    env_override: Option<&str>,
) -> Option<String> {
    if let Some(identity) = exe_dir.and_then(read_identity) {
        return Some(identity.build_id);
    }
    env_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub fn read_identity(directory: &Path) -> Option<BuildIdentity> {
    let body = fs::read(directory.join("fork-build.json")).ok()?;
    let identity: BuildIdentity =
        serde_json::from_slice(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body)).ok()?;
    (identity.is_beta() || valid_build(&identity.build_id, &identity.commit)).then_some(identity)
}

fn installed_identity() -> Option<&'static BuildIdentity> {
    static IDENTITY: OnceLock<Option<BuildIdentity>> = OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            read_identity(exe.parent()?)
        })
        .as_ref()
}

/// The commit this app runs. None for development builds, which have no identity file.
pub fn installed_commit() -> Option<String> {
    installed_identity().map(|identity| identity.commit.clone())
}

/// The channel the installed build was published on, from `fork-build.json` beside the
/// executable. Builds from before channels existed, and development builds, are stable.
pub fn read_installed_channel(exe_dir: Option<&Path>) -> Channel {
    #[derive(Deserialize)]
    struct Stamp {
        #[serde(default)]
        channel: Channel,
    }
    exe_dir
        .and_then(|dir| fs::read(dir.join("fork-build.json")).ok())
        .and_then(|body| {
            serde_json::from_slice::<Stamp>(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body))
                .ok()
        })
        .map(|stamp| stamp.channel)
        .unwrap_or_default()
}

/// Cached channel of the running Pantheon GPUI binary. An install follows this channel until
/// Settings says otherwise, so a build installed from the beta installer keeps getting beta.
pub fn installed_channel() -> Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    *CHANNEL.get_or_init(|| {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        read_installed_channel(exe_dir.as_deref())
    })
}

/// Cached build identity of the running Pantheon GPUI binary.
pub fn installed_build_id() -> Option<&'static str> {
    static BUILD_ID: OnceLock<Option<String>> = OnceLock::new();
    BUILD_ID
        .get_or_init(|| {
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(Path::to_path_buf));
            let env_override = std::env::var("HERMES_FORK_BUILD_ID").ok();
            read_installed_build_id(exe_dir.as_deref(), env_override.as_deref())
        })
        .as_deref()
}

/// Check the running build's channel feed (`HERMES_FORK_UPDATE_FEED` overrides Stable) for
/// this platform, relative to the selected install when available.
pub fn check_latest() -> Result<Option<Release>> {
    let platform =
        Platform::current().ok_or("Native updates are not available on this platform")?;
    check_channel(installed_channel(), platform, None)
}

pub fn check_channel(
    channel: Channel,
    platform: Platform,
    fixture_feed: Option<&str>,
) -> Result<Option<Release>> {
    if let Some(feed) = fixture_feed {
        return check(feed, platform, installed_build_id());
    }
    match channel {
        Channel::Beta => {
            let active = read_identity(&root(platform)?.join("current"));
            check_beta_feed(
                &beta_feed(),
                platform,
                active
                    .as_ref()
                    .or_else(|| installed_identity())
                    .map(|build| build.commit.as_str()),
            )
        }
        Channel::Stable => {
            let current = root(platform).ok().map(|root| root.join("current"));
            let installed = stable_baseline(
                current.as_deref(),
                installed_channel(),
                installed_build_id(),
            );
            let feed =
                std::env::var("HERMES_FORK_UPDATE_FEED").unwrap_or_else(|_| channel.feed().into());
            check(&feed, platform, installed.as_deref())
        }
    }
}

fn stable_baseline(
    current: Option<&Path>,
    running_channel: Channel,
    running_build: Option<&str>,
) -> Option<String> {
    if let Some(current) = current
        && let Some(identity) = read_identity(current)
    {
        return (!identity.is_beta() && read_installed_channel(Some(current)) == Channel::Stable)
            .then_some(identity.build_id);
    }
    if running_channel == Channel::Stable {
        return running_build.map(str::to_owned);
    }
    None
}

/// Developer path: offer the beta branch tip as a local source build (no published archive).
pub fn check_beta_source(installed: Option<&str>) -> Result<Option<Release>> {
    beta::check(installed)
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

/// Unpack a verified `.tar.gz`. Only plain files and directories are accepted: links,
/// devices and any path that is not a normal relative component are refused.
pub fn extract_tar_gz(archive: &Path, destination: &Path) -> Result<()> {
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let (mut count, mut total) = (0_usize, 0_u64);
    let mut names = BTreeSet::new();
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        count += 1;
        if count > 4096 {
            return Err("Too many archive members".into());
        }
        let kind = entry.header().entry_type();
        let relative: PathBuf = entry
            .path()
            .map_err(|e| e.to_string())?
            .components()
            .filter(|part| !matches!(part, std::path::Component::CurDir))
            .collect();
        if relative.as_os_str().is_empty() {
            continue; // the "./" root entry
        }
        if relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
            || !(kind.is_file() || kind.is_dir())
            || !names.insert(relative.clone())
        {
            return Err("Unsafe archive member".into());
        }
        let path = destination.join(&relative);
        if kind.is_dir() {
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        total = total.checked_add(entry.size()).ok_or("Archive too large")?;
        if total > MAX_ARCHIVE {
            return Err("Extracted archive too large".into());
        }
        fs::create_dir_all(path.parent().ok_or("Invalid archive path")?)
            .map_err(|e| e.to_string())?;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = entry.header().mode().unwrap_or(0o644);
            let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Replacing a pointer must be atomic. Refuse ordinary directories before writes.
pub trait Pointers {
    fn read(&mut self, name: &str) -> Result<Option<PathBuf>>;
    fn set(&mut self, name: &str, target: Option<&Path>) -> Result<()>;
}

/// Equal paths, or the same directory spelled differently (Windows 8.3 short names such as
/// RUNNER~1, `\\?\` prefixes, a pointer read back in its long form).
fn same_release(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

pub fn activate(
    io: &mut (impl Pointers + ?Sized),
    destination: &Path,
    after: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let current = io.read("current")?;
    let previous = io.read("previous")?;
    if current
        .as_deref()
        .is_some_and(|c| same_release(c, destination))
    {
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

#[derive(Debug)]
pub struct PreparedUpdate {
    pub directory: PathBuf,
    root: PathBuf,
    platform: Platform,
    identity: BuildIdentity,
    stage: PathBuf,
    lock: Option<UpdateLock>,
    stage_created: bool,
    staged: bool,
    current_at_prepare: Option<PathBuf>,
    before: Option<(Option<PathBuf>, Option<PathBuf>)>,
}
impl Drop for PreparedUpdate {
    fn drop(&mut self) {
        if self.stage_created {
            let _ = fs::remove_dir_all(&self.stage);
        }
    }
}

impl PreparedUpdate {
    fn reacquire(&self) -> Result<Option<UpdateLock>> {
        if self.lock.is_some() {
            return Ok(None);
        }
        UpdateLock::acquire(&self.root).map(Some)
    }

    fn publish(&mut self) -> Result<()> {
        if !self.staged {
            return Ok(());
        }
        if self.directory.exists() {
            // Rollback and channel switches can revisit a build. Keep existing trees immutable.
            let serial = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos();
            self.directory
                .set_file_name(format!("{}-{serial}", self.identity.build_id));
        }
        fs::rename(self.stage.join("unpacked"), &self.directory).map_err(|e| e.to_string())?;
        self.staged = false;
        Ok(())
    }
}

pub fn windows_root() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Pantheon/gpui"))
        .ok_or_else(|| "LOCALAPPDATA is unavailable".into())
}

/// Where Windows installs lived before the Pantheon rename. Nothing installs here any more;
/// an existing install keeps running from it until its next update lands in [`windows_root`].
pub fn legacy_windows_root() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Hermes-Fork/gpui"))
        .ok_or_else(|| "LOCALAPPDATA is unavailable".into())
}

/// Finish a move from `legacy` to `root`: once `root` has a usable `current` and this process
/// runs from it, drop the superseded tree. The directory is renamed first, which is atomic and
/// fails untouched while any file in it is in use, so a still-running old build is never
/// half-deleted. Returns true when the legacy tree is gone.
pub fn retire_legacy_root(root: &Path, legacy: &Path, exe: &Path, platform: Platform) -> bool {
    let (Ok(root_real), Ok(exe_real)) = (root.canonicalize(), exe.canonicalize()) else {
        return false;
    };
    let ready =
        exe_real.starts_with(&root_real) && root.join("current").join(platform.binary()).is_file();
    // Only a real directory: a symlink or junction can point anywhere.
    let is_dir = fs::symlink_metadata(legacy).is_ok_and(|meta| meta.is_dir());
    if !ready || !is_dir || legacy.canonicalize().is_ok_and(|l| l == root_real) {
        return false;
    }
    let retired = legacy.with_file_name("gpui.retired");
    if fs::rename(legacy, &retired).is_err() {
        return false;
    }
    let _ = fs::remove_dir_all(&retired);
    true
}

/// Windows startup step: retire `%LOCALAPPDATA%\Hermes-Fork\gpui` once an update has moved this
/// install to `%LOCALAPPDATA%\Pantheon\gpui`. Best effort; a failure only leaves the old tree.
pub fn retire_legacy_windows_root() {
    let Some(platform) = Platform::current() else {
        return;
    };
    if let (Ok(root), Ok(legacy), Ok(exe)) = (
        windows_root(),
        legacy_windows_root(),
        std::env::current_exe(),
    ) {
        retire_legacy_root(&root, &legacy, &exe, platform);
    }
}

/// `$PANTHEON_GPUI_ROOT`, else `$XDG_DATA_HOME/pantheon-gpui`, else `~/.local/share/pantheon-gpui`.
pub fn linux_root() -> Result<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute("PANTHEON_GPUI_ROOT")
        .or_else(|| absolute("XDG_DATA_HOME").map(|p| p.join("pantheon-gpui")))
        .or_else(|| absolute("HOME").map(|p| p.join(".local/share/pantheon-gpui")))
        .ok_or_else(|| "HOME is unavailable".into())
}

pub fn root(platform: Platform) -> Result<PathBuf> {
    match platform {
        Platform::Windows => windows_root(),
        Platform::Linux => linux_root(),
    }
}

/// Set on a relaunch through `current`, so the relaunched process never redirects again.
pub const STALE_LAUNCH_ENV: &str = "PANTHEON_STALE_LAUNCH_REDIRECTED";

/// The `current` executable to start instead when `exe` is an installed release that
/// `current` no longer selects. A taskbar pin or shortcut made from a running window targets
/// `releases\<build>\` directly, so it keeps starting that build after every update, while
/// update checks compare the feed with `current` and report "up to date".
pub fn stale_launch_target(root: &Path, exe: &Path, platform: Platform) -> Option<PathBuf> {
    let running = exe.parent()?.canonicalize().ok()?;
    let releases = root.join("releases").canonicalize().ok()?;
    let current = root.join("current").canonicalize().ok()?;
    if running.parent() != Some(releases.as_path()) || running == current {
        return None;
    }
    let target = root.join("current").join(platform.binary());
    (read_identity(&current).is_some() && target.is_file()).then_some(target)
}

/// Relaunch through `current` when this process is a stale installed release. Returns true
/// when the replacement started and this process should exit without opening a window.
pub fn redirect_stale_launch() -> bool {
    if std::env::var_os(STALE_LAUNCH_ENV).is_some() {
        return false;
    }
    let Some(platform) = Platform::current() else {
        return false;
    };
    let (Ok(root), Ok(exe)) = (root(platform), std::env::current_exe()) else {
        return false;
    };
    let Some(target) = stale_launch_target(&root, &exe, platform) else {
        return false;
    };
    let mut launch = launcher(target.clone());
    launch
        .args(std::env::args_os().skip(1))
        .env(STALE_LAUNCH_ENV, "1");
    if let Some(dir) = target.parent() {
        launch.current_dir(dir);
    }
    match launch.spawn() {
        Ok(_) => true,
        Err(error) => {
            eprintln!(
                "Could not start the current Pantheon release {}: {error}",
                target.display()
            );
            false
        }
    }
}

pub fn prepare(root: &Path, platform: Platform, release: &Release) -> Result<PreparedUpdate> {
    let mut prepared = prepare_staged_with(root, platform, release, |r, p, s, u, release| {
        prepare_payload(r, p, s, u, release, &|_| {})
    })?;
    prepared.publish()?;
    Ok(prepared)
}

fn prepare_staged_with(
    root: &Path,
    platform: Platform,
    release: &Release,
    stage_payload: impl FnOnce(&Path, Platform, &Path, &Path, &Release) -> Result<()>,
) -> Result<PreparedUpdate> {
    // Validate again at the filesystem boundary, even for callers constructing Release.
    match &release.asset {
        Some(asset)
            if valid_build(&release.identity.build_id, &release.identity.commit)
                && asset.name
                    == format!(
                        "Hermes-gpui-{}-{}",
                        release.identity.build_id,
                        platform.suffix()
                    ) => {}
        None if release.identity.is_beta() => {}
        _ => return Err("Invalid native release".into()),
    }
    fs::create_dir_all(root.join("releases")).map_err(|e| e.to_string())?;
    let lock = UpdateLock::acquire(root)?;
    // An installer can select this release after the offer was checked.
    let current = root.join("current");
    if fs::read_link(&current).is_ok()
        && read_identity(&current).as_ref() == Some(&release.identity)
        && platform
            .required_files()
            .iter()
            .all(|name| current.join(name).is_file())
    {
        return Err("This native release is already current.".into());
    }
    let mut prepared = PreparedUpdate {
        directory: root.join("releases").join(&release.identity.build_id),
        root: root.to_path_buf(),
        platform,
        identity: release.identity.clone(),
        stage: root.join(format!(".stage-{:016x}", rand::random::<u64>())),
        lock: Some(lock),
        stage_created: false,
        staged: false,
        current_at_prepare: None,
        before: None,
    };
    fs::create_dir(&prepared.stage).map_err(|e| e.to_string())?;
    prepared.stage_created = true;
    let unpacked = prepared.stage.join("unpacked");
    fs::create_dir(&unpacked).map_err(|e| e.to_string())?;
    stage_payload(root, platform, &prepared.stage, &unpacked, release)?;
    verify_tree(platform, &unpacked, &release.identity)?;
    prepared.staged = true;
    Ok(prepared)
}

/// The real stage a preparation has reached. The Updates bar shows it; checking is a preflight
/// before either, and "restart needed" is the prepared result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    /// Fetching the archive (and verifying its size and SHA-256), or fetching the beta source.
    Downloading = 1,
    /// Unpacking and verifying the archive, or building the beta source.
    Installing = 2,
}

fn prepare_payload(
    root: &Path,
    platform: Platform,
    stage: &Path,
    unpacked: &Path,
    release: &Release,
    phase: &(dyn Fn(Phase) + Sync),
) -> Result<()> {
    match &release.asset {
        Some(asset) => prepare_archive(platform, stage, unpacked, asset, phase),
        None => beta::build(root, platform, stage, unpacked, &release.identity, &|| {
            phase(Phase::Installing)
        }),
    }
}

fn prepare_archive(
    platform: Platform,
    stage: &Path,
    unpacked: &Path,
    asset: &Asset,
    phase: &(dyn Fn(Phase) + Sync),
) -> Result<()> {
    let archive = stage.join("download.archive");
    let mut output = fs::File::create(&archive).map_err(|e| e.to_string())?;
    let mut response = agent(600)
        .get(&asset.url)
        .call()
        .map_err(|_| "Native archive download failed")?;
    verify_download(response.body_mut().as_reader(), &mut output, asset)?;
    output.sync_all().map_err(|e| e.to_string())?;
    drop(output);
    phase(Phase::Installing);
    match platform {
        Platform::Windows => extract_zip(&archive, unpacked),
        Platform::Linux => extract_tar_gz(&archive, unpacked),
    }
}

fn verify_tree(platform: Platform, directory: &Path, expected: &BuildIdentity) -> Result<()> {
    let build: BuildIdentity = serde_json::from_slice(
        &fs::read(directory.join("fork-build.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|_| "Archive build identity missing")?;
    if &build != expected
        || !platform
            .required_files()
            .iter()
            .all(|name| directory.join(name).is_file())
    {
        return Err("Native archive is incomplete or has the wrong build identity".into());
    }
    Ok(())
}

/// Download, verify and install `release` into the default root, switching the pointers.
/// Nothing is launched; call [`restart`] when the app is ready to relaunch.
pub fn apply(release: &Release) -> Result<PreparedUpdate> {
    let platform =
        Platform::current().ok_or("Native updates are not available on this platform")?;
    apply_in(&root(platform)?, platform, release)
}

/// Download and verify a release for the native UI before it is ready to restart.
pub fn prepare_update(release: &Release) -> Result<PreparedUpdate> {
    prepare_update_with(release, &|_| {})
}

/// [`prepare_update`], reporting each real stage as it starts.
pub fn prepare_update_with(
    release: &Release,
    phase: &(dyn Fn(Phase) + Sync),
) -> Result<PreparedUpdate> {
    let platform =
        Platform::current().ok_or("Native updates are not available on this platform")?;
    phase(Phase::Downloading);
    let mut prepared = prepare_staged_with(
        &root(platform)?,
        platform,
        release,
        |r, p, s, u, release| prepare_payload(r, p, s, u, release, phase),
    )?;
    prepared.release_preparation_lock()?;
    Ok(prepared)
}

pub const UPDATE_BUSY: &str = lock::BUSY;
pub const PREPARED_UPDATE_EXPIRED: &str =
    "The native install changed while this update was ready. Check for updates and try again.";

/// Activate the prepared release and launch it when the user requests an update.
pub fn install_and_restart(prepared: &mut PreparedUpdate) -> Result<()> {
    let lock = prepared.reacquire()?;
    prepared.switch(lock.as_ref())?;
    restart_locked(prepared, lock.as_ref())
}

pub fn apply_in(root: &Path, platform: Platform, release: &Release) -> Result<PreparedUpdate> {
    let mut prepared = prepare(root, platform, release)?;
    prepared.switch(None)?;
    Ok(prepared)
}

#[path = "native_update_activation.rs"]
mod activation;

/// Swap `current` and `previous` (manual rollback, and recovery from a failed launch).
pub fn rollback_in(root: &Path, platform: Platform) -> Result<()> {
    let _lock = UpdateLock::acquire(root)?;
    match platform {
        #[cfg(unix)]
        Platform::Linux => {
            if !root.join("previous").join(platform.binary()).is_file() {
                return Err("No previous native executable to roll back to".into());
            }
            swap_pointers(&mut unix::Symlinks { root })
        }
        #[cfg(windows)]
        Platform::Windows => {
            let stage = root.join(format!(".stage-{}", std::process::id()));
            fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
            let current = fs::read_link(root.join("current")).map_err(|e| e.to_string())?;
            let helper = current.join("fork-junction.exe");
            let mut pointers = windows::Junctions {
                root,
                helper: &helper,
                stage: &stage,
                lock: Some(&_lock),
            };
            let result = swap_pointers(&mut pointers);
            let _ = fs::remove_dir_all(stage);
            result
        }
        #[allow(unreachable_patterns)]
        _ => Err("Native updates are not available on this platform".into()),
    }
}

fn swap_pointers(io: &mut impl Pointers) -> Result<()> {
    let (Some(current), Some(previous)) = (io.read("current")?, io.read("previous")?) else {
        return Err("No previous native release to roll back to".into());
    };
    io.set("current", Some(&previous))?;
    if let Err(error) = io.set("previous", Some(&current)) {
        let _ = io.set("current", Some(&current));
        return Err(error);
    }
    Ok(())
}

/// Launch the newly activated build. When it cannot be started the pointers are rolled
/// back so the previous release stays the default. The caller quits afterwards.
pub fn restart(prepared: &PreparedUpdate) -> Result<()> {
    let lock = prepared.reacquire()?;
    restart_locked(prepared, lock.as_ref())
}

fn restart_locked(prepared: &PreparedUpdate, reacquired: Option<&UpdateLock>) -> Result<()> {
    let root = &prepared.root;
    let platform = prepared.platform;
    if prepared.before.is_none() || !same_release(&root.join("current"), &prepared.directory) {
        return Err("The update is not the active release".into());
    }
    let mut launch = launcher(root.join("current").join(platform.binary()));
    launch.args(std::env::args_os().skip(1));
    if let Err(error) = launch.spawn() {
        return match prepared.restore(reacquired) {
            Ok(()) => Err(format!(
                "Could not restart Pantheon: {error}. Restored the previous install."
            )),
            Err(rollback) => Err(format!(
                "Could not restart Pantheon: {error}; rollback failed: {rollback}"
            )),
        };
    }
    #[cfg(unix)]
    prune_releases(root);
    Ok(())
}

#[cfg(windows)]
fn launcher(program: PathBuf) -> std::process::Command {
    crate::local_runtime::command(program)
}
#[cfg(not(windows))]
fn launcher(program: PathBuf) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(program);
    // Outlive this process, and do not inherit the parent's terminal streams.
    command
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

/// Linux keeps `current`, `previous` and the release being switched in; older trees go.
#[cfg(unix)]
fn prune_releases(root: &Path) {
    // Older installs may use relative symlinks. Compare resolved targets,
    // and never prune when either rollback pointer cannot be resolved.
    let mut keep = BTreeSet::new();
    for name in ["current", "previous"] {
        let Ok(target) = root.join(name).canonicalize() else {
            return;
        };
        keep.insert(target);
    }
    let Ok(entries) = fs::read_dir(root.join("releases")) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .path()
            .canonicalize()
            .is_ok_and(|p| !keep.contains(&p))
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(unix)]
pub mod unix {
    use super::*;

    /// `current`/`previous` as symlinks, replaced with an atomic rename.
    pub struct Symlinks<'a> {
        pub root: &'a Path,
    }
    impl Pointers for Symlinks<'_> {
        fn read(&mut self, name: &str) -> Result<Option<PathBuf>> {
            let pointer = self.root.join(name);
            match fs::symlink_metadata(&pointer) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    fs::read_link(&pointer).map(Some).map_err(|e| e.to_string())
                }
                Ok(_) => Err(format!("Refusing non-symlink {}", pointer.display())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }
        fn set(&mut self, name: &str, target: Option<&Path>) -> Result<()> {
            let exists = self.read(name)?.is_some();
            let pointer = self.root.join(name);
            let Some(target) = target else {
                if exists {
                    fs::remove_file(pointer).map_err(|e| e.to_string())?;
                }
                return Ok(());
            };
            let candidate = self
                .root
                .join(format!(".next-{name}-{}", std::process::id()));
            let _ = fs::remove_file(&candidate);
            std::os::unix::fs::symlink(target, &candidate).map_err(|e| e.to_string())?;
            fs::rename(&candidate, pointer).map_err(|e| {
                let _ = fs::remove_file(&candidate);
                e.to_string()
            })
        }
    }
}

#[cfg(windows)]
pub mod windows {
    use super::*;
    use crate::local_runtime::command;
    use std::process::{Command, Stdio};

    pub(super) fn junction_command(helper: &Path, lock: &UpdateLock) -> Result<Command> {
        let mut child = command(helper);
        // Keep the exclusive file open if the updater exits during a pointer write.
        child.stdin(Stdio::from(lock.try_clone_file().map_err(|error| {
            format!("Could not retain the native update lock for junction switch: {error}")
        })?));
        Ok(child)
    }

    pub struct Junctions<'a> {
        pub root: &'a Path,
        pub helper: &'a Path,
        pub stage: &'a Path,
        pub(super) lock: Option<&'a UpdateLock>,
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
            let lock = self.lock.ok_or("Missing native update lock")?;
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
                if !junction_command(self.helper, lock)?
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

    /// The `after` step of the Windows switch: (re)create the Start menu shortcut.
    pub fn refresh_shortcut(root: &Path) -> impl FnOnce() -> Result<()> + '_ {
        move || {
            let output = command("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    include_str!("../packaging/shortcut.ps1"),
                ])
                .env("PANTHEON_GPUI_ROOT", root)
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err("Could not create Pantheon shortcut".into());
            }
            Ok(())
        }
    }
}
