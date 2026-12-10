use crate::wire::Message;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::Stdio,
    sync::mpsc,
    time::Instant,
};

const MAX_FRAME: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block<'a> {
    Paragraph(&'a str),
    Code { language: &'a str, text: &'a str },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedBlock {
    Paragraph(String),
    Code { language: String, text: String },
}

impl OwnedBlock {
    pub fn as_block(&self) -> Block<'_> {
        match self {
            Self::Paragraph(text) => Block::Paragraph(text),
            Self::Code { language, text } => Block::Code { language, text },
        }
    }
}

pub fn parse_owned_blocks(text: &str) -> Vec<OwnedBlock> {
    blocks(text)
        .into_iter()
        .map(|block| match block {
            Block::Paragraph(text) => OwnedBlock::Paragraph(text.to_owned()),
            Block::Code { language, text } => OwnedBlock::Code {
                language: language.to_owned(),
                text: text.to_owned(),
            },
        })
        .collect()
}

pub fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut blocks = Vec::new();
    let mut fence: Option<(char, usize, &str)> = None;
    let mut start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let end = offset + line.len();
        if let Some((marker, count, info)) = fence {
            if fence_info(line).is_some_and(|(ch, len, tail)| {
                ch == marker && len >= count && tail.trim().is_empty()
            }) {
                push_code(&mut blocks, info, &text[start..offset]);
                fence = None;
                start = end;
            }
        } else if let Some((marker, count, info)) = fence_info(line) {
            if marker != '`' || !info.contains('`') {
                push_prose(&mut blocks, &text[start..offset]);
                fence = Some((marker, count, info));
                start = end;
            }
        }
        offset = end;
    }
    if let Some((_, _, info)) = fence {
        push_code(&mut blocks, info, &text[start..]);
    } else {
        push_prose(&mut blocks, &text[start..]);
    }
    blocks
}

fn fence_info(line: &str) -> Option<(char, usize, &str)> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let marker = rest.chars().next().filter(|ch| matches!(ch, '`' | '~'))?;
    let width = rest.bytes().take_while(|&ch| ch == marker as u8).count();
    (width >= 3).then(|| (marker, width, &rest[width..]))
}

fn push_prose<'a>(blocks: &mut Vec<Block<'a>>, text: &'a str) {
    blocks.extend(
        text.split("\n\n")
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(Block::Paragraph),
    );
}

fn push_code<'a>(blocks: &mut Vec<Block<'a>>, info: &'a str, text: &'a str) {
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if !text.trim().is_empty() {
        blocks.push(Block::Code {
            language: info.split_whitespace().next().unwrap_or(""),
            text,
        });
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HighlightRequest {
    pub code: String,
    language: String,
    dark: bool,
}

impl HighlightRequest {
    pub fn bounded(code: &str, language: &str, dark: bool) -> Option<Self> {
        // Electron counts UTF-16 units and includes the first line in the budget.
        if code.encode_utf16().take(150_001).count() > 150_000
            || code.split('\n').take(3_001).count() > 3_000
        {
            return None;
        }
        Some(Self {
            code: code.into(),
            language: language.into(),
            dark,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CodePaint {
    Plain,
    Prose,
    Tokens(Vec<(usize, Option<u32>)>),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum WorkerPaint {
    Plain,
    Prose,
    Tokens {
        lines: Vec<Vec<(String, Option<String>)>>,
    },
}

impl CodePaint {
    pub fn from_frame(code: &str, frame: &str) -> Self {
        match serde_json::from_str(frame) {
            Ok(WorkerPaint::Prose) => Self::Prose,
            Ok(WorkerPaint::Tokens { lines }) => {
                token_runs(code, lines).map_or(Self::Plain, Self::Tokens)
            }
            _ => Self::Plain,
        }
    }
}

fn token_runs(
    code: &str,
    lines: Vec<Vec<(String, Option<String>)>>,
) -> Option<Vec<(usize, Option<u32>)>> {
    let mut rest = code;
    let mut runs = Vec::new();
    for (index, line) in lines.into_iter().enumerate() {
        if index != 0 {
            // Shiki splits CRLF as a line ending. GPUI splits on LF and uses byte lengths.
            let ending = if rest.starts_with('\r') { "\r\n" } else { "\n" };
            rest = rest.strip_prefix(ending)?;
            runs.push((ending.len(), None));
        }
        for (text, color) in line {
            rest = rest.strip_prefix(&text)?;
            let rgb = color
                .as_deref()
                .and_then(|color| color.strip_prefix('#'))
                .filter(|hex| hex.len() == 6)
                .and_then(|hex| u32::from_str_radix(hex, 16).ok());
            if !text.is_empty() {
                runs.push((text.len(), rgb));
            }
        }
    }
    rest.is_empty().then_some(runs)
}

#[derive(Default)]
pub struct TurnClock(Option<(u64, Instant)>);

impl TurnClock {
    pub fn start(&mut self, observation: Option<(u64, Instant)>) {
        if let Some((generation, _)) = observation
            && self.0.is_none_or(|(started, _)| started != generation)
        {
            self.0 = observation;
        }
    }

    pub fn finish(&mut self, observation: Option<(u64, Instant)>, completed: bool) -> Option<u64> {
        let (started, start) = self.0.take()?;
        let (finished, finish) = observation?;
        if !completed || started != finished {
            return None;
        }
        let elapsed = finish.checked_duration_since(start)?;
        Some((elapsed.as_secs_f64().round() as u64).max(1))
    }
}

pub fn elapsed_label(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// Carry measured time across hydration only when the gateway names the same row.
pub fn retain_elapsed(previous: &[Message], current: &mut [Message]) {
    let durations: BTreeMap<_, _> = previous
        .iter()
        .filter_map(|message| Some((message.row_id?, message.duration_s?)))
        .collect();
    for message in current
        .iter_mut()
        .filter(|message| message.role == "assistant")
    {
        message.duration_s = message.row_id.and_then(|id| durations.get(&id).copied());
    }
}

pub fn run_highlighter(
    worker: PathBuf,
    requests: mpsc::Receiver<HighlightRequest>,
    results: async_channel::Sender<(HighlightRequest, CodePaint)>,
) -> std::io::Result<()> {
    let Ok(first) = requests.recv() else {
        return Ok(());
    };
    let mut command = crate::local_runtime::command("node");
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let mut child = command
        .arg("--")
        .arg(worker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped worker input");
    let mut output = BufReader::new(child.stdout.take().expect("piped worker output"));
    let exchange = || -> std::io::Result<()> {
        for key in std::iter::once(first).chain(requests) {
            serde_json::to_writer(&mut input, &key)?;
            input.write_all(b"\n")?;
            input.flush()?;
            let mut frame = String::new();
            (&mut output).take(MAX_FRAME).read_line(&mut frame)?;
            if !frame.ends_with('\n') {
                break;
            }
            let paint = CodePaint::from_frame(&key.code, &frame);
            if results.send_blocking((key, paint)).is_err() {
                break;
            }
        }
        Ok(())
    };
    let result = exchange();
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn fences_keep_language_and_payload_without_eating_nested_markers() {
        assert_eq!(
            blocks("Intro\n\n````sh title\r\n  echo hi\r\n```\r\n\r\n````\n~~~\n \n~~~\nEnd"),
            [
                Block::Paragraph("Intro"),
                Block::Code {
                    language: "sh",
                    text: "  echo hi\r\n```\r\n"
                },
                Block::Paragraph("End"),
            ]
        );
        assert_eq!(
            blocks("~~~python\nprint('é')"),
            [Block::Code {
                language: "python",
                text: "print('é')"
            }]
        );
    }

    #[test]
    fn syntax_budget_and_runs_preserve_the_source() {
        assert!(HighlightRequest::bounded(&"🙂".repeat(75_000), "sh", true).is_some());
        assert!(HighlightRequest::bounded(&"🙂".repeat(75_001), "sh", true).is_none());
        assert!(HighlightRequest::bounded(&"\n".repeat(3_000), "sh", true).is_none());
        let frame = r##"{"kind":"tokens","lines":[[["é","#96D0FF"]],[],[["💡",null]]]}"##;
        assert_eq!(
            CodePaint::from_frame("é\r\n\n💡", frame),
            CodePaint::Tokens(vec![(2, Some(0x96D0FF)), (2, None), (1, None), (4, None)])
        );
        assert_eq!(CodePaint::from_frame("different", frame), CodePaint::Plain);
    }

    #[test]
    fn elapsed_requires_the_live_pair_and_uses_electron_rounding() {
        let start = Instant::now();
        let finish = start + Duration::from_millis(61_500);
        let mut clock = TurnClock::default();
        assert_eq!(clock.finish(Some((1, finish)), true), None);
        clock.start(Some((1, start)));
        clock.start(Some((1, finish))); // Duplicate start within the same execution.
        assert_eq!(
            clock
                .finish(Some((1, finish)), true)
                .map(elapsed_label)
                .as_deref(),
            Some("1:02")
        );
        clock.start(Some((1, start)));
        assert_eq!(
            clock.finish(Some((1, start + Duration::from_millis(30))), true),
            Some(1)
        );
        clock.start(Some((1, start)));
        assert_eq!(clock.finish(None, true), None);
        clock.start(Some((1, start)));
        assert_eq!(clock.finish(Some((1, finish)), false), None);
        assert_eq!(clock.finish(Some((1, finish)), true), None);
        clock.start(Some((1, start)));
        assert_eq!(clock.finish(Some((2, finish)), true), None);
    }

    #[test]
    fn snapshot_reuses_elapsed_by_row_identity_only() {
        let mut live = Message::plain("assistant", "Repeated reply".into());
        live.row_id = Some(43);
        live.duration_s = Some(2);
        let mut rows: Vec<Message> = serde_json::from_str(
            r#"[{"role":"assistant","row_id":42,"text":"Repeated reply"},
            {"role":"assistant","row_id":43,"text":"Repeated reply"},
            {"role":"assistant","duration_s":12,"text":"Repeated reply"}]"#,
        )
        .unwrap();
        retain_elapsed(&[live], &mut rows);
        assert_eq!(
            rows.iter().map(|row| row.duration_s).collect::<Vec<_>>(),
            [None, Some(2), None]
        );
    }
}
