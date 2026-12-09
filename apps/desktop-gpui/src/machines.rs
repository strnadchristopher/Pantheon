//! GPUI owns this registry. Electron is a one-time, metadata-only import.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Machine {
    pub id: String,
    pub label: String,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Registry {
    pub version: u32,
    pub active: String,
    pub machines: Vec<Machine>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            version: 1,
            active: "local".into(),
            machines: vec![Machine {
                id: "local".into(),
                label: "This computer".into(),
                url: None,
            }],
        }
    }
}

pub fn normalize_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Enter a gateway URL".into());
    }
    let raw = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    let mut url = Url::parse(&raw).map_err(|_| "Invalid gateway URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Use an http:// or https:// URL without credentials".into());
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

impl Registry {
    pub fn active(&self) -> &Machine {
        self.machines
            .iter()
            .find(|m| m.id == self.active)
            .unwrap_or(&self.machines[0])
    }

    pub fn add(&mut self, raw: &str) -> Result<String, String> {
        let url = normalize_url(raw)?;
        if let Some(machine) = self.machines.iter().find(|m| m.url.as_ref() == Some(&url)) {
            return Ok(machine.id.clone());
        }
        let id = format!("remote-{}", crate::remote::auth::account(&url));
        let label = Url::parse(&url).unwrap().host_str().unwrap().to_owned();
        self.machines.push(Machine {
            id: id.clone(),
            label,
            url: Some(url),
        });
        Ok(id)
    }

    pub fn import_electron(value: &Value) -> Self {
        let mut registry = Self::default();
        if value["version"] != 2 {
            return registry;
        }
        if let Some(entries) = value["connections"].as_array() {
            for entry in entries {
                if !matches!(entry["kind"].as_str(), Some("remote" | "cloud")) {
                    continue;
                }
                let Some(url) = entry["url"].as_str() else {
                    continue;
                };
                if let Ok(id) = registry.add(url) {
                    if let Some(label) = entry["label"]
                        .as_str()
                        .filter(|label| !label.trim().is_empty())
                    {
                        registry
                            .machines
                            .iter_mut()
                            .find(|m| m.id == id)
                            .unwrap()
                            .label = label.to_owned();
                    }
                    if entry["id"] == value["primary"] {
                        registry.active = id;
                    }
                }
            }
        }
        registry
    }

    pub fn load(directory: &Path, electron_files: &[PathBuf]) -> Result<Self, String> {
        let path = directory.join("machines.json");
        if path.exists() {
            let registry: Self = read_json(&path)
                .and_then(|v| serde_json::from_value(v).map_err(io::Error::other))
                .map_err(|_| "Machines configuration could not be read")?;
            if registry.version != 1
                || registry.machines.is_empty()
                || registry
                    .machines
                    .iter()
                    .filter(|m| m.id == "local" && m.url.is_none())
                    .count()
                    != 1
                || registry.machines.iter().any(|m| {
                    m.url
                        .as_ref()
                        .is_some_and(|url| normalize_url(url).as_ref() != Ok(url))
                })
            {
                return Err("Invalid machines configuration".into());
            }
            let mut ids = std::collections::BTreeSet::new();
            let mut urls = std::collections::BTreeSet::new();
            if registry.machines.iter().any(|machine| {
                machine.id.is_empty()
                    || machine.label.trim().is_empty()
                    || !ids.insert(&machine.id)
                    || (machine.url.is_none() && machine.id != "local")
                    || machine.url.as_ref().is_some_and(|url| !urls.insert(url))
            }) || !ids.contains(&registry.active)
            {
                return Err("Invalid machines configuration".into());
            }
            return Ok(registry);
        }
        let registry = electron_files
            .iter()
            .find_map(|path| read_json(path).ok())
            .map(|value| Self::import_electron(&value))
            .unwrap_or_default();
        registry.save(directory)?;
        Ok(registry)
    }

    pub fn save(&self, directory: &Path) -> Result<(), String> {
        fs::create_dir_all(directory).map_err(|_| "Could not create native settings directory")?;
        let path = directory.join("machines.json");
        let temporary = directory.join("machines.json.new");
        fs::write(&temporary, serde_json::to_vec_pretty(self).unwrap())
            .map_err(|_| "Could not save machines")?;
        fs::rename(temporary, path).map_err(|_| "Could not save machines".into())
    }
}

fn read_json(path: &Path) -> io::Result<Value> {
    use std::io::Read;
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.len() > 1024 * 1024 {
        return Err(io::Error::other("registry too large"));
    }
    serde_json::from_slice(&data).map_err(io::Error::other)
}

/// Electron app.getPath('userData') defaults, including the Pantheon fork.
/// An explicit directory supports portable Electron installations.
pub fn electron_registry_files() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(path) = std::env::var_os("HERMES_DESKTOP_USER_DATA_DIR") {
        roots.push(PathBuf::from(path));
    }
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base =
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")));
    if let Some(base) = base {
        for name in ["Pantheon", "pantheon", "Hermes", "hermes", "hermes-desktop"] {
            let suffix = std::env::var("HERMES_DATA_DIR_SUFFIX").unwrap_or_default();
            roots.push(base.join(format!("{name}{suffix}")));
        }
    }
    roots
        .into_iter()
        .map(|p| p.join("connections.json"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn remote_urls_preserve_proxy_prefix_and_reject_credentials() {
        assert_eq!(
            normalize_url("100.64.0.1:9119/").unwrap(),
            "http://100.64.0.1:9119"
        );
        assert_eq!(
            normalize_url("https://noah.invalid/hermes/?secret=bad#x").unwrap(),
            "https://noah.invalid/hermes"
        );
        for url in ["ftp://host", "https://user:secret@host", "", "file:///tmp"] {
            assert!(normalize_url(url).is_err());
        }
    }
    #[test]
    fn import_is_metadata_only_and_deduplicates_urls() {
        let registry = Registry::import_electron(&json!({"version":2,"primary":"n","connections":[
            {"id":"local","kind":"local","label":"Old local"},
            {"id":"n","kind":"remote","label":"Noah","url":"https://noah.invalid/","token":{"encrypted":"NEVER_IMPORT"}},
            {"id":"s","kind":"ssh","host":"do-not-dial"},
            {"id":"duplicate","kind":"cloud","url":"https://noah.invalid"}
        ]}));
        assert_eq!(registry.machines.len(), 2);
        assert_eq!(registry.active().label, "Noah");
        assert!(
            !serde_json::to_string(&registry)
                .unwrap()
                .contains("NEVER_IMPORT")
        );
    }
    #[test]
    fn import_runs_once_and_never_overwrites_gpui_choices() {
        let dir = std::env::temp_dir().join(format!(
            "gpui-machines-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir).unwrap();
        let electron = dir.join("connections.json");
        fs::write(
            &electron,
            r#"{"version":2,"connections":[{"kind":"remote","url":"https://first.invalid"}]}"#,
        )
        .unwrap();
        let first = Registry::load(&dir, &[electron.clone()]).unwrap();
        fs::write(
            &electron,
            r#"{"version":2,"connections":[{"kind":"remote","url":"https://second.invalid"}]}"#,
        )
        .unwrap();
        let again = Registry::load(&dir, &[electron]).unwrap();
        assert_eq!(first.machines, again.machines);
        fs::remove_dir_all(dir).unwrap();
    }
}
