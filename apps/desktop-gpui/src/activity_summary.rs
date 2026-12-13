//! Public, human summaries of what the agent is doing: "Reading the Home
//! directory" instead of `ls ~`.
//!
//! These lines are shown in the transcript, the Praxis dock and (spoken) in
//! voice mode, so they follow one rule: describe the *kind* of work and, at
//! most, a short safe name. Raw commands, arguments, URLs with paths or
//! queries, file contents, reasoning text and anything that looks like a
//! secret never pass through. Unknown work falls back to a generic phrase.
use serde_json::Value;

/// A summary in two tenses: "Reading README.md" while live, "Read README.md"
/// once settled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    verb: &'static str,
    object: String,
}

impl Summary {
    fn new(verb: &'static str, object: impl Into<String>) -> Self {
        Self {
            verb,
            object: object.into(),
        }
    }

    /// Present tense, for work in progress.
    pub fn live(&self) -> String {
        join(self.verb, &self.object)
    }

    /// Past tense, for settled work.
    pub fn settled(&self) -> String {
        join(past(self.verb), &self.object)
    }

    /// "Couldn't read README.md".
    pub fn failed(&self) -> String {
        let base = base_form(self.verb);
        join(&format!("Couldn't {}", base.to_lowercase()), &self.object)
    }
}

fn join(verb: &str, object: &str) -> String {
    if object.is_empty() {
        verb.to_owned()
    } else {
        format!("{verb} {object}")
    }
}

/// (present participle, past, base) for every verb this module emits.
const VERBS: &[(&str, &str, &str)] = &[
    ("Reading", "Read", "Read"),
    ("Searching", "Searched", "Search"),
    ("Looking for", "Looked for", "Look for"),
    ("Running", "Ran", "Run"),
    ("Checking", "Checked", "Check"),
    ("Editing", "Edited", "Edit"),
    ("Writing", "Wrote", "Write"),
    ("Fetching", "Fetched", "Fetch"),
    ("Installing", "Installed", "Install"),
    ("Building", "Built", "Build"),
    ("Creating", "Created", "Create"),
    ("Removing", "Removed", "Remove"),
    ("Moving", "Moved", "Move"),
    ("Copying", "Copied", "Copy"),
    ("Thinking", "Thought it through", "Think it through"),
    ("Using", "Used", "Use"),
    ("Opening", "Opened", "Open"),
    ("Browsing", "Browsed", "Browse"),
    ("Asking", "Asked", "Ask"),
    ("Updating", "Updated", "Update"),
    ("Recalling", "Recalled", "Recall"),
    ("Handing off", "Handed off", "Hand off"),
    ("Looking at", "Looked at", "Look at"),
    ("Generating", "Generated", "Generate"),
    ("Sending", "Sent", "Send"),
    ("Connecting to", "Connected to", "Connect to"),
    ("Committing", "Committed", "Commit"),
    ("Pushing", "Pushed", "Push"),
    ("Switching", "Switched", "Switch"),
    ("Reviewing", "Reviewed", "Review"),
    ("Planning", "Planned", "Plan"),
    ("Scheduling", "Scheduled", "Schedule"),
    ("Clicking", "Clicked", "Click"),
    ("Typing", "Typed", "Type"),
    ("Scrolling", "Scrolled", "Scroll"),
    ("Speaking", "Spoke", "Speak"),
    ("Testing", "Tested", "Test"),
    ("Waiting on", "Waited on", "Wait on"),
];

fn past(verb: &'static str) -> &'static str {
    VERBS
        .iter()
        .find(|(ing, _, _)| *ing == verb)
        .map_or(verb, |(_, past, _)| past)
}

fn base_form(verb: &'static str) -> &'static str {
    VERBS
        .iter()
        .find(|(ing, _, _)| *ing == verb)
        .map_or(verb, |(_, _, base)| base)
}

/// The summary for one tool call. `args` is the call's JSON arguments (an
/// object, or a JSON-encoded string of one).
pub fn tool(name: &str, args: &Value) -> Summary {
    let parsed;
    let args = match args {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &parsed
        }
        value => value,
    };
    let short = name.rsplit("__").next().unwrap_or(name).to_ascii_lowercase();
    let path = || {
        ["path", "file_path", "file", "filename", "target_file"]
            .iter()
            .find_map(|key| args[*key].as_str())
    };
    match short.as_str() {
        "terminal" | "shell" | "bash" | "run_command" | "exec" | "execute_command" => {
            command(args["command"].as_str().or(args["cmd"].as_str()).unwrap_or(""))
        }
        "read_file" | "view_file" | "open_file" | "cat" => {
            Summary::new("Reading", path().map_or("a file".into(), file))
        }
        "write_file" | "create_file" => {
            Summary::new("Writing", path().map_or("a file".into(), file))
        }
        "patch" | "edit_file" | "apply_patch" | "str_replace" | "replace_in_file" | "edit" => {
            Summary::new("Editing", path().map_or("a file".into(), file))
        }
        "search_files" | "grep" | "find_files" | "glob" | "search" => {
            match args["path"].as_str() {
                Some(dir) => Summary::new("Searching", folder(dir)),
                None => Summary::new("Searching", "the project"),
            }
        }
        "list_directory" | "list_dir" | "ls" => Summary::new(
            "Reading",
            args["path"].as_str().map_or("a folder".into(), folder),
        ),
        "web_search" | "search_web" => Summary::new("Searching", "the web"),
        "web_extract" | "web_fetch" | "fetch" | "fetch_url" | "read_url" => {
            let url = args["url"]
                .as_str()
                .or_else(|| args["urls"].as_array()?.first()?.as_str());
            Summary::new("Reading", url.and_then(domain).unwrap_or("a web page".into()))
        }
        "browser_navigate" | "browser_open" => Summary::new(
            "Opening",
            args["url"]
                .as_str()
                .and_then(domain)
                .unwrap_or("a page".into()),
        ),
        "browser_click" => Summary::new("Clicking", "on the page"),
        "browser_type" => Summary::new("Typing", "on the page"),
        "browser_scroll" => Summary::new("Scrolling", "the page"),
        "browser_snapshot" | "browser_vision" | "browser_get_images" | "browser_console" => {
            Summary::new("Looking at", "the page")
        }
        "execute_code" | "python" | "run_code" | "code_interpreter" => {
            Summary::new("Running", "code")
        }
        "delegate_task" | "subagent" | "task" | "spawn_agent" => {
            Summary::new("Handing off", "part of the work")
        }
        "todo" | "todo_write" | "update_plan" | "todos" => Summary::new("Planning", "next steps"),
        "memory" | "memory_write" | "remember" => Summary::new("Updating", "memory"),
        "session_search" | "memory_search" | "recall" => Summary::new("Recalling", "past chats"),
        "skill_view" | "skills_list" | "skill_manage" | "skills" => {
            Summary::new("Checking", "skills")
        }
        "vision_analyze" | "analyze_image" | "view_image" => Summary::new("Looking at", "an image"),
        "image_generate" | "generate_image" => Summary::new("Generating", "an image"),
        "text_to_speech" | "tts" => Summary::new("Speaking", ""),
        "send_message" | "notify" => Summary::new("Sending", "a message"),
        "clarify" | "ask_user" => Summary::new("Asking", "you a question"),
        "process" | "process_status" => Summary::new("Checking", "a background task"),
        "cronjob" | "schedule" | "routine" => Summary::new("Scheduling", "a routine"),
        "mixture_of_agents" | "moa" => Summary::new("Asking", "other models"),
        _ => Summary::new("Using", friendly_tool(&short)),
    }
}

/// The summary for a thinking step: never the reasoning itself.
pub fn thinking() -> Summary {
    Summary::new("Thinking", "")
}

/// A tool name as a person would say it: `mcp__hermes__web_search` → "web search".
fn friendly_tool(short: &str) -> String {
    let words: Vec<&str> = short
        .split(['_', '-', '.'])
        .filter(|word| !word.is_empty())
        .collect();
    let joined = words.join(" ");
    if joined.is_empty() || !safe_name(&joined) || joined.len() > 32 {
        "a tool".into()
    } else {
        joined
    }
}

/// Describes a shell command by what it does, never by what it says.
pub fn command(raw: &str) -> Summary {
    // Only the first stage of a pipeline or list says what the step is for;
    // `cd x && cmd` is about `cmd`.
    let mut stages = raw
        .split(['|', ';', '\n'])
        .flat_map(|part| part.split("&&"))
        .flat_map(|part| part.split("||"))
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let mut stage = stages.next().unwrap_or("");
    let mut cd_target = None;
    while let Some(rest) = stage.strip_prefix("cd ") {
        cd_target = Some(rest.trim());
        match stages.next() {
            Some(next) => stage = next,
            None => {
                return Summary::new("Opening", cd_target.map_or("a folder".into(), folder));
            }
        }
    }
    let tokens = shell_words(stage);
    let words: Vec<&str> = tokens
        .iter()
        .map(String::as_str)
        // Environment assignments can hold secrets; drop them unseen.
        .skip_while(|word| {
            *word == "sudo"
                || *word == "env"
                || *word == "time"
                || *word == "nohup"
                || is_assignment(word)
        })
        .collect();
    let Some(program) = words.first() else {
        return Summary::new("Running", "a command");
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let operands: Vec<&str> = words[1..]
        .iter()
        .copied()
        .filter(|word| !word.starts_with('-'))
        .collect();
    let first_operand = operands.first().copied();
    let here = || cd_target.map_or("the current folder".to_owned(), folder);
    match program {
        "ls" | "dir" | "tree" | "exa" | "eza" => {
            Summary::new("Reading", first_operand.map_or_else(here, folder))
        }
        "cat" | "head" | "tail" | "less" | "more" | "bat" | "nl" | "wc" | "stat" | "file" => {
            Summary::new("Reading", first_operand.map_or("a file".into(), file))
        }
        "sed" | "awk" if words.iter().any(|w| *w == "-i" || w.starts_with("-i")) => {
            Summary::new("Editing", operands.last().map_or("a file".into(), |p| file(p)))
        }
        "sed" | "awk" | "jq" | "yq" => Summary::new("Reading", "a file"),
        "grep" | "rg" | "ag" | "ack" | "egrep" | "fgrep" => {
            // The pattern is the first operand; a location may follow.
            match operands.get(1) {
                Some(dir) => Summary::new("Searching", folder(dir)),
                None => Summary::new("Searching", cd_target.map_or("files".into(), folder)),
            }
        }
        "find" | "fd" | "locate" => Summary::new(
            "Looking for",
            match first_operand {
                Some(dir) if program == "find" => format!("files in {}", folder(dir)),
                _ => "files".into(),
            },
        ),
        "git" => git(&operands),
        "gh" => Summary::new("Checking", "GitHub"),
        "cargo" | "npm" | "pnpm" | "yarn" | "bun" | "go" | "make" | "just" | "gradle"
        | "mvn" | "dotnet" | "swift" | "xcodebuild" => build(program, &operands),
        "pytest" | "jest" | "vitest" | "mocha" | "tox" | "nox" => {
            Summary::new("Running", "tests")
        }
        "pip" | "pip3" | "uv" | "poetry" | "apt" | "apt-get" | "brew" | "dnf" | "pacman"
        | "gem" | "conda" => {
            if operands.iter().any(|w| matches!(*w, "install" | "add" | "sync")) {
                Summary::new("Installing", "packages")
            } else if program == "uv" && operands.first() == Some(&"run") {
                Summary::new("Running", "a script")
            } else {
                Summary::new("Checking", "packages")
            }
        }
        "curl" | "wget" | "http" | "xh" => Summary::new(
            "Fetching",
            operands
                .iter()
                .find_map(|w| domain(w))
                .unwrap_or("a web page".into()),
        ),
        "python" | "python3" | "py" => {
            if words.iter().any(|w| *w == "pytest") {
                Summary::new("Running", "tests")
            } else {
                Summary::new("Running", "a Python script")
            }
        }
        "node" | "deno" | "tsx" | "ts-node" => Summary::new("Running", "a script"),
        "bash" | "sh" | "zsh" | "fish" => match first_operand {
            Some(script) if script.contains("test") => Summary::new("Running", "tests"),
            _ => Summary::new("Running", "a script"),
        },
        "mkdir" => Summary::new("Creating", "a folder"),
        "touch" => Summary::new("Creating", first_operand.map_or("a file".into(), file)),
        "rm" | "rmdir" | "unlink" => Summary::new("Removing", "files"),
        "mv" => Summary::new("Moving", "files"),
        "cp" | "rsync" => Summary::new("Copying", "files"),
        "echo" | "printf" | "tee" => Summary::new("Writing", "output"),
        "ps" | "top" | "htop" | "pgrep" | "lsof" | "ss" | "netstat" | "uptime" | "free"
        | "df" | "du" | "nvidia-smi" => Summary::new("Checking", "the system"),
        "systemctl" | "journalctl" | "service" | "launchctl" => {
            Summary::new("Checking", "a service")
        }
        "kill" | "pkill" | "killall" => Summary::new("Checking", "running processes"),
        "ssh" | "scp" | "mosh" => Summary::new("Connecting to", "another machine"),
        "docker" | "podman" | "kubectl" => Summary::new("Checking", "containers"),
        "pwd" | "whoami" | "hostname" | "uname" | "which" | "type" | "date" | "env"
        | "printenv" => Summary::new("Checking", "the environment"),
        "sleep" | "wait" => Summary::new("Waiting on", "a step"),
        "open" | "xdg-open" => Summary::new("Opening", "a file"),
        "chmod" | "chown" => Summary::new("Updating", "file permissions"),
        "tar" | "zip" | "unzip" | "gzip" | "gunzip" | "7z" => Summary::new("Copying", "an archive"),
        _ => Summary::new("Running", "a command"),
    }
}

fn git(operands: &[&str]) -> Summary {
    match operands.first().copied().unwrap_or("") {
        "status" => Summary::new("Checking", "git status"),
        "diff" | "show" => Summary::new("Reviewing", "changes"),
        "log" | "blame" | "shortlog" | "reflog" => Summary::new("Reading", "git history"),
        "commit" => Summary::new("Committing", "changes"),
        "push" => Summary::new("Pushing", "changes"),
        "pull" | "fetch" | "clone" => Summary::new("Fetching", "updates"),
        "checkout" | "switch" => Summary::new("Switching", "branches"),
        "add" | "rm" | "mv" | "restore" | "reset" | "stash" | "merge" | "rebase"
        | "cherry-pick" => Summary::new("Updating", "the repository"),
        "branch" | "tag" | "remote" | "worktree" => Summary::new("Checking", "branches"),
        "grep" => Summary::new("Searching", "the repository"),
        _ => Summary::new("Using", "git"),
    }
}

fn build(program: &str, operands: &[&str]) -> Summary {
    let sub = operands.first().copied().unwrap_or("");
    let sub = if sub == "run" {
        operands.get(1).copied().unwrap_or("")
    } else {
        sub
    };
    match sub {
        s if s.contains("test") || s == "nextest" => Summary::new("Running", "tests"),
        "build" | "check" | "compile" | "clippy" | "lint" | "tsc" | "typecheck" | "bundle" => {
            Summary::new("Building", "the project")
        }
        "install" | "add" | "ci" | "i" | "fetch" | "update" | "get" => {
            Summary::new("Installing", "packages")
        }
        "fmt" | "format" | "prettier" => Summary::new("Updating", "formatting"),
        _ if program == "make" || program == "just" => Summary::new("Building", "the project"),
        _ => Summary::new("Running", "a project task"),
    }
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

const SECRET_HINTS: &[&str] = &[
    "secret", "token", "password", "passwd", "credential", "apikey", "api_key", "private",
    "id_rsa", "id_ed25519", ".pem", ".key", ".p12", ".pfx", ".env", "shadow", "keychain",
    "cookie", "auth.json", ".netrc", ".pgpass", "oauth",
];

fn secret(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SECRET_HINTS.iter().any(|hint| lower.contains(hint))
}

fn safe_name(name: &str) -> bool {
    !secret(name)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-+()@".contains(c))
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    File,
    Folder,
    Unknown,
}

/// A path known to be a file: `src/main.rs` → "main.rs", `.env` → "a private file".
pub fn file(path: &str) -> String {
    place_as(path, Shape::File)
}

/// A path known to be a folder: `~` → "the Home directory", `src` → "the src folder".
pub fn folder(path: &str) -> String {
    place_as(path, Shape::Folder)
}

/// A path as a short, safe place name, guessing file or folder from its shape.
pub fn place(path: &str) -> String {
    place_as(path, Shape::Unknown)
}

/// Splits one command stage into words, honouring single and double quotes
/// and backslash escapes: enough to find operands (nothing is executed).
fn shell_words(stage: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = stage.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                started = true;
            }
            None if c == '\\' => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

fn place_as(path: &str, shape: Shape) -> String {
    let path = path.trim().trim_matches(['"', '\'']);
    let trimmed = path.trim_end_matches(['/', '\\']);
    if is_home(trimmed) {
        return "the Home directory".into();
    }
    match trimmed {
        "" if path.starts_with('/') => return "the whole disk".into(),
        "" | "." | "./" => return "the current folder".into(),
        ".." => return "the parent folder".into(),
        _ => {}
    }
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    if name.contains(['*', '?', '$', '`', '{']) {
        return "matching files".into();
    }
    let folder = match shape {
        Shape::File => false,
        Shape::Folder => true,
        Shape::Unknown => path.ends_with(['/', '\\']) || (!name.contains('.') && !secret(name)),
    };
    if !safe_name(name) || name.chars().count() > 40 {
        return if folder {
            "a folder".into()
        } else {
            "a private file".into()
        };
    }
    if folder {
        format!("the {name} folder")
    } else {
        name.to_owned()
    }
}

fn is_home(path: &str) -> bool {
    if matches!(path, "~" | "$HOME" | "${HOME}" | "%USERPROFILE%") {
        return true;
    }
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    parts.len() == 2 && matches!(parts[0], "home" | "Users")
        || (parts.len() == 3 && parts[0].ends_with(':') && parts[1] == "Users")
}

/// Only the host of a URL: no path, query, fragment or credentials.
fn domain(url: &str) -> Option<String> {
    let rest = url
        .trim_matches(['"', '\''])
        .split_once("://")
        .map(|(_, rest)| rest)?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?.trim_start_matches("www.");
    let ok = !host.is_empty()
        && host.len() <= 60
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn home_listing_reads_like_a_person_said_it() {
        let s = command("ls ~");
        assert_eq!(s.live(), "Reading the Home directory");
        assert_eq!(s.settled(), "Read the Home directory");
        assert_eq!(s.failed(), "Couldn't read the Home directory");
        assert_eq!(command("ls -la /home/someone/").live(), "Reading the Home directory");
        assert_eq!(command("ls").live(), "Reading the current folder");
        assert_eq!(command("cd ~/Projects/app && ls").live(), "Reading the app folder");
    }

    #[test]
    fn commands_are_described_never_echoed() {
        let cases = [
            ("cat README.md | head -20", "Reading README.md"),
            ("rg 'fn main' src", "Searching the src folder"),
            ("grep -rn TODO", "Searching files"),
            ("git status --short", "Checking git status"),
            ("git diff HEAD~1", "Reviewing changes"),
            ("cargo test --lib", "Running tests"),
            ("pnpm run build", "Building the project"),
            ("pip install requests", "Installing packages"),
            ("python3 scripts/x.py --flag", "Running a Python script"),
            ("rm -rf build", "Removing files"),
            ("ssh archie uptime", "Connecting to another machine"),
            ("weird-binary --do-things", "Running a command"),
            ("", "Running a command"),
        ];
        for (raw, want) in cases {
            assert_eq!(command(raw).live(), want, "{raw}");
        }
    }

    #[test]
    fn secrets_and_urls_never_leak() {
        for raw in [
            "API_KEY=sk-live-123 curl https://user:pw@api.example.com/v1/x?token=abc",
            "OPENAI_API_KEY=sk-123 python3 run.py",
            "cat ~/.ssh/id_rsa",
            "cat .env",
            "export TOKEN=abc; ls",
        ] {
            let text = command(raw).live();
            for leak in ["sk-", "token=", "pw@", "id_rsa", ".env", "abc", "/v1/"] {
                assert!(!text.contains(leak), "{raw} -> {text}");
            }
        }
        assert_eq!(
            command("curl -s https://user:pw@api.example.com/v1/x?token=abc").live(),
            "Fetching api.example.com"
        );
        assert_eq!(command("cat ~/.ssh/id_rsa").live(), "Reading a private file");
        assert_eq!(place("/etc/shadow"), "a private file");
        assert_eq!(folder("src/"), "the src folder");
        assert_eq!(file("Makefile"), "Makefile");
        assert_eq!(
            shell_words(r#"rg "a b" 'c d' e\ f"#),
            ["rg", "a b", "c d", "e f"]
        );
    }

    #[test]
    fn tools_use_their_arguments_safely() {
        assert_eq!(
            tool("read_file", &json!({"path": "/home/x/repo/src/main.rs"})).live(),
            "Reading main.rs"
        );
        assert_eq!(
            tool("mcp__hermes__web_search", &json!({"query": "my bank password"})).live(),
            "Searching the web"
        );
        assert_eq!(
            tool("terminal", &json!("{\"command\": \"ls ~\"}")).settled(),
            "Read the Home directory"
        );
        assert_eq!(
            tool("web_extract", &json!({"urls": ["https://www.docs.rs/gpui?q=1"]})).live(),
            "Reading docs.rs"
        );
        assert_eq!(
            tool("patch", &json!({"path": "config/.env.local"})).live(),
            "Editing a private file"
        );
        assert_eq!(tool("frobnicate_widgets", &Value::Null).live(), "Using frobnicate widgets");
        assert_eq!(thinking().live(), "Thinking");
        assert_eq!(thinking().settled(), "Thought it through");
    }
}
