//! Real remote authentication, stream and TCP recovery. No machine credentials.
use hermes_desktop_gpui::{
    gateway::{Gateway, Incoming, Launch, Mode},
    remote::{
        Remote,
        auth::{Failure, Session, TokenStore, Tokens},
    },
    wire::*,
};
use serde_json::{Value, json};
use std::{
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
struct Fixture {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    output: BufReader<ChildStdout>,
    directory: PathBuf,
}
impl Fixture {
    fn start() -> (Self, String) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let directory = root.join("../../.lane").join(format!(
            "remote-integration-{}-{}",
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
            "SYSTEMROOT",
            "SYSTEMDRIVE",
            "WINDIR",
            "COMSPEC",
            "TEMP",
            "TMP",
            "PATHEXT",
            "LOCALAPPDATA",
            "APPDATA",
            "PROGRAMDATA",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .env("HOME", directory.join("bootstrap-user"))
            .env("USERPROFILE", directory.join("bootstrap-user"))
            .env("HERMES_HOME", directory.join("bootstrap-home"))
            .arg(root.join("scripts/remote_fixture.py"))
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
            directory,
        };
        let ready = fixture.read();
        assert_eq!(ready["ready"], true);
        let base = ready["base"].as_str().unwrap().to_owned();
        (fixture, base)
    }
    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("fixture status JSON")
    }
    fn command(&mut self, command: &str) -> Value {
        writeln!(self.input.lock().unwrap(), "{}", json!({"command":command})).unwrap();
        self.read()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = writeln!(self.input.lock().unwrap(), "{}", json!({"command":"stop"}));
        // Only this fixture child and its own daemon are terminated.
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
fn next(rx: &async_channel::Receiver<Incoming>) -> Incoming {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(40), async { rx.recv().await.unwrap() }).await
        })
        .expect("gateway frame deadline")
}
fn rpc<M: Method>(
    gateway: &mut Gateway,
    rx: &async_channel::Receiver<Incoming>,
    method: M,
) -> M::Reply {
    let id = gateway.request(method).unwrap();
    loop {
        match next(rx) {
            Incoming::Reply { id: got, reply } if got == id => return reply.decode::<M>().unwrap(),
            Incoming::Event(..) => {}
            other @ Incoming::Connected(_)
            | other @ Incoming::Reply { .. }
            | other @ Incoming::ServerRequest { .. }
            | other @ Incoming::Disconnected(_)
            | other @ Incoming::SignInRequired
            | other @ Incoming::Audio(_) => panic!("unexpected gateway frame: {other:?}"),
        }
    }
}
#[test]
fn authenticated_remote_stream_survives_tcp_loss_with_single_admission() {
    let (mut fixture, base) = Fixture::start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Arc::new(MemoryStore::default());
    let mut session = Session::new(base.clone(), store.clone()).unwrap();
    let input = fixture.input.clone();
    runtime
        .block_on(session.sign_in(move |url| {
            writeln!(input.lock().unwrap(), "{}", json!({"open":url})).map_err(|_| Failure::Network)
        }))
        .expect("real PKCE login through owned OIDC");
    let session = Arc::new(tokio::sync::Mutex::new(session));
    let launch = Launch {
        python: "must-never-spawn-python-for-remote".into(),
        mode: Mode::Attach { start: false },
        remote: Some(Remote {
            base,
            session: session.clone(),
            diagnostics: Some(fixture.directory.join("remote.log")),
        }),
    };
    let (mut gateway, inbox) = Gateway::launch(&launch).unwrap();
    let first = next(&inbox);
    assert!(
        matches!(first, Incoming::Connected(_)),
        "bootstrap: {first:?}"
    );
    rpc(
        &mut gateway,
        &inbox,
        Capabilities {
            desktop_local: false,
        },
    );
    let projects = rpc(
        &mut gateway,
        &inbox,
        ListProjects {
            if_none_match: Some(String::new()),
        },
    );
    assert_eq!(projects.projects.len(), 1);
    assert_eq!(projects.projects[0].name, "Legacy folder");
    assert!(projects.projects[0].color.is_empty());
    let projects_etag = projects.etag.expect("projects.list etag");
    let snapshot = rpc(
        &mut gateway,
        &inbox,
        Create {
            source: "gui",
            request_id: "remote-create".into(),
            client: None,
            reasoning: None,
            model: None,
        },
    );
    let sid = snapshot.session_id;
    let submit = || Submit {
        session_id: sid.clone(),
        input_id: "remote-once".into(),
        text: "Stream a long synthetic reply".into(),
        typed_style: None,
        voice: None,
        queued: None,
        attachments: Vec::new(),
        enhance: None,
    };
    rpc(&mut gateway, &inbox, submit());
    loop {
        if matches!(next(&inbox), Incoming::Event(ref e, _) if e.kind == "message.delta") {
            break;
        }
    }
    assert_eq!(fixture.command("drop")["dropped"], true);
    loop {
        if matches!(next(&inbox), Incoming::Disconnected(_)) {
            break;
        }
    }
    drop(gateway);
    assert_eq!(fixture.command("restore")["restored"], true);
    let (mut gateway, inbox) = Gateway::launch(&launch).unwrap();
    let first = next(&inbox);
    assert!(
        matches!(first, Incoming::Connected(_)),
        "bootstrap: {first:?}"
    );
    rpc(
        &mut gateway,
        &inbox,
        Capabilities {
            desktop_local: false,
        },
    );
    let recovered = rpc(
        &mut gateway,
        &inbox,
        Resume {
            session_id: sid.clone(),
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
    );
    let unchanged = rpc(
        &mut gateway,
        &inbox,
        ListProjects {
            if_none_match: Some(projects_etag.clone()),
        },
    );
    assert_eq!(unchanged.not_modified, Some(true));
    assert_eq!(unchanged.etag.as_deref(), Some(projects_etag.as_str()));
    assert!(recovered.running || recovered.messages.iter().any(|m| m.role == "assistant"));
    // Retry the durable input ID as a recovering outbox does after ambiguous delivery.
    rpc(&mut gateway, &inbox, submit());
    if recovered.running {
        loop {
            if matches!(next(&inbox), Incoming::Event(ref e, _) if e.kind == "message.complete") {
                break;
            }
        }
    }
    let snapshot = rpc(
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
    );
    assert_eq!(
        snapshot
            .messages
            .iter()
            .filter(|m| m.role == "user")
            .count(),
        1
    );
    assert_eq!(
        snapshot
            .messages
            .iter()
            .filter(|m| m.role == "assistant")
            .count(),
        1
    );
    assert!(
        snapshot
            .messages
            .iter()
            .find(|m| m.role == "assistant")
            .unwrap()
            .text()
            .len()
            > 1000
    );
    assert_eq!(fixture.command("status")["turn_calls"], 1);
    assert!(
        !std::fs::read_to_string(fixture.directory.join("remote.log"))
            .unwrap_or_default()
            .contains(&store.load("").unwrap().unwrap().access_token)
    );
    runtime.block_on(session.lock()).sign_out().unwrap();
    assert!(store.load("").unwrap().is_none());
}

/// A signed-in remote gateway over the owned fixture, past bootstrap.
fn remote(
    fixture: &Fixture,
    base: String,
) -> (Gateway, async_channel::Receiver<Incoming>, Identity) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut session = Session::new(base.clone(), Arc::new(MemoryStore::default())).unwrap();
    let input = fixture.input.clone();
    runtime
        .block_on(session.sign_in(move |url| {
            writeln!(input.lock().unwrap(), "{}", json!({"open":url})).map_err(|_| Failure::Network)
        }))
        .expect("real PKCE login through owned OIDC");
    let launch = Launch {
        python: "must-never-spawn-python-for-remote".into(),
        mode: Mode::Attach { start: false },
        remote: Some(Remote {
            base,
            session: Arc::new(tokio::sync::Mutex::new(session)),
            diagnostics: None,
        }),
    };
    let (mut gateway, inbox) = Gateway::launch(&launch).unwrap();
    let Incoming::Connected(identity) = next(&inbox) else {
        panic!("bootstrap")
    };
    rpc(
        &mut gateway,
        &inbox,
        Capabilities {
            desktop_local: false,
        },
    );
    (gateway, inbox, identity)
}

#[test]
fn remote_quota_plugin_request_is_served_through_the_pinned_quota_route() {
    use hermes_desktop_gpui::native_plugins::{Call, Scope, ScopedRpc};
    let (fixture, base) = Fixture::start();
    let (mut gateway, inbox, identity) = remote(&fixture, base);
    let rpc_handle = ScopedRpc::bind(
        "quota",
        Scope {
            connection: "remote".into(),
            profile: identity.profile_id,
            epoch: 1,
        },
    )
    .unwrap();
    let request = rpc_handle.quota::<Value>(false).unwrap().erase();
    let reply = rpc(&mut gateway, &inbox, Call(request));
    // The cli.exec envelope, not "unknown method"/an unparseable reply.
    assert_eq!(reply["blocked"], false, "{reply}");
    assert!(reply["code"].is_i64(), "{reply}");
}

#[test]
fn remote_stored_listing_shows_the_chats_not_just_cron_runs() {
    let (fixture, base) = Fixture::start();
    let (mut gateway, inbox, _) = remote(&fixture, base);
    let page = rpc(
        &mut gateway,
        &inbox,
        List {
            scope: "stored",
            picker: true,
            chats_only: true,
            limit: 80,
            cursor: None,
            query: None,
            compact: false,
            if_none_match: None,
        },
    );
    let titles: Vec<_> = page.sessions.iter().map(|row| row.title.as_str()).collect();
    for expected in [
        "Seeded unowned desktop chat",
        "Seeded login desktop chat",
        "Seeded owner desktop chat",
        "Seeded cli chat",
        "Seeded gui chat",
    ] {
        assert!(
            titles.contains(&expected),
            "{expected} missing from {titles:?}"
        );
    }
}

#[test]
fn remote_genui_reads_today_board_and_persists_state_in_the_owning_profile() {
    use hermes_desktop_gpui::native_plugins::{Call, Scope, ScopedRpc};
    let (mut fixture, base) = Fixture::start();
    let local = fixture.command("local-genui");
    assert_eq!(local["local_genui"], true, "{local}");
    assert_eq!(local["local_python"], true, "{local}");
    let (mut gateway, inbox, identity) = remote(&fixture, base);
    let handle = ScopedRpc::bind(
        "hermes-genui",
        Scope {
            connection: "remote".into(),
            profile: identity.profile_id,
            epoch: 1,
        },
    )
    .unwrap();
    let board = rpc(
        &mut gateway,
        &inbox,
        Call(handle.get::<Value>("/blocks/7f3a09bc").unwrap().erase()),
    );
    assert_eq!(board["blocks"][0]["text"], "Remote observatory");
    let today = rpc(
        &mut gateway,
        &inbox,
        Call(handle.get::<Value>("/dashboard").unwrap().erase()),
    );
    assert!(today["blocks"].is_array());
    rpc(
        &mut gateway,
        &inbox,
        Call(
            handle
                .put::<Value>("/blocks/7f3a09bc/state", json!({"state":{"check":[0]}}))
                .unwrap()
                .erase(),
        ),
    );
    let state = rpc(
        &mut gateway,
        &inbox,
        Call(
            handle
                .get::<Value>("/blocks/7f3a09bc/state")
                .unwrap()
                .erase(),
        ),
    );
    assert_eq!(state["state"]["check"], json!([0]));
    let inventory = rpc(
        &mut gateway,
        &inbox,
        hermes_desktop_gpui::native_plugins::ReadInventory::default(),
    );
    assert!(
        inventory
            .plugins
            .iter()
            .any(|p| p.name == "native-ui-example" && p.native_ui.is_some())
    );
    let mut python_scope = handle
        .get::<Value>("/dashboard")
        .unwrap()
        .erase()
        .scope()
        .clone();
    python_scope.connection = "remote".into();
    let python = ScopedRpc::bind("native-ui-example", python_scope).unwrap();
    let view = json!({"surface":"page","resource":"","session":null,"data":null,"local":{"count":4},"saved":{}});
    let reply = rpc(&mut gateway, &inbox, Call(python.python::<Value>(json!({"version":1,"operation":"act","view":view,"action":{"name":"record","value":{"payload":4}}})).unwrap().erase()));
    assert_eq!(reply["tree"]["children"][2]["text"], "4 checks recorded");
    assert_eq!(reply["effects"][0]["key"], "count");
}
