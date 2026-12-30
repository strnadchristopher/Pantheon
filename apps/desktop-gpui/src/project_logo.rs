//! A project's logo: the picture that stands where its colour dot would (`project_logos` gateways).
//!
//! The gateway keeps the file, beside its projects database, so a logo follows the project to every
//! client and does not care what becomes of the picture it was made from. This client crops and
//! shrinks before sending; `Project::icon` names the stored copy by its hash, and a changed hash is
//! the only thing that makes it read the bytes again.
use super::{
    Operation, Workspace,
    pantheon_state::{MenuPage, PantheonOp},
};
use crate::{
    probe,
    theme::Palette,
    ui::{button, muted, pantheon_ui::project_dot, row},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    project_board::short as short_reason,
    wire::{Method, Project},
};
use image::{
    DynamicImage, ImageDecoder as _, ImageError, ImageReader, Limits, imageops::FilterType,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Cursor, path::Path, path::PathBuf, sync::Arc};

pub(crate) const FEATURE: &str = "project_logos";
/// Stored logos are squares of at most this many pixels: sharp at the largest place one is drawn.
const SIDE: u32 = 128;
const MAX_FILE: u64 = 20 * 1024 * 1024;
const MAX_SIDE: u32 = 12_000;

#[derive(Debug, Serialize)]
struct SetLogo {
    id: String,
    /// A base64 PNG, or `null` to remove the logo.
    data: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SetLogoReply {
    project: Project,
}

impl Method for SetLogo {
    const NAME: &'static str = "projects.set_logo";
    type Reply = SetLogoReply;
}

#[derive(Debug, Serialize)]
struct GetLogo {
    id: String,
}

#[derive(Debug, Deserialize)]
struct GetLogoReply {
    data: Option<String>,
}

impl Method for GetLogo {
    const NAME: &'static str = "projects.get_logo";
    type Reply = GetLogoReply;
}

pub(crate) enum LogoOp {
    Read {
        id: String,
        icon: String,
    },
    Write {
        id: String,
        image: Option<Arc<Image>>,
    },
}

struct Logo {
    /// The `Project::icon` this picture was read for.
    icon: String,
    /// None while the gateway is asked for it.
    image: Option<Arc<Image>>,
}

#[derive(Default)]
pub(crate) struct Logos {
    known: BTreeMap<String, Logo>,
    picking: bool,
    /// Why a project's last picture was not taken: project id, reason.
    note: Option<(String, String)>,
}

impl Logos {
    fn image(&self, project: &Project) -> Option<Arc<Image>> {
        let logo = self.known.get(&project.id)?;
        (project.icon.as_deref() == Some(logo.icon.as_str()))
            .then(|| logo.image.clone())
            .flatten()
    }

    pub(crate) fn note(&self) -> Option<&str> {
        self.note.as_ref().map(|(_, note)| note.as_str())
    }
}

fn png(bytes: Vec<u8>) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
}

/// Any picture as a stored logo: upright, its centre square, at most `SIDE` pixels, PNG.
fn square_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let refused = |error: ImageError| match error {
        ImageError::Limits(_) => {
            "That picture has too many pixels. Choose a smaller one".to_owned()
        }
        _ => "Pantheon can't read that file. Choose a PNG, JPEG or WebP picture".to_owned(),
    };
    let decode = || -> Result<DynamicImage, ImageError> {
        let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        let orientation = decoder.orientation()?;
        let mut picture = DynamicImage::from_decoder(decoder)?;
        picture.apply_orientation(orientation);
        Ok(picture)
    };
    let picture = decode().map_err(refused)?;
    let (width, height) = (picture.width(), picture.height());
    let side = width.min(height);
    let mut square = picture.crop_imm((width - side) / 2, (height - side) / 2, side, side);
    if side > SIDE {
        square = square.resize_exact(SIDE, SIDE, FilterType::Lanczos3);
    }
    let mut out = Vec::new();
    // Through PngEncoder, not `write_to`: see `brand.rs` on what the latter links in.
    DynamicImage::ImageRgba8(square.to_rgba8())
        .write_with_encoder(image::codecs::png::PngEncoder::new(&mut out))
        .map_err(refused)?;
    Ok(out)
}

fn read_picture(path: &Path) -> Result<Vec<u8>, String> {
    let unreadable = |_| "Couldn't read that file".to_owned();
    if std::fs::metadata(path).map_err(unreadable)?.len() > MAX_FILE {
        return Err("Choose a picture smaller than 20 MB".into());
    }
    square_png(&std::fs::read(path).map_err(unreadable)?)
}

impl Workspace {
    /// Read the logos this client does not hold yet. A failed read is asked again with the next list.
    pub(super) fn load_logos(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, String)> = self
            .pantheon
            .projects
            .iter()
            .filter_map(|project| {
                let icon = project
                    .icon
                    .clone()
                    .filter(|icon| icon.starts_with("logo:"))?;
                let held = self.pantheon.logos.known.get(&project.id);
                held.is_none_or(|logo| logo.icon != icon)
                    .then(|| (project.id.clone(), icon))
            })
            .collect();
        for (id, icon) in wanted {
            let op = LogoOp::Read {
                id: id.clone(),
                icon: icon.clone(),
            };
            let asked = self.call(
                Operation::Pantheon(PantheonOp::Logo(op)),
                GetLogo { id: id.clone() },
                cx,
            );
            if asked {
                self.pantheon
                    .logos
                    .known
                    .insert(id, Logo { icon, image: None });
            }
        }
    }

    pub(super) fn finish_logo(&mut self, op: LogoOp, reply: Reply) {
        match op {
            LogoOp::Read { id, icon } => {
                let image = reply
                    .decode::<GetLogo>()
                    .ok()
                    .and_then(|logo| STANDARD.decode(logo.data?).ok())
                    .map(png);
                // A logo set meanwhile is newer than this answer.
                let current = self.pantheon.logos.known.get(&id);
                if current.is_some_and(|logo| logo.icon == icon) {
                    match image {
                        Some(_) => self.pantheon.logos.known.insert(id, Logo { icon, image }),
                        None => self.pantheon.logos.known.remove(&id),
                    };
                }
            }
            LogoOp::Write { id, image } => match reply.decode::<SetLogo>() {
                Ok(SetLogoReply { project }) => {
                    let icon = project.icon.clone().unwrap_or_default();
                    let projects = &mut self.pantheon.projects;
                    if let Some(known) = projects.iter_mut().find(|known| known.id == id) {
                        known.icon = Some(icon.clone());
                    }
                    self.pantheon.logos.known.insert(id, Logo { icon, image });
                }
                Err(reason) => {
                    let note = format!("Logo not saved · {}", short_reason(&reason));
                    self.pantheon.logos.note = Some((id, note));
                }
            },
        }
    }

    fn write_logo(&mut self, id: String, picture: Option<Vec<u8>>, cx: &mut Context<Self>) {
        self.pantheon.logos.note = None;
        let data = picture.as_ref().map(|bytes| STANDARD.encode(bytes));
        let op = LogoOp::Write {
            id: id.clone(),
            image: picture.map(png),
        };
        if !self.call(
            Operation::Pantheon(PantheonOp::Logo(op)),
            SetLogo {
                id: id.clone(),
                data,
            },
            cx,
        ) {
            self.pantheon.logos.note = Some((id, "Offline · logo not saved".into()));
        }
        cx.notify();
    }

    fn pick_logo(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(path) = self
            .fixture_files()
            .and_then(|paths| paths.into_iter().next())
        {
            self.take_logo(id, path, cx);
            return;
        }
        if std::mem::replace(&mut self.pantheon.logos.picking, true) {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as logo".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |app, cx| {
                app.pantheon.logos.picking = false;
                match result {
                    Ok(Ok(paths)) => {
                        if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                            app.take_logo(id, path, cx);
                        }
                    }
                    _ => {
                        app.pantheon.logos.note =
                            Some((id, "Couldn't open the file picker".into()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn take_logo(&mut self, id: String, path: PathBuf, cx: &mut Context<Self>) {
        let read = cx
            .background_executor()
            .spawn(async move { read_picture(&path) });
        cx.spawn(async move |this, cx| {
            let picture = read.await;
            let _ = this.update(cx, |app, cx| match picture {
                Ok(bytes) => app.write_logo(id, Some(bytes), cx),
                Err(reason) => {
                    app.pantheon.logos.note = Some((id, reason));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What stands before a project's name: its logo, else its colour as a dot `dot` pixels wide. Both
    /// sit in the same `size` box, so names line up whichever a project has.
    pub(crate) fn project_badge(
        &self,
        id: &str,
        color: &str,
        dot: f32,
        size: f32,
        palette: Palette,
    ) -> Div {
        let logo = self
            .pantheon
            .project(id)
            .and_then(|project| self.pantheon.logos.image(project));
        let mark = row().flex_none().size(px(size)).justify_center();
        let Some(logo) = logo else {
            return mark.child(project_dot(color, palette).size(px(dot)));
        };
        let color = color.to_owned();
        mark.child(
            img(ImageSource::Image(logo))
                .size_full()
                .rounded(px(size * 0.25))
                .object_fit(ObjectFit::Cover)
                .with_fallback(move || {
                    project_dot(&color, palette)
                        .size(px(dot))
                        .into_any_element()
                }),
        )
    }

    /// A project's heading that opens the project's menu on right click.
    pub(crate) fn with_project_menu(
        &self,
        id: String,
        heading: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .w_full()
            .flex_none()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    app.open_menu(id.clone(), MenuPage::Project, event.position, window, cx);
                }),
            )
            .child(heading)
            .into_any_element()
    }

    /// The project editor's Logo field. Absent on gateways that keep no logos.
    pub(crate) fn logo_field(
        &self,
        project: &Project,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.gateway_features.contains(FEATURE) || project.id.starts_with("new-") {
            return None;
        }
        let has_logo = self.pantheon.logos.image(project).is_some();
        let action = |id: &'static str, label: &'static str| {
            button(id, label, palette)
                .relative()
                .h(px(28.))
                .rounded(px(6.))
                .text_size(crate::theme::scaled(13.))
                .children(probe::region(&self.probe, id, None))
        };
        let (pick, remove) = (project.id.clone(), project.id.clone());
        let note = self
            .pantheon
            .logos
            .note
            .as_ref()
            .filter(|(id, _)| *id == project.id)
            .map(|(_, note)| note.clone());
        let failed = note.is_some();
        let label = if has_logo {
            "Replace…"
        } else {
            "Choose image…"
        };
        Some(
            row()
                .gap(px(12.))
                .child(
                    row()
                        .flex_none()
                        .size(px(44.))
                        .justify_center()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(palette.line)
                        .child(self.project_badge(&project.id, &project.color, 14., 32., palette)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            row()
                                .ml(px(-9.))
                                .gap(px(2.))
                                .child(action("project-logo-pick", label).on_click(cx.listener(
                                    move |app, _, _, cx| app.pick_logo(pick.clone(), cx),
                                )))
                                .when(has_logo, |actions| {
                                    actions.child(
                                        action("project-logo-remove", "Remove")
                                            .text_color(palette.muted)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.write_logo(remove.clone(), None, cx)
                                            })),
                                    )
                                }),
                        )
                        .child(
                            muted(
                                note.unwrap_or_else(|| {
                                    "Shown instead of the color dot, cropped to a square.".into()
                                }),
                                palette,
                            )
                            .text_size(crate::theme::scaled(12.))
                            .when(failed, |line| line.text_color(palette.error)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_SIDE, SIDE, read_picture, square_png};
    use image::DynamicImage;
    use std::path::Path;

    fn picture(width: u32, height: u32) -> Vec<u8> {
        // Red on the left third, blue on the right, green between.
        let pixels = image::RgbaImage::from_fn(width, height, |x, _| match x * 3 / width {
            0 => image::Rgba([255, 0, 0, 255]),
            1 => image::Rgba([0, 255, 0, 255]),
            _ => image::Rgba([0, 0, 255, 255]),
        });
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(pixels)
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut out))
            .unwrap();
        out
    }

    #[test]
    fn a_wide_picture_keeps_its_centre_and_a_small_one_its_size() {
        let logo = square_png(&picture(900, 300)).unwrap();
        let logo = image::load_from_memory(&logo).unwrap().to_rgba8();
        assert_eq!(logo.dimensions(), (SIDE, SIDE));
        assert!(logo.get_pixel(SIDE / 2, SIDE / 2).0[1] > 250);
        assert!(
            logo.get_pixel(4, 4).0[0] < 5,
            "the left third was not cropped away"
        );
        let small = image::load_from_memory(&square_png(&picture(24, 30)).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (24, 24));
    }

    #[test]
    fn what_is_not_a_usable_picture_says_so() {
        let refused = square_png(b"not a picture").unwrap_err();
        assert!(refused.contains("can't read"));
        let refused = square_png(&picture(MAX_SIDE + 1, 1)).unwrap_err();
        assert!(refused.contains("too many pixels"));
        assert!(read_picture(Path::new("/nonexistent/logo.png")).is_err());
    }
}
