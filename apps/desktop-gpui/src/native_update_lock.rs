//! The file stays in place. Ownership lasts only as long as the open handle.
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

#[cfg(windows)]
pub(super) const FILE_NAME: &str = ".update-lock";
#[cfg(unix)]
pub(super) const FILE_NAME: &str = "install.lock";
pub(super) const BUSY: &str =
    "Another Pantheon install or update is running. Try again when it finishes.";

#[derive(Debug)]
pub(super) struct UpdateLock {
    _file: File,
}

impl UpdateLock {
    #[cfg(windows)]
    pub(super) fn try_clone_file(&self) -> io::Result<File> {
        self._file.try_clone()
    }

    pub(super) fn acquire(root: &Path) -> Result<Self, String> {
        let path = root.join(FILE_NAME);
        let open_error = |error: io::Error| format!("Could not lock {}: {error}", path.display());
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);

        // Rust opens files close-on-exec on Unix and non-inheritable on Windows.
        // The desktop and build helpers must be able to outlive this lock owner.
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;

            // Match the PowerShell bootstrap's OpenOrCreate / FileShare.None.
            options.share_mode(0).open(&path).map_err(|error| {
                match error.raw_os_error() {
                    Some(32 | 33) => BUSY.into(), // sharing or lock violation
                    _ => open_error(error),
                }
            })?
        };
        #[cfg(unix)]
        let file = {
            let file = options.open(&path).map_err(open_error)?;
            // On Unix File::try_lock uses flock, matching install-gpui.sh.
            match file.try_lock() {
                Ok(()) => file,
                Err(std::fs::TryLockError::WouldBlock) => return Err(BUSY.into()),
                Err(std::fs::TryLockError::Error(error)) => return Err(open_error(error)),
            }
        };
        Ok(Self { _file: file })
    }
}

#[cfg(unix)]
impl Drop for UpdateLock {
    fn drop(&mut self) {
        // A concurrent fork temporarily holds a copy of this file description until exec.
        // Release the flock now instead of waiting for every copy to close.
        let _ = self._file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env, fs,
        path::PathBuf,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    struct Holder(Child);

    impl Holder {
        fn start(command: &mut Command, ready: &Path) -> Self {
            Self::wait_until_ready(command.stdin(Stdio::piped()).spawn().unwrap(), ready)
        }

        fn wait_until_ready(child: Child, ready: &Path) -> Self {
            let mut holder = Self(child);
            let deadline = Instant::now() + Duration::from_secs(30);
            while !ready.is_file() {
                assert!(holder.0.try_wait().unwrap().is_none(), "lock holder exited");
                assert!(
                    Instant::now() < deadline,
                    "lock holder never signalled readiness"
                );
                thread::sleep(Duration::from_millis(20));
            }
            holder
        }
    }

    impl Drop for Holder {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn fixture(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("pantheon {name} {}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        // Simulate an abandoned marker on either platform, as well as an existing flock file.
        fs::write(root.join(".update-lock"), b"legacy").unwrap();
        #[cfg(unix)]
        fs::write(root.join(FILE_NAME), b"lock").unwrap();
        root
    }

    #[test]
    fn lock_holder_child() {
        let Some(root) = env::var_os("PANTHEON_TEST_LOCK_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let _lock = UpdateLock::acquire(&root).unwrap();
        fs::write(root.join("ready"), b"").unwrap();
        let _ = io::stdin().read_line(&mut String::new());
    }

    #[test]
    fn native_update_lock_recovers_after_owner_is_killed() {
        let root = fixture("native owner");
        let mut native = Command::new(env::current_exe().unwrap());
        native.args(["lock_holder_child", "--nocapture"]);
        native.env("PANTHEON_TEST_LOCK_ROOT", &root);
        let mut holder = Holder::start(&mut native, &root.join("ready"));
        assert_eq!(UpdateLock::acquire(&root).unwrap_err(), BUSY);
        holder.0.kill().unwrap();
        assert!(!holder.0.wait().unwrap().success());
        let lock = UpdateLock::acquire(&root).unwrap();
        assert_eq!(UpdateLock::acquire(&root).unwrap_err(), BUSY);
        drop(lock);
        assert_eq!(fs::read(root.join(".update-lock")).unwrap(), b"legacy");
        assert!(root.join(FILE_NAME).is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn native_update_lock_releases_with_an_inherited_handle_still_open() {
        let root = fixture("inherited lock handle");
        let lock = UpdateLock::acquire(&root).unwrap();
        // Like the child's file descriptor between fork and exec, this shares the lock.
        let inherited = lock._file.try_clone().unwrap();
        assert_eq!(UpdateLock::acquire(&root).unwrap_err(), BUSY);
        drop(lock);
        drop(UpdateLock::acquire(&root).unwrap());
        drop(inherited);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_update_lock_coordinates_with_flock_and_closes_at_exec() {
        let root = fixture("flock owner");
        let path = root.join(FILE_NAME);
        let ready = root.join("ready");
        let mut bootstrap = Command::new("flock");
        bootstrap
            .args(["-n", "--no-fork"])
            .arg(&path)
            .args(["sh", "-c", ": > \"$1\"; read hold", "sh"])
            .arg(&ready);
        let holder = Holder::start(&mut bootstrap, &ready);
        assert_eq!(UpdateLock::acquire(&root).unwrap_err(), BUSY);
        drop(holder);

        let lock = UpdateLock::acquire(&root).unwrap();
        let status = Command::new("flock")
            .args(["-n", "-E", "75"])
            .arg(&path)
            .arg("true")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(75));
        fs::remove_file(&ready).unwrap();
        let desktop = Holder::start(
            Command::new("sh")
                .args(["-c", ": > \"$1\"; read hold", "sh"])
                .arg(&ready),
            &ready,
        );
        drop(lock);
        // The still-running child would retain a leaked flock after the owner closed it.
        drop(UpdateLock::acquire(&root).unwrap());
        drop(desktop);
        assert_eq!(fs::read(path).unwrap(), b"lock");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn junction_helper_child() {
        let Some(root) = env::var_os("PANTHEON_TEST_JUNCTION_ROOT").map(PathBuf::from) else {
            return;
        };
        fs::write(root.join("ready"), b"").unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !root.join("finish").is_file() {
            assert!(Instant::now() < deadline, "junction helper timed out");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_update_lock_stays_busy_until_junction_helper_exits() {
        let root = fixture("junction helper");
        let lock = UpdateLock::acquire(&root).unwrap();
        let executable = env::current_exe().unwrap();
        let child = super::super::windows::junction_command(&executable, &lock)
            .unwrap()
            .args(["junction_helper_child", "--nocapture"])
            .env("PANTHEON_TEST_JUNCTION_ROOT", &root)
            .spawn()
            .unwrap();
        let mut helper = Holder::wait_until_ready(child, &root.join("ready"));
        drop(lock);
        assert_eq!(UpdateLock::acquire(&root).unwrap_err(), BUSY);

        fs::write(root.join("finish"), b"").unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = helper.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "junction helper did not exit");
            thread::sleep(Duration::from_millis(20));
        }
        drop(UpdateLock::acquire(&root).unwrap());
        assert_eq!(fs::read(root.join(FILE_NAME)).unwrap(), b"legacy");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_update_lock_coordinates_with_powershell_bootstrap() {
        let root = fixture("powershell owner");
        let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/install-gpui.ps1");
        let powershell = || {
            let mut command = Command::new("powershell.exe");
            command
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                ])
                .env("PANTHEON_TEST_INSTALLER", &installer)
                .env("PANTHEON_TEST_LOCK_ROOT", &root);
            command
        };
        let mut bootstrap = powershell();
        bootstrap.arg(
            "$ErrorActionPreference = 'Stop'; \
             . $env:PANTHEON_TEST_INSTALLER -Root $env:PANTHEON_TEST_LOCK_ROOT; \
             $lock = Open-GpuiUpdateLock $env:PANTHEON_TEST_LOCK_ROOT; \
             [IO.File]::WriteAllText((Join-Path $env:PANTHEON_TEST_LOCK_ROOT 'ready'), ''); \
             [Console]::ReadLine() | Out-Null; $lock.Dispose()",
        );
        let holder = Holder::start(&mut bootstrap, &root.join("ready"));
        assert_eq!(UpdateLock::acquire(&root).unwrap_err(), BUSY);
        drop(holder);

        let lock = UpdateLock::acquire(&root).unwrap();
        let output = powershell()
            .arg("& $env:PANTHEON_TEST_INSTALLER -Root $env:PANTHEON_TEST_LOCK_ROOT -Rollback -NoLaunch -NoShortcut")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Another Pantheon install or update is running")
        );
        drop(lock);
        drop(UpdateLock::acquire(&root).unwrap());
        assert_eq!(fs::read(root.join(FILE_NAME)).unwrap(), b"legacy");
        fs::remove_dir_all(root).unwrap();
    }
}
