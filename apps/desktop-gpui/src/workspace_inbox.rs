//! The notifications inbox: the last `inbox.list` page and the read in flight.
use hermes_desktop_gpui::wire::InboxItem;

#[derive(Default)]
pub(crate) struct Inbox {
    pub(crate) items: Vec<InboxItem>,
    pub(crate) unread: usize,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
}
