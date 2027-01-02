use crate::drafts::{OutboxDelivery, OutboxPrompt};
use std::time::Duration;

pub fn reconnect_delay(attempt: u8, jitter: u8) -> Duration {
    let base_ms = 350_u64 << attempt.min(5);
    Duration::from_millis(base_ms + base_ms * u64::from(jitter) / 512)
}

pub fn app_restart_blocked(
    remote: bool,
    running: bool,
    client_work: bool,
    outbox: &[OutboxPrompt],
) -> bool {
    client_work
        || if remote {
            // The remote owner keeps the turn. Unsent outbox entries can wait on disk.
            outbox
                .iter()
                .any(|entry| entry.delivery == OutboxDelivery::Sending)
        } else {
            // A kept message is on disk; only its files are not.
            running
                || outbox
                    .iter()
                    .any(|entry| entry.kept.is_none() || !entry.files.is_empty())
        }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boot {
    Connecting,
    Setup,
    Welcome,
    Ready,
    Reconnecting,
    Offline,
}

impl Boot {
    pub fn transition(self, target: Self) -> Result<Self, String> {
        use Boot::*;
        match (self, target) {
            // Redial can be triggered manually from any screen. Transport loss
            // can also be reported while a previously opened chat is visible.
            (_, Connecting | Reconnecting | Offline)
            | (Connecting | Reconnecting, Setup | Welcome | Ready)
            | (Welcome, Ready) => Ok(target),
            _ => Err(format!(
                "Invalid workspace boot transition: {self:?} -> {target:?}"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlaySurface<T> {
    Hidden,
    SidebarSheet,
    Overlay(T),
    OverlayOver { overlay: T, background: T },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayAction<T> {
    Show(T),
    ShowOver { overlay: T, background: T },
    ToggleSidebarSheet,
    DismissOverlay,
    DismissSidebarSheet,
    Reset,
}

impl<T: Copy> OverlaySurface<T> {
    pub fn overlay(self) -> Option<T> {
        match self {
            Self::Overlay(overlay) | Self::OverlayOver { overlay, .. } => Some(overlay),
            _ => None,
        }
    }

    pub fn background(self) -> Option<T> {
        match self {
            Self::OverlayOver { background, .. } => Some(background),
            _ => None,
        }
    }

    pub fn transition(self, action: OverlayAction<T>) -> Result<Self, &'static str> {
        use OverlayAction::*;
        use OverlaySurface::*;
        match (self, action) {
            (_, Show(overlay)) => Ok(Overlay(overlay)),
            (
                _,
                ShowOver {
                    overlay,
                    background,
                },
            ) => Ok(OverlayOver {
                overlay,
                background,
            }),
            (OverlayOver { background, .. }, DismissOverlay) => Ok(Overlay(background)),
            (SidebarSheet, ToggleSidebarSheet | DismissSidebarSheet)
            | (Overlay(_), DismissOverlay)
            | (_, Reset) => Ok(Hidden),
            (_, ToggleSidebarSheet) => Ok(SidebarSheet),
            (_, DismissOverlay) => Err("Cannot dismiss an overlay when none is open"),
            (_, DismissSidebarSheet) => Err("Cannot dismiss the sidebar sheet when it is closed"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub text: String,
    pub sequence: u64,
    pub voice_input: Option<String>,
    pub voice_generation: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub text: String,
    pub uncertain: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Submission {
    #[default]
    Idle,
    AwaitingReceipt(Sent),
    CompletedBeforeReceipt(Sent),
    Recovery(Recovery),
}

impl Submission {
    pub fn pending(&self) -> Option<&Sent> {
        match self {
            Self::AwaitingReceipt(sent) | Self::CompletedBeforeReceipt(sent) => Some(sent),
            _ => None,
        }
    }

    pub fn recovery(&self) -> Option<&Recovery> {
        match self {
            Self::Recovery(recovery) => Some(recovery),
            _ => None,
        }
    }

    pub fn transition(&mut self, target: Self) -> Result<Self, &'static str> {
        use Submission::*;
        match (&*self, &target) {
            (Idle, AwaitingReceipt(_) | Recovery(_))
            | (AwaitingReceipt(_), CompletedBeforeReceipt(_) | Recovery(_) | Idle)
            | (CompletedBeforeReceipt(_), Recovery(_) | Idle)
            | (Recovery(_), Idle) => Ok(std::mem::replace(self, target)),
            _ => Err("Invalid composer submission transition"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_app_restart_waits_only_for_client_work_and_outbox_admission() {
        let mut prompt = OutboxPrompt {
            id: "unsent".into(),
            text: "Keep this prompt".into(),
            typed: true,
            attachments: Vec::new(),
            busy: None,
            audience: Default::default(),
            files: Vec::new(),
            held: false,
            settled: false,
            tried: false,
            kept: None,
            skill: false,
            delivery: OutboxDelivery::Queued,
        };
        assert!(!app_restart_blocked(true, true, false, &[]));
        assert!(app_restart_blocked(false, true, false, &[]));
        assert!(app_restart_blocked(true, true, true, &[]));
        assert!(app_restart_blocked(
            false,
            false,
            false,
            std::slice::from_ref(&prompt)
        ));
        assert!(!app_restart_blocked(
            true,
            true,
            false,
            std::slice::from_ref(&prompt)
        ));
        prompt.delivery = OutboxDelivery::Sending;
        assert!(app_restart_blocked(true, true, false, &[prompt]));
    }

    #[test]
    fn opened_chat_can_disconnect_redial_and_return_to_ready() {
        assert_eq!(Boot::Ready.transition(Boot::Offline), Ok(Boot::Offline));
        assert_eq!(
            Boot::Offline.transition(Boot::Reconnecting),
            Ok(Boot::Reconnecting)
        );
        assert_eq!(Boot::Reconnecting.transition(Boot::Ready), Ok(Boot::Ready));
        assert!(Boot::Offline.transition(Boot::Ready).is_err());
    }

    #[test]
    fn reconnect_backoff_spreads_peers_after_a_shared_outage() {
        assert_eq!(reconnect_delay(0, 0), Duration::from_millis(350));
        assert!(reconnect_delay(0, 255) > reconnect_delay(0, 0));
        assert!(reconnect_delay(1, 0) > reconnect_delay(0, 255));
        assert_eq!(reconnect_delay(255, 255), reconnect_delay(5, 255));
        assert!(reconnect_delay(255, 255) < Duration::from_secs(17));
    }

    #[test]
    fn boot_checks_every_source_and_target() {
        use Boot::*;
        let dialog_targets = [Connecting, Reconnecting, Offline];
        let all = [Connecting, Reconnecting, Offline, Setup, Ready, Welcome];
        for (source, extra_targets) in [
            (Connecting, &[Setup, Welcome, Ready][..]),
            (Reconnecting, &[Setup, Welcome, Ready][..]),
            (Welcome, &[Ready][..]),
            (Ready, &[][..]),
            (Offline, &[][..]),
            (Setup, &[][..]),
        ] {
            for target in all {
                let result = source.transition(target);
                if dialog_targets.contains(&target) || extra_targets.contains(&target) {
                    assert_eq!(result, Ok(target));
                } else {
                    assert!(
                        result
                            .unwrap_err()
                            .contains("Invalid workspace boot transition")
                    );
                }
            }
        }
    }

    #[test]
    fn overlay_actions_preserve_exclusive_sidebar_and_overlay_presentations() {
        use OverlayAction::*;
        use OverlaySurface::*;
        for source in [Hidden, SidebarSheet, Overlay("history")] {
            assert_eq!(source.transition(Show("palette")), Ok(Overlay("palette")));
            assert_eq!(source.transition(Reset), Ok(Hidden));
            let toggled = if source == SidebarSheet {
                Hidden
            } else {
                SidebarSheet
            };
            assert_eq!(source.transition(ToggleSidebarSheet), Ok(toggled));
            assert_eq!(
                source.transition(DismissOverlay).ok(),
                source.overlay().map(|_| Hidden)
            );
            assert_eq!(
                source.transition(DismissSidebarSheet).ok(),
                (source == SidebarSheet).then_some(Hidden)
            );
        }
    }

    fn submission(index: usize) -> Submission {
        let sent = Sent {
            voice_input: None,
            voice_generation: None,
            text: "synthetic".into(),
            sequence: 42,
        };
        match index {
            0 => Submission::Idle,
            1 => Submission::AwaitingReceipt(sent),
            2 => Submission::CompletedBeforeReceipt(sent),
            3 => Submission::Recovery(Recovery {
                text: sent.text,
                uncertain: true,
            }),
            _ => unreachable!(),
        }
    }

    #[test]
    fn dismissing_a_layer_restores_its_background_overlay() {
        use OverlayAction::*;
        use OverlaySurface::*;
        let page = Overlay("settings");
        let approval = page
            .transition(ShowOver {
                overlay: "approval",
                background: "settings",
            })
            .unwrap();
        assert_eq!(approval.overlay(), Some("approval"));
        assert_eq!(approval.background(), Some("settings"));
        assert_eq!(approval.transition(DismissOverlay), Ok(page));
        assert_eq!(approval.transition(Reset), Ok(Hidden));
    }

    #[test]
    fn composer_preserves_previous_payload_on_settlement_or_transport_loss() {
        for (source, targets) in [&[1, 3][..], &[0, 2, 3], &[0, 3], &[0]]
            .into_iter()
            .enumerate()
        {
            for target in 0..4 {
                let mut current = submission(source);
                let result = current.transition(submission(target));
                if targets.contains(&target) {
                    assert_eq!(result, Ok(submission(source)));
                    assert_eq!(current, submission(target));
                } else {
                    assert_eq!(result, Err("Invalid composer submission transition"));
                    assert_eq!(current, submission(source));
                }
            }
        }
    }
}

/// Navigation may consume only a single empty placeholder, never user work.
/// `history_empty` requires a hydrated empty snapshot for stored sessions.
pub struct EmptyNavigationTab<'a> {
    pub draft: &'a str,
    pub messages: usize,
    pub history_empty: bool,
    pub attachments: bool,
    pub submission: &'a Submission,
    pub outbox: bool,
    pub running: bool,
    pub loading: bool,
    pub other_work: bool,
}

impl EmptyNavigationTab<'_> {
    pub fn replaceable(&self, tabs: usize) -> bool {
        tabs == 1
            && self.draft.is_empty()
            && self.messages == 0
            && self.history_empty
            && !self.attachments
            && matches!(self.submission, Submission::Idle)
            && !self.outbox
            && !self.running
            && !self.loading
            && !self.other_work
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    fn empty() -> EmptyNavigationTab<'static> {
        EmptyNavigationTab {
            draft: "",
            messages: 0,
            history_empty: true,
            attachments: false,
            submission: &Submission::Idle,
            outbox: false,
            running: false,
            loading: false,
            other_work: false,
        }
    }

    #[test]
    fn replaces_only_the_sole_empty_tab() {
        assert!(empty().replaceable(1));
        for tabs in [0, 2, 3, 16] {
            assert!(!empty().replaceable(tabs));
        }
        for draft in ["unfinished", " ", "\n\t"] {
            assert!(!EmptyNavigationTab { draft, ..empty() }.replaceable(1));
        }
        assert!(
            !EmptyNavigationTab {
                messages: 1,
                ..empty()
            }
            .replaceable(1)
        );
    }

    #[test]
    fn preserves_unknown_history_and_each_work_guard_independently() {
        let protected = [
            EmptyNavigationTab {
                history_empty: false,
                ..empty()
            },
            EmptyNavigationTab {
                attachments: true,
                ..empty()
            },
            EmptyNavigationTab {
                outbox: true,
                ..empty()
            },
            EmptyNavigationTab {
                running: true,
                ..empty()
            },
            EmptyNavigationTab {
                loading: true,
                ..empty()
            },
            EmptyNavigationTab {
                other_work: true,
                ..empty()
            },
        ];
        for state in protected {
            assert!(!state.replaceable(1));
        }
        let sent = Sent {
            text: String::new(),
            sequence: 1,
            voice_input: None,
            voice_generation: None,
        };
        for submission in [
            Submission::AwaitingReceipt(sent.clone()),
            Submission::CompletedBeforeReceipt(sent),
            Submission::Recovery(Recovery {
                text: String::new(),
                uncertain: true,
            }),
        ] {
            assert!(
                !EmptyNavigationTab {
                    submission: &submission,
                    ..empty()
                }
                .replaceable(1)
            );
        }
    }
}
