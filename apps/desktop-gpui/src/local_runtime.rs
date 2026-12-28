//! Resolve an installed Hermes interpreter without invoking Windows' Store alias.
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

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
        let suffix = std::env::var("HERMES_DATA_DIR_SUFFIX").unwrap_or_default();
        let native = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join(format!("hermes{suffix}")));
        let data = std::env::var_os("HERMES_HOME")
            .map(PathBuf::from)
            .map(|home| installation_home(home, native.as_deref()))
            .or(native);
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
        if let Some(hermes) = std::env::var_os("HERMES_DESKTOP_HERMES") {
            if let Some(python) = cli_python(Path::new(&hermes)) {
                return python;
            }
        }
        if let Some(path) = std::env::var_os("PATH") {
            for directory in std::env::split_paths(&path) {
                if let Some(python) = cli_python(&directory.join("hermes.exe")) {
                    return python;
                }
            }
        }
        // An absolute missing path fails quickly without opening the Store.
        // The shell and remote-machine controls remain available on failure.
        return PathBuf::from(r"C:\Pantheon-local-runtime-not-installed\python.exe");
    }
    // The source installer keeps its Python private to ~/.hermes; the system python3 cannot
    // import Hermes, so it is only the fallback for a developer's own environment.
    #[cfg(not(windows))]
    {
        let native = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".hermes"));
        std::env::var_os("HERMES_HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .map(|home| installation_home(home, native.as_deref()))
            .or(native)
            .and_then(|data| source_python(&data.join("hermes-agent"), &data, false))
            .unwrap_or_else(|| "python3".into())
    }
}

#[cfg(any(windows, test))]
fn cli_python(hermes: &Path) -> Option<PathBuf> {
    let python = hermes.parent()?.join("python.exe");
    (hermes.is_file() && python.is_file()).then_some(python)
}

fn installation_home(home: PathBuf, native: Option<&Path>) -> PathBuf {
    if let Some(profiles) = home
        .parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "profiles"))
        && let Some(root) = profiles.parent()
        && (native == Some(root)
            || root.file_name().is_some_and(|n| n == ".hermes")
            || ["config.yaml", ".env", "state.db"]
                .iter()
                .any(|name| root.join(name).is_file()))
    {
        return root.into();
    }
    home
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_runtime_uses_owning_install_and_path_requires_a_hermes_python_pair() {
        let root = std::env::temp_dir().join(format!("gpui-profile-python-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        assert_eq!(
            installation_home(root.join("profiles/work"), Some(&root)),
            root
        );
        assert_eq!(
            installation_home(root.join("arbitrary/work"), Some(&root)),
            root.join("arbitrary/work")
        );
        let hermes = root.join("Scripts/hermes.exe");
        std::fs::write(&hermes, "fixture").unwrap();
        assert!(cli_python(&hermes).is_none());
        let python = root.join("Scripts/python.exe");
        std::fs::write(&python, "fixture").unwrap();
        assert_eq!(cli_python(&hermes), Some(python));
        std::fs::remove_dir_all(root).unwrap();
    }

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
