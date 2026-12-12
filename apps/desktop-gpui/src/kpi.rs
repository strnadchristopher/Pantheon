//! Opt-in latency marks for the KPI harness (`scripts/kpi_bench.py`).
//!
//! Off unless `PANTHEON_KPI_LOG` is set; when off every entry point is one cached bool check. When
//! on, stderr carries `kpi <name> <unix_ns> <detail>` lines in wall-clock nanoseconds, so a harness
//! in another process can subtract the instant it injected an input from the instant a frame showing
//! the result finished painting:
//!
//! - `kpi start <ns>`: the process reached `main`.
//! - `kpi frame <ns> <cpu_us>`: a window frame finished painting; `ns` is when its render began and
//!   `cpu_us` how long render + layout + paint took on the main thread.
//! - `kpi paint <ns> <state>`: the first painted frame whose observable state (active session,
//!   message count, overlay, sidebar, draft length, ...) differs from the previous painted frame.
//! - `kpi <name> <ns> <detail>`: one-off marks ([`mark`]).
use std::{
    cell::{Cell, RefCell},
    fmt::Display,
    io::Write,
    sync::OnceLock,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

static ENABLED: OnceLock<bool> = OnceLock::new();

#[inline]
pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var_os("PANTHEON_KPI_LOG").is_some())
}

fn unix_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
}

fn emit(line: std::fmt::Arguments<'_>) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_fmt(line);
    let _ = err.write_all(b"\n");
}

/// A one-off mark (`kpi <name> <ns> <detail>`).
pub fn mark(name: &str, detail: impl Display) {
    if enabled() {
        emit(format_args!("kpi {name} {} {detail}", unix_ns()));
    }
}

thread_local! {
    static FRAME: Cell<Option<(u128, Instant)>> = const { Cell::new(None) };
    static PENDING: RefCell<Option<String>> = const { RefCell::new(None) };
    static PAINTED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The root view started rendering a frame. `state` is that frame's observable state.
pub fn frame_begin(state: impl FnOnce() -> String) {
    if !enabled() {
        return;
    }
    FRAME.with(|frame| {
        if frame.get().is_none() {
            frame.set(Some((unix_ns(), Instant::now())));
        }
    });
    let state = state();
    PENDING.with(|pending| *pending.borrow_mut() = Some(state));
}

/// The frame finished painting (called from the last painted element of the root view).
pub fn frame_painted() {
    if !enabled() {
        return;
    }
    let Some((started_ns, started)) = FRAME.with(Cell::take) else {
        return;
    };
    let cpu = started.elapsed();
    emit(format_args!("kpi frame {started_ns} {}", cpu.as_micros()));
    let Some(state) = PENDING.with(|pending| pending.borrow_mut().take()) else {
        return;
    };
    PAINTED.with(|painted| {
        let mut painted = painted.borrow_mut();
        if *painted != state {
            emit(format_args!("kpi paint {} {state}", unix_ns()));
            *painted = state;
        }
    });
}
