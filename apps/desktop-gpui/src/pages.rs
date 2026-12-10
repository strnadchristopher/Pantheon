use hermes_desktop_gpui::workflow_reads::Rows;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Page {
    Capabilities,
    Connections,
    Machines,
    Library,
    Routines,
    Agents,
}

impl Page {
    pub const ALL: [Self; 6] = [
        Self::Capabilities,
        Self::Connections,
        Self::Machines,
        Self::Library,
        Self::Routines,
        Self::Agents,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Capabilities => "capabilities",
            Self::Connections => "connections",
            Self::Machines => "machines",
            Self::Library => "library",
            Self::Routines => "routines",
            Self::Agents => "agents",
        }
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
            Self::Routines => "Routines",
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
            Self::Agents => "agent",
        }
    }

    pub fn empty(self) -> &'static str {
        match self {
            Self::Capabilities => "No plugins installed",
            Self::Agents => "No agents available",
            Self::Library => "Nothing here yet",
            Self::Routines => "No routines yet",
            Self::Connections | Self::Machines => "No entries",
        }
    }

    pub fn read_error(self) -> &'static str {
        match self {
            Self::Library => "The library could not load",
            Self::Routines => "The routines could not load",
            _ => "The page could not load",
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
