//! Native Rust local gateway attach transport (Unix control socket + loopback WebSocket/HTTP).
//!
//! Connects directly to an already-running local gateway via `$HERMES_HOME/gateway.sock` (or its
//! validated `gateway.sock.path` pointer), minting single-use tickets over the same-UID
//! `SO_PEERCRED`/`getpeereid` boundary and speaking the canonical WebSocket + deflate-stream
//! protocol directly — eliminating the ~400 ms Python bridge cold start on local attach.
//!
//! Any case this fast path does not own (Windows, `--start` when no gateway is running yet,
//! secondary multiplexed profiles, group-writable homes needing POSIX ACL checks, or
//! `REAL_PAIR_WIRE_DIR` wire logging) returns `None` from `try_launch` so `Gateway::launch`
//! falls back transparently to the embedded Python bridge.

use crate::gateway::{Incoming, ReplyHint};
use async_channel::{Receiver, Sender};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[cfg(not(unix))]
pub(crate) fn try_launch(
    _hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
) -> Option<(Sender<String>, Receiver<Incoming>, Sender<()>)> {
    None
}

#[cfg(unix)]
pub(crate) fn try_launch(
    hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
) -> Option<(Sender<String>, Receiver<Incoming>, Sender<()>)> {
    unix_impl::try_launch(hints)
}

#[cfg(unix)]
mod unix_impl {
    use crate::{
        gateway::{Incoming, Reply, ReplyHint, decode_with_hints},
        remote::{
            auth::Failure,
            transport::{
                DeflateStreamCodec, plugin_frame, plugin_route, workflow_route, ws_request,
            },
        },
        wire::Identity,
    };
    use async_channel::{Receiver, Sender};
    use base64::Engine as _;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        collections::HashMap,
        fs,
        io::{BufRead, BufReader, Read, Write},
        net::IpAddr,
        os::unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
            io::AsRawFd,
            net::UnixStream,
        },
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{task::JoinSet, time::timeout};
    use tokio_tungstenite::{
        connect_async_with_config,
        tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
    };
    use url::Url;

    const FRAME_LIMIT: usize = 8 * 1024 * 1024;
    const AUDIO_FRAME_LIMIT: usize = 4 * 1024 * 1024;
    const BACKLOG_BYTES: usize = 64 * 1024 * 1024;
    const MAX_CONTROL_RESPONSE: usize = 512 * 1024;
    const PROTOCOL: &str = "hermes-gateway-v1";
    const WIRE_COMPRESSION_HEADER: &str = "X-Hermes-Wire-Compression";
    const WIRE_COMPRESSION_ALGO: &str = "deflate-stream";

    #[derive(Clone, Debug)]
    struct LocalEndpoint {
        sock_path: PathBuf,
        api_origin: String,
        instance_id: String,
        profile_id: String,
        profile_name: String,
    }

    fn current_uid() -> u32 {
        // SAFETY: getuid() has no preconditions and never fails.
        unsafe { libc::getuid() }
    }

    fn peer_uid(stream: &UnixStream) -> Option<u32> {
        let fd = stream.as_raw_fd();
        #[cfg(target_os = "linux")]
        {
            let mut cred = libc::ucred {
                pid: 0,
                uid: 0,
                gid: 0,
            };
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            // SAFETY: valid fd and aligned ucred buffer with exact length.
            let rc = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut cred as *mut libc::ucred).cast(),
                    &mut len,
                )
            };
            if rc == 0 && len as usize == std::mem::size_of::<libc::ucred>() {
                Some(cred.uid)
            } else {
                None
            }
        }
        #[cfg(target_os = "macos")]
        {
            let mut uid: libc::uid_t = 0;
            let mut gid: libc::gid_t = 0;
            // SAFETY: valid fd and out pointers.
            let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
            if rc == 0 { Some(uid) } else { None }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = fd;
            None
        }
    }

    fn home_hash(home: &Path) -> String {
        let resolved = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        let digest = Sha256::digest(resolved.to_string_lossy().as_bytes());
        format!("{digest:x}")[..16].to_owned()
    }

    fn hermes_home() -> Option<PathBuf> {
        if let Ok(raw) = std::env::var("HERMES_HOME")
            && !raw.trim().is_empty()
        {
            let path = expand_tilde(raw.trim())?;
            return Some(fs::canonicalize(&path).unwrap_or(path));
        }
        let home = std::env::var_os("HOME")?;
        let path = PathBuf::from(home).join(".hermes");
        Some(fs::canonicalize(&path).unwrap_or(path))
    }

    fn expand_tilde(raw: &str) -> Option<PathBuf> {
        if let Some(rest) = raw.strip_prefix("~/") {
            let home = std::env::var_os("HOME")?;
            return Some(PathBuf::from(home).join(rest));
        }
        if raw == "~" {
            return std::env::var_os("HOME").map(PathBuf::from);
        }
        Some(PathBuf::from(raw))
    }

    fn is_private_node(path: &Path, want_socket: bool, want_dir: bool) -> bool {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        let ft = meta.file_type();
        let kind_ok = if want_socket {
            ft.is_socket()
        } else if want_dir {
            ft.is_dir()
        } else {
            ft.is_file()
        };
        kind_ok && meta.uid() == current_uid() && (meta.mode() & 0o077) == 0
    }

    fn is_safe_home(home: &Path) -> bool {
        let Ok(meta) = fs::symlink_metadata(home) else {
            return false;
        };
        // Group-writable homes may require POSIX ACL + passwd private-group verification;
        // fall back to Python discovery rather than widening or weakening that boundary.
        meta.file_type().is_dir() && meta.uid() == current_uid() && (meta.mode() & 0o022) == 0
    }

    fn resolve_socket_path(home: &Path) -> Option<PathBuf> {
        if !is_safe_home(home) {
            return None;
        }
        let direct = home.join("gateway.sock");
        if is_private_node(&direct, true, false) {
            return Some(direct);
        }
        if fs::symlink_metadata(&direct).is_ok() {
            // Only fall through to pointer when direct exists as an unprivate owned socket.
            let meta = fs::symlink_metadata(&direct).ok()?;
            if !meta.file_type().is_socket() || meta.uid() != current_uid() {
                return None;
            }
        }
        let pointer = home.join("gateway.sock.path");
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&pointer)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.file_type().is_file() || meta.uid() != current_uid() || (meta.mode() & 0o077) != 0
        {
            return None;
        }
        let mut buf = Vec::new();
        file.take(4097).read_to_end(&mut buf).ok()?;
        if buf.len() > 4096 {
            return None;
        }
        let target_str = std::str::from_utf8(&buf).ok()?.trim();
        let target = PathBuf::from(target_str);
        if !target.is_absolute()
            || target.file_name().and_then(|s| s.to_str()) != Some("control.sock")
        {
            return None;
        }
        let expected_parent = format!("hermes-gw-{}", home_hash(home));
        let parent = target.parent()?;
        if parent.file_name().and_then(|s| s.to_str()) != Some(expected_parent.as_str()) {
            return None;
        }
        if !is_private_node(parent, false, true) || !is_private_node(&target, true, false) {
            return None;
        }
        Some(target)
    }

    fn control_query(sock_path: &Path, request: &[u8]) -> Option<Value> {
        let mut stream = UnixStream::connect(sock_path).ok()?;
        if peer_uid(&stream) != Some(current_uid()) {
            return None;
        }
        let io_timeout = Some(Duration::from_secs(2));
        let _ = stream.set_read_timeout(io_timeout);
        let _ = stream.set_write_timeout(io_timeout);
        stream.write_all(request).ok()?;
        stream.flush().ok()?;
        let mut reader = BufReader::new(stream.take(MAX_CONTROL_RESPONSE as u64 + 1));
        let mut line = String::new();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 || read > MAX_CONTROL_RESPONSE || !line.ends_with('\n') {
            return None;
        }
        let resp: Value = serde_json::from_str(&line).ok()?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true)
            || resp.get("protocol").and_then(Value::as_i64) != Some(1)
            || resp.get("id").and_then(Value::as_i64) != Some(1)
        {
            return None;
        }
        resp.get("result").filter(|v| v.is_object()).cloned()
    }

    fn is_valid_loopback_origin(origin: &str) -> bool {
        let Ok(url) = Url::parse(origin) else {
            return false;
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || (url.path() != "/" && !url.path().is_empty())
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port().is_none()
        {
            return false;
        }
        let Some(host) = url.host_str() else {
            return false;
        };
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }

    fn derive_profile_name(profile_id: &str) -> String {
        if let Some(home_os) = std::env::var_os("HOME") {
            let default_home = PathBuf::from(home_os).join(".hermes");
            let canon_default = fs::canonicalize(&default_home).unwrap_or(default_home);
            let profile_path = PathBuf::from(profile_id);
            let canon_profile = fs::canonicalize(&profile_path).unwrap_or(profile_path);
            if canon_profile == canon_default {
                return "default".to_owned();
            }
            let profiles_root = canon_default.join("profiles");
            if let Ok(rel) = canon_profile.strip_prefix(&profiles_root) {
                let mut comps = rel.components();
                if let (Some(first), None) = (comps.next(), comps.next())
                    && let Some(name) = first.as_os_str().to_str()
                    && !name.is_empty()
                {
                    return name.to_owned();
                }
            }
        }
        "current".to_owned()
    }

    fn discover_local_endpoint() -> Option<LocalEndpoint> {
        let home = hermes_home()?;
        // Overlay lock symlinks defer to Python discovery.
        let lock_path = home.join("gateway.lock");
        if fs::symlink_metadata(&lock_path)
            .ok()
            .is_some_and(|m| m.file_type().is_symlink())
        {
            return None;
        }
        let sock_path = resolve_socket_path(&home)?;
        let result = control_query(
            &sock_path,
            b"{\"protocol\":1,\"verb\":\"identify\",\"id\":1}\n",
        )?;
        if result.get("runtime_protocol").and_then(Value::as_i64) != Some(1) {
            return None;
        }
        let state = result.get("state").and_then(Value::as_str)?;
        let restart_wait = state == "draining"
            && result.get("drain_reason").and_then(Value::as_str) == Some("restart_wait");
        if state != "ready" && !restart_wait {
            return None;
        }
        let caps = result.get("capabilities").and_then(Value::as_array)?;
        if !caps
            .iter()
            .any(|c| c.as_str() == Some("session-authority-v1"))
        {
            return None;
        }
        if result
            .get("authority_epoch")
            .and_then(Value::as_i64)
            .is_none_or(|e| e <= 0)
        {
            return None;
        }
        let instance_id = result
            .get("instance_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?
            .to_owned();
        let api_origin = result
            .get("api_origin")
            .and_then(Value::as_str)
            .filter(|s| is_valid_loopback_origin(s))?
            .trim_end_matches('/')
            .to_owned();
        let supervisor = result.get("supervisor").and_then(Value::as_str)?;
        if !matches!(
            supervisor,
            "none" | "systemd" | "launchd" | "windows" | "external"
        ) {
            return None;
        }
        let wanted = fs::canonicalize(&home).unwrap_or(home);
        let served = result.get("served_profiles").and_then(Value::as_array)?;
        let mut matched_profile_id: Option<String> = None;
        for entry in served {
            let Some(entry_home) = entry.get("home").and_then(Value::as_str) else {
                continue;
            };
            let entry_path = expand_tilde(entry_home)?;
            let canon = fs::canonicalize(&entry_path).unwrap_or(entry_path);
            if canon == wanted {
                if matched_profile_id.is_some() {
                    return None;
                }
                let pid = entry
                    .get("profile_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())?;
                matched_profile_id = Some(pid.to_owned());
            }
        }
        let profile_id = matched_profile_id?;
        let profile_name = derive_profile_name(&profile_id);
        Some(LocalEndpoint {
            sock_path,
            api_origin,
            instance_id,
            profile_id,
            profile_name,
        })
    }

    fn mint_ticket(endpoint: &LocalEndpoint, purpose: &str) -> Option<String> {
        let req = json!({
            "protocol": 1,
            "id": 1,
            "verb": "session-ticket",
            "params": {
                "profile_id": endpoint.profile_id,
                "instance_id": endpoint.instance_id,
                "purpose": purpose,
            }
        })
        .to_string()
            + "\n";
        let grant = control_query(&endpoint.sock_path, req.as_bytes())?;
        if grant.get("profile_id").and_then(Value::as_str) != Some(endpoint.profile_id.as_str())
            || grant.get("instance_id").and_then(Value::as_str)
                != Some(endpoint.instance_id.as_str())
            || grant.get("runtime_protocol").and_then(Value::as_i64) != Some(1)
        {
            return None;
        }
        grant
            .get("ticket")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }

    pub(crate) fn try_launch(
        hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
    ) -> Option<(Sender<String>, Receiver<Incoming>, Sender<()>)> {
        if std::env::var_os("REAL_PAIR_WIRE_DIR").is_some_and(|v| !v.is_empty())
            || std::env::var_os("PANTHEON_DISABLE_NATIVE_ATTACH").is_some_and(|v| !v.is_empty())
        {
            return None;
        }
        let endpoint = discover_local_endpoint()?;
        let ticket = mint_ticket(&endpoint, "interactive")?;

        let (outgoing, outgoing_rx) = async_channel::bounded::<String>(64);
        let (incoming, incoming_rx) = async_channel::bounded::<Incoming>(256);
        let (cancel, cancelled) = async_channel::bounded::<()>(1);

        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let result = match runtime {
                Ok(runtime) => runtime.block_on(async {
                    tokio::select! {
                        _ = cancelled.recv() => Ok(()),
                        res = run(endpoint, ticket, outgoing_rx, incoming.clone(), hints) => res,
                    }
                }),
                Err(_) => Err("Could not start local gateway runtime".to_owned()),
            };
            if let Err(reason) = result {
                let _ = incoming.send_blocking(Incoming::Disconnected(reason));
            }
        });

        Some((outgoing, incoming_rx, cancel))
    }

    async fn run(
        endpoint: LocalEndpoint,
        ticket: String,
        outgoing: Receiver<String>,
        incoming: Sender<Incoming>,
        hints: Arc<Mutex<HashMap<u64, ReplyHint>>>,
    ) -> Result<(), String> {
        let mut ws_req = ws_request(&endpoint.api_origin, &ticket)
            .map_err(|_| "Invalid local gateway endpoint".to_owned())?;
        // Local attach only speaks to loopback (127.0.0.1 / ::1) where memory-bandwidth
        // copying beats zlib level-6 CPU (~30 ms on a 2 MB transcript resume). Remote
        // transport (`remote/transport.rs`) keeps `deflate-stream` intact.
        ws_req.headers_mut().remove(WIRE_COMPRESSION_HEADER);
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_LIMIT))
            .max_frame_size(Some(FRAME_LIMIT));
        let (mut socket, response) = timeout(
            Duration::from_secs(5),
            connect_async_with_config(ws_req, Some(config), true),
        )
        .await
        .map_err(|_| "Local gateway connection timed out".to_owned())?
        .map_err(|_| "Could not connect to local gateway".to_owned())?;

        if response
            .headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|v| v.to_str().ok())
            != Some(PROTOCOL)
        {
            return Err("protocol_mismatch".to_owned());
        }
        let mut codec = response
            .headers()
            .get(WIRE_COMPRESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case(WIRE_COMPRESSION_ALGO))
            .then(DeflateStreamCodec::new);

        let http_client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| "Could not initialize local HTTP client".to_owned())?;

        let (spool, queued) = async_channel::bounded::<(Incoming, usize)>(8192);
        let bytes = Arc::new(AtomicUsize::new(0));
        let draining = bytes.clone();
        let delivery = async {
            while let Ok((frame, size)) = queued.recv().await {
                incoming
                    .send(frame)
                    .await
                    .map_err(|_| "Gateway disconnected".to_owned())?;
                draining.fetch_sub(size, Ordering::Relaxed);
            }
            Ok::<(), String>(())
        };

        let enqueue = |frame: Incoming, size: usize| -> Result<(), String> {
            let used = bytes.fetch_add(size, Ordering::Relaxed);
            if used + size > BACKLOG_BYTES || spool.try_send((frame, size)).is_err() {
                return Err("ui_output_backlog_full".to_owned());
            }
            Ok(())
        };

        enqueue(
            Incoming::Connected(Identity {
                instance_id: endpoint.instance_id.clone(),
                profile_id: endpoint.profile_id.clone(),
                api_origin: Some(endpoint.api_origin.clone()),
            }),
            128,
        )?;

        // Pipeline the mandatory read-only handshake + initial sidebar listing in one burst while
        // the GPUI window finishes Vulkan/font initialization (~60 ms). Each cached reply is
        // consumed at most once by a matching request from Workspace; any mismatch (e.g. an older
        // gateway without `compact-wire-v1`) is ignored and passes straight through.
        #[derive(Default)]
        struct BootPrefetch {
            cap: Option<Value>,
            describe: Option<Value>,
            setup: Option<Value>,
            list: Option<(bool, Value)>,
            wait_cap: Option<u64>,
            wait_describe: Option<u64>,
            wait_setup: Option<u64>,
            wait_list: Option<(u64, bool)>,
            cap_inflight: bool,
            describe_inflight: bool,
            setup_inflight: bool,
            list_inflight: Option<bool>,
        }
        let mut boot = BootPrefetch {
            cap_inflight: true,
            describe_inflight: true,
            setup_inflight: true,
            list_inflight: Some(true),
            ..Default::default()
        };
        let boot_frames = [
            json!({"jsonrpc":"2.0","id":"gpui-boot-cap","method":"client.capabilities","params":{"desktop_local":true}}).to_string(),
            json!({"jsonrpc":"2.0","id":"gpui-boot-describe","method":"runtime.describe","params":{}}).to_string(),
            json!({"jsonrpc":"2.0","id":"gpui-boot-setup","method":"setup.status","params":{}}).to_string(),
            json!({"jsonrpc":"2.0","id":"gpui-boot-list","method":"session.list","params":{"scope":"stored","picker":true,"chats_only":true,"limit":80,"compact":true}}).to_string(),
        ];
        if let Some(c) = codec.as_mut() {
            let boot_burst = boot_frames.join("\n");
            let msg = Message::Binary(
                c.encode(&boot_burst)
                    .map_err(|_| "Invalid gateway frame".to_owned())?
                    .into(),
            );
            socket
                .send(msg)
                .await
                .map_err(|_| "Gateway disconnected".to_owned())?;
        } else {
            for frame in boot_frames {
                socket
                    .feed(Message::Text(frame.into()))
                    .await
                    .map_err(|_| "Gateway disconnected".to_owned())?;
            }
            socket
                .flush()
                .await
                .map_err(|_| "Gateway disconnected".to_owned())?;
        }

        let deliver_boot = |id: u64,
                            raw: &Value,
                            hints: &Mutex<HashMap<u64, ReplyHint>>|
         -> Result<Option<Incoming>, String> {
            let mut framed = raw.clone();
            if let Some(obj) = framed.as_object_mut() {
                obj.insert("id".to_owned(), json!(id));
            }
            let text = framed.to_string();
            decode_with_hints(text.as_bytes(), false, Some(hints))
                .map_err(|_| "Invalid gateway frame".to_owned())
        };

        let mut reads: JoinSet<(u64, Value)> = JoinSet::new();
        let audio_streams: Arc<
            Mutex<HashMap<u64, (Sender<Message>, tokio::task::JoinHandle<()>)>>,
        > = Arc::new(Mutex::new(HashMap::new()));
        let audio_streams_reader = audio_streams.clone();
        let (audio_tx, audio_rx) = async_channel::bounded::<(Incoming, usize)>(256);

        let reader = async {
            loop {
                tokio::select! {
                    frame = socket.next() => {
                        let frame = frame
                            .ok_or_else(|| "Gateway disconnected".to_owned())?
                            .map_err(|_| "Gateway disconnected".to_owned())?;
                        let payload_text: Option<String> = match frame {
                            Message::Text(text) => Some(text.to_string()),
                            Message::Binary(data) => {
                                let Some(c) = codec.as_mut() else {
                                    return Err("Invalid gateway frame".to_owned());
                                };
                                Some(c.decode(&data).map_err(|_| "Invalid gateway frame".to_owned())?)
                            }
                            Message::Ping(data) => {
                                socket.send(Message::Pong(data)).await.map_err(|_| "Gateway disconnected".to_owned())?;
                                None
                            }
                            Message::Close(_) => return Err("Gateway disconnected".to_owned()),
                            _ => None,
                        };
                        if let Some(text) = payload_text {
                            for line in text.split('\n') {
                                if line.is_empty() {
                                    continue;
                                }
                                if line.contains("\"gpui-boot-")
                                    && let Ok(val) = serde_json::from_str::<Value>(line)
                                    && let Some(boot_id) = val.get("id").and_then(Value::as_str)
                                {
                                    match boot_id {
                                        "gpui-boot-cap" => {
                                            boot.cap_inflight = false;
                                            if let Some(req_id) = boot.wait_cap.take() {
                                                if let Some(decoded) = deliver_boot(req_id, &val, &hints)? {
                                                    enqueue(decoded, line.len())?;
                                                }
                                            } else {
                                                boot.cap = Some(val);
                                            }
                                            continue;
                                        }
                                        "gpui-boot-describe" => {
                                            boot.describe_inflight = false;
                                            if let Some(req_id) = boot.wait_describe.take() {
                                                if let Some(decoded) = deliver_boot(req_id, &val, &hints)? {
                                                    enqueue(decoded, line.len())?;
                                                }
                                            } else {
                                                boot.describe = Some(val);
                                            }
                                            continue;
                                        }
                                        "gpui-boot-setup" => {
                                            boot.setup_inflight = false;
                                            if let Some(req_id) = boot.wait_setup.take() {
                                                if let Some(decoded) = deliver_boot(req_id, &val, &hints)? {
                                                    enqueue(decoded, line.len())?;
                                                }
                                            } else {
                                                boot.setup = Some(val);
                                            }
                                            continue;
                                        }
                                        "gpui-boot-list" => {
                                            let compact = boot.list_inflight.take().unwrap_or(false);
                                            if let Some((req_id, want_compact)) = boot.wait_list.take()
                                                && want_compact == compact
                                            {
                                                if let Some(decoded) = deliver_boot(req_id, &val, &hints)? {
                                                    enqueue(decoded, line.len())?;
                                                }
                                            } else {
                                                boot.list = Some((compact, val));
                                            }
                                            continue;
                                        }
                                        _ => {}
                                    }
                                }
                                match decode_with_hints(line.as_bytes(), false, Some(&hints)) {
                                    Ok(Some(Incoming::Disconnected(reason))) => return Err(reason),
                                    Ok(Some(decoded)) => enqueue(decoded, line.len())?,
                                    Ok(None) => {}
                                    Err(_) => return Err("Invalid gateway frame".to_owned()),
                                }
                            }
                        }
                    }
                    outgoing_frame = outgoing.recv() => {
                        let Ok(frame) = outgoing_frame else {
                            return Ok::<(), String>(());
                        };
                        // One-shot dedup for pipelined cold-start handshake & first sidebar listing.
                        if (boot.cap.is_some()
                            || boot.describe.is_some()
                            || boot.setup.is_some()
                            || boot.list.is_some()
                            || boot.cap_inflight
                            || boot.describe_inflight
                            || boot.setup_inflight
                            || boot.list_inflight.is_some())
                            && let Ok(val) = serde_json::from_str::<Value>(&frame)
                            && let Some(req_id) = val.get("id").and_then(Value::as_u64)
                            && let Some(method) = val.get("method").and_then(Value::as_str)
                        {
                            let params = &val["params"];
                            match method {
                                "client.capabilities"
                                    if params["desktop_local"] == true
                                        && params.as_object().is_some_and(|m| m.len() == 1) =>
                                {
                                    if let Some(cached) = boot.cap.take() {
                                        if let Some(decoded) = deliver_boot(req_id, &cached, &hints)? {
                                            enqueue(decoded, 128)?;
                                        }
                                        continue;
                                    }
                                    if boot.cap_inflight && boot.wait_cap.is_none() {
                                        boot.wait_cap = Some(req_id);
                                        continue;
                                    }
                                }
                                "runtime.describe"
                                    if params.as_object().is_some_and(|m| m.is_empty()) =>
                                {
                                    if let Some(cached) = boot.describe.take() {
                                        if let Some(decoded) = deliver_boot(req_id, &cached, &hints)? {
                                            enqueue(decoded, 256)?;
                                        }
                                        continue;
                                    }
                                    if boot.describe_inflight && boot.wait_describe.is_none() {
                                        boot.wait_describe = Some(req_id);
                                        continue;
                                    }
                                }
                                "setup.status"
                                    if params.as_object().is_some_and(|m| m.is_empty()) =>
                                {
                                    if let Some(cached) = boot.setup.take() {
                                        if let Some(decoded) = deliver_boot(req_id, &cached, &hints)? {
                                            enqueue(decoded, 128)?;
                                        }
                                        continue;
                                    }
                                    if boot.setup_inflight && boot.wait_setup.is_none() {
                                        boot.wait_setup = Some(req_id);
                                        continue;
                                    }
                                }
                                "session.list"
                                    if params["scope"] == "stored"
                                        && params["picker"] == true
                                        && params["chats_only"] == true
                                        && params["limit"] == 80
                                        && params.get("cursor").is_none_or(Value::is_null)
                                        && params.get("query").is_none_or(Value::is_null)
                                        && params.get("if_none_match").is_none_or(Value::is_null) =>
                                {
                                    let want_compact = params["compact"].as_bool().unwrap_or(false);
                                    if let Some((got_compact, cached)) = boot.list.take() {
                                        if got_compact == want_compact {
                                            if let Some(decoded) = deliver_boot(req_id, &cached, &hints)? {
                                                enqueue(decoded, 4096)?;
                                            }
                                            continue;
                                        }
                                    } else if boot.list_inflight == Some(want_compact) && boot.wait_list.is_none() {
                                        boot.wait_list = Some((req_id, want_compact));
                                        continue;
                                    }
                                }
                                _ => {}
                            }
                        }
                        // Fast path: plain JSON-RPC & voice_live frames go straight onto the WS without re-parsing.
                        let is_special = frame.contains("\"http_get\"")
                            || frame.contains("\"http_post\"")
                            || frame.contains("\"http_put\"")
                            || frame.contains("\"native_plugin\"")
                            || (frame.contains("\"audio\"") && !frame.contains("\"jsonrpc\""));
                        if !is_special {
                            let msg = match codec.as_mut() {
                                Some(c) => Message::Binary(c.encode(&frame).map_err(|_| "Invalid gateway frame".to_owned())?.into()),
                                None => Message::Text(frame.into()),
                            };
                            socket.send(msg).await.map_err(|_| "Gateway disconnected".to_owned())?;
                            continue;
                        }
                        let Ok(value) = serde_json::from_str::<Value>(&frame) else {
                            continue;
                        };
                        if value.get("jsonrpc").is_none() && value.get("audio").and_then(Value::as_str).is_some() {
                            if let Ok(mut guard) = audio_streams_reader.lock() {
                                handle_audio_frame(
                                    &endpoint,
                                    &value,
                                    &mut guard,
                                    audio_tx.clone(),
                                );
                            }
                            continue;
                        }
                        if value.get("native_plugin").is_some() {
                            let Some(id) = value["id"].as_u64() else { continue; };
                            match plugin_frame(&value, &endpoint.profile_name, &endpoint.profile_id) {
                                Ok(Some(rpc_frame)) => {
                                    let text = rpc_frame.to_string();
                                    let msg = match codec.as_mut() {
                                        Some(c) => Message::Binary(c.encode(&text).map_err(|_| "Invalid gateway frame".to_owned())?.into()),
                                        None => Message::Text(text.into()),
                                    };
                                    socket.send(msg).await.map_err(|_| "Gateway disconnected".to_owned())?;
                                }
                                Ok(None) if reads.len() < 4 => {
                                    let ep = endpoint.clone();
                                    let client = http_client.clone();
                                    reads.spawn(async move {
                                        local_plugin_http(ep, client, value).await
                                    });
                                }
                                Ok(None) => {
                                    enqueue(Incoming::Reply { id, reply: Reply::Refused("gateway_busy".into()) }, 64)?;
                                }
                                Err(_) => {
                                    enqueue(Incoming::Reply { id, reply: Reply::Refused("plugin_request_refused".into()) }, 64)?;
                                }
                            }
                        } else if ["http_get", "http_post", "http_put"].iter().any(|k| value.get(*k).is_some()) {
                            let Some(id) = value["id"].as_u64() else { continue; };
                            if reads.len() >= 4 {
                                enqueue(Incoming::Reply { id, reply: Reply::Refused("gateway_busy".into()) }, 64)?;
                            } else {
                                let ep = endpoint.clone();
                                let client = http_client.clone();
                                reads.spawn(async move {
                                    local_workflow_http(ep, client, value).await
                                });
                            }
                        } else {
                            let msg = match codec.as_mut() {
                                Some(c) => Message::Binary(c.encode(&frame).map_err(|_| "Invalid gateway frame".to_owned())?.into()),
                                None => Message::Text(frame.into()),
                            };
                            socket.send(msg).await.map_err(|_| "Gateway disconnected".to_owned())?;
                        }
                    }
                    reply = reads.join_next(), if !reads.is_empty() => {
                        if let Some(Ok((_id, reply_val))) = reply {
                            let text = reply_val.to_string();
                            if let Ok(Some(decoded)) = decode_with_hints(text.as_bytes(), false, Some(&hints)) {
                                enqueue(decoded, text.len())?;
                            }
                        }
                    }
                    audio_in = audio_rx.recv() => {
                        if let Ok((frame, size)) = audio_in {
                            enqueue(frame, size)?;
                        }
                    }
                }
            }
        };

        tokio::pin!(delivery, reader);
        let res = tokio::select! {
            r = &mut delivery => return r,
            r = &mut reader => r,
        };
        if let Ok(mut guard) = audio_streams.lock() {
            for (_, (_, handle)) in guard.drain() {
                handle.abort();
            }
        }
        spool.close();
        let _ = delivery.await;
        res
    }

    async fn local_http_request(
        endpoint: &LocalEndpoint,
        client: &reqwest::Client,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        timeout_secs: u64,
    ) -> Result<Value, (Failure, Option<String>)> {
        let ep = endpoint.clone();
        let ticket = tokio::task::spawn_blocking(move || mint_ticket(&ep, "native-http"))
            .await
            .ok()
            .flatten()
            .ok_or((Failure::Network, None))?;
        let url = format!("{}{}", endpoint.api_origin, path);
        let mut req = client
            .request(method, &url)
            .header("X-Hermes-Gateway-Ticket", ticket)
            .header("Accept-Encoding", "gzip")
            .timeout(Duration::from_secs(timeout_secs));
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await.map_err(|_| (Failure::Network, None))?;
        let status = resp.status().as_u16();
        let is_gzip = resp
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().contains("gzip"));
        let raw = resp.bytes().await.map_err(|_| (Failure::Network, None))?;
        if !(200..300).contains(&status) {
            let detail =
                (raw.len() <= 16 * 1024).then(|| String::from_utf8_lossy(&raw).into_owned());
            return Err((Failure::Http(status), detail));
        }
        if raw.len() > FRAME_LIMIT {
            return Err((Failure::InvalidResponse, None));
        }
        let bytes = if is_gzip {
            let dec = flate2::read::GzDecoder::new(&raw[..]);
            let mut out = Vec::new();
            dec.take(FRAME_LIMIT as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|_| (Failure::InvalidResponse, None))?;
            if out.len() > FRAME_LIMIT {
                return Err((Failure::InvalidResponse, None));
            }
            out
        } else {
            raw.to_vec()
        };
        serde_json::from_slice(&bytes).map_err(|_| (Failure::InvalidResponse, None))
    }

    async fn local_plugin_http(
        endpoint: LocalEndpoint,
        client: reqwest::Client,
        frame: Value,
    ) -> (u64, Value) {
        let id = frame["id"].as_u64().unwrap_or(0);
        let Ok((method, path, body)) = plugin_route(&frame, &endpoint.profile_name) else {
            return (
                id,
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"plugin_request_refused"}}),
            );
        };
        let timeout_secs = frame["native_plugin"]["timeout_secs"]
            .as_u64()
            .unwrap_or(30)
            .clamp(1, 180);
        let reply = match local_http_request(
            &endpoint,
            &client,
            method,
            &path,
            body.as_ref(),
            timeout_secs,
        )
        .await
        {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err((error, _)) => {
                let msg = match error {
                    Failure::Http(403) => "plugin_disabled",
                    Failure::Http(404)
                        if frame["native_plugin"]["plugin"] == "hermes-genui"
                            && frame["native_plugin"]["route"]["path"]
                                .as_str()
                                .is_some_and(|p| p.starts_with("/blocks/")) =>
                    {
                        "board_unavailable"
                    }
                    Failure::Http(404) => "plugin_unavailable",
                    Failure::Http(405) => "plugin_route_unavailable",
                    Failure::Http(502) => "plugin_failed",
                    Failure::Http(504) => "plugin_timeout",
                    Failure::SignInRequired
                    | Failure::Network
                    | Failure::Http(_)
                    | Failure::ImageAccessDenied
                    | Failure::InvalidResponse
                    | Failure::CredentialStore
                    | Failure::LoginTimeout
                    | Failure::InvalidCallback => "gateway_read_failed",
                };
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":msg}})
            }
        };
        (id, reply)
    }

    async fn local_workflow_http(
        endpoint: LocalEndpoint,
        client: reqwest::Client,
        frame: Value,
    ) -> (u64, Value) {
        let id = frame["id"].as_u64().unwrap_or(0);
        let Ok((method, path, body)) = workflow_route(&frame, &endpoint.profile_name) else {
            return (
                id,
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"unsupported_request"}}),
            );
        };
        let reply = match local_http_request(&endpoint, &client, method, &path, body.as_ref(), 12)
            .await
        {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err((Failure::Http(code), detail))
                if frame["http_post"] == "/api/audio/transcribe"
                    && matches!(code, 400 | 413 | 422) =>
            {
                if let Some(detail) = detail.as_deref().and_then(crate::dictation::refusal_reason) {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"transcription_failed","data":{"detail":detail}}})
                } else {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":format!("http_{code}")}})
                }
            }
            Err((Failure::Http(code), _)) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":format!("http_{code}")}})
            }
            Err((Failure::InvalidResponse, _)) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"page_response_too_large"}})
            }
            Err(_) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"gateway_read_failed"}})
            }
        };
        (id, reply)
    }

    fn handle_audio_frame(
        endpoint: &LocalEndpoint,
        frame: &Value,
        streams: &mut HashMap<u64, (Sender<Message>, tokio::task::JoinHandle<()>)>,
        audio_tx: Sender<(Incoming, usize)>,
    ) {
        let Some(stream_id) = frame.get("stream").and_then(Value::as_u64) else {
            return;
        };
        let Some(op) = frame.get("audio").and_then(Value::as_str) else {
            return;
        };
        let send_closed = |reason: &str| {
            let v = json!({"audio_in":"closed","stream":stream_id,"reason":reason});
            if let Some(a) = crate::voice::parse(&v) {
                let _ = audio_tx.try_send((Incoming::Audio(a), 64));
            }
        };
        match op {
            "open" => {
                let socket_kind = frame.get("socket").and_then(Value::as_str).unwrap_or("");
                let audio_path = match socket_kind {
                    "transcribe" => "/api/audio/transcribe-stream",
                    "speak" => "/api/audio/speak-stream",
                    "transcribe_preview" => "/api/audio/transcribe-stream",
                    _ => {
                        send_closed("refused");
                        return;
                    }
                };
                if streams.contains_key(&stream_id) || streams.len() >= 4 {
                    send_closed("refused");
                    return;
                }
                let (tx, rx) = async_channel::bounded::<Message>(1024);
                let ep = endpoint.clone();
                let preview = socket_kind == "transcribe_preview";
                let tx_out = audio_tx.clone();
                let handle = tokio::spawn(async move {
                    run_audio_stream(ep, stream_id, audio_path, preview, rx, tx_out).await;
                });
                streams.insert(stream_id, (tx, handle));
            }
            "pcm" => {
                let Some((tx, _)) = streams.get(&stream_id) else {
                    return;
                };
                let b64 = frame.get("data").and_then(Value::as_str).unwrap_or("");
                let Ok(pcm) = base64::engine::general_purpose::STANDARD.decode(b64) else {
                    if let Some((_, h)) = streams.remove(&stream_id) {
                        h.abort();
                    }
                    send_closed("backlog");
                    return;
                };
                if tx.try_send(Message::Binary(pcm.into())).is_err() {
                    if let Some((_, h)) = streams.remove(&stream_id) {
                        h.abort();
                    }
                    send_closed("backlog");
                }
            }
            "send" => {
                let Some((tx, _)) = streams.get(&stream_id) else {
                    return;
                };
                let Some(msg) = frame.get("message").filter(|v| v.is_object()) else {
                    return;
                };
                if tx.try_send(Message::Text(msg.to_string().into())).is_err() {
                    if let Some((_, h)) = streams.remove(&stream_id) {
                        h.abort();
                    }
                    send_closed("backlog");
                }
            }
            "close" => {
                if let Some((_, h)) = streams.remove(&stream_id) {
                    h.abort();
                }
            }
            _ => {}
        }
    }

    async fn run_audio_stream(
        endpoint: LocalEndpoint,
        stream_id: u64,
        audio_path: &str,
        preview: bool,
        rx: Receiver<Message>,
        audio_tx: Sender<(Incoming, usize)>,
    ) {
        let ep_for_ticket = endpoint.clone();
        let ticket =
            tokio::task::spawn_blocking(move || mint_ticket(&ep_for_ticket, "interactive"))
                .await
                .ok()
                .flatten();
        let Some(ticket) = ticket else {
            let v = json!({"audio_in":"closed","stream":stream_id,"reason":"ticket_unavailable"});
            if let Some(a) = crate::voice::parse(&v) {
                let _ = audio_tx.send((Incoming::Audio(a), 64)).await;
            }
            return;
        };
        let qs = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("profile", &endpoint.profile_name);
            if preview {
                query.append_pair("mode", "preview");
            }
            query.finish()
        };
        let ws_base = endpoint
            .api_origin
            .replacen("https:", "wss:", 1)
            .replacen("http:", "ws:", 1);
        let url = format!("{ws_base}{audio_path}?{qs}");
        let Ok(mut req) = url.into_client_request() else {
            return;
        };
        let Ok(proto) = format!("{PROTOCOL}, hermes-gateway-ticket.{ticket}").parse() else {
            return;
        };
        req.headers_mut().insert("Sec-WebSocket-Protocol", proto);
        let cfg = WebSocketConfig::default()
            .max_message_size(Some(AUDIO_FRAME_LIMIT))
            .max_frame_size(Some(AUDIO_FRAME_LIMIT));
        let Ok(Ok((mut ws, resp))) = timeout(
            Duration::from_secs(5),
            connect_async_with_config(req, Some(cfg), false),
        )
        .await
        else {
            let v = json!({"audio_in":"closed","stream":stream_id,"reason":"stream_failed"});
            if let Some(a) = crate::voice::parse(&v) {
                let _ = audio_tx.send((Incoming::Audio(a), 64)).await;
            }
            return;
        };
        if resp
            .headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|v| v.to_str().ok())
            != Some(PROTOCOL)
        {
            let v = json!({"audio_in":"closed","stream":stream_id,"reason":"protocol_mismatch"});
            if let Some(a) = crate::voice::parse(&v) {
                let _ = audio_tx.send((Incoming::Audio(a), 64)).await;
            }
            return;
        }
        let mut reason = "closed";
        loop {
            tokio::select! {
                out = rx.recv() => {
                    let Ok(msg) = out else { break; };
                    if ws.send(msg).await.is_err() {
                        reason = "stream_failed";
                        break;
                    }
                }
                inc = ws.next() => {
                    match inc {
                        Some(Ok(Message::Binary(pcm))) => {
                            let encoded = base64::engine::general_purpose::STANDARD.encode(&pcm);
                            let v = json!({"audio_in":"pcm","stream":stream_id,"data":encoded});
                            if let Some(a) = crate::voice::parse(&v) {
                                let _ = audio_tx.send((Incoming::Audio(a), pcm.len())).await;
                            }
                        }
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(parsed) = serde_json::from_str::<Value>(&text)
                                && parsed.is_object()
                            {
                                let v = json!({"audio_in":"message","stream":stream_id,"message":parsed});
                                if let Some(a) = crate::voice::parse(&v) {
                                    let _ = audio_tx.send((Incoming::Audio(a), text.len())).await;
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Err(_)) => {
                            reason = "stream_failed";
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
        let _ = ws.close(None).await;
        let v = json!({"audio_in":"closed","stream":stream_id,"reason":reason});
        if let Some(a) = crate::voice::parse(&v) {
            let _ = audio_tx.send((Incoming::Audio(a), 64)).await;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn loopback_origin_validation_rejects_non_loopback_and_paths() {
            assert!(is_valid_loopback_origin("http://127.0.0.1:8765"));
            assert!(is_valid_loopback_origin("http://[::1]:8765"));
            assert!(!is_valid_loopback_origin("http://127.0.0.1:8765/api"));
            assert!(!is_valid_loopback_origin("http://192.168.1.10:8765"));
            assert!(!is_valid_loopback_origin("http://example.com:8765"));
            assert!(!is_valid_loopback_origin("http://127.0.0.1"));
        }

        #[test]
        fn home_hash_is_16_hex_chars() {
            let h = home_hash(Path::new("/tmp/pantheon-test-home"));
            assert_eq!(h.len(), 16);
            assert!(h.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}
