//! Proof of work: what a chat changed and checked, read only from recorded evidence.
//!
//! A check is a test or build command the agent ran through a terminal tool. Its outcome is
//! the exit code attributable to that check; without one it is "no recorded result", never a pass.
//! A check that passed before later file edits is flagged, because it no longer covers them.
use crate::{
    activity_state::{Todo, result_failed, tool_input},
    activity_summary::{self, Summary},
    wire::Message,
};
use serde_json::Value;

/// Keep the end of long output: test runners print their verdict last.
const OUTPUT_TAIL: usize = 20_000;
const SHORT_COMMAND: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    Tests,
    Build,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Exit code 0.
    Passed,
    /// A non-zero exit code, or a tool error without one.
    Failed(Option<i64>),
    Running,
    /// The tool row carries no result attributable to the check.
    Unrecorded,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub command: String,
    pub kind: CheckKind,
    pub outcome: Outcome,
    /// The latest run's transcript row.
    pub index: usize,
    /// How many times this exact command ran.
    pub runs: usize,
    /// A file was written after the latest run.
    pub edited_after: bool,
    /// The latest run's recorded output (its tail).
    pub output: String,
}

impl Check {
    pub fn short(&self) -> String {
        short(&self.command)
    }

    /// "Tests passed", "Build failed · exit 101", "Tests · no recorded result".
    pub fn status(&self) -> String {
        let noun = match self.kind {
            CheckKind::Tests => "Tests",
            CheckKind::Build => "Build",
        };
        match self.outcome {
            Outcome::Passed => format!("{noun} passed"),
            Outcome::Failed(Some(code)) => format!("{noun} failed · exit {code}"),
            Outcome::Failed(None) => format!("{noun} failed"),
            Outcome::Running => format!("{noun} running"),
            Outcome::Unrecorded => format!("{noun} · no recorded result"),
        }
    }
}

fn short(command: &str) -> String {
    let flat = command.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= SHORT_COMMAND {
        flat
    } else {
        format!(
            "{}…",
            flat.chars().take(SHORT_COMMAND - 1).collect::<String>()
        )
    }
}

fn parsed(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        value => value.clone(),
    }
}

fn is_terminal(name: &str) -> bool {
    let short = name
        .rsplit("__")
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    matches!(
        short.as_str(),
        "terminal" | "shell" | "bash" | "run_command" | "exec" | "execute_command"
    )
}

/// The tool row's summary, for spotting file writes.
fn summary(messages: &[Message], index: usize) -> Option<(String, Summary, Value)> {
    let message = &messages[index];
    let id = message.tool_call_id.clone().unwrap_or_default();
    let (name, args) = tool_input(messages, index, &id);
    let args = args.map(parsed).unwrap_or(Value::Null);
    Some((name.to_owned(), activity_summary::tool(name, &args), args))
}

fn writes_files(summary: &Summary) -> bool {
    matches!(
        summary.verb(),
        "Editing" | "Writing" | "Creating" | "Removing" | "Moving" | "Copying"
    )
}

fn result(message: &Message) -> Value {
    message
        .content
        .as_ref()
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| serde_json::from_str(&message.text()).unwrap_or(Value::Null))
}

/// A terminal result covers the whole shell command. A successful `cd … && check`
/// also establishes the check's status, but other lists and pipelines can mask it.
fn check_status_is_attributable(command: &str, succeeded: bool) -> bool {
    let command = command.trim();
    let mut chars = command.char_indices().peekable();
    let mut quote = None;
    let mut stage_start = 0;
    while let Some((index, ch)) = chars.next() {
        match (quote, ch) {
            (Some(q), ch) if q == ch => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => {
                chars.next();
            }
            (_, '`') => return false,
            (_, '$') if chars.peek().is_some_and(|&(_, next)| next == '(') => return false,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(ch),
            (None, '&') if chars.peek().is_some_and(|&(_, next)| next == '&') => {
                if !succeeded || !command[stage_start..index].trim_start().starts_with("cd ") {
                    return false;
                }
                chars.next();
                stage_start = index + 2;
            }
            // File descriptor redirects such as 2>&1 and &>file keep one exit status.
            (None, '<' | '>') if chars.peek().is_some_and(|&(_, next)| next == '&') => {
                chars.next();
            }
            (None, '&') if chars.peek().is_some_and(|&(_, next)| next == '>') => {
                chars.next();
            }
            (None, '|' | ';' | '\n' | '&' | '(' | ')' | '#') => return false,
            _ => {}
        }
    }
    quote.is_none()
}

fn outcome(message: &Message, command: &str) -> Outcome {
    if message.tool_status.as_deref() == Some("running") {
        return Outcome::Running;
    }
    let value = result(message);
    let code = value["exit_code"].as_i64();
    if !check_status_is_attributable(command, code == Some(0)) {
        return Outcome::Unrecorded;
    }
    if let Some(code) = code {
        return if code == 0 {
            Outcome::Passed
        } else {
            Outcome::Failed(Some(code))
        };
    }
    if message.tool_status.as_deref() == Some("failed")
        || result_failed(message.content.as_ref(), &message.text())
    {
        return Outcome::Failed(None);
    }
    Outcome::Unrecorded
}

fn output(message: &Message) -> String {
    let value = result(message);
    let text = value["output"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| message.text());
    let count = text.chars().count();
    if count <= OUTPUT_TAIL {
        text
    } else {
        format!(
            "…\n{}",
            text.chars().skip(count - OUTPUT_TAIL).collect::<String>()
        )
    }
}

/// Every test and build command in the transcript, latest run per command, in first-run order.
pub fn checks(messages: &[Message]) -> Vec<Check> {
    scan(messages).0
}

/// The checks, and the rows of every run (earlier runs included).
fn scan(messages: &[Message]) -> (Vec<Check>, Vec<usize>) {
    let mut runs = Vec::new();
    let mut found: Vec<Check> = Vec::new();
    let mut last_write = None;
    for index in 0..messages.len() {
        if messages[index].role != "tool" {
            continue;
        }
        let Some((name, summary, args)) = summary(messages, index) else {
            continue;
        };
        if writes_files(&summary) {
            last_write = Some(index);
        }
        if !is_terminal(&name) {
            continue;
        }
        let command = args["command"]
            .as_str()
            .or(args["cmd"].as_str())
            .unwrap_or("");
        let kind = match activity_summary::command(command).live().as_str() {
            "Running tests" => CheckKind::Tests,
            "Building the project" => CheckKind::Build,
            _ => continue,
        };
        let key = command.split_whitespace().collect::<Vec<_>>().join(" ");
        runs.push(index);
        let check = Check {
            command: key.clone(),
            kind,
            outcome: outcome(&messages[index], command),
            index,
            runs: 1,
            edited_after: false,
            output: output(&messages[index]),
        };
        match found.iter_mut().find(|known| known.command == key) {
            Some(known) => {
                let runs = known.runs + 1;
                *known = Check { runs, ..check };
            }
            None => found.push(check),
        }
    }
    if let Some(write) = last_write {
        for check in &mut found {
            check.edited_after = write > check.index;
        }
    }
    (found, runs)
}

/// What the chat's folder says changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changes {
    /// The chat has no project folder.
    NoFolder,
    /// The folder's status has not been read (or could not be).
    Unknown,
    Files(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proof {
    pub changes: Changes,
    pub checks: Vec<Check>,
    /// Plain statements of what the evidence does not show.
    pub uncertain: Vec<String>,
}

impl Proof {
    pub fn passed(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.outcome == Outcome::Passed)
            .count()
    }
    pub fn failed(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| matches!(c.outcome, Outcome::Failed(_)))
            .count()
    }

    /// One calm line: changes, checks, then what needs a look.
    pub fn headline(&self) -> String {
        let changes = match self.changes {
            Changes::NoFolder => None,
            Changes::Unknown => Some("Changes not read".to_owned()),
            Changes::Files(0) => Some("No uncommitted changes".to_owned()),
            Changes::Files(1) => Some("1 file changed".to_owned()),
            Changes::Files(n) => Some(format!("{n} files changed")),
        };
        let checks = match (self.passed(), self.failed(), self.checks.len()) {
            (_, _, 0) => "no checks ran".to_owned(),
            (_, failed, _) if failed > 0 => plural(failed, "check failed", "checks failed"),
            (passed, _, total) if passed == total => {
                plural(passed, "check passed", "checks passed")
            }
            (passed, _, total) => format!("{passed} of {total} checks passed"),
        };
        let flagged = match self.uncertain.len() {
            0 => None,
            n => Some(plural(n, "thing to verify", "things to verify")),
        };
        let mut parts: Vec<String> = changes.into_iter().collect();
        parts.push(checks);
        parts.extend(flagged);
        let mut line = parts.join(" · ");
        if let Some(first) = line.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        line
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Failed tool rows that are not runs of a check (a check's earlier failed run is its history).
fn failed_tools(messages: &[Message], runs: &[usize]) -> usize {
    (0..messages.len())
        .filter(|&index| messages[index].role == "tool")
        .filter(|index| !runs.contains(index))
        .filter(|&index| {
            let message = &messages[index];
            message.tool_status.as_deref() == Some("failed")
                || (message.tool_status.as_deref() != Some("running")
                    && result_failed(message.content.as_ref(), &message.text()))
        })
        .count()
}

pub fn proof(messages: &[Message], running: bool, changes: Changes, todos: &[Todo]) -> Proof {
    let (checks, runs) = scan(messages);
    let mut uncertain = Vec::new();
    if running {
        uncertain.push("Work is still running, so this can change.".to_owned());
    }
    if changes == Changes::Unknown {
        uncertain
            .push("This chat's folder hasn't been read, so its changes aren't shown.".to_owned());
    }
    if matches!(changes, Changes::Files(n) if n > 0) && checks.is_empty() {
        uncertain.push(
            "No tests or builds ran in this chat, so these changes are unchecked.".to_owned(),
        );
    }
    for check in &checks {
        match check.outcome {
            Outcome::Passed if check.edited_after => uncertain.push(format!(
                "Files changed after “{}” passed, and it hasn't run since.",
                check.short()
            )),
            Outcome::Unrecorded => {
                uncertain.push(format!("“{}” has no recorded result.", check.short()))
            }
            Outcome::Running if !running => {
                uncertain.push(format!("“{}” never reported finishing.", check.short()))
            }
            _ => {}
        }
    }
    match failed_tools(messages, &runs) {
        0 => {}
        1 => uncertain.push("1 other step failed.".to_owned()),
        n => uncertain.push(format!("{n} other steps failed.")),
    }
    let done = todos
        .iter()
        .filter(|todo| matches!(todo.status.as_str(), "completed" | "done" | "cancelled"))
        .count();
    if done < todos.len() {
        let left = todos.len() - done;
        uncertain.push(if left == 1 {
            "1 planned step isn't marked done.".to_owned()
        } else {
            format!("{left} planned steps aren't marked done.")
        });
    }
    Proof {
        changes,
        checks,
        uncertain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(value: Value) -> Vec<Message> {
        serde_json::from_value(value).unwrap()
    }

    fn call(id: &str, name: &str, args: Value) -> Value {
        json!({"role": "assistant", "tool_calls": [
            {"id": id, "function": {"name": name, "arguments": args.to_string()}}]})
    }

    fn result(id: &str, content: Value) -> Value {
        json!({"role": "tool", "tool_call_id": id, "content": content.to_string()})
    }

    #[test]
    fn only_recorded_exit_codes_pass_and_later_edits_flag_the_check() {
        let messages = rows(json!([
            {"role": "user", "content": "Fix the parser"},
            call("a", "terminal", json!({"command": "cargo test -p parser"})),
            result("a", json!({"command": "cargo test -p parser", "output": "1 failed", "exit_code": 101})),
            call("b", "patch", json!({"path": "src/parser.rs"})),
            result("b", json!({"ok": true})),
            call("c", "terminal", json!({"command": "cargo  test -p parser"})),
            result("c", json!({"output": "ok", "exit_code": 0})),
            call("d", "terminal", json!({"command": "pytest tests/test_x.py"})),
            result("d", json!("plain text with no exit code")),
            call("e", "write_file", json!({"path": "README.md"})),
            result("e", json!({"ok": true})),
            call("f", "terminal", json!({"command": "ls -la"})),
            result("f", json!({"exit_code": 0})),
        ]));
        let found = checks(&messages);
        assert_eq!(found.len(), 2, "ls is not a check");
        assert_eq!(found[0].command, "cargo test -p parser");
        assert_eq!((found[0].outcome, found[0].runs), (Outcome::Passed, 2));
        assert_eq!(found[0].status(), "Tests passed");
        assert!(
            found[0].edited_after,
            "README.md was written after the passing run"
        );
        assert_eq!(found[1].outcome, Outcome::Unrecorded);
        assert_eq!(found[1].status(), "Tests · no recorded result");

        let proof = proof(&messages, false, Changes::Files(2), &[]);
        assert_eq!(proof.passed(), 1);
        assert!(
            proof
                .uncertain
                .iter()
                .any(|line| line.contains("cargo test -p parser")
                    && line.contains("hasn't run since"))
        );
        assert!(
            proof
                .uncertain
                .iter()
                .any(|line| line.contains("no recorded result"))
        );
        assert_eq!(
            proof.headline(),
            "2 files changed · 1 of 2 checks passed · 2 things to verify"
        );
    }

    #[test]
    fn a_failed_build_is_never_counted_as_passed() {
        let messages = rows(json!([
            call("a", "terminal", json!({"command": "npm run build"})),
            result("a", json!({"output": "error TS2304", "exit_code": 2})),
        ]));
        let proof = proof(&messages, false, Changes::Files(1), &[]);
        assert_eq!(proof.checks[0].status(), "Build failed · exit 2");
        assert_eq!((proof.passed(), proof.failed()), (0, 1));
        assert_eq!(proof.headline(), "1 file changed · 1 check failed");
        assert_eq!(proof.checks[0].output, "error TS2304");
    }

    #[test]
    fn compound_shell_status_does_not_supply_a_check_verdict() {
        for (command, code) in [
            ("pytest || true", 0),
            ("pytest | tee results.log", 0),
            ("pytest; true", 0),
            ("pytest & wait", 0),
            (r"pytest \>& wait", 0),
            ("pytest\ntrue", 0),
            ("pytest && false", 1),
            ("cd missing && pytest", 1),
        ] {
            let messages = rows(json!([
                call("a", "terminal", json!({"command": command})),
                result("a", json!({"output": "recorded output", "exit_code": code})),
            ]));
            let proof = proof(&messages, false, Changes::Files(1), &[]);
            assert_eq!(proof.checks.len(), 1, "{command}");
            assert_eq!(
                proof.checks[0].status(),
                "Tests · no recorded result",
                "{command}"
            );
            assert_eq!(proof.checks[0].output, "recorded output", "{command}");
            assert_eq!((proof.passed(), proof.failed()), (0, 0), "{command}");
        }
    }

    #[test]
    fn quoted_operators_and_redirections_keep_the_check_verdict() {
        let messages = rows(json!([
            call(
                "a",
                "terminal",
                json!({"command": "cd 'test dir' && pytest -k 'x|y' 2>&1"})
            ),
            result("a", json!({"exit_code": 0})),
            call(
                "b",
                "terminal",
                json!({"command": "pytest -k \"x;y\" > results.log"})
            ),
            result("b", json!({"exit_code": 1})),
        ]));
        let found = checks(&messages);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].outcome, Outcome::Passed);
        assert_eq!(found[1].outcome, Outcome::Failed(Some(1)));
    }

    #[test]
    fn unchecked_changes_unknown_folders_running_work_and_open_steps_are_stated() {
        let todos: Vec<Todo> = serde_json::from_value(json!([
            {"content": "a", "status": "completed"}, {"content": "b", "status": "pending"}]))
        .unwrap();
        let proof = proof(&[], true, Changes::Files(3), &todos);
        assert_eq!(
            proof.uncertain,
            [
                "Work is still running, so this can change.",
                "No tests or builds ran in this chat, so these changes are unchecked.",
                "1 planned step isn't marked done.",
            ]
        );
        let unknown = super::proof(&[], false, Changes::Unknown, &[]);
        assert_eq!(
            unknown.headline(),
            "Changes not read · no checks ran · 1 thing to verify"
        );
        let clean = super::proof(&[], false, Changes::NoFolder, &[]);
        assert_eq!(clean.headline(), "No checks ran");
        assert!(clean.uncertain.is_empty());
    }

    #[test]
    fn other_failed_steps_are_counted_and_long_output_keeps_its_end() {
        let long = format!("{}VERDICT", "x".repeat(OUTPUT_TAIL + 50));
        let messages = rows(json!([
            call("a", "read_file", json!({"path": "missing.rs"})),
            result("a", json!({"error": "not found"})),
            call("b", "terminal", json!({"command": "make test"})),
            result("b", json!({"output": long, "exit_code": 0})),
        ]));
        let proof = proof(&messages, false, Changes::Files(0), &[]);
        assert!(proof.uncertain.contains(&"1 other step failed.".to_owned()));
        assert!(proof.checks[0].output.ends_with("VERDICT"));
        assert!(proof.checks[0].output.chars().count() <= OUTPUT_TAIL + 2);
    }
}
