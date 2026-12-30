//! Public, human summaries of what the agent is doing: "Reading the Home
//! directory" instead of `ls ~`.
//!
//! These lines are shown in the transcript, on the subagent cards above the
//! composer and (spoken) in voice mode, so they follow one rule: describe the
//! *kind* of work and, at most, a short safe name. Raw commands, arguments,
//! URLs with paths or queries, file contents, reasoning text and anything
//! that looks like a secret never pass through. Unknown work falls back to a
//! generic phrase.
use serde_json::Value;

/// A summary in two tenses: "Reading README.md" while live, "Read README.md"
/// once settled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    verb: &'static str,
    object: String,
    /// The model's own one-line step label (a code tool's leading comment),
    /// already guarded. It reads the same in every tense.
    label: Option<String>,
}

impl Summary {
    fn new(verb: &'static str, object: impl Into<String>) -> Self {
        Self {
            verb,
            object: object.into(),
            label: None,
        }
    }

    fn labelled(label: String) -> Self {
        Self {
            verb: "Running",
            object: "code".into(),
            label: Some(label),
        }
    }

    /// The same work, on another machine: "Reading logs on archie".
    fn on_host(self, host: &str) -> Self {
        let object = if self.object.is_empty() {
            format!("on {host}")
        } else {
            format!("{} on {host}", self.object)
        };
        Self { object, ..self }
    }

    /// The kind of work in its present participle ("Editing", "Running"): what the step does,
    /// without its object.
    pub fn verb(&self) -> &'static str {
        if self.label.is_some() {
            "Running"
        } else {
            self.verb
        }
    }

    /// Present tense, for work in progress.
    pub fn live(&self) -> String {
        match &self.label {
            Some(label) => label.clone(),
            None => join(self.verb, &self.object),
        }
    }

    /// Past tense, for settled work.
    pub fn settled(&self) -> String {
        match &self.label {
            Some(label) => label.clone(),
            None => join(past(self.verb), &self.object),
        }
    }

    /// "Couldn't read README.md".
    pub fn failed(&self) -> String {
        if let Some(label) = &self.label {
            return format!("Failed: {label}");
        }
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
    ("Messaging", "Messaged", "Message"),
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
    ("Starting", "Started", "Start"),
    ("Stopping", "Stopped", "Stop"),
    ("Restarting", "Restarted", "Restart"),
    ("Reloading", "Reloaded", "Reload"),
    ("Downloading", "Downloaded", "Download"),
    ("Closing", "Closed", "Close"),
    ("Showing", "Showed", "Show"),
    ("Reacting to", "Reacted to", "React to"),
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
    let short = name
        .rsplit("__")
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let path = || {
        ["path", "file_path", "file", "filename", "target_file"]
            .iter()
            .find_map(|key| args[*key].as_str())
    };
    let url = || {
        args["url"]
            .as_str()
            .or_else(|| args["urls"].as_array()?.first()?.as_str())
            .and_then(domain)
    };
    let action = args["action"].as_str().unwrap_or("");
    match short.as_str() {
        "terminal" | "shell" | "bash" | "run_command" | "exec" | "execute_command" => command(
            args["command"]
                .as_str()
                .or(args["cmd"].as_str())
                .unwrap_or(""),
        ),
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
            let files = args["target"].as_str() == Some("files");
            match (args["path"].as_str(), files) {
                (Some(dir), true) => {
                    Summary::new("Looking for", format!("files in {}", folder(dir)))
                }
                (None, true) => Summary::new("Looking for", "files"),
                (Some(dir), false) => Summary::new("Searching", folder(dir)),
                (None, false) => Summary::new("Searching", "the project"),
            }
        }
        "list_directory" | "list_dir" | "ls" => Summary::new(
            "Reading",
            args["path"].as_str().map_or("a folder".into(), folder),
        ),
        "web_search" | "search_web" => Summary::new("Searching", "the web"),
        "x_search" => Summary::new("Searching", "X"),
        "web_extract" | "web_fetch" | "fetch" | "fetch_url" | "read_url" => {
            Summary::new("Reading", url().unwrap_or("a web page".into()))
        }
        "browser_navigate" | "browser_open" => {
            Summary::new("Opening", url().unwrap_or("a page".into()))
        }
        "browser_click" => Summary::new("Clicking", "on the page"),
        "browser_type" => Summary::new("Typing", "on the page"),
        "browser_scroll" => Summary::new("Scrolling", "the page"),
        "browser_snapshot" | "browser_vision" | "browser_get_images" | "browser_console" => {
            Summary::new("Looking at", "the page")
        }
        "browser_exec" | "browser_cdp" => code_label(args)
            .map(Summary::labelled)
            .unwrap_or_else(|| Summary::new("Using", "the browser")),
        "browser_dialog" => Summary::new("Checking", "a browser dialog"),
        "browser_vault" => Summary::new("Checking", "saved logins"),
        "execute_code" | "python" | "run_code" | "code_interpreter" => code_label(args)
            .map(Summary::labelled)
            .unwrap_or_else(|| Summary::new("Running", "code")),
        "computer_use" => match action {
            "screenshot" | "zoom" | "observe" => Summary::new("Looking at", "the screen"),
            a if a.contains("click") || a.contains("drag") => {
                Summary::new("Clicking", "on the screen")
            }
            "type" | "key" | "hotkey" => Summary::new("Typing", "on the screen"),
            "scroll" => Summary::new("Scrolling", "the screen"),
            _ => Summary::new("Using", "the computer"),
        },
        "delegate_task" | "subagent" | "task" | "spawn_agent" => match action {
            "list" => Summary::new("Checking", "subagents"),
            "stop" => Summary::new("Stopping", "a subagent"),
            "steer" => Summary::new("Sending", "a note to a subagent"),
            _ => Summary::new("Handing off", "work to a subagent"),
        },
        "todo" | "todo_write" | "todo_list" | "update_plan" | "todos" => {
            Summary::new("Planning", "next steps")
        }
        "memory" | "memory_write" | "remember" => Summary::new("Updating", "memory"),
        "session_search" | "memory_search" | "recall" => Summary::new("Recalling", "past chats"),
        "skill_view" => match args["name"]
            .as_str()
            .filter(|name| safe_name(name) && name.len() <= 40)
        {
            Some(name) => Summary::new("Reading", format!("the {name} skill")),
            None => Summary::new("Reading", "a skill"),
        },
        "skills_list" | "skills" => Summary::new("Checking", "skills"),
        "skill_manage" => Summary::new("Updating", "skills"),
        "vision_analyze" | "analyze_image" | "view_image" => Summary::new("Looking at", "an image"),
        "video_analyze" => Summary::new("Looking at", "a video"),
        "image_generate" | "generate_image" => Summary::new("Generating", "an image"),
        "video_generate" => Summary::new("Generating", "a video"),
        "text_to_speech" | "tts" => Summary::new("Speaking", ""),
        "send_message" | "notify" => Summary::new("Sending", "a message"),
        "react_to_message" => Summary::new("Reacting to", "a message"),
        "clarify" | "ask_user" => Summary::new("Asking", "you a question"),
        "process" | "process_status" | "process_manage" => match action {
            "list" => Summary::new("Checking", "background tasks"),
            "kill" => Summary::new("Stopping", "a background task"),
            "write" | "submit" | "send" => Summary::new("Sending", "input to a background task"),
            _ => Summary::new("Checking", "a background task"),
        },
        "read_terminal" => Summary::new("Reading", "the terminal"),
        "close_terminal" => Summary::new("Closing", "a terminal"),
        "focus_pane" => Summary::new("Switching", "panes"),
        "read_window_below" => Summary::new("Reading", "the window below"),
        "cronjob" | "cronjob_manage" | "schedule" | "routine" => match action {
            "list" | "get" | "status" => Summary::new("Checking", "jobs"),
            "remove" | "delete" => Summary::new("Removing", "a job"),
            _ => Summary::new("Scheduling", "a job"),
        },
        "mixture_of_agents" | "moa" => Summary::new("Asking", "other models"),
        "set_theme" => Summary::new("Updating", "the theme"),
        "show_tip" => Summary::new("Showing", "a tip"),
        "gui_tour" => Summary::new("Showing", "you around"),
        "desktop_preview" | "drive_preview" | "annotate_preview" | "open_preview" => {
            Summary::new("Opening", "a preview")
        }
        "desktop_project" if args["action"] == "message" => {
            Summary::new("Messaging", "another agent")
        }
        "desktop_project" => Summary::new("Updating", "the project"),
        "manage_connections" => Summary::new("Checking", "connections"),
        "manage_catalog" => Summary::new("Checking", "the catalog"),
        "pantheon_upstream" => Summary::new("Checking", "upstream updates"),
        "tool_search" => Summary::new("Looking for", "a tool"),
        "tool_describe" => Summary::new("Checking", "a tool"),
        "tool_call" => {
            // The bridge names the real tool: describe that one.
            let call = args["calls"]
                .as_array()
                .and_then(|calls| calls.first())
                .unwrap_or(args);
            match call["name"]
                .as_str()
                .filter(|inner| !inner.is_empty() && *inner != "tool_call")
            {
                Some(inner) => tool(inner, &call["arguments"]),
                None => Summary::new("Using", "a tool"),
            }
        }
        _ => {
            let using = Summary::new("Using", friendly_tool(&short));
            match path().map(place).or_else(url) {
                Some(object) => Summary::new("Using", format!("{} on {object}", using.object)),
                None => using,
            }
        }
    }
}

/// Longest model-written step label, in characters.
pub const LABEL_MAX: usize = 60;

/// A code tool's own step label: a leading one-line `#` or `//` comment
/// ("# Check disk usage"), when it is safe to show.
pub fn code_label(args: &Value) -> Option<String> {
    let code = args["code"].as_str().or(args["script"].as_str())?;
    let first = code.lines().map(str::trim).find(|line| !line.is_empty())?;
    if first.starts_with("#!") {
        return None;
    }
    let text = first
        .strip_prefix("//")
        .or_else(|| first.strip_prefix('#'))?
        .trim_start_matches(['#', '/'])
        .trim();
    label(text)
}

/// A free-form label, if it passes the same secret and URL guard as every
/// other line, trimmed to `LABEL_MAX` characters.
fn label(text: &str) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_ascii_lowercase();
    let leaks = secret(&text)
        || lower.contains("://")
        || lower.contains("www.")
        || text.contains(['@', '=', '`', '$', '{', '}'])
        || text.split_whitespace().any(|word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            // Keys and tokens: long runs mixing letters and digits.
            word.len() >= 20
                && word.chars().any(|c| c.is_ascii_digit())
                && word.chars().any(|c| c.is_ascii_alphabetic())
        })
        || text.split_whitespace().any(|word| {
            let parts: Vec<&str> = word.split('/').collect();
            // Paths name private places; a lone "a/b" in prose is fine.
            word.starts_with(['/', '~']) || parts.len() > 2
        });
    if text.is_empty() || leaks || !text.chars().any(char::is_alphabetic) {
        return None;
    }
    let mut chars = text.chars();
    let first = chars.next()?;
    let text: String = first.to_uppercase().chain(chars).collect();
    if text.chars().count() <= LABEL_MAX {
        return Some(text);
    }
    let cut: String = text.chars().take(LABEL_MAX - 1).collect();
    let cut = match cut.rfind(' ') {
        Some(space) if space > LABEL_MAX / 2 => cut[..space].to_owned(),
        _ => cut,
    };
    Some(format!(
        "{}…",
        cut.trim_end_matches([' ', ',', '.', ':', ';', '-'])
    ))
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
    if joined.is_empty() || secret(short) || !safe_name(&joined) || joined.len() > 32 {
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
    let mut words: Vec<&str> = tokens.iter().map(String::as_str).collect();
    // Wrappers say nothing about the step; environment assignments can hold
    // secrets. Drop both unseen.
    loop {
        match words.first().copied() {
            Some("sudo" | "env" | "time" | "nohup" | "nice" | "exec" | "command") => {
                words.remove(0);
                // `sudo -u someone cmd`: the wrapper's own flags and values.
                while let Some(flag) = words.first().copied().filter(|w| w.starts_with('-')) {
                    words.remove(0);
                    if matches!(flag, "-u" | "-g" | "-n" | "-C" | "-p") && !words.is_empty() {
                        words.remove(0);
                    }
                }
            }
            Some(word) if is_assignment(word) => {
                words.remove(0);
            }
            Some("timeout") => {
                words.remove(0);
                while words.first().is_some_and(|w| w.starts_with('-')) {
                    words.remove(0);
                }
                // The duration.
                if !words.is_empty() {
                    words.remove(0);
                }
            }
            _ => break,
        }
    }
    let Some(program) = words.first().copied() else {
        return Summary::new("Running", "a command");
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let rest = &words[1..];
    let operands = positional(rest, takes_value(program));
    let first_operand = operands.first().copied();
    let here = || cd_target.map_or("the current folder".to_owned(), folder);
    match program {
        "ls" | "dir" | "tree" | "exa" | "eza" => {
            Summary::new("Reading", first_operand.map_or_else(here, folder))
        }
        "cat" | "head" | "tail" | "less" | "more" | "bat" | "nl" | "wc" | "stat" | "file" => {
            Summary::new("Reading", first_operand.map_or("a file".into(), file))
        }
        "dmesg" => Summary::new("Reading", "kernel logs"),
        "journalctl" => Summary::new("Reading", "logs"),
        "sed" | "awk" if words.iter().any(|w| *w == "-i" || w.starts_with("-i")) => Summary::new(
            "Editing",
            operands.last().map_or("a file".into(), |p| file(p)),
        ),
        "sed" | "awk" | "jq" | "yq" => Summary::new("Reading", "a file"),
        "grep" | "rg" | "ag" | "ack" | "egrep" | "fgrep" => {
            // The pattern is the first operand unless `-e`/`-f` gave it; a
            // location may follow.
            let given = rest
                .iter()
                .any(|w| matches!(*w, "-e" | "-f" | "--regexp" | "--file"));
            match operands.get(usize::from(!given)) {
                Some(dir) => Summary::new("Searching", place(dir)),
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
        "cargo" | "npm" | "pnpm" | "yarn" | "bun" | "go" | "make" | "just" | "gradle" | "mvn"
        | "dotnet" | "swift" | "xcodebuild" => build(program, &operands),
        "npx" | "bunx" | "pnpx" => match first_operand {
            Some(tool)
                if tool.contains("test") || matches!(tool, "jest" | "vitest" | "playwright") =>
            {
                Summary::new("Running", "tests")
            }
            _ => Summary::new("Running", "a script"),
        },
        "pytest" | "jest" | "vitest" | "mocha" | "tox" | "nox" => Summary::new("Running", "tests"),
        "pip" | "pip3" | "uv" | "poetry" | "apt" | "apt-get" | "brew" | "dnf" | "yum"
        | "pacman" | "gem" | "conda" | "apk" | "zypper" | "snap" | "flatpak" | "pipx" => {
            if words.iter().any(|w| *w == "pytest") {
                Summary::new("Running", "tests")
            } else if operands
                .iter()
                .any(|w| matches!(*w, "install" | "add" | "sync"))
                || (program == "pacman" && rest.iter().any(|w| *w == "-S" || w.starts_with("-Sy")))
            {
                Summary::new("Installing", "packages")
            } else if operands
                .iter()
                .any(|w| matches!(*w, "remove" | "uninstall" | "purge"))
            {
                Summary::new("Removing", "packages")
            } else if operands.iter().any(|w| matches!(*w, "upgrade" | "update")) {
                Summary::new("Updating", "packages")
            } else if matches!(program, "uv" | "poetry") && operands.first() == Some(&"run") {
                Summary::new("Running", "a script")
            } else {
                Summary::new("Checking", "packages")
            }
        }
        "curl" | "wget" | "http" | "xh" => {
            let host = operands.iter().find_map(|w| domain(w));
            let saves = program == "wget"
                || rest
                    .iter()
                    .any(|w| matches!(*w, "-o" | "-O" | "--output" | "--remote-name"));
            let sends = rest.iter().any(|w| {
                matches!(
                    *w,
                    "-d" | "--data" | "--data-raw" | "--json" | "-F" | "--form" | "-T"
                )
            }) || rest
                .windows(2)
                .any(|pair| matches!(pair[0], "-X" | "--request") && pair[1] != "GET");
            match (saves, sends, host) {
                (true, _, Some(host)) => Summary::new("Downloading", format!("a file from {host}")),
                (true, _, None) => Summary::new("Downloading", "a file"),
                (_, true, Some(host)) => Summary::new("Sending", format!("a request to {host}")),
                (_, true, None) => Summary::new("Sending", "a web request"),
                (_, _, host) => Summary::new("Fetching", host.unwrap_or("a web page".into())),
            }
        }
        "python" | "python3" | "py" => {
            if words.iter().any(|w| *w == "pytest" || *w == "unittest") {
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
        "mkdir" => Summary::new("Creating", first_operand.map_or("a folder".into(), folder)),
        "touch" => Summary::new("Creating", first_operand.map_or("a file".into(), file)),
        "rm" | "rmdir" | "unlink" => {
            Summary::new("Removing", one_or_many(&operands, program == "rmdir"))
        }
        "mv" => Summary::new("Moving", sources(&operands)),
        "cp" => Summary::new("Copying", sources(&operands)),
        "rsync" | "scp" => copy(&operands),
        "echo" | "printf" | "tee" => Summary::new("Writing", "output"),
        "ps" | "top" | "htop" | "pgrep" | "lsof" | "ss" | "netstat" | "uptime" | "free" | "df"
        | "du" | "nvidia-smi" | "lscpu" | "lsblk" | "sensors" => {
            Summary::new("Checking", "the system")
        }
        "systemctl" | "service" | "launchctl" => service(program, &operands),
        "kill" | "pkill" | "killall" => Summary::new("Stopping", "a process"),
        "ssh" | "mosh" => remote(program, rest),
        "docker" | "podman" => containers(&operands),
        "kubectl" | "k9s" | "helm" => match operands.first().copied().unwrap_or("") {
            "logs" => Summary::new("Reading", "pod logs"),
            "apply" | "patch" | "scale" | "rollout" | "delete" | "create" | "edit" | "install"
            | "upgrade" => Summary::new("Updating", "the cluster"),
            _ => Summary::new("Checking", "the cluster"),
        },
        "pwd" | "whoami" | "hostname" | "uname" | "which" | "type" | "date" | "env"
        | "printenv" | "id" => Summary::new("Checking", "the environment"),
        "sleep" | "wait" => Summary::new("Waiting on", "a step"),
        "open" | "xdg-open" => Summary::new("Opening", "a file"),
        "chmod" | "chown" => Summary::new("Updating", "file permissions"),
        "tar" | "zip" | "unzip" | "gzip" | "gunzip" | "7z" => Summary::new("Copying", "an archive"),
        "diff" | "cmp" => Summary::new("Reviewing", "changes"),
        "ping" | "traceroute" | "dig" | "nslookup" | "host" => {
            match first_operand.and_then(host_name) {
                Some(host) => Summary::new("Checking", format!("the connection to {host}")),
                None => Summary::new("Checking", "the network"),
            }
        }
        "tmux" | "screen" => Summary::new("Checking", "terminal sessions"),
        "crontab" => Summary::new("Checking", "scheduled jobs"),
        "hermes" => Summary::new("Using", "Hermes"),
        // The shell's own `test -f x`, not a test suite.
        "test" | "[" | "[[" => Summary::new("Checking", "a file"),
        script if script.contains("test") => Summary::new("Running", "tests"),
        _ => Summary::new("Running", "a command"),
    }
}

/// Flags (per program) whose value is the next word, so the value is never
/// taken for an operand: `head -n 20 log.txt` reads log.txt, not "20".
fn takes_value(program: &str) -> &'static [&'static str] {
    match program {
        "head" | "tail" => &["-n", "-c", "--lines", "--bytes", "-s"],
        "grep" | "egrep" | "fgrep" => &[
            "-e",
            "-f",
            "-A",
            "-B",
            "-C",
            "-m",
            "--include",
            "--exclude",
            "--exclude-dir",
        ],
        "rg" => &[
            "-e",
            "-f",
            "-g",
            "-t",
            "-T",
            "-A",
            "-B",
            "-C",
            "-m",
            "--glob",
            "--type",
            "--max-count",
            "-j",
            "--max-depth",
        ],
        "find" => &[
            "-name",
            "-iname",
            "-type",
            "-maxdepth",
            "-mindepth",
            "-path",
            "-newer",
            "-mtime",
            "-size",
            "-exec",
            "-user",
        ],
        "ssh" | "mosh" => &[
            "-p", "-i", "-l", "-o", "-F", "-J", "-L", "-R", "-D", "-b", "-c", "-e", "-m", "-O",
            "-S", "-W", "-w", "-E", "-B", "-Q", "--ssh", "--port",
        ],
        "scp" => &["-P", "-i", "-o", "-F", "-J", "-c", "-l", "-S"],
        "rsync" => &["-e", "--rsh", "--exclude", "--include", "--filter", "-f"],
        "journalctl" => &[
            "-u", "--unit", "-n", "--lines", "--since", "--until", "-p", "-t", "-b", "-o",
            "--output",
        ],
        "systemctl" => &[
            "-H",
            "--host",
            "-M",
            "-t",
            "--type",
            "-p",
            "--property",
            "-n",
            "--lines",
        ],
        "docker" | "podman" => &[
            "-f",
            "--file",
            "-H",
            "--host",
            "--context",
            "-p",
            "-e",
            "-v",
            "--name",
            "-w",
            "--tail",
            "--since",
            "-u",
        ],
        "kubectl" => &["-n", "--namespace", "-l", "-o", "-c", "--context", "-f"],
        "curl" => &[
            "-o",
            "-H",
            "-X",
            "-d",
            "-u",
            "-A",
            "-e",
            "-F",
            "-T",
            "--data",
            "--header",
            "--request",
            "--output",
            "--user",
            "--json",
            "--data-raw",
            "--form",
            "-w",
            "-m",
            "--max-time",
        ],
        "wget" => &["-O", "-o", "-P", "--output-document", "-U", "--header"],
        "cp" | "mv" => &["-t", "--target-directory", "-S", "--suffix"],
        "mkdir" => &["-m", "--mode"],
        "tar" => &["-C", "-f"],
        "git" => &["-C", "-c"],
        "cargo" => &[
            "-p",
            "--package",
            "--manifest-path",
            "-j",
            "--jobs",
            "--target",
            "--features",
            "--bin",
            "--test",
        ],
        "npm" | "pnpm" | "yarn" => &["--prefix", "-C", "--filter", "-w", "--workspace"],
        "ping" => &["-c", "-i", "-W", "-w", "-s", "-t", "-I"],
        _ => &[],
    }
}

/// The words that are not flags or flag values.
fn positional<'a>(words: &[&'a str], valued: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut skip = false;
    for word in words {
        if skip {
            skip = false;
            continue;
        }
        if word.starts_with('-') && word.len() > 1 {
            skip = valued.contains(word);
            continue;
        }
        out.push(*word);
    }
    out
}

/// One named thing, or "files" for several.
fn one_or_many(operands: &[&str], folder_only: bool) -> String {
    match operands {
        [one] if folder_only => folder(one),
        [one] => place(one),
        _ => "files".into(),
    }
}

/// `cp a b` / `mv a dir/`: what moves is everything but the destination.
fn sources(operands: &[&str]) -> String {
    match operands {
        [one, _destination] => place(one),
        _ => "files".into(),
    }
}

/// A `user@host:path` operand's host, if it has one.
fn remote_host(operand: &str) -> Option<&str> {
    if operand.starts_with(['/', '.', '~']) {
        return None;
    }
    let (host, _) = operand.split_once(':')?;
    let host = host.rsplit('@').next()?;
    (!host.is_empty() && !host.contains('/')).then_some(host)
}

/// A host's name, if it is safe to show: the user is never part of it.
fn host_name(host: &str) -> Option<String> {
    let host = host.rsplit('@').next()?.trim_matches(['[', ']']);
    let ok = !host.is_empty()
        && host.len() <= 40
        && safe_name(host)
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c));
    ok.then(|| host.to_ascii_lowercase())
}

/// `scp`/`rsync`: "Copying files to archie", "from archie", or locally.
fn copy(operands: &[&str]) -> Summary {
    let Some((destination, sources)) = operands.split_last() else {
        return Summary::new("Copying", "files");
    };
    if let Some(host) = sources.iter().find_map(|s| remote_host(s)) {
        return Summary::new(
            "Copying",
            host_name(host).map_or("files from another machine".into(), |h| {
                format!("files from {h}")
            }),
        );
    }
    if let Some(host) = remote_host(destination) {
        return Summary::new(
            "Copying",
            host_name(host).map_or("files to another machine".into(), |h| {
                format!("files to {h}")
            }),
        );
    }
    Summary::new("Copying", one_or_many(sources, false))
}

/// `ssh host cmd…`: the remote command, described by the same rules, on
/// that host. With no command it is a session: "Connecting to archie".
fn remote(program: &str, words: &[&str]) -> Summary {
    // Flags (and their values) come before the host; everything after the
    // host is the remote command, flags included.
    let valued = takes_value(program);
    let mut index = 0;
    while let Some(word) = words.get(index).filter(|w| w.starts_with('-')) {
        index += if valued.contains(word) { 2 } else { 1 };
    }
    let Some((host, command_words)) = words.get(index..).and_then(<[&str]>::split_first) else {
        return Summary::new("Connecting to", "another machine");
    };
    let name = host_name(host);
    if command_words.is_empty() || program == "mosh" {
        return Summary::new("Connecting to", name.unwrap_or("another machine".into()));
    }
    let inner = command(&command_words.join(" "));
    inner.on_host(name.as_deref().unwrap_or("another machine"))
}

/// `systemctl restart nginx`: "Restarting the nginx service".
fn service(program: &str, operands: &[&str]) -> Summary {
    // `service NAME ACTION` puts the unit first; the others put the action first.
    let (action, unit) = match (program, operands) {
        ("service", [unit, action, ..]) => (*action, Some(*unit)),
        ("service", [unit]) => ("status", Some(*unit)),
        (_, [action, unit, ..]) => (*action, Some(*unit)),
        (_, [action]) => (*action, None),
        _ => ("status", None),
    };
    let object = unit
        .map(|unit| unit.trim_end_matches(".service"))
        .filter(|unit| safe_name(unit) && unit.len() <= 32 && !unit.contains(['*', '?']))
        .map_or("a service".into(), |unit| format!("the {unit} service"));
    match action {
        "restart" | "try-restart" | "reload-or-restart" | "kickstart" => {
            Summary::new("Restarting", object)
        }
        "start" | "load" | "bootstrap" => Summary::new("Starting", object),
        "stop" | "kill" | "unload" | "bootout" => Summary::new("Stopping", object),
        "reload" => Summary::new("Reloading", object),
        "daemon-reload" => Summary::new("Reloading", "services"),
        "enable" | "disable" | "mask" | "unmask" | "edit" | "set-property" => {
            Summary::new("Updating", object)
        }
        "list-units" | "list-unit-files" | "list-timers" | "list" | "--failed" => {
            Summary::new("Checking", "services")
        }
        _ => Summary::new("Checking", object),
    }
}

/// `docker`/`podman` subcommands, including `compose`.
fn containers(operands: &[&str]) -> Summary {
    let (compose, sub) = match operands {
        ["compose", sub, ..] => (true, *sub),
        ["compose"] => (true, ""),
        [sub, ..] => (false, *sub),
        [] => (false, ""),
    };
    let many = if compose { "containers" } else { "a container" };
    match sub {
        "logs" => Summary::new("Reading", "container logs"),
        "ps" | "ls" | "top" | "stats" | "inspect" => Summary::new("Checking", "containers"),
        "images" => Summary::new("Checking", "container images"),
        "build" => Summary::new("Building", "a container image"),
        "pull" => Summary::new("Downloading", "a container image"),
        "push" => Summary::new("Pushing", "a container image"),
        "run" => Summary::new("Running", "a container"),
        "exec" => Summary::new("Running", "a command in a container"),
        "up" | "start" | "create" => Summary::new("Starting", many),
        "down" | "stop" | "kill" => Summary::new("Stopping", many),
        "restart" => Summary::new("Restarting", many),
        "rm" | "rmi" | "prune" => Summary::new("Removing", "containers"),
        _ => Summary::new("Checking", "containers"),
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
    "secret",
    "token",
    "password",
    "passwd",
    "credential",
    "apikey",
    "api_key",
    "private",
    "id_rsa",
    "id_ed25519",
    ".pem",
    ".key",
    ".p12",
    ".pfx",
    ".env",
    "shadow",
    "keychain",
    "cookie",
    "auth.json",
    ".netrc",
    ".pgpass",
    "oauth",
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
        assert_eq!(
            command("ls -la /home/someone/").live(),
            "Reading the Home directory"
        );
        assert_eq!(command("ls").live(), "Reading the current folder");
        assert_eq!(
            command("cd ~/Projects/app && ls").live(),
            "Reading the app folder"
        );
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
            ("rm -rf build", "Removing the build folder"),
            ("rm a.txt b.txt", "Removing files"),
            ("ssh archie uptime", "Checking the system on archie"),
            ("weird-binary --do-things", "Running a command"),
            ("", "Running a command"),
            // Flag values are never taken for the object.
            ("tail -n 50 /var/log/app.log", "Reading app.log"),
            ("head -c 200 notes.md", "Reading notes.md"),
            ("rg -t rust 'fn main' src", "Searching the src folder"),
            ("grep -e TODO -r lib", "Searching the lib folder"),
            (
                "journalctl -u hermes-gateway -n 200 --no-pager",
                "Reading logs",
            ),
            ("dmesg | tail", "Reading kernel logs"),
            ("systemctl restart nginx", "Restarting the nginx service"),
            (
                "sudo systemctl status hermes-gateway.service",
                "Checking the hermes-gateway service",
            ),
            ("systemctl --user daemon-reload", "Reloading services"),
            ("service postgresql stop", "Stopping the postgresql service"),
            ("docker ps -a", "Checking containers"),
            ("docker logs -f --tail 20 web", "Reading container logs"),
            ("docker compose up -d", "Starting containers"),
            ("docker build -t app .", "Building a container image"),
            ("kubectl logs pod/x -n prod", "Reading pod logs"),
            (
                "wget https://example.org/file.tar.gz",
                "Downloading a file from example.org",
            ),
            (
                "curl -X POST -d @body.json https://api.example.com/v1",
                "Sending a request to api.example.com",
            ),
            ("curl -sSL https://docs.rs/gpui", "Fetching docs.rs"),
            ("scripts/run_tests.sh tests/gateway", "Running tests"),
            ("uv run pytest tests/x.py", "Running tests"),
            ("npx vitest run", "Running tests"),
            ("pacman -Syu", "Installing packages"),
            ("apt-get remove foo", "Removing packages"),
            ("mkdir -p src/widgets", "Creating the widgets folder"),
            ("cp README.md docs/", "Copying README.md"),
            ("mv old.rs new.rs", "Moving old.rs"),
            ("cp a b c dest/", "Copying files"),
            ("timeout 30 cargo test", "Running tests"),
            ("sudo -u postgres psql", "Running a command"),
            ("test -f Cargo.toml", "Checking a file"),
            ("pkill -f server", "Stopping a process"),
            ("ping -c 3 archie", "Checking the connection to archie"),
        ];
        for (raw, want) in cases {
            assert_eq!(command(raw).live(), want, "{raw}");
        }
    }

    #[test]
    fn remote_work_names_the_host_and_describes_the_command() {
        let cases = [
            ("ssh archie journalctl -u x", "Reading logs on archie"),
            ("ssh christopher@archie", "Connecting to archie"),
            (
                "ssh -p 2222 -i ~/.ssh/id_ed25519 deploy@noah 'tail -n 5 /var/log/syslog'",
                "Reading syslog on noah",
            ),
            (
                "ssh archie 'journalctl -u x | grep err'",
                "Reading logs on archie",
            ),
            ("ssh -t archie", "Connecting to archie"),
            (
                "ssh archie systemctl restart hermes",
                "Restarting the hermes service on archie",
            ),
            ("ssh archie weird-thing", "Running a command on archie"),
            ("mosh archie", "Connecting to archie"),
            ("scp build.tar.gz archie:/tmp/", "Copying files to archie"),
            (
                "scp -P 2222 me@archie:/var/log/app.log .",
                "Copying files from archie",
            ),
            (
                "rsync -av -e ssh dist/ archie:/srv/app/",
                "Copying files to archie",
            ),
            (
                "rsync -av archie:backups/ ./restore/",
                "Copying files from archie",
            ),
            ("rsync -a src/ dst/", "Copying the src folder"),
        ];
        for (raw, want) in cases {
            assert_eq!(command(raw).live(), want, "{raw}");
        }
        let settled = command("ssh archie journalctl -u x");
        assert_eq!(settled.settled(), "Read logs on archie");
        assert_eq!(settled.failed(), "Couldn't read logs on archie");
        // A host that is not a safe name never shows; the user never shows.
        for raw in [
            "ssh 'secret-token-host' ls",
            "ssh user@$(cat .env) ls",
            "scp f.txt deploy@my_api_key_box:/x",
        ] {
            let text = command(raw).live();
            assert!(text.contains("another machine"), "{raw} -> {text}");
            for leak in ["secret", "token", "deploy", "api_key", ".env"] {
                assert!(!text.contains(leak), "{raw} -> {text}");
            }
        }
        assert!(
            !command("ssh christopher@archie ls")
                .live()
                .contains("christopher")
        );
    }

    #[test]
    fn code_tools_use_their_own_comment_as_the_step_label() {
        let run = |code: &str| tool("execute_code", &json!({ "code": code }));
        assert_eq!(
            run("# check disk usage\nimport shutil").live(),
            "Check disk usage"
        );
        assert_eq!(
            run("\n  // Count the open tabs\nreturn 1").settled(),
            "Count the open tabs"
        );
        assert_eq!(
            tool(
                "browser_exec",
                &json!({"code": "# Read the pricing table\nawait page.x()"})
            )
            .live(),
            "Read the pricing table"
        );
        assert_eq!(run("# Read pricing").failed(), "Failed: Read pricing");
        // No comment, a shebang or an unsafe comment: the generic line.
        for code in [
            "import os",
            "#!/usr/bin/env python3\nprint(1)",
            "# fetch https://api.example.com/v1?token=abc",
            "# use key sk-live-1234567890abcdefghij",
            "# read /home/christopher/.ssh/config",
            "# set API_KEY=abc",
            "# load the .env file",
            "#",
            "# ---",
        ] {
            assert_eq!(run(code).live(), "Running code", "{code}");
        }
        assert_eq!(
            tool("browser_exec", &json!({"code": "await x()"})).live(),
            "Using the browser"
        );
        let long = run(&format!("# {}", "word ".repeat(30)));
        assert!(long.live().chars().count() <= LABEL_MAX, "{}", long.live());
        assert!(long.live().ends_with('…'));
        assert!(!run("# Step one\n# step two").live().contains('\n'));
    }

    #[test]
    fn shipped_tools_read_like_a_person_describing_them() {
        let cases = [
            (
                "process_manage",
                json!({"action": "list"}),
                "Checking background tasks",
            ),
            (
                "process_manage",
                json!({"action": "kill", "session_id": "p1"}),
                "Stopping a background task",
            ),
            ("todo_list", json!({"todos": []}), "Planning next steps"),
            (
                "cronjob_manage",
                json!({"action": "create", "prompt": "x"}),
                "Scheduling a job",
            ),
            ("cronjob_manage", json!({"action": "list"}), "Checking jobs"),
            (
                "skill_view",
                json!({"name": "github-pr"}),
                "Reading the github-pr skill",
            ),
            ("skill_manage", json!({"name": "x"}), "Updating skills"),
            (
                "search_files",
                json!({"pattern": "secret", "target": "files", "path": "src"}),
                "Looking for files in the src folder",
            ),
            (
                "search_files",
                json!({"pattern": "my password"}),
                "Searching the project",
            ),
            ("read_terminal", json!({}), "Reading the terminal"),
            (
                "computer_use",
                json!({"action": "screenshot"}),
                "Looking at the screen",
            ),
            (
                "computer_use",
                json!({"action": "left_click", "x": 1}),
                "Clicking on the screen",
            ),
            (
                "video_generate",
                json!({"prompt": "a cat"}),
                "Generating a video",
            ),
            (
                "delegate_task",
                json!({"goal": "do the private thing"}),
                "Handing off work to a subagent",
            ),
            (
                "tool_call",
                json!({"name": "read_file", "arguments": {"path": "src/lib.rs"}}),
                "Reading lib.rs",
            ),
            (
                "tool_call",
                json!({"calls": [{"name": "desktop_project",
                    "arguments": {"action": "message", "name": "Ben", "text": "private"}}]}),
                "Messaging another agent",
            ),
            (
                "tool_call",
                json!({"calls": [{"name": "web_search", "arguments": {"query": "q"}}]}),
                "Searching the web",
            ),
            ("x_search", json!({"query": "private"}), "Searching X"),
            // Unknown and MCP tools: their name, and an object only when safe.
            (
                "mcp__github__list_issues",
                json!({"query": "is:open bug"}),
                "Using list issues",
            ),
            (
                "mcp__files__stat",
                json!({"path": "/srv/app/Cargo.toml"}),
                "Using stat on Cargo.toml",
            ),
            (
                "mcp__web__get",
                json!({"url": "https://docs.rs/x?token=1"}),
                "Using get on docs.rs",
            ),
            (
                "mcp__files__stat",
                json!({"path": "/srv/app/.env"}),
                "Using stat on a private file",
            ),
            ("mcp__x__api_key_reader", json!({}), "Using a tool"),
        ];
        for (name, args, want) in cases {
            assert_eq!(tool(name, &args).live(), want, "{name} {args}");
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
        assert_eq!(
            command("cat ~/.ssh/id_rsa").live(),
            "Reading a private file"
        );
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
            tool(
                "mcp__hermes__web_search",
                &json!({"query": "my bank password"})
            )
            .live(),
            "Searching the web"
        );
        assert_eq!(
            tool("terminal", &json!("{\"command\": \"ls ~\"}")).settled(),
            "Read the Home directory"
        );
        assert_eq!(
            tool(
                "web_extract",
                &json!({"urls": ["https://www.docs.rs/gpui?q=1"]})
            )
            .live(),
            "Reading docs.rs"
        );
        assert_eq!(
            tool("patch", &json!({"path": "config/.env.local"})).live(),
            "Editing a private file"
        );
        assert_eq!(
            tool("frobnicate_widgets", &Value::Null).live(),
            "Using frobnicate widgets"
        );
        assert_eq!(thinking().live(), "Thinking");
        assert_eq!(thinking().settled(), "Thought it through");
    }
}
