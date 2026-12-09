//! Status-only unauthenticated probe. Never opens a credential store.
use hermes_desktop_gpui::machines::normalize_url;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base = normalize_url(&std::env::args().nth(1).ok_or("supply a gateway base URL")?)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let status = client
        .post(format!("{base}/api/auth/ws-ticket"))
        .send()
        .await?
        .status()
        .as_u16();
    println!("unauthenticated ticket HTTP {status}");
    let mut url = url::Url::parse(&format!("{base}/api/ws"))?;
    url.set_scheme(if base.starts_with("https:") {
        "wss"
    } else {
        "ws"
    })
    .map_err(|_| "invalid scheme")?;
    let mut request = url.as_str().into_client_request()?;
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", "hermes-gateway-v1".parse()?);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio_tungstenite::connect_async(request),
    )
    .await?;
    match result {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            let ws = response.status().as_u16();
            println!("unauthenticated WebSocket HTTP {ws}");
            if matches!(status, 401 | 403) && matches!(ws, 401 | 403) {
                Ok(())
            } else {
                Err("unexpected unauthenticated response".into())
            }
        }
        Ok(_) => Err("gateway accepted an unauthenticated socket".into()),
        Err(_) => Err("WebSocket transport failed before HTTP refusal".into()),
    }
}
