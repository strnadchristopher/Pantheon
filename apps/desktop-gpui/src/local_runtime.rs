//! Resolve an installed Hermes interpreter without invoking Windows' Store alias.
#[cfg(any(windows, test))]
use sha2::{Digest, Sha256};
#[cfg(any(windows, test))]
use std::path::Path;
use std::{path::PathBuf, process::Command};

pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW for pipe helpers.
    }
    command
}

#[cfg(any(windows, test))]
fn source_python(root: &Path, data: &Path, windows: bool) -> Option<PathBuf> {
    let relative = if windows {
        "Scripts/python.exe"
    } else {
        "bin/python"
    };
    // PM records the committed generation by the canonical checkout path.
    let canonical = root.canonicalize().ok()?;
    let canonical = canonical.to_string_lossy();
    let canonical = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
    let key = format!("{:x}", Sha256::digest(canonical.as_bytes()));
    let state = data.join("installs").join(&key[..16]);
    let facts = state.join("facts.json");
    if facts.exists() {
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(facts).ok()?).ok()?;
        if let Some(environment) = value["packages"]["venv"]["environment"].as_str() {
            let environment = PathBuf::from(environment).canonicalize().ok()?;
            let generations = state.join("environments").canonicalize().ok()?;
            return (environment.starts_with(generations)
                && environment.join("pyvenv.cfg").is_file())
            .then(|| environment.join(relative))
            .filter(|path| path.is_file());
        }
    }
    [".venv", "venv"]
        .into_iter()
        .map(|name| root.join(name).join(relative))
        .find(|path| path.is_file())
}

pub fn resolve_python() -> PathBuf {
    for name in ["HERMES_DESKTOP_PYTHON", "HERMES_PYTHON"] {
        if let Some(path) = std::env::var_os(name).filter(|path| !path.is_empty()) {
            return path.into();
        }
    }
    #[cfg(windows)]
    {
        let data = std::env::var_os("HERMES_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("hermes")));
        if let Some(data) = data {
            let roots = std::env::var_os("HERMES_DESKTOP_HERMES_ROOT")
                .map(PathBuf::from)
                .into_iter()
                .chain([data.join("hermes-agent")]);
            for root in roots {
                if let Some(python) = source_python(&root, &data, true) {
                    return python;
                }
            }
        }
        // An absolute missing path fails quickly without opening the Store.
        // The shell and remote-machine controls remain available on failure.
        return PathBuf::from(r"C:\Pantheon-local-runtime-not-installed\python.exe");
    }
    #[cfg(not(windows))]
    PathBuf::from("python3")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_source_and_committed_runtime_use_scripts_and_never_a_path_python() {
        let temp = std::env::temp_dir().join(format!("gpui-python-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let root = temp.join("hermes-agent");
        std::fs::create_dir_all(root.join("venv/Scripts")).unwrap();
        assert!(source_python(&root, &temp, true).is_none());
        std::fs::write(root.join("venv/Scripts/python.exe"), b"fixture").unwrap();
        assert_eq!(
            source_python(&root, &temp, true),
            Some(root.join("venv/Scripts/python.exe"))
        );
        let canonical = root.canonicalize().unwrap();
        let canonical = canonical.to_string_lossy();
        let canonical = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
        let key = format!("{:x}", Sha256::digest(canonical.as_bytes()));
        let state = temp.join("installs").join(&key[..16]);
        let environment = state.join("environments/selected/venv");
        std::fs::create_dir_all(environment.join("Scripts")).unwrap();
        std::fs::write(environment.join("pyvenv.cfg"), "fixture").unwrap();
        std::fs::write(environment.join("Scripts/python.exe"), "fixture").unwrap();
        std::fs::write(
            state.join("facts.json"),
            serde_json::json!({"packages":{"venv":{"environment":environment}}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            source_python(&root, &temp, true),
            Some(
                environment
                    .canonicalize()
                    .unwrap()
                    .join("Scripts/python.exe")
            )
        );
        std::fs::remove_file(environment.join("Scripts/python.exe")).unwrap();
        assert!(
            source_python(&root, &temp, true).is_none(),
            "broken committed selection must not fall back"
        );
        std::fs::remove_dir_all(temp).unwrap();
    }
}
