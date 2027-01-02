//! How the sidebar orders its chats. Every rule about it lives here:
//! - by status, a chat sits in the group Oracle's list files it in (`oracle_attention::chat_group`);
//! - one ask is one line: chats that serve it together are not listed beside it, its line opens to them;
//! - by project, projects go by their latest chat, and chats without one come last;
//! - a pinned chat floats to the top of its own group;
//! - the rest go by when they entered their state, newest first.
//!
//! What an agent does while it works never moves a row. Whether a chat is open in this window never
//! does either: its row carries a mark instead.
use crate::oracle_attention::GroupKey;
use std::cmp::Reverse;

/// What places one line: a chat, or an ask several chats serve.
#[derive(Clone, Copy, Debug)]
pub struct Chat<'a> {
    pub status: GroupKey,
    pub project: Option<&'a str>,
    pub pinned: bool,
    /// When it entered `status`, in unix seconds; its last activity when the gateway does not say
    /// that. `None` keeps the list's own order.
    pub entered: Option<f64>,
}

/// The Drafts section's key.
pub const DRAFTS: &str = "drafts";

/// The section a chat sits under, as its fold is saved: ids, so renaming a project keeps it.
pub fn section(status: GroupKey, project: Option<&str>, by_project: bool) -> String {
    match project {
        _ if !by_project => format!("status:{}", status.id()),
        Some(project) => format!("project:{project}"),
        None => "none".to_owned(),
    }
}

/// The order to show `chats` in, as indexes into it.
pub fn order(chats: &[Chat], by_project: bool) -> Vec<usize> {
    let mut placed: Vec<usize> = (0..chats.len()).collect();
    if chats.iter().all(|chat| chat.entered.is_some()) {
        placed.sort_by(|a, b| {
            let at = |index: &usize| chats[*index].entered.unwrap_or_default();
            at(b).total_cmp(&at(a))
        });
    }
    let mut projects: Vec<&str> = Vec::new();
    for index in &placed {
        if let Some(project) = chats[*index].project
            && !projects.contains(&project)
        {
            projects.push(project);
        }
    }
    let group = |chat: &Chat| {
        if !by_project {
            return chat.status as usize;
        }
        chat.project
            .and_then(|project| projects.iter().position(|known| *known == project))
            .unwrap_or(usize::MAX)
    };
    // Stable, so each group keeps the order above.
    placed.sort_by_key(|index| {
        let chat = &chats[*index];
        (group(chat), Reverse(chat.pinned))
    });
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(status: GroupKey, pinned: bool, entered: f64) -> Chat<'static> {
        Chat {
            status,
            project: None,
            pinned,
            entered: Some(entered),
        }
    }

    #[test]
    fn pins_float_inside_their_own_group() {
        let chats = [
            chat(GroupKey::Done, false, 1.),
            chat(GroupKey::Done, false, 9.),
            chat(GroupKey::Done, true, 0.),
            chat(GroupKey::Running, false, 5.),
            chat(GroupKey::NeedsYou, false, 2.),
        ];
        assert_eq!(order(&chats, false), vec![4, 3, 2, 1, 0]);
    }

    #[test]
    fn work_that_starts_goes_on_top_of_its_group() {
        let mut chats = vec![
            chat(GroupKey::Running, false, 5.),
            chat(GroupKey::Running, false, 3.),
        ];
        assert_eq!(order(&chats, false), vec![0, 1]);
        chats.push(chat(GroupKey::Running, false, 8.));
        assert_eq!(order(&chats, false), vec![2, 0, 1]);
    }

    #[test]
    fn a_section_is_named_by_ids() {
        assert_eq!(section(GroupKey::Done, Some("p"), false), "status:done");
        assert_eq!(section(GroupKey::Done, Some("p"), true), "project:p");
        assert_eq!(section(GroupKey::Done, None, true), "none");
    }

    #[test]
    fn projects_go_by_their_latest_chat_and_none_comes_last() {
        let of = |project, pinned| Chat {
            status: GroupKey::Done,
            project,
            pinned,
            entered: None,
        };
        let chats = [
            of(None, true),
            of(Some("b"), false),
            of(Some("a"), false),
            of(Some("a"), true),
            of(Some("b"), false),
        ];
        assert_eq!(order(&chats, true), vec![1, 4, 3, 2, 0]);
        assert!(order(&[], true).is_empty());
    }
}
