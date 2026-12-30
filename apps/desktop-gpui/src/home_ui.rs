use super::{Tile, Workspace};
use crate::{probe, theme::Palette, ui::button};
use gpui::{prelude::*, *};

impl Workspace {
    pub(crate) fn home_sidebar(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.home_enabled() {
            return None;
        }
        let current = self.is_home(self.tile()) && !self.tile().showing_conclave();
        let main = button("noah-home", "", palette)
            .group("home-launcher")
            .rounded(px(8.))
            .active(move |style| style.bg(palette.ink.opacity(0.15)))
            .relative()
            .w_full()
            .h(px(32.))
            .px(px(10.))
            .when(current, |entry| entry.bg(palette.selected))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(20.))
                    .child(crate::agent_avatar_ui::home_mark(
                        self.home_name(),
                        20.,
                        palette.ink,
                    ))
                    .children(probe::region(&self.probe, "home-row-icon", None)),
            )
            .child(
                div()
                    .relative()
                    .ml(px(10.))
                    .children(self.probe.clone().map(|probe| {
                        let label = self.home_name().to_owned();
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, _, _| {
                                probe.record(
                                    "home-row-label".into(),
                                    bounds,
                                    None,
                                    Some(serde_json::json!({"label": label})),
                                )
                            },
                        )
                        .absolute()
                        .inset_0()
                    }))
                    .min_w_0()
                    .line_clamp(1)
                    .child(self.home_name().to_owned()),
            )
            .children(probe::region(&self.probe, "noah-home", None))
            .on_click(cx.listener(|app, _, window, cx| app.open_home(window, cx)));
        Some(if self.conclave_supported() {
            crate::ui::column()
                .w_full()
                .child(main)
                .child(self.conclave_sidebar(palette, cx))
                .into_any_element()
        } else {
            main.into_any_element()
        })
    }

    pub(crate) fn linked_to_home(&self, tile: &Tile) -> bool {
        let linked = self
            .home
            .saved
            .threads
            .iter()
            .any(|thread| thread.matches(tile.key, tile.stored.as_deref()))
            || tile
                .stored
                .as_ref()
                .is_some_and(|id| self.home.saved.previous.as_ref() == Some(id));
        self.home_enabled() && linked
    }
}
