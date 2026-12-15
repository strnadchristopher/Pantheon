//! Resolve only the fork's beta ref and build its checked commit in the install store.
use super::{BuildIdentity, Channel, Platform, Release, Result, valid_sha};
use crate::local_runtime::command;
use serde::Deserialize;
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
};

const REF: &str = "refs/heads/beta";
pub(super) const TIP: &str =
    "https://api.github.com/repos/strnadchristopher/Pantheon/git/ref/heads/beta";
const SOURCE: &str = "https://github.com/strnadchristopher/Pantheon.git";

pub(super) fn check(installed: Option<&str>) -> Result<Option<Release>> {
    let client: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .max_redirects(0)
        .build()
        .into();
    let response = client
        .get(TIP)
        .header("User-Agent", "Pantheon-GPUI")
        .header("Cache-Control", "no-cache")
        .call();
    // A minute per desktop can exhaust GitHub's shared anonymous REST quota.
    // Read the same public ref via Git discovery, without fetching a checkout.
    if matches!(response, Err(ureq::Error::StatusCode(403 | 429))) {
        let refs = client
            .get(format!("{SOURCE}/info/refs?service=git-upload-pack"))
            .header("User-Agent", "Pantheon-GPUI")
            .call()
            .map_err(|e| format!("Could not check Pantheon beta refs: {e}"))?
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|_| "Could not read Pantheon beta refs")?;
        return git_offer(&refs, installed);
    }
    let body = response
        .map_err(|e| format!("Could not check the Pantheon beta branch: {e}"))?
        .body_mut()
        .with_config()
        .limit(8192)
        .read_to_vec()
        .map_err(|_| "Could not read the Pantheon beta branch ref")?;
    offer(&body, installed)
}

pub(super) fn offer(body: &[u8], installed: Option<&str>) -> Result<Option<Release>> {
    #[derive(Deserialize)]
    struct Ref {
        #[serde(rename = "ref")]
        name: String,
        object: Object,
    }
    #[derive(Deserialize)]
    struct Object {
        #[serde(rename = "type")]
        kind: String,
        sha: String,
    }
    let tip: Ref = serde_json::from_slice(body).map_err(|_| "Invalid Pantheon beta branch ref")?;
    if tip.name != REF || tip.object.kind != "commit" || !valid_sha(&tip.object.sha) {
        return Err("Invalid Pantheon beta branch commit".into());
    }
    Ok(commit_offer(tip.object.sha, installed))
}

pub(super) fn git_offer(body: &[u8], installed: Option<&str>) -> Result<Option<Release>> {
    // Git v0 pkt-lines include a four-byte hex length (including newline).
    for line in body.split(|&b| b == b'\n') {
        let Some((len, entry)) = line.split_at_checked(4) else {
            continue;
        };
        let Ok(len) = std::str::from_utf8(len) else {
            continue;
        };
        if usize::from_str_radix(len, 16) != Ok(line.len() + 1) {
            continue;
        }
        let Ok(entry) = std::str::from_utf8(entry) else {
            continue;
        };
        if let Some((sha, REF)) = entry.split_once(' ')
            && valid_sha(sha)
        {
            return Ok(commit_offer(sha.into(), installed));
        }
    }
    Err("Invalid Pantheon beta branch advertisement".into())
}

fn commit_offer(commit: String, installed: Option<&str>) -> Option<Release> {
    (installed != Some(commit.as_str())).then(|| Release {
        identity: BuildIdentity {
            build_id: format!("beta-{commit}"),
            commit,
        },
        asset: None,
    })
}

fn tool(program: &str, cwd: &Path) -> Command {
    let mut cmd = command(program);
    cmd.current_dir(cwd).env_clear().stdin(Stdio::null());
    // Keep system tool discovery and the VS developer shell, with no Git, Cargo or
    // compiler overrides inherited from the checkout that launched Pantheon.
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "INCLUDE",
        "LIB",
        "LIBPATH",
        "VCINSTALLDIR",
        "VCToolsInstallDir",
        "WindowsSdkDir",
        "WindowsSDKVersion",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

fn windows_shader_compiler() -> Option<std::path::PathBuf> {
    let kit =
        std::path::PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
    fs::read_dir(kit)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let candidate = entry.path().join("x64/fxc.exe");
            candidate.is_file().then(|| (entry.file_name(), candidate))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, path)| path)
}

fn run(cmd: &mut Command, log: &Path, step: &str) -> Result<()> {
    let log_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| e.to_string())?;
    let stderr = log_file.try_clone().map_err(|e| e.to_string())?;
    let status = cmd
        .stdout(log_file)
        .stderr(stderr)
        .status()
        .map_err(|e| format!("{step}: {e}. See {}", log.display()))?;
    if !status.success() {
        return Err(format!("{step} ({status}). See {}", log.display()));
    }
    Ok(())
}

pub(super) fn build(
    root: &Path,
    platform: Platform,
    stage: &Path,
    unpacked: &Path,
    identity: &BuildIdentity,
    installing: &dyn Fn(),
) -> Result<()> {
    let cache = root.join("beta-cache");
    let source = stage.join("source");
    let home = stage.join("build-home");
    let installed = root.join("current");
    let bootstrap = "Install the current Pantheon GPUI bootstrap before applying a beta update";
    let target = installed.canonicalize().map_err(|_| bootstrap)?;
    let releases = root
        .join("releases")
        .canonicalize()
        .map_err(|_| bootstrap)?;
    if fs::read_link(&installed).is_err() || target.parent() != Some(releases.as_path()) {
        return Err(bootstrap.into());
    }
    // A verified archive install provides the existing launcher and on Windows the
    // junction helper, shortcut and app-local CRT. Never take them from an input URL.
    let current = super::read_identity(&installed).ok_or(bootstrap)?;
    super::verify_tree(platform, &installed, &current)?;
    if current.commit == identity.commit {
        return Err("This Pantheon commit is already installed".into());
    }
    for dir in [&cache, &source, &home] {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let log = cache.join("build.log");
    fs::write(&log, format!("Pantheon beta {}\n", identity.commit)).map_err(|e| e.to_string())?;

    let git = || {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let mut cmd = tool("git", &source);
        cmd.env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("GIT_CONFIG_GLOBAL", null)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "credential.helper=",
                "-c",
                "http.followRedirects=false",
                "-c",
                "http.lowSpeedLimit=1024",
                "-c",
                "http.lowSpeedTime=30",
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.https.allow=always",
                "-c",
            ])
            .arg(format!("core.hooksPath={}", home.join("hooks").display()));
        cmd
    };
    run(
        git().args(["init", "--quiet", "--template="]),
        &log,
        "Install Git and make it available on PATH",
    )?;
    run(
        git().args([
            "fetch",
            "--quiet",
            "--depth=1",
            "--no-tags",
            "--no-recurse-submodules",
            SOURCE,
            REF,
        ]),
        &log,
        "Could not fetch Pantheon beta. Check the internet connection and retry",
    )?;
    let head = git()
        .args(["rev-parse", "--verify", "FETCH_HEAD^{commit}"])
        .output()
        .map_err(|e| e.to_string())?;
    verify_checkout(head.status.success(), &head.stdout, &identity.commit)?;
    run(
        git().args(["checkout", "--quiet", "--detach", &identity.commit]),
        &log,
        "Could not check out beta",
    )?;
    // The source is here; the rest is the local build.
    installing();

    let cargo = || {
        let mut cmd = tool("cargo", &source);
        // Use the installed compiler via rustup, while keeping Cargo config and downloads
        // separate from the user's ordinary workspace.
        if let Some(rustup) = env::var_os("RUSTUP_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .map(|p| std::path::PathBuf::from(p).join(".rustup"))
            })
        {
            cmd.env("RUSTUP_HOME", rustup);
        }
        if platform == Platform::Windows
            && let Some(fxc) = windows_shader_compiler()
        {
            cmd.env("GPUI_FXC_PATH", fxc);
        }
        cmd.env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("CARGO_HOME", cache.join("cargo"))
            .env("CARGO_TARGET_DIR", cache.join("target"))
            .env("CARGO_INCREMENTAL", "0")
            .env("HERMES_FORK_BUILD_ID", &identity.build_id);
        cmd
    };
    run(
        cargo().arg("--version"),
        &log,
        "Install a current stable Rust toolchain with Cargo on PATH",
    )?;
    let recovery = match platform {
        Platform::Windows => {
            "Beta build failed. Check the x64 MSVC build tools and Windows SDK (including fxc.exe), then retry from a Developer PowerShell"
        }
        Platform::Linux => {
            "Beta build failed. Check the Linux GPUI build dependencies and internet connection before retrying"
        }
    };
    run(
        cargo().args([
            "build",
            "--locked",
            "--release",
            "--manifest-path",
            "apps/desktop-gpui/Cargo.toml",
            "--bin",
            "hermes-desktop-gpui",
        ]),
        &log,
        recovery,
    )?;
    fs::copy(
        cache.join("target/release").join(platform.binary()),
        unpacked.join(platform.binary()),
    )
    .map_err(|e| e.to_string())?;
    if platform == Platform::Windows {
        for entry in fs::read_dir(&installed).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let lower = name.to_string_lossy().to_ascii_lowercase();
            if lower == "fork-junction.exe"
                || lower == "shortcut.ps1"
                || (lower.ends_with(".dll")
                    && (lower.starts_with("msvcp")
                        || lower.starts_with("vcruntime")
                        || lower.starts_with("concrt")
                        || lower.starts_with("vccorlib")))
            {
                fs::copy(entry.path(), unpacked.join(name)).map_err(|e| e.to_string())?;
            }
        }
    } else {
        let desktop = source.join("apps/desktop-gpui");
        fs::copy(
            desktop.join("packaging/ai.nous.hermes.gpui.desktop"),
            unpacked.join("ai.nous.hermes.gpui.desktop"),
        )
        .map_err(|e| e.to_string())?;
        fs::copy(
            desktop.join("assets/brand/pantheon-gpui.png"),
            unpacked.join("ai.nous.hermes.gpui.png"),
        )
        .map_err(|e| e.to_string())?;
    }
    let mut stamp = serde_json::to_value(identity).map_err(|e| e.to_string())?;
    stamp["channel"] = serde_json::json!(Channel::Beta);
    fs::write(unpacked.join("fork-build.json"), stamp.to_string()).map_err(|e| e.to_string())
}

pub(super) fn verify_checkout(success: bool, head: &[u8], checked: &str) -> Result<()> {
    if !success
        || !matches!(std::str::from_utf8(head), Ok(head) if head.trim() == checked && valid_sha(checked))
    {
        return Err(
            "The Pantheon beta branch moved since the check. Check again before applying.".into(),
        );
    }
    Ok(())
}
