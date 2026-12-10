use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StatusItem {
    Workspace,
    Approval,
    Quota,
    Plugins,
}

impl StatusItem {
    pub const ALL: [StatusItem; 4] = [Self::Workspace, Self::Approval, Self::Quota, Self::Plugins];

    pub fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Working directory",
            Self::Approval => "Approval mode",
            Self::Quota => "Usage quota",
            Self::Plugins => "Plugin status",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    pub status_items: Vec<StatusItem>,
    pub status_open: bool,
    pub sidebar_width: Option<f32>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            status_items: StatusItem::ALL.to_vec(),
            status_open: true,
            sidebar_width: None,
        }
    }
}

impl UiSettings {
    pub fn from_value(value: serde_json::Value) -> Self {
        serde_json::from_value(value).unwrap_or_default()
    }

    pub fn shows(&self, item: StatusItem) -> bool {
        self.status_items.contains(&item)
    }

    pub fn toggle(&mut self, item: StatusItem) {
        if let Some(i) = self.status_items.iter().position(|x| *x == item) {
            self.status_items.remove(i);
        } else {
            self.status_items.push(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_and_garbage_fall_back() {
        assert_eq!(
            UiSettings::from_value(serde_json::json!({"x": 1})),
            UiSettings::default()
        );
        assert_eq!(
            UiSettings::from_value(serde_json::json!(7)),
            UiSettings::default()
        );
    }

    #[test]
    fn toggle_round_trips() {
        let mut s = UiSettings::default();
        s.toggle(StatusItem::Quota);
        assert!(!s.shows(StatusItem::Quota));
        s.toggle(StatusItem::Quota);
        assert!(s.shows(StatusItem::Quota));
    }

    #[test]
    fn serializes_camel_case() {
        let v = serde_json::to_value(UiSettings::default()).unwrap();
        assert_eq!(v["statusItems"][0], "workspace");
    }
}
