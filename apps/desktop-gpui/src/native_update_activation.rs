//! Keep the original pointer pair until the replacement process actually launches.
use super::*;

fn with_pointers<T>(
    root: &Path,
    platform: Platform,
    prepared: &PreparedUpdate,
    f: impl FnOnce(&mut dyn Pointers) -> Result<T>,
) -> Result<T> {
    match platform {
        #[cfg(unix)]
        Platform::Linux => {
            let _ = prepared; // Windows needs the staging directory for junctions.
            f(&mut unix::Symlinks { root })
        }
        #[cfg(windows)]
        Platform::Windows => f(&mut windows::Junctions {
            root,
            helper: &prepared.directory.join("fork-junction.exe"),
            stage: &prepared.stage,
        }),
        #[allow(unreachable_patterns)]
        _ => Err("Native updates are not available on this platform".into()),
    }
}

pub(super) fn switch(root: &Path, platform: Platform, prepared: &mut PreparedUpdate) -> Result<()> {
    let before = with_pointers(root, platform, prepared, |io| {
        let pair = (io.read("current")?, io.read("previous")?);
        activate(io, &prepared.directory, || {
            #[cfg(windows)]
            if platform == Platform::Windows {
                return windows::refresh_shortcut(root)();
            }
            Ok(())
        })?;
        Ok(pair)
    })?;
    prepared.before = Some(before);
    Ok(())
}

pub(super) fn restore(root: &Path, platform: Platform, prepared: &PreparedUpdate) -> Result<()> {
    let (current, previous) = prepared
        .before
        .as_ref()
        .ok_or("Missing original pointers")?;
    with_pointers(root, platform, prepared, |io| {
        io.set("current", current.as_deref())?;
        io.set("previous", previous.as_deref())
    })
}
