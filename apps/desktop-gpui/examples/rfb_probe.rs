//! Measure the agent's screen stream with the app's own RFB decoder.
//!
//! `rfb_probe unix:<rfb.sock> <seconds> [out.ppm]` reads a Bot Desktop's Xvnc socket directly (on
//! the gateway host); `rfb_probe ws-stdin <seconds> [out.ppm]` reads the complete WebSocket URL from
//! standard input so the single-use ticket stays out of the process arguments. Prints resolution,
//! fps, bytes/s and update latency, and optionally writes the last frame as a PPM.
use hermes_desktop_gpui::rfb::{self, Decoder, Event, Meter, Notice};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let target = args.get(1).expect("unix:<socket> or ws-stdin");
    let seconds: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5.);
    let out = args.get(3);
    let (fb, stats) = if let Some(path) = target.strip_prefix("unix:") {
        unix(path, seconds)
    } else if target == "ws-stdin" {
        let mut url = String::new();
        std::io::stdin()
            .read_line(&mut url)
            .expect("read viewer URL");
        ws(url.trim(), seconds)
    } else {
        panic!("expected unix:<socket> or ws-stdin");
    };
    println!(
        "{{\"width\":{},\"height\":{},\"frames\":{},\"fps\":{:.1},\"bytes_per_sec\":{:.0},\"update_ms\":{:.1},\"bytes\":{}}}",
        stats.width,
        stats.height,
        stats.frames,
        stats.fps,
        stats.bytes_per_sec,
        stats.update_ms,
        stats.bytes
    );
    if let Some(out) = out {
        let mut ppm = format!("P6\n{} {}\n255\n", fb.width, fb.height).into_bytes();
        for px in fb.data.chunks_exact(4) {
            ppm.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        std::fs::write(out, ppm).expect("write ppm");
    }
}

#[cfg(unix)]
fn unix(path: &str, seconds: f32) -> (rfb::Framebuffer, rfb::Stats) {
    use std::io::{Read, Write};
    let mut socket = std::os::unix::net::UnixStream::connect(path).expect("connect");
    // A still screen sends nothing to an incremental request: keep checking the clock.
    socket
        .set_read_timeout(Some(Duration::from_millis(200)))
        .expect("timeout");
    let mut decoder = Decoder::new();
    let mut meter = Meter::default();
    let mut buf = vec![0u8; 256 * 1024];
    let end = Instant::now() + Duration::from_secs_f32(seconds);
    let mut window_start = Instant::now();
    let mut first_frames = 0u64;
    let mut first_bytes = 0u64;
    while Instant::now() < end {
        let n = match socket.read(&mut buf) {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => panic!("read: {e}"),
        };
        assert!(n > 0, "screen closed");
        meter.bytes(n);
        for event in decoder.feed(&buf[..n]).expect("decode") {
            match event {
                Event::Ready { .. } => {
                    meter.asked();
                    window_start = Instant::now();
                }
                Event::Frame => {
                    meter.frame(&decoder.fb);
                    if first_frames == 0 {
                        first_frames = 1;
                        first_bytes = meter.stats.bytes;
                        window_start = Instant::now();
                    }
                    decoder.request_update();
                    meter.asked();
                }
                _ => {}
            }
        }
        let out = decoder.take_output();
        if std::env::var_os("RFB_PROBE_DEBUG").is_some() {
            eprintln!("read {n} wrote {}", out.len());
        }
        socket.write_all(&out).expect("write");
    }
    let span = window_start.elapsed().as_secs_f32();
    let mut stats = meter.stats;
    // Steady state: everything after the first (full) frame, averaged over the whole run.
    stats.fps = (stats.frames.saturating_sub(1)) as f32 / span;
    stats.bytes_per_sec = (stats.bytes - first_bytes) as f32 / span;
    eprintln!("first full frame: {first_bytes} bytes");
    (decoder.fb, stats)
}

#[cfg(not(unix))]
fn unix(_: &str, _: f32) -> (rfb::Framebuffer, rfb::Stats) {
    panic!("unix sockets only on unix")
}

fn ws(url: &str, seconds: f32) -> (rfb::Framebuffer, rfb::Stats) {
    let stream = rfb::open(url.to_owned()).expect("start viewer");
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("start timer")
        .block_on(async {
            let mut last = None;
            let measurement = async {
                loop {
                    match stream.notices.recv().await {
                        Ok(Notice::Frame) => {
                            last = stream.take_frame().or(last.take());
                        }
                        Ok(Notice::Closed { code, reason }) => panic!("closed {code:?}: {reason}"),
                        Err(_) => break,
                    }
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs_f32(seconds), measurement).await;
            stream.take_frame().or(last).expect("no frame")
        })
}
