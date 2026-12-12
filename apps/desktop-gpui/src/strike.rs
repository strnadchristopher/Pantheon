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
        let charged = self.progress();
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
        let accent = p.brand_ink;
        let tint = |l: f32, a: f32| Hsla {
            l,
            a,
            s: if accent.s < 0.08 { 0. } else { accent.s },
            ..accent
        };
        let light = tint(if p.dark { 0.74 } else { 0.38 }, 1.);
        // Keep type on whole logical pixels. Even a keyboard admission
        // gets a short return through the same one-pixel travel.
        let drop = if motion && (pressed || age < 0.105) {
            1.
        } else {
            0.
        };
        let length = if pressed { 24. } else { 46. + 20. * charged };
        let strength = if !active {
            1. - ease(age * 2.5)
        } else if pressed {
            0.6
        } else {
            0.85 + 0.15 * charged
        };
        let ink = if active { p.ink } else { p.muted.opacity(0.72) };
        let face = row()
            .absolute()
            .left_0()
            .right_0()
            .top(px(drop))
            .h(px(31.))
            .rounded(px(10.))
            .border_1()
            .border_color(if active {
                light.opacity(0.32 + 0.22 * charged)
            } else {
                p.ink.opacity(0.07)
            })
            .bg(p.ink.opacity(0.035))
            .when(active, |d| {
                d.bg(linear_gradient(
                    180.,
                    linear_color_stop(tint(if p.dark { 0.14 } else { 0.96 }, 0.98), 0.),
                    linear_color_stop(
                        tint(
                            if p.dark {
                                0.20 + 0.02 * charged
                            } else {
                                0.84 - 0.02 * charged
                            },
                            0.98,
                        ),
                        1.,
                    ),
                ))
            })
            .justify_center()
            .gap(px(10.))
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .child(if f.steer { "Steer" } else { "Send" })
            .child(crate::icons::icon("enter", ink, 14.))
            .when(active || (releasing && strength > 0.), |face| {
                face.children(
                    [(9., 0.08), (5., 0.16), (2., 0.34), (1., 1.)]
                        .into_iter()
                        .map(|(height, a)| {
                            div()
                                .absolute()
                                .right(px(16.))
                                .bottom(px(1. - height * 0.5))
                                .w(px(length))
                                .h(px(height))
                                .rounded_full()
                                .bg(linear_gradient(
                                    90.,
                                    linear_color_stop(light.opacity(0.), 0.),
                                    linear_color_stop(light.opacity(a * strength), 1.),
                                ))
                        }),
                )
            });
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
