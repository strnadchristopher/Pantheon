//! A per-tile view so gathering light and the outgoing stroke invalidate
//! only this key. Admission is owned by Workspace, never by animation.
use crate::{shell_widgets::reduced_motion, theme::Palette, ui::row, workspace::Tile};
use gpui::{prelude::*, *};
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

fn ease(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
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
            self.from + (end - self.from) * ease(at.elapsed().as_secs_f32() / 0.11)
        })
    }
}

impl Render for Strike {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let f = self.face.as_ref().expect("configured before layout");
        let p = f.palette;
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
                .map_or(1., |at| at.elapsed().as_secs_f32() / 0.26)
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
        // The label sits on the brand glass whose pair Walglass validates
        // (on_brand over brand); the metal and sheen stay at the edges.
        let finish = crate::cut_metal::Finish {
            tone: if active {
                crate::cut_metal::Tone::Primary
            } else {
                crate::cut_metal::Tone::Disabled
            },
            palette: p,
            charged,
            pressed,
            focused: active && f.focus.is_focused(w),
            motion,
        };
        let ink = crate::cut_metal::ink(&finish);
        // Pressing seats the face by a pixel (always: it is feedback, not motion).
        let drop = if pressed || (motion && age < 0.105) {
            1.
        } else {
            0.
        };
        let face = row()
            .absolute()
            .left_0()
            .right_0()
            .top(px(drop))
            .h(px(31.))
            .rounded(px(8.))
            .shadow(crate::cut_metal::glow(&finish))
            .justify_center()
            .gap(px(8.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| crate::cut_metal::paint(bounds, &finish, window),
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .relative()
                    .child(if f.steer { "Steer" } else { "Send" }),
            )
            .child(
                div()
                    .relative()
                    .child(crate::icons::icon("enter", ink, 14.)),
            );
        let light = p.brand_ink;
        div()
            .relative()
            .size_full()
            .child(face)
            .when(releasing, |bed| {
                let travel = (f32::from(f.width.get()) - 2. * f.inset - 22.).max(0.);
                let x = travel * ease(age);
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
    #[test]
    fn release_moves_left_then_stops() {
        assert_eq!(super::ease(0.), 0.);
        assert_eq!(super::ease(0.5), 0.875);
        assert_eq!(super::ease(1.1), 1.);
    }
}
