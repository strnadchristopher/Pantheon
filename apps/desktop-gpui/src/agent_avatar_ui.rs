//! What each agent looks like, for everything that shows one: `avatar` or `face` for the picture and
//! `look` or `agent_ink` for the colour. It is the avatar someone picked or the agent was given
//! (`avatar_choice`), else the one its name makes (`agent_avatar`). Nothing else may work it out.
use crate::theme::Palette;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    agent_avatar::{GRID, Look, hue_of},
    avatar_choice::{Choice, MAIN, key},
    ui_settings::agent_avatars,
};
use image::{Frame, RgbaImage, imageops};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

/// Beside a name in running text and headers: one screen pixel or more to each cell.
pub(crate) const INLINE: f32 = 16.;
/// A pet's picture is kept at these sizes, so a small one is not a coarse sample of a large one.
const PET_SIDES: [u32; 2] = [32, 96];

/// A PetDex pet's picture, and the colour step it lends its agent (`None` when it is grey).
#[derive(Clone)]
pub(crate) struct Pet {
    frames: Arc<RenderImage>,
    pub hue: Option<usize>,
}

#[derive(Default)]
struct Worn {
    main: String,
    saved: BTreeMap<String, String>,
    choices: HashMap<String, Choice>,
    pets: HashMap<String, Pet>,
}

thread_local! {
    /// Only the UI thread draws.
    static WORN: RefCell<Worn> = RefCell::default();
}

/// What is drawn for an agent.
#[derive(Clone)]
pub(crate) enum Face {
    Look(Look),
    Pet(Pet),
}

/// Takes the main agent's name and the saved choices; true when either changed.
pub(crate) fn wear(main: &str, saved: &BTreeMap<String, String>) -> bool {
    WORN.with_borrow_mut(|worn| {
        let main = key(main);
        if worn.main == main && worn.saved == *saved {
            return false;
        }
        worn.main = main;
        worn.saved.clone_from(saved);
        worn.choices = saved
            .iter()
            .filter_map(|(agent, text)| Some((agent.clone(), Choice::parse(text)?)))
            .collect();
        true
    })
}

impl Worn {
    fn choice(&self, name: &str) -> Option<&Choice> {
        let name = key(name);
        self.choices
            .get(if name == self.main { MAIN } else { &name })
    }
}

pub(crate) fn choice(name: &str) -> Option<Choice> {
    WORN.with_borrow(|worn| worn.choice(name).cloned())
}

/// The agent's look: its colour always, and its creature unless it wears a pet.
pub(crate) fn look(name: &str) -> Look {
    WORN.with_borrow(|worn| {
        worn.choice(name)
            .map_or_else(|| Look::of(name), |choice| choice.look(name))
    })
}

/// What to draw for the agent now. A pet whose picture is not here is stood in for by the agent's
/// own creature in the pet's colour.
pub(crate) fn face(name: &str) -> Face {
    WORN.with_borrow(|worn| match worn.choice(name) {
        Some(Choice::Pet { slug, .. }) => worn.pets.get(slug).cloned().map(Face::Pet),
        _ => None,
    })
    .unwrap_or_else(|| Face::Look(look(name)))
}

pub(crate) fn pet(slug: &str) -> Option<Pet> {
    WORN.with_borrow(|worn| worn.pets.get(slug).cloned())
}

pub(crate) fn keep_pet(slug: String, pet: Pet) {
    WORN.with_borrow_mut(|worn| worn.pets.insert(slug, pet));
}

/// Pets some agent wears.
pub(crate) fn worn_pets() -> Vec<String> {
    WORN.with_borrow(|worn| {
        worn.choices
            .values()
            .filter_map(|choice| match choice {
                Choice::Pet { slug, .. } => Some(slug.clone()),
                Choice::Look(_) => None,
            })
            .collect()
    })
}

/// Once more than `most` pictures are held, lets go of those nobody wears and `keep` does not want.
/// The window still has to drop what this returns.
pub(crate) fn drop_pets(most: usize, keep: impl Fn(&str) -> bool) -> Vec<Arc<RenderImage>> {
    let worn_now = worn_pets();
    WORN.with_borrow_mut(|worn| {
        if worn.pets.len() <= most {
            return Vec::new();
        }
        worn.pets
            .extract_if(|slug, _| !keep(slug) && !worn_now.contains(slug))
            .map(|(_, pet)| pet.frames)
            .collect()
    })
}

impl Pet {
    /// From the PNG data URI `pet.thumb` answers with.
    pub(crate) fn read(uri: &str) -> Option<Self> {
        let data = uri.strip_prefix("data:image/png;base64,")?;
        if data.len() > 1024 * 1024 {
            return None;
        }
        let picture = crate::brand::decode_png(&STANDARD.decode(data).ok()?)
            .ok()?
            .into_rgba8();
        let hue = hue_of(picture.as_raw());
        let square = bust(&picture)?;
        let frames = PET_SIDES.map(|side| Frame::new(shrunk(&square, side)));
        Some(Self {
            frames: Arc::new(RenderImage::new(frames.to_vec())),
            hue,
        })
    }
}

/// The square an avatar shows: the whole pet when it is about as wide as tall, and a tall one from
/// the head down, since a face is what still reads at 16 points.
fn bust(picture: &RgbaImage) -> Option<RgbaImage> {
    let solid = |(x, y, pixel): (u32, u32, &image::Rgba<u8>)| (pixel[3] > 16).then_some((x, y));
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y) in picture.enumerate_pixels().filter_map(solid) {
        (left, top) = (left.min(x), top.min(y));
        (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
    }
    let (wide, tall) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    let side = wide.max(tall * 7 / 10).max(1);
    let shown = imageops::crop_imm(picture, left, top, wide, tall.min(side)).to_image();
    let mut square = RgbaImage::new(side, side);
    let (x, y) = ((side - wide) / 2, (side - shown.height()) / 2);
    imageops::replace(&mut square, &shown, x.into(), y.into());
    Some(square)
}

/// `picture` at `side` pixels square, in the BGRA order GPUI paints. Colours are weighed by how
/// solid they are, so clear pixels do not darken the outline.
fn shrunk(picture: &RgbaImage, side: u32) -> RgbaImage {
    let mut weighed = picture.clone();
    for pixel in weighed.pixels_mut() {
        let solid = u16::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] = (u16::from(pixel[channel]) * solid / 255) as u8;
        }
    }
    let mut small = imageops::resize(&weighed, side, side, imageops::FilterType::Triangle);
    for pixel in small.pixels_mut() {
        let solid = u16::from(pixel[3]).max(1);
        for channel in 0..3 {
            pixel[channel] = (u16::from(pixel[channel]) * 255 / solid).min(255) as u8;
        }
        pixel.0.swap(0, 2);
    }
    small
}

/// The agent's avatar, `size` points square. It needs no backing: its own colours read on light,
/// dark and glass. `None` when Settings hides avatars.
pub(crate) fn avatar(name: &str, size: f32) -> Option<impl IntoElement + use<>> {
    agent_avatars().then(|| drawn(face(name), size))
}

pub(crate) fn drawn(face: Face, size: f32) -> impl IntoElement + use<> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint(&face, bounds, window),
    )
    .flex_none()
    .size(px(size))
}

/// The main agent's avatar, or Pantheon's eye in its place when avatars are hidden: these spots
/// always hold an icon.
pub(crate) fn home_mark(name: &str, size: f32, ink: Hsla) -> AnyElement {
    match avatar(name, size) {
        Some(avatar) => avatar.into_any_element(),
        None => crate::brand::eye(ink, size).into_any_element(),
    }
}

/// `text` with its agent's creature before the first line, or alone when nobody is named.
pub(crate) fn beside(agent: Option<&str>, size: f32, text: Div) -> Div {
    let Some(agent) = agent.map(str::trim).filter(|agent| !agent.is_empty()) else {
        return text;
    };
    let Some(avatar) = avatar(agent, size) else {
        return text;
    };
    div()
        .flex()
        .items_start()
        .min_w_0()
        .gap(px(6.))
        .child(div().flex_none().mt(px(1.5)).child(avatar))
        .child(text.flex_1().min_w_0())
}

pub(crate) fn paint(face: &Face, bounds: Bounds<Pixels>, window: &mut Window) {
    match face {
        Face::Look(look) => paint_look(look, bounds, window),
        Face::Pet(pet) => {
            let side = f32::from(bounds.size.width) * window.scale_factor();
            let frame = usize::from(side > PET_SIDES[0] as f32);
            let _ =
                window.paint_image(bounds, Corners::default(), pet.frames.clone(), frame, false);
        }
    }
}

fn paint_look(look: &Look, bounds: Bounds<Pixels>, window: &mut Window) {
    // Cell edges land on device pixels, so neighbours meet without seams at any scale.
    let scale = window.scale_factor();
    let edge = |origin: Pixels, length: Pixels, at: usize| {
        let along = f32::from(origin) + f32::from(length) * at as f32 / GRID as f32;
        px((along * scale).round() / scale)
    };
    for (y, cells) in look.pixels().iter().enumerate() {
        let top = edge(bounds.origin.y, bounds.size.height, y);
        let bottom = edge(bounds.origin.y, bounds.size.height, y + 1);
        let mut x = 0;
        for run in cells.chunk_by(|a, b| a == b) {
            let end = x + run.len();
            if let Some(color) = run[0] {
                let left = edge(bounds.origin.x, bounds.size.width, x);
                let right = edge(bounds.origin.x, bounds.size.width, end);
                window.paint_quad(fill(
                    Bounds::from_corners(point(left, top), point(right, bottom)),
                    rgb(color),
                ));
            }
            x = end;
        }
    }
}

/// The colour the agent's name is written in.
pub(crate) fn agent_ink(name: &str, palette: Palette) -> Hsla {
    rgb(look(name).ink(palette.dark)).into()
}

#[cfg(test)]
mod tests {
    use super::{Choice, Face, Look, MAIN, bust, face, look, shrunk, wear, worn_pets};
    use image::RgbaImage;
    use std::collections::BTreeMap;

    #[test]
    fn a_choice_follows_the_agent_and_the_main_one_survives_a_rename() {
        let picked = Look::from_parts([3, 5, 1, 2]).unwrap();
        let saved = BTreeMap::from([
            (MAIN.to_owned(), Choice::Look(picked).to_string()),
            ("gwen".to_owned(), "pet:7:ferris".to_owned()),
            ("hope".to_owned(), "photo:from-a-newer-build".to_owned()),
        ]);
        assert!(wear("Ada", &saved));
        assert!(!wear("Ada", &saved), "nothing changed");
        assert_eq!(look(" ada "), picked);
        assert_eq!(look("Hope"), Look::of("Hope"));
        assert_eq!(look("Miles"), Look::of("Miles"));
        // No picture yet: her own creature, in the pet's colour.
        assert!(matches!(face("Gwen"), Face::Look(look) if look.parts()[1] == 7));
        assert_eq!(worn_pets(), ["ferris"]);

        assert!(wear("Ravenna", &saved));
        assert_eq!(look("Ravenna"), picked);
        assert_eq!(look("Ada"), Look::of("Ada"));
        assert!(wear("Ravenna", &BTreeMap::new()));
        assert_eq!(look("Ravenna"), Look::of("Ravenna"));
    }

    #[test]
    fn a_tall_pet_is_cut_from_the_head_and_a_clear_picture_is_none() {
        let mut picture = RgbaImage::new(40, 60);
        assert!(bust(&picture).is_none());
        for y in 5..55 {
            for x in 10..30 {
                let color = if y < 15 {
                    [200, 0, 0, 255]
                } else {
                    [0, 0, 200, 255]
                };
                picture.put_pixel(x, y, image::Rgba(color));
            }
        }
        let square = bust(&picture).unwrap();
        assert_eq!(square.dimensions(), (35, 35));
        assert_eq!(square.get_pixel(17, 0).0, [200, 0, 0, 255]);
        assert_eq!(square.get_pixel(0, 0)[3], 0, "it is centred");
        let small = shrunk(&square, 32);
        assert_eq!(
            small.get_pixel(16, 1).0,
            [0, 0, 200, 255],
            "blue comes first"
        );
    }
}
