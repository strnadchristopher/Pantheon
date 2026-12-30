use super::auth::{Failure, SharedSession};
use crate::{
    gateway::{Incoming, Reply, ReplyHint, decode, decode_with_hints},
    wire::Identity,
};
use async_channel::{Receiver, Sender};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::{
    task::JoinSet,
    time::{Duration, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use url::Url;

const FRAME_LIMIT: usize = 8 * 1024 * 1024;
const BACKLOG_BYTES: usize = 64 * 1024 * 1024;
const PROTOCOL: &str = "hermes-gateway-v1";
const WIRE_COMPRESSION_HEADER: &str = "X-Hermes-Wire-Compression";
const WIRE_COMPRESSION_ALGO: &str = "deflate-stream";
/// Something must be in flight for the kernel to notice that a link died.
const PING_EVERY: Duration = Duration::from_secs(5);
/// How long the peer's kernel may leave sent bytes unacknowledged.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const UNACKED_LIMIT: Duration = Duration::from_secs(10);
/// Pongs come from the gateway's event loop, which can stall for tens of seconds
/// on a healthy link, so silence alone gets much longer than a missing ACK.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);
const DEFLATE_SYNC_TAIL: [u8; 4] = [0x00, 0x00, 0xff, 0xff];

/// Persistent raw-deflate (RFC 1951, wbits=-15) bidirectional WS frame codec.
pub(crate) struct DeflateStreamCodec {
    encoder: Compress,
    decoder: Decompress,
}

impl DeflateStreamCodec {
    pub(crate) fn new() -> Self {
        Self {
            encoder: Compress::new(Compression::default(), false),
            decoder: Decompress::new(false),
        }
    }

    pub(crate) fn encode(&mut self, text: &str) -> Result<Vec<u8>, Failure> {
        let input = text.as_bytes();
        let mut out = Vec::with_capacity(input.len() / 2 + 16);
        out.push(0x01);
        let mut offset = 0;
        let mut buf = [0u8; 4096];
        loop {
            let before_in = self.encoder.total_in();
            let before_out = self.encoder.total_out();
            let status = self
                .encoder
                .compress(&input[offset..], &mut buf, FlushCompress::Sync)
                .map_err(|_| Failure::InvalidResponse)?;
            let consumed = (self.encoder.total_in() - before_in) as usize;
            let produced = (self.encoder.total_out() - before_out) as usize;
            offset += consumed;
            out.extend_from_slice(&buf[..produced]);
            if offset >= input.len() && produced < buf.len() && status != flate2::Status::BufError {
                break;
            }
            if consumed == 0 && produced == 0 {
                break;
            }
        }
        if out.len() >= 5 && out.ends_with(&DEFLATE_SYNC_TAIL) {
            out.truncate(out.len() - 4);
        }
        Ok(out)
    }

    pub(crate) fn decode(&mut self, frame: &[u8]) -> Result<String, Failure> {
        if frame.first() != Some(&0x01) {
            return Err(Failure::InvalidResponse);
        }
        let mut input = Vec::with_capacity(frame.len() - 1 + 4);
        input.extend_from_slice(&frame[1..]);
        input.extend_from_slice(&DEFLATE_SYNC_TAIL);
        let mut out = Vec::with_capacity(frame.len() * 3);
        let mut offset = 0;
        let mut buf = [0u8; 8192];
        loop {
            let before_in = self.decoder.total_in();
            let before_out = self.decoder.total_out();
            let status = self
                .decoder
                .decompress(&input[offset..], &mut buf, FlushDecompress::Sync)
                .map_err(|_| Failure::InvalidResponse)?;
            let consumed = (self.decoder.total_in() - before_in) as usize;
            let produced = (self.decoder.total_out() - before_out) as usize;
            offset += consumed;
            if out.len() + produced > FRAME_LIMIT {
                return Err(Failure::InvalidResponse);
            }
            out.extend_from_slice(&buf[..produced]);
            if offset >= input.len() && produced < buf.len() && status != flate2::Status::BufError {
                break;
            }
            if consumed == 0 && produced == 0 {
                if offset < input.len() {
                    return Err(Failure::InvalidResponse);
                }
                break;
            }
        }
        String::from_utf8(out).map_err(|_| Failure::InvalidResponse)
    }
}

struct Stats {
    started: Instant,
    last_frame: Instant,
    messages: u64,
    running: BTreeSet<String>,
    backlog: usize,
}
impl Stats {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            last_frame: now,
            messages: 0,
            running: BTreeSet::new(),
            backlog: 0,
        }
    }
    fn observe(&mut self, value: &Value) {
        self.messages += 1;
        self.last_frame = Instant::now();
        let payload = if value["method"] == "event" {
            &value["params"]
        } else {
            &value["result"]
        };
        if let Some(sid) = payload["session_id"].as_str() {
            if payload["type"] == "message.start" || payload["running"] == true {
                self.running.insert(sid.to_owned());
            } else if payload["type"] == "message.complete" || payload["running"] == false {
                self.running.remove(sid);
            }
        }
    }
    fn observe_incoming(&mut self, frame: &Incoming) {
        self.messages += 1;
        self.last_frame = Instant::now();
        match frame {
            Incoming::Event(event, _) => {
                if let Some(sid) = event.session_id.as_deref() {
                    if event.kind == "message.start" {
                        self.running.insert(sid.to_owned());
                    } else if event.kind == "message.complete" {
                        self.running.remove(sid);
                    }
                }
            }
            Incoming::Reply {
                reply: Reply::HydratedSnapshot(hydrated),
                ..
            } => {
                let sid = &hydrated.snapshot.session_id;
                if !sid.is_empty() {
                    if hydrated.snapshot.running {
                        self.running.insert(sid.clone());
                    } else {
                        self.running.remove(sid);
                    }
                }
            }
            Incoming::Reply {
                reply: Reply::Result(payload),
                ..
            } => {
                if let Some(sid) = payload["session_id"].as_str() {
                    if payload["running"] == true {
                        self.running.insert(sid.to_owned());
                    } else if payload["running"] == false {
                        self.running.remove(sid);
                    }
                }
            }
            Incoming::Connected(_)
            | Incoming::Reply { .. }
            | Incoming::ServerRequest { .. }
            | Incoming::Disconnected(_)
            | Incoming::SignInRequired
            | Incoming::Audio(_) => {}
        }
    }
}

#[derive(Clone)]
pub struct Remote {
    pub base: String,
    pub session: SharedSession,
    pub diagnostics: Option<PathBuf>,
}

/// Cancellation is owned by Gateway, not by any detached runtime thread.
/// The Tokio runtime is private: no dependency on GPUI's platform executor.
pub fn launch(remote: Remote) -> (Sender<String>, Receiver<Incoming>, Sender<()>) {
    launch_with_hints(remote, Arc::new(Mutex::new(HashMap::new())))
}

pub(crate) fn launch_with_hints(
    remote: Remote,
    hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
) -> (Sender<String>, Receiver<Incoming>, Sender<()>) {
    let (outgoing, outgoing_rx) = async_channel::bounded(64);
    let (incoming, incoming_rx) = async_channel::bounded(256);
    let (cancel, cancelled) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let stats = Arc::new(Mutex::new(Stats::new()));
        let result = match runtime {
            Ok(runtime) => runtime.block_on(async {
                tokio::select! {
                    _ = cancelled.recv() => Ok(()),
                    result = run(&remote, outgoing_rx, incoming.clone(), stats.clone(), hints) => result,
                }
            }),
            Err(_) => Err(Failure::Network),
        };
        if let Err(error) = result {
            diagnostic(&remote, error, &stats.lock().unwrap());
            let frame = if error == Failure::SignInRequired {
                Incoming::SignInRequired
            } else {
                Incoming::Disconnected(error.message().into())
            };
            // A dropped UI must also terminate a transport blocked on delivery.
            let _ = incoming.send_blocking(frame);
        }
    });
    (outgoing, incoming_rx, cancel)
}

fn diagnostic(remote: &Remote, error: Failure, stats: &Stats) {
    use std::io::Write;
    let Some(path) = &remote.diagnostics else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        // Never record URLs, headers, token responses or message bodies.
        let now = Instant::now();
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(
            file,
            "{timestamp} remote transport closed category={error:?} age_s={:.3} in_flight_turn={} messages={} frame_backlog={} last_frame_age_s={:.3}",
            now.duration_since(stats.started).as_secs_f64(),
            !stats.running.is_empty(),
            stats.messages,
            stats.backlog,
            now.duration_since(stats.last_frame).as_secs_f64()
        );
    }
}

pub fn ws_request(
    base: &str,
    ticket: &str,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, Failure> {
    let mut url = Url::parse(&format!("{base}/api/ws")).map_err(|_| Failure::InvalidResponse)?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|_| Failure::InvalidResponse)?;
    // Electron uses ?ticket=; the server also accepts the canonical ticket
    // subprotocol used by its other native clients. No bearer in a URL/log.
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| Failure::InvalidResponse)?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("{PROTOCOL}, hermes-gateway-ticket.{ticket}")
            .parse()
            .map_err(|_| Failure::InvalidResponse)?,
    );
    request.headers_mut().insert(
        WIRE_COMPRESSION_HEADER,
        WIRE_COMPRESSION_ALGO
            .parse()
            .map_err(|_| Failure::InvalidResponse)?,
    );
    Ok(request)
}

/// Fails the socket once sent bytes go unacknowledged for `UNACKED_LIMIT`. A busy
/// gateway's kernel still acknowledges, so this only sees a dead link. Best effort:
/// without it (Windows, or a refused option) `SILENCE_LIMIT` still applies.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn drop_dead_link(tcp: &tokio::net::TcpStream) {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    let (option, limit) = (
        libc::TCP_USER_TIMEOUT,
        UNACKED_LIMIT.as_millis() as libc::c_int,
    );
    // TCP_RXT_CONNDROPTIME in <netinet/tcp.h>, in seconds.
    #[cfg(target_os = "macos")]
    let (option, limit) = (0x80, UNACKED_LIMIT.as_secs() as libc::c_int);
    // SAFETY: the descriptor is open for the whole call, and the pointer and
    // length describe one live c_int, which is what both options take.
    unsafe {
        libc::setsockopt(
            tcp.as_raw_fd(),
            libc::IPPROTO_TCP,
            option,
            (&raw const limit).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn drop_dead_link(_: &tokio::net::TcpStream) {}

async fn run(
    remote: &Remote,
    outgoing: Receiver<String>,
    incoming: Sender<Incoming>,
    stats: Arc<Mutex<Stats>>,
    hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
) -> Result<(), Failure> {
    let ticket = remote.session.lock().await.ticket().await?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(FRAME_LIMIT))
        .max_frame_size(Some(FRAME_LIMIT));
    let (mut socket, response) = timeout(
        Duration::from_secs(15),
        connect_async_with_config(ws_request(&remote.base, &ticket)?, Some(config), false),
    )
    .await
    .map_err(|_| Failure::Network)?
    // Only the authenticated ticket mint establishes sign-in-required. A
    // refused upgrade can be a consumed/expired one-use ticket: the workspace
    // must reconnect with a fresh ticket rather than latch a valid login out.
    .map_err(|_| Failure::Network)?;
    match socket.get_ref() {
        MaybeTlsStream::Plain(tcp) => drop_dead_link(tcp),
        MaybeTlsStream::Rustls(tls) => drop_dead_link(tls.get_ref().0),
        _ => {}
    }
    if response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        != Some(PROTOCOL)
    {
        return Err(Failure::InvalidResponse);
    }
    let mut codec = response
        .headers()
        .get(WIRE_COMPRESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case(WIRE_COMPRESSION_ALGO))
        .then(DeflateStreamCodec::new);
    let describe_req =
        json!({"jsonrpc":"2.0","id":0,"method":"runtime.describe","params":{}}).to_string();
    let describe_msg = wire_message(codec.as_mut(), describe_req)?;
    socket
        .send(describe_msg)
        .await
        .map_err(|_| Failure::Network)?;

    // A dedicated delivery queue keeps socket reads/control frames independent
    // of the UI's batched drain, with the same byte/frame bounds as local mode.
    let (spool, queued) = async_channel::bounded::<(Incoming, usize)>(8192);
    let bytes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let draining = bytes.clone();
    let delivery = async {
        while let Ok((frame, size)) = queued.recv().await {
            incoming.send(frame).await.map_err(|_| Failure::Network)?;
            draining.fetch_sub(size, std::sync::atomic::Ordering::Relaxed);
            stats.lock().unwrap().backlog -= 1;
        }
        Ok::<(), Failure>(())
    };
    let reader = async {
        let mut identity = false;
        let mut pending_identity: Option<Identity> = None;
        let mut cached_describe: Option<Value> = None;
        let mut cached_profiles: Option<Value> = None;
        let mut profile_name = String::new();
        let mut profile_id = String::new();
        let mut early = Vec::new();
        let mut early_bytes = 0;
        let bootstrap_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        let mut last_frame = Instant::now();
        let mut reads = JoinSet::new();
        let enqueue = |frame, size| {
            let used = bytes.fetch_add(size, std::sync::atomic::Ordering::Relaxed);
            if used + size > BACKLOG_BYTES || spool.try_send((frame, size)).is_err() {
                return Err(Failure::InvalidResponse);
            }
            stats.lock().unwrap().backlog += 1;
            Ok(())
        };
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(bootstrap_deadline), if !identity => return Err(Failure::InvalidResponse),
                _ = ping.tick() => {
                    if last_frame.elapsed() > SILENCE_LIMIT { return Err(Failure::Network); }
                    socket.send(Message::Ping(Vec::new().into())).await.map_err(|_| Failure::Network)?;
                }
                frame = socket.next() => {
                    let frame = frame.ok_or(Failure::Network)?.map_err(|_| Failure::Network)?;
                    last_frame = Instant::now();
                    let decoded_payload: Option<String> = match frame {
                        Message::Text(text) => Some(text.to_string()),
                        Message::Binary(data) => {
                            let Some(c) = codec.as_mut() else {
                                return Err(Failure::InvalidResponse);
                            };
                            Some(c.decode(&data)?)
                        }
                        Message::Ping(data) => {
                            socket.send(Message::Pong(data)).await.map_err(|_| Failure::Network)?;
                            None
                        }
                        Message::Close(_) => return Err(Failure::Network),
                        _ => None,
                    };
                    if let Some(payload_text) = decoded_payload {
                        for line in payload_text.lines() {
                            if line.is_empty() { continue; }
                            // Fast single-pass decode once attached: avoids parsing large
                            // session.resume frames into a throwaway serde_json::Value before
                            // hydrating into Snapshot on the reader thread.
                            if identity && !line.contains("\"audio_in\"") {
                                if !line.contains("\"jsonrpc\"") {
                                    return Err(Failure::InvalidResponse);
                                }
                                let decoded = decode_with_hints(line.as_bytes(), Some(&hints))
                                    .map_err(|_| Failure::InvalidResponse)?;
                                if let Some(frame) = decoded {
                                    stats.lock().unwrap().observe_incoming(&frame);
                                    enqueue(frame, line.len())?;
                                } else {
                                    let value: Value = serde_json::from_str(line).map_err(|_| Failure::InvalidResponse)?;
                                    if value["jsonrpc"] != "2.0" { return Err(Failure::InvalidResponse); }
                                    stats.lock().unwrap().observe(&value);
                                }
                                continue;
                            }
                            let value: Value = serde_json::from_str(line).map_err(|_| Failure::InvalidResponse)?;
                            if identity && value.get("audio_in").is_some() {
                                if let Some(audio) = crate::voice::parse(&value) {
                                    enqueue(Incoming::Audio(audio), line.len())?;
                                }
                                continue;
                            }
                            if value["jsonrpc"] != "2.0" { return Err(Failure::InvalidResponse); }
                            stats.lock().unwrap().observe(&value);
                            if value["id"] == 0 && !identity {
                                let id: Identity = serde_json::from_value(value["result"].clone()).map_err(|_| Failure::InvalidResponse)?;
                                if id.profile_id.is_empty() || id.instance_id.is_empty() { return Err(Failure::InvalidResponse); }
                                cached_describe = Some(value["result"].clone());
                                pending_identity = Some(id);
                                let prof_req = json!({"jsonrpc":"2.0","id":"gpui-profile","method":"profiles.list","params":{"include_sessions":false}}).to_string();
                                let prof_msg = wire_message(codec.as_mut(), prof_req)?;
                                socket.send(prof_msg).await.map_err(|_| Failure::Network)?;
                            } else if value["id"] == "gpui-profile" && !identity {
                                let mut id = pending_identity.take().ok_or(Failure::InvalidResponse)?;
                                id.api_origin = Some(remote.base.clone());
                                cached_profiles = Some(value["result"].clone());
                                let profiles: crate::wire::ProfilePage = serde_json::from_value(value["result"].clone()).map_err(|_| Failure::InvalidResponse)?;
                                profile_name = profiles.profiles.into_iter().find(|row| row.path.as_deref() == Some(&id.profile_id))
                                    .map(|row| row.name).ok_or(Failure::InvalidResponse)?;
                                identity = true;
                                profile_id = id.profile_id.clone();
                                enqueue(Incoming::Connected(id), line.len())?;
                                for (frame, size) in early.drain(..) { enqueue(frame, size)?; }
                            } else if let Some(frame) = decode_with_hints(line.as_bytes(), Some(&hints)).map_err(|_| Failure::InvalidResponse)? {
                                if identity { enqueue(frame, line.len())?; }
                                else {
                                    early_bytes += line.len();
                                    if early_bytes > BACKLOG_BYTES || early.len() >= 8192 { return Err(Failure::InvalidResponse); }
                                    early.push((frame, line.len()));
                                }
                            }
                        }
                    }
                }
                frame = outgoing.recv(), if identity => {
                    let frame = frame.map_err(|_| Failure::Network)?;
                    let value: Value = serde_json::from_str(&frame).map_err(|_| Failure::InvalidResponse)?;
                    // One-shot dedup of workspace's immediate post-connect runtime.describe and profiles.list
                    // using the exact responses bootstrap already received on this socket.
                    if value["method"] == "runtime.describe"
                        && value["params"].as_object().is_some_and(|m| m.is_empty())
                        && let Some(id) = value["id"].as_u64()
                        && let Some(result) = cached_describe.take()
                    {
                        enqueue(Incoming::Reply { id, reply: crate::gateway::Reply::Result(result) }, 64)?;
                        continue;
                    }
                    if value["method"] == "profiles.list"
                        && value["params"]["include_sessions"] == false
                        && value["params"].as_object().is_some_and(|m| m.len() == 1)
                        && let Some(id) = value["id"].as_u64()
                        && let Some(result) = cached_profiles.take()
                    {
                        enqueue(Incoming::Reply { id, reply: crate::gateway::Reply::Result(result) }, 64)?;
                        continue;
                    }
                    if value.get("native_plugin").is_some() {
                        // Quota remains a fixed CLI capability; REST stays in its plugin namespace.
                        match plugin_frame(&value, &profile_name, &profile_id) {
                            Ok(Some(frame)) => {
                                let text = frame.to_string();
                                let msg = wire_message(codec.as_mut(), text)?;
                                socket.send(msg).await.map_err(|_| Failure::Network)?;
                            }
                            Ok(None) if reads.len() < 4 => {
                                let session = remote.session.clone();
                                let profile = profile_name.clone();
                                reads.spawn(async move { plugin_http(session, value, &profile).await });
                            }
                            Ok(None) => enqueue(Incoming::Reply { id: value["id"].as_u64().ok_or(Failure::InvalidResponse)?,
                                reply: crate::gateway::Reply::Refused("gateway_busy".into()) }, 64)?,
                            Err(_) => enqueue(Incoming::Reply { id: value["id"].as_u64().ok_or(Failure::InvalidResponse)?,
                                reply: crate::gateway::Reply::Refused("plugin_request_refused".into()) }, 64)?,
                        }
                    } else if ["http_get", "http_post", "http_put", "http_delete"].iter().any(|verb| value.get(*verb).is_some()) {
                        if reads.len() >= 4 {
                            enqueue(crate::gateway::Incoming::Reply { id: value["id"].as_u64().ok_or(Failure::InvalidResponse)?,
                                reply: crate::gateway::Reply::Refused("gateway busy".into()) }, 64)?;
                        } else {
                            let session = remote.session.clone();
                            let profile = profile_name.clone();
                            reads.spawn(async move { workflow(session, value, &profile).await });
                        }
                    } else {
                        let msg = wire_message(codec.as_mut(), frame)?;
                        socket.send(msg).await.map_err(|_| Failure::Network)?;
                    }
                }
                reply = reads.join_next(), if !reads.is_empty() => {
                    let (_, reply) = reply.ok_or(Failure::Network)?.map_err(|_| Failure::Network)??;
                    let text = reply.to_string();
                    if let Some(frame) = decode(text.as_bytes(), false).map_err(|_| Failure::InvalidResponse)? {
                        enqueue(frame, text.len())?;
                    }
                }
            }
        }
    };
    tokio::pin!(delivery, reader);
    let result =
        tokio::select! { result = &mut delivery => return result, result = &mut reader => result };
    // Preserve events already read before reporting loss, so completions beat
    // disconnection just as they do on the local pipe. Cancellation aborts this.
    spool.close();
    let _ = delivery.await;
    result
}

/// REST requests use the same namespace boundary as Electron's pluginRest.
/// No plugin-supplied origin, profile or arbitrary RPC/CLI method is accepted.
pub(crate) fn plugin_frame(
    frame: &Value,
    profile: &str,
    profile_id: &str,
) -> Result<Option<Value>, Failure> {
    let request = &frame["native_plugin"];
    let route = &request["route"];
    let timeout = request
        .get("timeout_secs")
        .map_or(Some(30), Value::as_u64)
        .ok_or(Failure::InvalidResponse)?;
    if request["scope"]["profile"] != profile_id || !(1..=180).contains(&timeout) {
        return Err(Failure::InvalidResponse);
    }
    if route["kind"] == "rest" || route["kind"] == "python" {
        plugin_route(frame, profile)?;
        return Ok(None);
    }
    if request["plugin"] != "quota" || route["kind"] != "quota" {
        return Err(Failure::InvalidResponse);
    }
    let argv = if route["refresh"].as_bool().ok_or(Failure::InvalidResponse)? {
        json!(["--profile", profile, "quota", "refresh"])
    } else {
        json!([
            "--profile",
            profile,
            "quota",
            "status",
            "--json",
            "--cached"
        ])
    };
    Ok(Some(
        json!({"jsonrpc":"2.0","id":frame["id"],"method":"cli.exec","params":{"argv":argv,"timeout":timeout}}),
    ))
}

pub(crate) fn plugin_route(
    frame: &Value,
    profile: &str,
) -> Result<(reqwest::Method, String, Option<Value>), Failure> {
    let request = &frame["native_plugin"];
    let plugin = request["plugin"].as_str().ok_or(Failure::InvalidResponse)?;
    let route = &request["route"];
    if route["kind"] == "python" {
        if !hermes_native_plugin::valid_id(plugin) || route["body"].to_string().len() > 512 * 1024 {
            return Err(Failure::InvalidResponse);
        }
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("profile", profile)
            .finish();
        return Ok((
            reqwest::Method::POST,
            format!("/api/native-plugins/{plugin}/call?{query}"),
            Some(route["body"].clone()),
        ));
    }
    let path = route["path"].as_str().ok_or(Failure::InvalidResponse)?;
    if !hermes_native_plugin::valid_id(plugin) || route["kind"] != "rest" {
        return Err(Failure::InvalidResponse);
    }
    hermes_native_plugin::validate_path(path).map_err(|_| Failure::InvalidResponse)?;
    let verb = route["verb"].as_str().ok_or(Failure::InvalidResponse)?;
    if !matches!(verb, "GET" | "PUT" | "POST" | "DELETE") {
        return Err(Failure::InvalidResponse);
    }
    let (pathname, query) = path.split_once('?').unwrap_or((path, ""));
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        params.append_pair(&key, &value);
    }
    params.append_pair("profile", profile);
    let body = (verb != "GET").then(|| route["body"].clone());
    if body
        .as_ref()
        .is_some_and(|b| b.to_string().len() > 32 * 1024)
    {
        return Err(Failure::InvalidResponse);
    }
    Ok((
        reqwest::Method::from_bytes(verb.as_bytes()).map_err(|_| Failure::InvalidResponse)?,
        format!("/api/plugins/{plugin}{pathname}?{}", params.finish()),
        body,
    ))
}

/// A frame as the socket sends it: compressed when a codec was negotiated.
pub(crate) fn wire_message(
    codec: Option<&mut DeflateStreamCodec>,
    text: String,
) -> Result<Message, Failure> {
    Ok(match codec {
        Some(codec) => Message::Binary(codec.encode(&text)?.into()),
        None => Message::Text(text.into()),
    })
}

/// The error code a plugin request reports, `fallback` for failures with none of their own.
pub(crate) fn plugin_error_code(
    error: &Failure,
    frame: &Value,
    fallback: &'static str,
) -> &'static str {
    let genui_board = || {
        frame["native_plugin"]["plugin"] == "hermes-genui"
            && frame["native_plugin"]["route"]["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("/blocks/"))
    };
    match error {
        Failure::Http(403) => "plugin_disabled",
        Failure::Http(404) if genui_board() => "board_unavailable",
        Failure::Http(404) => "plugin_unavailable",
        Failure::Http(405) => "plugin_route_unavailable",
        Failure::Http(502) => "plugin_failed",
        Failure::Http(504) => "plugin_timeout",
        _ => fallback,
    }
}

async fn plugin_http(
    session: SharedSession,
    frame: Value,
    profile: &str,
) -> Result<(u64, Value), Failure> {
    let id = frame["id"].as_u64().ok_or(Failure::InvalidResponse)?;
    let (method, path, body) = plugin_route(&frame, profile)?;
    let seconds = frame["native_plugin"]["timeout_secs"]
        .as_u64()
        .unwrap_or(30);
    let result = timeout(Duration::from_secs(seconds), async {
        super::auth::Session::plugin_request(session, method, &path, body.as_ref()).await
    })
    .await
    .unwrap_or(Err(Failure::Network));
    let reply = match result {
        Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
        Err(Failure::SignInRequired) => return Err(Failure::SignInRequired),
        Err(error) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,
            "message":plugin_error_code(&error, &frame, "plugin_load_failed")}}),
    };
    Ok((id, reply))
}

pub(crate) fn workflow_route(
    frame: &Value,
    profile: &str,
) -> Result<(reqwest::Method, String, Option<Value>), Failure> {
    let mut params = frame["params"]
        .as_object()
        .cloned()
        .ok_or(Failure::InvalidResponse)?;
    let verbs =
        ["http_get", "http_post", "http_put", "http_delete"].map(|verb| frame.get(verb).is_some());
    if verbs.iter().filter(|present| **present).count() != 1 {
        return Err(Failure::InvalidResponse);
    }
    if let Some((method, route)) = crate::credentials::env_request(frame, &params) {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("profile", profile);
        let body = (method != reqwest::Method::GET).then_some(Value::Object(params));
        return Ok((method, format!("{route}?{}", query.finish()), body));
    }
    if verbs[2] {
        // Settings → Voice: the one scoped PUT, carrying only the picked row.
        let provider = params.get("provider").and_then(Value::as_str);
        if frame["http_put"] != crate::stt_settings::STT_PICK_ROUTE
            || params.len() != 1
            || provider.is_none()
        {
            return Err(Failure::InvalidResponse);
        }
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("profile", profile);
        return Ok((
            reqwest::Method::PUT,
            format!("{}?{}", crate::stt_settings::STT_PICK_ROUTE, query.finish()),
            Some(Value::Object(params)),
        ));
    }
    let post = verbs[1];
    let route = frame[if post { "http_post" } else { "http_get" }]
        .as_str()
        .ok_or(Failure::InvalidResponse)?;
    let route = match (post, route) {
        (false, crate::routines::SNAPSHOT_ROUTE) if params.is_empty() => route.to_owned(),
        (true, "/api/cron/jobs") if params.contains_key("routine_lifetime") => {
            "/api/routines/create".to_owned()
        }
        (true, crate::routines::ACTION_ROUTE) => {
            let action =
                serde_json::from_value::<crate::routines::Write>(Value::Object(params.clone()))
                    .map_err(|_| Failure::InvalidResponse)?;
            if !action.valid() {
                return Err(Failure::InvalidResponse);
            }
            route.to_owned()
        }
        (false, "/api/sessions/{session_id}/messages") => {
            let sid = params
                .remove("session_id")
                .and_then(|v| v.as_str().map(str::to_owned))
                .ok_or(Failure::InvalidResponse)?;
            let mut url = Url::parse("http://unused/api/sessions/").unwrap();
            url.path_segments_mut()
                .unwrap()
                .pop_if_empty()
                .push(&sid)
                .push("messages");
            url.path().to_owned()
        }
        (
            false,
            "/api/profiles/sessions"
            | "/api/cron/jobs"
            | "/api/hermes/fork-runtime/check"
            | "/api/git/status"
            | "/api/git/review/list"
            | "/api/git/file-diff"
            | "/api/fs/read-text"
            | "/api/fs/read-data-url"
            | crate::stt_settings::STT_CONFIG_ROUTE,
        )
        | (
            true,
            "/api/cron/jobs"
            | "/api/audio/transcribe"
            | "/api/hermes/fork-runtime/update"
            | "/api/hermes/fork-runtime/stage"
            | "/api/hermes/fork-runtime/restart"
            | "/api/git/review/stage"
            | "/api/git/review/revert"
            | "/api/git/review/commit",
        ) => route.to_owned(),
        _ => return Err(Failure::InvalidResponse),
    };
    params.remove("profile");
    let body = post.then(|| Value::Object(params.clone()));
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if !post {
        for (key, value) in params {
            query.append_pair(
                &key,
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
                    .as_str(),
            );
        }
    }
    // Match the WS runtime identity using the server-owned profile inventory.
    query.append_pair("profile", profile);
    Ok((
        if post {
            reqwest::Method::POST
        } else {
            reqwest::Method::GET
        },
        format!("{route}?{}", query.finish()),
        body,
    ))
}

async fn workflow(
    session: SharedSession,
    frame: Value,
    profile: &str,
) -> Result<(u64, Value), Failure> {
    let id = frame["id"].as_u64().ok_or(Failure::InvalidResponse)?;
    let Ok((method, path, body)) = workflow_route(&frame, profile) else {
        return Ok((
            id,
            json!({"jsonrpc":"2.0","id":id,
            "error":{"code":-32602,"message":"unsupported_request"}}),
        ));
    };
    if frame["http_post"] == "/api/audio/transcribe" {
        // A refused recording keeps the backend's reason for the composer notice.
        let result =
            super::auth::Session::detailed_request(session, method, &path, body.as_ref()).await;
        return match result {
            Ok(value) => Ok((id, json!({"jsonrpc":"2.0","id":id,"result":value}))),
            Err((Failure::SignInRequired, _)) => Err(Failure::SignInRequired),
            Err((failure, detail)) => {
                let error = match (
                    failure,
                    detail.as_deref().and_then(crate::dictation::refusal_reason),
                ) {
                    (Failure::Http(_), Some(detail)) => json!({"code":-32603,
                        "message":"transcription_failed","data":{"detail":detail}}),
                    (Failure::Http(_), None) => {
                        json!({"code":-32603,"message":"gateway_http_failed"})
                    }
                    _ => json!({"code":-32603,"message":"gateway_read_failed"}),
                };
                Ok((id, json!({"jsonrpc":"2.0","id":id,"error":error})))
            }
        };
    }
    let result = session
        .lock()
        .await
        .request(method, &path, body.as_ref())
        .await;
    let reply = match result {
        Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
        Err(Failure::SignInRequired) => return Err(Failure::SignInRequired),
        Err(error) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message": match error {
                Failure::Http(404 | 405) if frame["http_get"] == crate::routines::SNAPSHOT_ROUTE => "routines_unsupported",
                Failure::Http(400 | 409 | 422) if frame["http_post"] == crate::routines::ACTION_ROUTE => "routine_action_rejected",
                // An older backend without the readiness picker, or a row it no longer lists.
                Failure::Http(404 | 405) if frame["http_get"] == crate::stt_settings::STT_CONFIG_ROUTE => "stt_providers_unsupported",
                Failure::Http(400 | 404 | 422) if frame["http_put"] == crate::stt_settings::STT_PICK_ROUTE => "stt_provider_rejected",
                Failure::Http(429) if frame["http_post"] == crate::credentials::REVEAL_ROUTE => "http_429",
                Failure::ImageAccessDenied => "http_403",
                Failure::Http(code) if file_refusal(&frame, code).is_some() => file_refusal(&frame, code).unwrap_or_default(),
                Failure::Http(_) => "gateway_http_failed", Failure::SignInRequired | Failure::Network | Failure::InvalidResponse | Failure::CredentialStore | Failure::LoginTimeout | Failure::InvalidCallback => "gateway_read_failed",
            }}})
        }
    };
    Ok((id, reply))
}

/// A file the chat named that is gone, or too large to read: each is said in its own words
/// (as the local bridge's `http_404`/`http_413`), not as a generic gateway failure.
fn file_refusal(frame: &Value, code: u16) -> Option<&'static str> {
    if !frame["http_get"]
        .as_str()
        .is_some_and(|route| route.starts_with("/api/fs/"))
    {
        return None;
    }
    match code {
        404 => Some("http_404"),
        413 => Some("http_413"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_too_large_remote_file_keeps_its_reason() {
        let read = json!({"http_get": "/api/fs/read-text"});
        assert_eq!(file_refusal(&read, 404), Some("http_404"));
        assert_eq!(
            file_refusal(&json!({"http_get": "/api/fs/read-data-url"}), 413),
            Some("http_413")
        );
        assert_eq!(file_refusal(&read, 500), None);
        assert_eq!(
            file_refusal(&json!({"http_get": "/api/git/status"}), 404),
            None
        );
        assert_eq!(
            file_refusal(&json!({"http_post": "/api/fs/rename"}), 404),
            None
        );
    }
    #[test]
    fn websocket_uses_canonical_protocol_ticket_and_tls_and_prefix() {
        let request = ws_request("https://host/hermes", "one-use-ticket").unwrap();
        assert_eq!(request.uri().to_string(), "wss://host/hermes/api/ws");
        assert_eq!(
            request.headers()["Sec-WebSocket-Protocol"],
            "hermes-gateway-v1, hermes-gateway-ticket.one-use-ticket"
        );
        assert_eq!(
            ws_request("http://100.64.0.1:9119", "ticket")
                .unwrap()
                .uri()
                .scheme_str(),
            Some("ws")
        );
    }
    #[test]
    fn quota_plugin_frames_become_the_fixed_cli_exec_and_nothing_else_is_served() {
        let frame = |plugin: &str, route: Value, profile: &str| {
            json!({"id":7,"native_plugin":{
            "plugin":plugin,"scope":{"connection":"c","profile":profile,"epoch":1},"timeout_secs":30,"route":route}})
        };
        let read = plugin_frame(
            &frame("quota", json!({"kind":"quota","refresh":false}), "/p"),
            "noah",
            "/p",
        )
        .unwrap()
        .unwrap();
        assert_eq!(read["method"], "cli.exec");
        assert_eq!(read["id"], 7);
        assert_eq!(
            read["params"]["argv"],
            json!(["--profile", "noah", "quota", "status", "--json", "--cached"])
        );
        let refresh = plugin_frame(
            &frame("quota", json!({"kind":"quota","refresh":true}), "/p"),
            "noah",
            "/p",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            refresh["params"]["argv"],
            json!(["--profile", "noah", "quota", "refresh"])
        );
        for refused in [
            frame("other", json!({"kind":"quota","refresh":false}), "/p"),
            frame(
                "quota",
                json!({"kind":"quota","refresh":false}),
                "/elsewhere",
            ),
            frame(
                "quota",
                json!({"kind":"rest","verb":"GET","path":"/../x","body":null}),
                "/p",
            ),
        ] {
            assert!(plugin_frame(&refused, "noah", "/p").is_err());
        }
    }

    #[test]
    fn genui_rest_is_admitted_without_allowing_namespace_or_profile_escape() {
        let frame = |path: &str| {
            json!({"id":7,"native_plugin":{"plugin":"hermes-genui",
            "scope":{"profile":"/p"},"route":{"kind":"rest","verb":"GET","path":path}}})
        };
        for path in ["/blocks/7f3a09bc", "/blocks/7f3a09bc/state", "/dashboard"] {
            assert!(plugin_frame(&frame(path), "work", "/p").unwrap().is_none());
            let (_, url, _) = plugin_route(&frame(path), "work").unwrap();
            assert_eq!(url, format!("/api/plugins/hermes-genui{path}?profile=work"));
        }
        for path in [
            "//evil",
            "/../config",
            "/%2e%2e/config",
            "/%252e",
            "/%2fconfig",
            "/x?profile=other",
            "/x?%70rofile=other",
            "/%xx",
        ] {
            assert!(plugin_frame(&frame(path), "work", "/p").is_err(), "{path}");
        }
        assert!(plugin_frame(&frame("/dashboard"), "work", "/foreign").is_err());
    }

    #[test]
    fn workflow_paths_are_allowlisted_scoped_and_escape_session_ids() {
        let (_, path, _) = workflow_route(&json!({"http_get":"/api/sessions/{session_id}/messages","params":{"session_id":"a/b?c","limit":30}}), "default").unwrap();
        assert_eq!(
            path,
            "/api/sessions/a%2Fb%3Fc/messages?limit=30&profile=default"
        );
        assert!(
            workflow_route(
                &json!({"http_get":"https://attacker/","params":{}}),
                "default"
            )
            .is_err()
        );
        assert!(workflow_route(&json!({"http_post":"/api/admin","params":{}}), "default").is_err());
    }

    #[test]
    fn voice_settings_read_and_pick_only_the_bound_profiles_stt_rows() {
        let (method, path, body) = workflow_route(
            &json!({"http_get":"/api/tools/toolsets/stt/config","params":{"profile":"foreign"}}),
            "work",
        )
        .unwrap();
        assert_eq!(
            (method, path.as_str(), body),
            (
                reqwest::Method::GET,
                "/api/tools/toolsets/stt/config?profile=work",
                None
            )
        );
        let (method, path, body) = workflow_route(
            &json!({"http_put":"/api/tools/toolsets/stt/provider","params":{"provider":"Gemini Transcribe 1"}}),
            "work",
        )
        .unwrap();
        assert_eq!(method, reqwest::Method::PUT);
        assert_eq!(path, "/api/tools/toolsets/stt/provider?profile=work");
        assert_eq!(body, Some(json!({"provider":"Gemini Transcribe 1"})));
        for frame in [
            json!({"http_put":"/api/tools/toolsets/web/provider","params":{"provider":"x"}}),
            json!({"http_put":"/api/tools/toolsets/stt/provider","params":{"provider":"x","profile":"foreign"}}),
            json!({"http_put":"/api/tools/toolsets/stt/provider","params":{"provider":1}}),
            json!({"http_put":"/api/tools/toolsets/stt/provider","http_get":"/api/tools/toolsets/stt/config","params":{"provider":"x"}}),
            json!({"http_get":"/api/tools/toolsets/web/config","params":{}}),
        ] {
            assert!(workflow_route(&frame, "work").is_err(), "{frame}");
        }
    }

    #[test]
    fn runtime_updates_use_scoped_check_and_cutover_routes() {
        for channel in ["stable", "beta"] {
            let (method, path, body) = workflow_route(
                &json!({"http_get":"/api/hermes/fork-runtime/check","params":{"channel":channel,"profile":"foreign"}}),
                "owner",
            )
            .unwrap();
            assert_eq!(method, reqwest::Method::GET);
            assert_eq!(
                path,
                format!("/api/hermes/fork-runtime/check?channel={channel}&profile=owner")
            );
            assert!(body.is_none());
        }
        let update = json!({"http_post":"/api/hermes/fork-runtime/update","params":{
            "channel":"beta", "build":"a".repeat(40), "profile":"foreign"
        }});
        let (method, path, body) = workflow_route(&update, "owner").unwrap();
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(path, "/api/hermes/fork-runtime/update?profile=owner");
        assert_eq!(
            body,
            Some(json!({"channel":"beta", "build":"a".repeat(40)}))
        );
        assert!(
            workflow_route(
                &json!({"http_post":"/api/hermes/update","params":{}}),
                "owner",
            )
            .is_err()
        );
    }
    #[test]
    fn routine_requests_use_fixed_verbs_typed_actions_and_the_authenticated_profile() {
        let (method, path, body) = workflow_route(
            &json!({"http_get":"/api/routines","params":{}}),
            "a/profile",
        )
        .unwrap();
        assert_eq!(method, reqwest::Method::GET);
        assert_eq!(path, "/api/routines?profile=a%2Fprofile");
        let (_, create, _) = workflow_route(
            &json!({"http_post":"/api/cron/jobs","params":{"routine_lifetime":"review"}}),
            "current",
        )
        .unwrap();
        assert_eq!(create, "/api/routines/create?profile=current");
        assert_eq!(body, None);
        let params = json!({"action":"edit","id":"id/with/slashes","value":"0 9 * * 1-5"});
        let (method, path, body) = workflow_route(
            &json!({"http_post":"/api/routines/action","params":params}),
            "owner",
        )
        .unwrap();
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(path, "/api/routines/action?profile=owner");
        assert_eq!(body, Some(params));
        let params = json!({"action":"run","id":"job"});
        let (method, path, body) = workflow_route(
            &json!({"http_post":"/api/routines/action","params":params}),
            "owner",
        )
        .unwrap();
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(path, "/api/routines/action?profile=owner");
        assert_eq!(body, Some(params));
        for frame in [
            json!({"http_post":"/api/routines","params":{}}),
            json!({"http_get":"/api/routines/action","params":{}}),
            json!({"http_get":"/api/routines?profile=foreign","params":{}}),
            json!({"http_get":"/api/routines","params":{"profile":"foreign"}}),
            json!({"http_post":"/api/routines/action","params":{"action":"edit","id":"job","value":"@daily","profile":"foreign"}}),
            json!({"http_post":"/api/routines/action","params":{"action":"budget","id":"job","value":10}}),
        ] {
            assert!(workflow_route(&frame, "owner").is_err(), "{frame}");
        }
    }

    #[test]
    fn sidebar_routes_use_the_authenticated_profile_and_fixed_endpoints() {
        for route in [
            "/api/git/status",
            "/api/git/review/list",
            "/api/git/file-diff",
            "/api/fs/read-text",
            "/api/fs/read-data-url",
        ] {
            let (method, path, body) = workflow_route(&json!({"http_get":route,"params":{"path":"/a b/x&y.rs","profile":"foreign","session_id":"s/1"}}), "owner").unwrap();
            assert_eq!(method, reqwest::Method::GET);
            assert!(body.is_none());
            let url = Url::parse(&format!("http://unused{path}")).unwrap();
            let pairs = url.query_pairs().collect::<Vec<_>>();
            assert_eq!(pairs.iter().filter(|(key, _)| key == "profile").count(), 1);
            assert!(
                pairs
                    .iter()
                    .any(|(key, value)| key == "profile" && value == "owner")
            );
            assert!(
                pairs
                    .iter()
                    .any(|(key, value)| key == "path" && value == "/a b/x&y.rs")
            );
        }
        for route in [
            "/api/git/review/stage",
            "/api/git/review/revert",
            "/api/git/review/commit",
        ] {
            assert!(
                workflow_route(
                    &json!({"http_post":route,"params":{"path":"/project"}}),
                    "owner"
                )
                .is_ok()
            );
        }
        assert!(
            workflow_route(
                &json!({"http_post":"/api/git/review/push","params":{}}),
                "owner"
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn bootstrap_precedes_early_events_and_socket_services_ping_and_server_requests() {
        use crate::{
            gateway::{Gateway, Launch, Mode},
            remote::auth::{Session, TokenStore, Tokens, tests::MemoryStore},
        };
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let store = Arc::new(MemoryStore::default());
        store
            .save(
                &base,
                &Tokens {
                    access_token: "owned-fixture".into(),
                    refresh_token: String::new(),
                    expires_at: 1e12,
                    provider: "fixture".into(),
                    user_id: "owner".into(),
                },
            )
            .unwrap();
        let remote = Remote {
            base: base.clone(),
            session: Arc::new(tokio::sync::Mutex::new(Session::new(base, store).unwrap())),
            diagnostics: None,
        };
        let peer = tokio::spawn(async move {
            let (mut http, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(http.read_u8().await.unwrap());
            }
            let head = String::from_utf8(request).unwrap();
            assert!(head.starts_with("POST /api/auth/ws-ticket HTTP/1.1"));
            assert!(
                head.to_lowercase()
                    .contains("authorization: bearer owned-fixture")
            );
            let body = r#"{"ticket":"one-use-fixture"}"#;
            http.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
            drop(http);
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(stream, |request: &tokio_tungstenite::tungstenite::handshake::server::Request, mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                assert_eq!(request.headers()["Sec-WebSocket-Protocol"], "hermes-gateway-v1, hermes-gateway-ticket.one-use-fixture");
                response.headers_mut().insert("Sec-WebSocket-Protocol", PROTOCOL.parse().unwrap());
                Ok(response)
            }).await.unwrap();
            ws.send(Message::Text(json!({"jsonrpc":"2.0","method":"event","params":{"type":"fixture.ready","payload":{}}}).to_string().into())).await.unwrap();
            let describe: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(describe["method"], "runtime.describe");
            ws.send(Message::Text(json!({"jsonrpc":"2.0","id":0,"result":{"instance_id":"instance","profile_id":"profile"}}).to_string().into())).await.unwrap();
            let profiles: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(profiles["method"], "profiles.list");
            ws.send(Message::Text(json!({"jsonrpc":"2.0","id":"gpui-profile","result":{"profiles":[{"name":"named","path":"profile"}]}}).to_string().into())).await.unwrap();
            ws.send(Message::Ping(b"health".to_vec().into()))
                .await
                .unwrap();
            assert!(
                matches!(timeout(Duration::from_secs(3), ws.next()).await.unwrap().unwrap().unwrap(), Message::Pong(data) if data.as_ref() == b"health")
            );
            ws.send(Message::Text(
                json!({"audio_in": "pcm", "stream": 7, "data": "AgA="})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            ws.send(Message::Text(
                json!({"jsonrpc":"2.0","id":"srq-1","method":"secret","params":{}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            loop {
                let frame = ws.next().await.unwrap().unwrap();
                if let Message::Text(text) = frame {
                    let response: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(response["id"], "srq-1");
                    assert_eq!(response["error"]["message"], "unsupported_client_request");
                    break;
                }
            }
        });
        let (gateway, inbox) = Gateway::launch(&Launch {
            python: "no-python".into(),
            mode: Mode::Attach { start: false },
            remote: Some(remote),
        })
        .unwrap();
        assert!(matches!(
            timeout(Duration::from_secs(5), inbox.recv())
                .await
                .unwrap()
                .unwrap(),
            Incoming::Connected(_)
        ));
        assert!(
            matches!(inbox.recv().await.unwrap(), Incoming::Event(event, _) if event.kind == "fixture.ready")
        );
        assert!(matches!(
            timeout(Duration::from_secs(5), inbox.recv()).await.unwrap().unwrap(),
            Incoming::Audio(crate::voice::Incoming::Pcm { stream: 7, data }) if data == [2, 0]
        ));
        match timeout(Duration::from_secs(5), inbox.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Incoming::ServerRequest { id, method, .. } => {
                assert_eq!(method, "secret");
                gateway.unsupported_request(&id).unwrap();
            }
            other @ Incoming::Connected(_)
            | other @ Incoming::Event(..)
            | other @ Incoming::Reply { .. }
            | other @ Incoming::Disconnected(_)
            | other @ Incoming::SignInRequired
            | other @ Incoming::Audio(_) => panic!("unexpected: {other:?}"),
        }
        peer.await.unwrap();
        drop(gateway);
    }

    #[test]
    fn deflate_stream_codec_compresses_repeated_envelopes_and_caps_expansion() {
        let mut sender = DeflateStreamCodec::new();
        let mut receiver = DeflateStreamCodec::new();
        let mut raw_total = 0usize;
        let mut wire_total = 0usize;
        for i in 0..20 {
            let msg = format!(
                r#"{{"jsonrpc":"2.0","method":"event","params":{{"type":"message.delta","session_id":"sess-abc-123456","seq":{i},"payload":{{"text":"chunk {i} of streamed reply"}}}}}}"#
            );
            raw_total += msg.len();
            let encoded = sender.encode(&msg).unwrap();
            wire_total += encoded.len();
            assert_eq!(receiver.decode(&encoded).unwrap(), msg);
        }
        assert!(
            wire_total * 4 < raw_total,
            "expected >75% sliding-window compression, got {wire_total}/{raw_total}"
        );
        // Invalid tag byte must be rejected.
        assert_eq!(
            receiver.decode(&[0x02, 0x00]),
            Err(Failure::InvalidResponse)
        );
    }

    #[tokio::test]
    async fn deflate_stream_negotiation_batches_frames_and_dedups_bootstrap_calls() {
        use crate::{
            gateway::{Gateway, Launch, Mode},
            remote::auth::{Session, TokenStore, Tokens, tests::MemoryStore},
            wire::{Describe, Profiles},
        };
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let store = Arc::new(MemoryStore::default());
        store
            .save(
                &base,
                &Tokens {
                    access_token: "owned-fixture".into(),
                    refresh_token: String::new(),
                    expires_at: 1e12,
                    provider: "fixture".into(),
                    user_id: "owner".into(),
                },
            )
            .unwrap();
        let remote = Remote {
            base: base.clone(),
            session: Arc::new(tokio::sync::Mutex::new(Session::new(base, store).unwrap())),
            diagnostics: None,
        };
        let peer = tokio::spawn(async move {
            let (mut http, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(http.read_u8().await.unwrap());
            }
            let body = r#"{"ticket":"compressed-ticket"}"#;
            http.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
            drop(http);
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    assert_eq!(
                        request.headers()[WIRE_COMPRESSION_HEADER],
                        WIRE_COMPRESSION_ALGO
                    );
                    response
                        .headers_mut()
                        .insert("Sec-WebSocket-Protocol", PROTOCOL.parse().unwrap());
                    response.headers_mut().insert(
                        WIRE_COMPRESSION_HEADER,
                        WIRE_COMPRESSION_ALGO.parse().unwrap(),
                    );
                    Ok(response)
                },
            )
            .await
            .unwrap();
            let mut codec = DeflateStreamCodec::new();
            // Client sends compressed runtime.describe
            let Message::Binary(bin) = ws.next().await.unwrap().unwrap() else {
                panic!("expected compressed binary describe");
            };
            let describe: Value = serde_json::from_str(&codec.decode(&bin).unwrap()).unwrap();
            assert_eq!(describe["method"], "runtime.describe");
            // Server sends a multi-frame NDJSON compressed batch: ready event + describe reply
            let batch = format!(
                "{}\n{}",
                json!({"jsonrpc":"2.0","method":"event","params":{"type":"fixture.ready","payload":{}}}),
                json!({"jsonrpc":"2.0","id":0,"result":{"instance_id":"inst","profile_id":"prof","capabilities":["compact-wire-v1"],"session_create":{"sources":["gui"],"parameters":["source","request_id"]}}})
            );
            ws.send(Message::Binary(codec.encode(&batch).unwrap().into()))
                .await
                .unwrap();
            let Message::Binary(bin) = ws.next().await.unwrap().unwrap() else {
                panic!("expected compressed binary profiles.list");
            };
            let prof: Value = serde_json::from_str(&codec.decode(&bin).unwrap()).unwrap();
            assert_eq!(prof["method"], "profiles.list");
            let prof_reply = json!({"jsonrpc":"2.0","id":"gpui-profile","result":{"profiles":[{"name":"named","path":"prof"}]}}).to_string();
            ws.send(Message::Binary(codec.encode(&prof_reply).unwrap().into()))
                .await
                .unwrap();
            // Keep socket open until client closes after deduped calls
            let _ = timeout(Duration::from_secs(2), ws.next()).await;
        });
        let (mut gateway, inbox) = Gateway::launch(&Launch {
            python: "no-python".into(),
            mode: Mode::Attach { start: false },
            remote: Some(remote),
        })
        .unwrap();
        assert!(matches!(
            timeout(Duration::from_secs(5), inbox.recv())
                .await
                .unwrap()
                .unwrap(),
            Incoming::Connected(_)
        ));
        assert!(matches!(
            inbox.recv().await.unwrap(),
            Incoming::Event(event, _) if event.kind == "fixture.ready"
        ));
        // Immediate post-connect Describe and Profiles must be served from bootstrap cache (0 wire frames)
        let d_id = gateway.request(Describe {}).unwrap();
        let Incoming::Reply { id, reply } = inbox.recv().await.unwrap() else {
            panic!("expected deduped describe reply");
        };
        assert_eq!(id, d_id);
        let rt = reply.decode::<Describe>().unwrap();
        assert_eq!(rt.instance_id, "inst");
        let p_id = gateway
            .request(Profiles {
                include_sessions: false,
            })
            .unwrap();
        let Incoming::Reply { id, reply } = inbox.recv().await.unwrap() else {
            panic!("expected deduped profiles reply");
        };
        assert_eq!(id, p_id);
        assert_eq!(
            reply.decode::<Profiles>().unwrap().profiles[0].name,
            "named"
        );
        drop(gateway);
        peer.await.unwrap();
    }

    /// Attaches to a one-connection gateway whose event loop stops for `stall`
    /// right after the handshake, runs `after_attach`, and times the disconnect.
    #[cfg(target_os = "linux")]
    async fn time_to_disconnect(
        stall: Duration,
        after_attach: impl FnOnce(u16),
        limit: Duration,
    ) -> Option<Duration> {
        use crate::remote::auth::{Session, TokenStore, Tokens, tests::MemoryStore};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let store = Arc::new(MemoryStore::default());
        store
            .save(
                &base,
                &Tokens {
                    access_token: "owned-fixture".into(),
                    refresh_token: String::new(),
                    expires_at: 1e12,
                    provider: "fixture".into(),
                    user_id: "owner".into(),
                },
            )
            .unwrap();
        let remote = Remote {
            base: base.clone(),
            session: Arc::new(tokio::sync::Mutex::new(Session::new(base, store).unwrap())),
            diagnostics: None,
        };
        let peer = tokio::spawn(async move {
            let (mut http, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(http.read_u8().await.unwrap());
            }
            http.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 14\r\nConnection: close\r\n\r\n{\"ticket\":\"t\"}")
                .await
                .unwrap();
            drop(http);
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |_: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    response
                        .headers_mut()
                        .insert("Sec-WebSocket-Protocol", PROTOCOL.parse().unwrap());
                    Ok(response)
                },
            )
            .await
            .unwrap();
            for reply in [
                json!({"jsonrpc":"2.0","id":0,"result":{"instance_id":"instance","profile_id":"profile"}}),
                json!({"jsonrpc":"2.0","id":"gpui-profile","result":{"profiles":[{"name":"named","path":"profile"}]}}),
            ] {
                ws.next().await.unwrap().unwrap();
                ws.send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
            tokio::time::sleep(stall).await;
            while let Some(Ok(_)) = ws.next().await {}
        });
        let (_outgoing, inbox, _cancel) = launch(remote);
        assert!(matches!(
            timeout(Duration::from_secs(5), inbox.recv())
                .await
                .unwrap()
                .unwrap(),
            Incoming::Connected(_)
        ));
        after_attach(port);
        let started = Instant::now();
        let ended = timeout(limit, inbox.recv()).await.ok().map(|frame| {
            assert!(matches!(frame.unwrap(), Incoming::Disconnected(_)));
            started.elapsed()
        });
        peer.abort();
        ended
    }

    /// Drops loopback packets, so it needs its own network namespace:
    /// `unshare -Urn sh -c 'ip link set lo up && <test binary> --ignored dead_link'`
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "needs a private network namespace"]
    async fn dead_link_is_noticed_in_seconds() {
        let ended = time_to_disconnect(
            Duration::ZERO,
            |port| {
                let rules = format!(
                    "add table inet t; add chain inet t c {{ type filter hook input priority 0; }}; add rule inet t c tcp sport {port} drop; add rule inet t c tcp dport {port} drop"
                );
                let status = std::process::Command::new("nft").arg(rules).status();
                assert!(status.unwrap().success());
            },
            Duration::from_secs(100),
        )
        .await;
        println!("dead link noticed after {ended:?}");
        assert!(ended.unwrap() < Duration::from_secs(20));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "waits out a 40 second gateway stall"]
    async fn stalled_gateway_on_a_live_link_keeps_its_connection() {
        let ended =
            time_to_disconnect(Duration::from_secs(40), |_| {}, Duration::from_secs(50)).await;
        assert_eq!(ended, None);
    }
}
