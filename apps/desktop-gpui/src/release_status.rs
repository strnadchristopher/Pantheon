use crate::workspace::Workspace;
use gpui::Context;
use hermes_desktop_gpui::gateway::Mode;
use serde::Deserialize;
use std::{sync::LazyLock, time::Duration};

const RELEASE_FEED: &str =
    "https://github.com/strnadchristopher/hermes-agent/releases/latest/download/latest.json";
pub const RELEASE_PAGE: &str = "https://github.com/strnadchristopher/hermes-agent/releases/latest";
const POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);

// The feed describes the fork's desktop bundles. GPUI can surface a release
// without applying an Electron archive to a native install.
static BUILD_ID: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[0-9]{8}\.[0-9]{4}-[a-f0-9]{7,40}$").expect("build ID"));

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    build_id: String,
    commit: String,
}

impl Release {
    fn available(body: &[u8]) -> Option<String> {
        if body.len() > 65536 {
            return None;
        }
        let release: Self = serde_json::from_slice(body).ok()?;
        let (_, revision) = release.build_id.split_once('-')?;
        if !BUILD_ID.is_match(&release.build_id)
            || release.commit.len() != 40
            || !release
                .commit
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || !release.commit.starts_with(revision)
        {
            return None;
        }
        let current = option_env!("HERMES_FORK_BUILD_ID").filter(|id| BUILD_ID.is_match(id));
        current
            .is_none_or(|id| release.build_id != id && release.build_id[..13] >= id[..13])
            .then_some(release.build_id)
    }
}

impl Workspace {
    pub fn watch_release_status(&self, cx: &mut Context<Self>) {
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. });
        let feed = if fixture {
            let Some(feed) = std::env::var("HERMES_FORK_UPDATE_FEED")
                .ok()
                .filter(|feed| feed.starts_with("http://127.0.0.1:"))
            else {
                return;
            };
            feed
        } else if cfg!(all(
            target_arch = "x86_64",
            any(target_os = "linux", target_os = "windows")
        )) {
            std::env::var("HERMES_FORK_UPDATE_FEED").unwrap_or_else(|_| RELEASE_FEED.into())
        } else {
            return;
        };
        cx.spawn(async move |app, cx| {
            loop {
                let feed = feed.clone();
                let build = cx
                    .background_executor()
                    .spawn(async move {
                        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
                        runtime.block_on(async {
                            let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().ok()?;
                            let response = client.get(feed).header("Cache-Control", "no-cache").send().await.ok()?;
                            let body = hermes_desktop_gpui::remote::auth::response_json(response).await.ok()?;
                            Release::available(&serde_json::to_vec(&body).ok()?)
                        })
                    })
                    .await;
                if app
                    .update(cx, |app, cx| {
                        if app.release_available != build {
                            app.release_available = build;
                            cx.notify();
                        }
                    })
                    .is_err()
                    || fixture
                {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        })
        .detach();
    }
}
