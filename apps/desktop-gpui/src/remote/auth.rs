//! Native PKCE contract shared with Electron's native-oauth.ts.
//! Tokens and HTTP error bodies deliberately have no Debug/log representation.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
    time::{Duration, Instant},
};
use url::Url;

pub const BACKOFF: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    SignInRequired,
    Network,
    Http(u16),
    ImageAccessDenied,
    InvalidResponse,
    CredentialStore,
    LoginTimeout,
    InvalidCallback,
}
impl Failure {
    pub fn message(self) -> &'static str {
        match self {
            Self::SignInRequired => "Sign-in required",
            Self::Network => {
                "Could not reach the remote gateway. Check the URL and network/VPN, then reconnect."
            }
            Self::Http(_) => "The remote gateway returned an HTTP error",
            Self::ImageAccessDenied => "The gateway denied access to this image",
            Self::InvalidResponse => "The remote gateway returned an invalid response",
            Self::CredentialStore => {
                "The OS credential store is unavailable. Unlock it and try again."
            }
            Self::LoginTimeout => "Sign-in timed out. Try again.",
            Self::InvalidCallback => "Sign-in callback was rejected",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_at: f64,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub user_id: String,
}
impl Tokens {
    fn parse(value: Value) -> Result<Self, Failure> {
        let tokens: Self = serde_json::from_value(value).map_err(|_| Failure::InvalidResponse)?;
        if tokens.access_token.is_empty() {
            return Err(Failure::InvalidResponse);
        }
        Ok(tokens)
    }
    fn needs_refresh(&self) -> bool {
        self.expires_at <= 0. || now_seconds() >= self.expires_at - 60.
    }
}
fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub fn account(base: &str) -> String {
    format!("{:x}", Sha256::digest(base.as_bytes()))
}

pub trait TokenStore: Send + Sync {
    fn load(&self, base: &str) -> Result<Option<Tokens>, Failure>;
    fn save(&self, base: &str, tokens: &Tokens) -> Result<(), Failure>;
    fn delete(&self, base: &str) -> Result<(), Failure>;
}

pub struct OsTokenStore;
impl OsTokenStore {
    fn entry(base: &str) -> Result<keyring::Entry, Failure> {
        keyring::Entry::new("com.pantheon.desktop-gpui.oauth", &account(base))
            .map_err(|_| Failure::CredentialStore)
    }
}
impl TokenStore for OsTokenStore {
    fn load(&self, base: &str) -> Result<Option<Tokens>, Failure> {
        match Self::entry(base)?.get_password() {
            Ok(secret) => {
                Tokens::parse(serde_json::from_str(&secret).map_err(|_| Failure::CredentialStore)?)
                    .map(Some)
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(Failure::CredentialStore),
        }
    }
    fn save(&self, base: &str, tokens: &Tokens) -> Result<(), Failure> {
        Self::entry(base)?
            .set_password(&serde_json::to_string(tokens).map_err(|_| Failure::CredentialStore)?)
            .map_err(|_| Failure::CredentialStore)
    }
    fn delete(&self, base: &str) -> Result<(), Failure> {
        match Self::entry(base)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(Failure::CredentialStore),
        }
    }
}

/// Send, and once more when a kept-alive connection turned out to be closed. The gateway closes idle
/// connections on its own clock, and over a slow link that close can still be on its way when the
/// connection is reused. Only a request that is safe to repeat goes again, never after a timeout.
async fn send(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let again = request.try_clone();
    match request.send().await {
        Err(error) if !error.is_timeout() && !error.is_connect() => {
            let Some((client, Ok(again))) = again.map(reqwest::RequestBuilder::build_split) else {
                return Err(error);
            };
            if !again.method().is_idempotent() {
                return Err(error);
            }
            client.execute(again).await
        }
        result => result,
    }
}

#[derive(Default)]
pub struct AuthBackoff {
    refused_until: Option<Instant>,
}
impl AuthBackoff {
    pub fn blocked(&self, now: Instant) -> bool {
        self.refused_until.is_some_and(|until| now < until)
    }
    pub fn record(&mut self, now: Instant) {
        if !self.blocked(now) {
            self.refused_until = Some(now + BACKOFF);
        }
    }
    pub fn clear(&mut self) {
        self.refused_until = None;
    }
}

/// One session object per URL. Holding this mutex serializes refresh rotation,
/// login and logout, so a late refresh cannot resurrect a signed-out identity.
pub type SharedSession = Arc<Mutex<Session>>;
pub struct Session {
    base: String,
    pub http: reqwest::Client,
    store: Arc<dyn TokenStore>,
    backoff: AuthBackoff,
}
impl Session {
    pub fn new(base: String, store: Arc<dyn TokenStore>) -> Result<Self, Failure> {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::ACCEPT_ENCODING,
            reqwest::header::HeaderValue::from_static("gzip"),
        );
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| Failure::Network)?;
        Ok(Self {
            base,
            http,
            store,
            backoff: AuthBackoff::default(),
        })
    }
    pub fn shared(base: String) -> Result<SharedSession, Failure> {
        Ok(Arc::new(Mutex::new(Self::new(
            base,
            Arc::new(OsTokenStore),
        )?)))
    }
    pub fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn refresh(&self, tokens: &Tokens) -> Result<Tokens, Failure> {
        if tokens.refresh_token.is_empty() {
            return Err(Failure::SignInRequired);
        }
        let response = self
            .http
            .post(self.endpoint("/auth/native/refresh"))
            .json(&json!({"refresh_token":tokens.refresh_token,"provider":tokens.provider}))
            .send()
            .await
            .map_err(|_| Failure::Network)?;
        // Electron drops the native token only on an authoritative refresh 401.
        if response.status().as_u16() == 401 {
            return Err(Failure::SignInRequired);
        }
        let tokens = Tokens::parse(response_json(response).await?)?;
        self.store.save(&self.base, &tokens)?;
        Ok(tokens)
    }
    async fn access(&self, force: bool) -> Result<Tokens, Failure> {
        let tokens = self
            .store
            .load(&self.base)?
            .ok_or(Failure::SignInRequired)?;
        if force || tokens.needs_refresh() {
            self.refresh(&tokens).await
        } else {
            Ok(tokens)
        }
    }
    async fn fetch(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        force: bool,
    ) -> Result<Value, Failure> {
        let tokens = self.access(force).await?;
        let image_read = method == reqwest::Method::GET
            && path.split('?').next() == Some("/api/fs/read-data-url");
        let mut request = self
            .http
            .request(method, self.endpoint(path))
            .bearer_auth(&tokens.access_token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let result = response_json(send(request).await.map_err(|_| Failure::Network)?).await;
        // A file-route 403 can come from the filesystem policy after authentication.
        if image_read && result == Err(Failure::Http(403)) {
            return Err(Failure::ImageAccessDenied);
        }
        result
    }
    pub async fn request(
        &mut self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failure> {
        if self.backoff.blocked(Instant::now()) {
            return Err(Failure::SignInRequired);
        }
        let mut result = self.fetch(method.clone(), path, body, false).await;
        // A saved bearer can be invalid before its declared expiry. Force one
        // refresh, just as Electron does before classifying a mint as reauth.
        if matches!(result, Err(Failure::Http(401 | 403))) {
            result = self.fetch(method, path, body, true).await;
        }
        if matches!(
            result,
            Err(Failure::Http(401 | 403) | Failure::SignInRequired)
        ) {
            // A failed refresh is authoritative. Never erase tokens on a 5xx,
            // timeout or DNS error. Missing credentials also enter the backoff.
            self.store.delete(&self.base)?;
            self.backoff.record(Instant::now());
            return Err(Failure::SignInRequired);
        }
        result
    }
    /// Plugin work must not hold the refresh-rotation lock during network I/O.
    /// A plugin's 403 is consent refusal, not an account sign-out.
    pub async fn plugin_request(
        shared: SharedSession,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failure> {
        for force in [false, true] {
            let (http, endpoint, tokens) = {
                let session = shared.lock().await;
                if session.backoff.blocked(Instant::now()) {
                    return Err(Failure::SignInRequired);
                }
                (
                    session.http.clone(),
                    session.endpoint(path),
                    session.access(force).await?,
                )
            };
            let mut request = http
                .request(method.clone(), endpoint)
                .bearer_auth(&tokens.access_token);
            if let Some(body) = body {
                request = request.json(body);
            }
            let result = response_json(send(request).await.map_err(|_| Failure::Network)?).await;
            if result != Err(Failure::Http(401)) || force {
                return result;
            }
        }
        Err(Failure::SignInRequired)
    }

    /// Like `plugin_request`, but a refused request (400/413/422) keeps the
    /// server's `detail`, so a failed transcription can say why. Only the
    /// transcription upload uses it.
    pub async fn detailed_request(
        shared: SharedSession,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, (Failure, Option<String>)> {
        for force in [false, true] {
            let (http, endpoint, tokens) = {
                let session = shared.lock().await;
                if session.backoff.blocked(Instant::now()) {
                    return Err((Failure::SignInRequired, None));
                }
                (
                    session.http.clone(),
                    session.endpoint(path),
                    session
                        .access(force)
                        .await
                        .map_err(|failure| (failure, None))?,
                )
            };
            let mut request = http
                .request(method.clone(), endpoint)
                .bearer_auth(&tokens.access_token);
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = send(request).await.map_err(|_| (Failure::Network, None))?;
            let status = response.status().as_u16();
            if matches!(status, 400 | 413 | 422) {
                let detail = response
                    .bytes()
                    .await
                    .ok()
                    .filter(|bytes| bytes.len() <= 16 * 1024)
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .and_then(|value| value["detail"].as_str().map(str::to_owned));
                return Err((Failure::Http(status), detail));
            }
            let result = response_json(response).await;
            if result != Err(Failure::Http(401)) || force {
                return result.map_err(|failure| (failure, None));
            }
        }
        Err((Failure::SignInRequired, None))
    }

    pub async fn ticket(&mut self) -> Result<String, Failure> {
        let mut last = Failure::Network;
        for delay in [0, 250, 750] {
            if delay != 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            match self
                .request(reqwest::Method::POST, "/api/auth/ws-ticket", None)
                .await
            {
                Ok(value) => {
                    return value["ticket"]
                        .as_str()
                        .filter(|ticket| !ticket.is_empty())
                        .map(str::to_owned)
                        .ok_or(Failure::InvalidResponse);
                }
                Err(error @ (Failure::SignInRequired | Failure::CredentialStore)) => {
                    return Err(error);
                }
                Err(error) => last = error,
            }
        }
        Err(last)
    }
    pub fn sign_out(&mut self) -> Result<(), Failure> {
        self.store.delete(&self.base)?;
        self.backoff.record(Instant::now());
        Ok(())
    }

    /// The caller invokes this ONLY for an explicit Sign in action.
    pub async fn sign_in(
        &mut self,
        open: impl FnOnce(&str) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| Failure::Network)?;
        let redirect = format!(
            "http://127.0.0.1:{}/callback",
            listener.local_addr().map_err(|_| Failure::Network)?.port()
        );
        let pkce = Pkce::new();
        let authorize = pkce.authorize(&self.base, &redirect)?;
        open(authorize.as_str())?;
        let code = tokio::time::timeout(Duration::from_secs(300), async {
            loop {
                let (mut socket, peer) = listener.accept().await.map_err(|_| Failure::Network)?;
                if !peer.ip().is_loopback() { continue; }
                let mut bytes = Vec::new();
                // Bound and time out each request; favicon and slow connections
                // cannot consume the whole login window or unbounded memory.
                let read = tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        let byte = socket.read_u8().await.map_err(|_| Failure::InvalidCallback)?;
                        bytes.push(byte);
                        if bytes.ends_with(b"\r\n\r\n") { return Ok::<_, Failure>(()); }
                        if bytes.len() > 8192 { return Err(Failure::InvalidCallback); }
                    }
                }).await;
                if !matches!(read, Ok(Ok(()))) { continue; }
                let request = String::from_utf8_lossy(&bytes);
                let path = request.lines().next().and_then(|line| line.strip_prefix("GET "))
                    .and_then(|line| line.split_whitespace().next()).unwrap_or("");
                let parsed = Url::parse(&format!("http://127.0.0.1{path}")).map_err(|_| Failure::InvalidCallback)?;
                let html = "<!doctype html><title>Pantheon sign-in</title><p>Return to Pantheon to see your sign-in status. You can close this window.</p>";
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
                let _ = tokio::time::timeout(Duration::from_secs(2), socket.write_all(response.as_bytes())).await;
                if parsed.path() != "/callback" { continue; }
                if !parsed.query_pairs().any(|(key, _)| key == "code" || key == "error") { continue; }
                break pkce.callback(&parsed);
            }
        }).await.map_err(|_| Failure::LoginTimeout)??;
        drop(listener);
        let response = self
            .http
            .post(self.endpoint("/auth/native/token"))
            .json(&json!({"code":code,"code_verifier":pkce.verifier}))
            .send()
            .await
            .map_err(|_| Failure::Network)?;
        let tokens = Tokens::parse(response_json(response).await?)?;
        self.store.save(&self.base, &tokens)?;
        self.backoff.clear();
        Ok(())
    }
}

pub async fn response_json(response: reqwest::Response) -> Result<Value, Failure> {
    use futures_util::StreamExt;
    use std::io::Read;
    let status = response.status();
    if !status.is_success() {
        return Err(Failure::Http(status.as_u16()));
    }
    let is_gzip = response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case("gzip")));
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| Failure::Network)?;
        if body.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err(Failure::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    if is_gzip {
        let mut decoded = Vec::new();
        let mut decoder = flate2::read::GzDecoder::new(body.as_slice()).take(8 * 1024 * 1024 + 1);
        decoder
            .read_to_end(&mut decoded)
            .map_err(|_| Failure::InvalidResponse)?;
        if decoded.len() > 8 * 1024 * 1024 {
            return Err(Failure::InvalidResponse);
        }
        serde_json::from_slice(&decoded).map_err(|_| Failure::InvalidResponse)
    } else {
        serde_json::from_slice(&body).map_err(|_| Failure::InvalidResponse)
    }
}

pub struct Pkce {
    verifier: String,
    challenge: String,
    state: String,
}
impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}
impl Pkce {
    pub fn new() -> Self {
        let mut random = rand::rngs::OsRng;
        let mut verifier = [0u8; 32];
        let mut state = [0u8; 24];
        random.fill_bytes(&mut verifier);
        random.fill_bytes(&mut state);
        Self::from_parts(
            URL_SAFE_NO_PAD.encode(verifier),
            URL_SAFE_NO_PAD.encode(state),
        )
    }
    fn from_parts(verifier: String, state: String) -> Self {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
            state,
        }
    }
    fn authorize(&self, base: &str, redirect: &str) -> Result<Url, Failure> {
        let mut url = Url::parse(&format!("{base}/auth/native/authorize"))
            .map_err(|_| Failure::InvalidResponse)?;
        url.query_pairs_mut().extend_pairs([
            ("code_challenge", self.challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("redirect_uri", redirect),
            ("state", self.state.as_str()),
        ]);
        Ok(url)
    }
    fn callback(&self, url: &Url) -> Result<String, Failure> {
        let pairs = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        if url.path() != "/callback"
            || pairs.contains_key("error")
            || pairs.get("state").map(|s| s.as_ref()) != Some(&self.state)
        {
            return Err(Failure::InvalidCallback);
        }
        pairs
            .get("code")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or(Failure::InvalidCallback)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    #[derive(Default)]
    pub struct MemoryStore(pub StdMutex<Option<Tokens>>);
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
    #[test]
    fn pkce_rfc7636_vector_and_callback_fencing() {
        let pair = Pkce::from_parts(
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
            "csrf".into(),
        );
        assert_eq!(
            pair.challenge,
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let authorize = pair
            .authorize("https://host/prefix", "http://127.0.0.1:123/callback")
            .unwrap();
        assert_eq!(authorize.path(), "/prefix/auth/native/authorize");
        assert_eq!(
            pair.callback(&Url::parse("http://127.0.0.1/callback?code=one&state=csrf").unwrap())
                .unwrap(),
            "one"
        );
        for path in [
            "/callback?code=one&state=wrong",
            "/callback?error=denied&state=csrf",
            "/wrong?code=one&state=csrf",
        ] {
            assert_eq!(
                pair.callback(&Url::parse(&format!("http://127.0.0.1{path}")).unwrap()),
                Err(Failure::InvalidCallback)
            );
        }
    }
    #[test]
    fn auth_backoff_does_not_extend_and_explicit_login_clears() {
        let mut backoff = AuthBackoff::default();
        let now = Instant::now();
        backoff.record(now);
        backoff.record(now + Duration::from_secs(20));
        assert!(backoff.blocked(now + Duration::from_secs(29)));
        assert!(!backoff.blocked(now + BACKOFF));
        backoff.record(now + BACKOFF);
        assert!(backoff.blocked(now + BACKOFF));
        backoff.clear();
        assert!(!backoff.blocked(now));
    }
    #[tokio::test]
    async fn a_denied_image_read_keeps_account_tokens() {
        let path = "/api/fs/read-data-url?path=%2Fhome%2Fcache%2Flauncher.png&session_id=chat";
        let (base, peer) = http_sequence("GET", vec![(path, 403, json!({}))]).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(false)).unwrap();
        let mut session = Session::new(base.clone(), store.clone()).unwrap();
        assert_eq!(
            session.request(reqwest::Method::GET, path, None).await,
            Err(Failure::ImageAccessDenied)
        );
        assert!(store.load(&base).unwrap().is_some());
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn plugin_consent_refusal_keeps_account_tokens() {
        let (base, peer) = http_sequence(
            "POST",
            vec![("/api/native-plugins/example/call", 403, json!({}))],
        )
        .await;
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(false)).unwrap();
        let session = Arc::new(Mutex::new(
            Session::new(base.clone(), store.clone()).unwrap(),
        ));
        assert_eq!(
            Session::plugin_request(
                session,
                reqwest::Method::POST,
                "/api/native-plugins/example/call",
                None
            )
            .await,
            Err(Failure::Http(403))
        );
        assert!(store.load(&base).unwrap().is_some());
        peer.await.unwrap();
    }
    /// The gateway drops a connection after 5 s idle and boards are read every 5 s, so over a slow
    /// link a read lands on a connection whose close is still on its way, and is never answered.
    #[tokio::test]
    async fn a_read_on_a_connection_the_gateway_just_closed_is_sent_again() {
        async fn head(socket: &mut tokio::net::TcpStream) -> String {
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") {
                bytes.push(socket.read_u8().await.unwrap());
            }
            String::from_utf8(bytes).unwrap()
        }
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            // Each request after the first on a connection finds it closed.
            let mut heads = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                heads.push(head(&mut socket).await);
                socket.write_all(reply).await.unwrap();
                heads.push(head(&mut socket).await);
            }
            heads
        });
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(false)).unwrap();
        let session = Arc::new(Mutex::new(Session::new(base, store).unwrap()));
        let read = |method| Session::plugin_request(session.clone(), method, "/board", None);
        assert!(read(reqwest::Method::GET).await.is_ok());
        assert_eq!(read(reqwest::Method::GET).await, Ok(json!({})));
        // A POST may have been acted on, so it is never sent twice.
        assert_eq!(read(reqwest::Method::POST).await, Err(Failure::Network));
        let methods: Vec<_> = peer
            .await
            .unwrap()
            .iter()
            .map(|h| h[..4].to_owned())
            .collect();
        assert_eq!(methods, ["GET ", "GET ", "GET ", "POST"]);
    }
    #[tokio::test]
    async fn slow_plugin_http_does_not_hold_another_plugins_auth_lock() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (started, ready) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let (mut slow, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(slow.read_u8().await.unwrap());
            }
            started.send(()).unwrap();
            // The slow response waits for the fast request to finish. A mutex
            // held across network I/O would deadlock here, not merely run slower.
            let (mut fast, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(fast.read_u8().await.unwrap());
            }
            let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
            fast.write_all(reply).await.unwrap();
            slow.write_all(reply).await.unwrap();
        });
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(false)).unwrap();
        let session = Arc::new(Mutex::new(Session::new(base, store).unwrap()));
        let slow_session = session.clone();
        let slow = tokio::spawn(async move {
            Session::plugin_request(slow_session, reqwest::Method::POST, "/slow", None).await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            ready.await.unwrap();
            assert!(
                Session::plugin_request(session, reqwest::Method::POST, "/fast", None)
                    .await
                    .is_ok()
            );
            assert!(slow.await.unwrap().is_ok());
            peer.await.unwrap();
        })
        .await
        .expect("a slow plugin blocked another plugin");
    }

    #[tokio::test]
    async fn missing_credentials_never_mint_and_sign_out_deletes() {
        let store = Arc::new(MemoryStore::default());
        let mut session =
            Session::new("http://must-not-resolve.invalid".into(), store.clone()).unwrap();
        assert_eq!(session.ticket().await, Err(Failure::SignInRequired));
        store
            .save(
                "",
                &Tokens {
                    access_token: "fixture".into(),
                    refresh_token: "refresh".into(),
                    expires_at: now_seconds() + 600.,
                    provider: "fixture".into(),
                    user_id: "owner".into(),
                },
            )
            .unwrap();
        session.sign_out().unwrap();
        assert!(store.load("").unwrap().is_none());
    }
    fn fixture_tokens(expired: bool) -> Tokens {
        Tokens {
            access_token: "old-fixture-access".into(),
            refresh_token: "fixture-refresh".into(),
            expires_at: if expired { 1. } else { now_seconds() + 600. },
            provider: "fixture".into(),
            user_id: "owner".into(),
        }
    }
    async fn http_sequence(
        method: &'static str,
        replies: Vec<(&'static str, u16, Value)>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            for (path, status, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    bytes.push(socket.read_u8().await.unwrap());
                }
                let head = String::from_utf8(bytes).unwrap();
                assert!(head.starts_with(&format!("{method} {path} HTTP/1.1")));
                let length: usize = head
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .map(|s| s.parse().unwrap())
                    .unwrap_or(0);
                let mut payload = vec![0; length];
                socket.read_exact(&mut payload).await.unwrap();
                if path == "/auth/native/refresh" {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&payload).unwrap()["refresh_token"],
                        "fixture-refresh"
                    );
                }
                let body = body.to_string();
                socket.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        (base, task)
    }
    #[tokio::test]
    async fn rejected_bearer_rotates_once_before_mint_and_persists_rotation() {
        let fresh = json!({"access_token":"new-fixture-access","refresh_token":"rotated-fixture-refresh","expires_at":now_seconds()+600.,"provider":"fixture","user_id":"owner"});
        let (base, peer) = http_sequence(
            "POST",
            vec![
                ("/api/auth/ws-ticket", 401, json!({})),
                ("/auth/native/refresh", 200, fresh),
                (
                    "/api/auth/ws-ticket",
                    200,
                    json!({"ticket":"single-use-fixture"}),
                ),
            ],
        )
        .await;
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(false)).unwrap();
        let mut session = Session::new(base.clone(), store.clone()).unwrap();
        assert_eq!(session.ticket().await.unwrap(), "single-use-fixture");
        assert_eq!(
            store.load(&base).unwrap().unwrap().refresh_token,
            "rotated-fixture-refresh"
        );
        peer.await.unwrap();
    }
    #[tokio::test]
    async fn refresh_outage_retains_credentials_but_terminal_rejection_deletes_and_backs_off() {
        let (base, peer) = http_sequence(
            "POST",
            vec![
                ("/auth/native/refresh", 503, json!({})),
                ("/auth/native/refresh", 401, json!({})),
            ],
        )
        .await;
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(true)).unwrap();
        let mut session = Session::new(base.clone(), store.clone()).unwrap();
        assert_eq!(
            session
                .request(reqwest::Method::POST, "/api/auth/ws-ticket", None)
                .await,
            Err(Failure::Http(503))
        );
        assert!(store.load(&base).unwrap().is_some());
        assert_eq!(
            session
                .request(reqwest::Method::POST, "/api/auth/ws-ticket", None)
                .await,
            Err(Failure::SignInRequired)
        );
        assert!(store.load(&base).unwrap().is_none());
        assert_eq!(session.ticket().await, Err(Failure::SignInRequired));
        peer.await.unwrap();
    }
    #[tokio::test]
    async fn concurrent_ticket_callers_share_one_refresh_but_get_separate_tickets() {
        let (base, peer) = http_sequence("POST", vec![
            ("/auth/native/refresh", 200, json!({"access_token":"fresh","refresh_token":"rotated","expires_at":now_seconds()+600.,"provider":"fixture"})),
            ("/api/auth/ws-ticket", 200, json!({"ticket":"one"})),
            ("/api/auth/ws-ticket", 200, json!({"ticket":"two"})),
        ]).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(true)).unwrap();
        let session = Arc::new(Mutex::new(Session::new(base, store).unwrap()));
        let one = session.clone();
        let two = session.clone();
        let (one, two) = tokio::join!(async move { one.lock().await.ticket().await }, async move {
            two.lock().await.ticket().await
        });
        assert_eq!(one.unwrap(), "one");
        assert_eq!(two.unwrap(), "two");
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn response_json_decompresses_gzip_payloads() {
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(socket.read_u8().await.unwrap());
            }
            let head_str = String::from_utf8(head).unwrap().to_lowercase();
            assert!(head_str.contains("accept-encoding: gzip"));
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder
                .write_all(br#"{"ok":true,"payload":"compressed-http-json"}"#)
                .unwrap();
            let body = encoder.finish().unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        });
        let store = Arc::new(MemoryStore::default());
        store.save(&base, &fixture_tokens(false)).unwrap();
        let mut session = Session::new(base, store).unwrap();
        let reply = session
            .request(reqwest::Method::GET, "/api/test-gzip", None)
            .await
            .unwrap();
        assert_eq!(reply["payload"], "compressed-http-json");
        peer.await.unwrap();
    }
}
