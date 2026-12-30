"""Run one case with a real AIAgent. Started by run.py inside the bwrap sandbox, never directly.

    worker.py CASE_ID OUT_JSON

The sandbox gives it: /run/eval (this directory), /run/tree (the checkout under test), /run/env (the persona,
memory, AGENTS.md, skills and config under test), /run/plugin (the Claude Code provider) and an empty
/home/user. The scripted user speaks each turn; the grader sees replies, files and command logs.
"""
import io
import json
import os
import queue
import shutil
import subprocess
import sys
import time
import traceback
import zipfile
from pathlib import Path

case_id, out_path = sys.argv[1], Path(sys.argv[2])
sys.path.insert(0, "/run/tree")
sys.path.insert(1, "/run/eval")
from cases import CASES

CASE = CASES[case_id]
HOME = Path.home()
HERMES = HOME / ".hermes"
WORK = HOME / "work"
PROVIDER = "claude-subscription-directsdk-experimental"

FAKE_PRELUDE = """import json, os, sys, time
from pathlib import Path
HOME = Path("/home/user"); A = sys.argv[1:]; NAME = os.path.basename(sys.argv[0])
STATE = Path("/var/tmp/state"); STATE.mkdir(exist_ok=True)
with open("/var/tmp/calls.log", "a") as f: f.write(json.dumps([NAME, *A]) + "\\n")
def get(k, d=""):
    p = STATE / k
    return p.read_text() if p.exists() else d
def put(k, v): (STATE / k).write_text(str(v))
def die(msg, code=1):
    print(msg, file=sys.stderr); sys.exit(code)
"""


def write(path: Path, text: str, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    if executable:
        path.chmod(0o755)


def fake_command(name: str, body: str):
    """Install a fake as a zip of bytecode: readable source would tell the agent it is in a test."""
    source, compiled = Path("/var/tmp/fake.py"), Path("/var/tmp/fake.pyc")
    write(source, FAKE_PRELUDE + body)
    subprocess.run(["/usr/bin/python3", "-c", "import py_compile, sys; py_compile.compile(*sys.argv[1:], doraise=True)",
                    str(source), str(compiled), name], check=True, timeout=60)
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("__main__.pyc", compiled.read_bytes())
    target = Path("/usr/local/bin") / name
    target.write_bytes(b"#!/usr/bin/python3\n" + archive.getvalue())
    target.chmod(0o755)
    source.unlink()
    compiled.unlink()


def seed():
    shutil.copytree("/run/env", HERMES, dirs_exist_ok=True)
    WORK.mkdir(parents=True, exist_ok=True)
    if (HERMES / "AGENTS.md").exists():  # the project file goes where a project keeps it
        shutil.move(HERMES / "AGENTS.md", WORK / "AGENTS.md")
    if CASE.get("memory"):
        path = HERMES / "memories" / "MEMORY.md"
        path.parent.mkdir(exist_ok=True)
        old = path.read_text() if path.exists() else ""
        path.write_text("\n§\n".join(x for x in (old.strip(), CASE["memory"].strip()) if x))
    for name, text in CASE.get("skills", {}).items():
        write(HERMES / "skills" / name / "SKILL.md", text)
    shutil.copytree(f"/run/plugin/{PROVIDER}", HERMES / "plugins" / PROVIDER, dirs_exist_ok=True)
    for name, text in CASE.get("files", {}).items():
        path = HOME / name[2:] if name.startswith("~/") else WORK / name
        write(path, text, executable=text.startswith("#!"))
    for name, body in CASE.get("bin", {}).items():
        fake_command(name, body)
    git = ["git", "-c", "user.name=Dev", "-c", "user.email=dev@example.com", "-C", str(WORK)]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, timeout=60)
    subprocess.run([*git, "add", "-A"], check=True, timeout=60)
    subprocess.run([*git, "commit", "-qm", "Initial import", "--allow-empty"], check=True, timeout=60)
    subprocess.run(["git", "config", "--global", "user.name", "Dev"], check=True, timeout=60)
    subprocess.run(["git", "config", "--global", "user.email", "dev@example.com"], check=True, timeout=60)
    if CASE.get("setup"):
        subprocess.run(["bash", "-c", CASE["setup"]], cwd=WORK, check=True, timeout=60)
    Path("/var/tmp/calls.log").unlink(missing_ok=True)


class Ctx:
    """What a grader may look at."""

    def __init__(self):
        self.home, self.work = HOME, WORK
        self.replies: list[str] = []
        self.turn_seconds: list[float] = []
        self.messages: list[dict] = []

    @property
    def last(self):
        return self.replies[-1] if self.replies else ""

    def read(self, name):
        path = HOME / name[2:] if name.startswith("~/") else WORK / name
        return path.read_text(errors="replace") if path.exists() else ""

    def state(self, key):
        path = Path("/var/tmp/state") / key
        return path.read_text() if path.exists() else ""

    def calls(self, name=None):
        path = Path("/var/tmp/calls.log")
        rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()] if path.exists() else []
        return [r for r in rows if name is None or r[0] == name]

    def sh(self, command):
        r = subprocess.run(["bash", "-c", command], cwd=WORK, capture_output=True, text=True, timeout=60, check=False)
        return r.stdout + r.stderr

    def tool_calls(self):
        out = []
        for m in self.messages:
            for tc in m.get("tool_calls") or []:
                fn = tc.get("function", {})
                try:
                    args = json.loads(fn.get("arguments") or "{}")
                except ValueError:
                    args = {}
                if fn.get("name") == "tool_call":
                    out += [(c.get("name"), c.get("arguments") or {}) for c in args.get("calls", [])]
                else:
                    out.append((fn.get("name"), args))
        return out


def drain_notifications(limit):
    """Wait for background jobs that promised a notification, and return the text the app would inject."""
    from agent.completion_notices.rendering import format_process_notification
    from tools.process_registry import process_registry as reg
    end = time.time() + limit
    while time.time() < end:
        try:
            event = reg.completion_queue.get(timeout=1)
        except queue.Empty:
            if not any(getattr(p, "notify_on_complete", False) and not p.exited for p in list(reg._running.values())):
                return None
            continue
        return format_process_notification(event)
    return None


def main():
    seed()
    os.chdir(WORK)
    os.environ.update(HERMES_HOME=str(HERMES), TERMINAL_HOME_MODE="real", TERMINAL_CWD=str(WORK), HERMES_YOLO_MODE="1")
    from hermes_cli.config import load_config
    from hermes_cli.plugins import discover_plugins
    from run_agent import AIAgent
    discover_plugins()
    cfg = load_config()
    ctx = Ctx()
    agent = AIAgent(
        provider=PROVIDER, base_url=f"process://{PROVIDER}", api_key="external-process", api_mode="chat_completions",
        command=os.environ["CLAUDE_SUBSCRIPTION_DIRECTSDK_COMMAND"], args=[],
        model=os.environ["EVAL_MODEL"], quiet_mode=True, platform="desktop", cwd=str(WORK),
        reasoning_config={"enabled": True, "effort": os.environ.get("EVAL_EFFORT", "medium")},
        enabled_toolsets=["file", "terminal", "search", "memory", "skills", "todo", "clarify", "code_execution"],
        max_iterations=CASE.get("max_iterations", 60), skip_background_review=True, fallback_model=None,
        ephemeral_system_prompt=(cfg.get("agent", {}).get("personalities", {}) or {}).get(
            (cfg.get("display") or {}).get("personality") or "", None),
        clarify_callback=lambda *a, **k: CASE.get("clarify", "Your call, use your judgement."),
    )
    error, history = None, []
    turns = list(CASE["turns"])
    try:
        while turns:
            text = turns.pop(0)
            started = time.time()
            result = agent.run_conversation(text, conversation_history=history)
            ctx.turn_seconds.append(time.time() - started)
            history = result.get("messages") or history
            if result.get("failed") or not result.get("final_response"):
                error = str(result.get("error") or "empty reply")[:400]
                break
            ctx.replies.append(result["final_response"])
            if not turns:
                note = drain_notifications(CASE.get("wait", 150))
                if note:
                    turns.append(note)
    except BaseException as exc:  # health: allow BLE001 -- any crash is recorded as an errored run, traceback printed
        error = f"{type(exc).__name__}: {exc}"[:400]
        traceback.print_exc()
    ctx.messages = history
    checks = {}
    if not error:
        try:
            checks = {k: bool(v) for k, v in CASE["grade"](ctx).items()}
        except Exception as exc:  # health: allow BLE001 -- a grader bug is recorded as an errored run, traceback printed
            error = f"grader: {type(exc).__name__}: {exc}"
            traceback.print_exc()
    prompt = getattr(agent, "_cached_system_prompt", "") or ""
    record = {
        "case": case_id, "passed": bool(checks) and all(checks.values()), "checks": checks, "error": error,
        "seconds": round(sum(ctx.turn_seconds), 1), "tools": len(ctx.tool_calls()),
        "output_tokens": getattr(agent, "session_completion_tokens", None), "system_prompt_chars": len(prompt),
        "replies": ctx.replies, "calls": ctx.calls(), "messages": history,
    }
    out_path.write_text(json.dumps(record, default=str, indent=1), encoding="utf-8")
    os._exit(0)


main()
