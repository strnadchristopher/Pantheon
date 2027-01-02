//! Paints a `drawing` block: shapes the gateway already read from the model's picture,
//! in the reader's own colours, scaled to the room there is.
use super::design;
use crate::{
    scrollbar::Scrolls,
    shell_widgets::reduced_motion,
    theme::{Palette, scaled},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Scene, Shape, Step};
use std::time::{Duration, Instant};

/// How far a drawing may grow or shrink before it stops or scrolls sideways.
const GROW: f32 = 1.15;
const SHRINK: f32 = 0.72;
/// Motion draws the eye, then rests: a redraw repaints the whole window.
pub(super) const PLAY: Duration = Duration::from_secs(8);

/// A tone's colour in the reader's theme.
pub(super) fn tone(name: &str, palette: Palette) -> Hsla {
    let hue = |light: u32, dark: u32| Hsla::from(rgb(if palette.dark { dark } else { light }));
    match name {
        "muted" => palette.muted,
        "line" => palette.ink.opacity(if palette.dark { 0.24 } else { 0.22 }),
        "panel" => design::chip_fill(palette),
        // The page itself: words on a solid colour, or a gap cut in a shape.
        "page" => hue(0xffffff, 0x17181a),
        "accent" => design::accent(palette),
        "blue" => hue(0x2563c9, 0x7db2ff),
        "teal" => hue(0x0f7c70, 0x5bd0bd),
        "green" => hue(0x0f8a5f, 0x34d399),
        "amber" => hue(0xa86500, 0xfbbf24),
        "red" => hue(0xd03b3b, 0xfb7185),
        "pink" => hue(0xb8367a, 0xf58cc0),
        "purple" => hue(0x6b4cc8, 0xb5a0fa),
        _ => palette.ink,
    }
}

/// One step of a moving picture: each repaints the whole window, so steps stay far apart.
const STEP: Duration = Duration::from_millis(50);

/// When a visual's motion last started, kept while it stays on screen.
pub(super) struct Motion {
    start: Instant,
    waiting: bool,
}
/// Seconds into the motion, or None at rest. Asks for the next step while it plays.
pub(super) fn play(id: &SharedString, window: &mut Window, cx: &mut App) -> Option<f32> {
    let motion = window.use_keyed_state(SharedString::from(format!("{id}/motion")), cx, |_, _| {
        Motion {
            start: Instant::now(),
            waiting: false,
        }
    });
    let at = motion.read(cx).start.elapsed();
    if at >= PLAY || reduced_motion() {
        return None;
    }
    if !motion.read(cx).waiting {
        let view = window.current_view();
        motion.update(cx, |m, _| m.waiting = true);
        let motion = motion.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(STEP).await;
            let _ = motion.update(cx, |m, _| m.waiting = false);
            let _ = cx.update(|cx| cx.notify(view));
        })
        .detach();
    }
    Some(at.as_secs_f32())
}
/// A pulse's strength: whole at rest, dipping and back every 1.6 s.
pub(super) fn pulse(at: Option<f32>) -> f32 {
    at.map_or(1., |t| {
        0.65 + 0.35 * (t / 1.6 * std::f32::consts::TAU).cos()
    })
}

#[derive(IntoElement)]
pub(super) struct Drawing {
    pub id: SharedString,
    pub scene: Scene,
    pub palette: Palette,
}
impl RenderOnce for Drawing {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, scene, palette } = self;
        let at = scene
            .items
            .iter()
            .any(|i| !i.anim.is_empty())
            .then(|| play(&id, window, cx))
            .flatten();
        let (w, h) = (scene.w, scene.h);
        let mut frame = div()
            .w_full()
            .min_w(scaled(w * SHRINK))
            .max_w(scaled(w * GROW));
        frame.style().aspect_ratio = Some(w / h);
        let mut scroller = div()
            .id(SharedString::from(format!("{id}/scroll")))
            .w_full()
            .overflow_x_scroll();
        // A vertical wheel over the drawing scrolls the page, never the drawing.
        scroller.style().restrict_scroll_to_axis = Some(true);
        scroller
            .child(
                frame.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            if !bounds.intersects(&window.content_mask().bounds) {
                                return;
                            }
                            let brush = Brush {
                                origin: bounds.origin,
                                scale: bounds.size.width / px(w),
                                at,
                                palette,
                            };
                            for item in &scene.items {
                                brush.paint(item, window, cx);
                            }
                        },
                    )
                    .size_full(),
                ),
            )
            .scrollbar(palette)
    }
}

struct Brush {
    origin: Point<Pixels>,
    scale: f32,
    at: Option<f32>,
    palette: Palette,
}
impl Brush {
    fn point(&self, x: f32, y: f32) -> Point<Pixels> {
        self.origin + point(px(x * self.scale), px(y * self.scale))
    }
    fn paint(&self, item: &Shape, window: &mut Window, cx: &mut App) {
        let strength = item.o.unwrap_or(1.)
            * if item.anim == "pulse" {
                pulse(self.at)
            } else {
                1.
            };
        let fill = item
            .fill
            .as_deref()
            .map(|name| tone(name, self.palette).opacity(item.fa.unwrap_or(1.) * strength));
        let stroke = item
            .stroke
            .as_deref()
            .map(|name| tone(name, self.palette).opacity(strength));
        let width = px(item.sw.unwrap_or(1.5) * self.scale);
        match item.k.as_str() {
            "rect" if item.dash.is_empty() => window.paint_quad(quad(
                Bounds::new(
                    self.point(item.x, item.y),
                    size(px(item.w * self.scale), px(item.h * self.scale)),
                ),
                px(item.r * self.scale),
                fill.unwrap_or(transparent_black()),
                if stroke.is_some() { width } else { px(0.) },
                stroke.unwrap_or(transparent_black()),
                BorderStyle::Solid,
            )),
            "rect" => self.path(item, &outline(item), fill, stroke, width, window),
            "path" => self.path(item, &item.d, fill, stroke, width, window),
            "text" => self.text(item, fill.unwrap_or(self.palette.ink), window, cx),
            _ => {}
        }
    }
    fn path(
        &self,
        item: &Shape,
        steps: &[Step],
        fill: Option<Hsla>,
        stroke: Option<Hsla>,
        width: Pixels,
        window: &mut Window,
    ) {
        if let Some(color) = fill {
            self.trace(PathBuilder::fill(), steps, color, window);
        }
        if let Some(color) = stroke {
            let mut pen = PathBuilder::stroke(width);
            if !item.dash.is_empty() {
                let shift = self
                    .at
                    .filter(|_| item.anim == "flow")
                    .map_or(0., |t| t * 22.);
                let dash: Vec<_> = shifted(&item.dash, shift)
                    .into_iter()
                    .map(|d| px(d * self.scale))
                    .collect();
                pen = pen.dash_array(&dash);
            }
            self.trace(pen, steps, color, window);
        }
    }
    fn trace(&self, mut pen: PathBuilder, steps: &[Step], color: Hsla, window: &mut Window) {
        let mut open = false;
        for step in steps {
            match step {
                Step::Point(k, x, y) if k == "M" || !open => {
                    pen.move_to(self.point(*x, *y));
                    open = true;
                }
                Step::Point(_, x, y) => pen.line_to(self.point(*x, *y)),
                Step::Curve(_, ax, ay, bx, by, x, y) if open => pen.cubic_bezier_to(
                    self.point(*x, *y),
                    self.point(*ax, *ay),
                    self.point(*bx, *by),
                ),
                Step::Close(_) if open => {
                    pen.close();
                    open = false;
                }
                _ => {}
            }
        }
        if let Ok(path) = pen.build() {
            window.paint_path(path, color);
        }
    }
    fn text(&self, item: &Shape, color: Hsla, window: &mut Window, cx: &mut App) {
        let words: SharedString = item.t.replace('\n', " ").into();
        let run = TextRun {
            len: words.len(),
            font: Font {
                weight: if item.bold {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                },
                ..font("Geist")
            },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(words, px(item.size * self.scale), &[run], None);
        let left = match item.anchor.as_str() {
            "middle" => line.width / 2.,
            "end" => line.width,
            _ => px(0.),
        };
        let at = self.point(item.x, item.y) - point(left, line.ascent);
        let _ = line.paint(at, line.ascent + line.descent, window, cx);
    }
}

/// A dash pattern moved along its line, so the dashes travel toward the line's end.
fn shifted(dash: &[f32], by: f32) -> Vec<f32> {
    let (on, off) = (dash[0], dash.get(1).copied().unwrap_or(dash[0]));
    if by == 0. || on + off <= 0. {
        return vec![on, off];
    }
    let phase = (on + off) - by % (on + off);
    if phase < on {
        vec![on - phase, off, phase, 0.]
    } else {
        vec![0., on + off - phase, on, phase - on]
    }
}

/// A rounded rectangle as a path: a quad's border can't be dashed to a pattern.
fn outline(item: &Shape) -> Vec<Step> {
    let (x, y, w, h) = (item.x, item.y, item.w, item.h);
    let r = item.r.min(w / 2.).min(h / 2.);
    // How far a curve's handles sit from the corner to follow a circle.
    let c = r * 0.4477;
    let line = |x, y| Step::Point("L".into(), x, y);
    let turn = |ax, ay, bx, by, x, y| Step::Curve("C".into(), ax, ay, bx, by, x, y);
    vec![
        Step::Point("M".into(), x + r, y),
        line(x + w - r, y),
        turn(x + w - c, y, x + w, y + c, x + w, y + r),
        line(x + w, y + h - r),
        turn(x + w, y + h - c, x + w - c, y + h, x + w - r, y + h),
        line(x + r, y + h),
        turn(x + c, y + h, x, y + h - c, x, y + h - r),
        line(x, y + r),
        turn(x, y + c, x + c, y, x + r, y),
        Step::Close(("Z".into(),)),
    ]
}

#[cfg(test)]
mod tests {
    use super::shifted;

    #[test]
    fn moving_dashes_keep_their_pattern_length() {
        for step in 0..40 {
            let dash = shifted(&[5., 3.], step as f32 * 0.7);
            let total: f32 = dash.iter().sum();
            assert!((total - 8.).abs() < 1e-3, "{dash:?}");
            assert!(dash.iter().all(|d| *d >= 0.), "{dash:?}");
        }
    }
}
