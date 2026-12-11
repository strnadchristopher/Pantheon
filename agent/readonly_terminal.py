"""Fail-closed classifier for terminal commands that may share a parallel tool batch.

A ``terminal`` call joins a parallel run only when every part of its command is on an
explicit allowlist of commands that neither write, start other programs, nor wait forever
in the ways listed below. Anything this module cannot parse, does not recognise, or finds
ambiguous returns ``False`` and stays a sequential barrier, exactly as on ``main``.

What admission buys is limited on purpose: the planner (``tool_dispatch_helpers``) runs an
admitted command concurrently only with other pure readers. It never shares a run with a
writer (``write_file``/``patch``) or any tool with side effects, wherever that writer
points, because a shell command's read set (absolute paths, globs, ``git -C``, a repo's
``.git``) cannot be bounded from its text. So the classifier only has to guarantee "does
not write and does not depend on another reader", not "touches only these paths".

Parsing: ``shlex`` in POSIX mode with comments disabled (bash only starts a comment at a
word boundary, shlex anywhere, so ``cat a#; rm b`` would otherwise hide ``rm``). Every
construct where shlex and bash could disagree, or that runs code, is refused before
tokenising: command/process substitution, ``${``, ``$[``, ANSI-C ``$'..'`` and locale
``$".."`` quoting (shlex reads ``$'\\''`` differently), newlines, and any redirection other
than ``2>/dev/null`` / ``2>&1``. Every all-punctuation token must be ``|``, ``&&``, ``||``
or ``;`` (so ``|&``, ``&>``, ``>|``, ``;;`` and a trailing ``&`` are refused).

Residual risk, documented rather than handled: the terminal sources the user's login-shell
functions and aliases, so a user who redefines ``git`` or ``ls`` as something that writes
gets that behaviour in parallel; git's own config can run programs from ``git diff``/``log``
(``diff.external``, textconv drivers, ``core.fsmonitor``). These run identically on the
sequential path; only their concurrency with another *reader* is new.
"""

from __future__ import annotations

import shlex
from typing import Callable, Iterable

# Characters shlex(punctuation_chars=True) groups into operator tokens.
_PUNCT = frozenset("();<>|&")
_CHAIN_OPS = frozenset({"|", "&&", "||", ";"})
# Substrings that execute code, change quoting rules, or expand with assignment.
_FORBIDDEN_SUBSTRINGS = ("`", "$(", "${", "$[", "$'", '$"', "\n", "\r", "\x00")
# Any other truthy terminal argument (background, pty, notify, ...) changes how the command runs.
_ALLOWED_ARG_KEYS = frozenset({"command", "workdir", "timeout"})
# Above the foreground cap the terminal promotes the call to a tracked background process.
_FOREGROUND_TIMEOUT_CAP_S = 600


def _short_cluster_has(tokens: Iterable[str], letters: str) -> bool:
    """True when any short-option token (``-abc``, not ``--long``) contains one of *letters*.
    Attached values (``-ufoo``) are scanned too: that can only refuse more, never admit."""
    return any(t.startswith("-") and not t.startswith("--") and any(c in t[1:] for c in letters) for t in tokens)


def _has_long(tokens: Iterable[str], names: Iterable[str]) -> bool:
    """True when any token is ``--name`` or ``--name=...`` (or a GNU-style unique prefix of
    it, which getopt accepts: ``--fol`` means ``--follow``)."""
    names = tuple(names)
    for t in tokens:
        if not t.startswith("--") or len(t) <= 2:
            continue
        flag = t.split("=", 1)[0]
        if any(name == flag or (name.startswith(flag) and len(flag) >= 4) for name in names):
            return True
    return False


def _positionals(tokens: list[str], value_flags: frozenset[str] = frozenset()) -> list[str]:
    """Non-option tokens, skipping the separate value of any option in *value_flags*."""
    out: list[str] = []
    skip = False
    for t in tokens:
        if skip:
            skip = False
        elif t in value_flags:
            skip = True
        elif not t.startswith("-") or t == "-":
            out.append(t)
    return out


def _always(_rest: list[str]) -> bool:
    return True


def _deny(short: str = "", long: Iterable[str] = (), exact: Iterable[str] = ()) -> Callable[[list[str]], bool]:
    """Validator refusing the given short letters (in any cluster), long options and exact tokens."""
    exact_set = frozenset(exact)
    long_t = tuple(long)

    def check(rest: list[str]) -> bool:
        if exact_set.intersection(rest):
            return False
        if short and _short_cluster_has(rest, short):
            return False
        return not (long_t and _has_long(rest, long_t))

    return check


def _only_flags(allowed: frozenset[str], *, positionals: bool = False) -> Callable[[list[str]], bool]:
    def check(rest: list[str]) -> bool:
        return all(t in allowed or (positionals and not t.startswith("-")) for t in rest)

    return check


def _uniq(rest: list[str]) -> bool:
    # ``uniq [INPUT [OUTPUT]]``: a second operand is a file uniq writes.
    return len(_positionals(rest, frozenset({"-f", "-s", "-w"}))) <= 1


_HOSTNAME_FLAGS = frozenset({
    "-f", "--fqdn", "--long", "-s", "--short", "-i", "--ip-address", "-I", "--all-ip-addresses",
    "-d", "--domain", "-A", "--all-fqdns", "-a", "--alias", "-V", "--version", "-h", "--help",
})

# ── git ──────────────────────────────────────────────────────────────────────────────────

_GIT_READ_SUBCOMMANDS = frozenset({
    "status", "diff", "log", "show", "rev-parse", "ls-files", "ls-tree", "describe", "blame",
    "shortlog", "rev-list", "merge-base", "cat-file", "check-ignore", "check-attr",
    "count-objects", "name-rev", "show-ref", "for-each-ref", "grep", "ls-remote", "whatchanged",
    "show-branch", "diff-tree", "diff-files", "diff-index", "range-diff",
})
# Options (any subcommand) that write a file, run a program, or hand files to a pager/editor.
_GIT_DENY_LONG = (
    "--output", "--ext-diff", "--textconv", "--filters", "--open-files-in-pager", "--upload-pack",
    "--receive-pack", "--exec", "--edit",
)
_GIT_BRANCH_LIST_FLAGS = frozenset({
    "-a", "--all", "-r", "--remotes", "--show-current", "-v", "-vv", "--verbose", "-i",
    "--ignore-case", "--color", "--no-color", "--column", "--no-column", "--no-abbrev", "-q", "--quiet",
    "--omit-empty",
})
_GIT_BRANCH_VALUE_FLAGS = frozenset({"--contains", "--no-contains", "--merged", "--no-merged", "--points-at"})
_GIT_BRANCH_EQ_PREFIXES = ("--sort=", "--format=", "--color=", "--column=", "--abbrev=")
_GIT_TAG_LIST_FLAGS = frozenset({
    "-i", "--ignore-case", "--color", "--no-color", "--column", "--no-column", "--omit-empty",
})
_GIT_TAG_EQ_PREFIXES = ("--sort=", "--format=", "--color=", "--column=", "-n")
_GIT_CONFIG_MODES = frozenset({"--get", "--get-all", "--get-regexp", "--get-urlmatch", "--list", "-l"})
_GIT_CONFIG_SAFE = _GIT_CONFIG_MODES | frozenset({
    "--global", "--system", "--local", "--worktree", "--show-origin", "--show-scope",
    "--name-only", "-z", "--null", "--includes", "--no-includes", "--bool", "--int",
    "--path", "--expiry-date",
})
_GIT_CONFIG_EQ_PREFIXES = ("--file=", "--blob=", "--type=", "--default=")


def _git_listing(rest: list[str], plain: frozenset[str], eq_prefixes: tuple[str, ...],
                 value_flags: frozenset[str]) -> bool:
    """``git branch`` / ``git tag`` in list mode only. Every token must be a known listing
    option; a positional (which would name a ref to create) needs an explicit ``--list``."""
    has_list = False
    has_positional = False
    i = 0
    while i < len(rest):
        t = rest[i]
        if t in ("-l", "--list"):
            has_list = True
        elif t in value_flags:
            i += 1  # its commit argument
        elif t in plain or any(t.startswith(p) for p in eq_prefixes) or any(t.startswith(f + "=") for f in value_flags):
            pass
        elif t.startswith("-"):
            return False
        else:
            has_positional = True
        i += 1
    return has_list or not has_positional


def _git_config(rest: list[str]) -> bool:
    if rest and rest[0] in ("get", "list"):  # git >= 2.46 subcommand form
        return all(t in _GIT_CONFIG_SAFE or t == "--all" or t.startswith(_GIT_CONFIG_EQ_PREFIXES)
                   or not t.startswith("-") for t in rest[1:])
    i = 0
    has_mode = False
    while i < len(rest):
        t = rest[i]
        if t in _GIT_CONFIG_MODES:
            has_mode = True
        elif t in ("-f", "--file", "--blob", "--type", "--default"):
            i += 1
        elif not (t in _GIT_CONFIG_SAFE or t.startswith(_GIT_CONFIG_EQ_PREFIXES) or not t.startswith("-")):
            return False
        i += 1
    return has_mode


def _git_remote(rest: list[str]) -> bool:
    args = list(rest)
    while args and args[0] in ("-v", "--verbose"):
        args.pop(0)
    return not args or args[0] in ("show", "get-url")


def _git_subcommand_ok(sub: str, args: list[str]) -> bool:
    if sub in _GIT_READ_SUBCOMMANDS:
        # ``git grep -O<cmd>`` opens matches with <cmd>; ``git ls-remote -u <cmd>`` runs <cmd>.
        if sub == "grep" and any(a.startswith("-O") for a in args):
            return False
        return not (sub == "ls-remote" and _short_cluster_has(args, "u"))
    if sub == "branch":
        return _git_listing(args, _GIT_BRANCH_LIST_FLAGS, _GIT_BRANCH_EQ_PREFIXES, _GIT_BRANCH_VALUE_FLAGS)
    if sub == "tag":
        return _git_listing(args, _GIT_TAG_LIST_FLAGS, _GIT_TAG_EQ_PREFIXES, _GIT_BRANCH_VALUE_FLAGS)
    if sub == "config":
        return _git_config(args)
    if sub == "remote":
        return _git_remote(args)
    if sub == "stash":
        return bool(args) and args[0] in ("list", "show")
    if sub == "worktree":
        return bool(args) and args[0] == "list"
    if sub == "reflog":
        return not args or args[0] == "show" or args[0].startswith("-")
    return False


def _git(rest: list[str]) -> bool:
    """Only ``-C <dir>``, ``--no-pager``/``-P`` and ``--no-optional-locks`` may precede the
    subcommand: ``-c k=v``, ``--exec-path``, ``--git-dir`` and aliases all refuse."""
    i = 0
    while i < len(rest):
        t = rest[i]
        if t == "-C" and i + 1 < len(rest):
            i += 2
        elif t in ("--no-pager", "-P", "--no-optional-locks"):
            i += 1
        else:
            break
    if i >= len(rest):
        return False
    sub, args = rest[i], rest[i + 1:]
    if _has_long(args, _GIT_DENY_LONG):
        return False
    return _git_subcommand_ok(sub, args)


# ── gh, systemctl, journalctl, docker, package managers ─────────────────────────────────

_GH_READ_PAIRS = frozenset({
    ("pr", "view"), ("pr", "diff"), ("pr", "list"), ("pr", "checks"), ("pr", "status"),
    ("issue", "view"), ("issue", "list"), ("issue", "status"),
    ("run", "view"), ("run", "list"),
    ("repo", "view"), ("repo", "list"),
    ("release", "view"), ("release", "list"),
    ("auth", "status"),
})


def _gh(rest: list[str]) -> bool:
    # ``--web``/``-w`` opens a browser; ``--watch`` blocks until checks finish.
    if _has_long(rest, ("--web", "--watch")) or _short_cluster_has(rest, "w"):
        return False
    return rest == ["status"] or (len(rest) >= 2 and (rest[0], rest[1]) in _GH_READ_PAIRS)


_SYSTEMCTL_READ_VERBS = frozenset({
    "status", "is-active", "is-enabled", "is-failed", "list-units", "list-timers",
    "list-unit-files", "list-sockets", "show", "cat",
})
_SYSTEMCTL_PRE_VERB_FLAGS = frozenset({
    "--user", "--system", "--no-pager", "-l", "--full", "-a", "--all", "--plain",
    "--no-legend", "-q", "--quiet",
})


def _systemctl(rest: list[str]) -> bool:
    # The verb must be the first token after value-less flags: ``systemctl -t status restart x``
    # would otherwise read ``status`` (a value) as the verb.
    for t in rest:
        if t in _SYSTEMCTL_PRE_VERB_FLAGS:
            continue
        return t in _SYSTEMCTL_READ_VERBS
    return False


_JOURNALCTL_DENY = _deny(
    short="f",
    long=("--follow", "--rotate", "--flush", "--sync", "--relinquish-var", "--smart-relinquish-var",
          "--vacuum-size", "--vacuum-time", "--vacuum-files", "--setup-keys", "--update-catalog",
          "--cursor-file"),
)


def _docker(rest: list[str]) -> bool:
    if not rest or rest[0] not in ("ps", "images", "inspect", "info", "version", "logs"):
        return False
    return rest[0] != "logs" or not (_short_cluster_has(rest[1:], "f") or _has_long(rest[1:], ("--follow",)))


def _first_arg_in(allowed: frozenset[str]) -> Callable[[list[str]], bool]:
    def check(rest: list[str]) -> bool:
        return bool(rest) and rest[0] in allowed

    return check


_COMMANDS: dict[str, Callable[[list[str]], bool]] = {
    **{name: _always for name in (
        "ls", "dir", "stat", "cat", "head", "nl", "wc", "du", "df", "diff", "cmp", "comm",
        "readlink", "realpath", "basename", "dirname", "which", "whereis", "ps", "pgrep",
        "uname", "whoami", "id", "groups", "printenv", "uptime", "free", "nproc", "lscpu",
        "lsblk", "lsof", "grep", "egrep", "fgrep", "cut", "tr", "paste", "column", "jq", "od",
        "hexdump", "strings", "sha256sum", "sha1sum", "sha512sum", "md5sum", "cksum", "rev",
        "tac", "fold", "pwd",
    )},
    "tree": _deny(short="oR", long=("--output",)),            # -o FILE; -R writes 00Tree.html per dir
    "file": _deny(short="C", long=("--compile",)),            # -C compiles a magic file
    "date": _deny(short="s", long=("--set",)),                # -s sets the clock
    "hostname": _only_flags(_HOSTNAME_FLAGS),                 # an operand sets the hostname
    "ss": _deny(short="KD", long=("--kill", "--diag")),       # -K kills sockets; -D dumps to FILE
    "tail": _deny(short="fF", long=("--follow", "--retry")),  # follow never returns
    "sort": _deny(short="o", long=("--output", "--compress-program")),
    "uniq": _uniq,
    "find": _deny(exact=("-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0",
                         "-fprintf", "-fls")),
    "fd": _deny(short="xX", long=("--exec", "--exec-batch")),
    "fdfind": _deny(short="xX", long=("--exec", "--exec-batch")),
    "rg": _deny(long=("--pre", "--hostname-bin")),           # --pre runs a program per file
    "git": _git,
    "gh": _gh,
    "systemctl": _systemctl,
    "journalctl": _JOURNALCTL_DENY,
    "docker": _docker,
    "pip": _first_arg_in(frozenset({"list", "show", "freeze", "--version", "-V"})),
    "pip3": _first_arg_in(frozenset({"list", "show", "freeze", "--version", "-V"})),
    "npm": _first_arg_in(frozenset({"ls", "list", "view", "info", "outdated", "--version", "-v"})),
    "cargo": _first_arg_in(frozenset({"--version", "-V"})),   # metadata/tree may write Cargo.lock
}


def _tokenize(command: str) -> list[str] | None:
    if any(s in command for s in _FORBIDDEN_SUBSTRINGS):
        return None
    try:
        lexer = shlex.shlex(command, posix=True, punctuation_chars=True)
        lexer.whitespace_split = True
        lexer.commenters = ""
        return list(lexer)
    except ValueError:
        return None


def _strip_stderr_redirects(tokens: list[str]) -> list[str] | None:
    """Drop ``2>/dev/null`` and ``2>&1``; refuse every other redirection or operator."""
    out: list[str] = []
    i = 0
    while i < len(tokens):
        if tokens[i] == "2" and tokens[i + 1:i + 3] in ([">", "/dev/null"], [">&", "1"]):
            i += 3
            continue
        tok = tokens[i]
        if ("<" in tok or ">" in tok) or (tok and set(tok) <= _PUNCT and tok not in _CHAIN_OPS):
            return None
        out.append(tok)
        i += 1
    return out


def _segments(tokens: list[str]) -> list[list[str]] | None:
    segments: list[list[str]] = [[]]
    for tok in tokens:
        if tok in _CHAIN_OPS:
            if not segments[-1]:
                return None
            segments.append([])
        else:
            segments[-1].append(tok)
    return segments if segments[-1] else None


def _segment_ok(segment: list[str]) -> bool:
    head, rest = segment[0], segment[1:]
    # A path-qualified head (./cat, /tmp/x/git) or an assignment prefix (FOO=1 git) is not
    # the allowlisted program.
    if "/" in head or "=" in head:
        return False
    validator = _COMMANDS.get(head)
    return validator is not None and validator(rest)


def is_parallel_safe_terminal_call(function_args: dict) -> bool:
    """True only when this ``terminal`` call is a foreground command made entirely of
    allowlisted read-only programs (``echo`` allowed as a separator between them)."""
    if not isinstance(function_args, dict):
        return False
    if any(key not in _ALLOWED_ARG_KEYS and value not in (None, False, 0, "", [])
           for key, value in function_args.items()):
        return False
    timeout = function_args.get("timeout")
    if timeout is not None and not (isinstance(timeout, int) and 0 < timeout <= _FOREGROUND_TIMEOUT_CAP_S):
        return False
    command = function_args.get("command")
    if not isinstance(command, str) or not command.strip():
        return False
    tokens = _tokenize(command.strip())
    cleaned = _strip_stderr_redirects(tokens) if tokens else None
    segments = _segments(cleaned) if cleaned else None
    if not segments:
        return False
    readers = 0
    for segment in segments:
        if segment[0] == "echo" and len(segments) > 1:
            continue
        if not _segment_ok(segment):
            return False
        readers += 1
    return readers > 0


__all__ = ["is_parallel_safe_terminal_call"]
