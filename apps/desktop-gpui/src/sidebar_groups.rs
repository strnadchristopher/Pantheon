//! How the sidebar orders its chats. Every rule about it lives here:
//! - by status, a chat sits in the group Oracle's list files it in (`oracle_attention::chat_group`);
//! - inside In Progress, chats serving one goal sit together under it, after the rest, so a chat with
//!   no goal never reads as part of the one above it;
//! - by project, projects go by their latest chat, and chats without one come last;
//! - a pinned chat floats to the top of its own group;
//! - the rest go by when they entered their state, newest first.
//!
//! What an agent does while it works never moves a row. Whether a chat is open in this window never
//! does either: its row carries a mark instead.
use crate::oracle_attention::GroupKey;
use std::cmp::Reverse;

/// What places one chat.
#[derive(Clone, Copy, Debug)]
pub struct Chat<'a> {
    pub status: GroupKey,
    pub project: Option<&'a str>,
    /// The goal its card stores.
    pub goal: Option<&'a str>,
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

/// The goal heading a chat sits under inside its section, as its fold is saved. Two projects may
/// name a goal alike.
pub fn goal_section(
    status: GroupKey,
    project: Option<&str>,
    goal: Option<&str>,
    by_project: bool,
) -> Option<String> {
    let goal = goal.filter(|_| !by_project && status == GroupKey::Running)?;
    Some(format!("goal:{}:{goal}", project.unwrap_or_default()))
}

/// How the chats under a goal heading are doing: the one that needs the most attention speaks. A
/// chat of the goal that needs the person sits in Needs You, and counts there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GoalState {
    Working,
    Waiting,
    Stalled,
}

impl GoalState {
    pub fn of(line_kind: &str) -> Self {
        match line_kind {
            "stalled" => Self::Stalled,
            "status" => Self::Waiting,
            _ => Self::Working,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Waiting => "Waiting",
            Self::Stalled => "Stalled",
        }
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
    // Stable, so each group keeps the order above. Goals go by name: one finishing moves no other.
    placed.sort_by_cached_key(|index| {
        let chat = &chats[*index];
        let goal = goal_section(chat.status, chat.project, chat.goal, by_project)
            .map(|key| (chat.goal.unwrap_or_default().to_lowercase(), key));
        (group(chat), goal, Reverse(chat.pinned))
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
            goal: None,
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
    fn chats_of_one_goal_sit_together_only_in_progress() {
        let of = |status, project, goal, entered| Chat {
            project,
            goal,
            ..chat(status, false, entered)
        };
        let (a, b) = (Some("a"), Some("b"));
        let chats = [
            of(GroupKey::Running, a, None, 1.),
            of(GroupKey::Running, a, Some("Ship it"), 2.),
            of(GroupKey::Running, a, Some("Faster start"), 3.),
            of(GroupKey::Running, a, Some("Ship it"), 4.),
            of(GroupKey::Running, b, Some("Ship it"), 0.),
            of(GroupKey::NeedsYou, a, Some("Ship it"), 9.),
        ];
        assert_eq!(order(&chats, false), vec![5, 0, 2, 3, 1, 4]);
        let key = |status, by_project| goal_section(status, a, Some("Ship it"), by_project);
        assert_eq!(
            key(GroupKey::Running, false).as_deref(),
            Some("goal:a:Ship it")
        );
        assert_eq!(key(GroupKey::NeedsYou, false), None);
        assert_eq!(key(GroupKey::Running, true), None);
    }

    #[test]
    fn a_goal_speaks_for_the_chat_that_needs_the_most() {
        let most = |kinds: &[&str]| kinds.iter().map(|kind| GoalState::of(kind)).max();
        assert_eq!(
            most(&["action", "stalled", "status"]),
            Some(GoalState::Stalled)
        );
        assert_eq!(most(&["action", "status"]), Some(GoalState::Waiting));
        assert_eq!(most(&["action", ""]), Some(GoalState::Working));
    }

    /// Work left to read or merge sits in Needs You or Done, so it neither makes a goal heading nor
    /// changes the one its goal has.
    #[test]
    fn finished_or_unmerged_work_never_speaks_for_a_goal() {
        for status in [GroupKey::NeedsYou, GroupKey::Done] {
            assert_eq!(
                goal_section(status, Some("a"), Some("Ship it"), false),
                None
            );
        }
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
            goal: None,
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
