//! The avatar picker: what each agent wears, chosen from everything the generator makes and from
//! PetDex, or given by chance. Pets come from the gateway's catalogue (`pet.gallery`, `pet.thumb`),
//! which keeps their pictures on its disk; here they are only ever an agent's avatar.
use super::{Boot, Operation, Overlay, Workspace, agent_roster, page_ui};
use crate::{
    agent_avatar_ui::{self as avatars, Face, Pet},
    editor::Editor,
    icons, probe,
    scrollbar::{Scrollbar, Scrolls},
    shell_widgets::{segmented, switch},
    theme::{Palette, scaled},
    ui::{button, column, row, row_title, search_strip},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    agent_avatar::Look,
    avatar_choice::{Choice, MAIN, draw, key, wants_pet},
    gateway::Reply,
    wire::Method,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    ops::Range,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PETS_PER_ROW: usize = 6;
const PET_CELL: f32 = 84.;
/// Pictures asked for at once, and kept when nobody wears them.
const READS: usize = 6;
const KEPT: usize = 160;
/// An empty catalogue (the gateway had no network) is asked for again after this.
const EMPTY_AGAIN: Duration = Duration::from_secs(300);
/// This many pictures failing in a row means the network is gone, not that the pets are.
const GIVE_UP: usize = 4;

#[derive(Debug, Serialize)]
pub(super) struct ReadPets {}
impl Method for ReadPets {
    const NAME: &'static str = "pet.gallery";
    type Reply = Pets;
}

#[derive(Debug, Deserialize)]
pub(super) struct Pets {
    pets: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    slug: String,
    display_name: String,
    #[serde(default)]
    spritesheet_url: String,
}

#[derive(Debug, Serialize)]
pub(super) struct ReadThumb {
    slug: String,
    url: String,
}
impl Method for ReadThumb {
    const NAME: &'static str = "pet.thumb";
    type Reply = Thumb;
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Thumb {
    #[serde(default)]
    data_uri: Option<String>,
}

#[derive(Debug)]
pub(super) enum PetOp {
    Gallery,
    Thumb(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Creatures,
    Pets,
}

#[derive(Default)]
enum Catalogue {
    #[default]
    Unread,
    Reading,
    Read(Instant),
    Failed(String),
}

pub(crate) struct AvatarPicker {
    /// Whose avatar is being chosen; `None` is the main agent.
    agent: Option<String>,
    tab: Tab,
    search: Entity<Editor>,
    query: String,
    scroll: ScrollHandle,
    catalogue: Catalogue,
    pets: Vec<Entry>,
    /// Places in `pets` the search finds.
    found: Vec<usize>,
    /// Slugs on screen, whose pictures are kept.
    seen: HashSet<String>,
    reading: HashSet<String>,
    missing: HashSet<String>,
    failures: usize,
    /// A pet picked for an agent (its key), waiting for its picture and so its colour.
    picked: Option<(String, String)>,
    /// Agents someone asked to give pets to, by name.
    owed: BTreeSet<String>,
}

impl AvatarPicker {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| Editor::new(cx, "Search PetDex", true));
        cx.observe(&search, |app, search, cx| {
            let query = search.read(cx).text.trim().to_lowercase();
            if app.avatars.query != query {
                app.avatars.query = query;
                app.avatars.find();
                app.avatars.scroll.set_offset(Point::default());
                cx.notify();
            }
        })
        .detach();
        Self {
            agent: None,
            tab: Tab::Creatures,
            search,
            query: String::new(),
            scroll: ScrollHandle::new(),
            catalogue: Catalogue::Unread,
            pets: Vec::new(),
            found: Vec::new(),
            seen: HashSet::new(),
            reading: HashSet::new(),
            missing: HashSet::new(),
            failures: 0,
            picked: None,
            owed: BTreeSet::new(),
        }
    }

    /// Replies in flight are lost, and what failed may work on the next connection.
    pub(super) fn disconnect(&mut self) {
        if !matches!(self.catalogue, Catalogue::Read(_)) || self.pets.is_empty() {
            self.catalogue = Catalogue::Unread;
        }
        self.reading.clear();
        self.retry();
    }

    fn retry(&mut self) {
        self.missing.clear();
        self.failures = 0;
    }

    fn find(&mut self) {
        let query = &self.query;
        self.found = (0..self.pets.len())
            .filter(|at| {
                let pet = &self.pets[*at];
                query.is_empty()
                    || pet.slug.contains(query)
                    || pet.display_name.to_lowercase().contains(query)
            })
            .collect();
    }

    fn catalogue_due(&self) -> bool {
        match self.catalogue {
            Catalogue::Unread => true,
            Catalogue::Read(at) => self.pets.is_empty() && at.elapsed() > EMPTY_AGAIN,
            Catalogue::Reading | Catalogue::Failed(_) => false,
        }
    }

    fn can_read(&self, slug: &str) -> bool {
        self.reading.len() < READS
            && self.failures < GIVE_UP
            && !self.reading.contains(slug)
            && !self.missing.contains(slug)
    }
}

/// Seconds since 1970, and a seed no two clicks share.
fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

impl Workspace {
    fn avatar_name(&self) -> String {
        self.avatars
            .agent
            .clone()
            .unwrap_or_else(|| self.home_name().to_owned())
    }

    fn avatar_key(&self, name: &str) -> String {
        if key(name) == key(self.home_name()) {
            MAIN.to_owned()
        } else {
            key(name)
        }
    }

    pub(super) fn avatars_opened(&mut self, cx: &mut Context<Self>) {
        self.avatars.retry();
        if matches!(self.avatars.catalogue, Catalogue::Failed(_)) || self.avatars.pets.is_empty() {
            self.avatars.catalogue = Catalogue::Unread;
        }
        self.read_pets(cx);
    }

    fn read_pets(&mut self, cx: &mut Context<Self>) {
        if self.avatars.catalogue_due()
            && self.call(Operation::Pets(PetOp::Gallery), ReadPets {}, cx)
        {
            self.avatars.catalogue = Catalogue::Reading;
        }
    }

    fn read_pet(&mut self, slug: &str, cx: &mut Context<Self>) {
        if !self.avatars.can_read(slug) {
            return;
        }
        let url = self
            .avatars
            .pets
            .iter()
            .find(|pet| pet.slug == slug)
            .map(|pet| pet.spritesheet_url.clone())
            .unwrap_or_default();
        let read = ReadThumb {
            slug: slug.to_owned(),
            url,
        };
        if self.call(Operation::Pets(PetOp::Thumb(slug.to_owned())), read, cx) {
            self.avatars.reading.insert(slug.to_owned());
        }
    }

    pub(super) fn pets_response(&mut self, op: PetOp, reply: Reply, cx: &mut Context<Self>) {
        match op {
            PetOp::Gallery => match reply.decode::<ReadPets>() {
                Ok(read) => {
                    self.avatars.pets = read.pets;
                    self.avatars.catalogue = Catalogue::Read(Instant::now());
                    // A picture asked for before its address was known can be had now.
                    self.avatars.retry();
                    self.avatars.find();
                }
                Err(reason) => self.avatars.catalogue = Catalogue::Failed(reason),
            },
            PetOp::Thumb(slug) => {
                self.avatars.reading.remove(&slug);
                let pet = reply
                    .decode::<ReadThumb>()
                    .ok()
                    .and_then(|thumb| Pet::read(&thumb.data_uri?));
                if let Some(pet) = pet {
                    self.avatars.failures = 0;
                    avatars::keep_pet(slug, pet);
                } else {
                    self.avatars.failures += 1;
                    self.avatars.missing.insert(slug);
                }
            }
        }
        cx.notify();
    }

    /// Before each frame: the saved choices take effect, and pets that are worn, picked or owed
    /// are fetched and handed out.
    pub(crate) fn sync_avatar_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if avatars::wear(self.home_name(), &self.ui_settings.avatar_choices) {
            window.on_next_frame(|window, _| window.refresh());
        }
        // Until the saved settings are here, an agent's choice may only be unread.
        if self.boot != Boot::Ready || self.ui_settings_revision.is_none() {
            return;
        }
        let picker = &self.avatars;
        let unseen = avatars::worn_pets()
            .into_iter()
            .chain(picker.picked.iter().map(|(_, slug)| slug.clone()))
            .filter(|slug| avatars::pet(slug).is_none())
            .collect::<Vec<_>>();
        let picked = picker
            .picked
            .as_ref()
            .is_some_and(|(_, slug)| avatars::pet(slug).is_some() || picker.missing.contains(slug));
        let owed = self.agents_owed_pets();
        if picked || unseen.iter().any(|slug| picker.can_read(slug)) || !owed.is_empty() {
            cx.defer_in(window, move |app, window, cx| {
                app.fetch_pets(&unseen, &owed, window, cx);
            });
        }
    }

    /// New agents, when those get pets, and the ones someone asked for; none with a choice.
    fn agents_owed_pets(&self) -> Vec<String> {
        let since = self.ui_settings.pets_since;
        if since.is_none() && self.avatars.owed.is_empty() {
            return Vec::new();
        }
        let main = key(self.home_name());
        let mut owed = self.avatars.owed.clone();
        let rows = || self.rows.iter().chain(&self.history.rows);
        for row in rows().filter(|row| wants_pet(since, row.started_at, false)) {
            if let Some(name) = &row.agent_name {
                // A name that had a thread before the switch is an agent he already knows.
                let known = rows().any(|other| {
                    other.agent_name.as_deref().map(key) == Some(key(name))
                        && !wants_pet(since, other.started_at, false)
                });
                if !known {
                    owed.insert(name.trim().to_owned());
                }
            }
        }
        owed.retain(|name| {
            let name = key(name);
            name != main && !self.ui_settings.avatar_choices.contains_key(&name)
        });
        owed.into_iter().collect()
    }

    fn fetch_pets(
        &mut self,
        unseen: &[String],
        owed: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for slug in unseen {
            // The gateway has a worn pet's picture on disk; if not, the catalogue says where it is.
            self.read_pet(slug, cx);
            if self.avatars.missing.contains(slug) {
                self.read_pets(cx);
            }
        }
        if let Some((agent, slug)) = self.avatars.picked.take() {
            if avatars::pet(&slug).is_some() {
                self.wear_pet(&agent, &slug, cx);
            } else if !self.avatars.missing.contains(&slug) {
                self.avatars.picked = Some((agent, slug));
            }
        }
        if !owed.is_empty() {
            self.read_pets(cx);
            let worn = avatars::worn_pets();
            for name in owed {
                let mut taken: HashSet<&str> = worn.iter().map(String::as_str).collect();
                taken.extend(self.avatars.missing.iter().map(String::as_str));
                let slugs: Vec<&str> = self.avatars.pets.iter().map(|pet| &*pet.slug).collect();
                let Some(slug) = draw(name, &slugs, &taken).map(str::to_owned) else {
                    break;
                };
                if avatars::pet(&slug).is_none() {
                    self.read_pet(&slug, cx);
                    // One at a time: the next draw must know this one.
                    break;
                }
                self.wear_pet(&key(name), &slug, cx);
                self.avatars.owed.remove(name);
                break;
            }
        }
        let seen = &self.avatars.seen;
        for frames in avatars::drop_pets(KEPT, |slug| seen.contains(slug)) {
            let _ = window.drop_image(frames);
        }
    }

    fn wear_pet(&mut self, agent: &str, slug: &str, cx: &mut Context<Self>) {
        let name = if agent == MAIN {
            self.home_name()
        } else {
            agent
        };
        // A grey pet has no colour to lend, so the agent keeps the one its name makes.
        let hue = avatars::pet(slug)
            .and_then(|pet| pet.hue)
            .unwrap_or_else(|| Look::of(name).parts()[1]);
        let slug = slug.to_owned();
        self.save_avatar(agent.to_owned(), Some(Choice::Pet { slug, hue }), cx);
    }

    fn save_avatar(&mut self, agent: String, choice: Option<Choice>, cx: &mut Context<Self>) {
        let choices = &mut self.ui_settings.avatar_choices;
        match choice {
            Some(choice) => choices.insert(agent, choice.to_string()),
            None => choices.remove(&agent),
        };
        self.save_ui_settings(cx);
        cx.notify();
    }

    fn pick_look(&mut self, look: Look, cx: &mut Context<Self>) {
        self.avatars.picked = None;
        let agent = self.avatar_key(&self.avatar_name());
        self.save_avatar(agent, Some(Choice::Look(look)), cx);
    }

    fn pick_pet(&mut self, slug: String, cx: &mut Context<Self>) {
        self.avatars.missing.remove(&slug);
        self.avatars.failures = 0;
        self.avatars.picked = Some((self.avatar_key(&self.avatar_name()), slug));
        cx.notify();
    }

    fn pick_any(&mut self, cx: &mut Context<Self>) {
        let seed = now().as_nanos().to_string();
        match self.avatars.tab {
            Tab::Creatures => self.pick_look(Look::of(&seed), cx),
            Tab::Pets => {
                let worn = avatars::worn_pets();
                let taken = worn.iter().map(String::as_str).collect();
                let pets = &self.avatars.pets;
                let slugs: Vec<&str> = pets.iter().map(|pet| &*pet.slug).collect();
                if let Some(slug) = draw(&seed, &slugs, &taken).map(str::to_owned) {
                    self.pick_pet(slug, cx);
                }
            }
        }
    }

    /// Back to the avatar the name makes. For an agent that would be given a pet again, that
    /// avatar is saved as its choice.
    fn reset_avatar(&mut self, cx: &mut Context<Self>) {
        self.avatars.picked = None;
        let name = self.avatar_name();
        let agent = self.avatar_key(&name);
        self.avatars.owed.retain(|owed| key(owed) != agent);
        self.ui_settings.avatar_choices.remove(&agent);
        let given = self
            .agents_owed_pets()
            .iter()
            .any(|owed| key(owed) == agent);
        self.save_avatar(agent, given.then(|| Choice::Look(Look::of(&name))), cx);
    }

    /// Settings → Appearance, under the switch that shows avatars.
    pub(crate) fn avatar_setting_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        vec![
            switch(
                "setting-agent-pets",
                "Give new agents a PetDex pet",
                self.ui_settings.pets_since.is_some(),
                palette,
            )
            .description("A random pet for each agent that starts from now on. Others keep theirs.")
            .probe(probe::region(&self.probe, "setting-agent-pets", None))
            .on_toggle(self.act(cx, |app, _, cx| {
                app.ui_settings.pets_since = match app.ui_settings.pets_since {
                    Some(_) => None,
                    None => Some(now().as_secs_f64()),
                };
                app.save_ui_settings(cx);
                cx.notify();
            }))
            .into_any_element(),
            row()
                .px(px(10.))
                .pb(px(6.))
                .child(self.hub_button(
                    "open-avatars",
                    "Choose avatars",
                    true,
                    palette,
                    |app, window, cx| app.show(Overlay::Avatars, window, cx),
                    cx,
                ))
                .into_any_element(),
        ]
    }

    pub(crate) fn avatar_picker(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .children(probe::region(&self.probe, "avatar-picker", None))
            .child(self.avatar_agents(palette, cx))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.avatar_preview(palette, cx))
                    .child(match self.avatars.tab {
                        Tab::Creatures => self.creature_choices(palette, cx).into_any_element(),
                        Tab::Pets => self.pet_choices(palette, cx).into_any_element(),
                    }),
            )
    }

    /// Every agent, the main one first.
    fn avatar_agents(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let main = self.home_name().trim().to_owned();
        let others = agent_roster::names(cx)
            .into_iter()
            .filter(|name| key(name) != key(&main))
            .collect::<Vec<_>>();
        let unchosen = others
            .iter()
            .filter(|name| avatars::choice(name).is_none())
            .cloned()
            .collect::<Vec<_>>();
        let line = |name: String, agent: Option<String>, at: usize, cx: &mut Context<Self>| {
            let chosen = self.avatars.agent == agent;
            button(("avatar-agent", at), "", palette)
                .relative()
                .flex_none()
                .h(px(36.))
                .gap(px(10.))
                .rounded(px(6.))
                .when(chosen, |line| line.bg(palette.selected))
                .children(probe::region(
                    &self.probe,
                    format!("avatar-agent/{}", key(&name)),
                    None,
                ))
                .child(avatars::drawn(avatars::face(&name), 22.))
                .child(row_title(name))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.avatars.agent.clone_from(&agent);
                    cx.notify();
                }))
        };
        let first = line(main, None, 0, cx);
        let lines = others
            .iter()
            .enumerate()
            .map(|(at, name)| line(name.clone(), Some(name.clone()), at + 1, cx))
            .collect::<Vec<_>>();
        column()
            .flex_none()
            .w(px(208.))
            .min_h_0()
            .border_r_1()
            .border_color(palette.hairline)
            .child(
                div().flex_1().min_h_0().child(
                    column()
                        .id("avatar-agents")
                        .size_full()
                        .overflow_y_scroll()
                        .p(px(8.))
                        .gap(px(2.))
                        .child(first)
                        .children(lines)
                        .scrollbar(palette),
                ),
            )
            .when(!unchosen.is_empty(), |side| {
                side.child(
                    row()
                        .flex_none()
                        .p(px(10.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .child(self.hub_button(
                            "avatars-give-pets",
                            "Give everyone a pet",
                            self.avatars.owed.is_empty(),
                            palette,
                            move |app, _, cx| {
                                app.avatars.retry();
                                app.avatars.owed.extend(unchosen.iter().cloned());
                                cx.notify();
                            },
                            cx,
                        )),
                )
            })
    }

    fn pet_name(&self, slug: &str) -> String {
        let pet = self.avatars.pets.iter().find(|pet| pet.slug == slug);
        pet.map_or_else(|| slug.to_owned(), |pet| pet.display_name.clone())
    }

    fn avatar_preview(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let name = self.avatar_name();
        let choice = avatars::choice(&name);
        let agent = self.avatar_key(&name);
        let waiting = self.avatars.picked.as_ref();
        let line = match (&choice, waiting) {
            (_, Some((picking, slug))) if *picking == agent => {
                format!("Getting {}…", self.pet_name(slug))
            }
            (Some(Choice::Pet { slug, .. }), _) if avatars::pet(slug).is_none() => {
                format!("{} is not available right now", self.pet_name(slug))
            }
            (Some(Choice::Pet { slug, .. }), _) => format!("{} from PetDex", self.pet_name(slug)),
            (Some(Choice::Look(_)), _) => "Chosen by you".to_owned(),
            (None, _) => "Made from the name".to_owned(),
        };
        let this = cx.entity().downgrade();
        column()
            .flex_none()
            .p(px(16.))
            .gap(px(14.))
            .child(
                row()
                    .gap(px(16.))
                    .child(
                        div()
                            .relative()
                            .children(probe::region(
                                &self.probe,
                                format!(
                                    "avatar-wears/{}/{}",
                                    key(&name),
                                    choice.as_ref().map(ToString::to_string).unwrap_or_default()
                                ),
                                None,
                            ))
                            .child(avatars::drawn(avatars::face(&name), 64.)),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(scaled(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(avatars::agent_ink(&name, palette))
                                    .child(name.clone()),
                            )
                            .child(page_ui::small(line, palette)),
                    )
                    .child(self.hub_button(
                        "avatar-random",
                        "Random",
                        self.avatars.tab == Tab::Creatures || !self.avatars.pets.is_empty(),
                        palette,
                        |app, _, cx| app.pick_any(cx),
                        cx,
                    ))
                    .child(self.hub_button(
                        "avatar-reset",
                        "Reset",
                        choice.is_some(),
                        palette,
                        |app, _, cx| app.reset_avatar(cx),
                        cx,
                    )),
            )
            .child(segmented(
                "avatar-tab",
                &[(Tab::Creatures, "Creatures"), (Tab::Pets, "PetDex")],
                self.avatars.tab,
                palette,
                |label| {
                    let region = format!("avatar-tab-{}", label.to_lowercase());
                    probe::region(&self.probe, region, None)
                },
                move |tab, _, cx| {
                    let _ = this.update(cx, |app, cx| {
                        app.avatars.tab = tab;
                        cx.notify();
                    });
                },
            ))
    }

    /// All the generator can make: a creature, its colour, its second colour and its eyes.
    fn creature_choices(&self, palette: Palette, cx: &mut Context<Self>) -> Scrollbar {
        let name = self.avatar_name();
        let worn = avatars::look(&name);
        let parts = worn.parts();
        let pet = matches!(avatars::choice(&name), Some(Choice::Pet { .. }));
        let option = |part: usize, at: usize| {
            let mut parts = parts;
            parts[part] = at;
            Look::from_parts(parts).unwrap_or(worn)
        };
        let cell = |part: usize, at: usize, side: f32, cx: &mut Context<Self>| {
            let look = option(part, at);
            let chosen = !pet && parts[part] == at;
            button(("avatar-part", part * 100 + at), "", palette)
                .relative()
                .size(px(side))
                .px(px(0.))
                .justify_center()
                .rounded(px(8.))
                .when(chosen, |cell| {
                    cell.bg(palette.selected).border_color(palette.line)
                })
                .children(probe::region(
                    &self.probe,
                    format!("avatar-part/{part}/{at}"),
                    None,
                ))
                .on_click(cx.listener(move |app, _, _, cx| app.pick_look(look, cx)))
        };
        let dot = |color: u32| div().size(px(18.)).rounded_full().bg(rgb(color));
        let [creatures, hues, accents, eyes] = Look::choices();
        let title = |text: &'static str| page_ui::small(text, palette).pt(px(12.)).pb(px(4.));
        column()
            .id("avatar-creatures")
            .size_full()
            .overflow_y_scroll()
            .px(px(16.))
            .pb(px(16.))
            .child(title("Creature").pt(px(0.)))
            .child(
                row().flex_wrap().gap(px(6.)).children(
                    (0..creatures)
                        .map(|at| {
                            cell(0, at, 76., cx)
                                .child(avatars::drawn(Face::Look(option(0, at)), 48.))
                        })
                        .collect::<Vec<_>>(),
                ),
            )
            .child(title("Color"))
            .child(
                row().flex_wrap().gap(px(2.)).children(
                    (0..hues)
                        .map(|at| cell(1, at, 30., cx).child(dot(option(1, at).swatches().0)))
                        .collect::<Vec<_>>(),
                ),
            )
            .child(title("Second color"))
            .child(
                row().gap(px(2.)).children(
                    (0..accents)
                        .map(|at| cell(2, at, 30., cx).child(dot(option(2, at).swatches().1)))
                        .collect::<Vec<_>>(),
                ),
            )
            .child(title("Eyes"))
            .child(
                row().gap(px(6.)).children(
                    (0..eyes)
                        .map(|at| {
                            cell(3, at, 48., cx)
                                .child(avatars::drawn(Face::Look(option(3, at)), 32.))
                        })
                        .collect::<Vec<_>>(),
                ),
            )
            .scrollbar(palette)
    }

    fn pet_choices(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let picker = &self.avatars;
        let page = column()
            .flex_1()
            .min_h_0()
            .child(search_strip(picker.search.clone(), palette));
        let empty = match &picker.catalogue {
            Catalogue::Unread | Catalogue::Reading => Some(("Getting pets…", None)),
            Catalogue::Failed(reason) if reason.contains("unknown method") => {
                Some(("Update the gateway to choose pets", None))
            }
            Catalogue::Failed(_) => Some(("Could not load PetDex", Some(()))),
            Catalogue::Read(_) if picker.pets.is_empty() => {
                Some(("PetDex cannot be reached from the gateway", Some(())))
            }
            Catalogue::Read(_) if picker.found.is_empty() => Some(("No matching pets", None)),
            Catalogue::Read(_) => None,
        };
        if let Some((text, retry)) = empty {
            let retry = retry.map(|()| {
                self.hub_button(
                    "avatar-pets-retry",
                    "Try again",
                    self.boot == Boot::Ready,
                    palette,
                    |app, _, cx| {
                        app.avatars_opened(cx);
                        cx.notify();
                    },
                    cx,
                )
                .into_any_element()
            });
            return page.child(page_ui::blank(text, None, retry, palette));
        }
        let rows = picker.found.len().div_ceil(PETS_PER_ROW);
        page.child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .children(probe::region(&self.probe, "avatar-pets", None))
                .child(Scrollbar::uniform(
                    "avatar-pets-scroll",
                    &picker.scroll,
                    palette,
                    uniform_list(
                        "avatar-pets-grid",
                        rows,
                        cx.processor(move |app: &mut Self, lines: Range<usize>, window, cx| {
                            let found = &app.avatars.found;
                            let shown = (lines.start * PETS_PER_ROW).min(found.len())
                                ..(lines.end * PETS_PER_ROW).min(found.len());
                            let slugs = found[shown]
                                .iter()
                                .map(|at| app.avatars.pets[*at].slug.clone())
                                .collect::<Vec<_>>();
                            cx.defer_in(window, move |app, _, cx| {
                                for slug in &slugs {
                                    if avatars::pet(slug).is_none() {
                                        app.read_pet(slug, cx);
                                    }
                                }
                                app.avatars.seen = slugs.into_iter().collect();
                            });
                            lines.map(|line| app.pet_row(line, palette, cx)).collect()
                        }),
                    )
                    .size_full(),
                )),
        )
        .child(
            row()
                .flex_none()
                .px(px(16.))
                .py(px(8.))
                .border_t_1()
                .border_color(palette.hairline)
                .child(page_ui::small(
                    "Pets are fan art shared on petdex.dev by their artists.",
                    palette,
                )),
        )
    }

    fn pet_row(&self, line: usize, palette: Palette, cx: &mut Context<Self>) -> Div {
        let picker = &self.avatars;
        let agent = self.avatar_name();
        let worn = match avatars::choice(&agent) {
            Some(Choice::Pet { slug, .. }) => Some(slug),
            _ => None,
        };
        let cells = (line * PETS_PER_ROW..(line + 1) * PETS_PER_ROW)
            .map(|index| {
                let cell = div().flex_1().min_w_0();
                let Some(pet) = picker.found.get(index).map(|at| &picker.pets[*at]) else {
                    return cell;
                };
                let slug = pet.slug.clone();
                let picture = avatars::pet(&slug);
                let missing = picker.missing.contains(&slug);
                cell.child(
                    button(("avatar-pet", index), "", palette)
                        .relative()
                        .w_full()
                        .h(px(PET_CELL))
                        .px(px(4.))
                        .flex_col()
                        .justify_center()
                        .gap(px(4.))
                        .rounded(px(8.))
                        .when(worn.as_ref() == Some(&slug), |cell| {
                            cell.bg(palette.selected).border_color(palette.line)
                        })
                        .children(probe::region(
                            &self.probe,
                            format!("avatar-pet/{slug}"),
                            None,
                        ))
                        .when(picture.is_some(), |cell| {
                            cell.children(probe::region(
                                &self.probe,
                                format!("avatar-pet-shown/{slug}"),
                                None,
                            ))
                        })
                        .child(match picture {
                            Some(pet) => avatars::drawn(Face::Pet(pet), 48.).into_any_element(),
                            None => row()
                                .size(px(48.))
                                .justify_center()
                                .rounded(px(8.))
                                .bg(palette.hover)
                                .when(missing, |blank| {
                                    blank.child(icons::icon("image", palette.muted, 16.))
                                })
                                .into_any_element(),
                        })
                        .child(
                            page_ui::small(pet.display_name.clone(), palette)
                                .max_w_full()
                                .truncate(),
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.pick_pet(slug.clone(), cx);
                        })),
                )
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .w_full()
            .gap(px(4.))
            .px(px(12.))
            .pt(px(4.))
            .children(cells)
    }
}
