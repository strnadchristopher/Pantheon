use hermes_desktop_gpui::workflow_reads::Rows;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Page {
    Capabilities,
    Connections,
    Machines,
    Library,
    Routines,
    Artifacts,
    /// The days and what came of them, reached from Artifacts.
    Results,
    /// The computers agents work on.
    Fleet,
    Agents,
}

impl Page {
    pub const ALL: [Self; 9] = [
        Self::Capabilities,
        Self::Connections,
        Self::Machines,
        Self::Library,
        Self::Routines,
        Self::Artifacts,
        Self::Results,
        Self::Fleet,
        Self::Agents,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Capabilities => "capabilities",
            Self::Connections => "connections",
            Self::Machines => "machines",
            Self::Library => "library",
            Self::Routines => "routines",
            Self::Artifacts => "artifacts",
            Self::Results => "results",
            Self::Fleet => "fleet",
            Self::Agents => "agents",
        }
    }
    /// Laid beside the sidebar on the sessions' own surface, instead of over the window.
    pub fn replaces_sessions(self) -> bool {
        matches!(
            self,
            Self::Routines | Self::Artifacts | Self::Results | Self::Fleet
        )
    }
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|page| *page == self)
            .expect("known page")
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Capabilities => "Capabilities",
            Self::Connections => "Connections",
            Self::Machines => "Machines",
            Self::Library => "Library",
            Self::Routines => "Jobs",
            Self::Artifacts => "Artifacts",
            Self::Results => "Daily recap",
            Self::Fleet => "Fleet",
            Self::Agents => "Agents",
        }
    }
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Capabilities => "capabilities",
            Self::Connections => "plug",
            Self::Machines => "layout-grid",
            Self::Library => "book",
            Self::Routines => "clock",
            Self::Artifacts => "image",
            Self::Results => "circle-check",
            Self::Fleet => "monitor",
            Self::Agents => "agent",
        }
    }
}

pub struct PageContent {
    pub rows: Rows,
    pub warning: Option<String>,
}

impl From<Rows> for PageContent {
    fn from(rows: Rows) -> Self {
        Self {
            rows,
            warning: None,
        }
    }
}

#[derive(Default)]
pub struct PageData(pub BTreeMap<Page, Result<PageContent, String>>);
