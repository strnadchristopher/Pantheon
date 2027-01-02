use crate::{
    chat_files::{Artifact, collect_artifacts_with_display},
    markdown::{self, MdBlock},
    wire::{Event, Identity, Message, Method, Snapshot},
};
use async_channel::{Receiver, Sender};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};

const MAX_FRAME: u64 = 8 * 1024 * 1024;
const BRIDGE: &str = concat!(
    include_str!("../scripts/plugin_routes.py"),
    "\n",
    include_str!("../scripts/workflow_routes.py"),
    "\n",
    include_str!("../scripts/gateway_bridge.py")
);
const FIXTURE: &str = concat!(
    include_str!("../scripts/activity_fixture.py"),
    "\n",
    include_str!("../scripts/transcript_fixture.py"),
    "\n",
    include_str!("../scripts/voice_fixture.py"),
    "\n",
    include_str!("../scripts/backend_update_fixture.py"),
    "\n",
    include_str!("../scripts/project_board_fixture.py"),
    "\n",
    include_str!("../scripts/project_manager_fixture.py"),
    "\n",
    include_str!("../scripts/active_chats_fixture.py"),
    "\n",
    include_str!("../scripts/sidebar_groups_fixture.py"),
    "\n",
    include_str!("../scripts/session_links_fixture.py"),
    "\n",
    include_str!("../scripts/oracle_overview_fixture.py"),
    "\n",
    include_str!("../scripts/oracle_attention_fixture.py"),
    "\n",
    include_str!("../scripts/notifications_fixture.py"),
    "\n",
    include_str!("../scripts/approvals_fixture.py"),
    "\n",
    include_str!("../scripts/slow_answers_fixture.py"),
    "\n",
    include_str!("../scripts/credentials_fixture.py"),
    "\n",
    include_str!("../scripts/goal_fixture.py"),
    "\n",
    include_str!("../scripts/five_fixture.py"),
    "\n",
    include_str!("../scripts/genui_rounds_fixture.py"),
    "\n",
    include_str!("../scripts/genui_gallery_fixture.py"),
    "\n",
    include_str!("../scripts/genui_app_fixture.py"),
    "\n",
    include_str!("../scripts/revive_screen_fixture.py"),
    "\n",
    include_str!("../scripts/revive_fixture.py"),
    "\n",
    include_str!("../scripts/voiceux_fixture.py"),
    "\n",
    include_str!("../scripts/plugin_routes.py"),
    "\n",
    include_str!("../scripts/workflow_routes.py"),
    "\n",
    include_str!("../scripts/routines_fixture.py"),
    "\n",
    include_str!("../scripts/turn_retry_fixture.py"),
    "\n",
    include_str!("../scripts/usage_hold_fixture.py"),
    "\n",
    include_str!("../scripts/media_fixture.py"),
    "\n",
    include_str!("../scripts/chat_files_fixture.py"),
    "\n",
    include_str!("../scripts/agent_settings_fixture.py"),
    "\n",
    include_str!("../scripts/fixture.py")
);

#[derive(Clone, Copy, Debug)]
pub enum Mode {
    Attach { start: bool },
    Fixture { first_run: bool },
}

#[derive(Clone)]
pub struct Launch {
    pub python: PathBuf,
    pub mode: Mode,
    pub remote: Option<crate::remote::Remote>,
}

#[derive(Debug)]
pub enum Incoming {
    Connected(Identity),
    Event(Event, Instant),
    Reply {
        id: u64,
        reply: Reply,
    },
    ServerRequest {
        id: String,
        method: String,
        params: Value,
    },
    Disconnected(String),
    SignInRequired,
    /// A frame from a voice stream (the private audio channel).
    Audio(crate::voice::Incoming),
}

const PREPARSE_TAIL_COUNT: usize = 24;

/// A reply decoded straight into its typed form on the reader thread (``Gateway::request_hydrated``).
#[derive(Clone, Copy, Debug)]
pub(crate) enum ReplyHint {
    /// A `Snapshot` reply of the named method (`session.resume`, `session.create`).
    Snapshot(&'static str),
}

#[derive(Debug)]
pub struct HydratedSnapshot {
    pub snapshot: Snapshot,
    pub messages: Vec<Message>,
    pub parsed_tail: Vec<(usize, Arc<Vec<MdBlock>>)>,
    pub artifacts: Vec<Artifact>,
    /// Where the rows above `messages` continue, when only the newest page was read.
    pub older: Option<String>,
}

impl HydratedSnapshot {
    /// The newest page of a transcript its resume left out.
    pub fn with_page(mut self, page: crate::wire::TranscriptPage) -> Self {
        self.older = page.next_cursor.clone();
        self.messages = page.messages();
        self.artifacts = collect_artifacts_with_display(&self.messages, &[]);
        self.parsed_tail = Vec::new();
        // These describe the whole transcript, which this client does not hold.
        self.snapshot.transcript_etag = None;
        self.snapshot.prefix_etag = None;
        self
    }

    pub fn from_snapshot(mut snapshot: Snapshot) -> Self {
        if snapshot.not_modified == Some(true) {
            snapshot.messages = Vec::new();
            snapshot.display_messages = None;
            return Self {
                snapshot,
                messages: Vec::new(),
                parsed_tail: Vec::new(),
                artifacts: Vec::new(),
                older: None,
            };
        }
        // Older owners can send active and archived Home digests in either projection.
        let is_digest = |row: &Message| row.display_kind.as_deref() == Some("home_thread_boundary");
        let stored_count = snapshot.messages.len();
        snapshot.messages.retain(|row| !is_digest(row));
        if let Some(rows) = &mut snapshot.display_messages {
            rows.retain(|row| !is_digest(row));
        }
        let digests_removed = stored_count - snapshot.messages.len();
        // The chat's files and outputs come from the stored rows (`messages`), the transcript from
        // the display rows when the reply has them; nothing reads the stored rows after this.
        let display_slice = snapshot.display_messages.as_deref().unwrap_or(&[]);
        let artifacts = collect_artifacts_with_display(&snapshot.messages, display_slice);
        // Preserve evidence of stored history before dropping its rows. An empty
        // display projection must not make a meaningful session replaceable.
        snapshot.message_count = Some(
            snapshot
                .message_count
                .unwrap_or(0)
                .saturating_sub(digests_removed)
                .max(snapshot.messages.len())
                .max(snapshot.display_messages.as_ref().map_or(0, Vec::len)),
        );
        let messages = snapshot
            .display_messages
            .take()
            .unwrap_or_else(|| std::mem::take(&mut snapshot.messages));
        snapshot.messages = Vec::new();
        let parsed_tail = preparse_tail(&messages);
        Self {
            snapshot,
            messages,
            parsed_tail,
            artifacts,
            older: None,
        }
    }
}

fn preparse_tail(messages: &[Message]) -> Vec<(usize, Arc<Vec<MdBlock>>)> {
    let start = messages.len().saturating_sub(PREPARSE_TAIL_COUNT);
    let mut out = Vec::with_capacity(messages.len() - start);
    for (idx, msg) in messages.iter().enumerate().skip(start) {
        if matches!(msg.role.as_str(), "assistant" | "user") {
            let text = msg.text_str();
            if !text.is_empty() {
                out.push((
                    idx,
                    Arc::new(if msg.role == "assistant" {
                        markdown::parse_assistant(&text)
                    } else {
                        crate::user_images::blocks(msg)
                    }),
                ));
            }
        }
    }
    out
}

#[derive(Debug)]
pub enum Reply {
    Result(Value),
    HydratedSnapshot(Box<HydratedSnapshot>),
    Refused(String),
}

impl Reply {
    pub fn decode<M: Method>(self) -> Result<M::Reply, String> {
        match self {
            Self::Result(result) => serde_json::from_value(result)
                .map_err(|_| format!("Unexpected {} response", M::NAME)),
            Self::HydratedSnapshot(_) => Err(format!("Unexpected {} response", M::NAME)),
            Self::Refused(reason) => Err(reason),
        }
    }

    pub fn into_hydrated_snapshot(self, name: &str) -> Result<HydratedSnapshot, String> {
        match self {
            Self::HydratedSnapshot(hydrated) => Ok(*hydrated),
            Self::Result(result) => {
                let snapshot: Snapshot = serde_json::from_value(result)
                    .map_err(|_| format!("Unexpected {name} response"))?;
                Ok(HydratedSnapshot::from_snapshot(snapshot))
            }
            Self::Refused(reason) => Err(reason),
        }
    }

    /// The gateway is busy or silent, not refusing: the same id is sent again (`delivery`).
    pub fn retryable(&self) -> bool {
        matches!(self, Self::Refused(reason) if crate::delivery::retryable(reason))
    }

    pub fn declined_before_admission(&self) -> bool {
        matches!(self, Self::Refused(reason) if matches!(reason.as_str(),
            "invalid params" | "permission denied" | "profile mismatch" |
            "queue full" | "runtime draining" | "not found" | "session busy"))
    }
}

pub struct Gateway {
    child: Option<Child>,
    cancel: Option<Sender<()>>,
    local_native: bool,
    outgoing: Sender<String>,
    hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
    next_id: u64,
}

impl Gateway {
    pub fn launch(launch: &Launch) -> Result<(Self, Receiver<Incoming>), String> {
        let hints = Arc::new(Mutex::new(HashMap::new()));
        if let Some(remote) = &launch.remote {
            let (outgoing, incoming, cancel) =
                crate::remote::launch_with_hints(remote.clone(), hints.clone());
            return Ok((
                Self {
                    child: None,
                    cancel: Some(cancel),
                    local_native: false,
                    outgoing,
                    hints,
                    next_id: 0,
                },
                incoming,
            ));
        }
        if matches!(launch.mode, Mode::Attach { .. })
            && let Some((outgoing, incoming, cancel)) =
                crate::local_attach::try_launch(hints.clone())
        {
            return Ok((
                Self {
                    child: None,
                    cancel: Some(cancel),
                    local_native: true,
                    outgoing,
                    hints,
                    next_id: 0,
                },
                incoming,
            ));
        }
        let (script, argument) = match launch.mode {
            Mode::Attach { start: false } => (BRIDGE, "--attach"),
            Mode::Attach { start: true } => (BRIDGE, "--start"),
            Mode::Fixture { first_run: false } => (FIXTURE, "--configured"),
            Mode::Fixture { first_run: true } => (FIXTURE, "--first-run"),
        };
        // The script is ~30 KB; Windows caps a whole command line at 32,767 characters (and
        // escapes every quote), so it travels over stdin ahead of the protocol frames.
        let bootstrap = format!(
            "import sys;exec(compile(sys.stdin.buffer.read({}).decode(),'<gateway>','exec'))",
            script.len()
        );
        let mut child = crate::local_runtime::command(&launch.python)
            .args(["-I", "-B", "-u", "-c", &bootstrap, argument])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Could not start the selected Hermes Python interpreter".to_string())?;
        let mut input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let (outgoing, send) = async_channel::bounded::<String>(64);
        thread::spawn(move || {
            if input.write_all(script.as_bytes()).is_err() {
                return;
            }
            while let Ok(frame) = send.recv_blocking() {
                if writeln!(input, "{frame}").is_err() || input.flush().is_err() {
                    break;
                }
            }
        });
        let (incoming, receive) = async_channel::bounded(256);
        let fixture = matches!(launch.mode, Mode::Fixture { .. });
        let reader_hints = hints.clone();
        thread::spawn(move || {
            let mut output = BufReader::with_capacity(64 * 1024, output);
            let mut line = Vec::with_capacity(16 * 1024);
            let reason = loop {
                line.clear();
                match output
                    .by_ref()
                    .take(MAX_FRAME + 1)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) | Err(_) => break "Gateway disconnected".to_string(),
                    Ok(len) if len as u64 > MAX_FRAME => {
                        break "Gateway frame too large".to_string();
                    }
                    _ => {}
                }
                match decode_frame(&line, true, fixture, Some(&reader_hints)) {
                    Ok(Some(Incoming::Disconnected(reason))) => break reason,
                    Ok(Some(frame)) => {
                        if incoming.send_blocking(frame).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => break "Invalid gateway frame".to_string(),
                }
            };
            let _ = incoming.send_blocking(Incoming::Disconnected(reason));
        });
        Ok((
            Self {
                child: Some(child),
                cancel: None,
                local_native: false,
                outgoing,
                hints,
                next_id: 0,
            },
            receive,
        ))
    }

    pub fn request<M: Method>(&mut self, params: M) -> Result<u64, String> {
        self.request_inner(params, false)
    }

    pub fn request_hydrated<M: Method>(&mut self, params: M) -> Result<u64, String> {
        self.request_inner(params, true)
    }

    fn request_inner<M: Method>(&mut self, params: M, hydrate: bool) -> Result<u64, String> {
        self.next_id += 1;
        let id = self.next_id;
        let hint = if hydrate {
            match M::NAME {
                "session.resume" | "session.create" => Some(ReplyHint::Snapshot(M::NAME)),
                _ => None,
            }
        } else {
            None
        };
        if let Some(hint) = hint
            && let Ok(mut map) = self.hints.lock()
        {
            map.insert(id, hint);
        }
        let frame = if M::NATIVE_PLUGIN {
            json!({"native_plugin": params, "id": id})
        } else if M::HTTP_GET {
            json!({ "http_get": M::NAME, "id": id, "params": params })
        } else if M::HTTP_POST {
            json!({ "http_post": M::NAME, "id": id, "params": params })
        } else if M::HTTP_PUT {
            json!({ "http_put": M::NAME, "id": id, "params": params })
        } else if M::HTTP_DELETE {
            json!({ "http_delete": M::NAME, "id": id, "params": params })
        } else {
            json!({ "jsonrpc": "2.0", "id": id, "method": M::NAME, "params": params })
        };
        if let Err(err) = self.send(frame) {
            if hint.is_some()
                && let Ok(mut map) = self.hints.lock()
            {
                map.remove(&id);
            }
            return Err(err);
        }
        Ok(id)
    }

    /// A frame on the private audio channel (see `voice::open_frame`). The
    /// transport, not the UI, owns the gateway's audio sockets.
    pub fn audio(&self, frame: Value) -> Result<(), String> {
        if frame.get("voice_live").and_then(Value::as_str).is_none() {
            return Err("Not an audio frame".into());
        }
        self.send(frame)
    }

    /// A frame on the local bridge's audio-socket channel (`AudioStreams`):
    /// dictation's live words. Only the local pipe speaks it; a remote
    /// transport would carry it to the gateway socket, so it is refused there.
    pub fn live_words(&self, frame: Value) -> Result<(), String> {
        if self.child.is_none() && !self.local_native {
            return Err("Live words need a local gateway".into());
        }
        if frame.get("audio").and_then(Value::as_str).is_none() || frame.get("jsonrpc").is_some() {
            return Err("Not an audio frame".into());
        }
        self.send(frame)
    }

    pub fn unsupported_request(&self, id: &str) -> Result<(), String> {
        self.send(json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": -32601, "message": "unsupported_client_request" },
        }))
    }

    /// Answers a server request later, from another thread.
    pub fn responder(&self) -> Responder {
        Responder(self.outgoing.clone())
    }

    fn send(&self, frame: Value) -> Result<(), String> {
        let text = frame.to_string();
        if text.len() + 1 > MAX_FRAME as usize {
            return Err("Gateway request too large".into());
        }
        self.outgoing
            .try_send(text)
            .map_err(|_| "Gateway connection cannot accept the request".into())
    }
}

pub struct Responder(Sender<String>);

impl Responder {
    /// Blocks while the connection is busy; an answer to a closed connection is dropped.
    pub fn answer(self, id: &str, answer: Result<Value, (i64, String)>) {
        let frame = match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        let _ = self.0.send_blocking(frame.to_string());
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.outgoing.close();
        // This is our pipe transport, never the discovered gateway process.
        if let Some(cancel) = self.cancel.take() {
            cancel.close();
        }
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Deserialize)]
struct Frame {
    bridge: Option<String>,
    api_origin: Option<String>,
    jsonrpc: Option<String>,
    method: Option<String>,
    id: Option<Value>,
    params: Option<Value>,
    result: Option<Value>,
    error: Option<Value>,
    reason: Option<String>,
    audio_in: Option<String>,
}

fn reason_code(value: &Value) -> Option<&str> {
    value.as_str().filter(|reason| {
        !reason.is_empty()
            && reason.len() <= 80
            && reason
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

#[derive(Deserialize)]
struct TypedReplyFrame<T> {
    jsonrpc: Option<String>,
    id: Option<u64>,
    result: Option<T>,
    error: Option<Value>,
}

/// Fast, zero-allocation peek for a numeric JSON-RPC `"id"` near the head or tail of a frame
/// so large `session.resume` / `session.transcript` replies can deserialize directly from `&[u8]`
/// without ever allocating an intermediate `serde_json::Value` DOM!
fn peek_jsonrpc_reply_id(line: &[u8]) -> Option<u64> {
    let scan = |slice: &[u8]| -> Option<u64> {
        let needle = b"\"id\"";
        let mut pos = 0;
        while pos + needle.len() < slice.len() {
            if let Some(rel) = slice[pos..].windows(needle.len()).position(|w| w == needle) {
                let mut i = pos + rel + needle.len();
                while i < slice.len() && slice[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < slice.len() && slice[i] == b':' {
                    i += 1;
                    while i < slice.len() && slice[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    let start = i;
                    while i < slice.len() && slice[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i > start
                        && (i == slice.len()
                            || matches!(slice[i], b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n'))
                    {
                        if let Ok(s) = std::str::from_utf8(&slice[start..i])
                            && let Ok(id) = s.parse::<u64>()
                        {
                            return Some(id);
                        }
                    }
                }
                pos += rel + needle.len();
            } else {
                break;
            }
        }
        None
    };
    let head = &line[..line.len().min(96)];
    if let Some(id) = scan(head) {
        return Some(id);
    }
    if line.len() > 96 {
        let tail = &line[line.len().saturating_sub(96)..];
        return scan(tail);
    }
    None
}

#[cfg(test)]
#[test]
fn missing_session_is_distinct_from_a_transient_resume_failure() {
    let missing = serde_json::json!({"code": 4007, "message": "session not found"});
    let transient = serde_json::json!({"code": 5001, "message": "session not found"});
    assert!(
        matches!(refused_from_error(&missing), Reply::Refused(reason) if reason == "session not found")
    );
    assert!(
        matches!(refused_from_error(&transient), Reply::Refused(reason) if reason == "request failed")
    );
}

#[cfg(test)]
#[test]
fn a_refused_transcription_keeps_its_reason_and_nothing_else_does() {
    let refused = serde_json::json!({"code": -32603, "message": "transcription_failed",
        "data": {"detail": "Groq rejected the API key.\nSet GROQ_API_KEY"}});
    assert!(
        matches!(refused_from_error(&refused), Reply::Refused(reason)
        if reason == "transcription_failed: Groq rejected the API key. Set GROQ_API_KEY")
    );
    let other = serde_json::json!({"code": -32603, "message": "http_400",
        "data": {"detail": "free text never crosses"}});
    assert!(matches!(refused_from_error(&other), Reply::Refused(reason) if reason == "http 400"));
    let empty = serde_json::json!({"code": -32603, "message": "transcription_failed", "data": {"detail": " "}});
    assert!(
        matches!(refused_from_error(&empty), Reply::Refused(reason) if reason == "transcription failed")
    );
}

#[cfg(test)]
#[test]
fn old_gateway_home_refusal_explains_how_to_open_home() {
    let frame = br#"{"jsonrpc":"2.0","id":1,"error":{"code":4001,"message":"invalid_params","data":{"reason":"invalid_params","fields":["home","display_only","include_inventory"]}}}"#;
    let hint = Mutex::new(HashMap::from([(1, ReplyHint::Snapshot("session.resume"))]));
    let expected =
        "This gateway does not support the main agent view. Update the gateway to open it.";
    for hints in [None, Some(&hint)] {
        assert!(matches!(decode_with_hints(frame, hints).unwrap(),
            Some(Incoming::Reply { reply: Reply::Refused(reason), .. }) if reason == expected));
    }
    assert!(matches!(refused_from_error(&serde_json::json!({
        "code": 4001, "message": "invalid_params", "data": {"fields": ["session_id"]}
    })), Reply::Refused(reason) if reason == "invalid params"));
}

fn refused_from_error(error: &Value) -> Reply {
    if error["code"] == 4007 && error["message"] == "session not found" {
        return Reply::Refused("session not found".into());
    }
    if error["code"] == 4001
        && error["message"] == "invalid_params"
        && error["data"]["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field.as_str() == Some("home")))
    {
        return Reply::Refused(
            "This gateway does not support the main agent view. Update the gateway to open it."
                .into(),
        );
    }
    // The one free-text reason that crosses: a refused transcription, as one short line.
    if error["message"] == "transcription_failed"
        && let Some(detail) = error["data"]["detail"]
            .as_str()
            .and_then(crate::dictation::refusal_reason)
    {
        return Reply::Refused(format!(
            "{}{detail}",
            crate::dictation::TRANSCRIPTION_FAILED
        ));
    }
    Reply::Refused(
        reason_code(&error["message"])
            .or_else(|| reason_code(&error["data"]["reason"]))
            .unwrap_or("request_failed")
            .replace('_', " "),
    )
}

pub(crate) fn decode(line: &[u8], fixture: bool) -> serde_json::Result<Option<Incoming>> {
    decode_frame(line, true, fixture, None)
}

pub(crate) fn decode_with_hints(
    line: &[u8],
    hints: Option<&Mutex<HashMap<u64, ReplyHint>>>,
) -> serde_json::Result<Option<Incoming>> {
    decode_frame(line, false, false, hints)
}

fn decode_frame(
    line: &[u8],
    pipe: bool,
    fixture: bool,
    hints: Option<&Mutex<HashMap<u64, ReplyHint>>>,
) -> serde_json::Result<Option<Incoming>> {
    // A reply to a hydrated request decodes straight from the bytes into its typed form (no
    // `Value` tree), and its artifacts and newest messages' markdown are prepared here, on the
    // reader thread, instead of on the UI thread.
    if let Some(hints_mutex) = hints
        && let Some(peek_id) = peek_jsonrpc_reply_id(line)
        && let Some(ReplyHint::Snapshot(name)) = hints_mutex
            .lock()
            .ok()
            .and_then(|map| map.get(&peek_id).copied())
        && let Ok(typed) = serde_json::from_slice::<TypedReplyFrame<Snapshot>>(line)
        && typed.jsonrpc.as_deref() == Some("2.0")
        && typed.id == Some(peek_id)
    {
        if let Ok(mut map) = hints_mutex.lock() {
            map.remove(&peek_id);
        }
        let reply = match (typed.error, typed.result) {
            (Some(error), _) => refused_from_error(&error),
            (None, Some(snapshot)) => {
                Reply::HydratedSnapshot(Box::new(HydratedSnapshot::from_snapshot(snapshot)))
            }
            (None, None) => Reply::Refused(format!("Unexpected {name} response")),
        };
        return Ok(Some(Incoming::Reply { id: peek_id, reply }));
    }
    // One parse into `Frame`: the reply's `result` moves out of it, never cloned.
    let frame: Frame = serde_json::from_slice(line)?;
    match frame.bridge.as_deref().filter(|_| pipe) {
        Some("connected") => {
            // Local child metadata never comes from a canonical WS frame.
            let mut identity: Identity = serde_json::from_slice(line)?;
            identity.api_origin = frame.api_origin;
            return Ok(Some(Incoming::Connected(identity)));
        }
        Some("fixture_startup_error") if fixture => {
            return Ok(frame.reason.map(Incoming::Disconnected));
        }
        Some("error") => {
            return Ok(Some(Incoming::Disconnected(
                frame
                    .reason
                    .as_ref()
                    .filter(|reason| {
                        reason.len() <= 80
                            && reason
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                    .map_or_else(
                        || "Gateway connection failed".into(),
                        |reason| match reason.as_str() {
                            "hermes_runtime_missing" => {
                                "Hermes isn't installed on this computer yet. Open the install guide to add it.".into()
                            }
                            "absent" => {
                                "The Hermes gateway service is stopped. Run `pantheon gateway start` in a terminal.".into()
                            }
                            _ => reason.replace('_', " "),
                        },
                    ),
            )));
        }
        _ => {}
    }
    if frame.audio_in.is_some() {
        let value: Value = serde_json::from_slice(line)?;
        return Ok(crate::voice::parse(&value).map(Incoming::Audio));
    }
    if frame.jsonrpc.as_deref() != Some("2.0") {
        return Ok(None);
    }
    match (frame.method, frame.id) {
        (Some(method), None) if method == "event" => {
            serde_json::from_value(frame.params.unwrap_or_default())
                .map(|event| Incoming::Event(event, Instant::now()))
                .map(Some)
        }
        (Some(method), Some(Value::String(id))) if id.starts_with("srq-") => {
            Ok(Some(Incoming::ServerRequest {
                id,
                method,
                params: frame.params.unwrap_or_default(),
            }))
        }
        (None, Some(Value::Number(id))) => {
            let Some(req_id) = id.as_u64() else {
                return Ok(None);
            };
            let hint = hints.and_then(|m| m.lock().ok().and_then(|mut map| map.remove(&req_id)));
            let reply = if let Some(error) = frame.error {
                refused_from_error(&error)
            } else {
                let result = frame.result.unwrap_or_default();
                match hint {
                    Some(ReplyHint::Snapshot(name)) => {
                        match serde_json::from_value::<Snapshot>(result) {
                            Ok(snapshot) => Reply::HydratedSnapshot(Box::new(
                                HydratedSnapshot::from_snapshot(snapshot),
                            )),
                            Err(_) => Reply::Refused(format!("Unexpected {name} response")),
                        }
                    }
                    None => Reply::Result(result),
                }
            };
            Ok(Some(Incoming::Reply { id: req_id, reply }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::*;

    #[test]
    fn hydration_preserves_history_count_when_display_projection_is_empty() {
        for (stored, reported, expected) in
            [(0, None, 0), (1, None, 1), (1, Some(0), 1), (0, Some(7), 7)]
        {
            let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
                "session_id": "history", "stored_session_id": "history",
                "subscription_id": "sub", "authority_epoch": 1,
                "replay_epoch": "epoch", "last_sequence": 0, "execution_generation": 0,
                "running": false, "info": {}, "message_count": reported,
                "messages": (0..stored).map(|_| serde_json::json!({"role": "user", "content": "Keep this"})).collect::<Vec<_>>(),
                "display_messages": [],
            })).unwrap();
            let hydrated = HydratedSnapshot::from_snapshot(snapshot);
            assert!(hydrated.messages.is_empty());
            assert!(hydrated.snapshot.messages.is_empty());
            assert_eq!(hydrated.snapshot.message_count, Some(expected));
        }
    }

    #[test]
    fn hydration_drops_home_digest_before_counting_and_parsing() {
        let history = json!([
            {"role": "user", "content": "First question", "archived": true},
            {"role": "assistant", "content": "New thread started", "archived": true,
             "display_kind": "home_thread_boundary", "api_content": "Private digest"},
            {"role": "assistant", "content": "Next reply"},
            {"role": "assistant", "content": "", "display_kind": "home_thread_boundary",
             "api_content": "Another private digest"}
        ]);
        for display in [Value::Null, history.clone()] {
            let snapshot: Snapshot = serde_json::from_value(json!({
                "session_id": "home", "stored_session_id": "home",
                "subscription_id": "sub", "authority_epoch": 1,
                "replay_epoch": "epoch", "last_sequence": 0, "execution_generation": 0,
                "running": false, "info": {}, "message_count": 4,
                "messages": history, "display_messages": display,
            }))
            .unwrap();
            let hydrated = HydratedSnapshot::from_snapshot(snapshot);
            assert_eq!(hydrated.snapshot.message_count, Some(2));
            assert_eq!(
                hydrated
                    .messages
                    .iter()
                    .map(Message::text)
                    .collect::<Vec<_>>(),
                ["First question", "Next reply"]
            );
            assert_eq!(
                hydrated
                    .parsed_tail
                    .iter()
                    .map(|(index, _)| *index)
                    .collect::<Vec<_>>(),
                [0, 1]
            );
        }
    }

    fn launch(first_run: bool) -> (Gateway, Receiver<Incoming>) {
        let python = if cfg!(windows) { "python" } else { "python3" };
        Gateway::launch(&Launch {
            python: python.into(),
            mode: Mode::Fixture { first_run },
            remote: None,
        })
        .expect("synthetic fixture process")
    }

    fn rpc<M: Method>(
        gateway: &mut Gateway,
        inbox: &Receiver<Incoming>,
        request: M,
    ) -> (Result<M::Reply, String>, Vec<Event>) {
        let id = gateway.request(request).unwrap();
        let mut events = Vec::new();
        loop {
            match inbox.recv_blocking().unwrap() {
                Incoming::Reply { id: got, reply } => {
                    assert_eq!(got, id);
                    return (reply.decode::<M>(), events);
                }
                Incoming::Event(event, _) => events.push(event),
                other @ Incoming::Connected(_)
                | other @ Incoming::ServerRequest { .. }
                | other @ Incoming::Disconnected(_)
                | other @ Incoming::SignInRequired
                | other @ Incoming::Audio(_) => panic!("unexpected fixture frame: {other:?}"),
            }
        }
    }

    fn configure(gateway: &mut Gateway, inbox: &Receiver<Incoming>) -> Runtime {
        let Incoming::Connected(identity) = inbox.recv_blocking().unwrap() else {
            panic!("fixture did not start");
        };
        rpc(
            gateway,
            inbox,
            Capabilities {
                desktop_local: true,
            },
        )
        .0
        .unwrap();
        let runtime = rpc(gateway, inbox, Describe {}).0.unwrap();
        assert_eq!(runtime.profile_id, identity.profile_id);
        assert_eq!(runtime.instance_id, identity.instance_id);
        assert!(runtime.session_create.gui());
        runtime
    }

    #[test]
    fn configured_chat_streams_then_resumes_and_marks_inbox() {
        let (mut gateway, inbox) = launch(false);
        let runtime = configure(&mut gateway, &inbox);
        assert!(
            rpc(&mut gateway, &inbox, SetupStatus {})
                .0
                .unwrap()
                .provider_configured
        );
        let session = rpc(
            &mut gateway,
            &inbox,
            List {
                scope: "stored",
                picker: false,
                chats_only: false,
                limit: 80,
                cursor: None,
                query: None,
                compact: false,
                if_none_match: None,
            },
        )
        .0
        .unwrap()
        .sessions
        .remove(0);
        assert!(
            rpc(
                &mut gateway,
                &inbox,
                List {
                    scope: "stored",
                    picker: false,
                    chats_only: false,
                    limit: 80,
                    cursor: None,
                    query: Some("missing term".into()),
                    compact: false,
                    if_none_match: None,
                }
            )
            .0
            .unwrap()
            .sessions
            .is_empty()
        );
        assert_eq!(
            rpc(
                &mut gateway,
                &inbox,
                List {
                    scope: "stored",
                    picker: false,
                    chats_only: false,
                    limit: 80,
                    cursor: None,
                    query: Some("checklist".into()),
                    compact: false,
                    if_none_match: None,
                }
            )
            .0
            .unwrap()
            .sessions[0]
                .session_id,
            session.session_id
        );
        let resumed = rpc(
            &mut gateway,
            &inbox,
            Resume {
                session_id: session.session_id.clone(),
                display_projection: true,
                omit_messages: false,
                display_only: false,
                include_inventory: None,
                if_none_match: None,
                after_message_count: None,
                after_display_count: None,
                prefix_etag: None,
                compact_artifacts: false,
            },
        )
        .0
        .unwrap();
        assert_eq!(resumed.display_messages.unwrap().len(), 2);
        let text = "Verify the release".to_owned();
        let (receipt, events) = rpc(
            &mut gateway,
            &inbox,
            Submit {
                session_id: session.session_id.clone(),
                input_id: "test-input".into(),
                text: text.clone(),
                typed_style: None,
                queued: None,
                attachments: Vec::new(),
                enhance: None,
                voice: None,
            },
        );
        let SubmitReply::Admission(receipt) = receipt.unwrap() else {
            panic!("admission expected")
        };
        assert_eq!(receipt.target.profile_id, runtime.profile_id);
        assert_eq!(receipt.execution_generation, Some(1));
        assert_eq!(
            events
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            [
                "message.start",
                "message.delta",
                "message.delta",
                "message.complete"
            ]
        );
        assert_eq!(
            events.last().unwrap().text("text"),
            Some("Fixture reply: Verify the release")
        );
        let replay = rpc(
            &mut gateway,
            &inbox,
            Submit {
                session_id: session.session_id.clone(),
                input_id: "test-input".into(),
                text,
                typed_style: None,
                queued: None,
                attachments: Vec::new(),
                enhance: None,
                voice: None,
            },
        );
        assert!(replay.0.is_ok() && replay.1.is_empty());
        let resumed = rpc(
            &mut gateway,
            &inbox,
            Resume {
                session_id: session.session_id.clone(),
                display_projection: true,
                omit_messages: false,
                display_only: false,
                include_inventory: None,
                if_none_match: None,
                after_message_count: None,
                after_display_count: None,
                prefix_etag: None,
                compact_artifacts: false,
            },
        )
        .0
        .unwrap();
        assert_eq!(resumed.messages.len(), 4);
        assert_eq!(resumed.last_sequence, 4);
        let final_row_id =
            events.last().unwrap().payload["persisted_turn"]["final_assistant_row_id"]
                .as_u64()
                .expect("completion identifies the saved reply");
        let display = resumed.display_messages.expect("display projection");
        assert_eq!(display.last().unwrap().row_id, Some(final_row_id));

        let first = rpc(&mut gateway, &inbox, Inbox { limit: 30 }).0.unwrap();
        assert_eq!(first.unread_count, 1);
        let receipt = rpc(
            &mut gateway,
            &inbox,
            ReadInbox {
                session_id: session.session_id.clone(),
                read: true,
            },
        )
        .0
        .unwrap();
        assert!(!receipt.unread);
        rpc(
            &mut gateway,
            &inbox,
            Detach {
                session_id: session.session_id.clone(),
                subscription_id: resumed.subscription_id,
            },
        )
        .0
        .unwrap();
        assert!(
            rpc(
                &mut gateway,
                &inbox,
                Submit {
                    session_id: session.session_id,
                    input_id: "detached".into(),
                    text: "Detached".into(),
                    typed_style: None,
                    queued: None,
                    attachments: Vec::new(),
                    enhance: None,
                    voice: None,
                }
            )
            .0
            .is_err()
        );
        drop(gateway);
        assert!(matches!(
            inbox.recv_blocking().unwrap(),
            Incoming::Disconnected(_)
        ));
    }

    #[test]
    fn writing_style_setting_shares_the_owner_toggle_and_preview() {
        let (mut gateway, inbox) = launch(true);
        let runtime = configure(&mut gateway, &inbox);
        assert!(
            runtime
                .capabilities
                .iter()
                .any(|cap| cap == WRITING_STYLE_CAPABILITY)
        );
        let read = |gateway: &mut Gateway| {
            rpc(
                gateway,
                &inbox,
                ReadWritingStyle {
                    key: WRITING_STYLE_KEY,
                },
            )
            .0
            .unwrap()
        };
        let current = read(&mut gateway);
        assert!(current.value);
        assert_eq!(
            current.rules().collect::<Vec<_>>(),
            ["Use natural contractions."]
        );
        for enabled in [false, true] {
            let saved = rpc(
                &mut gateway,
                &inbox,
                SetWritingStyle {
                    key: WRITING_STYLE_KEY,
                    value: enabled,
                },
            )
            .0
            .unwrap();
            assert_eq!(saved.value, enabled);
            let current = read(&mut gateway);
            assert_eq!(current.value, enabled);
            assert_eq!(current.rules().next().is_some(), enabled);
        }
    }

    #[test]
    fn intro_controls_use_scoped_gateway_values_and_fenced_session_effort() {
        let (mut gateway, inbox) = launch(true);
        let runtime = configure(&mut gateway, &inbox);
        assert!(runtime.session_create.allows("reasoning"));
        assert_eq!(
            rpc(
                &mut gateway,
                &inbox,
                ReadReasoning {
                    key: ReasoningKey::Reasoning
                }
            )
            .0
            .unwrap()
            .value,
            Effort::Medium
        );
        assert_eq!(
            rpc(
                &mut gateway,
                &inbox,
                SetApprovalMode {
                    key: ApprovalKey::Mode,
                    value: ApprovalMode::Manual
                }
            )
            .0
            .unwrap()
            .value,
            ApprovalMode::Manual
        );
        assert_eq!(
            rpc(
                &mut gateway,
                &inbox,
                ReadApprovalMode {
                    key: ApprovalKey::Mode
                }
            )
            .0
            .unwrap()
            .value,
            ApprovalMode::Manual
        );
        assert!(!rpc(&mut gateway, &inbox, ReadMetrics {}).0.unwrap().decided);
        let consent = rpc(
            &mut gateway,
            &inbox,
            SetMetrics {
                enabled: true,
                send: true,
                first_run: true,
            },
        )
        .0
        .unwrap();
        assert!(consent.decided && consent.enabled && consent.send);
        let consent = rpc(
            &mut gateway,
            &inbox,
            SetMetrics {
                enabled: false,
                send: false,
                first_run: false,
            },
        )
        .0
        .unwrap();
        assert!(consent.decided && !consent.enabled && !consent.send);
        let session = rpc(
            &mut gateway,
            &inbox,
            Create {
                source: "gui",
                request_id: "controls-create".into(),
                client: None,
                reasoning: Some(Effort::High),
                model: None,
            },
        )
        .0
        .unwrap();
        assert_eq!(session.info.reasoning_effort.as_deref(), Some("high"));
        let sid = session.session_id;
        let edit = |revision| SetReasoning {
            session_id: sid.clone(),
            request_id: format!("controls-{revision}"),
            expected_revision: revision,
            expected_generation: session.execution_generation,
            operation: ReasoningKey::Reasoning,
            payload: ReasoningChange {
                effort: Effort::Low,
            },
        };
        let receipt = rpc(&mut gateway, &inbox, edit(session.revision.unwrap()))
            .0
            .unwrap();
        assert_eq!(
            (
                receipt.session_id.as_str(),
                receipt.revision,
                receipt.effort
            ),
            (sid.as_str(), 1, Effort::Low)
        );
        assert!(rpc(&mut gateway, &inbox, edit(4)).0.is_err());
        let resumed = rpc(
            &mut gateway,
            &inbox,
            Resume {
                session_id: sid,
                display_projection: true,
                omit_messages: false,
                display_only: false,
                include_inventory: None,
                if_none_match: None,
                after_message_count: None,
                after_display_count: None,
                prefix_etag: None,
                compact_artifacts: false,
            },
        )
        .0
        .unwrap();
        assert_eq!(resumed.info.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(
            rpc(
                &mut gateway,
                &inbox,
                ReadReasoning {
                    key: ReasoningKey::Reasoning
                }
            )
            .0
            .unwrap()
            .value,
            Effort::Medium
        );
    }

    #[test]
    fn first_run_creates_gui_chat_and_fences_approval_and_interrupt() {
        let (mut gateway, inbox) = launch(true);
        configure(&mut gateway, &inbox);
        let profiles = rpc(
            &mut gateway,
            &inbox,
            Profiles {
                include_sessions: false,
            },
        )
        .0
        .unwrap();
        assert_eq!(profiles.profiles.len(), 1);
        assert_eq!(profiles.profiles[0].model.as_deref(), Some("mock-model"));
        let history = rpc(
            &mut gateway,
            &inbox,
            List {
                scope: "stored",
                picker: false,
                chats_only: false,
                limit: 80,
                cursor: None,
                query: None,
                compact: false,
                if_none_match: None,
            },
        )
        .0
        .unwrap();
        assert!(history.sessions.is_empty());
        assert!(
            rpc(&mut gateway, &inbox, Onboarding { sessionless: true })
                .0
                .unwrap()
                .run
        );
        assert!(
            !rpc(
                &mut gateway,
                &inbox,
                FinishGuide {
                    sessionless: true,
                    run: false
                }
            )
            .0
            .unwrap()
            .run
        );
        let session = rpc(
            &mut gateway,
            &inbox,
            Create {
                source: "gui",
                request_id: "test-create".into(),
                client: Some(ClientIdentity {
                    name: "test",
                    version: "0.1.0",
                }),
                reasoning: None,
                model: None,
            },
        )
        .0
        .unwrap();
        let sid = session.session_id;
        let (_, events) = rpc(
            &mut gateway,
            &inbox,
            Submit {
                session_id: sid.clone(),
                input_id: "ask".into(),
                text: "fixture approval".into(),
                typed_style: None,
                queued: None,
                attachments: Vec::new(),
                enhance: None,
                voice: None,
            },
        );
        let prompt: PendingPrompt = serde_json::from_value(
            events
                .into_iter()
                .find(|event| event.kind == "approval.request")
                .unwrap()
                .payload,
        )
        .unwrap();
        assert_eq!(prompt.kind, PromptKind::Approval);
        assert!(
            rpc(
                &mut gateway,
                &inbox,
                Approve {
                    session_id: sid.clone(),
                    execution_generation: 0,
                    prompt_id: prompt.prompt_id.clone(),
                    choice: "once".into(),
                }
            )
            .0
            .is_err()
        );
        let (answer, events) = rpc(
            &mut gateway,
            &inbox,
            Approve {
                session_id: sid.clone(),
                execution_generation: prompt.execution_generation,
                prompt_id: prompt.prompt_id,
                choice: "once".into(),
            },
        );
        assert_eq!(answer.unwrap().status, "resolved");
        assert_eq!(events[0].kind, "approval.settled");

        let (_, events) = rpc(
            &mut gateway,
            &inbox,
            Submit {
                session_id: sid.clone(),
                input_id: "clarify".into(),
                text: "fixture clarify".into(),
                typed_style: None,
                queued: None,
                attachments: Vec::new(),
                enhance: None,
                voice: None,
            },
        );
        let clarification: PendingPrompt = serde_json::from_value(
            events
                .into_iter()
                .find(|event| event.kind == "clarify.request")
                .unwrap()
                .payload,
        )
        .unwrap();
        assert_eq!(clarification.kind, PromptKind::Clarify);
        assert_eq!(
            rpc(
                &mut gateway,
                &inbox,
                Clarify {
                    session_id: sid.clone(),
                    execution_generation: clarification.execution_generation,
                    prompt_id: clarification.prompt_id,
                    answer: "Preview".into(),
                }
            )
            .0
            .unwrap()
            .status,
            "resolved"
        );

        rpc(
            &mut gateway,
            &inbox,
            Submit {
                session_id: sid.clone(),
                input_id: "hold".into(),
                text: "fixture hold".into(),
                typed_style: None,
                queued: None,
                attachments: Vec::new(),
                enhance: None,
                voice: None,
            },
        )
        .0
        .unwrap();
        let (receipt, events) = rpc(
            &mut gateway,
            &inbox,
            Interrupt {
                session_id: sid,
                execution_generation: 3,
            },
        );
        assert_eq!(receipt.unwrap().execution_state, "idle");
        assert_eq!(events.last().unwrap().text("status"), Some("interrupted"));
    }

    #[test]
    fn direct_hydration_bypasses_dom_and_preparses_tail() {
        let mut map = HashMap::new();
        map.insert(42u64, ReplyHint::Snapshot("session.resume"));
        let hints = Mutex::new(map);
        let snap_line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 42,
            "result": {
                "session_id": "sess-fast",
                "stored_session_id": "sess-fast",
                "subscription_id": "sub-1",
                "authority_epoch": 1,
                "replay_epoch": "ep-1",
                "last_sequence": 2,
                "execution_generation": 1,
                "running": false,
                "pending": [],
                "prompts": [],
                "messages": [
                    {"role": "user", "content": "hello"},
                    {"role": "assistant", "content": "```rust\nfn hi() {}\n```"}
                ],
                "display_messages": [
                    {"role": "user", "content": "hello"},
                    {"role": "assistant", "content": "```rust\nfn hi() {}\n```"}
                ],
                "info": {"title": "Fast Chat"}
            }
        })
        .to_string();
        assert_eq!(peek_jsonrpc_reply_id(snap_line.as_bytes()), Some(42));
        let incoming =
            decode_with_hints(snap_line.as_bytes(), Some(&hints)).expect("hydrated snapshot");
        match incoming {
            Some(Incoming::Reply {
                id: 42,
                reply: Reply::HydratedSnapshot(hydrated),
            }) => {
                assert_eq!(hydrated.snapshot.session_id, "sess-fast");
                assert_eq!(hydrated.messages.len(), 2);
                assert_eq!(hydrated.parsed_tail.len(), 2);
                assert_eq!(hydrated.artifacts.len(), 1);
            }
            other => panic!("expected HydratedSnapshot, got {other:?}"),
        }
        assert!(!hints.lock().unwrap().contains_key(&42));

        // The same reply without hints decodes to the generic result, which hydrates to the same tile.
        let plain = decode(snap_line.as_bytes(), false).expect("plain decode");
        let Some(Incoming::Reply { reply, .. }) = plain else {
            panic!("expected a reply")
        };
        let hydrated = reply
            .into_hydrated_snapshot("session.resume")
            .expect("hydrates");
        assert_eq!(hydrated.messages.len(), 2);
        assert_eq!(hydrated.artifacts.len(), 1);
        // A malformed snapshot is refused with the method's own message, as `decode` said it.
        let mut map = HashMap::new();
        map.insert(7u64, ReplyHint::Snapshot("session.resume"));
        let hints = Mutex::new(map);
        let bad = br#"{"jsonrpc":"2.0","id":7,"result":{"session_id":3}}"#;
        match decode_with_hints(bad, Some(&hints)).expect("frame") {
            Some(Incoming::Reply {
                id: 7,
                reply: Reply::Refused(reason),
            }) => assert_eq!(reason, "Unexpected session.resume response"),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}
