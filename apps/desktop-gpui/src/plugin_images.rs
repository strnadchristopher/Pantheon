//! Public image fetches for native boards. No gateway ticket, cookie jar or
//! profile secret is attached. All requests run outside the UI thread.
use gpui::http_client::{self, AsyncBody, HttpClient, Request, Response, Url};
use std::{
    future::Future,
    io::Read,
    path::PathBuf,
    pin::Pin,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
const LIMIT: u64 = 8 * 1024 * 1024;
const FETCH: &str = r#"
import sys,urllib.request
class HttpsRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not newurl.startswith('https://'): raise ValueError('unsafe redirect')
        return super().redirect_request(req, fp, code, msg, headers, newurl)
request=urllib.request.Request(sys.argv[1],headers={'User-Agent':'Hermes-Native-Images/1'})
with urllib.request.build_opener(HttpsRedirect).open(request,timeout=12) as reply:
    data=reply.read(8*1024*1024+1)
    if len(data)>8*1024*1024: raise ValueError('image too large')
    sys.stdout.buffer.write(data)
"#;
pub struct Images {
    python: PathBuf,
    fixture: bool,
    active: Arc<AtomicUsize>,
}
impl Images {
    pub fn new(python: PathBuf, fixture: bool) -> Self {
        Self {
            python,
            fixture,
            active: Arc::new(AtomicUsize::new(0)),
        }
    }
}
impl HttpClient for Images {
    fn type_name(&self) -> &'static str {
        "NativePluginImages"
    }
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        None
    }
    fn proxy(&self) -> Option<&Url> {
        None
    }
    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> Pin<Box<dyn Future<Output = http_client::Result<Response<AsyncBody>>> + Send + 'static>>
    {
        let uri = req.uri().to_string();
        let valid =
            req.method() == http_client::Method::GET && req.uri().scheme_str() == Some("https");
        let python = self.python.clone();
        let fixture = self.fixture;
        let active = self.active.clone();
        let (send, recv) = async_channel::bounded(1);
        if valid && active.fetch_add(1, Ordering::SeqCst) < 16 {
            std::thread::spawn(move || {
                let result = (|| -> std::io::Result<Vec<u8>> {
                    if fixture {
                        return Ok(include_bytes!("../tests/fixtures/photo.png").to_vec());
                    }
                    let mut child = Command::new(python)
                        .args(["-I", "-B", "-c", FETCH, &uri])
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .stdout(Stdio::piped())
                        .spawn()?;
                    let mut bytes = Vec::new();
                    child
                        .stdout
                        .take()
                        .unwrap()
                        .take(LIMIT + 1)
                        .read_to_end(&mut bytes)?;
                    let status = child.wait()?;
                    if !status.success() || bytes.len() as u64 > LIMIT {
                        return Err(std::io::Error::other("Image could not be loaded"));
                    }
                    Ok(bytes)
                })();
                active.fetch_sub(1, Ordering::SeqCst);
                let _ = send.send_blocking(result);
            });
        } else {
            if valid {
                active.fetch_sub(1, Ordering::SeqCst);
            }
            let _ = send.try_send(Err(std::io::Error::other("Image request unavailable")));
        }
        Box::pin(async move {
            let bytes = recv.recv().await??;
            Ok(Response::builder()
                .status(200)
                .body(AsyncBody::from(bytes))?)
        })
    }
}
