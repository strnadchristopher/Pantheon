//! Keep the original pointer pair until the replacement process actually launches.
use super::*;

impl PreparedUpdate {
    fn with_pointers<T>(
        &self,
        _reacquired: Option<&UpdateLock>,
        f: impl FnOnce(&mut dyn Pointers) -> Result<T>,
    ) -> Result<T> {
        let root = &self.root;
        match self.platform {
            #[cfg(unix)]
            Platform::Linux => f(&mut unix::Symlinks { root }),
            #[cfg(windows)]
            Platform::Windows => f(&mut windows::Junctions {
                root,
                helper: &self.directory.join("fork-junction.exe"),
                stage: &self.stage,
                lock: self.lock.as_ref().or(_reacquired),
            }),
            #[allow(unreachable_patterns)]
            _ => Err("Native updates are not available on this platform".into()),
        }
    }

    pub(super) fn release_preparation_lock(&mut self) -> Result<()> {
        self.current_at_prepare = self.with_pointers(None, |io| io.read("current"))?;
        self.lock = None;
        Ok(())
    }

    pub(super) fn switch(&mut self, reacquired: Option<&UpdateLock>) -> Result<()> {
        if self.lock.is_none() {
            let current = self.with_pointers(reacquired, |io| io.read("current"))?;
            let payload = if self.staged {
                self.stage.join("unpacked")
            } else {
                self.directory.clone()
            };
            // Another install can change the selected release while the UI waits to restart.
            if current != self.current_at_prepare
                || verify_tree(self.platform, &payload, &self.identity).is_err()
            {
                return Err(PREPARED_UPDATE_EXPIRED.into());
            }
        }
        self.publish()?;
        let before = self.with_pointers(reacquired, |io| {
            let pair = (io.read("current")?, io.read("previous")?);
            activate(io, &self.directory, || {
                #[cfg(windows)]
                if self.platform == Platform::Windows {
                    return windows::refresh_shortcut(&self.root)();
                }
                Ok(())
            })?;
            Ok(pair)
        })?;
        self.before = Some(before);
        Ok(())
    }

    pub(super) fn restore(&self, reacquired: Option<&UpdateLock>) -> Result<()> {
        let (current, previous) = self.before.as_ref().ok_or("Missing original pointers")?;
        self.with_pointers(reacquired, |io| {
            let restore_current = io.set("current", current.as_deref());
            let restore_previous = io.set("previous", previous.as_deref());
            restore_current.and(restore_previous)
        })
    }
}
