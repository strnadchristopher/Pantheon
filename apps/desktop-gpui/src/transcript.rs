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

pub fn is_machine_notice(message: &Message) -> bool {
    matches!(
        message.display_kind.as_deref(),
        Some(
            "model_switch"
                | "internal_notification"
                | "async_delegation_complete"
                | "process_complete"
                | "auto_continue"
                | "personality_switch"
                | "failed_turn"
                | "content_refused"
                | "plugin_card"
        )
    )
}

pub fn quiet_home(messages: &mut Vec<Message>) {
    messages.retain_mut(|message| {
        if matches!(message.role.as_str(), "thinking" | "reasoning")
            || (message.role == "tool" && message.name.as_deref() != Some("clarify"))
            || matches!(
                message.display_kind.as_deref(),
                Some("hidden" | "auto_continue")
            )
            || (message.display_kind.as_deref() == Some("internal_notification")
                && message.display_metadata["notification_category"].as_str() == Some("diagnostic"))
        {
            return false;
        }
        if message.role == "assistant" {
            message.reasoning = None;
            message.reasoning_content = None;
            message.reasoning_details = None;
            message.thinking_duration_s = None;
            message.tool_calls.clear();
            if let Some(serde_json::Value::Array(parts)) = &mut message.content {
                parts.retain(|part| {
                    !matches!(
                        part["type"].as_str(),
                        Some("thinking" | "reasoning" | "redacted_thinking")
                    )
                });
            }
            return !message.text_str().trim().is_empty();
        }
        true
    });
}

pub fn home_activity_noise(kind: &str) -> bool {
    kind.starts_with("tool.")
        || kind.starts_with("reasoning.")
        || kind.starts_with("subagent.")
        || matches!(
            kind,
            "todo.updated" | "agent.terminal.output" | "terminal.close"
        )
}

#[derive(Clone, Copy)]
pub struct HomeTask<'a> {
    pub session: &'a str,
    pub title: &'a str,
    pub phase: &'a str,
}

impl<'a> HomeTask<'a> {
    pub fn from_notice(message: &'a Message) -> Option<Self> {
        let reference = &message.display_metadata["home_task"];
        Some(Self {
            session: reference["session"].as_str().filter(|id| !id.is_empty())?,
            title: reference["title"]
                .as_str()
                .filter(|title| !title.is_empty())?,
            phase: reference["phase"].as_str()?,
        })
    }
}

/// The second line of an active Oracle dispatch's card: what the Thrall is
/// doing, in words. Only `started` and `blocked` cards are shown.
pub fn thrall_status(phase: &str) -> &'static str {
    match phase {
        "blocked" => "Thrall · Needs you",
        _ => "Thrall · Working",
    }
}

pub fn active_home_tasks(messages: &[Message]) -> Vec<HomeTask<'_>> {
    let mut seen = std::collections::HashSet::new();
    let mut active: Vec<_> = messages
        .iter()
        .rev()
        .filter_map(HomeTask::from_notice)
        .filter(|task| seen.insert(task.session) && matches!(task.phase, "started" | "blocked"))
        .collect();
    active.reverse();
    active
}

const MAX_FRAME: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block<'a> {
    Paragraph(&'a str),
    Code { language: &'a str, text: &'a str },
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
    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn dark(&self) -> bool {
        self.dark
    }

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

/// Small offline lexer for installed builds without a prepared Shiki worker.
/// Token spans always partition the original UTF-8 bytes; unknown grammars stay plain.
pub fn fallback_paint(request: &HighlightRequest) -> CodePaint {
    let language = request.language.to_ascii_lowercase();
    if language == "diff" {
        return CodePaint::Tokens(
            request
                .code
                .split_inclusive('\n')
                .map(|line| {
                    let color = if line.starts_with('+') && !line.starts_with("+++") {
                        Some(if request.dark { 0x8fd1a3 } else { 0x176b36 })
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        Some(if request.dark { 0xf0949e } else { 0xb3293d })
                    } else if line.starts_with("@@") {
                        Some(0x6cb6ff)
                    } else {
                        None
                    };
                    (line.len(), color)
                })
                .collect(),
        );
    }
    if !matches!(
        language.as_str(),
        "python"
            | "py"
            | "rust"
            | "rs"
            | "javascript"
            | "js"
            | "typescript"
            | "ts"
            | "tsx"
            | "jsx"
            | "json"
            | "sh"
            | "bash"
            | "shell"
            | "c"
            | "cpp"
            | "go"
    ) {
        return CodePaint::Plain;
    }
    let colors = if request.dark {
        [0x6cb6ff, 0x96d0ff, 0x9da9b5, 0xdcbdfb]
    } else {
        [0x0550ae, 0x0a3069, 0x57606a, 0x8250df]
    };
    let code = &request.code;
    let mut runs = Vec::new();
    let mut offset = 0;
    while offset < code.len() {
        let rest = &code[offset..];
        let first = rest.chars().next().unwrap();
        let (len, color) = if rest.starts_with("//")
            || (first == '#'
                && matches!(language.as_str(), "python" | "py" | "sh" | "bash" | "shell"))
        {
            (rest.find('\n').unwrap_or(rest.len()), Some(colors[2]))
        } else if matches!(first, '\'' | '"' | '`') {
            let mut len = first.len_utf8();
            let mut escaped = false;
            for ch in rest[first.len_utf8()..].chars() {
                len += ch.len_utf8();
                if ch == first && !escaped {
                    break;
                }
                escaped = ch == '\\' && !escaped;
            }
            (len, Some(colors[1]))
        } else if first.is_alphanumeric() || first == '_' {
            let len = rest
                .char_indices()
                .find(|(_, c)| !c.is_alphanumeric() && *c != '_')
                .map_or(rest.len(), |(i, _)| i);
            let token = &rest[..len];
            let color = if first.is_numeric() {
                Some(colors[3])
            } else if matches!(
                token,
                "def"
                    | "return"
                    | "if"
                    | "else"
                    | "elif"
                    | "for"
                    | "while"
                    | "in"
                    | "import"
                    | "from"
                    | "class"
                    | "with"
                    | "as"
                    | "try"
                    | "except"
                    | "raise"
                    | "pass"
                    | "fn"
                    | "let"
                    | "mut"
                    | "pub"
                    | "impl"
                    | "struct"
                    | "enum"
                    | "use"
                    | "match"
                    | "const"
                    | "function"
                    | "async"
                    | "await"
                    | "export"
                    | "new"
                    | "var"
                    | "interface"
                    | "True"
                    | "False"
                    | "None"
                    | "true"
                    | "false"
                    | "null"
                    | "echo"
            ) {
                Some(colors[0])
            } else {
                None
            };
            (len, color)
        } else {
            (first.len_utf8(), None)
        };
        if let Some((previous_len, previous_color)) = runs.last_mut().filter(|(_, c)| *c == color) {
            *previous_len += len;
            let _ = previous_color;
        } else {
            runs.push((len, color));
        }
        offset += len;
    }
    CodePaint::Tokens(runs)
}

pub fn run_fallback_highlighter(
    requests: mpsc::Receiver<HighlightRequest>,
    results: async_channel::Sender<(HighlightRequest, CodePaint)>,
) {
    for key in requests {
        let paint = fallback_paint(&key);
        if results.send_blocking((key, paint)).is_err() {
            break;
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
        .filter_map(|message| {
            Some((
                message.row_id?,
                (message.duration_s, message.thinking_duration_s),
            ))
        })
        .collect();
    for message in current
        .iter_mut()
        .filter(|message| message.role == "assistant")
    {
        let measured = message.row_id.and_then(|id| durations.get(&id).copied());
        message.duration_s = measured.and_then(|value| value.0);
        message.thinking_duration_s = message
            .thinking_duration_s
            .or(measured.and_then(|value| value.1));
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
    fn home_replay_keeps_words_controls_and_task_links() {
        let mut rows: Vec<Message> = serde_json::from_value(serde_json::json!([
            {"role": "user", "content": "Please verify the build."},
            {"role": "assistant", "reasoning": "Private thinking"},
            {"role": "tool", "name": "session_search", "text": "Recall results"},
            {"role": "tool", "name": "clarify", "text": "Which build?"},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "Private multipart thinking"},
                {"type": "text", "text": "I started the verification."}
            ]},
            {"role": "assistant", "text": "The connection failed.", "display_kind": "failed_turn"},
            {"role": "assistant", "text": "Task started.", "display_metadata": {
                "home_task": {"session": "task", "title": "Verify build", "phase": "started"}
            }}
        ]))
        .unwrap();
        quiet_home(&mut rows);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].role, "user");
        assert_eq!(rows[1].name.as_deref(), Some("clarify"));
        assert_eq!(rows[2].text(), "I started the verification.");
        assert!(rows[2].reasoning_text().is_empty());
        assert!(is_machine_notice(&rows[3]));
        assert_eq!(active_home_tasks(&rows)[0].session, "task");
        assert!(!crate::activity_state::visible_indices(&rows, false).contains(&4));
        let mut outcome = rows[4].clone();
        outcome.display_metadata["home_task"]["phase"] = "finished".into();
        rows.push(outcome);
        assert!(active_home_tasks(&rows).is_empty());
        assert_eq!(thrall_status("started"), "Thrall · Working");
        assert_eq!(thrall_status("blocked"), "Thrall · Needs you");
        assert!(home_activity_noise("reasoning.delta"));
        assert!(!home_activity_noise("approval.request"));
        assert!(!home_activity_noise("message.complete"));
    }

    #[test]
    fn measured_thinking_survives_final_row_hydration_without_inventing_history_times() {
        let mut live = Message::plain("assistant", "Ready".into());
        live.row_id = Some(43);
        live.thinking_duration_s = Some(12);
        let mut rows: Vec<Message> = serde_json::from_str(r#"[{"role":"assistant","row_id":42,"reasoning":"Earlier"},{"role":"assistant","row_id":43,"reasoning":"Checked"}]"#).unwrap();
        retain_elapsed(&[live], &mut rows);
        assert_eq!(rows[0].thinking_duration_s, None);
        assert_eq!(rows[1].thinking_duration_s, Some(12));
    }

    #[test]
    fn diff_highlighting_distinguishes_added_removed_and_context_lines() {
        let request = HighlightRequest::bounded(
            "--- a.rs\n+++ b.rs\n@@ -1 +1 @@\n-old\n+new\n context\n",
            "diff",
            true,
        )
        .unwrap();
        let CodePaint::Tokens(runs) = fallback_paint(&request) else {
            panic!()
        };
        assert_eq!(runs.iter().map(|r| r.0).sum::<usize>(), request.code.len());
        assert_ne!(runs[3].1, runs[4].1);
        assert!(runs[5].1.is_none());
    }

    #[test]
    fn offline_highlighting_preserves_unicode_bytes_in_both_themes() {
        let code = "def ready(é):\n    # review\n    return 'café' == True\n";
        for dark in [true, false] {
            let request = HighlightRequest::bounded(code, "python", dark).unwrap();
            let CodePaint::Tokens(runs) = fallback_paint(&request) else {
                panic!()
            };
            assert_eq!(runs.iter().map(|r| r.0).sum::<usize>(), code.len());
            assert!(
                runs.iter()
                    .filter_map(|r| r.1)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    >= 3
            );
            let mut offset = 0;
            for (len, _) in runs {
                offset += len;
                assert!(code.is_char_boundary(offset));
            }
        }
        assert_eq!(
            fallback_paint(&HighlightRequest::bounded(code, "unknown", true).unwrap()),
            CodePaint::Plain
        );
    }

    #[test]
    fn backend_notices_never_take_the_user_bubble_path() {
        for kind in [
            "model_switch",
            "internal_notification",
            "async_delegation_complete",
            "process_complete",
            "auto_continue",
            "personality_switch",
            "failed_turn",
            "content_refused",
            "plugin_card",
        ] {
            let mut row = Message::plain("user", "Machine result".into());
            row.display_kind = Some(kind.into());
            assert!(is_machine_notice(&row), "{kind}");
        }
        assert!(!is_machine_notice(&Message::plain(
            "user",
            "My prompt".into()
        )));
    }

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

/// Linear alpha falloff for content, never a painted colour overlay.
pub fn edge_alpha(distance: f32) -> f32 {
    (distance / 40.).clamp(0., 1.)
}

#[cfg(test)]
mod edge_tests {
    #[test]
    fn only_content_inside_the_top_forty_pixels_fades() {
        assert_eq!(super::edge_alpha(-10.), 0.);
        assert_eq!(super::edge_alpha(0.), 0.);
        assert_eq!(super::edge_alpha(20.), 0.5);
        assert_eq!(super::edge_alpha(40.), 1.);
        assert_eq!(super::edge_alpha(400.), 1.);
    }
}

#[path = "transcript_tool.rs"]
pub mod tool;

#[path = "transcript_thinking.rs"]
pub mod thinking;
