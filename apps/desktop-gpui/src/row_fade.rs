//! Text alpha toward a row's trailing edge, so hover actions can sit over a
//! long title without a painted slab (which would show on glass). The same
//! clipped-alpha-band technique as `transcript_edge`, turned on its side.
use gpui::{prelude::*, *};

/// Pixels over which text fades from full ink to nothing.
pub(crate) const RAMP: f32 = 28.;

#[derive(Clone, Copy, Default)]
struct Edge(Option<Pixels>);
impl Global for Edge {}

/// Leaves painted inside `Scope` fade out toward `clear` px from the scope's
/// right edge (fully transparent from there on). `None` paints normally.
pub(crate) struct Scope {
    pub content: AnyElement,
    pub clear: Option<f32>,
}
impl IntoElement for Scope {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Scope {
    type RequestLayoutState = ();
    type PrepaintState = ();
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
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.content.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let previous = cx.try_global::<Edge>().copied().unwrap_or_default();
        cx.set_global(Edge(self.clear.map(|clear| bounds.right() - px(clear))));
        self.content.paint(window, cx);
        cx.set_global(previous);
    }
}

/// Alpha at `x` for a fade that reaches zero at `end`.
pub(crate) fn alpha(x: f32, end: f32) -> f32 {
    ((end - x) / RAMP).clamp(0., 1.)
}

/// A repaintable leaf (text) that honours the enclosing `Scope`.
pub(crate) struct Leaf<E>(pub E);
impl<E: Element> IntoElement for Leaf<E> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl<E: Element> Element for Leaf<E> {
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
        let Some(end) = cx.try_global::<Edge>().and_then(|edge| edge.0) else {
            return self
                .0
                .paint(id, inspector, bounds, state, prepaint, window, cx);
        };
        let mask = window.content_mask().bounds.intersect(&bounds);
        let start = end - px(RAMP);
        if mask.right() <= start {
            return self
                .0
                .paint(id, inspector, bounds, state, prepaint, window, cx);
        }
        // Full ink up to the ramp, 2px bands across it, nothing past `end`.
        let mut x = mask.left();
        while x < mask.right().min(end) {
            let next = if x < start {
                start.min(mask.right())
            } else {
                (x + px(2.)).min(end).min(mask.right())
            };
            let a = if x < start {
                1.
            } else {
                alpha(f32::from((x + next) / 2.), f32::from(end))
            };
            let clip = Bounds::new(point(x, mask.top()), size(next - x, mask.size.height));
            let inner = &mut self.0;
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                div().opacity(a).interactivity().paint(
                    None,
                    None,
                    clip,
                    None,
                    window,
                    cx,
                    |_, window, cx| inner.paint(id, inspector, bounds, state, prepaint, window, cx),
                );
            });
            x = next;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_is_full_before_the_ramp_and_gone_at_the_edge() {
        let end = 200.;
        assert_eq!(super::alpha(100., end), 1.);
        assert_eq!(super::alpha(end - super::RAMP, end), 1.);
        assert_eq!(super::alpha(end - super::RAMP / 2., end), 0.5);
        assert_eq!(super::alpha(end, end), 0.);
        assert_eq!(super::alpha(end + 10., end), 0.);
    }
}
