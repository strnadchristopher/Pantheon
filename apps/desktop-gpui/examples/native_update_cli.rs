//! Headless driver for the native updater, used by release verification.
//!   native_update_cli check|apply|rollback
//! Honors HERMES_FORK_UPDATE_FEED and PANTHEON_GPUI_ROOT; the installed build is read from
//! `<root>/current/fork-build.json`, as the app's own identity would be.
use hermes_desktop_gpui::native_update::{self, Platform};

fn main() {
    let platform = Platform::current().expect("unsupported platform");
    let installed = native_update::root(platform)
        .ok()
        .and_then(|root| native_update::read_identity(&root.join("current")));
    let feed = std::env::var("HERMES_FORK_UPDATE_FEED")
        .unwrap_or_else(|_| native_update::RELEASE_FEED.into());
    let check = || {
        native_update::check(
            &feed,
            platform,
            installed.as_ref().map(|id| id.build_id.as_str()),
        )
    };
    let check_beta = || native_update::check_beta(installed.as_ref().map(|id| id.commit.as_str()));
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
        Some("beta-check") => check_beta().map(|offer| match offer {
            Some(release) => println!("beta commit available: {}", release.identity.commit),
            None => println!("up to date"),
        }),
        Some("beta-apply") => check_beta().and_then(|offer| {
            let commit = std::env::args()
                .nth(2)
                .ok_or("Pass the full SHA from beta-check")?;
            let release = offer.ok_or("The installed commit is the beta tip")?;
            if commit != release.identity.commit {
                return Err("The branch moved. Run beta-check again.".into());
            }
            native_update::apply(&release).map(|_| println!("applied beta commit {commit}"))
        }),
        // The identity the app itself reports: `fork-build.json` beside this executable.
        Some("installed-id") => {
            println!("{}", native_update::installed_build_id().unwrap_or("none"));
            Ok(())
        }
        Some("rollback") => native_update::root(platform)
            .and_then(|root| native_update::rollback_in(&root, platform))
            .map(|()| println!("rolled back")),
        _ => Err("usage: native_update_cli check|apply|beta-check|beta-apply SHA|rollback".into()),
    };
    if let Err(error) = result {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
