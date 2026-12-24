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

/// Where a dispatched task stands, as its notice reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Started,
    Blocked,
    Completed,
    Attention,
    /// The run ended before its outcome could be confirmed.
    Unconfirmed,
    NotStarted,
    /// An older notice that finished without a recognizable outcome.
    Finished,
}

impl TaskState {
    pub fn status(self) -> &'static str {
        match self {
            Self::Started => "Task started",
            Self::Blocked => "Needs your input",
            Self::Completed => "Task completed",
            Self::Attention => "Needs attention",
            Self::Unconfirmed => "Outcome unconfirmed",
            Self::NotStarted => "Couldn't start",
            Self::Finished => "Task finished",
        }
    }

    /// What the card says when there is no recap to show.
    pub fn fallback(self) -> Option<&'static str> {
        match self {
            Self::Blocked => Some("Waiting for your answer in its session."),
            Self::Unconfirmed => {
                Some("It stopped before its outcome could be confirmed. Review it before retrying.")
            }
            Self::NotStarted => Some("The task could not be started."),
            Self::Attention => Some("It ended without completing. The report is in its session."),
            Self::Started | Self::Completed | Self::Finished => None,
        }
    }

    pub fn succeeded(self) -> bool {
        self == Self::Completed
    }
}

/// A pull request the task opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub url: String,
    pub number: u64,
    /// The task's own call created it (the gateway's record), not just a link in its reply.
    pub opened: bool,
}

impl PullRequest {
    pub fn parse(url: &str) -> Option<Self> {
        let rest = url.strip_prefix("https://github.com/")?;
        let mut parts = rest.split('/');
        let (owner, repo, pull) = (parts.next()?, parts.next()?, parts.next()?);
        let digits: String = parts
            .next()?
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if owner.is_empty() || repo.is_empty() || pull != "pull" || digits.is_empty() {
            return None;
        }
        let number = digits.parse().ok()?;
        Some(Self {
            url: format!("https://github.com/{owner}/{repo}/pull/{number}"),
            number,
            opened: false,
        })
    }
}

/// Everything a task notice card shows, from the notice's structured outcome. Older notices
/// carried only text: their outcome is read from the gateway's fixed headings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskNotice {
    pub session: String,
    pub title: String,
    pub state: TaskState,
    pub recap: Option<String>,
    pub pr: Option<PullRequest>,
    /// A Project Manager note: what the thread asks the person (`project-manager-v1`).
    pub question: Option<String>,
    /// The board card the thread runs on, when the note names it.
    pub card: Option<String>,
}

const RECAP_MAX: usize = 96;
/// The gateway's cap on a note's question; a longer one is cut, never dropped (it is a question
/// the person must answer).
const QUESTION_MAX: usize = 280;
const NOT_CONFIRMED: &str = "stopped before its outcome could be confirmed";

impl TaskNotice {
    pub fn from_message(message: &Message) -> Option<Self> {
        let task = HomeTask::from_notice(message)?;
        let meta = &message.display_metadata["home_task"];
        let text = message.text();
        let body = text
            .strip_prefix(task.title)
            .and_then(|rest| rest.trim_start().strip_prefix('—'))
            .unwrap_or(&text)
            .trim();
        let (legacy, summary) = legacy_outcome(task.phase, body);
        let state = match meta["outcome"].as_str() {
            Some("completed") => TaskState::Completed,
            Some("attention") => TaskState::Attention,
            Some("unconfirmed") => TaskState::Unconfirmed,
            Some("not_started") => TaskState::NotStarted,
            _ => legacy,
        };
        let structured = meta["outcome"].is_string();
        let recap = match meta["recap"].as_str() {
            // An oversized recap is dropped rather than cut mid-sentence.
            Some(line) => {
                plain(line).filter(|line| !line.is_empty() && line.chars().count() <= RECAP_MAX)
            }
            // A structured notice without a recap has none; an old one may lead with one.
            None if !structured && matches!(state, TaskState::Completed | TaskState::Attention) => {
                recap(summary)
            }
            None => None,
        };
        let pr = match meta["pr"].as_str() {
            // The gateway records only a pull request the task's own call created.
            Some(url) => PullRequest::parse(url).map(|pr| PullRequest { opened: true, ..pr }),
            None if !structured => summary
                .match_indices("https://github.com/")
                .find_map(|(at, _)| PullRequest::parse(&summary[at..])),
            None => None,
        };
        // The card links the PR itself, so the recap does not say it twice.
        let recap = match &pr {
            Some(_) => recap.and_then(|line| without_pr_mentions(&line)),
            None => recap,
        };
        let question = meta["question"]
            .as_str()
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|text| !text.is_empty())
            .map(|text| {
                if text.chars().count() <= QUESTION_MAX {
                    return text;
                }
                let mut cut: String = text.chars().take(QUESTION_MAX - 1).collect();
                cut.push('…');
                cut
            });
        let card = meta["card"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        Some(Self {
            session: task.session.to_owned(),
            title: task.title.to_owned(),
            state,
            recap,
            pr,
            question,
            card,
        })
    }
}

/// A recap without the clauses that only report a pull request ("Sidebar reordered, PR #86
/// opened" → "Sidebar reordered"). `None` when nothing else is left.
fn without_pr_mentions(line: &str) -> Option<String> {
    const SEPARATORS: [&str; 6] = [" · ", ", ", "; ", " — ", " – ", " and "];
    let mentions_pr = |clause: &str| {
        let lower = clause.to_lowercase();
        lower.contains("pull request")
            || lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| matches!(word, "pr" | "prs"))
    };
    let mut kept = String::new();
    let mut rest = line;
    let mut separator = "";
    loop {
        let next = SEPARATORS
            .iter()
            .filter_map(|sep| rest.find(sep).map(|at| (at, *sep)))
            .min_by_key(|(at, _)| *at);
        let (clause, following) = match next {
            Some((at, sep)) => (&rest[..at], Some((sep, &rest[at + sep.len()..]))),
            None => (rest, None),
        };
        if !clause.trim().is_empty() && !mentions_pr(clause) {
            if !kept.is_empty() {
                kept.push_str(separator);
            }
            kept.push_str(clause.trim());
        }
        let Some((sep, after)) = following else { break };
        separator = sep;
        rest = after;
    }
    let kept = kept.trim_end_matches(['.', ',', ';']).trim().to_owned();
    (!kept.is_empty()).then_some(kept)
}

fn legacy_outcome<'a>(phase: &str, body: &'a str) -> (TaskState, &'a str) {
    match phase {
        "started" => return (TaskState::Started, ""),
        "blocked" => return (TaskState::Blocked, ""),
        _ => {}
    }
    if let Some(rest) = body.strip_prefix("Task completed.") {
        (TaskState::Completed, rest.trim())
    } else if let Some(rest) = body.strip_prefix("Task needs attention.") {
        (TaskState::Attention, rest.trim())
    } else if body.contains(NOT_CONFIRMED) {
        (TaskState::Unconfirmed, "")
    } else if body.contains("could not be started") {
        (TaskState::NotStarted, "")
    } else {
        (TaskState::Finished, "")
    }
}

/// Text without Markdown emphasis, code ticks, headings, link targets or bare URLs. A GenUI
/// directive or media line has no text to show.
fn plain(text: &str) -> Option<String> {
    let text = text.trim_start();
    if text.starts_with("::") || text.starts_with("MEDIA:") {
        return None;
    }
    let text = text.trim_start_matches('#').trim_start();
    let text = ["- ", "* ", "+ ", "> "]
        .iter()
        .find_map(|marker| text.strip_prefix(marker))
        .unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if rest.starts_with("http://") || rest.starts_with("https://") {
            rest = &rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..];
            continue;
        }
        if let Some(label_end) = rest.strip_prefix('[').and_then(|r| r.find("](")) {
            let after = &rest[label_end + 3..];
            if let Some(close) = after.find(')') {
                out.push_str(&rest[1..label_end + 1]);
                rest = &after[close + 1..];
                continue;
            }
        }
        if !matches!(ch, '*' | '`') {
            out.push(ch);
        }
        rest = &rest[ch.len_utf8()..];
    }
    let joined = out.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(
        joined
            .trim_matches(|c: char| matches!(c, ' ' | ':' | ';' | ',' | '-' | '—' | '–'))
            .to_owned(),
    )
}

/// The first whole, short sentence of an older notice's squashed reply, or nothing.
/// One-word openers ("Done.") are skipped, and a long or truncated sentence is never cut.
fn recap(summary: &str) -> Option<String> {
    let truncated = summary.ends_with('…');
    let text = plain(summary)?;
    let mut sentences = Vec::new();
    let mut start = 0;
    for (at, ch) in text.char_indices() {
        let next = &text[at + ch.len_utf8()..];
        if matches!(ch, '.' | '!' | '?')
            && next.starts_with(' ')
            && next[1..].starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
        {
            sentences.push((&text[start..at], false));
            start = at + 2;
        }
    }
    sentences.push((text[start..].trim_end_matches('.'), truncated));
    let (sentence, cut) = sentences
        .into_iter()
        .map(|(s, cut)| {
            let s = s
                .split_once(": ")
                .filter(|(label, _)| {
                    matches!(
                        label.to_ascii_lowercase().as_str(),
                        "recap" | "result" | "summary" | "outcome" | "status" | "done"
                    )
                })
                .map_or(s, |(_, rest)| rest);
            (s.trim(), cut)
        })
        .find(|(s, _)| s.split_whitespace().count() >= 2)?;
    (!cut && sentence.chars().count() <= RECAP_MAX).then(|| sentence.to_owned())
}

/// The second line of an active Oracle dispatch's card: what the Thrall is
/// doing, in words. Only `started` and `blocked` cards are shown.
pub fn thrall_status(phase: &str) -> &'static str {
    match phase {
        "blocked" => "Thrall · Needs you",
        "stalled" => "Thrall · Stalled",
        _ => "Thrall · Working",
    }
}

/// Home's active Thralls. The gateway's dispatch ledger is the source of truth
/// when the client has it (`subagent.list` `thralls`): it drops a task once its
/// outcome posts and marks one stalled when its session stops advancing. Older
/// gateways fall back to the transcript's task cards.
pub fn home_roster<'a>(
    ledger: Option<&'a [crate::activity_state::HomeThrall]>,
    messages: &'a [Message],
) -> Vec<HomeTask<'a>> {
    match ledger {
        Some(thralls) => thralls
            .iter()
            .map(|task| HomeTask {
                session: &task.session,
                title: &task.title,
                phase: &task.phase,
            })
            .collect(),
        None => active_home_tasks(messages),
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

/// `Compacted · 412k → 38k tokens`: where a long chat was shrunk before a send because its prompt
/// cache had gone cold (`display_metadata.compacted_before` on the message that triggered it).
pub fn compaction_marker(message: &Message) -> Option<String> {
    let mark = &message.display_metadata["compacted_before"];
    let (from, to) = (mark["from"].as_u64()?, mark["to"].as_u64()?);
    (from > to).then(|| {
        format!(
            "Compacted · {} → {} tokens",
            token_count(from),
            token_count(to)
        )
    })
}

/// A token count as people say it: `840`, `38k`, `412k`, `1.2M`.
pub fn token_count(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..999_500 => format!("{}k", (tokens + 500) / 1_000),
        _ => {
            let tenths = (tokens + 50_000) / 100_000;
            if tenths % 10 == 0 {
                format!("{}M", tenths / 10)
            } else {
                format!("{}.{}M", tenths / 10, tenths % 10)
            }
        }
    }
}

pub fn elapsed_label(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// How many of the `held` rows sit above a newly read newest `page`; 0 when the two do not join.
pub fn loaded_above(held: &[Message], page: &[Message]) -> usize {
    let Some(lead) = page.iter().position(|row| row.row_id.is_some()) else {
        return 0;
    };
    let Some(joint) = held.iter().position(|row| row.row_id == page[lead].row_id) else {
        return 0;
    };
    // Tool rows carry no id: those the page starts with are held just above the joint too.
    let unnamed = held[..joint].iter().rev().take(lead);
    let above = joint - unnamed.take_while(|row| row.row_id.is_none()).count();
    let page: std::collections::HashSet<_> = page.iter().filter_map(|row| row.row_id).collect();
    // A rewrite moved rows across the seam: keeping both sides would show them twice.
    let moved = held[..above]
        .iter()
        .any(|row| row.row_id.is_some_and(|id| page.contains(&id)));
    if moved { 0 } else { above }
}

/// Whether an event announces a message that is, or is about to be, a stored row.
pub fn stores_message(kind: &str) -> bool {
    matches!(
        kind,
        "message.start" | "message.interim" | "message.complete"
    )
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
    fn a_newest_page_joins_the_rows_already_read_above_it() {
        let rows = |ids: &[u64]| -> Vec<Message> {
            ids.iter()
                .map(|id| {
                    serde_json::from_value(serde_json::json!({"role": "user", "row_id": id}))
                        .unwrap()
                })
                .collect()
        };
        assert_eq!(loaded_above(&rows(&[1, 2, 3, 4]), &rows(&[3, 4, 5])), 2);
        assert_eq!(loaded_above(&rows(&[3, 4]), &rows(&[3, 4, 5])), 0);
        let mut held = rows(&[1, 2, 3]);
        let mut page = rows(&[2, 3]);
        let tool: Message = serde_json::from_value(serde_json::json!({"role": "tool"})).unwrap();
        held.insert(1, tool.clone());
        page.insert(0, tool);
        assert_eq!(loaded_above(&held, &page), 1);
        // No shared row: there may be a gap between them.
        assert_eq!(loaded_above(&rows(&[1, 2]), &rows(&[7, 8])), 0);
        // Rewritten order: joining would show row 4 twice.
        assert_eq!(loaded_above(&rows(&[1, 4, 3]), &rows(&[3, 4])), 0);
    }

    #[test]
    fn a_cold_send_compaction_marks_its_message() {
        let message = |metadata: serde_json::Value| -> Message {
            serde_json::from_value(serde_json::json!({"role": "user", "text": "again?",
                "display_metadata": metadata}))
            .unwrap()
        };
        assert_eq!(
            compaction_marker(&message(serde_json::json!({
                "compacted_before": {"from": 412_300, "to": 38_400}
            })))
            .as_deref(),
            Some("Compacted · 412k → 38k tokens")
        );
        assert_eq!(compaction_marker(&message(serde_json::json!({}))), None);
        assert_eq!(
            [840, 38_400, 999_499, 999_500, 1_234_567, 2_000_000].map(token_count),
            ["840", "38k", "999k", "1M", "1.2M", "2M"]
        );
        assert_eq!(
            compaction_marker(&message(serde_json::json!({
                "compacted_before": {"from": 10, "to": 20}
            }))),
            None
        );
    }

    fn notice(text: &str, task: serde_json::Value) -> Message {
        serde_json::from_value(serde_json::json!({
            "role": "assistant", "text": text, "display_metadata": {"home_task": task}
        }))
        .unwrap()
    }

    #[test]
    fn task_notice_reads_the_structured_outcome() {
        let row = notice(
            "Move Search above Home — Task completed. **Done.** Long report https://github.com/o/r/pull/3",
            serde_json::json!({"session": "s1", "title": "Move Search above Home", "phase": "finished",
                "outcome": "completed", "recap": "Sidebar reordered, PR #86 opened",
                "pr": "https://github.com/strnadchristopher/Pantheon/pull/86"}),
        );
        let card = TaskNotice::from_message(&row).unwrap();
        assert_eq!(card.session, "s1");
        assert_eq!(card.state, TaskState::Completed);
        assert_eq!(card.state.status(), "Task completed");
        // The card links the PR, so the recap drops its own mention of it.
        assert_eq!(card.recap.as_deref(), Some("Sidebar reordered"));
        let pr = card.pr.unwrap();
        assert_eq!(
            (pr.number, pr.url.as_str()),
            (86, "https://github.com/strnadchristopher/Pantheon/pull/86")
        );
        assert!(pr.opened);
    }

    #[test]
    fn a_project_manager_note_carries_the_threads_question_and_card() {
        let row = notice(
            "Choose the icon set — needs your answer",
            serde_json::json!({"session": "board-icons", "title": "Choose the icon set",
                "phase": "blocked", "question": "  Which icon set\nshould ship? ", "card": "card-1"}),
        );
        let note = TaskNotice::from_message(&row).unwrap();
        assert_eq!(note.state, TaskState::Blocked);
        assert_eq!(
            note.question.as_deref(),
            Some("Which icon set should ship?")
        );
        assert_eq!(note.card.as_deref(), Some("card-1"));
        // Home's notes (no question, no card) read exactly as before.
        let home = notice(
            "Verify build",
            serde_json::json!({"session": "s", "title": "Verify build", "phase": "started"}),
        );
        let note = TaskNotice::from_message(&home).unwrap();
        assert_eq!((note.question, note.card), (None, None));
        // An overlong question is cut with a mark, never dropped; blanks are no question.
        let long = notice(
            "Long",
            serde_json::json!({"session": "s", "title": "Long", "phase": "blocked",
                "question": "q".repeat(400), "card": "  "}),
        );
        let note = TaskNotice::from_message(&long).unwrap();
        let question = note.question.unwrap();
        assert_eq!(question.chars().count(), QUESTION_MAX);
        assert!(question.ends_with('…'));
        assert_eq!(note.card, None);
    }

    #[test]
    fn fixture_recap_survives_beside_its_pr_link() {
        let row = notice(
            "Investigate packaging check — Task completed. **Done.**",
            serde_json::json!({"session": "s1", "title": "Investigate packaging check", "phase": "finished",
                "outcome": "completed", "recap": "Packaging check fixed, PR opened",
                "pr": "https://github.com/example/pantheon/pull/86"}),
        );
        let card = TaskNotice::from_message(&row).unwrap();
        assert_eq!(card.recap.as_deref(), Some("Packaging check fixed"));
        assert!(card.pr.unwrap().opened);
    }

    #[test]
    fn recap_keeps_everything_but_the_pull_request_clauses() {
        assert_eq!(
            without_pr_mentions("Sidebar reordered · PR #86 opened").as_deref(),
            Some("Sidebar reordered")
        );
        assert_eq!(without_pr_mentions("Pull request filed").as_deref(), None);
        assert_eq!(
            without_pr_mentions("Fixed the updater; tests pass, and PR opened.").as_deref(),
            Some("Fixed the updater; tests pass")
        );
        // "pr" inside a word is not a pull request.
        assert_eq!(
            without_pr_mentions("Improved prompt caching").as_deref(),
            Some("Improved prompt caching")
        );
    }

    #[test]
    fn a_link_in_an_older_notice_is_not_claimed_as_opened() {
        let row = notice(
            "Fix it — Task completed. Updated the docs. See https://github.com/o/r/pull/3 for context.",
            serde_json::json!({"session": "s1", "title": "Fix it", "phase": "finished"}),
        );
        let card = TaskNotice::from_message(&row).unwrap();
        assert_eq!(card.recap.as_deref(), Some("Updated the docs"));
        assert!(!card.pr.unwrap().opened);
    }

    #[test]
    fn structured_notice_without_recap_or_pr_never_borrows_the_prose() {
        let row = notice(
            "Fix build — Task completed. Fixed it. See https://github.com/o/r/pull/3",
            serde_json::json!({"session": "s", "title": "Fix build", "phase": "finished", "outcome": "completed"}),
        );
        let card = TaskNotice::from_message(&row).unwrap();
        assert_eq!((card.recap, card.pr), (None, None));
    }

    #[test]
    fn stopped_task_reads_as_not_completed() {
        let text = "Ship it — The task stopped before its outcome could be confirmed. Open it to review before retrying.";
        for task in [
            serde_json::json!({"session": "s", "title": "Ship it", "phase": "finished"}),
            serde_json::json!({"session": "s", "title": "Ship it", "phase": "finished", "outcome": "unconfirmed"}),
        ] {
            let card = TaskNotice::from_message(&notice(text, task)).unwrap();
            assert_eq!(card.state, TaskState::Unconfirmed);
            assert!(!card.state.succeeded());
            assert_eq!(card.state.status(), "Outcome unconfirmed");
            assert!(
                card.state
                    .fallback()
                    .unwrap()
                    .contains("Review it before retrying")
            );
            assert_eq!(card.recap, None);
        }
    }

    #[test]
    fn older_notices_keep_a_clean_whole_sentence_and_their_pr() {
        let legacy = |body: &str| {
            TaskNotice::from_message(&notice(
                &format!("Move Search — {body}"),
                serde_json::json!({"session": "s", "title": "Move Search", "phase": "finished"}),
            ))
            .unwrap()
        };
        let card = legacy(
            "Task completed. **Done.** Search now sits above `Home` in the sidebar. PR: https://github.com/a/b/pull/86 — verified on Archie.",
        );
        assert_eq!(card.state, TaskState::Completed);
        assert_eq!(
            card.recap.as_deref(),
            Some("Search now sits above Home in the sidebar")
        );
        assert_eq!(card.pr.map(|pr| pr.number), Some(86));
        // A reply cut at the notice's length limit, or one long sentence, has no recap.
        let long = legacy(&format!("Task completed. {}…", "word ".repeat(40)));
        assert_eq!(long.recap, None);
        let failed = legacy("Task needs attention. The sample is missing.");
        assert_eq!(failed.state, TaskState::Attention);
        assert_eq!(failed.recap.as_deref(), Some("The sample is missing"));
        assert_eq!(legacy("Task started.").state, TaskState::Finished);
        assert_eq!(
            legacy("The task could not be started.").state,
            TaskState::NotStarted
        );
    }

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

    /// The Home roster follows the gateway's dispatch ledger once it has one:
    /// cards whose outcomes this client missed no longer count as Working, and a
    /// stuck task reads Stalled.
    #[test]
    fn home_roster_trusts_the_dispatch_ledger_over_stale_cards() {
        let started = |session: &str, title: &str| {
            notice(
                "Task started.",
                serde_json::json!({"session": session, "title": title, "phase": "started"}),
            )
        };
        // Four started cards whose finished cards never reached this client.
        let rows = vec![
            started("promote", "Promote beta to main"),
            started("accelerate", "Accelerate agent iteration"),
            started("overlap", "Fix GPUI text overlap"),
            started("fast-lane", "Beta fast lane"),
        ];
        assert_eq!(
            home_roster(None, &rows).len(),
            4,
            "older gateways keep the card fallback"
        );
        let ledger = vec![
            crate::activity_state::HomeThrall {
                session: "live".into(),
                title: "Finish agent iteration superhighway".into(),
                phase: "started".into(),
            },
            crate::activity_state::HomeThrall {
                session: "stuck".into(),
                title: "Accelerate agent iteration".into(),
                phase: "stalled".into(),
            },
        ];
        let roster = home_roster(Some(&ledger), &rows);
        assert_eq!(
            roster
                .iter()
                .map(|task| (task.session, thrall_status(task.phase)))
                .collect::<Vec<_>>(),
            [("live", "Thrall · Working"), ("stuck", "Thrall · Stalled")]
        );
        assert!(
            home_roster(Some(&[]), &rows).is_empty(),
            "an empty ledger means none are active"
        );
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
