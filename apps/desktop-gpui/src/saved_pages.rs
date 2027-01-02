//! The newest page of each chat opened on this computer, so reopening one shows its text at once,
//! also after a restart. It is only what to draw until the gateway answers, never the chat itself.
use crate::wire::TranscriptPage;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// A page is about 50 KB: some 15 MB in all.
const KEPT: usize = 300;

/// None for an id that is not a plain file name.
fn file(directory: &Path, chat: &str) -> Option<PathBuf> {
    let plain = !chat.is_empty()
        && chat.len() <= 128
        && chat
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    plain.then(|| directory.join(format!("{chat}.json")))
}

pub fn load(directory: &Path, chat: &str) -> Option<TranscriptPage> {
    serde_json::from_slice(&fs::read(file(directory, chat)?).ok()?).ok()
}

pub fn save(directory: &Path, chat: &str, page: &[u8]) -> io::Result<()> {
    let Some(path) = file(directory, chat) else {
        return Ok(());
    };
    fs::create_dir_all(directory)?;
    let temp = directory.join(format!(".{chat}-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options
        .open(&temp)
        .and_then(|mut out| out.write_all(page))
        .and_then(|()| fs::rename(&temp, &path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written?;
    prune(directory)
}

pub fn forget(directory: &Path, chat: &str) {
    if let Some(path) = file(directory, chat) {
        let _ = fs::remove_file(path);
    }
}

/// Keeps the chats opened most recently.
fn prune(directory: &Path) -> io::Result<()> {
    let mut pages: Vec<(SystemTime, PathBuf)> = fs::read_dir(directory)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
        })
        .collect();
    if pages.len() > KEPT {
        pages.sort_by(|a, b| b.cmp(a));
        for (_, path) in &pages[KEPT..] {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("saved-pages-{}", uuid::Uuid::new_v4())))
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn page(text: &str) -> Vec<u8> {
        serde_json::json!({"rows": [{"role": "user", "text": text}], "next_cursor": "older"})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn a_saved_page_is_read_back_until_forgotten() {
        let dir = Dir::new();
        assert!(load(dir.path(), "chat-1").is_none());
        save(dir.path(), "chat-1", &page("first")).unwrap();
        save(dir.path(), "chat-1", &page("second")).unwrap();
        let read = load(dir.path(), "chat-1").unwrap();
        assert_eq!(read.next_cursor.as_deref(), Some("older"));
        assert_eq!(read.messages()[0].text_str(), "second");
        forget(dir.path(), "chat-1");
        assert!(load(dir.path(), "chat-1").is_none());
    }

    #[test]
    fn a_broken_page_or_an_id_that_is_a_path_shows_nothing() {
        let dir = Dir::new();
        save(dir.path(), "chat", b"{\"rows\": [").unwrap();
        assert!(load(dir.path(), "chat").is_none());
        save(dir.path(), "../outside", &page("x")).unwrap();
        assert!(!dir.path().parent().unwrap().join("outside.json").exists());
    }

    #[test]
    fn only_the_latest_chats_are_kept() {
        let dir = Dir::new();
        for n in 0..KEPT + 2 {
            save(dir.path(), &format!("chat-{n}"), &page("x")).unwrap();
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), KEPT);
        assert!(load(dir.path(), &format!("chat-{}", KEPT + 1)).is_some());
    }
}
