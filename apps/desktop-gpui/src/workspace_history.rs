//! The History list: what a `session.list` search returned, and the read in flight. The sidebar's
//! search shows the same rows. Read by `run_history_search`; filled by `route_response`.
use hermes_desktop_gpui::wire::SessionRow;

#[derive(Default)]
pub(crate) struct History {
    pub(crate) rows: Vec<SessionRow>,
    pub(crate) cursor: Option<String>,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    /// The query `rows` answers.
    pub(crate) query: String,
    /// Counts reads, so a reply to an older query is dropped.
    pub(crate) revision: u64,
}
