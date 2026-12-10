//! Reuse settled wrapped rows when typing changes the tail of a paragraph.
//! The final old row always reflows, so appending never invents a line break.
use super::*;

fn slice_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut offset = 0;
    runs.iter()
        .filter_map(|run| {
            let start = offset;
            offset += run.len;
            let len = range.end.min(offset).saturating_sub(range.start.max(start));
            (len > 0).then(|| {
                let mut part = run.clone();
                part.len = len;
                part
            })
        })
        .collect()
}

fn row(
    source: &VisualLine,
    display: Range<usize>,
    runs: Vec<TextRun>,
    shaped: WrappedLine,
) -> VisualLine {
    let raw_start = if display.start == 0 {
        0
    } else {
        source.projection.raw_index(display.start)
    };
    let projection = markdown::Projection {
        text: source.projection.text[display.clone()].into(),
        raw: source.projection.raw[display.start..=display.end]
            .iter()
            .map(|i| i - raw_start)
            .collect(),
        styles: source.projection.styles[display.clone()].into(),
    };
    let block = if display.start > 0
        && matches!(
            source.block,
            markdown::Block::List | markdown::Block::Ordered | markdown::Block::Task { .. }
        ) {
        markdown::Block::Prose
    } else {
        source.block.clone()
    };
    VisualLine {
        start: source.start + raw_start,
        shaped,
        top: px(0.),
        line_height: source.line_height,
        font_size: source.font_size,
        projection,
        block,
        inset: source.inset,
        runs,
    }
}

pub(super) fn shape_rows(
    source: VisualLine,
    runs: &[TextRun],
    previous: &[VisualLine],
    width: Pixels,
    window: &Window,
    shaped_count: &mut usize,
) -> Vec<VisualLine> {
    let width = (width - source.inset).max(px(1.));
    let mut result = Vec::new();
    let mut start = 0;
    for old in previous.iter().take(previous.len().saturating_sub(1)) {
        let end = start + old.projection.text.len();
        if old.projection.text.is_empty()
            || source.projection.text.get(start..end) != Some(&old.projection.text)
            || source.projection.styles.get(start..end) != Some(old.projection.styles.as_slice())
        {
            break;
        }
        let runs = slice_runs(runs, start..end);
        if old.runs != runs || old.font_size != source.font_size || old.inset != source.inset {
            break;
        }
        let candidate = row(&source, start..end, runs, old.shaped.clone());
        if candidate.block != old.block {
            break;
        }
        result.push(candidate);
        start = end;
    }
    let tail = &source.projection.text[start..];
    let tail_runs = slice_runs(runs, start..source.projection.text.len());
    let shaped = window
        .text_system()
        .shape_text(
            tail.to_owned().into(),
            source.font_size,
            &tail_runs,
            Some(width),
            None,
        )
        .ok()
        .and_then(|lines| lines.into_iter().next())
        .unwrap_or_default();
    let mut boundaries = vec![0];
    let font_runs = shaped.runs();
    boundaries.extend(shaped.wrap_boundaries().iter().filter_map(|boundary| {
        font_runs
            .get(boundary.run_ix)?
            .glyphs
            .get(boundary.glyph_ix)
            .map(|glyph| glyph.index)
    }));
    boundaries.push(tail.len());
    for pair in boundaries.windows(2) {
        let range = start + pair[0]..start + pair[1];
        let row_runs = slice_runs(runs, range.clone());
        let text: SharedString = source.projection.text[range.clone()].to_owned().into();
        let shaped_row = if boundaries.len() == 2 {
            shaped.clone()
        } else {
            window
                .text_system()
                .shape_text(text, source.font_size, &row_runs, Some(width), None)
                .ok()
                .and_then(|lines| lines.into_iter().next())
                .unwrap_or_default()
        };
        *shaped_count += 1;
        result.push(row(&source, range, row_runs, shaped_row));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{row, slice_runs};
    use crate::editor::{layout::VisualLine, markdown};
    use gpui::{TextRun, WrappedLine, font, px, white};
    #[test]
    fn wrapped_row_projection_retains_utf8_source_offsets() {
        let text = "**é🙂** and text";
        let parsed = markdown::parse_line(text, &mut None);
        let source = VisualLine {
            start: 37,
            shaped: WrappedLine::default(),
            top: px(0.),
            line_height: px(22.),
            font_size: px(14.),
            projection: markdown::Projection::new(text, &parsed, None, 0..0),
            block: markdown::Block::Prose,
            inset: px(0.),
            runs: Vec::new(),
        };
        let part = row(&source, 2..6, Vec::new(), WrappedLine::default());
        assert_eq!(part.projection.text, "🙂");
        assert_eq!(part.start + part.projection.raw_index(0), 41);
        assert_eq!(part.start + part.projection.raw_index(4), 47);
    }
    #[test]
    fn row_runs_partition_the_requested_byte_range() {
        let run = TextRun {
            len: 3,
            font: font("Pantheon Editor"),
            color: white(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = vec![run.clone(), TextRun { len: 8, ..run }];
        assert_eq!(
            slice_runs(&runs, 2..7)
                .iter()
                .map(|r| r.len)
                .collect::<Vec<_>>(),
            vec![1, 4]
        );
    }
}
