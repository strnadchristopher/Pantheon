//! A per-tile view so gathering light and the outgoing stroke invalidate
//! only this key. Admission is owned by Workspace, never by animation.
use crate::{shell_widgets::reduced_motion, theme::Palette, ui::row, workspace::Tile};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::sidebar_motion::ease_out;
use std::{cell::Cell, rc::Rc, time::Instant};

struct Face {
    palette: Palette,
    disabled: bool,
    steer: bool,
    accepted: Option<Instant>,
    focus: FocusHandle,
    width: Rc<Cell<Pixels>>,
    inset: f32,
    probe: Option<crate::probe::Probe>,
}
#[derive(Default)]
pub(crate) struct Strike {
    face: Option<Face>,
    pub(super) hover: bool,
    pub(super) pressed: bool,
    gather: bool,
    changed: Option<Instant>,
    from: f32,
}

impl Strike {
    pub(super) fn configure(
        &mut self,
        t: &Tile,
        palette: Palette,
        disabled: bool,
        inset: f32,
        probe: Option<crate::probe::Probe>,
    ) {
        if disabled {
            self.pressed = false
        }
        self.face = Some(Face {
            palette,
            disabled,
            steer: t.running,
            accepted: t.send_accepted,
            focus: t.send_focus.clone(),
            width: t.composer_width.clone(),
            inset,
            probe,
        });
    }
    fn progress(&self) -> f32 {
        let end = if self.gather { 1. } else { 0. };
        self.changed.map_or(end, |at| {
            self.from + (end - self.from) * ease_out(at.elapsed().as_secs_f32() / 0.11)
        })
    }
}

impl Render for Strike {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let f = self.face.as_ref().expect("configured before layout");

        let active = !f.disabled;
        let gather = active && (self.hover || f.focus.is_focused(w));
        let motion = !reduced_motion();
        if gather != self.gather {
            self.from = self.progress();
            self.changed = motion.then(Instant::now);
            self.gather = gather;
        }
        let charged = if active { self.progress() } else { 0. };
        let pressed = self.pressed && active;
        let held = f.accepted.and_then(|_| f.probe.as_ref()?.release_frame());
        let age = held.unwrap_or_else(|| {
            f.accepted
                .map_or(1., |at| at.elapsed().as_secs_f32() / 0.40)
        });
        let releasing = motion && age < 1.;
        if (releasing && held.is_none())
            || (motion
                && self
                    .changed
                    .is_some_and(|at| at.elapsed().as_secs_f32() < 0.11))
        {
            w.request_animation_frame();
        }
        let palette = f.palette;
        let light = palette.brand_ink;
        let pulse = if releasing { (1. - age).powi(2) } else { 0. };
        let power = if pressed {
            0.
        } else {
            charged * 0.24 + pulse * 0.46
        };
        let ink = if active {
            // Glass clears canvas; use opaque ink against the inverted face.
            rgb(if palette.ink.l > 0.5 {
                0x10101c
            } else {
                0xffffff
            })
            .into()
        } else {
            palette.muted
        };
        let fill = if active {
            palette.ink
        } else {
            palette.ink.opacity(0.07)
        };
        // Keep the hit target stationary. Only the surface seats and the arrow lifts.
        let inset = if pressed { 1. } else { 0. };
        let lift = if releasing {
            16. * ease_out(age * 1.8)
        } else if motion && !pressed {
            charged
        } else {
            0.
        };
        let face = row()
            .absolute()
            .left(px(inset))
            .right(px(inset))
            .top(px(inset * 2.))
            .h(px(32. - inset * 2.))
            .rounded(px(9.))
            .bg(fill)
            .when(power > 0., |key| {
                key.shadow(vec![BoxShadow {
                    color: light.opacity(power),
                    offset: point(px(0.), px(2.)),
                    blur_radius: px(14.),
                    spread_radius: px(-1.),
                }])
            })
            .when(active && f.focus.is_focused(w), |key| {
                key.border_2().border_color(light)
            })
            .justify_center()
            .gap(px(6.))
            .text_size(crate::theme::scaled(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(if f.steer { "Steer" } else { "Send" })
            .child(
                div()
                    .relative()
                    .size(px(16.))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top(px(-lift))
                            .child(crate::icons::icon("arrow-up", ink, 16.)),
                    )
                    .when(releasing, |slot| {
                        slot.child(
                            div()
                                .absolute()
                                .top(px(16. - lift))
                                .child(crate::icons::icon("arrow-up", ink, 16.)),
                        )
                    }),
            );
        div()
            .relative()
            .size_full()
            .child(face)
            .when(releasing, |bed| {
                let travel = (f32::from(f.width.get()) - 2. * f.inset - 22.).max(0.);
                let x = travel * ease_out(age);
                let tail = x.min(148.);
                let fade = (1. - age * age).max(0.);
                bed.child(
                    div()
                        .absolute()
                        .right(px(20. + x - tail))
                        .bottom(px(-11.))
                        .w(px(tail))
                        .h(px(2.))
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(light.opacity(0.92 * fade), 0.),
                            linear_color_stop(light.opacity(0.), 1.),
                        )),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(19. + x))
                        .bottom(px(-12.))
                        .size(px(4.))
                        .rounded_full()
                        .bg(light.opacity(fade)),
                )
            })
    }
}
#[cfg(test)]
mod tests {
    use super::ease_out;

    #[test]
    fn release_eases_out_then_stops() {
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(0.5), 0.875);
        assert_eq!(ease_out(1.1), 1.);
    }
}
