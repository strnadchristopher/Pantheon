//! What a tool call's details show: which values, in what order, under what names, and how much of
//! a long one. The view (`transcript_tool_ui`) only draws it.
use super::tool::{language, parse};
use serde_json::Value;

/// How a value is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Plain,
    /// Monospace with its own line breaks: a command's output.
    Terminal,
    Code(&'static str),
    Path,
    Link,
}

#[derive(Debug)]
pub struct Text {
    pub source: String,
    pub look: Look,
    /// The preview is the end of the text: a command's errors come last.
    from_end: bool,
    lines: usize,
    chars: usize,
    fold: usize,
}

#[derive(Debug)]
pub enum Body {
    Text(Text),
    Fields(Vec<Field>),
    Items(Vec<Field>),
}

/// One labelled value of a call.
#[derive(Debug)]
pub struct Field {
    /// `in` or `out`, then the value's JSON pointer; also its key in the view.
    pub id: String,
    /// Empty where the value speaks for itself, such as a list item's title.
    pub name: String,
    /// Said beside the value: a match's line, a task's state.
    pub note: Option<String>,
    pub body: Body,
    pub failed: bool,
}

/// A bounded view of a value.
#[derive(Debug, PartialEq, Eq)]
pub struct Preview<'a> {
    pub text: &'a str,
    /// Which part this is ("Last 12 lines"), when it is not all of it.
    pub part: Option<String>,
    /// The words of the control that unfolds it; None for a value that never folds.
    pub all: Option<String>,
}

const FOLDED_LINES: usize = 12;
const FOLDED_CHARS: usize = 1_600;
const OPEN_LINES: usize = 2_000;
const OPEN_CHARS: usize = 120_000;
const FOLDED_ITEMS: usize = 8;
const OPEN_ITEMS: usize = 200;
const DEPTH: usize = 5;

/// 48210 reads as 48,210.
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn first(text: &str, lines: usize, chars: usize) -> &str {
    let by_line = text
        .match_indices('\n')
        .nth(lines - 1)
        .map_or(text.len(), |(at, _)| at);
    let by_char = text
        .char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at);
    if by_char >= by_line {
        return &text[..by_line];
    }
    // Whole lines when at least one fits.
    let end = text[..by_char].rfind('\n').filter(|at| *at > 0);
    &text[..end.unwrap_or(by_char)]
}

fn last(text: &str, lines: usize, chars: usize) -> &str {
    let by_line = text
        .rmatch_indices('\n')
        .nth(lines - 1)
        .map_or(0, |(at, _)| at + 1);
    let by_char = text
        .char_indices()
        .rev()
        .nth(chars - 1)
        .map_or(0, |(at, _)| at);
    if by_char <= by_line {
        return &text[by_line..];
    }
    let start = text[by_char..]
        .find('\n')
        .map(|at| by_char + at + 1)
        .filter(|at| *at < text.len());
    &text[start.unwrap_or(by_char)..]
}

impl Text {
    pub fn new(source: &str, look: Look, from_end: bool) -> Self {
        let source = clean(source);
        Self {
            lines: source.matches('\n').count() + 1,
            chars: source.chars().count(),
            source,
            look,
            from_end,
            fold: FOLDED_LINES,
        }
    }

    /// The whole call as JSON, which is read rather than glanced at.
    pub fn raw(source: &str) -> Self {
        Self {
            fold: 40,
            ..Self::new(source, Look::Code("json"), false)
        }
    }

    pub fn preview(&self, open: bool) -> Preview<'_> {
        let chars = FOLDED_CHARS * self.fold / FOLDED_LINES;
        // A few lines more than the fold are shown rather than folded away.
        if self.lines <= self.fold + 3 && self.chars <= chars + chars / 4 {
            return Preview {
                text: &self.source,
                part: None,
                all: None,
            };
        }
        let (lines, chars) = if open {
            (OPEN_LINES, OPEN_CHARS)
        } else {
            (self.fold, chars)
        };
        let text = if self.from_end {
            last(&self.source, lines, chars)
        } else {
            first(&self.source, lines, chars)
        };
        let all = if self.lines > 1 {
            format!("Show all {} lines", grouped(self.lines))
        } else {
            format!("Show all {} characters", grouped(self.chars))
        };
        Preview {
            text,
            part: (text.len() < self.source.len()).then(|| self.part(text, open)),
            all: Some(all),
        }
    }

    fn part(&self, text: &str, open: bool) -> String {
        let side = if self.from_end { "Last" } else { "First" };
        // Cut inside a line, the part can only be counted in characters.
        let whole = if self.from_end {
            self.source[..self.source.len() - text.len()].ends_with('\n')
        } else {
            self.source[text.len()..].starts_with('\n')
        };
        let (shown, total, unit) = if whole {
            (text.matches('\n').count() + 1, self.lines, "line")
        } else {
            (text.chars().count(), self.chars, "character")
        };
        if open {
            format!("{side} {} of {} {unit}s", grouped(shown), grouped(total))
        } else {
            let plural = if shown == 1 { "" } else { "s" };
            format!("{side} {} {unit}{plural}", grouped(shown))
        }
    }
}

/// How many of `count` fields or items to draw, and the words of the control when they fold.
pub fn listed(count: usize, open: bool) -> (usize, Option<String>) {
    if count <= FOLDED_ITEMS + 2 {
        return (count, None);
    }
    let shown = count.min(if open { OPEN_ITEMS } else { FOLDED_ITEMS });
    (shown, Some(format!("Show all {}", grouped(count))))
}

/// Which items `listed` left in view, when it left some out.
pub fn listed_part(count: usize, shown: usize) -> Option<String> {
    (shown < count).then(|| format!("First {} of {}", grouped(shown), grouped(count)))
}

/// Text as a terminal leaves it: no escape codes, and a rewritten line keeps its last writing.
/// Blank lines around a value are dropped.
fn clean(source: &str) -> String {
    let mut text = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut line = 0;
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {
                if !matches!(chars.peek(), Some('\n' | '\r') | None) {
                    text.truncate(line);
                }
            }
            '\n' => {
                text.push('\n');
                line = text.len();
            }
            '\t' => text.push_str("    "),
            ch if ch.is_control() => {}
            ch => text.push(ch),
        }
    }
    let start = text
        .char_indices()
        .take_while(|(_, c)| c.is_whitespace())
        .filter(|(_, c)| *c == '\n')
        .last()
        .map_or(0, |(at, _)| at + 1);
    text[start..].trim_end().to_owned()
}

/// `exit_code` reads as "Exit code". A key that is not plain words stays as it came.
fn name(key: &str) -> String {
    match key {
        "cmd" => return "Command".into(),
        "stdout" => return "Output".into(),
        "stderr" => return "Error output".into(),
        "matches_text" => return "Matches".into(),
        _ => {}
    }
    let plain = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    if !key.starts_with(|c: char| c.is_ascii_lowercase()) || !key.split(['_', '-']).all(plain) {
        return key.to_owned();
    }
    let mut out = String::new();
    for (index, word) in key.split(['_', '-']).enumerate() {
        if index > 0 {
            out.push(' ');
        }
        if matches!(
            word,
            "id" | "url" | "uri" | "api" | "json" | "html" | "pid" | "ip" | "ssh" | "pr"
        ) {
            out.push_str(&word.to_ascii_uppercase());
        } else if index == 0 {
            out.push_str(&word[..1].to_ascii_uppercase());
            out.push_str(&word[1..]);
        } else {
            out.push_str(word);
        }
    }
    out
}

fn is_exit(key: &str) -> bool {
    matches!(key, "exit_code" | "returncode" | "return_code")
}

fn is_error(key: &str) -> bool {
    matches!(key, "error" | "error_message" | "errors")
}

fn is_verdict(key: &str) -> bool {
    matches!(key, "success" | "ok")
}

fn is_path(key: &str) -> bool {
    matches!(
        key,
        "path" | "file_path" | "files" | "files_modified" | "files_created" | "files_deleted"
    )
}

/// Values that only say there is nothing to report. Raw still has them.
fn noise(key: &str, value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(yes) => *yes == is_verdict(key),
        Value::Number(number) => is_exit(key) && number.as_f64() == Some(0.),
        Value::String(text) => {
            text.trim().is_empty()
                // It explains the next field to the model.
                || key == "matches_format"
                || (key == "status"
                    && matches!(
                        text.as_str(),
                        "ok" | "success" | "completed" | "complete" | "done" | "finished"
                    ))
        }
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.iter().all(|(key, value)| noise(key, value)),
    }
}

/// What the call was about.
const ASKED: [&str; 14] = [
    "command",
    "cmd",
    "code",
    "query",
    "pattern",
    "question",
    "path",
    "file_path",
    "file",
    "url",
    "urls",
    "goal",
    "prompt",
    "task",
];
/// The bulk it was given.
const GIVEN: [&str; 7] = [
    "patch",
    "old_string",
    "new_string",
    "content",
    "file_content",
    "text",
    "todos",
];
/// What it came back with.
const ANSWERED: [&str; 16] = [
    "diff",
    "output",
    "stdout",
    "result",
    "results",
    "response",
    "answer",
    "summary",
    "content",
    "text",
    "matches",
    "matches_text",
    "files",
    "data",
    "web",
    "items",
];

/// What was asked, what went wrong, what came back, then the rest.
fn rank(returned: bool, key: &str) -> (usize, usize) {
    let place = |list: &[&str]| list.iter().position(|name| *name == key);
    if !returned {
        return match (place(&ASKED), place(&GIVEN)) {
            (Some(at), _) => (0, at),
            (_, Some(at)) => (3, at),
            _ => (7, 0),
        };
    }
    if is_error(key) {
        (1, 0)
    } else if is_exit(key) || is_verdict(key) {
        (2, 0)
    } else if matches!(key, "stderr" | "traceback") {
        (4, 0)
    } else {
        place(&ANSWERED).map_or((6, 0), |at| (5, at))
    }
}

/// Parsed and arranged once per call.
#[derive(Debug)]
pub struct Card {
    pub fields: Vec<Field>,
    /// The call ended and its result has nothing to show.
    pub silent: bool,
    input: Value,
    output: Value,
}

/// The payload inside what the gateway adds around it for the model: the notice around external
/// content, and remarks after a JSON result.
fn payload(source: &str) -> Value {
    let mut source = source.trim();
    if source.starts_with("<untrusted_tool_result")
        && let Some((_, inner)) = source.split_once("\n\n")
    {
        source = inner
            .strip_suffix("</untrusted_tool_result>")
            .unwrap_or(inner)
            .trim();
    }
    let value = parse(source);
    if !value.is_string() || !source.starts_with('{') {
        return value;
    }
    let mut stream = serde_json::Deserializer::from_str(source).into_iter::<Value>();
    let Some(Ok(Value::Object(mut fields))) = stream.next() else {
        return value;
    };
    let remark = source[stream.byte_offset()..].trim();
    fields
        .entry("note")
        .or_insert_with(|| Value::String(remark.into()));
    Value::Object(fields)
}

impl Card {
    pub fn call(args: &str, result: &str, running: bool) -> Self {
        let input = if args.is_empty() {
            Value::Null
        } else {
            parse(args)
        };
        let output = if result.is_empty() {
            Value::Null
        } else {
            payload(result)
        };
        let shell = input["command"].is_string() || input["cmd"].is_string();
        let path = input["path"]
            .as_str()
            .or_else(|| input["file_path"].as_str());
        let changed = !noise("diff", &output["diff"]);
        let mut found = Vec::new();
        for (side, value) in [("in", &input), ("out", &output)] {
            let returned = side == "out";
            let Value::Object(fields) = value else {
                if !noise("", value) {
                    let key = match value {
                        _ if !returned => "input",
                        Value::Array(_) => "results",
                        _ => "output",
                    };
                    let mut whole = field(key, value, side.into(), None, 0);
                    if let Body::Text(text) = &mut whole.body {
                        // A command's output, or words that read from the start.
                        text.from_end = returned && (shell || running);
                        if !text.from_end && text.lines == 1 && text.look == Look::Terminal {
                            text.look = Look::Plain;
                        }
                    }
                    found.push((if returned { (5, 0) } else { (0, 0) }, whole));
                }
                continue;
            };
            let explained = fields
                .iter()
                .any(|(key, value)| is_error(key) && !noise(key, value));
            for (key, value) in fields {
                let repeated = if returned {
                    input.get(key) == Some(value)
                        || (explained && (is_verdict(key) || (key == "status" && value == "error")))
                } else {
                    // The diff already says what these say.
                    changed && matches!(key.as_str(), "old_string" | "new_string" | "patch")
                };
                if !repeated && !noise(key, value) {
                    let id = pointer(side, key);
                    found.push((rank(returned, key), field(key, value, id, path, 0)));
                }
            }
        }
        // Stable: what has no place of its own stays in the order it came.
        found.sort_by_key(|(rank, _)| *rank);
        let answered = found.iter().any(|(_, field)| field.id.starts_with("out"));
        Self {
            silent: !running && !answered,
            fields: found.into_iter().map(|(_, field)| field).collect(),
            input,
            output,
        }
    }

    /// A plugin's own JSON: every key as written, nothing left out.
    pub fn json(source: &str) -> Self {
        let output = parse(source);
        let fields = match literal("", &output, "out".into(), 0) {
            Field {
                body: Body::Fields(fields) | Body::Items(fields),
                ..
            } => fields,
            whole => vec![whole],
        };
        Self {
            fields,
            silent: false,
            input: Value::Null,
            output,
        }
    }

    /// A field's complete value, as it goes to the clipboard.
    pub fn copy(&self, id: &str) -> String {
        let value = match id.strip_prefix("in") {
            Some(pointer) => self.input.pointer(pointer),
            None => self.output.pointer(id.strip_prefix("out").unwrap_or(id)),
        };
        match value {
            None => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(items)) if items.iter().all(Value::is_string) => items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            Some(value) => pretty(value),
        }
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn pointer(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(yes) => if *yes { "Yes" } else { "No" }.into(),
        value => value.to_string(),
    }
}

fn text(key: &str, value: &Value, path: Option<&str>) -> Text {
    let source = plain(value);
    let log = matches!(
        key,
        "output" | "stdout" | "stderr" | "traceback" | "log" | "logs"
    );
    let link = (source.starts_with("https://") || source.starts_with("http://"))
        && !source.contains(char::is_whitespace);
    let look = if !value.is_string() {
        Look::Plain
    } else if link {
        Look::Link
    } else if is_path(key) && !source.contains('\n') {
        Look::Path
    } else if log || matches!(key, "matches_text" | "lsp_diagnostics") {
        Look::Terminal
    } else {
        language(key, path).map_or(Look::Plain, Look::Code)
    };
    Text::new(&source, look, log)
}

fn field(key: &str, value: &Value, id: String, path: Option<&str>, depth: usize) -> Field {
    let nested = |value: &Value| value.is_object() || value.is_array();
    let body = match value {
        Value::Object(fields) if depth < DEPTH => {
            let path = fields.get("path").and_then(Value::as_str).or(path);
            let mut shown: Vec<Field> = fields
                .iter()
                .filter(|(key, value)| !noise(key, value))
                .map(|(key, value)| field(key, value, pointer(&id, key), path, depth + 1))
                .collect();
            // A wrapper around one list or object is only a longer way to it.
            if shown.len() == 1 && !matches!(shown[0].body, Body::Text(_)) {
                return shown.remove(0);
            }
            Body::Fields(shown)
        }
        Value::Array(items) if depth < DEPTH && (is_path(key) || items.iter().any(nested)) => {
            Body::Items(
                items
                    .iter()
                    .enumerate()
                    .map(|(at, value)| item(key, value, format!("{id}/{at}"), path, depth + 1))
                    .collect(),
            )
        }
        Value::Array(items) if !items.iter().any(nested) => {
            let lines: Vec<_> = items.iter().map(plain).collect();
            Body::Text(Text::new(&lines.join("\n"), Look::Plain, false))
        }
        value if nested(value) => Body::Text(Text::new(&pretty(value), Look::Code("json"), false)),
        value => Body::Text(text(key, value, path)),
    };
    Field {
        id,
        name: name(key),
        note: None,
        body,
        failed: is_error(key) || is_exit(key) || is_verdict(key),
    }
}

/// A list's item: its title or path leads, its words follow, and its place in the list goes
/// without saying.
fn item(list: &str, value: &Value, id: String, path: Option<&str>, depth: usize) -> Field {
    const HEAD: [&str; 9] = [
        "title",
        "name",
        "path",
        "file_path",
        "file",
        "url",
        "goal",
        "content",
        "text",
    ];
    const WORDS: [&str; 5] = ["description", "snippet", "content", "text", "summary"];
    let Value::Object(fields) = value else {
        return Field {
            name: String::new(),
            ..field(list, value, id, path, depth)
        };
    };
    let said = |key: &str| {
        fields
            .get(key)
            .is_some_and(|value| value.is_string() && !noise(key, value))
    };
    let head = HEAD.into_iter().find(|key| said(key));
    let words = WORDS
        .into_iter()
        .find(|key| Some(*key) != head && said(key));
    let path = fields.get("path").and_then(Value::as_str).or(path);
    let explained = fields
        .iter()
        .any(|(key, value)| is_error(key) && !noise(key, value));
    let mut note = None;
    let mut parts = Vec::new();
    for (key, value) in fields {
        let key = key.as_str();
        if noise(key, value)
            || matches!(key, "position" | "index" | "rank" | "task_index")
            || (explained && key == "status" && (value == "error" || value == "failed"))
        {
            continue;
        }
        if head.is_some() && matches!(key, "line" | "line_number" | "status") {
            let state = plain(value);
            if state.chars().count() <= 24 {
                note = Some(if key == "status" {
                    name(&state)
                } else {
                    format!("Line {state}")
                });
                continue;
            }
        }
        let mut part = field(key, value, pointer(&id, key), path, depth);
        let place = if Some(key) == head {
            if let Body::Text(text) = &mut part.body
                && matches!(text.look, Look::Code(_))
            {
                text.look = Look::Plain;
            }
            0
        } else if key == "url" {
            1
        } else if Some(key) == words {
            2
        } else if is_error(key) {
            3
        } else {
            4
        };
        if place < 3 {
            part.name.clear();
        }
        parts.push((place, part));
    }
    parts.sort_by_key(|(place, _)| *place);
    let mut parts: Vec<_> = parts.into_iter().map(|(_, part)| part).collect();
    if let Some(first) = parts.first_mut() {
        first.note = note;
    }
    Field {
        id,
        name: String::new(),
        note: None,
        body: Body::Fields(parts),
        failed: false,
    }
}

fn literal(key: &str, value: &Value, id: String, depth: usize) -> Field {
    let body = match value {
        Value::Object(fields) if depth < DEPTH && !fields.is_empty() => Body::Fields(
            fields
                .iter()
                .map(|(key, value)| literal(key, value, pointer(&id, key), depth + 1))
                .collect(),
        ),
        Value::Array(items) if depth < DEPTH && !items.is_empty() => Body::Items(
            items
                .iter()
                .enumerate()
                .map(|(at, value)| literal(&at.to_string(), value, format!("{id}/{at}"), depth + 1))
                .collect(),
        ),
        Value::String(source) => {
            let look = language(key, None).map_or(Look::Plain, Look::Code);
            Body::Text(Text::new(source, look, false))
        }
        value => {
            let look = if value.is_object() || value.is_array() {
                Look::Code("json")
            } else {
                Look::Plain
            };
            Body::Text(Text::new(&pretty(value), look, false))
        }
    };
    Field {
        id,
        name: key.to_owned(),
        note: None,
        body,
        failed: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(args: Value, result: Value) -> Card {
        Card::call(&args.to_string(), &result.to_string(), false)
    }

    #[test]
    fn a_failed_item_leads_with_its_error() {
        let card = call(
            json!({}),
            json!({"results": [
                {"status": "completed", "summary": "Passed.", "task_index": 0},
                {"duration": 4, "error": "No answer.", "status": "failed", "task_index": 1},
            ]}),
        );
        let items = parts(&card.fields[0]);
        assert_eq!(names(parts(&items[0])), [""]);
        assert_eq!(names(parts(&items[1])), ["Error", "Duration"]);
        assert!(parts(&items[1])[0].failed);
    }

    fn names(fields: &[Field]) -> Vec<&str> {
        fields.iter().map(|field| field.name.as_str()).collect()
    }

    fn words(field: &Field) -> &str {
        match &field.body {
            Body::Text(text) => &text.source,
            body => panic!("expected text, got {body:?}"),
        }
    }

    fn look(field: &Field) -> Look {
        match &field.body {
            Body::Text(text) => text.look,
            body => panic!("expected text, got {body:?}"),
        }
    }

    fn parts(field: &Field) -> &[Field] {
        match &field.body {
            Body::Fields(fields) | Body::Items(fields) => fields,
            body => panic!("expected parts, got {body:?}"),
        }
    }

    #[test]
    fn a_command_leads_and_success_takes_no_row() {
        let output = "a\r\n\u{1b}[31mb\u{1b}[0m\n";
        let card = call(
            json!({"command": "ls\npwd", "timeout": 60, "background": false}),
            json!({"output": output, "exit_code": 0, "error": null, "status": "ok"}),
        );
        assert_eq!(names(&card.fields), ["Command", "Output", "Timeout"]);
        assert_eq!(words(&card.fields[0]), "ls\npwd");
        assert_eq!(words(&card.fields[1]), "a\nb");
        assert!(!card.fields.iter().any(|field| field.failed));
        assert!(!card.silent);
        // Copy keeps what the tool returned.
        assert_eq!(card.copy("out/output"), output);
    }

    #[test]
    fn a_failure_comes_before_the_output() {
        let card = call(
            json!({"command": "make"}),
            json!({"output": "building", "exit_code": 2, "error": "make failed",
                   "success": false, "status": "error"}),
        );
        assert_eq!(
            names(&card.fields),
            ["Command", "Error", "Exit code", "Output"]
        );
        assert!(card.fields[1].failed && card.fields[2].failed);
        assert!(!card.fields[3].failed);
    }

    #[test]
    fn a_call_is_silent_only_once_it_ended_with_nothing() {
        let done = call(
            json!({"command": "true"}),
            json!({"output": "", "exit_code": 0}),
        );
        assert!(done.silent);
        assert!(!Card::call(r#"{"command":"sleep 9"}"#, "", true).silent);
        let partial = Card::call(r#"{"command":"make"}"#, "one\ntwo", true);
        assert_eq!(names(&partial.fields), ["Command", "Output"]);
        assert_eq!(look(&partial.fields[1]), Look::Terminal);
    }

    #[test]
    fn long_output_folds_to_its_end_and_says_how_much_there_is() {
        let lines: Vec<_> = (1..=48_210).map(|n| format!("line {n}")).collect();
        let text = Text::new(&lines.join("\n"), Look::Terminal, true);
        let folded = text.preview(false);
        assert_eq!(folded.text.lines().count(), 12);
        assert!(folded.text.starts_with("line 48199\n"));
        assert!(folded.text.ends_with("line 48210"));
        assert_eq!(folded.part.as_deref(), Some("Last 12 lines"));
        assert_eq!(folded.all.as_deref(), Some("Show all 48,210 lines"));
        let open = text.preview(true);
        assert_eq!(open.text.lines().count(), 2_000);
        assert_eq!(open.part.as_deref(), Some("Last 2,000 of 48,210 lines"));
        assert!(open.all.is_some());

        let file = Text::new(&lines[..340].join("\n"), Look::Code("text"), false);
        assert_eq!(file.preview(false).part.as_deref(), Some("First 12 lines"));
        assert!(file.preview(false).text.starts_with("line 1\n"));
        assert_eq!(file.preview(true).text, file.source);
        assert_eq!(file.preview(true).part, None);
    }

    #[test]
    fn short_values_do_not_fold_and_one_huge_line_does() {
        let short = Text::new(&"row\n".repeat(15), Look::Terminal, true);
        assert_eq!(short.preview(false).all, None);
        for from_end in [false, true] {
            let huge = Text::new(&"é".repeat(300_000), Look::Terminal, from_end);
            let folded = huge.preview(false);
            assert_eq!(folded.text.chars().count(), 1_600);
            assert_eq!(folded.all.as_deref(), Some("Show all 300,000 characters"));
            assert_eq!(huge.preview(true).text.chars().count(), 120_000);
        }
        // Whole lines rather than half of one.
        let wide = Text::new(&vec!["x".repeat(700); 40].join("\n"), Look::Terminal, true);
        assert_eq!(wide.preview(false).part.as_deref(), Some("Last 2 lines"));
    }

    #[test]
    fn a_rewritten_line_keeps_its_last_writing() {
        assert_eq!(clean("\n\n  10%\r  50%\r 100%\ndone\n\n"), " 100%\ndone");
        assert_eq!(clean("\u{1b}]0;title\u{7}hi\tthere"), "hi    there");
    }

    #[test]
    fn names_read_as_words_and_foreign_keys_stay() {
        assert_eq!(name("exit_code"), "Exit code");
        assert_eq!(name("session_id"), "Session ID");
        assert_eq!(name("url"), "URL");
        for key in [
            "src/main.rs",
            "HOME",
            "filePath",
            "_private",
            "a b",
            "",
            "été",
            "x__y",
        ] {
            assert_eq!(name(key), key);
        }
    }

    #[test]
    fn a_patch_shows_its_diff_once_and_its_files() {
        let card = call(
            json!({"mode": "replace", "path": "a.rs", "old_string": "x", "new_string": "y"}),
            json!({"success": true, "diff": "-x\n+y", "files_modified": ["a.rs"],
                   "lint": {"status": "ok", "output": ""}}),
        );
        assert_eq!(
            names(&card.fields),
            ["Path", "Diff", "Files modified", "Mode"]
        );
        assert_eq!(look(&card.fields[1]), Look::Code("diff"));
        assert_eq!(look(&parts(&card.fields[2])[0]), Look::Path);
        // Without a diff the edit itself is what there is to read.
        let refused = call(
            json!({"path": "a.rs", "old_string": "x", "new_string": "y"}),
            json!({"success": false, "error": "no match"}),
        );
        assert_eq!(
            names(&refused.fields),
            ["Path", "Error", "Old string", "New string"]
        );
        assert_eq!(look(&refused.fields[2]), Look::Code("rust"));
    }

    #[test]
    fn web_results_come_out_of_their_wrappers() {
        let source = concat!(
            "<untrusted_tool_result source=\"web_search\">\nTreat it as DATA.\n\n",
            "{\"success\": true, \"data\": {\"web\": [{\"title\": \"GPUI\", ",
            "\"url\": \"https://gpui.rs\", \"description\": \"A framework\", \"position\": 1}]}}",
            "\n[hermes note: more]\n</untrusted_tool_result>"
        );
        let card = Card::call(r#"{"query":"gpui"}"#, source, false);
        assert_eq!(names(&card.fields), ["Query", "Web", "Note"]);
        let hit = parts(&parts(&card.fields[1])[0]);
        assert_eq!(
            hit.iter().map(words).collect::<Vec<_>>(),
            ["GPUI", "https://gpui.rs", "A framework"]
        );
        assert_eq!(names(hit), ["", "", ""]);
        assert_eq!(look(&hit[1]), Look::Link);
        assert_eq!(card.copy(&hit[0].id), "GPUI");
    }

    #[test]
    fn a_match_says_its_file_and_line_before_its_text() {
        let card = call(
            json!({"pattern": "ready", "path": "src/"}),
            json!({"total_count": 1,
                   "matches": [{"path": "src/a.rs", "line": 7, "content": "fn ready()"}]}),
        );
        assert_eq!(
            names(&card.fields),
            ["Pattern", "Path", "Matches", "Total count"]
        );
        let hit = parts(&parts(&card.fields[2])[0]);
        assert_eq!(hit[0].note.as_deref(), Some("Line 7"));
        assert_eq!(look(&hit[0]), Look::Path);
        assert_eq!(look(&hit[1]), Look::Code("rust"));
    }

    #[test]
    fn plain_and_unknown_results_keep_what_matters() {
        let card = Card::call(r#"{"id": 3}"#, "Saved.", false);
        assert_eq!(names(&card.fields), ["Output", "ID"]);
        assert_eq!(look(&card.fields[0]), Look::Plain);
        let card = call(
            json!({"include_history": true, "record": "r1"}),
            json!({"count": 0, "metadata": {"gone": null, "labels": ["x", "y"], "owner": "A"},
                   "ready": false}),
        );
        assert_eq!(
            names(&card.fields),
            ["Count", "Metadata", "Include history", "Record"]
        );
        let inner = parts(&card.fields[1]);
        assert_eq!(names(inner), ["Labels", "Owner"]);
        assert_eq!(words(&inner[0]), "x\ny");
        assert_eq!(card.copy(&inner[0].id), "x\ny");
    }

    #[test]
    fn a_plugins_json_is_shown_as_written() {
        let card = Card::json(r#"{"a/b": {"ok": true}, "exit_code": 0, "gone": null, "list": []}"#);
        assert_eq!(names(&card.fields), ["a/b", "exit_code", "gone", "list"]);
        assert_eq!(words(&card.fields[1]), "0");
        assert_eq!(words(&card.fields[2]), "null");
        assert_eq!(words(&parts(&card.fields[0])[0]), "true");
        assert_eq!(card.copy("out/a~1b/ok"), "true");
    }

    #[test]
    fn long_lists_fold() {
        assert_eq!(listed(10, false), (10, None));
        assert_eq!(listed(1_340, false), (8, Some("Show all 1,340".into())));
        assert_eq!(listed(1_340, true).0, 200);
        assert_eq!(
            listed_part(1_340, 200).as_deref(),
            Some("First 200 of 1,340")
        );
        assert_eq!(listed_part(10, 10), None);
    }
}
