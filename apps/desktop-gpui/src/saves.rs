//! Files the window saves while it is being used, written by a thread of their own.
//!
//! A forced write waits for the disk, and a disk busy with other programs has taken 28 seconds
//! for one. On the window's thread that is a window frozen for 28 seconds, after a pause in typing.
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, MutexGuard, Once},
    time::Duration,
};

#[derive(Default)]
struct Queue {
    /// In the order they were asked for; a newer copy of a file takes the older one's place.
    waiting: Vec<(PathBuf, Vec<u8>)>,
    writing: Option<PathBuf>,
    failed: HashMap<PathBuf, io::Error>,
}

impl Queue {
    fn holds(&self, path: &Path) -> bool {
        self.writing.as_deref() == Some(path) || self.waiting.iter().any(|(file, _)| file == path)
    }
}

static QUEUE: std::sync::LazyLock<Mutex<Queue>> = std::sync::LazyLock::new(Mutex::default);
static CHANGED: Condvar = Condvar::new();

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|held| held.into_inner())
}

/// Replaces `path` with `bytes` soon, whole or not at all. Never waits for the disk.
pub fn later(path: PathBuf, bytes: Vec<u8>) {
    static WRITER: Once = Once::new();
    WRITER.call_once(|| {
        std::thread::Builder::new()
            .name("saves".into())
            .spawn(write_all)
            .expect("a thread to save files");
    });
    let mut queue = queue();
    match queue.waiting.iter_mut().find(|(file, _)| *file == path) {
        Some((_, waiting)) => *waiting = bytes,
        None => queue.waiting.push((path, bytes)),
    }
    CHANGED.notify_all();
}

/// Why the last write of `path` failed, told once.
pub fn failure(path: &Path) -> Option<io::Error> {
    queue().failed.remove(path)
}

/// Waits until `path` is on disk: for the few moments that must not go on without it.
pub fn settle(path: &Path, limit: Duration) -> io::Result<()> {
    let (mut queue, waited) = CHANGED
        .wait_timeout_while(queue(), limit, |queue| queue.holds(path))
        .unwrap_or_else(|held| held.into_inner());
    if waited.timed_out() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    queue.failed.remove(path).map_or(Ok(()), Err)
}

/// Waits until everything is on disk, before the app ends.
pub fn settle_all(limit: Duration) {
    drop(CHANGED.wait_timeout_while(queue(), limit, |queue| {
        queue.writing.is_some() || !queue.waiting.is_empty()
    }));
}

fn write_all() {
    loop {
        let (path, bytes) = {
            let mut queue = CHANGED
                .wait_while(queue(), |queue| queue.waiting.is_empty())
                .unwrap_or_else(|held| held.into_inner());
            let next = queue.waiting.remove(0);
            queue.writing = Some(next.0.clone());
            next
        };
        let result = replace(&path, &bytes);
        let mut queue = queue();
        queue.writing = None;
        match result {
            Ok(()) => queue.failed.remove(&path),
            Err(error) => queue.failed.insert(path, error),
        };
        CHANGED.notify_all();
    }
}

fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(name);
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options.open(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOON: Duration = Duration::from_secs(20);

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("saves-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn the_last_copy_wins_and_a_failure_is_told_once() {
        let dir = scratch();
        let path = dir.join("workspace.json");
        for copy in 0..50 {
            later(path.clone(), format!("copy {copy}").into_bytes());
        }
        settle(&path, SOON).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "copy 49");
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "no temporary file stays"
        );

        let blocked = path.join("below-a-file.json");
        later(blocked.clone(), b"x".to_vec());
        assert!(settle(&blocked, SOON).is_err());
        assert!(failure(&blocked).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    /// A named pipe nobody reads stands in for a disk that does not answer.
    #[cfg(unix)]
    #[test]
    fn a_disk_that_does_not_answer_never_holds_the_caller() {
        let dir = scratch();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("drafts.json");
        let pipe = dir.join(format!("drafts.json.{}.tmp", std::process::id()));
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a live C string.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let began = std::time::Instant::now();
        later(path.clone(), b"typed words".to_vec());
        later(path.clone(), b"more typed words".to_vec());
        assert!(began.elapsed() < Duration::from_millis(100));
        assert!(
            settle(&path, Duration::from_millis(200)).is_err(),
            "still held"
        );
        // The disk answers: a reader lets the writer go on.
        drop(fs::File::open(&pipe).unwrap());
        let _ = settle(&path, SOON);
        fs::remove_dir_all(dir).unwrap();
    }
}
