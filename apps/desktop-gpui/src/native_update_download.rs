//! Fetch an update archive over connections that may crawl or stall.
//!
//! Some routes to GitHub's CDN drop packets on a share of connections, which then run at a few
//! dozen KB/s while a fresh one runs at full speed. So no attempt keeps its connection for long:
//! it is replaced, and the next one resumes where it stopped.
use super::{Asset, Result, agent, verify_download};
use std::{
    fs,
    io::{self, Read, Seek, Write},
    path::Path,
    time::{Duration, Instant},
};

/// How long one connection may take before it is replaced.
const ATTEMPT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
/// The whole download, however many connections it takes.
const TOTAL: Duration = Duration::from_secs(600);
/// Give up after this many attempts in a row that each moved less than `MIN_GAIN`.
const MAX_IDLE: u32 = 3;
const MIN_GAIN: u64 = 64 * 1024;

pub const STALLED: &str =
    "The update download stopped responding. Check the internet connection and try again.";

/// Download `asset` to `archive` and verify its size and SHA-256. `received` gets the running
/// byte count.
pub(super) fn fetch(asset: &Asset, archive: &Path, received: &dyn Fn(u64)) -> Result<()> {
    let mut output = fs::File::create(archive).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + TOTAL;
    let (mut have, mut idle, mut resumable) = (0_u64, 0, true);
    while have < asset.size {
        let left = deadline.saturating_duration_since(Instant::now());
        if idle == MAX_IDLE || left.is_zero() {
            return Err(STALLED.into());
        }
        if idle > 0 {
            std::thread::sleep(Duration::from_secs(1).min(left));
        }
        if have > 0 && !resumable {
            have = restart(&mut output)?;
        }
        // A server that cannot resume gets all the remaining time on one connection.
        let window = if resumable { ATTEMPT.min(left) } else { left };
        // A new agent has no pooled connection, so every attempt opens its own.
        let mut request = agent(window).get(&asset.url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let before = have;
        match request.call() {
            Ok(response) if have > 0 && !resumes_at(&response, have) => {
                resumable = false;
                continue;
            }
            Ok(mut response) => {
                let body = response.body_mut().as_reader().take(asset.size - have);
                have = append(body, &mut output, have, received)?;
            }
            Err(ureq::Error::StatusCode(400..=499)) => {
                return Err("Native archive download failed".into());
            }
            // Refused, reset or timed out: the next attempt may get through.
            Err(_) => {}
        }
        idle = if resumable && have - before >= MIN_GAIN {
            0
        } else {
            idle + 1
        };
    }
    output.sync_all().map_err(|e| e.to_string())?;
    let saved = fs::File::open(archive).map_err(|e| e.to_string())?;
    verify_download(saved, io::sink(), asset)
}

fn resumes_at(response: &ureq::http::Response<ureq::Body>, offset: u64) -> bool {
    response.status() == 206
        && response
            .headers()
            .get("content-range")
            .and_then(|range| range.to_str().ok())
            .is_some_and(|range| range.starts_with(&format!("bytes {offset}-")))
}

fn restart(output: &mut fs::File) -> Result<u64> {
    output.set_len(0).map_err(|e| e.to_string())?;
    output.rewind().map_err(|e| e.to_string())?;
    Ok(0)
}

/// Append until the body ends or its connection fails; only a failed write is an error.
fn append(
    mut body: impl Read,
    output: &mut fs::File,
    mut have: u64,
    received: &dyn Fn(u64),
) -> Result<u64> {
    let mut buffer = [0; 65536];
    while let Ok(n @ 1..) = body.read(&mut buffer) {
        output
            .write_all(&buffer[..n])
            .map_err(|_| "Could not save archive")?;
        have += n as u64;
        received(have);
    }
    Ok(have)
}
