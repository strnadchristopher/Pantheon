//! Test-only render measurements. No screenshot pixels or interaction verdicts are produced here.
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    rc::Rc,
    time::Instant,
};

pub fn rect(bounds: Bounds<Pixels>) -> [i64; 4] {
    [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(|value| units(value))
}
pub fn units(value: Pixels) -> i64 {
    (f32::from(value) * 64.).round() as i64
}

#[derive(Clone)]
pub struct Probe {
    path: PathBuf,
    reply: Rc<(String, String)>,
    anchors: Rc<RefCell<BTreeMap<String, Value>>>,
    motion_trace: Option<Rc<RefCell<(Instant, File)>>>,
}

pub struct Control {
    pub role: &'static str,
    pub name: String,
    pub focus: FocusHandle,
    pub disabled: bool,
}

impl Control {
    pub fn report(&self, window: &Window) -> Value {
        json!({"role": self.role, "name": self.name,
            "focused": self.focus.is_focused(window) && window.is_window_active(),
            "disabled": self.disabled})
    }
}

impl Probe {
    pub fn new(path: PathBuf, content: &std::path::Path) -> std::io::Result<Self> {
        #[derive(serde::Deserialize)]
        struct Content {
            partial: String,
            tail: String,
        }
        let content: Content =
            serde_json::from_slice(&std::fs::read(content)?).map_err(std::io::Error::other)?;
        // An existing trace file next to the observation opts in to recording
        // every workspace paint. The motion driver creates it in its private dir.
        let motion_trace = OpenOptions::new()
            .append(true)
            .open(path.with_extension("motion.jsonl"))
            .ok()
            .map(|file| Rc::new(RefCell::new((Instant::now(), file))));
        Ok(Self {
            path,
            motion_trace,
            reply: Rc::new((content.partial, content.tail)),
            anchors: Default::default(),
        })
    }

    /// Hold the 80 ms composer frame for a deterministic screenshot on a slow compositor.
    /// A Probe is constructed only by the explicit isolated observation fixture.
    pub(crate) fn hold_composer_height(&self) -> bool {
        self.path
            .with_extension("composer-animation-hold")
            .is_file()
    }

    /// Freeze each caret glide this many ms after it starts, for a mid-glide capture.
    pub(crate) fn hold_caret_motion(&self) -> Option<std::time::Duration> {
        let ms = std::fs::read_to_string(self.path.with_extension("caret-animation-hold")).ok()?;
        ms.trim().parse().ok().map(std::time::Duration::from_millis)
    }

    /// Show Pantheon's icon contact sheet over the window.
    pub(crate) fn show_icon_sheet(&self) -> bool {
        self.path.with_extension("icon-sheet").is_file()
    }

    /// Freeze each board card's motion this many ms after it starts, for a mid-slide capture.
    pub(crate) fn hold_board_card_motion(&self) -> Option<std::time::Duration> {
        let ms =
            std::fs::read_to_string(self.path.with_extension("board-card-animation-hold")).ok()?;
        ms.trim().parse().ok().map(std::time::Duration::from_millis)
    }

    /// Freeze the sidebar halfway through its slide for a mid-motion capture.
    pub(crate) fn hold_sidebar_motion(&self) -> bool {
        self.path.with_extension("sidebar-animation-hold").is_file()
    }

    pub(crate) fn release_frame(&self) -> Option<f32> {
        let ms = std::fs::read_to_string(self.path.with_extension("strike-ms"))
            .ok()?
            .trim()
            .parse::<u16>()
            .ok()?;
        (ms < 400).then_some(ms as f32 / 400.)
    }

    pub fn reply_target(&self, text: &str) -> bool {
        text == self.reply.0 || text == self.reply.1
    }

    pub fn begin(&self) {
        self.anchors.borrow_mut().clear();
    }

    pub fn record(
        &self,
        key: String,
        bounds: Bounds<Pixels>,
        ax: Option<Value>,
        text: Option<Value>,
    ) {
        if bounds.size.width > px(0.) && bounds.size.height > px(0.) {
            self.anchors
                .borrow_mut()
                .insert(key, json!({"rect": rect(bounds), "ax": ax, "text": text}));
        }
    }

    pub fn region(&self, key: impl Into<String>, control: Option<Control>) -> Canvas<()> {
        let probe = self.clone();
        let key = key.into();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                probe.record(
                    key,
                    bounds,
                    control.map(|control| control.report(window)),
                    None,
                );
            },
        )
        .absolute()
        .inset_0()
    }

    pub fn publish(&self, state: Value, window: &Window) {
        let viewport = window.viewport_size();
        let frame = json!({"state": state, "viewport": [f32::from(viewport.width).round() as u32,
            f32::from(viewport.height).round() as u32], "anchors": *self.anchors.borrow()});
        if let Some(trace) = &self.motion_trace {
            let (start, file) = &mut *trace.borrow_mut();
            let anchors = self.anchors.borrow();
            let rects: BTreeMap<_, _> = anchors
                .iter()
                .filter_map(|(key, anchor)| {
                    (key.starts_with("session-pane/")
                        || matches!(key.as_str(), "rightbar-panel" | "plugin-workspace"))
                    .then_some((key, &anchor["rect"]))
                })
                .collect();
            let sample = json!({
                "ms": start.elapsed().as_secs_f64() * 1000.,
                "moving": state["motion"],
                "rects": rects,
            });
            let _ = writeln!(file, "{sample}");
        }
        let temp = self.path.with_extension("next");
        if std::fs::write(&temp, frame.to_string()).is_ok() {
            let _ = std::fs::rename(temp, &self.path);
        }
    }
}

pub fn region(
    probe: &Option<Probe>,
    key: impl Into<String>,
    control: Option<Control>,
) -> Option<AnyElement> {
    probe
        .as_ref()
        .map(|probe| probe.region(key, control).into_any_element())
}

pub fn shaped_text(
    text: &str,
    lines: impl Iterator<Item = (Point<Pixels>, WrappedLine)>,
    line_height: Pixels,
    font_size: Pixels,
    cx: &App,
) -> Option<Value> {
    let mut fonts = BTreeSet::new();
    let mut faces = BTreeSet::new();
    let mut rects = Vec::new();
    for (pos, line) in lines {
        let runs = line.runs();
        let last = line
            .position_for_index(line.len(), line_height)
            .unwrap_or_default();
        let breaks = line.wrap_boundaries().iter().filter_map(|boundary| {
            runs.get(boundary.run_ix)?
                .glyphs
                .get(boundary.glyph_ix)
                .map(|glyph| glyph.index)
        });
        for run in runs {
            let font = cx.text_system().get_font_for_id(run.font_id)?;
            faces.insert(format!(
                "{} {:?} {:?}",
                font.family, font.weight, font.style
            ));
            fonts.insert(font.family.to_string());
        }
        let mut y = pos.y;
        for index in breaks {
            let end = line.position_for_index(index.saturating_sub(1), line_height)?;
            rects.push(rect(Bounds::new(point(pos.x, y), size(end.x, line_height))));
            y += line_height;
        }
        rects.push(rect(Bounds::new(
            point(pos.x, y),
            size(last.x, line_height),
        )));
    }
    if fonts.is_empty() || rects.is_empty() {
        return None;
    }
    Some(
        json!({"value": text, "fonts": fonts, "faces":faces, "size": units(font_size), "lineRects": rects}),
    )
}
