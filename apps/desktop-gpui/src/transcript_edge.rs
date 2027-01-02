//! Content alpha at the scroll edge. No background is painted over glass.
use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
struct Edge(Option<Pixels>);
impl Global for Edge {}

pub(crate) fn in_transcript(cx: &App) -> bool {
    cx.try_global::<Edge>().is_some()
}

pub(super) struct Scope {
    pub content: AnyElement,
    pub list: ListState,
    /// How many older rows have joined above so far.
    pub joined: Box<dyn Fn(&App) -> usize>,
}
impl IntoElement for Scope {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Scope {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.content.request_layout(window, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.content.prepaint(window, cx);
        hitbox
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.keep_place(hitbox.id, window, cx);
        let offset = self.list.logical_scroll_top();
        let scrolled = offset.item_ix > 0 || offset.offset_in_item > px(0.);
        let previous = cx.try_global::<Edge>().copied();
        cx.set_global(Edge(scrolled.then_some(bounds.top())));
        self.content.paint(window, cx);
        if let Some(previous) = previous {
            cx.set_global(previous);
        } else {
            cx.remove_global::<Edge>();
        }
    }
}

impl Scope {
    /// GPUI's list scrolls from the place it last painted. Rows that joined above since then have no
    /// height yet, so that place now names one of them and the reader would land at the top of what
    /// is measured. Until the next paint, scroll from where the list is instead.
    fn keep_place(&mut self, hitbox: HitboxId, window: &mut Window, cx: &App) {
        let list = self.list.clone();
        let joined = std::mem::replace(&mut self.joined, Box::new(|_| 0));
        let painted = joined(cx);
        let view = window.current_view();
        window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture
                && joined(cx) != painted
                && hitbox.should_handle_scroll(window)
            {
                list.scroll_by(-event.delta.pixel_delta(px(20.)).y);
                cx.stop_propagation();
                cx.notify(view);
            }
        });
    }
}

/// The shaped text is reused. Only the first 40px is painted in clipped alpha
/// bands; the rest is a single draw. Hitboxes and selection are registered once.
pub(crate) fn paint_ink(
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
    mut paint: impl FnMut(&mut Window, &mut App),
) {
    let Some(top) = cx.try_global::<Edge>().and_then(|edge| edge.0) else {
        paint(window, cx);
        return;
    };
    let mask = window.content_mask().bounds.intersect(&bounds);
    if mask.top() >= top + px(40.) {
        paint(window, cx);
        return;
    }
    let mut y = mask.top();
    while y < mask.bottom() {
        let end = if y < top + px(40.) {
            (y + px(2.)).min(top + px(40.)).min(mask.bottom())
        } else {
            mask.bottom()
        };
        let alpha = hermes_desktop_gpui::transcript::edge_alpha(f32::from((y + end) / 2. - top));
        let clip = Bounds::new(point(mask.left(), y), size(mask.size.width, end - y));
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            // Interactivity's public paint API supplies inherited element alpha
            // to every primitive (glyphs, decorations and selection backgrounds).
            div().opacity(alpha).interactivity().paint(
                None,
                None,
                clip,
                None,
                window,
                cx,
                |_, window, cx| paint(window, cx),
            );
        });
        y = end;
    }
}

/// Code/bubble surfaces dissolve with their contents instead of leaving a slab
/// behind. The canvas has no hitbox and cannot intercept links or selection.
pub(crate) fn surface(
    background: Hsla,
    border: Hsla,
    radius: impl Into<Corners<Pixels>>,
) -> impl IntoElement {
    let radius = radius.into();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            paint_ink(bounds, window, cx, |window, _| {
                window.paint_quad(quad(
                    bounds,
                    radius,
                    background,
                    px(1.),
                    border,
                    BorderStyle::default(),
                ));
            });
        },
    )
    .absolute()
    .inset_0()
}

/// A non-text row (image, status or disclosure) uses the same alpha falloff.
/// Text leaves use paint_ink instead, so a tall paragraph never fades wholesale.
pub(crate) struct Row<E>(pub E);
impl<E: Element + Styled> IntoElement for Row<E> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl<E: Element + Styled> Element for Row<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;
    fn id(&self) -> Option<ElementId> {
        self.0.id()
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.0.source_location()
    }
    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.0.request_layout(id, inspector, window, cx)
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.0.prepaint(id, inspector, bounds, state, window, cx)
    }
    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let alpha = if let Some(top) = cx.try_global::<Edge>().and_then(|e| e.0) {
            let edge = if bounds.size.height > px(40.) {
                bounds.bottom()
            } else {
                bounds.top() + bounds.size.height / 2.
            };
            hermes_desktop_gpui::transcript::edge_alpha(f32::from(edge - top))
        } else {
            1.
        };
        self.0.style().opacity = Some(alpha);
        self.0
            .paint(id, inspector, bounds, state, prepaint, window, cx);
    }
}
