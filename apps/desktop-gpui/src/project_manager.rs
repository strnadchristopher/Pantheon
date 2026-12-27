//! Project Manager (`project-manager-v1`): the pure pieces of the project view. A project
//! opens as its Project Manager conversation on the left and its board in a pane on the
//! right; this module owns the resolve call, the pane's lane order and collapse rule, the one
//! supporting line a card shows there, and the split between the two.
use crate::project_board::{self as board, CardView, Status};
use crate::wire::Method;
use serde::{Deserialize, Serialize};

/// The gateway advertises this when it keeps one Project Manager conversation per project.
pub const CAPABILITY: &str = "project-manager-v1";

/// `projects.manager.resolve`: the project's one durable Project Manager session (made on first
/// use, the same one every time after).
#[derive(Debug, Serialize)]
pub struct ResolveManager {
    pub project_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ManagerSession {
    pub session_id: String,
    #[serde(default)]
    pub created: bool,
}

impl Method for ResolveManager {
    const NAME: &'static str = "projects.manager.resolve";
    type Reply = ManagerSession;
}

/// The pane's lanes, what needs the person first. PR Open is a lane of its own here: in a
/// narrow pane an open pull request is a step still to take, not finished work.
pub const PANE_LANES: [Status; 6] = [
    Status::NeedsYou,
    Status::Running,
    Status::PrOpen,
    Status::Todo,
    Status::Triage,
    Status::Done,
];

/// The pane lane a card of `status` shows in (`None`: a status this client does not know).
pub fn pane_lane(status: Status) -> Option<usize> {
    PANE_LANES.iter().position(|lane| *lane == status)
}

/// An empty lane folds to a slim labelled rail so the lanes with work keep the pane's width.
/// It stays open while the person opened it, while a held card is over it, and before the
/// first read (the loading shapes stand in for the cards on their way).
pub fn lane_collapsed(cards: usize, loaded: bool, expanded: bool, drag_over: bool) -> bool {
    loaded && cards == 0 && !expanded && !drag_over
}

/// How a card's one supporting line reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineTone {
    /// In Progress: the thread's latest step, with the working mark beside it.
    Working,
    /// Needs You: what the person is asked for.
    Attention,
    /// PR Open: the pull request's state.
    Pr,
    /// PR Open that GitHub says can't merge yet.
    PrBlocked,
    Quiet,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardLine {
    pub text: String,
    pub tone: LineTone,
}

/// The gateway's caps (wire contract item 6); the client holds them too.
pub const ACTIVITY_MAX: usize = 120;
pub const DETAIL_MAX: usize = 160;

/// A card's single supporting line in the pane. A refusal, an unsaved edit or a move on its way
/// wins: it is what the person must know about the card right now.
pub fn card_line(view: &CardView) -> Option<CardLine> {
    let line = |text: String, tone| Some(CardLine { text, tone });
    if let Some(note) = &view.note {
        return line(clip(note, DETAIL_MAX), LineTone::Error);
    }
    if view.save_error.is_some() {
        return line("Not saved".into(), LineTone::Error);
    }
    if let Some(action) = view.pending {
        return line(action.pending().into(), LineTone::Quiet);
    }
    let detail = || {
        view.card
            .detail
            .as_deref()
            .and_then(board::shown_detail)
            .map(|text| clip(&text, DETAIL_MAX))
    };
    match view.status {
        Status::Running => {
            let step = view
                .card
                .activity
                .as_deref()
                .map(str::trim)
                .filter(|step| !step.is_empty());
            match step {
                Some(step) => line(clip(step, ACTIVITY_MAX), LineTone::Working),
                None => line("Getting started".into(), LineTone::Working),
            }
        }
        Status::NeedsYou => line(
            detail().unwrap_or_else(|| "Waiting for you".into()),
            LineTone::Attention,
        ),
        Status::PrOpen => match &view.card.pr {
            Some(pr) => {
                let state = if pr.detail.trim().is_empty() {
                    if pr.mergeable {
                        "ready to merge".to_owned()
                    } else {
                        "not mergeable yet".to_owned()
                    }
                } else {
                    pr.detail.trim().to_owned()
                };
                line(
                    clip(&format!("PR #{} · {state}", pr.number), DETAIL_MAX),
                    if pr.mergeable {
                        LineTone::Pr
                    } else {
                        LineTone::PrBlocked
                    },
                )
            }
            None => detail().map(|text| CardLine {
                text,
                tone: LineTone::Pr,
            }),
        },
        Status::Todo => todo_line(&view.card.body, &view.title).map(|text| CardLine {
            text,
            tone: LineTone::Quiet,
        }),
        Status::Triage => line("Waiting to start".into(), LineTone::Quiet),
        Status::Done => detail().map(|text| CardLine {
            text,
            tone: LineTone::Quiet,
        }),
        Status::Unknown => None,
    }
}

/// A To Do card's first body line: the first line that is not the title it already shows.
fn todo_line(body: &str, title: &str) -> Option<String> {
    let title = title.trim().trim_end_matches('…');
    let mut lines = body
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .filter(|line| !line.is_empty());
    let first = lines.next()?;
    let text = if first.starts_with(title) && !title.is_empty() {
        lines.next()?
    } else {
        first
    };
    Some(clip(text, ACTIVITY_MAX))
}

/// At most `max` characters, an ellipsis marking the cut.
pub fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

// --- the split ------------------------------------------------------------------------

/// The pane's share of the project view until the person drags the divider: in a common
/// window, room for what needs the person and what is in progress side by side.
pub const DEFAULT_RATIO: f32 = 0.48;
/// The board needs about two lanes and a rail; the conversation a readable measure.
pub const PANE_MIN: f32 = 340.;
pub const STAGE_MIN: f32 = 380.;
const RATIO_RANGE: (f32, f32) = (0.2, 0.8);

/// Wide enough for the conversation and the pane side by side. Narrower, the board slides
/// over the conversation when asked for.
pub fn side_by_side(total: f32) -> bool {
    total >= PANE_MIN + STAGE_MIN
}

/// A kept ratio, or the default for one that is missing or nonsense.
pub fn clean_ratio(ratio: Option<f32>) -> f32 {
    ratio
        .filter(|ratio| ratio.is_finite())
        .map_or(DEFAULT_RATIO, |ratio| {
            ratio.clamp(RATIO_RANGE.0, RATIO_RANGE.1)
        })
}

/// The pane's width in a view `total` wide, keeping both minimums.
pub fn pane_width(total: f32, ratio: f32) -> f32 {
    if !side_by_side(total) {
        return total;
    }
    (total * clean_ratio(Some(ratio)))
        .clamp(PANE_MIN, total - STAGE_MIN)
        .round()
}

/// The ratio the divider leaves when dropped with the pane `pane` wide.
pub fn ratio_for(total: f32, pane: f32) -> f32 {
    if total <= 0. || !side_by_side(total) {
        return DEFAULT_RATIO;
    }
    clean_ratio(Some(pane.clamp(PANE_MIN, total - STAGE_MIN) / total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_board::{Action, Card, PullRequest};

    fn view(status: Status, body: &str) -> CardView {
        let card = Card {
            id: "c".into(),
            project_id: "p".into(),
            session_id: Some("s".into()),
            title: board::title_from_body(body),
            agent_name: None,
            body: body.into(),
            status,
            revision: 1,
            detail: None,
            model: None,
            activity: None,
            waiting_on: None,
            pr: None,
            created_at: None,
            moved_at: None,
            dismissed_at: None,
            attachments: Vec::new(),
        };
        CardView {
            status,
            title: card.shown_title(),
            local: false,
            saving: false,
            save_error: None,
            pending: None,
            note: None,
            card,
        }
    }

    #[test]
    fn the_pane_puts_what_needs_the_person_first() {
        assert_eq!(
            PANE_LANES,
            [
                Status::NeedsYou,
                Status::Running,
                Status::PrOpen,
                Status::Todo,
                Status::Triage,
                Status::Done
            ]
        );
        assert_eq!(pane_lane(Status::NeedsYou), Some(0));
        assert_eq!(
            pane_lane(Status::PrOpen),
            Some(2),
            "PR Open is its own lane"
        );
        assert_eq!(pane_lane(Status::Unknown), None);
        // Every status the gateway sends has exactly one lane.
        for status in Status::ALL {
            assert_eq!(PANE_LANES.iter().filter(|lane| **lane == status).count(), 1);
        }
    }

    #[test]
    fn only_a_read_empty_lane_folds() {
        assert!(lane_collapsed(0, true, false, false));
        assert!(!lane_collapsed(1, true, false, false), "cards keep it open");
        assert!(
            !lane_collapsed(0, false, false, false),
            "loading shapes show first"
        );
        assert!(
            !lane_collapsed(0, true, true, false),
            "the person opened it"
        );
        assert!(
            !lane_collapsed(0, true, false, true),
            "a held card is over it"
        );
    }

    #[test]
    fn each_card_says_one_thing() {
        let mut running = view(Status::Running, "Fix the login timeout");
        assert_eq!(
            card_line(&running),
            Some(CardLine {
                text: "Getting started".into(),
                tone: LineTone::Working
            })
        );
        running.card.activity = Some("  terminal · cargo test -p auth ".into());
        assert_eq!(
            card_line(&running).unwrap().text,
            "terminal · cargo test -p auth"
        );
        running.card.activity = Some("x".repeat(400));
        assert_eq!(
            card_line(&running).unwrap().text.chars().count(),
            ACTIVITY_MAX
        );

        let mut waiting = view(Status::NeedsYou, "Choose the icon set");
        waiting.card.detail = Some("Which icon set should ship?".into());
        assert_eq!(
            card_line(&waiting),
            Some(CardLine {
                text: "Which icon set should ship?".into(),
                tone: LineTone::Attention
            })
        );
        waiting.card.detail = Some("[SILENT]".into());
        assert_eq!(card_line(&waiting).unwrap().text, "Waiting for you");

        let mut pr = view(Status::PrOpen, "Add dark theme tokens");
        pr.card.pr = Some(PullRequest {
            number: 42,
            url: String::new(),
            repo: "acme/gimme".into(),
            base: "main".into(),
            head_sha: "c0ffee".into(),
            mergeable: true,
            detail: "2 checks passed".into(),
        });
        assert_eq!(
            card_line(&pr),
            Some(CardLine {
                text: "PR #42 · 2 checks passed".into(),
                tone: LineTone::Pr
            })
        );
        pr.card.pr.as_mut().unwrap().mergeable = false;
        pr.card.pr.as_mut().unwrap().detail.clear();
        assert_eq!(
            card_line(&pr),
            Some(CardLine {
                text: "PR #42 · not mergeable yet".into(),
                tone: LineTone::PrBlocked
            })
        );

        let todo = view(
            Status::Todo,
            "Write release notes\n\nCover the new board and the faster sidebar.",
        );
        assert_eq!(
            card_line(&todo).unwrap().text,
            "Cover the new board and the faster sidebar."
        );
        assert_eq!(card_line(&view(Status::Todo, "Plan the tour")), None);

        // A refusal or a move on its way is what the card says instead.
        let mut moving = view(Status::Running, "Tune the cache");
        moving.pending = Some(Action::Shelve);
        assert_eq!(card_line(&moving).unwrap().text, "Stopping…");
        moving.note = Some("Not stopped · busy".into());
        assert_eq!(card_line(&moving).unwrap().tone, LineTone::Error);
    }

    #[test]
    fn the_split_keeps_both_sides_readable() {
        assert!(side_by_side(PANE_MIN + STAGE_MIN));
        assert!(!side_by_side(PANE_MIN + STAGE_MIN - 1.));
        assert_eq!(pane_width(1000., DEFAULT_RATIO), 480.);
        // Neither side is squeezed below its minimum, whatever the ratio.
        assert_eq!(pane_width(1000., 0.2), PANE_MIN);
        assert_eq!(pane_width(1000., 0.8), 1000. - STAGE_MIN);
        // Narrow: the pane takes the whole view (it slides over the conversation).
        assert_eq!(pane_width(600., DEFAULT_RATIO), 600.);
        // A drag lands on a ratio that reproduces the dropped width.
        let ratio = ratio_for(1200., 500.);
        assert_eq!(pane_width(1200., ratio), 500.);
        assert_eq!(ratio_for(1200., 5000.), (1200. - STAGE_MIN) / 1200.);
        assert_eq!(clean_ratio(None), DEFAULT_RATIO);
        assert_eq!(clean_ratio(Some(f32::NAN)), DEFAULT_RATIO);
        assert_eq!(clean_ratio(Some(3.)), 0.8);
    }

    #[test]
    fn clip_marks_its_cut() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(clip("a  b\n c", 10), "a b c");
        assert_eq!(clip("abcdefghijk", 5), "abcd…");
    }

    #[test]
    fn resolve_reads_the_wire_reply() {
        let reply: ManagerSession =
            serde_json::from_value(serde_json::json!({"session_id": "pm-1", "created": true}))
                .unwrap();
        assert_eq!(
            reply,
            ManagerSession {
                session_id: "pm-1".into(),
                created: true
            }
        );
        let params = serde_json::to_value(ResolveManager {
            project_id: "p_gimme".into(),
        })
        .unwrap();
        assert_eq!(params, serde_json::json!({"project_id": "p_gimme"}));
        assert_eq!(ResolveManager::NAME, "projects.manager.resolve");
    }
}
