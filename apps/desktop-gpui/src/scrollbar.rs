//! The one scrollbar. It wraps a scroller, adds nothing to its layout, and paints a thumb over its
//! trailing edge: quiet at rest, clearer while the pointer is near, the wheel turns or it is held.
//!
//! A scrolling `div` ends its chain with `.scrollbar(palette)`, or `.scrollbar_on(&handle, palette)`
//! when its owner keeps the `ScrollHandle`. Everything else uses [`Scrollbar::list`],
//! [`Scrollbar::uniform`] or [`Scrollbar::around`].
use crate::{probe::Probe, theme::Palette};
use gpui::{prelude::*, *};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// The strip that takes the pointer. Wider than the thumb, so the thumb is easy to grab.
const STRIP: f32 = 10.;
const THUMB: f32 = 4.;
const THUMB_NEAR: f32 = 6.;
/// Clear space outside the thumb. A divider beside a scroller reaches no further in than this.
pub(crate) const EDGE_GAP: f32 = 2.;
const END_GAP: f32 = 3.;
const THUMB_MIN: f32 = 28.;
/// How much of the view a press on the track moves, so a line or two carries over.
const PAGE: f32 = 0.9;
/// How long the thumb stays clear after the wheel stops.
const AWAKE: Duration = Duration::from_millis(900);

/// The thumb's own colour, and the one it takes while held.
#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub ink: Hsla,
    pub held: Hsla,
}

impl From<Palette> for Colors {
    fn from(palette: Palette) -> Self {
        Self {
            ink: palette.ink,
            held: palette.brand_ink,
        }
    }
}

/// Set only by the isolated observation fixture, so journeys can read every thumb.
pub(crate) struct Observer(pub Probe);
impl Global for Observer {}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Metrics {
    pub viewport: f32,
    pub content: f32,
    pub offset: f32,
    /// Rows in the scroller, when it has them. A change while the thumb is held means history
    /// arrived, and the thumb takes a new hold instead of dragging the reader along.
    pub rows: usize,
}

impl Metrics {
    fn range(self) -> f32 {
        self.content - self.viewport
    }
    fn scrolls(self) -> bool {
        self.viewport > 0. && self.range() > 1.
    }
    fn fraction(self) -> f32 {
        (self.offset / self.range()).clamp(0., 1.)
    }
}

/// Something a thumb can read and move.
pub(crate) trait Scroller {
    fn metrics(&self, cx: &App) -> Metrics;
    fn scroll_to(&self, offset: f32, cx: &mut App);
}

struct Handle(ScrollHandle, Axis);
impl Scroller for Handle {
    fn metrics(&self, _: &App) -> Metrics {
        let viewport = f32::from(self.0.bounds().size.along(self.1));
        Metrics {
            viewport,
            content: viewport + f32::from(self.0.max_offset().along(self.1)),
            offset: -f32::from(self.0.offset().along(self.1)),
            rows: 0,
        }
    }
    fn scroll_to(&self, offset: f32, _: &mut App) {
        let now = self.0.offset();
        self.0.set_offset(match self.1 {
            Axis::Vertical => point(now.x, px(-offset)),
            Axis::Horizontal => point(px(-offset), now.y),
        });
    }
}

impl Scroller for ListState {
    fn metrics(&self, _: &App) -> Metrics {
        let viewport = f32::from(self.viewport_bounds().size.height);
        let rows = self.item_count();
        if rows == 0 || viewport <= 0. {
            return Metrics::default();
        }
        let top = self.logical_scroll_top();
        let spans = Spans::read(self);
        let content = spans.height();
        Metrics {
            viewport,
            content,
            offset: if top.item_ix >= rows {
                content - viewport
            } else {
                spans.top_of(self, top)
            },
            rows,
        }
    }
    fn scroll_to(&self, offset: f32, _: &mut App) {
        let spans = Spans::read(self);
        let viewport = f32::from(self.viewport_bounds().size.height);
        if offset >= spans.height() - viewport - 0.5 {
            return follow_tail(self);
        }
        if offset < 0.5 {
            return ListState::scroll_to(self, ListOffset::default());
        }
        match spans.at(offset) {
            Place::Pixels(y) => self.set_offset_from_scrollbar(point(px(0.), px(-y))),
            Place::Row(item_ix) => ListState::scroll_to(
                self,
                ListOffset {
                    item_ix,
                    offset_in_item: px(0.),
                },
            ),
        }
    }
}

/// Past the end of a bottom-aligned list, GPUI goes back to following the tail.
fn follow_tail(list: &ListState) {
    ListState::scroll_to(
        list,
        ListOffset {
            item_ix: list.item_count(),
            offset_in_item: px(0.),
        },
    );
    list.set_offset_from_scrollbar(point(px(0.), px(-1.0e9)));
}

/// A run of rows that are all measured, or all not. GPUI gives a row it has not laid out no height,
/// so a long chat opened at its tail reports only the last screenful. Counting the missing rows at
/// the average height keeps the thumb honest and lets a drag reach history nobody has seen yet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    rows: (usize, usize),
    measured: bool,
    /// Measured pixels above the run, and in it.
    above: f32,
    height: f32,
}

struct Spans {
    runs: Vec<Span>,
    row: f32,
}

#[derive(Debug, PartialEq)]
enum Place {
    /// An offset in measured pixels.
    Pixels(f32),
    Row(usize),
}

/// Shorter runs without height are rows that draw nothing, not rows still to be measured.
const MIN_GAP: usize = 4;
const SAMPLES: usize = 64;

impl Spans {
    /// The list only tells the pixels above its scroll top, so ask with the top moved, then put it
    /// back. Each question is a tree lookup and nothing is laid out.
    fn read(list: &ListState) -> Self {
        let rows = list.item_count();
        let top = list.logical_scroll_top();
        let spans = Self::new(rows, |item_ix| {
            ListState::scroll_to(
                list,
                ListOffset {
                    item_ix,
                    offset_in_item: px(0.),
                },
            );
            -f32::from(list.scroll_px_offset_for_scrollbar().y)
        });
        if top.item_ix >= rows {
            follow_tail(list);
        } else {
            ListState::scroll_to(list, top);
        }
        spans
    }

    /// `above(ix)` is the measured height before row `ix`; it never decreases.
    fn new(rows: usize, above: impl Fn(usize) -> f32) -> Self {
        // The first index in `low..=high` that passes, given that `high` does.
        let first = |mut low: usize, mut high: usize, pass: &dyn Fn(usize) -> bool| {
            while low < high {
                let middle = low + (high - low) / 2;
                if pass(middle) {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            low
        };
        let step = (rows / SAMPLES).max(1);
        let mut runs = Vec::new();
        let mut push = |from: usize, to: usize, measured: bool| {
            if from < to {
                let start = above(from);
                runs.push(Span {
                    rows: (from, to),
                    measured,
                    above: start,
                    height: above(to) - start,
                });
            }
        };
        let (mut run, mut at) = (0, 0);
        while at < rows {
            let next = (at + step).min(rows);
            let y = above(at);
            if above(next) > y {
                at = next;
                continue;
            }
            let from = first(run, at, &|ix| above(ix) >= y);
            let to = if above(rows) > y {
                first(next, rows, &|ix| above(ix) > y) - 1
            } else {
                rows
            };
            if to - from >= MIN_GAP {
                push(run, from, true);
                push(from, to, false);
                run = to;
            }
            at = to.max(next);
        }
        push(run, rows, true);
        let (count, height) = runs
            .iter()
            .filter(|run| run.measured)
            .fold((0, 0.), |(count, height), run| {
                (count + run.rows.1 - run.rows.0, height + run.height)
            });
        let row = if count > 0 { height / count as f32 } else { 0. };
        Self { runs, row }
    }

    fn run_height(&self, run: &Span) -> f32 {
        if run.measured {
            run.height
        } else {
            (run.rows.1 - run.rows.0) as f32 * self.row
        }
    }

    fn height(&self) -> f32 {
        self.runs.iter().map(|run| self.run_height(run)).sum()
    }

    fn top_of(&self, list: &ListState, top: ListOffset) -> f32 {
        // The list's own offset leaves out only the runs it has not measured.
        let measured = -f32::from(list.scroll_px_offset_for_scrollbar().y);
        measured + self.unmeasured_above(top.item_ix)
    }

    fn unmeasured_above(&self, row: usize) -> f32 {
        self.runs
            .iter()
            .filter(|run| !run.measured)
            .map(|run| (row.clamp(run.rows.0, run.rows.1) - run.rows.0) as f32 * self.row)
            .sum()
    }

    fn at(&self, offset: f32) -> Place {
        let mut top = 0.;
        for run in &self.runs {
            let height = self.run_height(run);
            if offset < top + height {
                return if run.measured {
                    Place::Pixels(run.above + offset - top)
                } else {
                    let row = ((offset - top) / self.row) as usize;
                    Place::Row((run.rows.0 + row).min(run.rows.1 - 1))
                };
            }
            top += height;
        }
        Place::Row(self.runs.last().map_or(0, |run| run.rows.1))
    }
}

/// The thumb while it is held. It follows the pointer, not the content, so rows measured on the way
/// cannot pull it out from under the hand.
#[derive(Clone, Copy, Debug)]
struct Grip {
    pointer: f32,
    fraction: f32,
    last: f32,
    length: f32,
    rows: usize,
}

impl Grip {
    fn renew(&mut self, metrics: Metrics) {
        if self.rows != metrics.rows {
            self.rows = metrics.rows;
            self.pointer = self.last;
            self.fraction = metrics.fraction();
        }
    }
    fn at(&self, track: f32) -> f32 {
        let travel = (track - self.length).max(1.);
        (self.fraction + (self.last - self.pointer) / travel).clamp(0., 1.)
    }
}

fn thumb_length(track: f32, metrics: Metrics) -> f32 {
    (track * metrics.viewport / metrics.content)
        .max(THUMB_MIN)
        .min(track)
}

#[derive(Default)]
struct Bar {
    handle: ScrollHandle,
    near: bool,
    grip: Option<Grip>,
    turned: Option<Instant>,
}

type Build = Box<dyn FnOnce(&ScrollHandle) -> AnyElement>;
type Moved = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) struct Scrollbar {
    id: ElementId,
    axis: Axis,
    colors: Colors,
    build: Option<Build>,
    /// Who scrolls. `None` is the handle this element keeps for its content.
    scroller: Option<Rc<dyn Scroller>>,
    moved: Option<Moved>,
}

impl Scrollbar {
    fn new(id: ElementId, colors: Colors, build: Build) -> Self {
        Self {
            id,
            axis: Axis::Vertical,
            colors,
            build: Some(build),
            scroller: None,
            moved: None,
        }
    }

    /// `content` draws `list`, alone or inside its own wrappers.
    pub(crate) fn list(
        id: impl Into<ElementId>,
        list: &ListState,
        palette: Palette,
        content: impl IntoElement,
    ) -> Self {
        Self::around(id, Rc::new(list.clone()), palette, content)
    }

    pub(crate) fn around(
        id: impl Into<ElementId>,
        scroller: Rc<dyn Scroller>,
        colors: impl Into<Colors>,
        content: impl IntoElement,
    ) -> Self {
        let content = content.into_any_element();
        let mut bar = Self::new(id.into(), colors.into(), Box::new(move |_| content));
        bar.scroller = Some(scroller);
        bar
    }

    /// A bar on each axis, for rows that can be wider than the view.
    pub(crate) fn uniform(
        id: &'static str,
        handle: &ScrollHandle,
        palette: Palette,
        list: UniformList,
    ) -> Self {
        let tracked = UniformListScrollHandle::new();
        tracked.0.borrow_mut().base_handle = handle.clone();
        let on = |axis| Rc::new(Handle(handle.clone(), axis));
        let mut sideways = Self::around(
            (id, 1usize),
            on(Axis::Horizontal),
            palette,
            list.track_scroll(tracked),
        );
        sideways.axis = Axis::Horizontal;
        Self::around((id, 0usize), on(Axis::Vertical), palette, sideways)
    }

    /// Runs after the thumb or the track moves the content. The wheel has its own handlers.
    pub(crate) fn on_moved(mut self, moved: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.moved = Some(Rc::new(moved));
        self
    }
}

pub(crate) trait Scrolls {
    fn scrollbar(self, palette: Palette) -> Scrollbar;
    fn scrollbar_on(self, handle: &ScrollHandle, palette: Palette) -> Scrollbar;
}

impl Scrolls for Stateful<Div> {
    fn scrollbar(mut self, palette: Palette) -> Scrollbar {
        let id = Element::id(&self).expect("a stateful div has an id");
        let sideways = self.style().overflow.x == Some(Overflow::Scroll);
        let mut bar = Scrollbar::new(
            id,
            palette.into(),
            Box::new(move |handle| self.track_scroll(handle).into_any_element()),
        );
        if sideways {
            bar.axis = Axis::Horizontal;
        }
        bar
    }

    fn scrollbar_on(self, handle: &ScrollHandle, palette: Palette) -> Scrollbar {
        let mut bar = self.scrollbar(palette);
        let own = handle.clone();
        let build = bar.build.take().expect("a new scrollbar has its content");
        bar.build = Some(Box::new(move |_| build(&own)));
        bar.scroller = Some(Rc::new(Handle(handle.clone(), bar.axis)));
        bar
    }
}

impl IntoElement for Scrollbar {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

pub(crate) struct Laid {
    content: AnyElement,
    bar: Rc<RefCell<Bar>>,
    scroller: Rc<dyn Scroller>,
}

pub(crate) struct Hits {
    all: Hitbox,
    strip: Hitbox,
}

impl Element for Scrollbar {
    type RequestLayoutState = Laid;
    type PrepaintState = Hits;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Laid) {
        let bar = window.with_element_state(
            id.expect("a scrollbar has an id"),
            |bar: Option<Rc<RefCell<Bar>>>, _| {
                let bar = bar.unwrap_or_default();
                (bar.clone(), bar)
            },
        );
        let handle = bar.borrow().handle.clone();
        let build = self.build.take().expect("a scrollbar is laid out once");
        let mut content = build(&handle);
        let layout = content.request_layout(window, cx);
        let scroller = self
            .scroller
            .take()
            .unwrap_or_else(|| Rc::new(Handle(handle, self.axis)));
        (
            layout,
            Laid {
                content,
                bar,
                scroller,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        laid: &mut Laid,
        window: &mut Window,
        cx: &mut App,
    ) -> Hits {
        laid.content.prepaint(window, cx);
        // After the content, so both are above it. Neither blocks what is below.
        let all = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let strip = match self.axis {
            Axis::Vertical => Bounds::from_corners(
                point(bounds.right() - px(STRIP), bounds.top()),
                bounds.bottom_right(),
            ),
            Axis::Horizontal => Bounds::from_corners(
                point(bounds.left(), bounds.bottom() - px(STRIP)),
                bounds.bottom_right(),
            ),
        };
        Hits {
            all,
            strip: window.insert_hitbox(strip, HitboxBehavior::Normal),
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        laid: &mut Laid,
        hits: &mut Hits,
        window: &mut Window,
        cx: &mut App,
    ) {
        laid.content.paint(window, cx);
        let metrics = laid.scroller.metrics(cx);
        if !metrics.scrolls() {
            let mut bar = laid.bar.borrow_mut();
            bar.grip = None;
            bar.near = false;
            return;
        }
        let axis = self.axis;
        let start = f32::from(bounds.origin.along(axis)) + END_GAP;
        let track = (f32::from(bounds.size.along(axis)) - 2. * END_GAP).max(1.);
        let (fraction, length, held, near, awake) = {
            let mut bar = laid.bar.borrow_mut();
            if let Some(grip) = &mut bar.grip {
                grip.renew(metrics);
            }
            let grip = bar.grip;
            (
                grip.map_or(metrics.fraction(), |grip| grip.at(track)),
                grip.map_or_else(|| thumb_length(track, metrics), |grip| grip.length),
                grip.is_some(),
                bar.near,
                bar.turned.is_some(),
            )
        };
        let top = start + (track - length) * fraction;
        let thick = if near || held { THUMB_NEAR } else { THUMB };
        let thumb = match axis {
            Axis::Vertical => Bounds::new(
                point(bounds.right() - px(EDGE_GAP + thick), px(top)),
                size(px(thick), px(length)),
            ),
            Axis::Horizontal => Bounds::new(
                point(px(top), bounds.bottom() - px(EDGE_GAP + thick)),
                size(px(length), px(thick)),
            ),
        };
        let colors = self.colors;
        let color = if held {
            colors.held.opacity(0.85)
        } else if near {
            colors.ink.opacity(0.42)
        } else if awake {
            colors.ink.opacity(0.30)
        } else {
            colors.ink.opacity(0.14)
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(thumb, color).corner_radii(px(thick / 2.)));
        });
        if let Some(Observer(probe)) = cx.try_global::<Observer>() {
            probe.record(
                format!("scrollbar/{}", self.id),
                thumb,
                None,
                Some(serde_json::json!({
                    "bounds": crate::probe::rect(bounds), "content": metrics.content,
                    "viewport": metrics.viewport, "offset": metrics.offset, "rows": metrics.rows,
                    "held": held, "near": near, "awake": awake,
                })),
            );
        }
        window.set_cursor_style(CursorStyle::Arrow, &hits.strip);
        self.listen(laid, hits, (start, track, top, length), window);
    }
}

impl Scrollbar {
    fn listen(
        &self,
        laid: &Laid,
        hits: &Hits,
        (start, track, top, length): (f32, f32, f32, f32),
        window: &mut Window,
    ) {
        let view = window.current_view();
        let axis = self.axis;
        let move_to = {
            let scroller = laid.scroller.clone();
            let moved = self.moved.clone();
            move |offset: f32, window: &mut Window, cx: &mut App| {
                scroller.scroll_to(offset, cx);
                if let Some(moved) = &moved {
                    moved(window, cx);
                }
                cx.notify(view);
            }
        };

        // Bubble, and registered after the content: this runs before any row under the strip.
        window.on_mouse_event({
            let (bar, scroller, strip) =
                (laid.bar.clone(), laid.scroller.clone(), hits.strip.clone());
            let move_to = move_to.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !strip.is_hovered(window)
                {
                    return;
                }
                cx.stop_propagation();
                // Keep the focus where it is: a scrollbar is not a place to type.
                window.prevent_default();
                let metrics = scroller.metrics(cx);
                let pointer = f32::from(event.position.along(axis));
                if pointer < top || pointer > top + length {
                    let page = metrics.viewport * PAGE;
                    let next = metrics.offset + if pointer < top { -page } else { page };
                    move_to(next.clamp(0., metrics.range().max(0.)), window, cx);
                } else {
                    bar.borrow_mut().grip = Some(Grip {
                        pointer,
                        fraction: ((top - start) / (track - length).max(1.)).clamp(0., 1.),
                        last: pointer,
                        length,
                        rows: metrics.rows,
                    });
                    cx.notify(view);
                }
            }
        });

        // Capture, so a held thumb never selects text or lights up rows.
        window.on_mouse_event({
            let (bar, scroller, strip) =
                (laid.bar.clone(), laid.scroller.clone(), hits.strip.clone());
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let near = strip.is_hovered(window);
                if std::mem::replace(&mut bar.borrow_mut().near, near) != near {
                    cx.notify(view);
                }
                let Some(mut grip) = bar.borrow().grip else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    bar.borrow_mut().grip = None;
                    cx.notify(view);
                    return;
                }
                cx.stop_propagation();
                let metrics = scroller.metrics(cx);
                grip.renew(metrics);
                grip.last = f32::from(event.position.along(axis));
                bar.borrow_mut().grip = Some(grip);
                move_to(grip.at(track) * metrics.range().max(0.), window, cx);
            }
        });

        window.on_mouse_event({
            let bar = laid.bar.clone();
            move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && bar.borrow_mut().grip.take().is_some()
                {
                    cx.stop_propagation();
                    cx.notify(view);
                }
            }
        });

        window.on_mouse_event({
            let (bar, all) = (laid.bar.clone(), hits.all.clone());
            move |_: &ScrollWheelEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !all.should_handle_scroll(window) {
                    return;
                }
                if bar.borrow_mut().turned.replace(Instant::now()).is_some() {
                    return;
                }
                cx.notify(view);
                let bar = bar.clone();
                window
                    .spawn(cx, async move |cx| {
                        loop {
                            let quiet = bar.borrow().turned.map(|at| at.elapsed());
                            match quiet.and_then(|quiet| AWAKE.checked_sub(quiet)) {
                                Some(left) if !left.is_zero() => {
                                    cx.background_executor().timer(left).await
                                }
                                _ => break,
                            }
                        }
                        bar.borrow_mut().turned = None;
                        let _ = cx.update(|_, cx| cx.notify(view));
                    })
                    .detach();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Grip, Metrics, Place, Spans, THUMB_MIN, thumb_length};
    use gpui::{ListAlignment, ListOffset, ListState, px};

    fn spans(heights: &[f32]) -> Spans {
        Spans::new(heights.len(), |ix| heights[..ix].iter().sum())
    }

    #[test]
    fn unmeasured_history_counts_at_the_average_height() {
        let mut heights = vec![0.; 300];
        heights.extend([50.; 100]);
        let spans = spans(&heights);
        assert_eq!(spans.runs.len(), 2);
        assert_eq!(spans.runs[0].rows, (0, 300));
        assert!(!spans.runs[0].measured);
        assert_eq!(spans.height(), 400. * 50.);
        assert_eq!(spans.at(150. * 50. + 1.), Place::Row(150));
        assert_eq!(spans.at(310. * 50. + 7.), Place::Pixels(10. * 50. + 7.));
    }

    #[test]
    fn a_gap_between_two_measured_ends_is_found_exactly() {
        // Home jumps a long chat to its top; the middle is still unmeasured.
        let mut heights = vec![20.; 37];
        heights.extend([0.; 900]);
        heights.extend([20.; 41]);
        let spans = spans(&heights);
        let rows: Vec<_> = spans.runs.iter().map(|run| run.rows).collect();
        assert_eq!(rows, [(0, 37), (37, 937), (937, 978)]);
        assert_eq!(spans.height(), 978. * 20.);
        assert_eq!(spans.unmeasured_above(500), 463. * 20.);
        assert_eq!(spans.at(940. * 20. + 3.), Place::Pixels(40. * 20. + 3.));
    }

    #[test]
    fn rows_that_draw_nothing_are_not_history() {
        let spans = spans(&[30., 0., 30., 0., 0., 30., 30.]);
        assert_eq!(spans.runs.len(), 1);
        assert_eq!(spans.height(), 120.);
        assert_eq!(spans.at(45.), Place::Pixels(45.));
    }

    #[test]
    fn an_unmeasured_list_shows_no_thumb() {
        let spans = spans(&[0.; 40]);
        assert_eq!(spans.height(), 0.);
        assert!(!Metrics::default().scrolls());
    }

    #[test]
    fn the_thumb_keeps_a_size_worth_grabbing() {
        let metrics = |content| Metrics {
            viewport: 400.,
            content,
            ..Metrics::default()
        };
        assert_eq!(thumb_length(400., metrics(800.)), 200.);
        assert_eq!(thumb_length(400., metrics(1.0e6)), THUMB_MIN);
        assert_eq!(thumb_length(20., metrics(1.0e6)), 20.);
    }

    #[test]
    fn a_held_thumb_takes_a_new_hold_when_history_arrives() {
        let mut metrics = Metrics {
            viewport: 100.,
            content: 1100.,
            offset: 0.,
            rows: 10,
        };
        let mut grip = Grip {
            pointer: 300.,
            fraction: 0.5,
            last: 160.,
            length: 20.,
            rows: 10,
        };
        assert_eq!(grip.at(300.), 0.);
        // Ten older rows land above: the reader is now halfway down.
        metrics.rows = 20;
        metrics.content = 2100.;
        metrics.offset = 1000.;
        grip.renew(metrics);
        assert_eq!(grip.at(300.), 0.5);
        grip.last -= 28.;
        assert!((grip.at(300.) - 0.4).abs() < 0.001);
    }

    #[test]
    fn asking_a_list_for_its_heights_leaves_its_place_alone() {
        let list = ListState::new(200, ListAlignment::Bottom, px(0.));
        for (item_ix, offset) in [(0, 0.), (120, 14.), (200, 0.)] {
            let top = ListOffset {
                item_ix,
                offset_in_item: px(offset),
            };
            ListState::scroll_to(&list, top);
            Spans::read(&list);
            let after = list.logical_scroll_top();
            assert_eq!((after.item_ix, after.offset_in_item), (item_ix, px(offset)));
            // Older rows arrive above the reader, who stays on the same row.
            list.splice(0..0, 50);
            Spans::read(&list);
            let after = list.logical_scroll_top();
            assert_eq!(
                (after.item_ix, after.offset_in_item),
                (item_ix + 50, px(offset))
            );
            list.splice(0..50, 0);
        }
    }
}
