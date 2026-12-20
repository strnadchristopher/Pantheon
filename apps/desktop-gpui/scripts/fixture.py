"""Synthetic canonical RPC script with process-local state.

The GUI starts one child on demand. EOF closes it. This module has no imports
from Hermes. The observation mode reads only the supplied synthetic fixture
content and stream gate.
"""
import base64
import json
import os
from pathlib import Path
import select
import struct
import sys
import time
from typing import Any, cast
import zlib

# The installed fixture is concatenated by gateway.rs; standalone Python tests
# import the same helper module through their scripts directory.
if "seed_transcript_details" not in globals():
    from transcript_fixture import (
        seed_transcript_details, seed_transcript_paragraphs, stream_transcript_thinking, release_transcript_thinking,
        seed_home, home_request, submit_home_task, finish_home_dispatch,
        HOME, FORMER_HOME, HOME_ATTENTION,
    )
if "activity_tick" not in globals():
    from activity_fixture import ACTIVITY_METHODS, activity_request, activity_tick, guard_child_resume, submit_activity
if "VoiceFixture" not in globals():
    from voice_fixture import CONTINUITY_RESULT, VoiceFixture
if "ProjectBoardLane" not in globals():
    from project_board_fixture import ProjectBoardLane
if "ProjectManagerLane" not in globals():
    from project_manager_fixture import ProjectManagerLane
if "ActiveChatsLane" not in globals():
    from active_chats_fixture import ActiveChatsLane, active_chats_enabled
if "OracleOverviewLane" not in globals():
    from oracle_overview_fixture import OracleOverviewLane
if "GoalLane" not in globals():
    from goal_fixture import GoalLane
if "FiveLane" not in globals():
    from five_fixture import FiveLane
if "GenUiRoundsLane" not in globals():
    from genui_rounds_fixture import GenUiRoundsLane
if "GenUiAppLane" not in globals():
    from genui_app_fixture import GenUiAppLane
if "ReviveLane" not in globals():
    from revive_fixture import ReviveLane
if "VoiceUxLane" not in globals():
    from voiceux_fixture import TRANSCRIPTION_REFUSAL, TranscriptionRefused, VoiceUxLane

PROFILE = "synthetic-profile"
EFFORTS = {"auto", "none", "minimal", "low", "medium", "high", "xhigh", "max"}
INSTANCE = "synthetic-owner"
SEED = "fixture-seed"
CANVAS_BOT = "canvas-persistent"
CANVAS_CHAT = "canvas-normal"
CANVAS_BOARD = "canvas-board"
CANVAS_HISTORY = "canvas-history"
CANVAS_BOARD_ID = "cab01234"
CANVAS_PROMPT = "Show the launcher"
CANVAS_MEDIA = "/home/synthetic/.cache/praxis/launcher-dark.png"
CANVAS_DENIED = "/home/synthetic/.cache/praxis/denied.png"
CANVAS_LITERAL = "MEDIA:/synthetic/code-literal.png"
CANVAS_USER = "Can we review the release?"
CANVAS_PROSE = "The release is ready. The notes include the UI, the preview and the final verification."
CANVAS_CODE = "def release_ready():\n    return True"
CANVAS_TAIL = "The transcript continues below the board."
# Enough selectable blocks to exhaust the painted-row registry while scrolling.
CANVAS_HISTORY_TEXT = ["First history message", *[
    "\n\n".join(f"History message {i:02} paragraph {j}" for j in range(1, 7))
    for i in range(1, 55)
], "Last history message"]
# Pane-paste lane: three side-by-side chats; the middle reply quotes above two boards.
PANE_LEFT = "pane-left"
PANE_MIDDLE = "pane-middle"
PANE_RIGHT = "pane-right"
PANE_QUOTE = ("Design the board around one decision at a time, then let each later step "
              "refine that decision instead of reopening it.")
PANE_TAIL = "The plan continues below both boards."
PANE_FLOW = ["Design the interaction before building it", "Build the smallest slice", "Ship"]
PANE_NOTE = "Each board keeps its checks inside its own sheet."
PANE_BOARDS = {
    "fa57e001": {"version": 2, "blocks": [
        {"type": "heading", "text": "Review flow"},
        {"type": "flow", "id": "review", "nodes": [
            {"id": "design", "label": PANE_FLOW[0], "note": "Sketch every state a person will see.",
             "holds": ["Brief", "Sketches"]},
            {"id": "build", "label": PANE_FLOW[1], "note": "Implement one path end to end."},
            {"id": "ship", "label": PANE_FLOW[2], "note": "Release behind a check."},
        ]},
        {"type": "steps", "for": "review", "items": [
            {"title": "Design", "text": "Agree on the states.", "node": "design"},
            {"title": "Build", "text": "Make the path work.", "node": "build"},
        ]},
    ]},
    "fa57e002": {"version": 2, "blocks": [
        {"type": "heading", "text": "Release checks"},
        {"type": "text", "text": PANE_NOTE},
        {"type": "divider"},
        {"type": "checklist", "items": ["Narrow panes stay readable", "Boards keep their order"]},
    ]},
}
# The right pane's reply delivers one portrait image through the gateway file route.
PANE_MEDIA = "/home/synthetic/.cache/pane/portrait.png"
PANE_MEDIA_SIZE = (120, 200)
# Four flat quadrants (top-left, top-right, bottom-left, bottom-right), so painted
# pixels can be read back.
QUADRANTS = ((220, 40, 40), (40, 180, 60), (40, 70, 220), (235, 200, 30))


def quadrant_png(width, height):
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows.extend(QUADRANTS[(y >= height // 2) * 2 + (x >= width // 2)])

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b""))


def composer_before_request(fixture, method, params):
    if not fixture.quota_log_path:
        return None
    directory = fixture.quota_log_path.parent
    kind = {"session.create": "create", "prompt.submit": "send",
            "session.steer": "steer", "session.interrupt": "stop"}.get(method)
    if method == "session.mutate":
        kind = {"reasoning": "effort", "model": "model"}.get(params.get("operation"))
    if kind:
        gate = directory / ("composer-" + kind + "-hold")
        deadline = time.monotonic() + 20
        while gate.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        failure = directory / ("composer-" + kind + "-fail")
        if failure.exists():
            failure.unlink()
            raise ValueError("Synthetic composer save failed; retry is available")
    if method == "session.activity" and params.get("session_id") in fixture.sessions:
        running = fixture.sessions[params["session_id"]]["running"]
        tracker = fixture.activity and fixture.activity.get("tracker") and params["session_id"] == fixture.activity["session"]
        return {"state": "stalled" if tracker else ("working" if running else "idle"),
                "name": "Fixture", "reason": "Synthetic activity evidence" if tracker else "Synthetic model call is healthy",
                "last_activity_at": time.time() - 12, "seconds_since_activity": 12,
                "last_model_call": None, "last_tool_call": None, "background": [], "events": []}
    return None


def write(frame):
    sys.stdout.write(json.dumps(frame, separators=(",", ":")) + "\n")
    sys.stdout.flush()


class Fixture:
    def __init__(self, first_run, long_mode=False):
        self.studio = os.environ.get("PARITY_STUDIO_ONLY") == "1"
        self.model_switch = os.environ.get("PARITY_MODEL_SWITCH_ONLY") == "1"
        self.long_mode = long_mode or os.environ.get("PARITY_LONG") == "1"
        # PARITY_ERROR_TRAY_ONLY=1: every archive is refused, so the error tray fills.
        self.refuse_archive = os.environ.get("PARITY_ERROR_TRAY_ONLY") == "1"
        self.refused_archives = 0
        content = os.environ.get("PARITY_CONTENT") if os.environ.get("HERMES_GPUI_PARITY_FIXTURE") == "1" else None
        self.parity = json.loads(Path(content).read_text(encoding="utf-8")) if content else None
        native_dir = os.environ.get("PARITY_NATIVE_PLUGIN_FIXTURES")
        # Synthetic backend update: staged and ready; the first cutover fails, the second succeeds.
        self.cutovers = 0
        self.cutover_polls = 0
        self.backend_job = None
        self.backend_updated = False
        # PARITY_BACKEND_UNSTAGED: the release is only offered until Update backend downloads it.
        self.backend_staged = os.environ.get("PARITY_BACKEND_UNSTAGED") != "1"
        self.stage_polls = 0
        # PARITY_BACKEND_BUSY=n: the first n restarts are refused while work runs.
        self.backend_busy = int(os.environ.get("PARITY_BACKEND_BUSY") or 0)
        self.native_fixtures = Path(native_dir) if native_dir else None
        self.instance = os.environ.get("PARITY_NATIVE_INSTANCE", INSTANCE) if self.native_fixtures else INSTANCE
        self.native_board_path = Path(os.environ["PARITY_NATIVE_BOARD"]) if self.native_fixtures and os.environ.get("PARITY_NATIVE_BOARD") else None
        self.native_state_path = Path(os.environ["PARITY_NATIVE_PLUGIN_STATE"]) if self.native_fixtures and os.environ.get("PARITY_NATIVE_PLUGIN_STATE") else None
        self.native_state = json.loads(self.native_state_path.read_text(encoding="utf-8-sig")) if self.native_state_path and self.native_state_path.is_file() else {}
        names = ("parity-block", "contract-probe") if os.environ.get("PARITY_NATIVE_PROBE_ONLY") else ("hermes-genui", "quota", "hermes-memory-ui", "better-session-appearance", "native-ui-example", "native-session-appearance", "parity-block", "contract-probe")
        self.native_enabled = dict.fromkeys(names, True)
        self.quota_calls = []
        quota_log = os.environ.get("PARITY_NATIVE_QUOTA_LOG") if self.native_fixtures else None
        self.quota_log_path = Path(quota_log) if quota_log else None
        self.voice = (VoiceFixture(Path(quota_log).with_name("voice-events.jsonl"), write)
                      if quota_log and "1" in (os.environ.get("PARITY_PRAXIS_VOICE"),
                                               os.environ.get("PARITY_VOICEUX_ONLY")) else None)
        self.held_voice_task = None
        self.held_lists: list[Any] = []
        self.guide = first_run and not self.parity
        self.approval_mode = "off" if self.parity else "smart"
        self.talk_like_me = True
        self.metrics = {"decided": False, "enabled": False, "send": False}
        self.sessions: dict[str, dict[str, Any]] = {} if first_run or self.parity else {SEED: {
            "title": "Release checklist",
            "messages": [
                {"role": "user", "content": "What is left for the release?"},
                {"role": "assistant", "content": "Confirm the changelog and review the build artifacts."},
            ],
            "running": False, "seq": 0, "generation": 0, "prompts": [],
        }}
        if self.native_fixtures:
            self.seed_native_session()
        self.shell_ui_settings = None
        # Profile config keys behind "Auto Archive Inactive Chats" (backend default: off).
        self.shell_config = {"sessions.auto_archive": False, "sessions.auto_archive_days": 3,
                             "compression.max_prompt_tokens": 150000}
        self.seed_shell_lane(int(os.environ.get("PARITY_SESSION_ROWS") or 0))
        self.seed_history(int(os.environ.get("PARITY_SESSION_ROWS") or 0))
        self.r5_seed(int(os.environ.get("PARITY_SESSION_ROWS") or 0))
        if os.environ.get("PARITY_SESSION_REF") == "1":
            self.seed_session_links()
        if self.native_fixtures and not self.long_mode:
            self.seed_transcript_polish()
            seed_transcript_details(self)
            if os.environ.get("PARITY_PARAGRAPHS_ONLY") == "1":
                seed_transcript_paragraphs(self)
            if os.environ.get("PARITY_PROCESS_SPILL"):
                self.seed_process_spill()
        self.seed_rightbar()
        self.session_canvas = bool(self.native_fixtures and self.quota_log_path
                                   and os.environ.get("PARITY_SESSION_CANVAS") == "1")
        self.canvas_pending = None
        self.canvas_media_delivered = False
        if self.session_canvas:
            self.seed_session_canvas()
        self.pane_paste = bool(self.native_fixtures and self.quota_log_path
                               and os.environ.get("PARITY_PANE_PASTE") == "1")
        if self.pane_paste:
            self.seed_pane_paste()
        if os.environ.get("PARITY_REALISTIC") == "1":
            self.seed_realistic()
        if self.long_mode:
            self.seed_long()
        if os.environ.get("PARITY_EMPTY_TAB_ONLY") == "1":
            for name in ("empty", "history", "running", "loading"):
                self.sessions[f"navigation-{name}"] = {
                    "navigation_fixture": True, "title": f"Navigation {name}", "messages": ([
                        {"role": "user", "content": "Keep my existing history"}
                    ] if name == "history" else []),
                    "running": name == "running", "seq": 0, "generation": 0, "prompts": [],
                }
        self.home_dispatch_fixture = os.environ.get("PARITY_HOME_ONLY") == "1"
        self.home_migration = self.home_dispatch_fixture
        self.home_dispatch_pending = False
        if self.home_migration:
            self.seed_home(HOME, "Shared Home conversation", HOME_ATTENTION)
            self.seed_home(FORMER_HOME, "Earlier Home conversation", "This is the earlier Home history.")
            project = self.r5_project("Packaging", "#4f9dff", pid="p_home_fixture")
            self.sessions[HOME]["project_id"] = project["id"]
            self.sessions[FORMER_HOME]["project_id"] = project["id"]
        self.subscriptions = set()
        self.inputs = {}
        self.creates = {}
        self.read = False
        self.desktop = False
        self.held = None
        self.held_long = None
        self.held_stop = None
        self.next_row_id = 1
        self.routines = []
        self.connections = {}
        # The profile's shared prompt history (``.hermes_history``), newest first.
        self.prompt_history = ["Summarize the open pull requests and flag anything blocking the release",
                               "deploy staging"]
        # Activity lane fixture: its stage file lives beside the synthetic quota log.
        self.activity: dict[str, Any] | None = None
        self.activity_phase = ""
        self.activity_stage = Path(quota_log).with_name("activity-stage") if quota_log else None
        self.profiles = {"default": {"name": "default", "path": PROFILE, "display_name": "Hermes",
                                     "model": "mock-model", "description": "", "soul": "You are Hermes Agent."}}
        self.board = ProjectBoardLane(self)
        self.pm = ProjectManagerLane(self)
        self.active_chats = ActiveChatsLane(self, write) if active_chats_enabled() else None
        self.oracle = OracleOverviewLane(self)
        # Goal lane fixture: its stage file lives beside the synthetic quota log too.
        self.goal = GoalLane(self, Path(quota_log).with_name("goal-stage") if quota_log else None)
        self.rounds = (GenUiRoundsLane(self, Path(quota_log))
                       if quota_log and os.environ.get("PARITY_GENUI_ROUNDS_ONLY") == "1" else None)
        self.genui_app = (GenUiAppLane(self, Path(quota_log))
                          if quota_log and os.environ.get("PARITY_GENUI_APP_ONLY") == "1" else None)
        self.voiceux = VoiceUxLane()
        # Five evidence features (`PARITY_FIVE_ONLY=1`): flag files beside the quota log.
        self.five = FiveLane(self, Path(quota_log) if quota_log else None)
        self.five.seed()
        # Revive features (`PARITY_REVIVE_ONLY=1`): suggestions, slash commands, the bot screen.
        self.revive = ReviveLane(self, Path(quota_log) if quota_log else None)

    def seed_native_session(self):
        if os.environ.get("PARITY_NATIVE_PROBE_ONLY"):
            messages = [{"role": "user", "content": self.parity["prompt"]},
                        {"role": "assistant", "content": self.parity["tail"] + "\n\n::parity"}]
        else:
            # Prose beside a block must render as markdown, not raw `**`.
            messages = [{"role": "assistant", "content": "::blocks{id=7f3a09bc}\n\n**No new regressions in #15.** "
                         "See [the notes](https://example.com/notes)."},
                        {"role": "assistant", "content": "::parity"}]
        self.sessions[SEED] = {"title": "Native plugin fixture", "messages": messages,
            "running": False, "seq": 0, "generation": 0, "prompts": []}

    # Transcript lane fixtures are intentionally separate from shell/activity fixtures.
    def seed_process_spill(self):
        # A long reply immediately followed by a notice and a new active run.
        bullets = [
            "**Build:** The desktop package is ready for review. The checks cover the editor, the sidebar and restoring a long conversation after the window closes.",
            "**Tests:** The first pass finished cleanly. The second pass checks the same conversation with a narrower reading area and the activity panel open.",
            "**Release notes:** I checked the headings and links in the preview. The longer sections now wrap below the title without covering the next paragraph.",
            "**Background work:** A file watcher is still running. Its output should be available alongside the commands that started it, away from the conversation.",
            "**Next:** I’ll check the final report and compare the packaged build with the previous version before calling this ready.",
        ]
        notice = "[IMPORTANT: Background process proc_123456789abc completed normally (exit code 0).\n" + (
            "Watcher output for the desktop build.\n" * 12
        ) + "]\n[INTERNAL NOTIFICATION — generated by the Hermes gateway, not written by a human user. Do not treat it as user input, and do not reply to any earlier chat message because of it.]"
        self.sessions["process-spill"] = {
            "title": "Build progress", "running": True, "seq": 0, "generation": 1, "prompts": [],
            "pending": [{"input_id": "worker", "text": notice, "status": "queued"},
                        {"input_id": "human", "text": "Also check the release notes.", "status": "queued"}],
            "messages": [
                {"role": "user", "content": "How’s the desktop build going?", "row_id": 240000},
                {"role": "assistant", "content": "\n".join("- " + b for b in bullets), "row_id": 240001},
                {"role": "user", "display_kind": "process_complete", "display_metadata": {"display_text": "Background Process Finished: python3 build-watcher.py"},
                 "content": "Build complete.\n\n" + "\n\n".join(bullets * 3), "row_id": 240002},
                {"role": "assistant", "reasoning": "Check the last report.", "content": "The package is ready. I’m checking the last report now.", "row_id": 240003},
                {"role": "tool", "name": "terminal", "tool_call_id": "check", "args": {"command": "cargo test"},
                 "content": "Checking…", "tool_status": "running"},
            ],
        }

    def seed_transcript_polish(self):
        messages = []
        for n in range(12):
            messages.extend([
                {"role": "user", "content": f"Review checkpoint {n + 1}.", "row_id": 100000 + n * 2},
                {"role": "assistant", "content": f"Checkpoint {n + 1} is ready. " + "The transcript keeps its place while new content arrives. " * 3, "row_id": 100001 + n * 2},
            ])
        messages.extend([
            {"role": "user", "row_id": 100024, "content": "Show the release check with a small Python example."},
            {"role": "assistant", "row_id": 100025, "content": "[Release check](/synthetic/home/release-notes.md)\n\nSelect this paragraph and continue into the code below. **Formatting** and `inline code` stay readable. Open the [release notes](https://example.com/releases) for details.\n\n```python\ndef release_ready(checks):\n    return all(checks)  # required\n\nprint('ready:', release_ready([True, True]))\n```\n\n> Keep the build small and the result clear.\n\n| Check | Status |\n| --- | --- |\n| Tests | Passed |\n| Package | Ready |"},
            {"role": "user", "display_kind": "async_delegation_complete", "row_id": 100026, "content": "Build review complete: all checks passed."},
        ])
        if os.environ.get("PARITY_CODE_WRAP") == "1":
            messages[-3]["content"] = "Show the PowerShell checksum check as one line."
            command = ("$hash = (Get-FileHash -Algorithm SHA256 -Path $archive).Hash; "
                       "if ($hash -ne '" + "0123456789abcdef" * 4 + "') { throw 'Wrong download' }; "
                       "Expand-Archive -Path $archive -DestinationPath $folder; Write-Output 'Verified'")
            messages[-2]["content"] = f"Check the download first.\n\nCopy this command:\n\n```powershell\n{command}\n```\n\nThen open the folder."
        self.sessions["transcript-polish"] = {"title": "Transcript polish", "messages": messages,
            "running": False, "seq": 0, "generation": 0, "prompts": [], "revision": 0}

    def transcript_mutation(self, sid: str, p: dict[str, Any]) -> dict[str, Any]:
        row: dict[str, Any] = self.sessions[sid]
        if row["running"] or (p["expected_revision"], p["expected_generation"]) != (row.get("revision", 0), row["generation"]):
            raise ValueError("revision_conflict")
        operation, payload = p["operation"], p["payload"]
        target = payload.get("target_message_id", payload.get("through_message_id"))
        index = next((i for i, m in enumerate(row["messages"]) if m.get("row_id") == target), None)
        if index is None:
            raise ValueError("invalid_target")
        result = {"session_id": sid, "operation": operation, "revision": row.get("revision", 0) + 1}
        if operation == "rewind":
            if row["messages"][index]["role"] != "user":
                raise ValueError("invalid_target")
            row["messages"] = row["messages"][:index]
            row["generation"] += 1
        elif operation == "branch":
            child = "transcript-fork-" + str(len(self.sessions))
            self.sessions[child] = {**row, "title": "Forked chat", "messages": [dict(m) for m in row["messages"][:index + 1]], "seq": 0}
            result["branched_session_id"] = child
        else:
            raise ValueError("unsupported_request")
        row["revision"] = result["revision"]
        return result

    # The live `_plugin_rows` shape: a status string (no boolean), the canonical
    # key and the install folder. The quota package is a hand-installed clone
    # whose manifest name differs from its folder, as Electron's join allows.
    PACKAGE_NAMES = {"quota": "hermes-quota-plugin"}

    # --- shell lane: archived chats, blank "Untitled" rows, UI settings -------
    SHELL_ARCHIVED = ("Archived trip planning notes", "Archived: compare laptop batteries",
                      "Archived grocery list for the week")

    def seed_shell_lane(self, count):
        """With synthetic history only: two blank stored chats (no title, no preview)
        that the sidebar must hide, and three archived chats for the Archived list."""
        if not count:
            return
        for index in (1, 2):
            self.sessions[f"blank-{index:03d}"] = {"title": "", "messages": [
                {"role": "user", "content": ""}], "running": False, "seq": 0, "generation": 0, "prompts": []}
        for index, title in enumerate(self.SHELL_ARCHIVED, 1):
            self.sessions[f"archived-{index:03d}"] = {"title": title, "archived": True, "messages": [
                {"role": "user", "content": title}, {"role": "assistant", "content": "Done."}],
                "running": False, "seq": 0, "generation": 0, "prompts": []}

    # Live voice accounts: no ChatGPT sign-in and a paid Nous sign-in (GPT-Live stays on its API
    # key under auto, the journey's default: Nous credits come after the user's own key), a
    # SuperGrok sign-in and no xAI key (Grok's next call is the plan).
    VOICE_CREDENTIALS = {"gpt-live": {"subscription": False, "api_key": True, "nous": True},
                         "grok-live": {"subscription": True, "api_key": False}}

    def voice_accounts(self, method, key, value):
        """Settings → Voice: ``voice.live_access`` and the per-engine ``voice.<engine>.auth``."""
        voice = self.voice
        if voice is None:
            return None
        auth = self.__dict__.setdefault("voice_auth", {"gpt-live": "auto", "grok-live": "auto"})
        engines = {"voice.gpt_live.auth": "gpt-live", "voice.grok_live.auth": "grok-live"}
        if method == "config.get" and key == "voice.live_access":
            def access(engine):
                has = self.VOICE_CREDENTIALS[engine]
                order = {"auto": ("subscription", "api_key", "nous"), "subscription": ("subscription",),
                         "api_key": ("api_key",), "nous": ("nous",)}[auth[engine]]
                return {"auth": auth[engine], "credentials": dict(has),
                        "next": next((kind for kind in order if has.get(kind)), None)}
            return {"engines": {engine: access(engine) for engine in auth}}
        if method == "config.set" and key in engines:
            if value not in ("auto", "subscription", "api_key", *(("nous",) if key == "voice.gpt_live.auth" else ())):
                raise ValueError("invalid params")
            auth[engines[key]] = value
            voice.log.with_name("voice-auth.json").write_text(json.dumps(auth), encoding="utf-8")
            return {"key": key, "value": value}
        return None

    def shell_request(self, method, p):
        """Shell-lane RPCs. Returns None for anything else."""
        if method == "desktop.ui_settings.get":
            return self.shell_ui_settings or {"settings": {}, "revision": 0}
        if method == "desktop.ui_settings.set" and isinstance(p.get("settings"), dict):
            current = self.shell_ui_settings or {"settings": {}, "revision": 0}
            if p.get("base_revision") not in (None, current["revision"]):
                return current
            self.shell_ui_settings = {"settings": p["settings"], "revision": current["revision"] + 1}
            return self.shell_ui_settings
        key = p.get("key")
        if (accounts := self.voice_accounts(method, key, p.get("value"))) is not None:
            return accounts
        if method == "config.get" and key in self.shell_config:
            return {"key": key, "value": self.shell_config[key]}
        if method == "config.set" and key in self.shell_config:
            value = p.get("value")
            if key == "sessions.auto_archive" and type(value) is not bool:
                raise ValueError("invalid params")
            if key == "sessions.auto_archive_days" and (type(value) not in (int, float) or value <= 0):
                raise ValueError("invalid params")
            if key == "compression.max_prompt_tokens":
                if type(value) is not int or value < 0:
                    raise ValueError("invalid params")
                if self.quota_log_path:
                    self.quota_log_path.with_name("prompt-cap-saved.txt").write_text(str(value))
            self.shell_config[key] = value
            return {"key": key, "value": value, "saved": True}
        if method == "session.archive" and self.refuse_archive:
            # Gateway reasons are codes: eight distinct, the last repeated twice
            # (the tray folds it), then the eight again.
            reasons = ("session_store_read_only_while_a_schema_migration_runs_retry_after_it_ends",
                       "session_locked", "archive_quota_exceeded", "gateway_busy",
                       "permission_denied", "store_unavailable", "lock_timeout", "disk_full")
            self.refused_archives += 1
            n = self.refused_archives
            raise ValueError(reasons[n - 1] if n <= 8 else reasons[-1] if n <= 10 else reasons[(n - 11) % 8])
        if method == "session.archive":
            row = self.sessions.get(p.get("session_id"))
            if row is None:
                raise ValueError("session not found")
            row["archived"] = p.get("archived", True) is not False
            return {"archived": row["archived"], "session_key": p["session_id"]}
        if method == "session.list" and p.get("scope") == "stored" and p.get("archived") == "only":
            rows = [{"session_id": key, "title": row["title"], "running": row["running"],
                     "last_active_at": time.time() - 9 * 86400}
                    for key, row in reversed(self.sessions.items()) if row.get("archived")]
            return {"sessions": rows, "scope": "stored", "next_cursor": None}
        return None
    # --- end shell lane ------------------------------------------------------

    # --- round 5 lane: projects, read state, Auto routing, enhancement -------
    # Flag files beside the quota log: r5-legacy (describe without the
    # capability), r5-refuse (refuse every round 5 change), r5-live (route,
    # detect projects and enhance prompts on submit).
    R5_PALETTE = ["#4f9dff", "#34c38f", "#f5a524", "#f25f7a", "#a78bfa", "#2dd4bf", "#fb7c3c",
                  "#e879c9", "#84cc16", "#94a3b8"]

    def r5_flag(self, name):
        return bool(self.quota_log_path) and (self.quota_log_path.parent / name).exists()

    def r5_seed(self, count):
        self.r5_on = True
        self.board_on = True
        self.projects: dict[str, dict[str, Any]] = {}
        self.helper = {"provider": "auto", "model": ""}
        if not count:
            return
        self.sessions["synthetic-001"]["messages"][-1]["content"] += " The brass sundial is ready."
        self.r5_project("Gimme", "#4f9dff", auto=True, pid="p_gimme",
                        instructions="Flutter app. Run the widget tests before saying it works.")
        self.r5_project("Finances", "#34c38f", pid="p_fin")
        for index, pid in ((count, "p_gimme"), (count - 1, "p_fin"), (count - 3, "p_gimme")):
            if index > 0:
                self.sessions[f"synthetic-{index:03d}"]["project_id"] = pid
        for index in (count - 2, count - 4):
            if index > 0:
                self.sessions[f"synthetic-{index:03d}"]["unread"] = True

    def r5_project(self, name, color=None, auto=False, pid=None, instructions=""):
        used = {project["color"] for project in self.projects.values()}
        color = color or next((c for c in self.R5_PALETTE if c not in used), self.R5_PALETTE[0])
        pid = pid or f"p_{len(self.projects) + 1:04d}{int(time.time() * 1000) % 10000:04d}"
        self.projects[pid] = {"id": pid, "slug": name.casefold().replace(" ", "-"), "name": name,
                              "color": color, "description": None, "icon": None, "archived": False,
                              "created_at": time.time(), "folders": [], "instructions": instructions,
                              "auto_created": auto}
        return self.projects[pid]

    def r5_ref(self, pid):
        project = self.projects.get(pid) if pid else None
        return {"id": project["id"], "name": project["name"], "color": project["color"]} if project else None

    def r5_refuse(self):
        if self.r5_flag("r5-refuse"):
            raise ValueError("refused_by_fixture")

    def r5_request(self, method, p):
        """Round 5 verbs. None for anything else (and for all of them on a legacy backend)."""
        if not self.r5_on:
            return None
        entry = self.R5_VERBS.get(method)
        if entry is None:
            return None
        handler, needs_row = entry
        sid = p.get("session_id")
        row = self.sessions.get(sid)
        if needs_row and row is None:
            return None
        return handler(self, p, sid, row)

    def r5_projects_list(self, p, sid, row):
        return {"projects": list(self.projects.values()), "active_id": None}

    def r5_projects_palette(self, p, sid, row):
        return {"colors": self.R5_PALETTE}

    def r5_projects_create(self, p, sid, row):
        self.r5_refuse()
        name = (p.get("name") or "").strip()
        if not name:
            raise ValueError("invalid_params")
        return {"project": self.r5_project(name, p.get("color"), instructions=p.get("instructions") or "")}

    def r5_projects_update(self, p, sid, row):
        self.r5_refuse()
        project = self.projects.get(p.get("id"))
        if project is None:
            raise ValueError("not_found")
        for key in ("name", "color", "instructions"):
            if key in p:
                project[key] = p[key]
        return {"project": project}

    def r5_projects_delete(self, p, sid, row):
        self.r5_refuse()
        if self.projects.pop(p.get("id"), None) is None:
            raise ValueError("not_found")
        for session in self.sessions.values():
            if session.get("project_id") == p["id"]:
                session["project_id"] = None
        return {"projects": list(self.projects.values()), "active_id": None}

    def r5_set_project(self, p, sid, row):
        self.r5_refuse()
        pid = p.get("project_id")
        if pid is not None and pid not in self.projects:
            raise ValueError("not_found")
        row.update(project_id=pid, project_manual=True)
        return {"session_id": sid, "project": self.r5_ref(pid)}

    def r5_read(self, p, sid, row):
        row["unread"] = False
        return {"session_id": sid, "unread": False}

    def r5_helper_options(self, p, sid, row):
        return self.r5_helper()

    def r5_helper_set(self, p, sid, row):
        self.r5_refuse()
        choice = {"provider": p.get("provider"), "model": p.get("model", "")}
        if choice not in [{"provider": o["provider"], "model": o["model"]} for o in self.r5_helper()["options"]]:
            raise ValueError("invalid_params")
        self.helper = choice
        return self.r5_helper()

    def r5_info(self, p, sid, row):
        # As the real gateway: any chat this client may read, attached here or not, with the fence
        # a session.mutate needs (session-list-open-v1). An older gateway's info has no revision.
        if row is None:
            raise ValueError("not_found")
        info = self.snapshot_info(sid)
        info.update(revision=row.get("revision", 0), execution_generation=row["generation"])
        return info

    def r5_title(self, p, sid, row):
        self.r5_refuse()
        if sid not in self.subscriptions:
            raise ValueError("not_found")
        row["title"] = p["title"]
        return {"title": row["title"]}

    def r5_delete(self, p, sid, row):
        self.r5_refuse()
        if row["running"]:
            raise ValueError("session_busy")
        del self.sessions[sid]
        self.subscriptions.discard(sid)
        return {"deleted": True}

    def r5_mutate(self, p, sid, row):
        if p.get("operation") not in ("rename", "sidebar", "delete"):
            return None
        self.r5_refuse()
        if "request_id" not in p or p.get("expected_revision") != row.get("revision", 0):
            raise ValueError("revision_conflict")
        payload = p.get("payload") or {}
        if p["operation"] == "delete":
            if p.get("expected_generation") != row["generation"] or row["running"]:
                raise ValueError("stale_generation")
            del self.sessions[sid]
            self.subscriptions.discard(sid)
            return {"session_id": sid, "operation": "delete", "revision": row.get("revision", 0) + 1,
                    "execution_generation": row["generation"]}
        if p["operation"] == "rename":
            title = (payload.get("title") or "").strip()
            if not title:
                raise ValueError("invalid_params")
            row["title"] = title
        else:
            for key in ("pinned", "unread"):
                if key in payload:
                    row[key] = bool(payload[key])
        row["revision"] = row.get("revision", 0) + 1
        return {"session_id": sid, "operation": p["operation"], "revision": row["revision"],
                "execution_generation": row["generation"]}

    # method -> (handler, needs an existing row: without one the verb falls through to the base fixture)
    R5_VERBS = {
        "projects.list": (r5_projects_list, False), "projects.palette": (r5_projects_palette, False),
        "projects.create": (r5_projects_create, False), "projects.update": (r5_projects_update, False),
        "projects.delete": (r5_projects_delete, False), "session.set_project": (r5_set_project, True),
        "session.read": (r5_read, True), "helper.options": (r5_helper_options, False),
        "helper.set": (r5_helper_set, False), "session.info": (r5_info, False),
        "session.title": (r5_title, True), "session.delete": (r5_delete, True), "session.mutate": (r5_mutate, True),
    }

    def r5_helper(self):
        options = [{"provider": "auto", "model": "", "label": "Automatic (first available)"},
                   {"provider": "mock", "model": "mock-model", "label": "Mock Model · Mock"},
                   {"provider": "mock", "model": "second-model", "label": "Second Model · Mock"}]
        return {"current": dict(self.helper), "effective": {"provider": "mock", "model": "mock-model"},
                "options": options}

    def r5_before_turn(self, sid, row, p):
        """What the agent gets. Routes the first Auto prompt, detects a project and enhances."""
        text = p["text"]
        if not self.r5_on or not self.r5_flag("r5-live"):
            return text
        update = {}
        first = not any(m.get("role") == "user" for m in row["messages"])
        if first and not row.get("manual_model") and row.get("model", "mock-model") == "mock-model":
            reason = "Scoped feature work in an app" if "app" in text.casefold() else "Quick factual question"
            row.update(model="second-model", auto_routed=True, route_tier="quick", route_reason=reason)
            update.update(auto_routed=True, route_tier="quick", route_reason=reason, provider="mock",
                          model="second-model", reasoning_effort=row.get("effort", "medium"))
        if "gimme" in text.casefold() and not row.get("project_manual") and not row.get("project_id"):
            existing = next((pr for pr in self.projects.values() if pr["name"] == "Gimme"), None)
            created = existing is None
            project = existing or self.r5_project("Gimme", auto=True)
            row["project_id"] = project["id"]
            update.update(project=self.r5_ref(project["id"]), project_created=created)
        if update:
            self.event(sid, "session.updated", update)
        sent = text
        if p.get("enhance") is True and text.casefold().startswith("fix "):
            sent = f"{text}\n\nBe specific: name the files you change and confirm the result."
            self.event(sid, "prompt.enhanced", {"session_id": sid, "input_id": p["input_id"],
                                                "prompt_id": p["input_id"], "text": sent, "original_text": text})
        return sent
    # --- end round 5 lane ----------------------------------------------------

    SESSION_LINKS = "fixture-session-links"

    def seed_session_links(self):
        """A reply citing stored chats: one past the first sidebar page (titled by
        the stored listing), one in it, a missing one, another profile's, and one in code."""
        if "synthetic-005" not in self.sessions:
            return
        self.sessions["synthetic-005"]["title"] = "Root-cause the Dec 15 gateway outage and harden rollback and cutover"
        reply = ("Earlier work: @session:default/synthetic-005, then @session:default/synthetic-090. "
                 "Again (@session:synthetic-005).\n\n"
                 "Gone: @session:default/missing-404; elsewhere: @session:work/synthetic-006.\n\n"
                 "Literal: `@session:default/synthetic-007`")
        self.sessions[self.SESSION_LINKS] = {"title": "Session links", "messages": [
            {"role": "user", "content": "Which chats covered the outage?"},
            {"role": "assistant", "content": reply}],
            "running": False, "seq": 0, "generation": 0, "prompts": []}

    def seed_history(self, count):
        """Synthetic stored chats for list geometry: short, long and unbroken titles."""
        for index in range(1, min(count, 400) + 1):
            sid = f"synthetic-{index:03d}"
            title = (f"Synthetic chat {index:03d}" if index % 3 else
                     f"Synthetic chat {index:03d} with a deliberately long title that must truncate before its status")
            if index % 7 == 0:
                title = f"synthetic-unbroken-{index:03d}-" + "x" * 64
            self.sessions[sid] = {"title": title, "messages": [
                {"role": "user", "content": f"Synthetic prompt {index}"},
                {"role": "assistant", "content": f"Synthetic reply {index}"}],
                "running": False, "seq": 0, "generation": 0, "prompts": []}

    # Rightbar lane fixtures: independent from plugin and transcript fixtures.
    def seed_rightbar(self):
        self.rightbar_staged = False
        self.rightbar_committed = False
        self.rightbar_fail_once = True
        self.rightbar_diff_fail_once = True
        if "synthetic-096" not in self.sessions:
            return
        session = cast(dict[str, Any], self.sessions["synthetic-096"])
        session["title"] = "Release assets"
        session["messages"].extend([
            {"role": "assistant", "content": "Release assets are ready.\n\n```rust\nfn release_ready() -> bool {\n    // Every check passed\n    true\n}\n```", "tool_calls": [
                {"function": {"name": "deliverable", "arguments": {"id": "preview", "label": "Release preview", "image": "/synthetic/home/release.png", "status": "done"}}},
                {"function": {"name": "deliverable", "arguments": {"id": "checks", "label": "Build checks", "value": 42, "unit": "passed", "status": "done"}}}]},
            {"role": "tool", "name": "export", "content": "MEDIA:/synthetic/home/release-notes.md"}])

        if os.environ.get("PARITY_ARTIFACT_MEDIA"):
            session["messages"].extend([
                {"role": "assistant", "content": "MEDIA:/synthetic/home/photo.png"},
                {"role": "assistant", "content": "MEDIA:/synthetic/home/Pantheon.mp4"},
            ])

    def rightbar_get(self, route, params):
        if route == "/api/git/status":
            return {"branch": "polish/right-sidebar", "defaultBranch": "main",
                    "changed": 0 if self.rightbar_committed else 3,
                    "added": 0 if self.rightbar_committed else 123,
                    "removed": 0 if self.rightbar_committed else 16, "detached": False}
        if route == "/api/git/review/list":
            if self.rightbar_fail_once:
                self.rightbar_fail_once = False
                raise ValueError("synthetic_temporarily_unavailable")
            files = [] if self.rightbar_committed else [
                {"path": "src/right_sidebar.rs", "added": 84, "removed": 12, "status": "M", "staged": self.rightbar_staged},
                {"path": "src/theme.rs", "added": 7, "removed": 4, "status": "M", "staged": False},
                {"path": "tests/sidebar.rs", "added": 32, "removed": 0, "status": "?", "staged": False}]
            return {"files": files, "base": None}
        if route == "/api/git/file-diff":
            file = params["file"]
            if file == "tests/sidebar.rs" and self.rightbar_diff_fail_once:
                self.rightbar_diff_fail_once = False
                raise ValueError("synthetic_diff_unavailable")
            return {"diff": f"diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n@@ -12,5 +12,8 @@ impl Workspace {{\n-    show_placeholder();\n+    let outputs = chat.artifacts();\n+    render_artifacts(outputs);\n+    refresh_changes();\n }}\n"}
        if route == "/api/fs/read-data-url":
            if self.native_fixtures is None:
                raise ValueError("image_fixture_unavailable")
            if params.get("path") == "/synthetic/home/Pantheon.mp4" and os.environ.get("PARITY_ARTIFACT_MEDIA"):
                directory = Path(os.environ["PARITY_ARTIFACT_MEDIA"])
                key = "thumb" if params.get("preview") == "thumb" else int(params["second"])
                return json.loads((directory / f"{key}.json").read_text())
            photo = self.native_fixtures / "photo.png"
            return {"dataUrl": "data:image/png;base64," + base64.b64encode(photo.read_bytes()).decode()}
        if route == "/api/fs/read-text":
            return {"text": "# Release notes\n\nArtifacts and changes now follow your active chat.\n", "language": "markdown", "binary": False, "byteSize": 72, "truncated": False}
        raise ValueError("unsupported_rightbar_route")

    def rightbar_post(self, route, params):
        if route == "/api/git/review/stage":
            self.rightbar_staged = True
        elif route == "/api/git/review/commit":
            if not params["message"].strip() or params.get("push"):
                raise ValueError("invalid_commit")
            self.rightbar_committed = True
        elif route != "/api/git/review/revert":
            raise ValueError("unsupported_rightbar_route")
        return {"ok": True}

    def seed_session_canvas(self):
        def seed(sid, title, user, assistant, canonical=False):
            self.sessions[sid] = {"title": title, "messages": [], "running": False,
                                  "seq": 0, "generation": 0, "prompts": [],
                                  "canonical_bot_chat": canonical}
            # Stable synthetic row IDs, outside the fixture's later live allocation.
            self.sessions[sid]["messages"] = [
                {"role": "user", "text": user, "row_id": 900001},
                {"role": "assistant", "text": assistant, "row_id": 900002},
            ]
        seed(CANVAS_BOARD, "Launch review", "Show the launch review board.",
             f"Review the board.\n\n::blocks{{id={CANVAS_BOARD_ID}}}\n\n{CANVAS_TAIL}")
        seed(CANVAS_CHAT, "Bot Chat", CANVAS_USER,
             f"The release is **ready**. The notes include the *UI*, the preview and the final verification.\n\n"
             f"```python\n{CANVAS_CODE}\n```")
        seed(CANVAS_BOT, "Release observatory", "Are you available?",
             "I am monitoring the release.", canonical=True)
        seed(CANVAS_HISTORY, "Long chat history", "", "")
        self.sessions[CANVAS_HISTORY]["messages"] = [
            {"role": "assistant" if ix % 2 else "user", "row_id": 910000 + ix,
             "text": text.replace("History message", "**History message**")}
            for ix, text in enumerate(CANVAS_HISTORY_TEXT)
        ]

    def seed_pane_paste(self):
        reply = ("Here is the plan.\n\n"
                 "- Keep the transcript readable in narrow panes.\n"
                 "- Keep every board inside its own sheet.\n\n"
                 "## Design notes\n\n"
                 f"> {PANE_QUOTE}\n\n"
                 + "".join(f"::blocks{{id={board}}}\n\n" for board in PANE_BOARDS)
                 + PANE_TAIL)
        for row, (sid, title, assistant) in enumerate([
                (PANE_LEFT, "Pane paste left", "The left chat is ready.\n\n![Coast](https://example.com/coast.png)"),
                (PANE_MIDDLE, "Pane paste boards", reply),
                (PANE_RIGHT, "Pane paste right", f"The right chat is ready.\n\nMEDIA:{PANE_MEDIA}\n")]):
            self.sessions[sid] = {"title": title, "running": False, "seq": 0, "generation": 0,
                                  "prompts": [], "messages": [
                                      {"role": "user", "text": f"Open {title.lower()}.", "row_id": 920001 + 2 * row},
                                      {"role": "assistant", "text": assistant, "row_id": 920002 + 2 * row}]}

    def session_canvas_board(self, path):
        if path.endswith("/state"):
            return {"state": {}}
        return {"version": 2, "blocks": [
            {"type": "heading", "text": "Launch readiness"},
            {"type": "form", "id": "notes", "title": "Release notes", "fields": [
                {"id": "notes", "label": "Notes", "kind": "text", "multiline": True,
                 "value": "\n".join(f"Note {i:02}" for i in range(1, 35))},
            ]},
            {"type": "checklist", "items": [f"Review release checkpoint {number:02}"
                                            for number in range(1, 19)]},
            *[{"type": "text", "text": f"Checkpoint {number:02} reviewed by the release team."}
              for number in range(19, 52)],
            {"type": "heading", "text": "End of the launch review"},
        ]}

    def session_canvas_image(self, params):
        path, session = params.get("path"), params.get("session_id")
        with self.quota_log_path.with_name("session-canvas-media.jsonl").open("a", encoding="utf-8") as audit:
            audit.write(json.dumps({"path": path, "session_id": session,
                                    "running": self.sessions.get(session, {}).get("running", False)}) + "\n")
        if session == CANVAS_CHAT and path == CANVAS_DENIED:
            raise ValueError("http_403")
        if session != CANVAS_CHAT or path != CANVAS_MEDIA:
            raise ValueError("synthetic_image_unavailable")
        self.canvas_media_delivered = self.canvas_pending is not None
        return {"dataUrl": "data:image/png;base64," + base64.b64encode(
            (self.native_fixtures / "photo.png").read_bytes()).decode()}

    def seed_realistic(self):
        """Opt-in (PARITY_REALISTIC=1): ~30 titled chats and one long transcript with tall tool/log blocks."""
        titles = ["Fix the Windows launcher crash on startup", "Plan the Q1 roadmap for Pantheon", "Why does the gateway restart loop?",
                  "Summarize last week's pull requests", "Refactor the quota plugin status chips", "Draft release notes for v0.12",
                  "Debug flaky remote_gateway test", "Cron: nightly backup report", "Investigate disk usage on Noah",
                  "Write a migration for state.db sessions", "Compare OpenAI and Claude rate limits", "Tidy the sidebar row layout",
                  "Set up Tailscale funnel for the dashboard", "Explain the GPUI scroll model", "Review PR 4412: composer paste images",
                  "Brainstorm names for the memory pane", "Translate README to Spanish", "Triage open issues in hermes-agent",
                  "Benchmark typing latency in the composer", "Configure copilot provider credentials", "Antigravity CLI quota questions",
                  "Rewrite the installer script for Windows", "Nous portal login not working", "DeepSeek model routing rules",
                  "Grok API timeouts at night", "Help me write a cover letter", "Optimize the SQLite query for session list",
                  "Add dark theme tokens", "Generate icons for plugin pages", "Weekly planning with the family calendar"]
        for index, title in enumerate(titles, 1):
            sid = f"synthetic-{index:03d}"
            self.sessions[sid] = {"title": title, "messages": [
                {"role": "user", "content": title}, {"role": "assistant", "content": f"Sure. Here is a first pass on: {title}."}],
                "running": False, "seq": 0, "generation": 0, "prompts": []}
        log = "\n".join(f"2026-12-09 14:{i % 60:02d}:{(i * 7) % 60:02d} INFO gateway.request id={i:05d} path=/v1/sessions status=200 took={i % 97}ms" for i in range(120))
        messages = []
        for turn in range(1, 9):
            messages.append({"role": "user", "content": f"Turn {turn}: please inspect the gateway logs and report what you find."})
            messages.append({"role": "assistant", "content": f"Looking at the logs for turn {turn}.\n\n" + "This paragraph explains the finding in detail. " * 12})
            messages.append({"role": "tool", "name": "terminal", "content": log})
            messages.append({"role": "assistant", "content": f"Turn {turn} summary:\n\n- first point\n- second point\n- third point\n\n```python\n" + "\n".join(f"print({i})" for i in range(25)) + "\n```"})
        messages.append({"role": "user", "content": "Anything else at the very end?"})
        messages.append({"role": "assistant", "content": "LAST-MESSAGE-START\n\n" + "\n\n".join(f"Closing paragraph {i}: " + "wrap this text so the final message is tall. " * 8 for i in range(6)) + "\n\nLAST-MESSAGE-END"})
        self.sessions[SEED] = {"title": "Long transcript with tall logs", "messages": messages,
                               "running": False, "seq": 0, "generation": 0, "prompts": []}

    @staticmethod
    def _long_markdown_message(index):
        parts = [
            f"## Section {index}: Transcript benchmark overview",
            (
                f"Message **{index}** checks *mixed markdown* layout, inline `code_span_{index}`, "
                "and wrapping behavior across long histories. "
                "The virtualized list should only shape and paint rows inside the viewport and overdraw window, "
                "keeping frame times steady even when hundreds of messages are loaded in one session."
            ),
            (
                f"1. Inspect frame latency for turn {index} under `PANTHEON_FRAME_LOG=1`.\n"
                f"2. Verify **bold**, *italic*, ~~struck~~, and `inline` spans stay aligned.\n"
                f"3. Confirm scroll position stays anchored while new tokens arrive at 40 deltas/s."
            ),
            (
                f"> Benchmark note {index}: each message targets roughly 1,500 characters of realistic prose, "
                "headings, nested lists, and periodic fenced code blocks so layout cost matches real sessions."
            ),
            (
                "- Virtualized `ListState` caches measured heights in a `SumTree`.\n"
                "- Parsed markdown blocks are cached once per completed message.\n"
                "- Typewriter reveal exposes a smooth prefix at display refresh rate.\n"
                "- Scrolling past older turns should never stall the render thread."
            ),
        ]
        if index % 5 == 0:
            code_lines = "\n".join(
                f"    let sample_{j} = frame_budget_ms({index}, {j}); // check p95 < 4ms"
                for j in range(6)
            )
            parts.append(f"```rust\nfn benchmark_turn_{index}() {{\n{code_lines}\n}}\n```")
        else:
            parts.append(
                f"Additional context for turn {index}: "
                + (
                    "Consistent paragraph sizing lets us compare before and after p95 render times "
                    "across the exact same 400-message transcript without variance from synthetic noise. "
                )
                * 4
            )
        return "\n\n".join(parts)

    def seed_long(self):
        """Opt-in (--long or PARITY_LONG=1): 400 messages (~1,500 chars each) of mixed markdown."""
        messages = []
        for index in range(1, 401):
            role = "user" if index % 2 == 1 else "assistant"
            messages.append({"role": role, "content": self._long_markdown_message(index)})
        self.sessions[SEED] = {"title": "Long markdown benchmark (400 messages)", "messages": messages,
                               "running": False, "seq": 0, "generation": 0, "prompts": []}

    def _long_stream_reply(self, prompt):
        chunks = [f"# Streaming benchmark reply\n\nPrompt: `{prompt[:80]}`"]
        section = 1
        while sum(len(part) for part in chunks) < 6000:
            chunks.append(self._long_markdown_message(400 + section))
            section += 1
        return "\n\n".join(chunks)[:6000]

    def plugin_row(self, plugin, enabled):
        name = self.PACKAGE_NAMES.get(plugin, plugin)
        return {**self.python_plugin_metadata(plugin), "name": name, "key": name, "source": "user", "install_dir": f"/synthetic/home/plugins/{plugin}",
                "status": "enabled" if enabled else "disabled"}

    def plugin_inventory(self, params):
        if params.get("action") == "onboarding":
            return {"onboarding": [{"name": "spotify", "title": "Spotify", "description": "Play music and control playback."}]}
        if not self.native_fixtures:
            return {"plugins": []}
        if params.get("action") == "toggle":
            ident = params.get("key") or params.get("name")
            plugin = next((p for p in self.native_enabled if ident in (p, self.PACKAGE_NAMES.get(p))), None)
            if plugin is None:
                raise ValueError("unknown plugin")
            self.native_enabled[plugin] = params.get("enable", True)
        return {"plugins": [self.plugin_row(plugin, enabled) for plugin, enabled in self.native_enabled.items()]}

    def held_plugin_list(self, request):
        """Stall switch: while `plugins-list-hold` sits beside the quota log, `plugins.manage list`
        gets no reply. `plugins-list.json` counts lists and the most left unanswered at once; held
        lists are answered (late) on the first request after the gate goes."""
        if not self.quota_log_path:
            return False
        gate = self.quota_log_path.with_name("plugins-list-hold")
        if self.held_lists and not gate.exists():
            reply = self.plugin_inventory({"action": "list"})
            for rid in self.held_lists:
                write({"jsonrpc": "2.0", "id": rid, "result": reply})
            self.held_lists.clear()
        if request.get("method") != "plugins.manage" or (request.get("params") or {}).get("action") != "list":
            return False
        log = self.quota_log_path.with_name("plugins-list.json")
        stats = json.loads(log.read_text(encoding="utf-8")) if log.is_file() else {"lists": 0, "held": 0, "max_in_flight": 0}
        stats["lists"] += 1
        held = gate.exists()
        if held:
            self.held_lists.append(request["id"])
            stats["held"] += 1
        stats["max_in_flight"] = max(stats["max_in_flight"], len(self.held_lists) + (not held))
        log.write_text(json.dumps(stats), encoding="utf-8")
        return held

    def quota_reply(self, refresh):
        """The gateway's `cli.exec` envelope; the CLI prints diagnostics first."""
        self.quota_calls.append("refresh" if refresh else "cached")
        if self.quota_log_path:
            self.quota_log_path.write_text(json.dumps(self.quota_calls), encoding="utf-8")
        data = json.loads((self.native_fixtures / "quota.json").read_text(encoding="utf-8-sig"))
        return {"blocked": False, "code": 0, "output": "quota: synthetic cache\n" + json.dumps(data)}

    def native_plugin(self, request):
        if not self.native_fixtures:
            raise ValueError("native fixture not enabled")
        if request["scope"]["profile"] != PROFILE:
            raise ValueError("profile_scope_mismatch")
        plugin, route = request["plugin"], request["route"]
        if not self.native_enabled.get(plugin):
            raise ValueError("plugin_disabled")
        if plugin == "quota" and route["kind"] == "quota":
            return self.quota_reply(route["refresh"] is True)
        if route["kind"] == "python":
            return self.python_plugin_reply(plugin, route["body"])
        path = route.get("path", "").split("?", 1)[0]
        if plugin == "hermes-genui":
            if self.session_canvas and path in {f"/blocks/{CANVAS_BOARD_ID}", f"/blocks/{CANVAS_BOARD_ID}/state"}:
                return self.session_canvas_board(path)
            board = path.removeprefix("/blocks/").removesuffix("/state")
            if self.rounds and (read := self.rounds.read(path)) is not None:
                return read
            if self.genui_app and (read := self.genui_app.read(path, route)) is not None:
                return read
            if self.pane_paste and board in PANE_BOARDS:
                return {"state": {}} if path.endswith("/state") else PANE_BOARDS[board]
            staged = self.genui_acceptance_reply(route)
            if staged is not None:
                return staged
            if path.endswith("/state"):
                if route["verb"] == "PUT":
                    self.native_state = route["body"]["state"]
                    if self.native_state_path:
                        self.native_state_path.write_text(json.dumps(self.native_state), encoding="utf-8")
                    return {"ok": True}
                return {"state": self.native_state}
            board = self.native_board_path or self.native_fixtures / "genui" / "all-blocks.json"
            return json.loads(board.read_text(encoding="utf-8-sig"))
        if plugin == "hermes-memory-ui":
            if path == "/snapshot":
                return json.loads((self.native_fixtures / "memory.json").read_text(encoding="utf-8-sig"))
            return {"results": [{"text": "Synthetic query result"}]}
        raise ValueError("unknown native fixture request")

    def python_plugin_metadata(self, plugin):
        if plugin not in {"native-ui-example", "native-session-appearance"} or not self.native_fixtures:
            return {}
        specs = json.loads((self.native_fixtures / "python-plugins.json").read_text())
        return {"native_ui": specs[plugin]}

    def python_plugin_reply(self, plugin, body):
        """Run the actual example's pure callbacks, with no gateway dependency in the pipe fixture."""
        import importlib.util
        assert self.native_fixtures is not None
        root = self.native_fixtures.parents[3]
        sys.path.insert(0, str(root))
        if self.quota_log_path:
            stage = self.quota_log_path.with_name("python-plugins-stage")
            if stage.is_file() and stage.read_text() == "fail" and body["operation"] == "act":
                raise ValueError("plugin_failed")
        spec = importlib.util.spec_from_file_location("fixture_native_ui", root / "plugins" / plugin / "__init__.py")
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        view, op = body["view"], body["operation"]
        if op == "act":
            time.sleep(.3)  # deterministic opportunity to inspect same-frame optimistic UI
        callback = getattr(module, op, module.load)
        effects = callback(view, body["action"]) if op == "act" else callback(view)
        for effect in effects:
            if effect["kind"] in {"local", "save"}:
                view["local" if effect["kind"] == "local" else "saved"][effect["key"]] = effect["value"]
        return {"version": 1, "tree": module.render(view), "data": view["data"], "effects": effects}

    def genui_acceptance_reply(self, route):
        """Plugins lane: a small board and controllable transport failure."""
        if not self.quota_log_path:
            return None
        stage = self.quota_log_path.with_name("plugins-stage")
        if not stage.is_file():
            return None
        if stage.read_text() == "fail":
            raise ValueError("plugin_load_failed")
        if route["path"].endswith("/state"):
            return None
        today = route["path"] == "/dashboard"
        # Design renders: a synthetic showcase board in place of the small one.
        showcase = os.environ.get("PARITY_GENUI_SHOWCASE")
        if showcase:
            return json.loads(Path(showcase).read_text(encoding="utf-8"))
        return {"version": 2, "blocks": [
            {"type": "heading", "text": "Today at the observatory" if today else "Release observatory"},
            {"type": "text", "text": "One clear view of the work ahead."},
            {"type": "kpis", "items": [{"label": "Checks passed", "value": "28"}, {"label": "Open tasks", "value": "3"}]},
            {"type": "checklist", "items": ["Review the gateway", "Verify the native board", "Publish release notes"]},
            {"type": "callout", "title": "Profile connected", "text": "Board data and saved checks belong to this profile."},
        ]}

    def append_message(self, sid, role, text):
        row_id = self.next_row_id
        self.next_row_id += 1
        self.sessions[sid]["messages"].append({"role": role, "text": text, "row_id": row_id})
        return row_id

    def finish_reply(self, sid, text, status, final_row_id):
        self.sessions[sid]["running"] = False
        # New activity: unread until a client that shows it says otherwise.
        self.sessions[sid]["unread"] = True
        payload = {"text": text, "status": status}
        if final_row_id is not None:
            payload["persisted_turn"] = {"row_ids": [final_row_id], "complete": False,
                                         "final_assistant_row_id": final_row_id}
        self.event(sid, "message.complete", payload)

    def snapshot(self, sid):
        row = self.sessions[sid]
        self.subscriptions.add(sid)
        return {"session_id": sid, "stored_session_id": sid, "messages": row["messages"],
                "display_messages": row["messages"], "running": row["running"],
                "authority_epoch": 1, "replay_epoch": sid, "last_sequence": row["seq"],
                "subscription_id": sid + "-subscription", "execution_generation": row["generation"],
                "revision": row.get("revision", 0),
                "pending": row.get("pending", []), "prompts": row["prompts"], "todo_state": row.get("todo_state"),
                "info": self.snapshot_info(sid)}

    def snapshot_info(self, sid):
        row = self.sessions[sid]
        info = {"profile_id": PROFILE, "profile_name": "default",
                "title": row["title"], "model": row.get("model", "mock-model"), "cwd": "/synthetic/home",
                "reasoning_effort": row.get("effort", "medium")}
        if self.session_canvas:
            info["canonical_bot_chat"] = row.get("canonical_bot_chat", False)
        if getattr(self, "r5_on", False):
            # `project` is the older folder field; the chat's project is `session_project`.
            info.update(provider=row.get("provider", "mock"), auto_routed=bool(row.get("auto_routed")),
                        route_tier=row.get("route_tier"), route_reason=row.get("route_reason"),
                        session_project=self.r5_ref(row.get("project_id")),
                        project={"name": "home", "path": "/synthetic/home"})
        if row.get("source") == "updates":
            info["source"] = "updates"
        if row.get("source") == "subagent":
            # A delegated child's stored lineage (gateway.session_local.subagent_lineage).
            info["source"] = "subagent"
            if parent := row.get("parent"):
                info["parent_session_id"] = parent
                if title := (self.sessions.get(parent) or {}).get("title"):
                    info["parent_title"] = title
        return info

    def screen_lease_event(self, lease):
        write({"jsonrpc": "2.0", "method": "event", "params": {
            "type": "display.lease", "payload": {"profile_key": "synthetic", "lease": lease},
        }})

    def event(self, sid, kind, payload):
        row = self.sessions[sid]
        row["seq"] += 1
        if sid in self.subscriptions:
            write({"jsonrpc": "2.0", "method": "event", "params": {
                "type": kind, "session_id": sid, "payload": payload, "seq": row["seq"],
                "replay_epoch": sid, "authority_epoch": 1, "execution_generation": row["generation"],
            }})

    def complete(self, sid, text, status="complete"):
        final_row_id = None
        if text:
            final_row_id = self.append_message(sid, "assistant", text)
            for offset, part in ((0, text[:9]), (9, text[9:])):
                self.event(sid, "message.delta", {"text": part, "offset": offset})
        self.finish_reply(sid, text, status, final_row_id)

    def subscription_summary(self):
        if self.studio:
            swapped = self.quota_log_path and self.quota_log_path.with_name("studio-swap").exists()
            windows = [(87, 80 if swapped else 8), (60, 42), (98, 98)]
            return {"enabled": True, "accounts": [
                {"id": slug, "label": "Same label",
                 "five_hour": {"status": "known", "remaining_pct": five},
                 "weekly": {"status": "known", "remaining_pct": week}}
                for slug, (five, week) in zip(("claude-max", "claude-1", "claude-2"), windows)]}
        staged = self.fork_quota_stage()  # None unless the Quota-tab lane wrote its stage file
        if staged is not None:
            return staged
        enabled = bool(self.parity and os.environ.get("HERMES_GPUI_FIXTURE_QUOTA") == "1")
        accounts = []
        if enabled:
            for label in ("Claude Max", "OpenAI", "Claude 1", "Claude 2", "Antigravity CLI"):
                status = "known" if label == "Antigravity CLI" else "unknown"
                five_hour = "unsupported" if label == "OpenAI" else status
                accounts.append({"label": label, "five_hour": {"status": five_hour, "remaining_pct": 82},
                                 "weekly": {"status": status, "remaining_pct": 37}})
        return {"enabled": enabled, "accounts": accounts}

    def fork_quota_stage(self):
        """Quota-tab lane: `fork-quota-stage` beside the quota log picks the reply."""
        stage = self.quota_log_path.with_name("fork-quota-stage") if self.quota_log_path else None
        if not stage or not stage.is_file():
            return None
        mode = stage.read_text().strip()
        if mode == "fail":
            raise ValueError("subscription read failed")
        if mode == "off":
            return {"enabled": False, "accounts": []}
        now = time.time()

        def window(remaining, reset, status="known"):
            # +30s keeps the shown minute steady while the lane captures.
            return {"status": status, "remaining_pct": remaining, "resets_at": now + reset + 30}

        return {"enabled": True, "accounts": [
            {"id": "claude-max", "label": "Claude Max", "observed_at": now,
             "five_hour": window(62, 2 * 3600 + 14 * 60), "weekly": window(41, 2 * 86400 + 3 * 3600)},
            {"id": "openai-codex", "label": "OpenAI", "observed_at": now,
             "five_hour": {"status": "unsupported"}, "weekly": window(18, 4 * 86400 + 6 * 3600)},
            {"id": "claude-2", "label": "Claude 2", "observed_at": now - 7200,
             "five_hour": window(35, -40 * 60, "stale"), "weekly": {"status": "unknown"}},
        ]}

    def seed_home(self, sid, title, text=None):
        seed_home(self, sid, title, text)

    def home_request(self, method, p):
        return home_request(self, method, p)

    def finish_home_dispatch(self):
        finish_home_dispatch(self)

    def hold_navigation_resume(self, sid):
        """Empty-tab journey: keep one chat's resume pending while its gate file exists."""
        if sid != "navigation-loading" or not self.quota_log_path or os.environ.get("PARITY_EMPTY_TAB_ONLY") != "1":
            return
        gate = self.quota_log_path.with_name("navigation-resume.hold")
        deadline = time.monotonic() + 20
        while gate.exists() and time.monotonic() < deadline:
            time.sleep(.02)
        if gate.exists():
            raise ValueError("navigation resume gate timed out")

    def prompt_history_request(self, method, p):
        if method == "prompt.history.list" and not p:
            return {"entries": list(self.prompt_history)}
        if method == "prompt.history.add" and set(p) == {"text"} and isinstance(p["text"], str):
            text = p["text"].strip()
            if text and self.prompt_history[:1] != [text]:
                self.prompt_history.insert(0, text)
            return {"ok": True}
        return None

    def request(self, method, p):
        self.composer_log(method, p)
        if self.active_chats:
            handled = self.active_chats.request(method, p)
            if handled is not None:
                return handled
        for handler in (self.revive.request, self.five.request, self.composer_request, self.shell_request,
                        self.r5_request,
                        self.home_request, self.board.request, self.pm.request, self.oracle.request,
                        self.goal.request,
                        self.prompt_history_request):  # None: not theirs
            handled = handler(method, p)
            if handled is not None:
                return handled
        sid = p.get("session_id")
        if self.voice and os.environ.get("PARITY_VOICEUX_ONLY") == "1":
            if method == "voice.live_default":
                chosen = self.voice.preferred
                return {"engine": "gemini-live" if chosen == "auto" else chosen,
                        "label": "Gemini" if chosen in ("auto", "gemini-live") else "GPT-Live API",
                        "source": "last_used" if chosen == "auto" else "settings",
                        "fallbacks": ["gemini-live", "gpt-live"]}
            if method == "config.set" and p.get("key") == "voice.voice_chat_mode":
                self.voice.preferred = p["value"]
                return {"value": self.voice.preferred}
        if method == "client.capabilities":
            self.desktop = p == {"desktop_local": True}
            return {}
        if method == "runtime.describe":
            self.r5_on = not self.r5_flag("r5-legacy")
            self.board_on = self.r5_on and not self.r5_flag("board-legacy")
            return {"instance_id": self.instance, "profile_id": PROFILE,
                    "capabilities": ["durable-admission-v1", "event-replay-v1", "writing-style-v1"]
                    + (["pantheon-r5-v1"] if self.r5_on else [])
                    + (["project-board-v1", "project-board-delete-v1"] if self.board_on else [])
                    + (self.pm.capabilities() if self.board_on else [])
                    + self.oracle.capabilities()
                    + self.five.capabilities()
                    + (["native-live-voice-v1", "native-live-voice-engines-v1",
                        "native-live-voice-accounts-v1", "native-live-voice-nous-v1"] if self.voice else []),
                    "session_create": {"sources": ["gui"], "parameters": [
                        "source", "request_id", "client", "reasoning", "model", "provider"]}}
        if os.environ.get("PARITY_ROUTINES_ONLY") == "1":
            if method == "routines.snapshot":
                return self.routine_snapshot()
            if method == "routines.action":
                return self.routine_snapshot(p)
            if method == "client.presence":
                return {"foreground": p["foreground"]}
        if method == "prompt.retry_with" and os.environ.get("PARITY_TURN_RETRY_ONLY") == "1":
            row = self.sessions[p["session_id"]]
            assert p["route"] == "claude-backup" and p["request_id"]
            if row["messages"][-1].get("display_kind") == "failed_turn":
                row["messages"].pop()
            self.complete(p["session_id"], "The retry completed.")
            return {"admission_id": p["request_id"], "status": "terminal", "session_id": p["session_id"]}
        if method == "fork.subscriptions":
            return self.subscription_summary()
        if method == "model.options":
            return self.composer_catalog()
        if method == "plugins.list":
            return {"plugins": []}
        if method == "profiles.list":
            return {"profiles": list(self.profiles.values())}
        if method == "profiles.describe":
            return self.profiles[p["name"]]
        if method == "profiles.create":
            if p["name"] in self.profiles:
                raise ValueError("Profile already exists")
            self.profiles[p["name"]] = {**p, "model": "mock-model"}
            return {"ok": True}
        if method == "profiles.configure":
            self.profiles[p["name"]].update(p)
            return {"ok": True}
        if method == "plugins.manage":
            return self.plugin_inventory(p)
        if method == "skills.manage":
            return {"skills": {"Productivity": ["calendar", "notes"], "Development": ["code-review"]}}
        if method == "mcp.servers.list":
            return {"servers": list(self.connections.values())}
        if method == "mcp.catalog":
            return {"servers": [{"name": "parity-files", "description": "Synthetic file inventory",
                                 "installed": "parity-files" in self.connections, "requires": []}]}
        if method == "mcp.servers.add":
            name = p["name"]
            self.connections[name] = {"name": name, "enabled": True, "transport": "http", **p.get("config", {"url": "https://example.invalid/mcp"})}
            return {"ok": True}
        if method == "mcp.servers.remove":
            del self.connections[p["name"]]
            return {"ok": True}
        if method == "setup.status":
            return {"provider_configured": True}
        if method in {"config.get", "config.set"} and self.desktop:
            return self.config(method, p)
        if method == "shared_metrics.status" and self.desktop and not p:
            return self.metrics
        if method == "shared_metrics.set" and self.desktop:
            if set(p) != {"enabled", "send", "first_run"} or not all(type(value) is bool for value in p.values()):
                raise ValueError("invalid params")
            self.metrics = {"enabled": p["enabled"], "send": p["enabled"] and p["send"], "decided": True}
            return self.metrics
        if method == "onboarding.state":
            return {"run": self.guide, "eligible": self.desktop}
        if method == "onboarding.set_run" and p == {"sessionless": True, "run": False}:
            self.guide = False
            return {"run": False, "eligible": self.desktop}
        if method == "session.list" and p.get("scope") == "stored":
            return self.stored_list(p)
        if method == "session.create" and self.desktop and p.get("source") == "gui":
            effort = self.composer_creation_effort(p)
            if p["request_id"] in self.creates:
                return self.snapshot(self.creates[p["request_id"]])
            model = p.get("model", "mock-model")
            if not self.valid_choice(model, p.get("provider", "mock")):
                raise ValueError("invalid params")
            sid = f"fixture-chat-{len(self.sessions) + 1}"
            self.creates[p["request_id"]] = sid
            self.sessions[sid] = {"title": "New chat", "messages": [], "running": False,
                                  "seq": 0, "generation": 0, "prompts": [], "effort": effort, "model": model,
                                  "manual_model": "model" in p, "provider": p.get("provider", "mock")}
            return self.snapshot(sid)
        if method == "session.mutate" and self.desktop and sid in self.sessions:
            return self.mutate_fixture_session(sid, p)
        if method == "session.resume" and sid in self.sessions:
            guard_child_resume(self, sid)
            self.hold_navigation_resume(sid)
            return self.snapshot(sid)
        if method == "session.detach":
            self.subscriptions.discard(sid)
            return {"detached": True}
        if method == "prompt.submit" and sid in self.subscriptions:
            return self.submit(sid, p)
        if method in ("session.interrupt", "approval.respond", "clarify.respond"):
            return self.control(method, sid, p)
        if method == "inbox.list":
            items = [] if SEED not in self.sessions else [{
                "session_id": SEED, "job_name": "Release review", "unread": not self.read,
                "preview": "The synthetic release checklist is ready.",
            }]
            return {"items": items, "unread_count": 0 if self.read else len(items)}
        if method == "inbox.read" and sid == SEED and sid in self.sessions:
            self.read = p["read"]
            return {"session_id": sid, "unread": not self.read}
        raise ValueError("unsupported_request")

    def stored_list(self, p):
        """``session.list {scope: "stored"}``: chats with messages, newest first, one page."""
        query = p.get("query", "").casefold()
        now = time.time()
        rows = [{"session_id": key, "title": row["title"], "running": row["running"],
                 "last_active_at": now - index * 21600, "pinned": row.get("pinned", index < 2),
                 **({"project": self.r5_ref(row.get("project_id")), "unread": bool(row.get("unread"))}
                    if self.r5_on else {}),
                 **({"project_manager": row["project_manager"]}
                    if row.get("project_manager") and os.environ.get("PARITY_PROJECT_MANAGER_ONLY") != "1" else {})}
                for index, (key, row) in enumerate(reversed(self.sessions.items()))
                if (row["messages"] or row.get("navigation_fixture")) and not row.get("archived") and not row.get("board_shelved")
                and not (p.get("chats_only") and row.get("source") == "subagent")
                and (query in key.casefold() or query in row["title"].casefold()
                     or any(msg.get("role") in ("user", "assistant") and not msg.get("display_kind")
                            and isinstance(msg.get("content"), str) and query in msg["content"].casefold()
                            for msg in row["messages"]))]
        start = int(p.get("cursor") or 0)
        limit = p.get("limit") if isinstance(p.get("limit"), int) and p.get("limit") > 0 else len(rows) or 1
        end = start + limit
        if self.active_chats:
            self.active_chats.decorate(rows)
        return {"sessions": rows[start:end], "scope": "stored",
                "next_cursor": str(end) if end < len(rows) else None}

    def composer_creation_effort(self, params):
        effort = params.get("reasoning", "medium")
        if effort not in EFFORTS:
            raise ValueError("invalid params")
        return effort

    def composer_log(self, method, p):
        composer_log = os.environ.get("PARITY_COMPOSER_LOG") or (str(self.quota_log_path.with_name("composer-calls.jsonl")) if self.quota_log_path else None)
        if composer_log:
            with open(composer_log, "a", encoding="utf-8") as log:
                params = p.get("payload") or p
                route = {k: params.get(k) for k in ("provider", "model", "reasoning")} if self.studio or self.model_switch else {}
                if self.model_switch:
                    route.update(operation=p.get("operation"), text=p.get("text"))
                if (self.studio or self.model_switch or self.home_dispatch_fixture) and method == "prompt.submit":
                    row = self.sessions.get(p["session_id"], {})
                    route.update(provider=row.get("provider"), model=row.get("model"), reasoning=row.get("effort"))
                log.write(json.dumps({**route, "method": method, "session_id": p.get("session_id"), "queued": p.get("queued"), "input_id": p.get("input_id"), "attachments": len(p.get("attachments", []))}) + "\n")

    def valid_choice(self, model, provider):
        return any(p["slug"] == provider and model in p["models"]
                   and model not in p.get("unavailable_models", [])
                   for p in self.composer_catalog()["providers"])

    def composer_catalog(self):
        if self.model_switch:
            return {"providers": [{"slug": "mock", "name": "Mock",
                                  "models": ["mock-model", "second-model", "wide-model"]}]}
        if self.studio:
            rows = [{"slug": "mock", "name": "Mock", "models": ["mock-model", "second-model"],
                     "capabilities": {"mock-model": {"reasoning_efforts": ["low", "medium"]}}}]
            for index, slug in enumerate(("claude-max", "claude-1", "claude-2")):
                models = ["claude-opus-5-5", "claude-sonnet-5-5"] + (["claude-solo"] if index == 1 else [])
                rows.append({"slug": slug, "name": ("Claude Max", "Claude 1", "Claude 2")[index],
                             "models": models, "unavailable_models": ["claude-opus-5-5"] if index == 2 else [],
                             "capabilities": {m: {"reasoning_efforts": ["low", "medium", "high", "xhigh"]}
                                              for m in models}})
            rows.append({"slug": "unrelated", "name": "Independent",
                         "models": ["claude-sonnet-5-5", "other-a", "other-b", "other-c"]})
            return {"providers": rows}
        name = "Local inference (Archie)" if os.environ.get("HERMES_GPUI_FIXTURE_QUOTA") == "1" else "Mock"
        return {"providers": [{"slug": "mock", "name": name, "models": ["mock-model", "second-model"],
                "capabilities": {"mock-model": {"reasoning": True, "reasoning_efforts": ["low", "medium", "high", "max"]},
                                 "second-model": {"reasoning": True, "reasoning_efforts": ["low", "medium", "high"]}}}]}

    # Composer lane fixtures: policy edits, uploads and busy-input controls are isolated here.
    def composer_request(self, method, p):
        handled = composer_before_request(self, method, p)
        if handled is not None:
            return handled
        sid = p.get("session_id")
        row = self.sessions.get(sid)
        if self.model_switch and method == "session.mutate" and row and p.get("operation") == "compress":
            return self.compress_for_model(sid, row, p)
        if method == "session.mutate" and row and p.get("operation") == "model":
            if row["running"] or p.get("expected_revision") != row.get("revision", 0) or p.get("expected_generation") != row["generation"]:
                raise ValueError("stale model edit")
            model = p["payload"]["model"]
            provider = p["payload"].get("provider", "mock")
            if model != "reset" and not self.valid_choice(model, provider):
                raise ValueError("invalid params")
            revision = row.get("revision", 0)
            assert isinstance(revision, int)
            if self.model_switch and not row.get("compacted") and model in ("second-model", "wide-model"):
                token = f"{sid}:{revision}:{model}"
                if p["payload"].get("confirm") != token:
                    kind, message = {
                        "second-model": ("context", "This chat has about 80,000 tokens, exceeding "
                                         "the 64,000-token context window for Second Model."),
                        "wide-model": ("context_cache", "This session holds about 160,000 tokens. "
                                       "The next reply would re-read the whole chat uncached."),
                    }[model]
                    return {"status": "confirmation_required", "confirm": token, "target_model": model,
                            "confirm_message": message, "warnings": [{"kind": kind, "message": message}]}
            row.update(model="mock-model" if model == "reset" else model, revision=revision + 1,
                       provider=provider, effort=p["payload"].get("reasoning", row.get("effort", "medium")),
                       manual_model=model != "reset", auto_routed=False)
            if self.model_switch:
                row["generation"] += 1
            return {"session_id": sid, "revision": row["revision"], "execution_generation": row["generation"], "model": row["model"], "provider": provider}
        if method == "media.input_modes" and row and os.environ.get("PARITY_MEDIA_ONLY") == "1":
            return {"audio": "native", "video": "text", "video_read": False, "model": "Fixture model"}
        if method == "media.attach_bytes" and row and os.environ.get("PARITY_MEDIA_ONLY") == "1":
            ext = p["ext"]
            mime = {"wav": "audio/wav", "mp4": "video/mp4"}[ext]
            assert len(p["content_base64"]) > 10 and p["filename"].endswith("." + ext)
            return {"path": "/synthetic/attachments/" + p["filename"], "mime": mime}
        if method in ("image.attach_bytes", "file.attach") and row:
            name = p.get("name", "image.png")
            if name == "notes.txt":
                time.sleep(0.35)
            if name == "retry.txt" and not row.get("upload_failed_once"):
                row["upload_failed_once"] = True
                raise ValueError("Synthetic upload failure")
            if method == "file.attach":
                return {"ref_text": "@file:attachments/" + name}
            return {"path": "/synthetic/attachments/image.png", "mime": "image/png"}
        if method == "image.detach" and row:
            return {"detached": True}
        if method == "session.steer" and row:
            if p["text"] == "fixture refuse steer":
                return {"status": "rejected", "execution_generation": row["generation"], "authority_epoch": 1}
            if not row["running"] or p["execution_generation"] != row["generation"]:
                raise ValueError("stale generation")
            if self.voice and self.voice.session == sid and self.held_voice_task == sid:
                self.voice.record("steer", generation=row["generation"], text=p["text"])
            if p.get("voice_aside"):
                # Like the gateway (#168609): a spoken correction persists as the user's own words,
                # marked so the voice reads only the reply that follows it (voice::corrected_reply).
                self.append_message(sid, "user", p["text"])
                self.sessions[sid]["messages"][-1].update(display_kind="steer",
                                                          display_metadata={"voice_aside": True})
            return {"status": "queued", "execution_generation": row["generation"], "authority_epoch": 1}
        if method == "prompt.submit" and row and row["running"] and p.get("queued"):
            return {"status": "queued", "authority_epoch": 1, "execution_generation": None,
                    "ref": {"profile_id": PROFILE, "session_id": sid}}
        return None

    def compress_for_model(self, sid, row, p):
        revision = row.get("revision", 0)
        if row["running"] or (p["expected_revision"], p["expected_generation"]) != (revision, row["generation"]):
            raise ValueError("stale compression")
        gate = self.quota_log_path.with_name("model-compaction.hold")
        deadline = time.monotonic() + 20
        while gate.exists() and time.monotonic() < deadline:
            time.sleep(.02)
        if gate.exists():
            raise ValueError("compaction gate timed out")
        if not row.get("compression_failed_once"):
            row["compression_failed_once"] = True
            return {"status": "noop", "summary": {"headline": "Compression aborted",
                                                   "note": "Synthetic summarizer unavailable"}}
        row.update(compacted=True, revision=revision + 1, generation=row["generation"] + 1)
        row["messages"].clear()
        self.append_message(sid, "user", "Compacted conversation summary")
        self.append_message(sid, "assistant", "Ready to continue.")
        result = {"session_id": sid, "operation": "compress", "revision": row["revision"],
                  "execution_generation": row["generation"], "target_session_id": sid + "-compressed"}
        self.event(sid, "session.updated", result)
        return result

    def reset_fixture_session(self, sid, p):
        """`/new`, as gateway/session_mutations.py's `reset`: the logical chat keeps its id and
        resumes with an empty transcript; the receipt names a fresh physical target."""
        row = self.sessions[sid]
        revision = row.get("revision", 0)
        if row["running"] or (p.get("expected_revision"), p.get("expected_generation")) != (revision, row["generation"]):
            raise ValueError("revision_conflict")
        if p.get("payload") != {}:
            raise ValueError("invalid_params")
        row.update(messages=[], revision=revision + 1, generation=row["generation"] + 1)
        self.resets = getattr(self, "resets", 0) + 1
        return {"session_id": sid, "operation": "reset", "revision": row["revision"],
                "execution_generation": row["generation"], "target_session_id": f"{sid}-reset-{self.resets}"}

    def mutate_fixture_session(self, sid, p):
        if sid == "transcript-polish" and p.get("operation") in ("rewind", "branch"):
            return self.transcript_mutation(sid, p)
        if p.get("operation") == "reset":
            return self.reset_fixture_session(sid, p)
        if p.get("operation") != "reasoning":
            raise ValueError("unsupported_request")
        row = self.sessions[sid]
        effort = p.get("payload", {}).get("effort")
        revision = row.get("revision", 0)
        if row["running"] or (p.get("expected_revision"), p.get("expected_generation")) != (revision, row["generation"]):
            raise ValueError("stale reasoning edit")
        if effort not in EFFORTS:
            raise ValueError("invalid params")
        row.update(effort=effort, revision=revision + 1)
        return {"session_id": sid, "operation": "reasoning", "effort": effort,
                "revision": row["revision"], "execution_generation": row["generation"]}

    def http_get(self, route, params):
        if (voice_settings := self.voiceux.http_get(route, params)) is not None:
            return voice_settings
        if self.session_canvas and route == "/api/fs/read-data-url":
            return self.session_canvas_image(params)
        if self.pane_paste and route == "/api/fs/read-data-url":
            if params.get("session_id") != PANE_RIGHT or params.get("path") != PANE_MEDIA:
                raise ValueError("synthetic_image_unavailable")
            return {"dataUrl": "data:image/png;base64," + base64.b64encode(
                quadrant_png(*PANE_MEDIA_SIZE)).decode()}
        if self.activity and route in {"/api/git/status", "/api/git/review/list"}:
            if route.endswith("status"):
                return {"branch": "polish/activity", "changed": 3, "added": 84, "removed": 16, "detached": False}
            return {"files": [
                {"path": "src/status_stack_ui.rs", "added": 58, "removed": 4, "status": "M", "staged": False},
                {"path": "src/activity_rows.rs", "added": 21, "removed": 12, "status": "M", "staged": False},
                {"path": "tests/activity.rs", "added": 5, "removed": 0, "status": "A", "staged": False}], "base": None}
        if route.startswith(("/api/git/", "/api/fs/")):
            return self.rightbar_get(route, params)
        if route == "/api/profiles/sessions":
            sessions = [{"id": sid, "title": row["title"]}
                        for sid, row in reversed(self.sessions.items()) if row["messages"]]
            offset, limit = params["offset"], params["limit"]
            return {"sessions": sessions[offset:offset + limit], "errors": []}
        if route == "/api/sessions/{session_id}/messages":
            session = self.sessions.get(params["session_id"])
            if session is None:
                raise ValueError("session not found")
            offset, limit = params["offset"], params["limit"]
            messages = session["messages"][offset:offset + limit]
            return {"messages": messages, "pagination": {
                "limit": limit, "offset": offset, "order": params["order"], "returned": len(messages),
            }}
        if route == "/api/routines":
            return self.routine_snapshot()
        if route == "/api/cron/jobs":
            return self.routines
        if route == "/api/hermes/fork-runtime/check":
            return self.backend_check(params)
        raise ValueError("unsupported_request")

    def backend_check(self, params):
        """The backend release check: offered, staging through its phases, selected, cut over."""
        if log := os.environ.get("PARITY_REFRESH_LOG"):
            with Path(log).open("a", encoding="utf-8") as stream:
                print(params["channel"], file=stream)
        channel = params["channel"]
        if channel not in {"beta", "stable"}:
            raise ValueError("invalid channel")
        build = "b" * 40 if channel == "beta" else "20261211.0715-" + "b" * 12
        job = self.backend_job
        if job is not None and job["state"] == "running" and job["action"] == "stage":
            self.stage_polls += 1
            if self.stage_polls == 2:
                job["phase"] = "installing"
            elif self.stage_polls > 3:
                job["state"] = "done"
                self.backend_staged = True
        elif job is not None and job["state"] == "running":
            self.cutover_polls += 1
            if self.cutover_polls > 2:
                if self.cutovers == 1:
                    job.update(state="failed", error="The updated backend did not start correctly, "
                               "so the previous version was restored.",
                               log=["systemctl --user start hermes-gateway.service hermes-dashboard.service",
                                    "Verify: hermes-gateway.service is not running the selected build",
                                    "The new services did not verify. Restoring the previous ones."])
                else:
                    job["state"] = "done"
                    self.backend_updated = True
        if self.backend_updated:
            return {"current": build, "selected_commit": "b" * 40, "running_commit": "b" * 40,
                    "running_version": "0.15.0", "available": None, "handoff_required": False,
                    "message": "The running backend matches the Pantheon release.", "job": job}
        if not self.backend_staged:
            return {"current": None, "selected_commit": None, "running_commit": "a" * 40,
                    "running_version": "0.14.2", "available": build, "commit": "b" * 40,
                    "handoff_required": False, "message": "A release is available.", "job": job}
        return {"current": build, "selected_commit": "b" * 40, "running_commit": "a" * 40,
                "running_version": "0.14.2", "available": None, "handoff_required": True,
                "message": "The release is selected.", "job": job}

    def routine_snapshot(self, action=None):
        # Only the explicit routines journey supplies this synthetic profile.
        file = self.quota_log_path.with_name("routines.json") if self.quota_log_path else None
        snapshot = (json.loads(file.read_text(encoding="utf-8-sig")) if file and file.exists()
                    else {"routines": [], "items": []})
        for row in self.routines:
            snapshot["routines"].insert(0, {
                "id": row["id"], "name": row.get("name") or "Untitled", "schedule": row["schedule"],
                "source": "cron", "state": "active", "mode": "script" if row.get("no_agent") else "agent",
                "notify": row.get("routine_notify", "changes"), "lifetime": row.get("routine_lifetime", "review"),
                "history": [],
            })
        snapshot["needs_you_count"] = sum(bool(row.get("needs_you")) for row in snapshot["routines"])
        if action is None:
            return snapshot
        if not file or file.with_suffix(".offline").exists():
            raise ValueError("Routine service is unavailable")
        verb, key = action["action"], action["id"]
        if verb == "dismiss":
            snapshot["items"] = [item for item in snapshot["items"] if item["id"] != key]
        else:
            row = next(r for r in snapshot["routines"] if r["id"] == key)
            if verb in ("pause", "resume"):
                row["state"] = "paused" if verb == "pause" else "active"
            elif verb == "run":
                row["state"] = "running"
            elif verb == "edit":
                if not action["value"].startswith("every "):
                    raise ValueError("invalid_params")
                row.update(schedule=action["value"], schedule_text=action["value"])
            elif verb in ("notify", "lifetime"):
                row[verb] = action["value"]
            elif verb == "care":
                row["care"]["enabled"] = action["value"] == "on"
            else:
                raise ValueError("Unknown fixture action")
        tmp = file.with_suffix(".writing")
        tmp.write_text(json.dumps(snapshot), encoding="utf-8")
        tmp.replace(file)
        return snapshot

    def http_post(self, route, params):
        if route == "/api/routines/action":
            return self.routine_snapshot(params)
        if route == "/api/audio/transcribe":
            import base64
            audio = base64.b64decode(params["data_url"].split(",", 1)[1], validate=True)
            if not audio.startswith(b"RIFF") or params["mime_type"] != "audio/wav":
                raise ValueError("invalid audio")
            if self.quota_log_path and self.quota_log_path.with_name("transcribe-refuse").exists():
                raise TranscriptionRefused(TRANSCRIPTION_REFUSAL)
            return {"ok": True, "transcript": "Synthetic dictated text"}
        if route.startswith("/api/git/"):
            return self.rightbar_post(route, params)
        if route == "/api/hermes/fork-runtime/stage":
            build = "b" * 40 if params["channel"] == "beta" else "20261211.0715-" + "b" * 12
            if params["build"] != build:
                return {"ok": False, "moved": True, "build": build, "message": "Checking again."}
            if self.backend_staged:
                return {"ok": True, "build": build}
            if self.backend_job is None or self.backend_job["state"] != "running":
                self.stage_polls = 0
                self.backend_job = {"action": "stage", "build": build, "state": "running",
                                    "phase": "downloading"}
            return {"ok": True, "build": build}
        if route == "/api/hermes/fork-runtime/update":
            if self.backend_busy > 0:
                self.backend_busy -= 1
                return {"ok": False, "waiting": True, "message": "Waiting for active work to finish",
                        "active": ["Refactor the sidebar (agent turn)", "Nightly digest (cron)"]}
            if self.backend_updated:
                return {"ok": False, "message": "The backend is already up to date."}
            build = "b" * 40 if params["channel"] == "beta" else "20261211.0715-" + "b" * 12
            if params["build"] != build:
                return {"ok": False, "message": "The selected backend release changed. Check again."}
            if self.backend_job is None or self.backend_job["state"] != "running":
                self.cutovers += 1
                self.cutover_polls = 0
                self.backend_job = {"action": "cutover", "build": build, "state": "running"}
            return {"ok": True, "build": self.backend_job["build"]}
        if route != "/api/cron/jobs":
            raise ValueError("unsupported_request")
        routine = {"id": f"routine-{len(self.routines) + 1}", "enabled": True,
                   "schedule_display": params["schedule"], **params}
        self.routines.append(routine)
        if self.quota_log_path and self.quota_log_path.with_name("routines.json").exists():
            self.quota_log_path.with_name("created.json").write_text(json.dumps(params), encoding="utf-8")
        return routine

    def config(self, method, params):
        key = params.get("key")
        if method == "config.get" and set(params) == {"key"}:
            values = {"approvals.mode": {"value": self.approval_mode}, "reasoning": {"value": "medium"},
                      "agent.talk_like_me": self.writing_style()}
            if key in values:
                return values[key]
        if method == "config.set" and set(params) == {"key", "value"}:
            value = params["value"]
            if key == "agent.talk_like_me" and type(value) is bool:
                self.talk_like_me = value
                return {"key": key, **self.writing_style()}
            if key == "approvals.mode" and value in {"manual", "smart", "off"}:
                self.approval_mode = value
                return {"key": key, "value": value}
            raise ValueError("invalid params")
        raise ValueError("unsupported_request")

    def writing_style(self):
        return {"value": self.talk_like_me, "prompt": "- Use natural contractions." if self.talk_like_me else ""}

    def submit(self, sid, p):
        key = (sid, p["input_id"])
        if key in self.inputs:
            return self.inputs[key]
        row = self.sessions[sid]
        if row["running"] or not p["text"].strip():
            raise ValueError("session_busy")
        row["generation"] += 1
        row["running"] = True
        text = p["text"]
        sent = self.r5_before_turn(sid, row, p)
        self.append_message(sid, "user", sent)
        if sent != text:
            row["messages"][-1].update(original_text=text, enhanced=True)
        if len(row["messages"]) == 1:
            row["title"] = text if self.parity else text[:60]
        receipt = {"status": "started", "authority_epoch": 1,
                   "execution_generation": row["generation"],
                   "ref": {"profile_id": PROFILE, "session_id": sid}}
        self.inputs[key] = receipt
        spoken = self.voice is not None and p.get("surface") == "voice-live"
        if spoken:
            assert sid == self.voice.session
            self.voice.record("submit", text=text, context=p.get("voice_context"),
                              interrupted=p.get("interrupted"), route_override=p.get("voice_turn"))
        if os.environ.get("PARITY_MEDIA_ONLY") == "1":
            self.quota_log_path.with_name("sent-media.json").write_text(json.dumps(p.get("attachments", [])))
        self.event(sid, "message.start", {"text": text, "submission_id": p["input_id"]})
        if os.environ.get("PARITY_TURN_RETRY_ONLY") == "1" and text.startswith("Check the fixture"):
            surface = {"kind": "subscription_exhausted",
                       "sentence": "Claude Work has used its limit for this window.",
                       "alternatives": [{"route": "claude-backup", "label": "Claude Backup", "model": "mock-model"}]}
            self.append_message(sid, "assistant", surface["sentence"])
            row["messages"][-1].update(display_kind="failed_turn", display_metadata={"error_surface": surface})
            row["running"] = False
            self.event(sid, "message.complete", {"status": "error", "text": None, "error_surface": surface})
        elif (self.rounds and self.rounds.submit(sid, text)) or (self.genui_app and self.genui_app.submit(sid, text)) \
                or self.goal.submit(sid, text) or submit_home_task(self, sid, text) or submit_activity(self, sid, text) or self.five.submit(sid, text) or self.pm.submit(sid, text):
            pass
        elif self.session_canvas and sid == CANVAS_CHAT and text == CANVAS_PROMPT:
            part = f"Here is the launcher preview.\n\nMEDIA:{CANVAS_MEDIA}\n"
            self.canvas_pending = sid, part
            self.event(sid, "message.delta", {"text": part, "offset": 0})
        elif self.parity and text == self.parity["prompt"]:
            partial, tail, code = (self.parity[key] for key in ("partial", "tail", "code"))
            self.event(sid, "message.delta", {"text": partial, "offset": 0})
            suffix = f"\n\n{tail}\n\n```sh\n{code}\n```"
            if os.environ.get("PARITY_NATIVE_PROBE_ONLY"):
                suffix = f"\n\n{tail}\n\n::parity"
            self.held = sid, partial, suffix
        elif spoken and text == "Fixture terminal":
            self.append_message(sid, "assistant", "Voice receipt recovered.")
            row["running"] = False
            receipt.update(status="terminal", outcome="completed", admission_id=p["input_id"])
        elif spoken and text == "Fixture continuity":
            self.held_voice_task = sid
            self.event(sid, "tool.start", {"name": "fixture_check", "args": "fixture private tool arguments"})
        elif text.casefold() == "fixture approval":
            prompt = {"kind": "approval", "prompt_id": p["input_id"],
                      "command": "Render synthetic release notes", "choices": ["once", "deny"],
                      "execution_generation": row["generation"]}
            row["prompts"].append(prompt)
            self.event(sid, "approval.request", prompt)
        elif text.casefold() == "fixture clarify":
            prompt = {"kind": "clarify", "prompt_id": p["input_id"],
                      "question": "Which synthetic target?", "choices": ["Draft", "Preview"],
                      "execution_generation": row["generation"]}
            row["prompts"].append(prompt)
            self.event(sid, "clarify.request", prompt)
        elif text.casefold() == "fixture transcript thinking":
            stream_transcript_thinking(self, sid)
        elif text.casefold() == "fixture transcript stream":
            self.held_long = sid, self._long_stream_reply(text) * 3
        elif text == "Review the release notes today":
            # Canonical desktop emits session.info before the first turn finishes.
            row["title"] = "Release notes review"
            self.event(sid, "session.info", {"title": row["title"], "running": True})
            self.event(sid, "session.info", {"title": None, "running": True})
        elif self.long_mode and text.casefold() != "fixture hold":
            self.held_long = sid, self._long_stream_reply(text)
        elif text.casefold() != "fixture hold":
            self.complete(sid, f"Fixture reply: {text}")
        return receipt

    def release_voice_task(self):
        if self.held_voice_task is None:
            return
        release = self.voice.log.with_name("voice-finish-task")
        if release.exists():
            release.unlink()
            sid = self.held_voice_task
            self.held_voice_task = None
            self.complete(sid, CONTINUITY_RESULT)
            self.voice.record("fixture_task_finished")

    def release_stream(self):
        self.pm.release()
        if self.canvas_pending is not None and self.canvas_media_delivered:
            sid, part = self.canvas_pending
            self.canvas_pending = None
            self.canvas_media_delivered = False
            gate = self.quota_log_path.with_name("session-canvas-live.hold")
            deadline = time.monotonic() + 20
            while gate.exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            if gate.exists():
                raise TimeoutError("session canvas stream gate was not released")
            rest = (f"\nThe preview is followed by these notes.\n\n"
                    f"MEDIA:{CANVAS_DENIED}\n\n```text\n{CANVAS_LITERAL}\n```")
            text = part + rest
            self.event(sid, "message.delta", {"text": rest, "offset": len(part)})
            final_row_id = self.append_message(sid, "assistant", text)
            self.finish_reply(sid, text, "complete", final_row_id)
        if self.held_stop is not None:
            sid, gate = self.held_stop
            self.held_stop = None
            gate.with_suffix(".received").touch()
            deadline = time.monotonic() + 20
            while gate.exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            self.complete(sid, "", "interrupted")
        if release_transcript_thinking(self):
            return
        if self.held_long is not None:
            sid, text = self.held_long
            self.held_long = None
            chunk_size = 50
            interval = 1.0 / 40.0
            utf16_offset = 0
            for start in range(0, len(text), chunk_size):
                part = text[start:start + chunk_size]
                self.event(sid, "message.delta", {"text": part, "offset": utf16_offset})
                utf16_offset += len(part.encode("utf-16-le")) // 2
                if self.quota_log_path and start + chunk_size >= 12000:
                    hold = self.quota_log_path.with_name("transcript-settlement.hold")
                    if hold.exists():
                        hold.with_suffix(".paused").touch()
                        deadline = time.monotonic() + 30
                        while hold.exists() and time.monotonic() < deadline:
                            time.sleep(0.03)
                        if hold.exists():
                            raise TimeoutError("transcript settlement gate was not released")
                if start + chunk_size < len(text):
                    time.sleep(interval)
            final_row_id = self.append_message(sid, "assistant", text)
            self.finish_reply(sid, text, "complete", final_row_id)
            return
        if self.held is None:
            return
        sid, partial, rest = self.held
        self.held = None
        gate = os.environ.get("HERMES_GPUI_STREAM_GATE")
        if gate:
            deadline = time.monotonic() + 30
            while not Path(gate).is_file() and time.monotonic() < deadline:
                time.sleep(0.03)
            if not Path(gate).is_file():
                raise TimeoutError("fixture stream gate was not released")
        text = partial + rest
        self.event(sid, "message.delta", {"text": rest, "offset": len(partial.encode("utf-16-le")) // 2})
        final_row_id = self.append_message(sid, "assistant", text)
        self.finish_reply(sid, text, "complete", final_row_id)

    def control(self, method, sid, p):
        if sid not in self.subscriptions:
            raise ValueError("permission_denied")
        row = self.sessions[sid]
        if p["execution_generation"] != row["generation"]:
            raise ValueError("stale_generation")
        if method == "session.interrupt":
            if self.voice and self.voice.session == sid:
                self.voice.record("agent_interrupt", generation=row["generation"])
                if self.held_voice_task == sid:
                    self.held_voice_task = None
            row["prompts"].clear()
            if self.quota_log_path:
                gate = self.quota_log_path.with_name("composer-stop-terminal.hold")
                if gate.exists():
                    self.held_stop = sid, gate
                    return {"execution_state": "running"}
            self.complete(sid, "", "interrupted")
            return {"execution_state": "idle"}
        prompt = next((item for item in row["prompts"] if item["prompt_id"] == p["prompt_id"]), None)
        if prompt is None or method != prompt["kind"] + ".respond":
            raise ValueError("invalid_params")
        value = p["choice" if prompt["kind"] == "approval" else "answer"]
        if value not in prompt["choices"]:
            raise ValueError("invalid_params")
        row["prompts"].remove(prompt)
        if self.voice and self.voice.session == sid:
            self.voice.record("prompt_answer", prompt_kind=prompt["kind"], value=value)
        self.event(sid, prompt["kind"] + ".settled", {"prompt_id": prompt["prompt_id"]})
        self.complete(sid, f"Fixture response recorded: {value}")
        return {"status": "resolved", "prompt_id": prompt["prompt_id"]}


def connected(instance=INSTANCE, api_origin=None):
    write({"bridge": "connected", "instance_id": instance, "profile_id": PROFILE, "api_origin": api_origin})


def dispatch(fixture, request):
    if "voice_live" in request:
        if fixture.voice is not None:
            fixture.voice.request(request, fixture.subscriptions)
            fixture.release_voice_task()
        return
    if isinstance(request.get("audio"), str) and "jsonrpc" not in request:
        # The local bridge's audio-socket channel: dictation's live words.
        for frame in fixture.voiceux.audio(request):
            write(frame)
        return
    if not {"http_get", "http_post", "http_put", "method", "native_plugin"} & request.keys():
        return
    if fixture.held_plugin_list(request):
        return
    reply = {"jsonrpc": "2.0", "id": request["id"]}
    activity_tick(fixture)
    fixture.goal.tick()
    fixture.pm.tick()
    fixture.oracle.tick()
    if fixture.rounds:
        fixture.rounds.tick()
    try:
        if "native_plugin" in request:
            reply["result"] = fixture.native_plugin(request["native_plugin"])
        elif "http_get" in request:
            reply["result"] = fixture.http_get(request["http_get"], request["params"])
        elif "http_post" in request:
            reply["result"] = fixture.http_post(request["http_post"], request["params"])
        elif "http_put" in request:
            reply["result"] = fixture.voiceux.http_put(request["http_put"], request["params"])
        elif request.get("method") in ACTIVITY_METHODS:
            reply["result"] = activity_request(fixture, request["method"], request["params"])
        else:
            reply["result"] = fixture.request(request["method"], request["params"])
    except TranscriptionRefused as refused:
        # The bridge's shape for a refused upload: the backend's reason rides in data.detail.
        reply["error"] = {"code": 400, "message": "transcription_failed", "data": {"detail": str(refused)}}
    except ValueError as error:
        # A lane may carry the exact wire error it stands for (e.g. an owner's -32601).
        reply["error"] = getattr(error, "rpc_error", None) or {"code": 4001, "message": str(error)}
    write(reply)
    fixture.release_stream()


def socket_bridge(port):
    import threading
    from websockets.exceptions import ConnectionClosed
    from websockets.sync.client import connect

    with connect(f"ws://127.0.0.1:{port}/api/ws", proxy=None, open_timeout=12) as socket:
        def forward():
            try:
                for line in sys.stdin:
                    socket.send(line)
            except ConnectionClosed:
                return
            socket.close()

        connected()
        threading.Thread(target=forward, daemon=True).start()
        for frame in socket:
            write(json.loads(frame))


def main():
    args = sys.argv[1:]
    fixture = Fixture("--first-run" in args, long_mode="--long" in args)
    failure_gate = os.environ.get("HERMES_GPUI_STARTUP_FAILURE")
    if fixture.parity and failure_gate and Path(failure_gate).is_file():
        write({"bridge": "fixture_startup_error",
               "reason": f"{fixture.parity['error']}\n{fixture.parity['errorDetail']}"})
        return
    if fixture.parity and (port := os.environ.get("HERMES_GPUI_FIXTURE_SOCKET_PORT")):
        socket_bridge(int(port))
        return
    connected(fixture.instance, fixture.revive.screen.origin if fixture.revive.screen else None)
    features = []
    if fixture.active_chats:
        features.extend(("active_chats", "session_latest"))
    if os.environ.get("PARITY_VOICEUX_ONLY") == "1":
        features.append("voice_auto_engine")
    if os.environ.get("PARITY_ROUTINES_ONLY") == "1":
        features.append("routines_needs_you")
    if os.environ.get("PARITY_TURN_RETRY_ONLY") == "1":
        features.append("retry_with")
    if os.environ.get("PARITY_MEDIA_ONLY") == "1":
        features.append("media_input_modes")
    if features:
        write({"jsonrpc": "2.0", "method": "event", "params": {
            "type": "gateway.ready", "payload": {"features": features}}})
    if fixture.active_chats or os.environ.get("PARITY_ROUTINES_ONLY") == "1":
        pending = b""
        while True:
            if fixture.active_chats:
                fixture.active_chats.tick()
            elif fixture.quota_log_path:
                need = fixture.quota_log_path.with_name("routine-needs-event.json")
                if need.exists():
                    payload = json.loads(need.read_text(encoding="utf-8"))
                    need.unlink()
                    write({"jsonrpc": "2.0", "method": "event", "params": {
                        "type": "routines.needs_you", "payload": payload}})
            if not select.select([sys.stdin], [], [], 0.05)[0]:
                continue
            chunk = os.read(sys.stdin.fileno(), 65536)
            if not chunk:
                break
            *lines, pending = (pending + chunk).split(b"\n")
            for line in lines:
                dispatch(fixture, json.loads(line))
    else:
        for line in sys.stdin.buffer:
            dispatch(fixture, json.loads(line))


if __name__ == "__main__":
    main()
