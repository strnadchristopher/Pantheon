use super::auth::{Failure, SharedSession};
use crate::{
    gateway::{Incoming, decode},
    wire::Identity,
};
use async_channel::{Receiver, Sender};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::{
    task::JoinSet,
    time::{Duration, timeout},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use url::Url;

const FRAME_LIMIT: usize = 8 * 1024 * 1024;
const BACKLOG_BYTES: usize = 64 * 1024 * 1024;
const PROTOCOL: &str = "hermes-gateway-v1";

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
                    result = run(&remote, outgoing_rx, incoming.clone(), stats.clone()) => result,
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
    Ok(request)
}

async fn run(
    remote: &Remote,
    outgoing: Receiver<String>,
    incoming: Sender<Incoming>,
    stats: Arc<Mutex<Stats>>,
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
    if response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        != Some(PROTOCOL)
    {
        return Err(Failure::InvalidResponse);
    }
    socket
        .send(Message::Text(
            json!({"jsonrpc":"2.0","id":0,"method":"runtime.describe","params":{}})
                .to_string()
                .into(),
        ))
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
        let mut profile_name = String::new();
        let mut profile_id = String::new();
        let mut early = Vec::new();
        let mut early_bytes = 0;
        let bootstrap_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut ping = tokio::time::interval(Duration::from_secs(20));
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
                    if last_frame.elapsed() > Duration::from_secs(60) { return Err(Failure::Network); }
                    socket.send(Message::Ping(Vec::new().into())).await.map_err(|_| Failure::Network)?;
                }
                frame = socket.next() => {
                    let frame = frame.ok_or(Failure::Network)?.map_err(|_| Failure::Network)?;
                    last_frame = Instant::now();
                    match frame {
                        Message::Text(text) => {
                            let value: Value = serde_json::from_str(&text).map_err(|_| Failure::InvalidResponse)?;
                            if value["jsonrpc"] != "2.0" { return Err(Failure::InvalidResponse); }
                            stats.lock().unwrap().observe(&value);
                            if value["id"] == 0 && !identity {
                                let id: Identity = serde_json::from_value(value["result"].clone()).map_err(|_| Failure::InvalidResponse)?;
                                if id.profile_id.is_empty() || id.instance_id.is_empty() { return Err(Failure::InvalidResponse); }
                                pending_identity = Some(id);
                                socket.send(Message::Text(json!({"jsonrpc":"2.0","id":"gpui-profile","method":"profiles.list","params":{"include_sessions":false}}).to_string().into())).await.map_err(|_| Failure::Network)?;
                            } else if value["id"] == "gpui-profile" && !identity {
                                let id = pending_identity.take().ok_or(Failure::InvalidResponse)?;
                                let profiles: crate::wire::ProfilePage = serde_json::from_value(value["result"].clone()).map_err(|_| Failure::InvalidResponse)?;
                                profile_name = profiles.profiles.into_iter().find(|row| row.path.as_deref() == Some(&id.profile_id))
                                    .map(|row| row.name).ok_or(Failure::InvalidResponse)?;
                                identity = true;
                                profile_id = id.profile_id.clone();
                                enqueue(Incoming::Connected(id), text.len())?;
                                for (frame, size) in early.drain(..) { enqueue(frame, size)?; }
                            } else if let Some(frame) = decode(text.as_bytes(), false).map_err(|_| Failure::InvalidResponse)? {
                                if identity { enqueue(frame, text.len())?; }
                                else {
                                    early_bytes += text.len();
                                    if early_bytes > BACKLOG_BYTES || early.len() >= 8192 { return Err(Failure::InvalidResponse); }
                                    early.push((frame, text.len()));
                                }
                            }
                        }
                        Message::Ping(data) => socket.send(Message::Pong(data)).await.map_err(|_| Failure::Network)?,
                        Message::Close(_) => return Err(Failure::Network),
                        Message::Binary(_) => return Err(Failure::InvalidResponse),
                        _ => {}
                    }
                }
                frame = outgoing.recv(), if identity => {
                    let frame = frame.map_err(|_| Failure::Network)?;
                    let value: Value = serde_json::from_str(&frame).map_err(|_| Failure::InvalidResponse)?;
                    if value.get("native_plugin").is_some() {
                        // Quota remains a fixed CLI capability; REST stays in its plugin namespace.
                        match plugin_frame(&value, &profile_name, &profile_id) {
                            Ok(Some(frame)) => socket.send(Message::Text(frame.to_string().into())).await.map_err(|_| Failure::Network)?,
                            Ok(None) if reads.len() < 4 => {
                                let session = remote.session.clone();
                                let profile = profile_name.clone();
                                let owner = profile_id.clone();
                                reads.spawn(async move { plugin_http(session, value, &profile, &owner).await });
                            }
                            Ok(None) => enqueue(Incoming::Reply { id: value["id"].as_u64().ok_or(Failure::InvalidResponse)?,
                                reply: crate::gateway::Reply::Refused("gateway_busy".into()) }, 64)?,
                            Err(_) => enqueue(Incoming::Reply { id: value["id"].as_u64().ok_or(Failure::InvalidResponse)?,
                                reply: crate::gateway::Reply::Refused("plugin_request_refused".into()) }, 64)?,
                        }
                    } else if value.get("http_get").is_some() || value.get("http_post").is_some() {
                        if reads.len() >= 4 {
                            enqueue(crate::gateway::Incoming::Reply { id: value["id"].as_u64().ok_or(Failure::InvalidResponse)?,
                                reply: crate::gateway::Reply::Refused("gateway busy".into()) }, 64)?;
                        } else {
                            let session = remote.session.clone();
                            let profile = profile_name.clone();
                            reads.spawn(async move { workflow(session, value, &profile).await });
                        }
                    } else {
                        socket.send(Message::Text(frame.into())).await.map_err(|_| Failure::Network)?;
                    }
                }
                reply = reads.join_next(), if !reads.is_empty() => {
                    let (id, reply) = reply.ok_or(Failure::Network)?.map_err(|_| Failure::Network)??;
                    let size = reply.to_string().len();
                    if let Some(frame) = decode(reply.to_string().as_bytes(), false).map_err(|_| Failure::InvalidResponse)? {
                        let _ = id;
                        enqueue(frame, size)?;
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
fn plugin_frame(frame: &Value, profile: &str, profile_id: &str) -> Result<Option<Value>, Failure> {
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

fn plugin_route(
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

async fn plugin_http(
    session: SharedSession,
    frame: Value,
    profile: &str,
    owner: &str,
) -> Result<(u64, Value), Failure> {
    let id = frame["id"].as_u64().ok_or(Failure::InvalidResponse)?;
    plugin_frame(&frame, profile, owner)?;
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
        Err(error) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":match error {
            Failure::Http(403) => "plugin_disabled",
                    Failure::Http(404) if frame["native_plugin"]["plugin"] == "hermes-genui" && frame["native_plugin"]["route"]["path"].as_str().is_some_and(|p| p.starts_with("/blocks/")) => "board_unavailable",
                    Failure::Http(404) => "plugin_unavailable",
            Failure::Http(405) => "plugin_route_unavailable",
                    Failure::Http(502) => "plugin_failed",
                    Failure::Http(504) => "plugin_timeout",
            _ => "plugin_load_failed",
        }}}),
    };
    Ok((id, reply))
}

fn workflow_route(
    frame: &Value,
    profile: &str,
) -> Result<(reqwest::Method, String, Option<Value>), Failure> {
    let post = frame.get("http_post").is_some();
    let route = frame[if post { "http_post" } else { "http_get" }]
        .as_str()
        .ok_or(Failure::InvalidResponse)?;
    let mut params = frame["params"]
        .as_object()
        .cloned()
        .ok_or(Failure::InvalidResponse)?;
    let route = match (post, route) {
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
            | "/api/hermes/update/check"
            | "/api/actions/hermes-update/status"
            | "/api/git/status"
            | "/api/git/review/list"
            | "/api/git/file-diff"
            | "/api/fs/read-text"
            | "/api/fs/read-data-url",
        )
        | (
            true,
            "/api/cron/jobs"
            | "/api/hermes/update"
            | "/api/audio/transcribe"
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
    let (method, path, body) = workflow_route(&frame, profile)?;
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
                Failure::Http(_) => "gateway_http_failed", _ => "gateway_read_failed",
            }}})
        }
    };
    Ok((id, reply))
}

#[cfg(test)]
mod tests {
    use super::*;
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
        match timeout(Duration::from_secs(5), inbox.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Incoming::ServerRequest { id, method } => {
                assert_eq!(method, "secret");
                gateway.unsupported_request(&id).unwrap();
            }
            other => panic!("unexpected: {other:?}"),
        }
        peer.await.unwrap();
        drop(gateway);
    }
}
