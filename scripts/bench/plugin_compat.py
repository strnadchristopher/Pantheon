#!/usr/bin/env python3
"""Load a random sample of catalog plugins in Pantheon and in upstream Hermes, and compare.

    scripts/bench/plugin_compat.py --pantheon TREE --upstream TREE --work DIR [--sample 300] [--seed 20261228]

Each TREE is a source checkout with its own image, built here from its lock file. The sample
is drawn from the Pantheon tree's ``plugin-catalog/`` with a fixed seed, and every plugin is fetched at
the commit its entry pins. A plugin is then loaded by each tree's real plugin manager, in a fresh process
with an empty HERMES_HOME that enables only that plugin.

Plugins are third-party code: they run only inside a container with no network, no capabilities, a
read-only root and nothing of the host mounted but the two trees and the fetched plugins.

What it proves: the plugin's ``register()`` runs and registers the same tools, hooks and so on.
Every tool it registered is then called once through the agent's dispatcher with arguments made up from
its schema, its session, model and tool-call hooks are fired once, and the two trees' answers are compared. Numbers, dates and ids are masked first; a tool whose answers still
differ is asked again on the same tree, and one that does not repeat itself is counted as "varies".
What it does not: that every tool does its job, since most need a key, a service or the network and answer
here with their own error.
Plugins' own Python packages are not installed, on either side; those failures are counted apart.
"""
from __future__ import annotations

import argparse
import collections
from concurrent import futures
import json
import random
import re
import subprocess
import sys
from pathlib import Path

IMAGE = "pantheon-plugin-compat"
KINDS = ("tools", "hooks", "middleware", "commands", "skills", "platforms", "providers", "memory")
DOCKERFILE = """\
FROM python:3.14-slim
RUN pip install -q uv
COPY pyproject.toml uv.lock /deps/
WORKDIR /deps
RUN uv sync --frozen --no-install-project --no-dev --extra all -q
"""

# Runs inside the container: argv = plugin directory, entry name.
PROBE = r'''
import json, logging, os, re, shutil, sys, threading
from pathlib import Path
source, name = Path(sys.argv[1]), sys.argv[2]
REPORT = os.dup(1)  # a plugin may move stdout
BUNDLED = {d.name for d in Path("/tree/plugins/platforms").iterdir()}
SHIPPED = {d.name for d in Path("/tree/plugins").iterdir()} - {name}  # a tree's own plugins are not under test
home = Path("/tmp/home")  # no-tmp: ok — inside the throwaway container; the same path on both sides, so results that print it compare equal
home.mkdir()


def sample(schema):
    """A plausible value for one parameter, from its JSON schema alone."""
    if "default" in schema:
        return schema["default"]
    if schema.get("enum"):
        return schema["enum"][0]
    kind = schema.get("type")
    kind = kind[0] if isinstance(kind, list) else kind
    if kind == "object":
        return {k: sample(schema.get("properties", {}).get(k, {})) for k in schema.get("required", [])}
    return {"integer": 1, "number": 1, "boolean": False, "array": []}.get(kind, "test")


SESSION = {"session_id": "s-1", "task_id": "t-1"}
TOOL = {**SESSION, "tool_name": "terminal", "args": {"command": "ls"}, "tool_call_id": "c-1"}
EVENTS = {
    "on_session_start": {**SESSION, "model": "m", "platform": "cli"},
    "pre_llm_call": {**SESSION, "turn_id": "u-1", "user_message": "hello", "conversation_history": [],
                     "is_first_turn": True, "model": "m", "platform": "cli"},
    "pre_tool_call": TOOL,
    "post_tool_call": {**TOOL, "result": "README.md", "duration_ms": 5},
}


def dispatch(tool):
    """The tool's answer to its required arguments, through the agent's own dispatcher."""
    from tools.registry import registry
    schema = registry.get_entry(tool).schema or {}
    return registry.dispatch(tool, sample({"type": "object", **(schema.get("parameters") or {})}))


def fire(event):
    """What the plugin's callbacks return for one turn event, and what the plugin system logs about them."""
    logged = []
    handler = logging.Handler(logging.WARNING)
    handler.emit = lambda record: logged.append(record.getMessage())
    logging.getLogger("hermes_cli").addHandler(handler)
    return [manager.invoke_hook(event, **EVENTS[event]), logged]


def call(action, subject):
    answer = {}

    def work():
        try:
            answer["is"] = action(subject)
        except BaseException as exc:
            answer["is"] = f"raised {type(exc).__name__}: {exc}"
    thread = threading.Thread(target=work, daemon=True)
    thread.start()
    thread.join(8)
    text = answer.get("is", "no answer in 8 s")
    return (text if isinstance(text, str) else json.dumps(text, sort_keys=True, default=str))[:4000]


os.environ.update(HOME=str(home), HERMES_HOME=str(home / "hermes"))
target = home / "hermes" / "plugins" / name
target.parent.mkdir(parents=True)
shutil.copytree(source, target, symlinks=True, ignore=shutil.ignore_patterns(".git"))
names = {name}
for candidate in ("plugin.yaml", "plugin.yml"):
    if (target / candidate).is_file():
        text = (target / candidate).read_text(encoding="utf-8")
        names |= set(re.findall(r"^name:\s*[\"']?([^\s\"'#]+)", text, re.MULTILINE))
(home / "hermes" / "config.yaml").write_text(json.dumps({"plugins": {"enabled": sorted(names)}}))  # JSON is YAML
sys.path.insert(0, "/tree")
os.chdir("/tree")
out = {"found": False}
try:
    from hermes_cli.plugins import get_plugin_manager
    manager = get_plugin_manager()
    manager.discover_and_load()
    for plugin in manager._plugins.values():
        if not str(getattr(plugin.manifest, "path", "") or "").startswith(str(home)):
            continue
        out = {"found": True, "enabled": bool(plugin.enabled), "deferred": bool(getattr(plugin, "deferred", False)),
               "error": str(plugin.error) if plugin.error else None, "kind": plugin.manifest.kind,
               "tools": sorted(map(str, plugin.tools_registered)), "hooks": sorted(map(str, plugin.hooks_registered)),
               "middleware": sorted(map(str, plugin.middleware_registered)),
               "commands": sorted(map(str, getattr(plugin, "commands_registered", []) or []))}
        break
    if out["found"]:
        out["skills"] = sorted(k for k in map(str, manager._plugin_skills) if k.split(":")[0] not in SHIPPED)
        from gateway.platform_registry import platform_registry
        out["platforms"] = sorted(e.name for e in platform_registry.loaded_entries()
                                  if e.source == "plugin" and e.name not in BUNDLED)
        import providers  # model providers load here, not in the plugin sweep
        out["providers"] = sorted(q.name for q in providers.list_providers()
                                  if providers.provider_source(q.name) == "user")
        if plugin.manifest.kind == "exclusive":  # a memory provider: selected by name, not enabled
            from plugins.memory import load_memory_provider
            memory = next(filter(None, (load_memory_provider(n) for n in sorted(names))), None)
            if memory is not None:
                out.update(enabled=True, error=None, memory=[type(memory).__name__, bool(memory.is_available())]
                           + sorted(t.get("name", "?") for t in memory.get_tool_schemas() or []))
        out["results"] = {t: call(dispatch, t) for t in out["tools"]}
        out["fired"] = {h: call(fire, h) for h in EVENTS if h in out["hooks"]}
except BaseException as exc:
    out = {"found": False, "error": f"{type(exc).__name__}: {exc}"}
os.write(REPORT, ("\nPROBE " + json.dumps(out) + "\n").encode())
os._exit(0)
'''


def run(*args, **kwargs):
    return subprocess.run([str(a) for a in args], capture_output=True, text=True, encoding="utf-8",
                          errors="replace", check=False, **kwargs)


def entries(tree: Path) -> list[dict]:
    import yaml
    found = []
    for path in sorted((tree / "plugin-catalog").glob("*.yaml")):
        entry = yaml.safe_load(path.read_text(encoding="utf-8-sig"))
        if path.name != "removed.yaml" and isinstance(entry, dict) and entry.get("sha"):
            found.append(entry)
    return found


def fetch(entry: dict, root: Path) -> Path | None:
    target = root / entry["name"]
    if not (target / ".fetched").exists():
        target.mkdir(parents=True, exist_ok=True)
        run("git", "init", "-q", target)
        got = run("git", "-C", target, "-c", "credential.helper=", "fetch", "-q", "--depth", "1", entry["repo"],
                  entry["sha"], timeout=180, env={"PATH": "/usr/bin:/bin", "GIT_TERMINAL_PROMPT": "0", "HOME": str(root)})
        if got.returncode:
            return None
        run("git", "-C", target, "-c", "core.hooksPath=/dev/null", "checkout", "-q", "FETCH_HEAD")
        (target / ".fetched").touch()
    source = (target / str(entry.get("subdir") or ".")).resolve()
    return source if source.is_dir() and source.is_relative_to(target.resolve()) else None


def build(label: str, tree: Path) -> str:
    tag = f"{IMAGE}:{label}"
    done = subprocess.run(["docker", "build", "-q", "-t", tag, "-f", "-", str(tree)], input=DOCKERFILE,
                          text=True, encoding="utf-8", errors="replace", capture_output=True, check=False, timeout=3600)
    if done.returncode:
        sys.exit(f"image for {label} failed:\n{done.stderr[-3000:]}")
    return tag


def probe(tag: str, tree: Path, source: Path, name: str) -> dict:
    try:
        done = run("docker", "run", "--rm", "--network", "none", "--cap-drop", "ALL", "--read-only", "--user", "65534:65534",
                   "--security-opt", "no-new-privileges", "--memory", "3g", "--pids-limit", "256", "--cpus", "1", "--cpu-shares", "64",
                   "--tmpfs", "/tmp:rw,size=512m",  # no-tmp: ok — the container's own tmpfs
                   "-e", "PYTHONDONTWRITEBYTECODE=1",
                   "-v", f"{tree}:/tree:ro", "-v", f"{source}:/plugin:ro", tag,
                   "/deps/.venv/bin/python", "-c", PROBE, "/plugin", name, timeout=400)
    except subprocess.TimeoutExpired:
        return {"found": False, "error": "timeout"}
    for line in reversed(done.stdout.splitlines()):
        if line.startswith("PROBE "):
            return json.loads(line[6:])
    return {"found": False, "error": f"no result, exit {done.returncode}: " + done.stderr[-300:]}


def masked(answer: str) -> str:
    return re.sub(r"0x[\da-f]+|[\da-f]{8}-[\da-f-]{27}|\b[\da-f]{8,}\b|\d+", "#", answer)


def compare(field: str, first: dict, again, theirs: dict) -> dict[str, str]:
    """same | varies | differs for every answer both trees gave. *again* probes the first tree once more."""
    ours, other = first.get(field) or {}, theirs.get(field) or {}
    out = {t: "same" if masked(ours[t]) == masked(other[t]) else "differs" for t in ours.keys() & other.keys()}
    if "differs" in out.values():
        repeat = again().get(field) or {}
        out = {t: "varies" if v == "differs" and masked(repeat.get(t, "")) != masked(ours[t]) else v
               for t, v in out.items()}
    return out


def answered(text: str) -> bool:
    """Whether an answer is a result rather than an error (no key, no network, made-up arguments)."""
    try:
        data = json.loads(text)
    except ValueError:
        return not re.match(r"\s*(error|raised|no answer|failed)", text, re.IGNORECASE)
    return not (isinstance(data, dict) and (data.get("error") or data.get("isError") or False in (data.get("success"), data.get("ok"))
                                            or data.get("status") in ("error", "failed", "refused")))


def loaded(result: dict) -> bool:
    return bool(result.get("found") and result.get("enabled") and not result.get("error"))


def verdict(ours: dict, theirs: dict) -> str:
    if loaded(ours) and loaded(theirs):
        same = all(ours.get(k) == theirs.get(k) for k in KINDS)
        return "same" if same else "differs"
    if loaded(theirs):
        return "upstream only"
    return "pantheon only" if loaded(ours) else "neither"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--pantheon", type=Path, required=True)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--sample", type=int, default=300)
    parser.add_argument("--seed", type=int, default=20261228)
    parser.add_argument("--jobs", type=int, default=6)
    args = parser.parse_args()
    trees = {"pantheon": args.pantheon.resolve(), "upstream": args.upstream.resolve()}
    catalog = entries(trees["pantheon"])
    sample = random.Random(args.seed).sample(catalog, min(args.sample, len(catalog)))
    plugins = args.work.resolve() / "plugins"
    plugins.mkdir(parents=True, exist_ok=True)
    tags = {label: build(label, tree) for label, tree in trees.items()}

    def one(entry: dict) -> dict:
        row = {"name": entry["name"], "category": entry.get("category"), "sha": entry["sha"]}
        try:
            source = fetch(entry, plugins)
        except subprocess.TimeoutExpired:
            source = None
        if source is None:
            return {**row, "verdict": "not fetched"}
        row["js_ui"] = (source / "desktop" / "plugin.js").is_file()
        row["dashboard_ui"] = (source / "dashboard").is_dir()
        row["python"] = (source / "__init__.py").is_file()
        results = {label: probe(tags[label], tree, source, entry["name"]) for label, tree in trees.items()}
        ours, theirs = results["pantheon"], results["upstream"]

        def again() -> dict:
            return probe(tags["pantheon"], trees["pantheon"], source, entry["name"])

        return {**row, **results, "calls": compare("results", ours, again, theirs),
                "events": compare("fired", ours, again, theirs), "verdict": verdict(ours, theirs)}

    with futures.ThreadPoolExecutor(args.jobs) as pool:
        rows = list(pool.map(one, sample))
    report = {"catalog": len(catalog), "sample": len(sample), "seed": args.seed,
              "verdicts": collections.Counter(r["verdict"] for r in rows),
              # "same" with nothing registered that this probe can see: no evidence either way.
              "same_but_empty": sum(r["verdict"] == "same" and not any(r["pantheon"].get(k) for k in KINDS) for r in rows),
              "calls": collections.Counter(v for r in rows for v in r.get("calls", {}).values()),
              "events": collections.Counter(v for r in rows for v in r.get("events", {}).values()),
              "answered": sum(answered(r["pantheon"]["results"][t]) for r in rows for t in r.get("calls", {})),
              "js_ui": sum(bool(r.get("js_ui")) for r in rows), "rows": rows}
    (args.work / "plugin-compat.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    print(json.dumps({k: v for k, v in report.items() if k != "rows"}))
    for row in rows:
        if row["verdict"] in ("upstream only", "differs"):
            print(row["verdict"], row["name"], "|", row["pantheon"].get("error"))
        for field, states in (("results", row.get("calls", {})), ("fired", row.get("events", {}))):
            for key in (k for k, state in states.items() if state == "differs"):
                print("answer differs", row["name"], key, "\n  P", row["pantheon"][field][key][:300],
                      "\n  U", row["upstream"][field][key][:300])
    return 0


if __name__ == "__main__":
    sys.exit(main())
