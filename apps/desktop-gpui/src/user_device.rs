//! "Control this computer": the four `device.*` requests a gateway on ANOTHER machine sends so its
//! agent can act on the computer this app runs on (`gateway/user_device_bridge.py`).
//!
//! Off until the user turns it on, separately for each gateway. This module is the authority: only
//! it mints a grant, and `device.exec` refuses any grant it did not mint for that chat. The
//! gateway's own command approvals still apply on top. [`UserDevice::stop`] drops every grant, ends
//! everything started here (on Windows that includes the background desktop driver) and turns the
//! setting off.
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

const FILE: &str = "user-device.json";
const GRANT_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const OUTPUT_CAP: usize = 1024 * 1024;
/// A background job inherits the output pipe, so its end is not waited for past this.
const DRAIN: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(10);
/// One environment value holds at most 32,767 UTF-16 units on Windows.
const SCRIPT_CHUNK: usize = 30_000;

const REFUSED: i64 = 4403;
const NOT_THIS: i64 = 4404;
const CANNOT_RUN: i64 = 4500;

/// The shortcut that stops computer control from anywhere on the desktop.
pub const STOP_KEYS: &str = "Ctrl+Alt+Esc";

pub type Answer = Result<Value, (i64, String)>;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    device_id: String,
    /// The gateways allowed to act here, by address.
    gateways: BTreeSet<String>,
}

struct Grant {
    gateway: String,
    session: String,
    expires: Instant,
}

struct Running {
    gateway: String,
    session: String,
    tree: Arc<Tree>,
}

#[derive(Default)]
struct State {
    saved: Saved,
    grants: HashMap<String, Grant>,
    running: HashMap<String, Running>,
    /// Finished commands whose background children may live on; ended by a stop.
    #[cfg(windows)]
    left: Vec<(String, Arc<Tree>)>,
}

/// What this computer has, looked up once.
#[derive(Clone, Debug)]
pub struct Facts {
    shell: Option<PathBuf>,
    driver: Option<PathBuf>,
    home: PathBuf,
}

impl Facts {
    pub fn detect() -> Self {
        Self {
            shell: find_shell(),
            driver: find_driver(),
            home: home(),
        }
    }

    /// What is missing before the desktop can be controlled, in the user's words.
    pub fn missing(&self) -> Option<&'static str> {
        match (&self.shell, &self.driver) {
            (None, None) => Some("Needs Git for Windows and cua-driver on this computer."),
            (None, _) => Some("Needs Git for Windows on this computer."),
            (_, None) => {
                Some("Needs cua-driver on this computer. Commands and files work without it.")
            }
            _ => None,
        }
    }
}

pub struct UserDevice {
    facts: Facts,
    file: Option<PathBuf>,
    state: Mutex<State>,
}

impl UserDevice {
    pub fn new(state_dir: Option<&Path>, facts: Facts) -> Self {
        let file = state_dir.map(|dir| dir.join(FILE));
        let mut saved: Saved = file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if saved.device_id.len() < 8 {
            saved = Saved {
                device_id: token(18),
                gateways: BTreeSet::new(),
            };
        }
        Self {
            facts,
            file,
            state: Mutex::new(State {
                saved,
                ..State::default()
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|held| held.into_inner())
    }

    pub fn facts(&self) -> &Facts {
        &self.facts
    }

    pub fn allowed(&self, gateway: &str) -> bool {
        self.state().saved.gateways.contains(gateway)
    }

    /// Turn control on for *gateway*. Nothing is allowed unless the choice could be saved.
    pub fn allow(&self, gateway: &str) -> Result<(), String> {
        let mut state = self.state();
        state.saved.gateways.insert(gateway.to_owned());
        if let Err(reason) = self.save(&state.saved) {
            state.saved.gateways.remove(gateway);
            return Err(reason);
        }
        Ok(())
    }

    /// Turn control off for *gateway* and end everything it started. The stop takes effect even
    /// when the choice cannot be saved; the error then says it may come back on after a restart.
    pub fn stop(&self, gateway: &str) -> Result<(), String> {
        let mut state = self.state();
        state.saved.gateways.remove(gateway);
        state.grants.retain(|_, grant| grant.gateway != gateway);
        for running in state.running.values().filter(|run| run.gateway == gateway) {
            running.tree.stop(CANCELLED);
        }
        #[cfg(windows)]
        state.left.retain(|(owner, tree)| {
            if owner == gateway {
                tree.stop(CANCELLED);
            }
            owner != gateway
        });
        self.save(&state.saved)
    }

    /// [`stop`](Self::stop) for every gateway: what the shortcut does.
    pub fn stop_all(&self) -> Result<(), String> {
        let gateways = self.state().saved.gateways.clone();
        gateways
            .iter()
            .map(|gateway| self.stop(gateway))
            .fold(Ok(()), Result::and)
    }

    pub fn any_allowed(&self) -> bool {
        !self.state().saved.gateways.is_empty()
    }

    fn save(&self, saved: &Saved) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let temporary = file.with_extension("json.tmp");
            std::fs::write(&temporary, serde_json::to_vec_pretty(saved)?)?;
            std::fs::rename(&temporary, file)
        };
        write().map_err(|error| format!("Couldn't save the setting: {error}"))
    }

    /// The `device` of `client.capabilities` for *gateway*.
    pub fn declaration(&self, gateway: &str) -> Value {
        let (id, on) = {
            let state = self.state();
            (
                state.saved.device_id.clone(),
                state.saved.gateways.contains(gateway),
            )
        };
        if !on {
            return json!({"device_id": id, "mode": "off"});
        }
        let shell = self.facts.shell.as_ref();
        let text = |value: String| value.chars().take(512).collect::<String>();
        json!({
            "device_id": id,
            "mode": "always",
            "os": match std::env::consts::OS { "windows" => "windows", "macos" => "macos", _ => "linux" },
            "os_version": text(os_version()),
            "arch": std::env::consts::ARCH,
            "hostname": text(hostname()),
            "username": text(variable(&["USERNAME", "USER"])),
            "home": text(self.facts.home.to_string_lossy().into_owned()),
            "shell": text(shell.map_or_else(|| "bash (not installed)".into(), |path| path.to_string_lossy().into_owned())),
            "shell_available": shell.is_some(),
            "cwd": text(shell_path(&self.facts.home.to_string_lossy())),
            "temp_dir": text(shell_path(&std::env::temp_dir().to_string_lossy())),
            "computer_use": shell.is_some() && self.facts.driver.is_some(),
            "app_version": env!("CARGO_PKG_VERSION"),
        })
    }

    /// Answer one `device.*` request from *gateway*. `device.exec` blocks until its command ends.
    pub fn answer(&self, gateway: &str, method: &str, params: &Value) -> Answer {
        let text = |name: &str| params[name].as_str().unwrap_or_default();
        let session = text("session_id");
        if text("device_id") != self.state().saved.device_id {
            return Err((NOT_THIS, "This window is a different device.".into()));
        }
        match method {
            "device.authorize" => Ok(self.authorize(gateway, session)),
            "device.exec" => self.exec(gateway, session, params),
            "device.cancel" => {
                let state = self.state();
                let run = state
                    .running
                    .get(text("exec_id"))
                    .filter(|run| run.gateway == gateway && run.session == session);
                if let Some(run) = run {
                    run.tree.stop(CANCELLED);
                }
                Ok(json!({"cancelled": run.is_some()}))
            }
            "device.release" => {
                let mut state = self.state();
                let mine = state
                    .grants
                    .get(text("grant"))
                    .is_some_and(|grant| grant.gateway == gateway && grant.session == session);
                if mine {
                    state.grants.remove(text("grant"));
                }
                Ok(json!({"released": mine}))
            }
            _ => Err((-32601, "unsupported_client_request".into())),
        }
    }

    fn authorize(&self, gateway: &str, session: &str) -> Value {
        let mut state = self.state();
        if !state.saved.gateways.contains(gateway) || session.is_empty() {
            return json!({"denied": true, "reason": "off"});
        }
        let grant = token(24);
        let now = Instant::now();
        state.grants.retain(|_, grant| grant.expires > now);
        state.grants.insert(
            grant.clone(),
            Grant {
                gateway: gateway.to_owned(),
                session: session.to_owned(),
                expires: now + GRANT_TTL,
            },
        );
        json!({"grant": grant, "scope": "session", "expires_in_s": GRANT_TTL.as_secs()})
    }

    fn exec(&self, gateway: &str, session: &str, params: &Value) -> Answer {
        let refuse = |message: &str| Err((REFUSED, message.to_owned()));
        let id = params["exec_id"].as_str().unwrap_or_default();
        let Some(shell) = &self.facts.shell else {
            return Err((
                CANNOT_RUN,
                "Git for Windows is needed to run commands on this computer. Install it, then restart Pantheon.".into(),
            ));
        };
        let command = script(
            params["command"].as_str().unwrap_or_default(),
            params["cwd"].as_str(),
        );
        let login = params["login"] == true;
        let (mut child, tree) = {
            // Held across the spawn, so a stop either prevents this command or ends it.
            let mut state = self.state();
            if !state.saved.gateways.contains(gateway) {
                return refuse("Control of this computer is turned off.");
            }
            let granted = params["grant"]
                .as_str()
                .and_then(|grant| state.grants.get(grant));
            match granted {
                None => return refuse("Unknown grant: the user has not allowed this action."),
                Some(grant) if grant.expires <= Instant::now() => {
                    return refuse("The grant has expired.");
                }
                Some(grant) if grant.gateway != gateway || grant.session != session => {
                    return refuse("The grant belongs to another chat.");
                }
                Some(_) => {}
            }
            if id.is_empty() || state.running.contains_key(id) {
                return refuse("A command with this exec id is already running.");
            }
            let spawned = self.shell_command(shell, &command, login);
            let (child, tree) = match Tree::spawn(spawned) {
                Ok(started) => started,
                Err(error) => {
                    return Ok(
                        json!({"output": error.to_string(), "exit_code": 127, "truncated": false}),
                    );
                }
            };
            let tree = Arc::new(tree);
            state.running.insert(
                id.to_owned(),
                Running {
                    gateway: gateway.to_owned(),
                    session: session.to_owned(),
                    tree: tree.clone(),
                },
            );
            (child, tree)
        };
        let limit =
            Duration::from_secs(params["timeout_s"].as_u64().unwrap_or(180).clamp(1, 86_400));
        let stdin = params["stdin"].as_str().unwrap_or_default().to_owned();
        let result = finish(&mut child, &tree, stdin, limit);
        let mut state = self.state();
        state.running.remove(id);
        #[cfg(windows)]
        {
            state.left.retain(|(_, tree)| tree.alive());
            if tree.alive() {
                // A stop that landed while this command was ending has already gone past `left`.
                if state.saved.gateways.contains(gateway) {
                    state.left.push((gateway.to_owned(), tree));
                } else {
                    tree.stop(CANCELLED);
                }
            }
        }
        drop(state);
        Ok(result)
    }

    fn shell_command(&self, shell: &Path, script: &str, login: bool) -> Command {
        let mut command = Command::new(shell);
        command.env_clear();
        command.envs(std::env::vars_os().filter(|(name, _)| !private(&name.to_string_lossy())));
        command.env("CUA_DRIVER_RS_TELEMETRY_ENABLED", "0");
        if let Some(dir) = self
            .facts
            .driver
            .as_ref()
            .and_then(|driver| driver.parent())
        {
            // The driver found here, not another copy on PATH.
            let rest = std::env::var_os("PATH").unwrap_or_default();
            let dirs = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&rest));
            if let Ok(path) = std::env::join_paths(dirs) {
                command.env("PATH", path);
            }
        }
        if cfg!(windows) {
            // Git Bash would otherwise rewrite `/flag` arguments into paths.
            command.env("MSYS_NO_PATHCONV", "1");
            command.env("MSYS2_ARG_CONV_EXCL", "*");
        }
        // The script travels in the environment: Windows has one command-line string, and Git Bash
        // takes it apart by its own quoting and globbing rules.
        let mut names = Vec::new();
        let chars: Vec<char> = script.chars().collect();
        for (index, chunk) in chars.chunks(SCRIPT_CHUNK / 2).enumerate() {
            let name = format!("PANTHEON_DEVICE_SCRIPT_{index}");
            command.env(&name, chunk.iter().collect::<String>());
            names.push(name);
        }
        let joined: String = names.iter().map(|name| format!("${{{name}}}")).collect();
        let boot = format!(
            "_pantheon=\"{joined}\"; unset {}; eval \"$_pantheon\"",
            names.join(" ")
        );
        command
            .arg(if login { "-lc" } else { "-c" })
            .arg(boot)
            .current_dir(&self.facts.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

fn token(bytes: usize) -> String {
    use rand::RngCore as _;
    let mut raw = vec![0; bytes];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// A missing directory fails the command instead of running it somewhere else.
fn script(command: &str, cwd: Option<&str>) -> String {
    match cwd.filter(|cwd| !cwd.is_empty()) {
        Some(cwd) => format!("cd -- {} || exit 126\n{command}", quote(cwd)),
        None => command.to_owned(),
    }
}

/// Never hand the agent this app's own secrets or launch settings.
fn private(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"]
        .iter()
        .any(|part| name.contains(part))
        || name.ends_with("_KEY")
        || name.starts_with("HERMES_")
        || name.starts_with("PANTHEON_")
}

/// `C:\Users\me` as Git Bash writes it, `/c/Users/me`; any other path unchanged.
fn shell_path(native: &str) -> String {
    let bytes = native.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return native.to_owned();
    }
    let rest = native[2..].replace('\\', "/");
    let rest = rest.trim_matches('/');
    let drive = native[..1].to_ascii_lowercase();
    if rest.is_empty() {
        format!("/{drive}")
    } else {
        format!("/{drive}/{rest}")
    }
}

// ── Running one command ─────────────────────────────────────────────────────────────────────────

const TIMED_OUT: u8 = 1;
const CANCELLED: u8 = 2;

/// Keeps the last [`OUTPUT_CAP`] bytes.
#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
    truncated: bool,
    closed: bool,
}

impl Tail {
    fn push(&mut self, chunk: &[u8]) {
        if self.closed {
            return;
        }
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > 2 * OUTPUT_CAP {
            self.trim();
        }
    }

    fn trim(&mut self) {
        if self.bytes.len() <= OUTPUT_CAP {
            return;
        }
        let mut cut = self.bytes.len() - OUTPUT_CAP;
        while cut < self.bytes.len() && self.bytes[cut] & 0xc0 == 0x80 {
            cut += 1; // never start inside a character
        }
        self.bytes.drain(..cut);
        self.truncated = true;
    }
}

fn finish(child: &mut Child, tree: &Tree, stdin: String, limit: Duration) -> Value {
    let tail = Arc::new(Mutex::new(Tail::default()));
    let lock = |tail: &Arc<Mutex<Tail>>| -> Tail {
        let mut held = tail.lock().unwrap_or_else(|held| held.into_inner());
        held.trim();
        let done = std::mem::take(&mut *held);
        held.closed = true; // a background job's later output is drained and dropped
        done
    };
    let mut readers = Vec::new();
    let pipes = [
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    ];
    for mut pipe in pipes.into_iter().flatten() {
        let tail = tail.clone();
        readers.push(std::thread::spawn(move || {
            let mut chunk = [0; 16 * 1024];
            while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                tail.lock()
                    .unwrap_or_else(|held| held.into_inner())
                    .push(&chunk[..read]);
            }
        }));
    }
    if let Some(mut pipe) = child.stdin.take() {
        // A script that never reads its input closes the pipe early; that is not an error.
        std::thread::spawn(move || pipe.write_all(stdin.as_bytes()));
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(1),
            Ok(None) => {}
            Err(_) => break 1,
        }
        if started.elapsed() >= limit {
            tree.stop(TIMED_OUT);
        }
        std::thread::sleep(POLL);
    };
    let ended = Instant::now();
    while ended.elapsed() < DRAIN && readers.iter().any(|reader| !reader.is_finished()) {
        std::thread::sleep(POLL);
    }
    let done = lock(&tail);
    let (code, note) = match tree.why.load(Ordering::SeqCst) {
        TIMED_OUT => (
            124,
            format!("\n[Command timed out after {}s]", limit.as_secs()),
        ),
        CANCELLED => (130, "\n[Command cancelled]".to_owned()),
        _ => (status, String::new()),
    };
    json!({
        "output": format!("{}{note}", String::from_utf8_lossy(&done.bytes)),
        "exit_code": code,
        "truncated": done.truncated,
    })
}

/// A command and everything it started.
struct Tree {
    why: AtomicU8,
    #[cfg(unix)]
    group: i32,
    #[cfg(windows)]
    job: win::Job,
}

impl Tree {
    #[cfg(unix)]
    fn spawn(mut command: Command) -> std::io::Result<(Child, Self)> {
        use std::os::unix::process::CommandExt as _;
        let child = command.process_group(0).spawn()?;
        let group = child.id() as i32;
        Ok((
            child,
            Self {
                why: AtomicU8::new(0),
                group,
            },
        ))
    }

    #[cfg(windows)]
    fn spawn(command: Command) -> std::io::Result<(Child, Self)> {
        let (child, job) = win::spawn_in_job(command)?;
        Ok((
            child,
            Self {
                why: AtomicU8::new(0),
                job,
            },
        ))
    }

    /// End the whole tree; the first reason is the one reported.
    fn stop(&self, why: u8) {
        let _ = self
            .why
            .compare_exchange(0, why, Ordering::SeqCst, Ordering::SeqCst);
        #[cfg(unix)]
        // SAFETY: signals the process group this module created for the command.
        unsafe {
            libc::kill(-self.group, libc::SIGKILL);
        }
        #[cfg(windows)]
        self.job.terminate();
    }

    #[cfg(windows)]
    fn alive(&self) -> bool {
        self.job.active() > 0
    }
}

// ── This computer ───────────────────────────────────────────────────────────────────────────────

fn variable(names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default()
}

fn home() -> PathBuf {
    let native = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(native).map_or_else(std::env::temp_dir, PathBuf::from)
}

fn hostname() -> String {
    let named = variable(&["COMPUTERNAME", "HOSTNAME"]);
    if named.is_empty() {
        std::fs::read_to_string("/etc/hostname")
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        named
    }
}

fn os_version() -> String {
    #[cfg(windows)]
    return win::version();
    #[cfg(not(windows))]
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            let line = text
                .lines()
                .find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
            Some(line.trim_matches(['"', '\'']).to_owned())
        })
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

/// Where Hermes keeps the tools it installs for this user.
fn tool_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![home().join(".hermes").join("tools")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.insert(0, PathBuf::from(local).join("hermes").join("tools"));
    }
    dirs
}

/// The installs of *prefix* under *root*, newest first (`git-2.10` is newer than `git-2.9`).
fn installs(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut found: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let version = name.strip_prefix(prefix)?;
            let numbers = version
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|part| part.parse().ok())
                .collect();
            Some((numbers, entry.path()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, path)| path).collect()
}

fn find_driver() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "cua-driver.exe"
    } else {
        "cua-driver"
    };
    let bundle = Path::new("CuaDriver.app/Contents/MacOS/cua-driver");
    tool_dirs()
        .iter()
        .flat_map(|root| installs(root, "cua-driver-"))
        .flat_map(|dir| [dir.join(bundle), dir.join(name)])
        .find(|file| file.is_file())
        .or_else(|| on_path(name))
}

#[cfg(not(windows))]
fn find_shell() -> Option<PathBuf> {
    ["/bin/bash", "/usr/bin/bash"]
        .map(PathBuf::from)
        .into_iter()
        .find(|file| file.is_file())
        .or_else(|| on_path("bash"))
}

/// Git Bash beside an installed Git. A bare `bash.exe` on PATH is WSL's, never taken.
#[cfg(windows)]
fn find_shell() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = tool_dirs()
        .iter()
        .flat_map(|root| installs(root, "git-"))
        .collect();
    for (name, below) in [
        ("LOCALAPPDATA", r"hermes\git"),
        ("ProgramFiles", "Git"),
        ("ProgramFiles(x86)", "Git"),
        ("LOCALAPPDATA", r"Programs\Git"),
    ] {
        roots.extend(std::env::var_os(name).map(|dir| PathBuf::from(dir).join(below)));
    }
    let beside = on_path("git.exe");
    roots.extend(
        beside
            .as_deref()
            .and_then(|git| git.parent()?.parent())
            .map(Path::to_path_buf),
    );
    roots
        .into_iter()
        .map(|root| root.join("bin").join("bash.exe"))
        .find(|file| file.is_file())
}

/// Calls *pressed* each time [`STOP_KEYS`] is pressed anywhere on the desktop, until dropped.
#[cfg(windows)]
pub use win::StopKey;

#[cfg(windows)]
mod win {
    use std::{
        ffi::c_void,
        io::{Error, Result},
        os::windows::{io::AsRawHandle as _, process::CommandExt as _},
        process::{Child, Command},
        ptr::null_mut,
        sync::mpsc,
    };

    type Handle = *mut c_void;

    const CREATE_SUSPENDED: u32 = 0x4;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_QUIT: u32 = 0x0012;
    const MOD_ALT: u32 = 0x1;
    const MOD_CONTROL: u32 = 0x2;
    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_ESCAPE: u32 = 0x1b;

    #[repr(C)]
    #[derive(Default)]
    struct Accounting {
        times: [i64; 4],
        page_faults: u32,
        total: u32,
        active: u32,
        terminated: u32,
    }

    #[repr(C)]
    struct Message {
        window: Handle,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: [i32; 2],
    }

    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        pack: [u16; 128],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, code: u32) -> i32;
        fn QueryInformationJobObject(
            job: Handle,
            class: i32,
            info: *mut c_void,
            size: u32,
            used: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: Handle) -> i32;
        fn RtlGetVersion(version: *mut Version) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterHotKey(window: Handle, id: i32, modifiers: u32, key: u32) -> i32;
        fn UnregisterHotKey(window: Handle, id: i32) -> i32;
        fn GetMessageW(message: *mut Message, window: Handle, first: u32, last: u32) -> i32;
        fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    }

    /// A job without kill-on-close: the driver may outlive the command that started it, and ends
    /// by `terminate` (a stop) or by its own watchdog.
    pub struct Job(Handle);

    // SAFETY: a job handle is a kernel object reference usable from any thread.
    unsafe impl Send for Job {}
    // SAFETY: as above; every call made with it is thread-safe.
    unsafe impl Sync for Job {}

    impl Job {
        pub fn terminate(&self) {
            // SAFETY: the handle is open for as long as `self` lives.
            unsafe { TerminateJobObject(self.0, 1) };
        }

        pub fn active(&self) -> u32 {
            let mut info = Accounting::default();
            let size = size_of::<Accounting>() as u32;
            // SAFETY: `info` is JOBOBJECT_BASIC_ACCOUNTING_INFORMATION (class 1), of the size given.
            unsafe {
                QueryInformationJobObject(self.0, 1, (&raw mut info).cast(), size, null_mut())
            };
            info.active
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closed once, here.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Start suspended and join the job before the first instruction, so no child escapes it.
    pub fn spawn_in_job(mut command: Command) -> Result<(Child, Job)> {
        // SAFETY: an unnamed job with default security.
        let raw = unsafe { CreateJobObjectW(null_mut(), null_mut()) };
        if raw.is_null() {
            return Err(Error::last_os_error());
        }
        let job = Job(raw);
        let mut child = command
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        let process = child.as_raw_handle();
        // SAFETY: both handles are open; the process is ours and still suspended.
        let joined = unsafe { AssignProcessToJobObject(job.0, process) } != 0;
        let error = Error::last_os_error();
        // SAFETY: as above.
        if !joined || unsafe { NtResumeProcess(process) } < 0 {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((child, job))
    }

    pub fn version() -> String {
        // SAFETY: all-zero is a valid `Version`; RtlGetVersion fills the size it is told.
        let mut version: Version = unsafe { std::mem::zeroed() };
        version.size = size_of::<Version>() as u32;
        // SAFETY: as above.
        unsafe { RtlGetVersion(&raw mut version) };
        let name = if version.build >= 22_000 {
            11
        } else {
            version.major
        };
        format!(
            "Windows {name} (build {}.{}.{})",
            version.major, version.minor, version.build
        )
    }

    pub struct StopKey {
        thread: u32,
    }

    impl StopKey {
        /// Fails when another program already holds the shortcut.
        pub fn register(pressed: impl Fn() + Send + 'static) -> Result<Self> {
            let (ready, registered) = mpsc::channel();
            std::thread::Builder::new()
                .name("pantheon-stop-key".into())
                .spawn(move || {
                    let keys = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
                    // SAFETY: a thread-wide hotkey (no window), read by this thread's loop below.
                    if unsafe { RegisterHotKey(null_mut(), 1, keys, VK_ESCAPE) } == 0 {
                        let _ = ready.send(Err(Error::last_os_error()));
                        return;
                    }
                    // SAFETY: no preconditions.
                    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
                    // SAFETY: all-zero is a valid `Message`.
                    let mut message: Message = unsafe { std::mem::zeroed() };
                    // SAFETY: `message` outlives each call. 0 is WM_QUIT, -1 an error.
                    while unsafe { GetMessageW(&raw mut message, null_mut(), 0, 0) } > 0 {
                        if message.message == WM_HOTKEY {
                            pressed();
                        }
                    }
                    // SAFETY: registered above by this thread.
                    unsafe { UnregisterHotKey(null_mut(), 1) };
                })?;
            let thread = registered
                .recv()
                .map_err(|_| Error::other("the shortcut thread ended"))??;
            Ok(Self { thread })
        }
    }

    impl Drop for StopKey {
        fn drop(&mut self) {
            // SAFETY: posts to a thread id; a thread already gone makes it fail harmlessly.
            unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: &str = "https://noah.example";

    fn device() -> UserDevice {
        UserDevice::new(None, Facts::detect())
    }

    fn ask(device: &UserDevice, method: &str, session: &str, extra: Value) -> Answer {
        let mut params =
            json!({"device_id": device.state().saved.device_id, "session_id": session});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        device.answer(HERE, method, &params)
    }

    fn grant(device: &UserDevice, session: &str) -> String {
        let answer = ask(device, "device.authorize", session, json!({})).unwrap();
        answer["grant"].as_str().unwrap().to_owned()
    }

    fn run(device: &UserDevice, grant: &str, extra: Value) -> Value {
        let mut params = json!({"grant": grant, "exec_id": token(6)});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        ask(device, "device.exec", "chat", params).unwrap()
    }

    #[test]
    fn off_until_allowed_and_a_grant_serves_only_its_chat() {
        let device = device();
        assert_eq!(device.declaration(HERE)["mode"], "off");
        assert_eq!(
            ask(&device, "device.authorize", "chat", json!({})).unwrap()["denied"],
            true
        );
        device.allow(HERE).unwrap();
        assert_eq!(device.declaration(HERE)["mode"], "always");
        assert_eq!(device.declaration("https://other.example")["mode"], "off");
        let grant = grant(&device, "chat");
        let exec = json!({"grant": grant, "exec_id": "1", "command": "true"});
        assert_eq!(
            ask(&device, "device.exec", "other", exec.clone())
                .unwrap_err()
                .0,
            REFUSED
        );
        assert_eq!(
            ask(&device, "device.exec", "chat", exec.clone()).unwrap()["exit_code"],
            0
        );
        device.stop(HERE).unwrap();
        assert_eq!(
            ask(&device, "device.exec", "chat", exec.clone())
                .unwrap_err()
                .0,
            REFUSED
        );
        device.allow(HERE).unwrap(); // on again never revives an old grant
        assert_eq!(
            ask(&device, "device.exec", "chat", exec).unwrap_err().0,
            REFUSED
        );
        let foreign = json!({"device_id": "someone-else", "session_id": "chat"});
        assert_eq!(
            device
                .answer(HERE, "device.authorize", &foreign)
                .unwrap_err()
                .0,
            NOT_THIS
        );
    }

    #[test]
    fn scripts_arrive_unchanged_with_input_and_exit_code() {
        let device = device();
        device.allow(HERE).unwrap();
        let grant = grant(&device, "chat");
        let command =
            r#"printf '%s|' '\\.\pipe\hcua-1' "a  b" '*' 'é"q"'; cat; echo err >&2; exit 7"#;
        let done = run(
            &device,
            &grant,
            json!({"command": command, "stdin": "typed\n"}),
        );
        let output = done["output"].as_str().unwrap();
        assert!(
            output.starts_with(r#"\\.\pipe\hcua-1|a  b|*|é"q"|typed"#),
            "{output}"
        );
        assert!(output.contains("err"), "{output}");
        assert_eq!(done["exit_code"], 7);
        let long = format!("x='{}'; echo ${{#x}}", "y".repeat(70_000));
        assert_eq!(
            run(&device, &grant, json!({"command": long}))["output"],
            "70000\n"
        );
        let lost = run(
            &device,
            &grant,
            json!({"command": "echo ran", "cwd": "/no/such/dir"}),
        );
        assert_eq!(lost["exit_code"], 126);
        let late = run(
            &device,
            &grant,
            json!({"command": "sleep 30", "timeout_s": 1}),
        );
        assert_eq!(late["exit_code"], 124);
    }

    #[test]
    fn a_background_job_does_not_hold_the_answer() {
        let device = device();
        device.allow(HERE).unwrap();
        let grant = grant(&device, "chat");
        let started = Instant::now();
        let done = run(&device, &grant, json!({"command": "sleep 20 & echo up"}));
        assert_eq!(done["output"], "up\n");
        assert!(started.elapsed() < Duration::from_secs(10));
        #[cfg(windows)]
        {
            let tree = device.state().left[0].1.clone();
            assert!(tree.alive());
            device.stop(HERE).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                !tree.alive(),
                "a stop ends what a finished command left running"
            );
        }
    }

    #[test]
    fn a_stop_ends_the_running_command() {
        let device = Arc::new(device());
        device.allow(HERE).unwrap();
        let grant = grant(&device, "chat");
        let running = {
            let device = device.clone();
            std::thread::spawn(move || run(&device, &grant, json!({"command": "sleep 60"})))
        };
        while device.state().running.is_empty() {
            std::thread::sleep(POLL);
        }
        device.stop(HERE).unwrap();
        assert_eq!(running.join().unwrap()["exit_code"], 130);
    }

    #[test]
    fn output_keeps_its_tail_and_paths_take_the_shell_form() {
        let mut tail = Tail::default();
        tail.push("é".repeat(OUTPUT_CAP).as_bytes());
        tail.push(b"!end");
        tail.trim();
        assert!(tail.truncated && tail.bytes.len() <= OUTPUT_CAP);
        assert!(std::str::from_utf8(&tail.bytes).unwrap().ends_with("!end"));
        assert_eq!(shell_path(r"C:\Users\me\"), "/c/Users/me");
        assert_eq!(shell_path("/home/me"), "/home/me");
        assert!(private("HERMES_REMOTE") && private("GH_TOKEN") && !private("PATH"));
    }

    #[test]
    fn the_choice_is_kept_per_gateway() {
        let dir = std::env::temp_dir().join(format!("user-device-{}", token(6)));
        let first = UserDevice::new(Some(&dir), Facts::detect());
        first.allow(HERE).unwrap();
        let again = UserDevice::new(Some(&dir), Facts::detect());
        assert!(again.allowed(HERE) && !again.allowed("https://other.example"));
        assert_eq!(again.state().saved.device_id, first.state().saved.device_id);
        again.allow("https://other.example").unwrap();
        again.stop_all().unwrap();
        assert!(!again.any_allowed());
        assert!(!UserDevice::new(Some(&dir), Facts::detect()).allowed(HERE));
        let _ = std::fs::remove_dir_all(dir);
    }
}
