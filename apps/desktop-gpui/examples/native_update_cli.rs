//! Headless driver for the native updater, used by release verification.
//!   native_update_cli check|apply|rollback
//! Honors HERMES_FORK_UPDATE_FEED and PANTHEON_GPUI_ROOT; the installed build is read from
//! `<root>/current/fork-build.json`, as the app's own identity would be.
use hermes_desktop_gpui::native_update::{self, Platform};

fn main() {
    let platform = Platform::current().expect("unsupported platform");
    let installed = native_update::root(platform).ok().and_then(|root| {
        let body = std::fs::read(root.join("current/fork-build.json")).ok()?;
        serde_json::from_slice::<serde_json::Value>(&body).ok()?["buildId"]
            .as_str()
            .map(str::to_owned)
    });
    let feed = std::env::var("HERMES_FORK_UPDATE_FEED")
        .unwrap_or_else(|_| native_update::RELEASE_FEED.into());
    let check = || native_update::check(&feed, platform, installed.as_deref());
    let result = match std::env::args().nth(1).as_deref() {
        Some("check") => check().map(|r| match r {
            Some(r) => println!("update available: {}", r.identity.build_id),
            None => println!("up to date"),
        }),
        Some("apply") => check().and_then(|r| match r {
            Some(r) => {
                native_update::apply(&r).map(|_| println!("applied {}", r.identity.build_id))
            }
            None => Ok(println!("up to date")),
        }),
        // The identity the app itself reports: `fork-build.json` beside this executable.
        Some("installed-id") => {
            println!("{}", native_update::installed_build_id().unwrap_or("none"));
            Ok(())
        }
        Some("rollback") => native_update::root(platform)
            .and_then(|root| native_update::rollback_in(&root, platform))
            .map(|()| println!("rolled back")),
        _ => Err("usage: native_update_cli check|apply|rollback".into()),
    };
    if let Err(error) = result {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
