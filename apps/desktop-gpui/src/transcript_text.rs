use crate::{
    highlighting::Highlighting,
    probe::{self, Probe},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::transcript::{CodePaint, HighlightRequest};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Uses the same shaped fragments for painting and observation.
pub struct TranscriptText {
    pub value: String,
    pub code: bool,
    pub highlighting: Option<(Entity<Highlighting>, HighlightRequest)>,
    pub paint: Option<Arc<CodePaint>>,
    pub observe: Option<(Probe, String)>,
}

struct Lines {
    fragments: Vec<WrappedLine>,
    height: Pixels,
}

impl TranscriptText {
    fn shape(&self, width: Pixels, window: &Window) -> Lines {
        let style = window.text_style();
        let run = |len, color| TextRun {
            len,
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match self.paint.as_deref() {
            Some(CodePaint::Tokens(spans)) => spans
                .iter()
                .map(|&(len, color)| run(len, color.map_or(style.color, |color| rgb(color).into())))
                .collect(),
            _ => vec![run(self.value.len(), style.color)],
        };
        let fragments: Vec<_> = window
            .text_system()
            .shape_text(
                self.value.clone().into(),
                self.font_size(),
                &runs,
                Some(width.max(px(1.))),
                None,
            )
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let height = fragments
            .iter()
            .map(|line| line.size(self.line_height()).height)
            .fold(px(0.), |sum, line| sum + line);
        Lines { fragments, height }
    }
    fn font_size(&self) -> Pixels {
        px(if self.code {
            11.2
        } else {
            hermes_desktop_gpui::landing::CHAT_TEXT
        })
    }
    fn line_height(&self) -> Pixels {
        px(if self.code {
            11.2 * 1.625
        } else {
            hermes_desktop_gpui::landing::CHAT_LINE
        })
    }
}

impl IntoElement for TranscriptText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for TranscriptText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<WrappedLine>;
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
        _: &mut App,
    ) -> (LayoutId, ()) {
        let text = Self {
            value: self.value.clone(),
            code: self.code,
            highlighting: None,
            paint: self.paint.clone(),
            observe: None,
        };
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        (
            window.request_measured_layout(style, move |known, available, window, _| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    _ => px(320.),
                });
                size(width, text.shape(width, window).height)
            }),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<WrappedLine> {
        if let Some((highlighting, key)) = &self.highlighting
            && bounds.intersects(&window.content_mask().bounds)
        {
            highlighting.update(cx, |model, _| model.request(key));
        }
        self.shape(bounds.size.width, window).fragments
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        lines: &mut Vec<WrappedLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let line_height = self.line_height();
        let mut y = bounds.top();
        for line in lines.iter() {
            let _ = line.paint(
                point(bounds.left(), y),
                line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
            y += line.size(line_height).height;
        }
        if let Some((probe, key)) = &self.observe {
            let mut y = bounds.top();
            let positioned = lines.iter().map(|line| {
                let pos = point(bounds.left(), y);
                y += line.size(line_height).height;
                (pos, line.clone())
            });
            let mut text =
                probe::shaped_text(&self.value, positioned, line_height, self.font_size(), cx);
            if *key == "code"
                && let Some(text) = &mut text
            {
                let colors: BTreeSet<_> = match self.paint.as_deref() {
                    Some(CodePaint::Tokens(spans)) => {
                        spans.iter().filter_map(|&(_, color)| color).collect()
                    }
                    _ => BTreeSet::new(),
                };
                text["syntaxColors"] = serde_json::json!(colors);
            }
            probe.record(key.clone(), bounds, None, text);
        }
    }
}
