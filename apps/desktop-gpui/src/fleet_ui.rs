//! The Fleet page: each computer agents work on, whether it takes work and why, what runs there,
//! and what waits for one (`fleet.rs`).
use super::{Boot, Operation, Workspace, page_ui};
use crate::{
    icons,
    pages::Page,
    probe,
    scrollbar::Scrolls,
    theme::{Palette, scaled},
    ui::{button, column, muted, row, row_title},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    clock,
    fleet::{Control, Do, Fleet, Host, ReadFleet, Waiting},
    gateway::Reply,
    wire::thread_label,
};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(5);
/// The column of computer names beside their reasons.
const NAMES: f32 = 72.;

#[derive(Default)]
pub(crate) struct FleetPage {
    state: Fleet,
    scroll: ScrollHandle,
    /// Reads again while the page is open. It ends itself once the page is not.
    watch: Option<Task<()>>,
}

impl FleetPage {
    pub(super) fn disconnect(&mut self) {
        self.state.disconnect();
    }
}

impl Workspace {
    /// None on a gateway that cannot say anything about its computers.
    pub(crate) fn fleet_navigation(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        self.fleet_supported().then(|| {
            button("sidebar-fleet", "", palette)
                .relative()
                .h(px(32.))
                .gap(px(12.))
                .px(px(12.))
                .children(probe::region(&self.probe, "sidebar-fleet", None))
                .child(icons::icon("monitor", palette.muted, 16.))
                .child(div().flex_1().child("Fleet"))
                .when(self.visible_page() == Some(Page::Fleet), |row| {
                    row.bg(palette.selected)
                })
                .on_click(cx.listener(|app, _, window, cx| {
                    app.show(super::Overlay::Page(Page::Fleet), window, cx);
                }))
        })
    }

    /// Whether this gateway has a fleet to show at all.
    pub(crate) fn fleet_supported(&self) -> bool {
        self.fleet.state.supported()
    }

    pub(crate) fn fleet_loaded(&self) -> bool {
        self.fleet.state.loaded()
    }

    pub(super) fn open_fleet(&mut self, cx: &mut Context<Self>) {
        self.read_fleet(cx);
        self.fleet.watch = Some(cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                let open = app.update(cx, |app, cx| {
                    let open = app.visible_page() == Some(Page::Fleet);
                    if open && app.boot == Boot::Ready {
                        app.read_fleet(cx);
                    }
                    open
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Read the fleet once: for the open page, and on connecting to learn whether there is one.
    pub(super) fn read_fleet(&mut self, cx: &mut Context<Self>) {
        let Some(read) = self.fleet.state.read() else {
            return;
        };
        if !self.call(Operation::Fleet, read, cx) {
            self.fleet.state.finish_read(Err("offline".into()));
        }
        cx.notify();
    }

    pub(super) fn fleet_response(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.fleet.state.finish_read(reply.decode::<ReadFleet>());
        if !self.fleet_supported()
            && self.current_overlay() == Some(super::Overlay::Page(Page::Fleet))
        {
            self.close_overlay();
        }
        cx.notify();
    }

    fn control_fleet(&mut self, host: &str, what: Do, cx: &mut Context<Self>) {
        let Some(control) = self.fleet.state.press(host, what) else {
            return;
        };
        if !self.call(Operation::FleetControl(host.to_owned()), control, cx) {
            self.fleet.state.finish_press(host, Err("offline".into()));
        }
        cx.notify();
    }

    pub(super) fn fleet_control_response(
        &mut self,
        host: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.fleet
            .state
            .finish_press(&host, reply.decode::<Control>());
        cx.notify();
    }

    /// The chat this work belongs to, when it is one the sidebar knows.
    fn fleet_owner(&self, owner: Option<&str>) -> Option<(String, String)> {
        let owner = owner?;
        let session = self.rows.iter().find(|session| {
            session.session_id == owner || session.resolved_id.as_deref() == Some(owner)
        })?;
        let view = self.row_view(session);
        let label = thread_label(view.agent.as_deref(), &view.title);
        Some((owner.to_owned(), label))
    }

    pub(super) fn fleet_panel(&self, width: f32, palette: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.fleet.state;
        let grid = page_ui::columns(width, 2);
        let retry = |cx: &mut Context<Self>| {
            self.hub_button(
                "fleet-retry",
                "Try again",
                self.boot == Boot::Ready,
                palette,
                |app, _, cx| app.read_fleet(cx),
                cx,
            )
            .into_any_element()
        };
        let body = column().gap(px(24.));
        let body = if let Some(fleet) = state.snapshot() {
            let hosts = fleet
                .hosts
                .iter()
                .map(|host| self.fleet_host(host, palette, cx))
                .collect();
            let waiting = fleet
                .waiting
                .iter()
                .enumerate()
                .map(|(index, work)| self.fleet_waiting(work, index, palette, cx))
                .collect::<Vec<_>>();
            body.when(state.failed(), |body| {
                let since = clock::came_through(fleet.at)
                    .map(|at| format!("Could not refresh. This is from {at}."))
                    .unwrap_or_else(|| "Could not refresh.".into());
                body.child(page_ui::notice(since, Some(retry(cx)), palette))
            })
            .child(
                column()
                    .gap(px(12.))
                    .child(page_ui::grid(grid, hosts))
                    .when(!fleet.hosts.is_empty(), |body| {
                        body.child(page_ui::small(
                            "Pausing stops new work only. What is already running continues.",
                            palette,
                        ))
                    }),
            )
            .child(
                column()
                    .gap(px(12.))
                    .child(page_ui::group_title("Waiting"))
                    .when(waiting.is_empty(), |body| {
                        body.child(muted("Nothing is waiting.", palette).text_size(scaled(13.)))
                    })
                    .when(!waiting.is_empty(), |body| {
                        body.child(page_ui::grid(grid, waiting))
                    }),
            )
        } else if state.failed() {
            body.child(page_ui::blank(
                "Could not load the fleet",
                None,
                Some(retry(cx)),
                palette,
            ))
        } else {
            body.child(page_ui::skeleton(grid, palette))
        };
        column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(page_ui::page_header(
                row().child(page_ui::page_title("Fleet")),
            ))
            .child(
                page_ui::page_scroll("fleet-page-scroll", body)
                    .scrollbar_on(&self.fleet.scroll, palette),
            )
    }

    fn fleet_host(&self, host: &Host, palette: Palette, cx: &mut Context<Self>) -> Div {
        let shown = self.fleet.state.shown(host);
        let tone = if shown.takes_work {
            palette.online
        } else if shown.down {
            palette.error
        } else {
            palette.muted
        };
        let (label, what) = match shown.offers {
            Do::Pause => ("Pause", Do::Pause),
            Do::Resume => ("Resume", Do::Resume),
        };
        let name = host.name.clone();
        page_ui::card(palette)
            .gap(px(12.))
            .children(probe::region(
                &self.probe,
                format!(
                    "fleet-{}-{}",
                    host.name,
                    shown.label.to_lowercase().replace(' ', "-")
                ),
                None,
            ))
            .child(
                row()
                    .gap(px(10.))
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(tone))
                    .child(
                        div()
                            .text_size(scaled(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(host.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(scaled(13.))
                            .text_color(tone)
                            .child(shown.label),
                    )
                    .child(self.hub_button(
                        format!("fleet-{}-{}", host.name, label.to_lowercase()),
                        label,
                        self.boot == Boot::Ready && !shown.busy,
                        palette,
                        move |app, _, cx| app.control_fleet(&name, what, cx),
                        cx,
                    )),
            )
            .child(
                column()
                    .gap(px(4.))
                    .child(div().text_size(scaled(14.)).child(shown.why))
                    .children(
                        host.exceptions()
                            .into_iter()
                            .map(|line| muted(line, palette).text_size(scaled(13.))),
                    ),
            )
            .children(self.fleet.state.refusal(host).map(|refusal| {
                div()
                    .relative()
                    .text_size(scaled(13.))
                    .text_color(palette.error)
                    .children(probe::region(
                        &self.probe,
                        format!("fleet-{}-refused", host.name),
                        None,
                    ))
                    .child(refusal)
            }))
            .when(!host.work.is_empty(), |card| {
                card.child(column().children(host.work.iter().map(|work| {
                    let owner = self.fleet_owner(work.owner.as_deref());
                    let line = work.line(
                        owner.as_ref().map(|(_, title)| title.as_str()),
                        clock::now(),
                    );
                    self.fleet_work(&work.id, &work.title, line, owner, palette, cx)
                })))
            })
            // On the card's floor, so a row of cards ends on one line.
            .child(div().flex_1())
            .child(
                column()
                    .gap(px(2.))
                    .child(page_ui::small(host.vitals(), palette))
                    .children(host.times().map(|times| page_ui::small(times, palette))),
            )
    }

    /// One piece of work. It opens its chat when that is one this app can open.
    fn fleet_work(
        &self,
        id: &str,
        title: &str,
        line: String,
        owner: Option<(String, String)>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = column()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                row().child(
                    row_title(title.to_owned())
                        .text_size(scaled(14.))
                        .font_weight(FontWeight::MEDIUM),
                ),
            )
            .child(
                row().child(
                    row_title(line)
                        .text_size(scaled(12.))
                        .text_color(palette.muted),
                ),
            );
        let Some((session, owner)) = owner else {
            return text.py(px(6.)).into_any_element();
        };
        button(SharedString::from(format!("fleet-work-{id}")), "", palette)
            .relative()
            .h_auto()
            // Its words stay on the card's edge; the hover fill reaches past them.
            .mx(px(-8.))
            .px(px(7.))
            .py(px(5.))
            .rounded(px(8.))
            .children(probe::region(&self.probe, format!("fleet-work-{id}"), None))
            .child(text)
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_stored(session.clone(), owner.clone(), window, cx)
            }))
            .into_any_element()
    }

    fn fleet_waiting(
        &self,
        work: &Waiting,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let owner = self.fleet_owner(work.owner.as_deref());
        let line = work.line(
            owner.as_ref().map(|(_, title)| title.as_str()),
            clock::now(),
        );
        page_ui::card(palette)
            .gap(px(8.))
            .children(probe::region(
                &self.probe,
                format!("fleet-waiting-{index}"),
                None,
            ))
            .child(self.fleet_work(&work.id, &work.title, line, owner, palette, cx))
            .children(
                work.reason()
                    .map(|reason| div().text_size(scaled(13.)).child(reason)),
            )
            .child(
                column()
                    .gap(px(4.))
                    .children(work.hosts.iter().map(|(name, reason)| {
                        row()
                            .items_start()
                            .text_size(scaled(12.))
                            .child(
                                div()
                                    .w(px(NAMES))
                                    .flex_none()
                                    .child(self.fleet.state.label(name).to_owned()),
                            )
                            .child(muted(reason.clone(), palette).flex_1().min_w_0())
                    })),
            )
    }
}
