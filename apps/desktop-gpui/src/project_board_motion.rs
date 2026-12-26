//! Board cards in motion, drawn: each card sits in a [`CardSlot`] that asks the board's
//! [`CardMotion`] where to draw it as it is laid out, so a card that changed lanes is drawn
//! where it was on the frame it moves and glides from there (no frame pops). A card crossing
//! lanes is lifted over the lanes (the column it left would clip it) and clipped to them.
//!
//! Also the board's drags onto a chat composer: a card held over a composer the board shows
//! (the Project Manager's conversation, an open thread) drops a reference to it there.
use super::Workspace;
use crate::{probe, theme::Palette, ui::row};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::card_motion::{self, CardMotion};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

fn to_point(point: Point<Pixels>) -> card_motion::Point {
    card_motion::Point::new(f32::from(point.x), f32::from(point.y))
}

fn to_rect(bounds: Bounds<Pixels>) -> card_motion::Rect {
    card_motion::Rect {
        origin: to_point(bounds.origin),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}

/// Clips its child to `mask` when one is set: a lifted card is drawn over the board's lanes.
struct Lift {
    mask: Rc<Cell<Option<Bounds<Pixels>>>>,
    child: AnyElement,
}

impl IntoElement for Lift {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Lift {
    type RequestLayoutState = ();
    type PrepaintState = Option<ContentMask<Pixels>>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let mask = self.mask.get().map(|bounds| ContentMask { bounds });
        window.with_content_mask(mask.clone(), |window| {
            self.child.prepaint(window, cx);
        });
        mask
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        mask: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(mask.clone(), |window| self.child.paint(window, cx));
    }
}

/// One card's place on the board: laid out where the card belongs, drawn where its motion is.
pub(super) struct CardSlot {
    id: String,
    motion: Rc<RefCell<CardMotion>>,
    lanes: Option<Bounds<Pixels>>,
    lift: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The card, inside a [`Lift`] sharing `lift`.
    child: Option<AnyElement>,
}

impl IntoElement for CardSlot {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for CardSlot {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = self.child.as_mut().expect("laid out once");
        (child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let placed = self
            .motion
            .borrow_mut()
            .place(&self.id, to_rect(bounds), Instant::now());
        if placed.moving {
            window.request_animation_frame();
        }
        let offset = point(px(placed.offset.x), px(placed.offset.y));
        let mut child = self.child.take().expect("prepainted once");
        if placed.lifted {
            // Painted after the board, over the lanes, at the travelling position.
            self.lift.set(self.lanes);
            let at = window.element_offset() + offset;
            window.defer_draw(child, at, 0);
        } else {
            self.lift.set(None);
            window.with_element_offset(offset, |window| {
                child.prepaint(window, cx);
            });
            self.child = Some(child);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

impl Workspace {
    /// The card, in its slot: travelling, rising in, or still.
    pub(super) fn card_slot(&self, id: &str, card: AnyElement, palette: Palette) -> AnyElement {
        let motion = self.boards.card_motion.clone();
        let presence = motion.borrow().presence(id, Instant::now());
        let flying = motion.borrow().flying(id);
        let lift = Rc::new(Cell::new(None));
        let card = div()
            .w_full()
            .flex_none()
            .rounded(px(8.))
            .when_some(presence, |slot, presence| slot.opacity(presence))
            // Picked up while it travels between lanes.
            .when(flying, |slot| {
                slot.shadow(vec![BoxShadow {
                    color: black().opacity(if palette.dark { 0.32 } else { 0.12 }),
                    offset: point(px(0.), px(6.)),
                    blur_radius: px(14.),
                    spread_radius: px(0.),
                }])
            })
            .child(card);
        CardSlot {
            id: id.to_owned(),
            motion,
            lanes: self.boards.lanes_clip.get(),
            lift: lift.clone(),
            child: Some(
                Lift {
                    mask: lift,
                    child: card.into_any_element(),
                }
                .into_any_element(),
            ),
        }
        .into_any_element()
    }

    /// A sidebar row or heading in its slot: it glides when the chats regroup, and a new one
    /// fades in, so nothing jumps.
    pub(crate) fn moving_row(&self, id: &str, row: AnyElement) -> AnyElement {
        let motion = self.shell.row_motion.clone();
        let presence = motion.borrow().presence(id, Instant::now());
        CardSlot {
            id: id.to_owned(),
            motion,
            lanes: None,
            lift: Rc::default(),
            child: Some(
                div()
                    .w_full()
                    .flex_none()
                    .when_some(presence, |slot, presence| slot.opacity(presence))
                    .child(row)
                    .into_any_element(),
            ),
        }
        .into_any_element()
    }

    /// Before the sidebar's rows are laid out: tell their motion what they are now.
    pub(crate) fn observe_row_motion(
        &self,
        rows: impl Iterator<Item = (String, &'static str, String)>,
    ) {
        self.shell.rows_drawn.set(true);
        let mut motion = self.shell.row_motion.borrow_mut();
        motion.hold(
            self.probe
                .as_ref()
                .and_then(|probe| probe.hold_board_card_motion()),
        );
        motion.observe(
            None,
            rows.collect(),
            !crate::shell_widgets::reduced_motion(),
            Instant::now(),
        );
    }

    /// Once per frame: whether sidebar rows are still moving. Rows that were not drawn last frame
    /// (a closed sidebar, a search) have no place to glide from and start over.
    pub(crate) fn advance_row_motion(&mut self, window: &mut Window) -> bool {
        if !self.shell.rows_drawn.take() {
            self.shell.row_motion.take();
            return false;
        }
        let moving = self.shell.row_motion.borrow().moving();
        if moving {
            window.request_animation_frame();
        }
        moving
    }

    /// Before the board is laid out: tell its motion what the cards are now.
    pub(super) fn observe_card_motion(&mut self) {
        let lanes = self
            .boards
            .column_bounds
            .borrow()
            .iter()
            .map(|(_, bounds)| *bounds)
            .reduce(|all, bounds| all.union(&bounds))
            // Lanes scrolled out of the board are not a place to draw.
            .map(|lanes| {
                let board = self.boards.scroll.bounds();
                if board.size.width > px(0.) {
                    lanes.intersect(&board)
                } else {
                    lanes
                }
            });
        self.boards.lanes_clip.set(lanes);
        let (project, cards) = match self.boards.current() {
            Some((project, board)) => (
                Some(project.to_owned()),
                board
                    .views(project)
                    .into_iter()
                    .map(|view| (view.card.id.clone(), view.status.id(), view.title))
                    .collect(),
            ),
            None => (None, Vec::new()),
        };
        let hold = self
            .probe
            .as_ref()
            .and_then(|probe| probe.hold_board_card_motion());
        let mut motion = self.boards.card_motion.borrow_mut();
        motion.hold(hold);
        motion.observe(
            project.as_deref(),
            cards,
            !crate::shell_widgets::reduced_motion(),
            Instant::now(),
        );
    }

    /// Cards that just left the board, fading where they were (drawn at the window's root).
    pub(crate) fn board_leaving(&self, palette: Palette) -> Vec<AnyElement> {
        let motion = self.boards.card_motion.borrow();
        let now = Instant::now();
        let lanes = Rc::new(Cell::new(self.boards.lanes_clip.get()));
        motion
            .leaving()
            .iter()
            .map(|leaving| {
                let presence = motion.leaving_presence(leaving, now);
                let sink = card_motion::RISE * (1. - presence);
                anchored()
                    .position(point(
                        px(leaving.rect.origin.x),
                        px(leaving.rect.origin.y + sink),
                    ))
                    .child(Lift {
                        mask: lanes.clone(),
                        child: div()
                            .w(px(leaving.rect.width))
                            .h(px(leaving.rect.height))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(super::board_ui::card_fill(palette))
                            .opacity(presence)
                            .children(probe::region(
                                &self.probe,
                                format!("board-card-leaving:{}", leaving.id),
                                None,
                            ))
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(14.))
                                    .line_height(crate::theme::scaled(20.))
                                    .line_clamp(2)
                                    .text_color(palette.ink)
                                    .child(leaving.title.clone()),
                            )
                            .into_any_element(),
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// The composer a board drag can drop on under `position`: one the board itself shows.
    pub(super) fn composer_at(&self, position: Point<Pixels>) -> Option<u64> {
        let shown = [
            self.boards.pm.shown.filter(|_| self.manager_view()),
            self.boards.shown.filter(|_| self.boards.panel.is_some()),
        ];
        self.boards
            .composer_bounds
            .borrow()
            .iter()
            .rev()
            .find(|(key, bounds)| shown.contains(&Some(*key)) && bounds.contains(&position))
            .map(|(key, _)| *key)
    }

    /// The composer `key` is the held card's drop target.
    pub(crate) fn board_drop_over(&self, key: u64) -> bool {
        self.boards
            .drag
            .as_ref()
            .is_some_and(|drag| drag.composer == Some(key))
    }

    /// Records a composer's bounds as it paints, for board drags.
    pub(crate) fn composer_drop_region(&self, key: u64) -> Canvas<()> {
        let store = self.boards.composer_bounds.clone();
        canvas(
            move |bounds, _, _| store.borrow_mut().push((key, bounds)),
            |_, _, _, _| {},
        )
    }

    /// What a card dropped on a composer says: its thread, or the card itself.
    pub(super) fn card_reference(&self, id: &str) -> Option<String> {
        let (project, board) = self.boards.current()?;
        let view = board.view(project, id)?;
        // Not on the gateway yet: nothing could act on its id.
        if view.local {
            return None;
        }
        match view.card.session_id.as_deref() {
            Some(session) => {
                hermes_desktop_gpui::session_ref::token(self.profile_name.as_deref(), session)
            }
            None => hermes_desktop_gpui::card_ref::token(&view.card.id),
        }
    }

    /// A card dropped on a composer becomes a named reference chip.
    pub(super) fn drop_card_reference(
        &mut self,
        key: u64,
        card: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(reference) = self.card_reference(card) else {
            return;
        };
        let Some(draft) = self.tile_ref(key).map(|tile| tile.draft.clone()) else {
            return;
        };
        let Some(name) = self.boards.current().and_then(|(project, board)| {
            board
                .view(project, card)
                .map(|view| view.card.title.clone())
        }) else {
            return;
        };
        self.attach_reference(key, name, reference, cx);
        draft.update(cx, |draft, _| draft.focus_after_drop(window));
    }

    /// The held card over a composer: the chip it will become.
    pub(super) fn board_ghost_chip(&self, title: String, palette: Palette) -> Div {
        row()
            .gap(px(6.))
            .h(px(28.))
            .max_w(px(280.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.brand_ink.opacity(0.5))
            .shadow_md()
            .text_size(crate::theme::scaled(12.5))
            .children(probe::region(&self.probe, "board-ghost-chip", None))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.brand_ink)
                    .child("@"),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.ink)
                    .child(title),
            )
    }
}
