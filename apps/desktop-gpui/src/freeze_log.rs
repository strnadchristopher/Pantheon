//! Writes down every time the window stops answering, and what it was doing (`freezes.log` in the
//! app's state folder), so a freeze explains itself afterwards.
//!
//! A thread of its own asks the window's thread for a sign of life twice a second. No sign within
//! [`LIMIT`] is a freeze: it is logged at once, because a frozen app is often closed by force, and
//! again when the window answers.
use std::{
    borrow::Cow,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const EVERY: Duration = Duration::from_millis(500);
const LIMIT: Duration = Duration::from_millis(500);
const KEEP: u64 = 256 * 1024;

static DOING: Mutex<Cow<'static, str>> = Mutex::new(Cow::Borrowed("starting"));

/// What the window's thread begins now. Names of steps only, never anything a person wrote.
pub fn doing(step: impl Into<Cow<'static, str>>) {
    *DOING.lock().unwrap() = step.into();
}

/// Starts the watch. The window's thread answers every question it receives with `()`.
pub fn watch(path: PathBuf) -> (async_channel::Receiver<()>, mpsc::Sender<()>) {
    let (ask, asked) = async_channel::bounded(1);
    let (answer, answers) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("freeze-log".into())
        .spawn(move || {
            loop {
                std::thread::sleep(EVERY);
                let since = Instant::now();
                if ask.send_blocking(()).is_err() {
                    return;
                }
                match answers.recv_timeout(LIMIT) {
                    Ok(()) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                let step = DOING.lock().unwrap().clone();
                write(&path, &format!("frozen: last began {step:?}{}", machine()));
                if answers.recv().is_err() {
                    return;
                }
                write(
                    &path,
                    &format!("answers again after {:.1} s", since.elapsed().as_secs_f64()),
                );
            }
        });
    (asked, answer)
}

fn write(path: &Path, line: &str) {
    if std::fs::metadata(path).is_ok_and(|file| file.len() > KEEP) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(file, "{at} {line}");
    }
}

/// Whether the thread is computing or waiting (and in what), and how short the machine is of
/// processor, disk and memory: a share of the last ten seconds in which something had to wait.
#[cfg(target_os = "linux")]
fn machine() -> String {
    let id = std::process::id();
    let read = |path: String| std::fs::read_to_string(path).unwrap_or_default();
    let stat = read(format!("/proc/{id}/task/{id}/stat"));
    let state = match stat
        .rsplit(')')
        .next()
        .and_then(|rest| rest.split_whitespace().next())
    {
        Some("R") => "computing".to_owned(),
        _ => format!("waiting in {}", read(format!("/proc/{id}/task/{id}/wchan"))),
    };
    let pressure = |kind: &str| {
        let text = read(format!("/proc/pressure/{kind}"));
        let share = text
            .split_whitespace()
            .find_map(|word| word.strip_prefix("avg10="));
        format!("{kind} {}%", share.unwrap_or("?"))
    };
    format!(
        "; {state}; machine waits: {}, {}, {}",
        pressure("cpu"),
        pressure("io"),
        pressure("memory")
    )
}

#[cfg(not(target_os = "linux"))]
fn machine() -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_freeze_is_written_when_it_starts_and_when_it_ends_and_an_answering_window_writes_nothing()
    {
        let path = std::env::temp_dir().join(format!("freezes-{}.log", uuid::Uuid::new_v4()));
        let (asked, answer) = watch(path.clone());
        asked.recv_blocking().unwrap();
        answer.send(()).unwrap();
        asked.recv_blocking().unwrap();
        assert!(!path.exists());
        doing("a test that stalls");
        std::thread::sleep(LIMIT + Duration::from_millis(300));
        let frozen = std::fs::read_to_string(&path).unwrap();
        assert!(frozen.contains("a test that stalls"), "{frozen}");
        answer.send(()).unwrap();
        asked.recv_blocking().unwrap();
        let ended = std::fs::read_to_string(&path).unwrap();
        assert!(ended.contains("answers again after"), "{ended}");
        let _ = std::fs::remove_file(path);
    }
}
