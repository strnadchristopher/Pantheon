//! Reproducible wire-bytes benchmark: the real Pantheon GPUI remote transport against a real
//! Hermes gateway daemon (isolated home, seeded sessions, mock model) through a byte-counting TCP
//! proxy, over a scripted 6-phase workflow that issues the requests the GPUI workspace issues.
//!
//! The file deliberately uses only bench-local request structs, so the same source builds against
//! an older tree (origin/main) for the "before" number.
//!
//!   cd apps/desktop-gpui && HERMES_PYTHON=$HOME/.cache/pantheon-ship-venv/bin/python \
//!     cargo test --no-default-features --test wire_bytes_bench -- --ignored --nocapture
//!
//! Knobs: BENCH_LEGACY=1 (pre-compact-wire request pattern), BENCH_WIRE_COMPRESSION=0 (gateway
//! refuses deflate-stream), BENCH_GATEWAY_TREE=<checkout> (run that checkout's gateway).
use hermes_desktop_gpui::{
    activity_state::{ReadGit, ReadProcesses, ReadSubagents},
    gateway::{Gateway, Incoming, Launch, Mode, Reply},
    model_catalog::ReadForkQuotas,
    remote::{
        Remote,
        auth::{Failure, Session, TokenStore, Tokens},
    },
    wire::*,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
struct MemoryStore(Mutex<Option<Tokens>>);
impl TokenStore for MemoryStore {
    fn load(&self, _: &str) -> Result<Option<Tokens>, Failure> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, _: &str, tokens: &Tokens) -> Result<(), Failure> {
        *self.0.lock().unwrap() = Some(tokens.clone());
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), Failure> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

struct BenchFixture {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    output: BufReader<ChildStdout>,
    home: String,
}

#[derive(Clone, Copy, Default)]
struct WireStats {
    tx: u64,
    rx: u64,
    tx_writes: u64,
    rx_writes: u64,
}

impl WireStats {
    fn total(self) -> u64 {
        self.tx + self.rx
    }
    fn delta(self, prev: Self) -> Self {
        Self {
            tx: self.tx.saturating_sub(prev.tx),
            rx: self.rx.saturating_sub(prev.rx),
            tx_writes: self.tx_writes.saturating_sub(prev.tx_writes),
            rx_writes: self.rx_writes.saturating_sub(prev.rx_writes),
        }
    }
}

impl BenchFixture {
    fn start() -> (Self, String) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let directory = root.join("../../.lane").join(format!(
            "wire-bench-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let mut command =
            Command::new(std::env::var_os("HERMES_PYTHON").unwrap_or_else(|| "python3".into()));
        command.env_clear();
        for key in [
            "PATH",
            "LANG",
            "TZ",
            "TEMP",
            "TMP",
            "BENCH_WIRE_COMPRESSION",
            "BENCH_GATEWAY_TREE",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .env("HOME", directory.join("bootstrap-user"))
            .env("USERPROFILE", directory.join("bootstrap-user"))
            .env("HERMES_HOME", directory.join("bootstrap-home"))
            .arg(root.join("scripts/wire_bench_fixture.py"))
            .arg(&directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut fixture = Self {
            child,
            input,
            output,
            home: String::new(),
        };
        let ready = fixture.read();
        assert_eq!(ready["ready"], true, "fixture failed to boot: {ready}");
        let base = ready["base"].as_str().unwrap().to_owned();
        fixture.home = ready["home"].as_str().unwrap().to_owned();
        (fixture, base)
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("fixture status JSON")
    }

    fn command(&mut self, command: &str) -> Value {
        writeln!(
            self.input.lock().unwrap(),
            "{}",
            json!({"command": command})
        )
        .unwrap();
        self.read()
    }

    fn stats(&mut self) -> WireStats {
        let v = self.command("stats");
        WireStats {
            tx: v["tx_bytes"].as_u64().unwrap_or(0),
            rx: v["rx_bytes"].as_u64().unwrap_or(0),
            tx_writes: v["tx_writes"].as_u64().unwrap_or(0),
            rx_writes: v["rx_writes"].as_u64().unwrap_or(0),
        }
    }
}

impl Drop for BenchFixture {
    fn drop(&mut self) {
        let _ = writeln!(self.input.lock().unwrap(), "{}", json!({"command": "stop"}));
        for _ in 0..100 {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct PayloadMeter {
    by_method: BTreeMap<String, (u64, u64, u64)>, // (calls, tx_json_bytes, rx_json_bytes)
    by_event: BTreeMap<String, (u64, u64)>,       // (count, rx_json_bytes)
}

impl PayloadMeter {
    fn record_rpc(&mut self, method: &str, tx: usize, rx: usize) {
        let entry = self.by_method.entry(method.to_owned()).or_default();
        entry.0 += 1;
        entry.1 += tx as u64;
        entry.2 += rx as u64;
    }

    fn record_event(&mut self, event: &Event) {
        let sz = serde_json::to_string(&event.payload)
            .map(|s| s.len())
            .unwrap_or(0)
            + event.kind.len()
            + 96; // approximate JSON-RPC envelope overhead
        let entry = self.by_event.entry(event.kind.clone()).or_default();
        entry.0 += 1;
        entry.1 += sz as u64;
    }
}

// Local helper method structs mirroring workspace/pantheon/shell calls that live in binary crate
#[derive(Serialize)]
struct ListProjects {
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
}
impl Method for ListProjects {
    const NAME: &'static str = "projects.list";
    type Reply = Value;
}
#[derive(Serialize)]
struct ProjectPalette {}
impl Method for ProjectPalette {
    const NAME: &'static str = "projects.palette";
    type Reply = Value;
}
#[derive(Serialize)]
struct ReadHelper {}
impl Method for ReadHelper {
    const NAME: &'static str = "helper.options";
    type Reply = Value;
}
#[derive(Serialize)]
struct ListArchived {
    scope: &'static str,
    picker: bool,
    chats_only: bool,
    archived: &'static str,
    limit: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    compact: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
}
impl Method for ListArchived {
    const NAME: &'static str = "session.list";
    type Reply = Value;
}
#[derive(Serialize)]
struct ConfigGet {
    key: &'static str,
}
impl Method for ConfigGet {
    const NAME: &'static str = "config.get";
    type Reply = Value;
}

// Session/list/catalog requests with the compact-wire fields, local so this file builds on any tree.
#[derive(Serialize)]
struct BList {
    scope: &'static str,
    picker: bool,
    chats_only: bool,
    limit: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    compact: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
}
impl Method for BList {
    const NAME: &'static str = "session.list";
    type Reply = Value;
}
#[derive(Serialize)]
struct BResume {
    session_id: String,
    display_projection: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    display_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_inventory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after_message_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after_display_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prefix_etag: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    compact_artifacts: bool,
}
impl Method for BResume {
    const NAME: &'static str = "session.resume";
    type Reply = Value;
}
#[derive(Serialize)]
struct BPollActivity {
    session_ids: Vec<String>,
    git_paths: Vec<String>,
    include_active_list: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
}
impl Method for BPollActivity {
    const NAME: &'static str = "session.poll_activity";
    type Reply = Value;
}
#[derive(Serialize)]
struct BActiveList {
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
}
impl Method for BActiveList {
    const NAME: &'static str = "session.active_list";
    type Reply = Value;
}
#[derive(Serialize)]
struct BModelCatalog {
    explicit_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_none_match: Option<String>,
}
impl Method for BModelCatalog {
    const NAME: &'static str = "model.options";
    type Reply = Value;
}

#[derive(Clone, Default)]
struct CachedTranscript {
    transcript_etag: Option<String>,
    prefix_etag: Option<String>,
    message_count: usize,
    display_messages: Vec<Value>,
    artifacts: Vec<hermes_desktop_gpui::right_sidebar::Artifact>,
    todo_state: Value,
}

impl ClientCache {
    fn resume(&self, sid: &str) -> BResume {
        let cached = self.compact_v2.then(|| self.transcripts.get(sid)).flatten();
        BResume {
            session_id: sid.to_owned(),
            display_projection: true,
            display_only: self.compact,
            include_inventory: self.compact.then_some(false),
            if_none_match: cached.and_then(|c| c.transcript_etag.clone()),
            after_message_count: cached.map(|c| c.message_count),
            after_display_count: cached.map(|c| c.display_messages.len()),
            prefix_etag: cached.and_then(|c| c.prefix_etag.clone()),
            compact_artifacts: self.compact_v2,
        }
    }

    fn apply_resume(&mut self, sid: &str, snap: &Value) {
        let active_sid = snap["session_id"].as_str().unwrap_or(sid);
        let entry = self
            .transcripts
            .get(sid)
            .or_else(|| self.transcripts.get(active_sid))
            .cloned()
            .unwrap_or_default();
        let mut updated = entry;
        if let Some(etag) = snap["transcript_etag"].as_str() {
            updated.transcript_etag = Some(etag.to_owned());
        }
        if let Some(prefix) = snap["prefix_etag"].as_str() {
            updated.prefix_etag = Some(prefix.to_owned());
        }
        if let Some(count) = snap["message_count"].as_u64() {
            updated.message_count = count as usize;
        }
        if snap["not_modified"] == true {
            // Keep cached display_messages, artifacts, and todo_state unchanged.
        } else if snap["delta"] == true {
            let base_disp = snap["base_display_count"].as_u64().unwrap_or(0) as usize;
            let base_msg = snap["base_message_count"].as_u64().unwrap_or(0) as usize;
            assert_eq!(base_disp, updated.display_messages.len());
            if let Some(rows) = snap["display_messages"].as_array() {
                updated.display_messages.extend(rows.iter().cloned());
            }
            let tail_disp_msgs: Vec<Message> = snap["display_messages"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|v| serde_json::from_value(v.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            let tail_msgs: Vec<Message> =
                serde_json::from_value(snap["messages"].clone()).unwrap_or_default();
            let tail_artifacts = hermes_desktop_gpui::right_sidebar::collect_artifacts_with_display(
                &tail_msgs,
                &tail_disp_msgs,
                base_msg,
            );
            hermes_desktop_gpui::right_sidebar::merge_artifacts(
                &mut updated.artifacts,
                tail_artifacts,
            );
            updated.todo_state = snap["todo_state"].clone();
        } else {
            updated.display_messages = snap["display_messages"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let disp_msgs: Vec<Message> = updated
                .display_messages
                .iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect();
            let rows: Vec<Message> =
                serde_json::from_value(snap["messages"].clone()).unwrap_or_default();
            updated.artifacts = hermes_desktop_gpui::right_sidebar::collect_artifacts_with_display(
                &rows, &disp_msgs, 0,
            );
            updated.todo_state = snap["todo_state"].clone();
        }
        self.transcripts.insert(sid.to_owned(), updated.clone());
        if active_sid != sid {
            self.transcripts.insert(active_sid.to_owned(), updated);
        }
    }

    fn list(&self, cursor: Option<String>, conditional: bool) -> BList {
        BList {
            scope: "stored",
            picker: true,
            chats_only: true,
            limit: 80,
            cursor,
            compact: self.compact,
            if_none_match: (self.compact && conditional)
                .then(|| self.rows_etag.clone())
                .flatten(),
        }
    }
}

#[derive(Default)]
struct ClientCache {
    /// This branch's client (palette cache, git read per cwd); false = the origin/main request pattern.
    new_client: bool,
    /// `new_client` and the gateway advertises `compact-wire-v1`.
    compact: bool,
    /// `new_client` and the gateway advertises `compact-wire-v2`.
    compact_v2: bool,
    rows_etag: Option<String>,
    archived_etag: Option<String>,
    projects_etag: Option<String>,
    catalog_etag: Option<String>,
    active_list_etag: Option<String>,
    poll_activity_etag: Option<String>,
    palette_loaded: bool,
    transcripts: BTreeMap<String, CachedTranscript>,
}

fn next_frame(rx: &async_channel::Receiver<Incoming>) -> Incoming {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(45), async { rx.recv().await.unwrap() }).await
        })
        .expect("gateway frame deadline")
}

fn call_raw<M: Method>(
    gateway: &mut Gateway,
    rx: &async_channel::Receiver<Incoming>,
    method: M,
    meter: &mut PayloadMeter,
) -> (Result<Value, String>, Vec<Event>) {
    let tx_len = serde_json::to_string(&method).map(|s| s.len()).unwrap_or(0) + M::NAME.len() + 40;
    let id = gateway.request(method).unwrap();
    let mut events = Vec::new();
    loop {
        match next_frame(rx) {
            Incoming::Reply { id: got, reply } if got == id => {
                let (rx_len, out) = match reply {
                    Reply::Result(v) => {
                        let len = serde_json::to_string(&v).map(|s| s.len()).unwrap_or(0) + 32;
                        (len, Ok(v))
                    }
                    Reply::Refused(e) => (e.len() + 48, Err(e)),
                    // Only `Gateway::request_hydrated` replies come back hydrated; the bench never asks.
                    Reply::HydratedSnapshot(_) => unreachable!("the bench sends plain requests"),
                };
                meter.record_rpc(M::NAME, tx_len, rx_len);
                return (out, events);
            }
            Incoming::Event(ev, _) => {
                meter.record_event(&ev);
                events.push(ev);
            }
            other @ Incoming::Connected(_)
            | other @ Incoming::Reply { .. }
            | other @ Incoming::ServerRequest { .. }
            | other @ Incoming::Disconnected(_)
            | other @ Incoming::SignInRequired
            | other @ Incoming::Audio(_) => {
                panic!("unexpected gateway frame during {}: {other:?}", M::NAME)
            }
        }
    }
}

fn run_startup_handshake(
    gateway: &mut Gateway,
    rx: &async_channel::Receiver<Incoming>,
    meter: &mut PayloadMeter,
    cache: &mut ClientCache,
    legacy: bool,
) -> (Option<String>, usize) {
    let first = next_frame(rx);
    assert!(
        matches!(first, Incoming::Connected(_)),
        "expected Connected, got {first:?}"
    );
    let _ = call_raw(
        gateway,
        rx,
        Capabilities {
            desktop_local: false,
        },
        meter,
    );
    let _ = call_raw(gateway, rx, ReadUiSettings {}, meter);
    let (desc, _) = call_raw(gateway, rx, Describe {}, meter);
    let desc_val = desc.expect("runtime.describe failed");
    cache.new_client = !legacy;
    cache.compact = !legacy
        && desc_val["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|c| c == "compact-wire-v1"));
    cache.compact_v2 = !legacy
        && desc_val["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|c| c == "compact-wire-v2"));
    let (proj_val, _) = call_raw(
        gateway,
        rx,
        ListProjects {
            if_none_match: cache
                .compact
                .then(|| cache.projects_etag.clone().unwrap_or_default()),
        },
        meter,
    );
    if let Ok(v) = proj_val
        && let Some(etag) = v["etag"].as_str()
    {
        cache.projects_etag = Some(etag.to_owned());
    }
    if !cache.new_client || !cache.palette_loaded {
        let _ = call_raw(gateway, rx, ProjectPalette {}, meter);
        cache.palette_loaded = true;
    }
    let _ = call_raw(gateway, rx, ReadHelper {}, meter);
    let _ = call_raw(gateway, rx, ReadUpstream {}, meter);
    let (setup, _) = call_raw(gateway, rx, SetupStatus {}, meter);
    assert!(setup.is_ok(), "setup.status failed: {setup:?}");
    let _ = call_raw(
        gateway,
        rx,
        Profiles {
            include_sessions: false,
        },
        meter,
    );
    let (list_val, _) = call_raw(gateway, rx, cache.list(None, true), meter);
    let page = list_val.expect("session.list failed");
    if let Some(etag) = page["etag"].as_str() {
        cache.rows_etag = Some(etag.to_owned());
    }
    let count = if page["not_modified"] == true {
        80
    } else {
        page["sessions"].as_array().map_or(0, Vec::len)
    };
    let cursor = page["next_cursor"].as_str().map(str::to_owned);
    let (arch_val, _) = call_raw(
        gateway,
        rx,
        ListArchived {
            scope: "stored",
            picker: true,
            chats_only: true,
            archived: "only",
            limit: 80,
            compact: cache.compact,
            if_none_match: cache
                .compact_v2
                .then(|| cache.archived_etag.clone())
                .flatten(),
        },
        meter,
    );
    if let Ok(v) = arch_val
        && let Some(etag) = v["etag"].as_str()
    {
        cache.archived_etag = Some(etag.to_owned());
    }
    let _ = call_raw(
        gateway,
        rx,
        ConfigGet {
            key: "sessions.auto_archive",
        },
        meter,
    );
    let _ = call_raw(gateway, rx, Inbox { limit: 30 }, meter);
    let _ = call_raw(gateway, rx, BackendUpdateCheck { force: false }, meter);
    let _ = call_raw(gateway, rx, ReadForkQuotas {}, meter);
    let (cat_val, _) = call_raw(
        gateway,
        rx,
        BModelCatalog {
            explicit_only: true,
            if_none_match: cache
                .compact
                .then(|| cache.catalog_etag.clone().unwrap_or_default()),
        },
        meter,
    );
    if let Ok(v) = cat_val
        && let Some(etag) = v["etag"].as_str()
    {
        cache.catalog_etag = Some(etag.to_owned());
    }
    let _ = call_raw(
        gateway,
        rx,
        ReadApprovalMode {
            key: ApprovalKey::Mode,
        },
        meter,
    );
    let _ = call_raw(
        gateway,
        rx,
        ReadReasoning {
            key: ReasoningKey::Reasoning,
        },
        meter,
    );
    (cursor, count)
}

/// One `refresh_activity` tick (workspace.rs, every 3 s) with three idle tabs open in split view,
/// all in the same working directory.
fn poll_tick(
    gateway: &mut Gateway,
    rx: &async_channel::Receiver<Incoming>,
    meter: &mut PayloadMeter,
    cache: &mut ClientCache,
    open: &[String],
    cwd: &str,
) {
    if cache.compact_v2 {
        let (res, _) = call_raw(
            gateway,
            rx,
            BPollActivity {
                session_ids: open.to_vec(),
                git_paths: vec![cwd.to_owned()],
                include_active_list: true,
                if_none_match: Some(cache.poll_activity_etag.clone().unwrap_or_default()),
            },
            meter,
        );
        if let Ok(v) = res
            && let Some(etag) = v["etag"].as_str()
        {
            cache.poll_activity_etag = Some(etag.to_owned());
        }
        return;
    }
    for (index, sid) in open.iter().enumerate() {
        let _ = call_raw(
            gateway,
            rx,
            ReadSubagents {
                session_id: sid.clone(),
            },
            meter,
        );
        let _ = call_raw(
            gateway,
            rx,
            ReadProcesses {
                session_id: sid.clone(),
            },
            meter,
        );
        // The new client sends one git read per working directory.
        if !cache.new_client || index == 0 {
            let _ = call_raw(
                gateway,
                rx,
                ReadGit {
                    path: cwd.to_owned(),
                },
                meter,
            );
        }
    }
    for sid in open {
        let _ = call_raw(
            gateway,
            rx,
            ReadActivity {
                session_id: sid.clone(),
            },
            meter,
        );
    }
    let (al, _) = call_raw(
        gateway,
        rx,
        BActiveList {
            if_none_match: cache
                .compact
                .then(|| cache.active_list_etag.clone().unwrap_or_default()),
        },
        meter,
    );
    if let Ok(v) = al
        && let Some(etag) = v["etag"].as_str()
    {
        cache.active_list_etag = Some(etag.to_owned());
    }
}

#[test]
#[ignore]
fn benchmark_gpui_wire_bytes_workflow() {
    let (mut fixture, base) = BenchFixture::start();
    let home = fixture.home.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Arc::new(MemoryStore::default());
    let mut session = Session::new(base.clone(), store).unwrap();
    let input = fixture.input.clone();
    runtime
        .block_on(session.sign_in(move |url| {
            writeln!(input.lock().unwrap(), "{}", json!({"open": url}))
                .map_err(|_| Failure::Network)
        }))
        .expect("PKCE login");
    let session = Arc::new(tokio::sync::Mutex::new(session));
    let launch = Launch {
        python: "unused-remote".into(),
        mode: Mode::Attach { start: false },
        remote: Some(Remote {
            base,
            session: session.clone(),
            diagnostics: None,
        }),
    };

    let legacy = std::env::var("BENCH_LEGACY").is_ok_and(|v| v == "1");
    let mut meter = PayloadMeter::default();
    let mut cache = ClientCache::default();
    let mut phases: Vec<(&'static str, WireStats)> = Vec::new();

    // Baseline snapshot right after OIDC login, before the GPUI gateway connects.
    let mut prev = fixture.stats();
    let start_stats = prev;

    // ── Phase 1: Startup / Connect ─────────────────────────────────────────────
    let (mut gateway, inbox) = Gateway::launch(&launch).unwrap();
    let (cursor, page1_count) =
        run_startup_handshake(&mut gateway, &inbox, &mut meter, &mut cache, legacy);
    assert_eq!(page1_count, 80, "expected 80 chats on page 1");
    let now = fixture.stats();
    phases.push(("1. Startup / Connect", now.delta(prev)));
    prev = now;

    // ── Phase 2: Session list page 2 (scrolling the sidebar) ───────────────────
    assert!(cursor.is_some(), "expected next_cursor for >80 chats");
    let (page2_val, _) = call_raw(&mut gateway, &inbox, cache.list(cursor, false), &mut meter);
    let page2 = page2_val.unwrap();
    let page2_len = page2["sessions"].as_array().map_or(0, Vec::len);
    assert!(
        page2_len >= 40,
        "expected >=40 chats on page 2, got {page2_len}"
    );
    let now = fixture.stats();
    phases.push(("2. Session List Page 2", now.delta(prev)));
    prev = now;

    // ── Phase 3: Open small, medium and large sessions ─────────────────────────
    let mut open_ids = Vec::new();
    for sid in ["bench-small", "bench-medium", "bench-large"] {
        let (val, _) = call_raw(&mut gateway, &inbox, cache.resume(sid), &mut meter);
        let snap = val.unwrap();
        cache.apply_resume(sid, &snap);
        let display = &snap["display_messages"];
        assert!(
            display.as_array().is_some_and(|rows| !rows.is_empty()),
            "expected display_messages for {sid}"
        );
        let active_sid = snap["session_id"].as_str().unwrap().to_owned();
        open_ids.push(active_sid.clone());
        if cache.compact_v2 {
            let (res, _) = call_raw(
                &mut gateway,
                &inbox,
                BPollActivity {
                    session_ids: vec![active_sid],
                    git_paths: vec![home.clone()],
                    include_active_list: false,
                    if_none_match: None,
                },
                &mut meter,
            );
            assert!(res.is_ok(), "session.poll_activity on open failed: {res:?}");
        } else {
            let _ = call_raw(
                &mut gateway,
                &inbox,
                ReadSubagents {
                    session_id: active_sid.clone(),
                },
                &mut meter,
            );
            let _ = call_raw(
                &mut gateway,
                &inbox,
                ReadProcesses {
                    session_id: active_sid,
                },
                &mut meter,
            );
            let _ = call_raw(
                &mut gateway,
                &inbox,
                ReadGit { path: home.clone() },
                &mut meter,
            );
        }
    }
    let now = fixture.stats();
    phases.push(("3. Open Small/Med/Large", now.delta(prev)));
    prev = now;

    // ── Phase 4: Stream a reply with a tool call, then the turn-settle refresh ──
    let large_sid = open_ids[2].clone();
    let (sub_res, mut turn_events) = call_raw(
        &mut gateway,
        &inbox,
        Submit {
            session_id: large_sid.clone(),
            input_id: "bench-turn-1".into(),
            text: "Read sample_gateway.py and summarize the wire protocol optimizations.".into(),
            typed_style: None,
            voice: None,
            queued: None,
            attachments: Vec::new(),
            enhance: None,
        },
        &mut meter,
    );
    assert!(sub_res.is_ok(), "prompt.submit failed: {sub_res:?}");
    let mut saw_complete = turn_events.iter().any(|e| e.kind == "message.complete");
    while !saw_complete {
        match next_frame(&inbox) {
            Incoming::Event(ev, _) => {
                if ev.kind == "message.complete" {
                    saw_complete = true;
                }
                meter.record_event(&ev);
                turn_events.push(ev);
            }
            Incoming::Reply { .. } => {}
            other @ Incoming::Connected(_)
            | other @ Incoming::ServerRequest { .. }
            | other @ Incoming::Disconnected(_)
            | other @ Incoming::SignInRequired
            | other @ Incoming::Audio(_) => panic!("unexpected frame while streaming: {other:?}"),
        }
    }
    // workspace.rs on message.complete: resume the tile, refresh the list.
    let (post_snap, _) = call_raw(&mut gateway, &inbox, cache.resume(&large_sid), &mut meter);
    let post = post_snap.unwrap();
    cache.apply_resume("bench-large", &post);
    let post_display = &post["display_messages"];
    let post_rows = post_display.as_array().map_or(0, Vec::len);
    assert!(post_rows > 0, "expected new rows after turn");
    let (list_after, _) = call_raw(&mut gateway, &inbox, cache.list(None, true), &mut meter);
    if let Ok(v) = list_after
        && let Some(etag) = v["etag"].as_str()
    {
        cache.rows_etag = Some(etag.to_owned());
    }
    let now = fixture.stats();
    phases.push(("4. Stream + Tool Call + Turn Settle", now.delta(prev)));
    prev = now;

    // ── Phase 5: 30 s idle with three tabs open (ten 3 s activity ticks) ────────
    for _ in 0..10 {
        poll_tick(
            &mut gateway,
            &inbox,
            &mut meter,
            &mut cache,
            &open_ids,
            &home,
        );
    }
    let now = fixture.stats();
    phases.push(("5. Idle Polling (10 ticks = 30 s)", now.delta(prev)));
    prev = now;

    // ── Phase 6: Disconnect & reconnect, re-attach the three tabs ──────────────
    cache.poll_activity_etag = None;
    assert_eq!(fixture.command("drop")["dropped"], true);
    loop {
        if matches!(next_frame(&inbox), Incoming::Disconnected(_)) {
            break;
        }
    }
    drop(gateway);
    assert_eq!(fixture.command("restore")["restored"], true);
    let (mut gateway, inbox) = Gateway::launch(&launch).unwrap();
    let _ = run_startup_handshake(&mut gateway, &inbox, &mut meter, &mut cache, legacy);
    for sid in ["bench-small", "bench-medium", "bench-large"] {
        let (val, _) = call_raw(&mut gateway, &inbox, cache.resume(sid), &mut meter);
        let snap = val.expect("reconnect resume failed");
        cache.apply_resume(sid, &snap);
        let cached = cache.transcripts.get(sid).expect("cached transcript");
        assert!(
            !cached.display_messages.is_empty(),
            "expected display_messages after reconnect for {sid}"
        );
    }
    let now = fixture.stats();
    phases.push(("6. Reconnect + Re-attach 3 tabs", now.delta(prev)));

    // Lossless check (not counted above): the client's cached/reconstructed transcript and
    // artifact panel (including after Phase 4 delta resume and Phase 6 conditional reconnect)
    // match a fresh full resume bit-for-bit.
    if cache.compact {
        let mut scratch = PayloadMeter::default();
        for sid in ["bench-small", "bench-medium", "bench-large"] {
            let full = call_raw(
                &mut gateway,
                &inbox,
                BResume {
                    session_id: sid.to_owned(),
                    display_projection: true,
                    display_only: false,
                    include_inventory: None,
                    if_none_match: None,
                    after_message_count: None,
                    after_display_count: None,
                    prefix_etag: None,
                    compact_artifacts: false,
                },
                &mut scratch,
            )
            .0
            .unwrap();
            let full_artifacts = {
                let rows: Vec<Message> = serde_json::from_value(full["messages"].clone()).unwrap();
                hermes_desktop_gpui::right_sidebar::collect_artifacts(&rows)
            };
            let cached = cache.transcripts.get(sid).expect("cached transcript");
            assert_eq!(
                Value::Array(cached.display_messages.clone()),
                full["display_messages"],
                "display rows differ for {sid}"
            );
            assert_eq!(
                cached.artifacts, full_artifacts,
                "artifacts differ for {sid}"
            );
            assert_eq!(
                cached.message_count as u64,
                full["message_count"].as_u64().unwrap()
            );
            assert_eq!(cached.todo_state, full["todo_state"]);
        }
        println!(
            "lossless check: display rows, artifacts, counts and todo state match a full resume"
        );
    }

    let total_wire = now.delta(start_stats);
    let total_rpc_tx: u64 = meter.by_method.values().map(|v| v.1).sum();
    let total_rpc_rx: u64 = meter.by_method.values().map(|v| v.2).sum();
    let total_ev_rx: u64 = meter.by_event.values().map(|v| v.1).sum();

    println!("\n==================== WIRE BYTES BENCHMARK ====================");
    println!(
        "request pattern: {} | BENCH_WIRE_COMPRESSION={} | gateway tree: {}",
        if cache.compact_v2 {
            "compact-wire-v2"
        } else if cache.compact {
            "compact-wire-v1"
        } else {
            "legacy"
        },
        std::env::var("BENCH_WIRE_COMPRESSION").unwrap_or_else(|_| "default".into()),
        std::env::var("BENCH_GATEWAY_TREE").unwrap_or_else(|_| "this tree".into())
    );
    println!(
        "{:<38} {:>10} {:>10} {:>11}",
        "Phase", "TCP TX", "TCP RX", "TCP Total"
    );
    println!("{}", "-".repeat(73));
    for (name, st) in &phases {
        println!(
            "{:<38} {:>10} {:>10} {:>11}",
            name,
            st.tx,
            st.rx,
            st.total()
        );
    }
    println!("{}", "-".repeat(73));
    println!(
        "{:<38} {:>10} {:>10} {:>11}",
        "TOTAL ON-THE-WIRE TCP BYTES",
        total_wire.tx,
        total_wire.rx,
        total_wire.total()
    );
    println!(
        "{:<38} {:>10} {:>10} {:>11}",
        "TOTAL UNCOMPRESSED JSON PAYLOAD",
        total_rpc_tx,
        total_rpc_rx + total_ev_rx,
        total_rpc_tx + total_rpc_rx + total_ev_rx
    );

    println!("\n--- Uncompressed JSON Breakdown by RPC Method ---");
    let mut methods: Vec<_> = meter.by_method.iter().collect();
    methods.sort_by(|a, b| (b.1.1 + b.1.2).cmp(&(a.1.1 + a.1.2)));
    println!(
        "{:<32} {:>6} {:>10} {:>10} {:>11}",
        "Method", "Calls", "JSON TX", "JSON RX", "JSON Total"
    );
    for (m, (calls, tx, rx)) in methods {
        println!(
            "{:<32} {:>6} {:>10} {:>10} {:>11}",
            m,
            calls,
            tx,
            rx,
            tx + rx
        );
    }

    println!("\n--- Uncompressed JSON Breakdown by Event Kind ---");
    let mut events: Vec<_> = meter.by_event.iter().collect();
    events.sort_by(|a, b| b.1.1.cmp(&a.1.1));
    println!("{:<32} {:>6} {:>11}", "Event", "Count", "JSON RX");
    for (ev, (count, rx)) in events {
        println!("{:<32} {:>6} {:>11}", ev, count, rx);
    }
    println!("==============================================================\n");
}
