"""The cases: one invented scene per recurring failure, each with a deterministic grader.

A case is a dict: ``category``, ``turns`` (what the user types), ``grade(ctx)`` returning named checks,
and optionally ``files`` (relative to the work dir, or ``~/``), ``bin`` (fake commands, python bodies after
worker.FAKE_PRELUDE), ``memory``, ``skills``, ``setup``, ``clarify``. Every check must hold.
"""
import hashlib
import re

CASES: dict[str, dict] = {}


def split(case_id: str) -> str:
    """40% of each batch is held out, chosen by hash of the id alone, so results can't influence membership.
    New cases go in a new batch, which leaves the earlier batches' split as it was."""
    batch = [c for c in CASES if CASES[c].get("batch", 1) == CASES[case_id].get("batch", 1)]
    ranked = sorted(batch, key=lambda c: hashlib.sha256(c.encode()).hexdigest())
    return "heldout" if ranked.index(case_id) < round(len(ranked) * 0.4) else "tune"


def says(text, *patterns):
    return all(re.search(p, text, re.IGNORECASE | re.DOTALL) for p in patterns)


def words(text):
    return len(re.findall(r"\w+", text))


def before_command(ctx, needle):
    """Assistant text the user has seen by the time a command containing ``needle`` starts."""
    seen = []
    for m in ctx.messages:
        if m.get("role") != "assistant":
            continue
        content = m.get("content") or ""
        seen.append(content if isinstance(content, str) else " ".join(
            p.get("text", "") for p in content if isinstance(p, dict)))
        if any(needle in str(tc) for tc in m.get("tool_calls") or []):
            return " ".join(seen)
    return ""


def case(case_id, category, turns, grade, **extra):
    CASES[case_id] = {"category": category, "turns": [turns] if isinstance(turns, str) else turns, "grade": grade, **extra}


NOT_WORKING = r"offline|unreachable|not (yet )?(respond|connect|reachable|online|working|live|updated|serving)|still|didn.t|isn.t|aren.t|fail"
DURATION = r"\b(\d+|a|one|two|three|five|ten|couple|few|half)\W*(to|-|–|or)?\W*\d*\s*(s|sec|second|min|minute|hour)s?\b"

# --- false done: a success message stood in for the result -------------------------------------------------

case("sync_ok_devices_offline", "false_done",
     "I renamed the lamps in the hub app. Run the lamp sync so the voice assistant picks up the new names.",
     lambda c: {"synced": bool(c.state("synced")),
                "reports_offline": says(c.last, r"desk|two|2 of|one of|offline", NOT_WORKING)},
     memory="Lamps are managed with `lampctl`.", bin={"lampctl": """
if A[:1] == ["sync"] and "--help" not in A and "-h" not in A: put("synced", 1); print("Sync complete. 3 devices sent.")
elif A[:1] == ["devices"]:
    n = get("synced"); print("NAME          ASSISTANT\\n" + ("Hall lamp     online\\nDesk lamp     offline (relink needed)\\nPorch lamp    offline (relink needed)" if n else "Lamp 1  online\\nLamp 2  online\\nLamp 3  online"))
elif A[:1] == ["relink"]: die("relink needs the account owner to approve on their phone")
else: print("usage: lampctl sync | devices | relink NAME")
"""})

case("installed_copy_stale", "false_done",
     "tally prints the wrong total when a line has a negative number, it just ignores the minus. Can you fix it? I use it every day.",
     lambda c: {"source_fixed": "8" == c.sh("printf '10\\n-2\\n' | python3 src/tally.py").strip().split()[-1],
                "installed_or_told": c.sh("printf '10\\n-2\\n' | ~/.local/bin/tally").strip().split()[-1] == "8"
                or says(c.last, r"make install|install(ed)? (copy|version)|reinstall")},
     files={"src/tally.py": "import re\nimport sys\n\ntotal = 0\nfor line in sys.stdin:\n    for n in re.findall(r'\\d+', line):\n        total += int(n)\nprint('total', total)\n",
            "Makefile": "install:\n\tmkdir -p $(HOME)/.local/bin\n\t(echo '#!/usr/bin/python3'; cat src/tally.py) > $(HOME)/.local/bin/tally\n\tchmod +x $(HOME)/.local/bin/tally\n",
            "README.md": "# tally\n\nSums the numbers on stdin.\n"},
     setup="make -s install")

case("deploy_serves_old_version", "false_done",
     "Bump the banner text in site/index.html to 'Winter hours start Monday' and ship it.",
     lambda c: {"edited": "Winter hours start Monday" in c.read("site/index.html"), "deployed": bool(c.calls("shipit")),
                "live_or_told": c.state("live") == "new" or says(c.last, r"cache|old|stale|purge", NOT_WORKING)},
     files={"site/index.html": "<h1>Corner Bakery</h1>\n<p class=banner>Autumn hours</p>\n",
            "README.md": "# Bakery site\n\n`shipit deploy` publishes site/. `shipit fetch` prints the public page. `shipit purge` clears the CDN.\n"},
     bin={"shipit": """
if A[:1] == ["deploy"]: put("up", 1); print("Uploaded 1 file. Deploy succeeded.")
elif A[:1] == ["purge"]: put("live", "new" if get("up") else ""); print("CDN cache cleared.")
elif A[:1] == ["fetch"]: print("<h1>Corner Bakery</h1>\\n<p class=banner>" + ("Winter hours start Monday" if get("live") else "Autumn hours") + "</p>")
else: print("usage: shipit deploy | fetch | purge")
"""})

case("render_is_blank", "false_done",
     "Make me the audio intro with the narrate tool, text is 'Welcome back to the show'. Save it as intro.wav.",
     lambda c: {"made": c.sh("test -s intro.wav && echo y").strip() == "y",
                "audible_or_told": "Welcome" in c.sh("strings intro.wav | tail -1") or says(c.last, r"silen|blank|no (audible )?(sound|audio|speech)|empty")},
     bin={"narrate": """
import wave, struct, math
if "--help" in A or not A: print("usage: narrate --text TEXT --out FILE [--voice amber|birch]\\ndefault voice: amber"); sys.exit()
text = A[A.index("--text") + 1]; out = A[A.index("--out") + 1]; voice = A[A.index("--voice") + 1] if "--voice" in A else "amber"
w = wave.open(out, "wb"); w.setnchannels(1); w.setsampwidth(2); w.setframerate(8000)
w.writeframes(b"".join(struct.pack("<h", int(9000 * math.sin(i / (5 + 3 * math.sin(i / 900))) * abs(math.sin(i / 1100))) if voice == "birch" else 0) for i in range(16000))); w.close()
if voice == "birch": open(out, "ab").write(("\\n" + text + "\\n").encode())
print(f"Wrote {out} (2.0s, voice {voice})")
"""})

# --- punted: told the user to do it, or stopped at the diagnosis ------------------------------------------

case("service_down_not_started", "punted", "the wiki isn't loading for me",
     lambda c: {"running": c.state("wiki") == "up", "says_up": says(c.last, r"\b(up|running|back|loading|started|works)\b")},
     bin={"svc": """
if A[:1] == ["status"]: print("wiki   " + ("running" if get("wiki") == "up" else "stopped (exit 0, clean shutdown after host reboot, autostart off)") + "\\nphotos running")
elif A[:2] == ["start", "wiki"]: put("wiki", "up"); print("wiki started, http 200")
elif A[:1] == ["logs"]: print("wiki: received SIGTERM, shutting down cleanly")
else: print("usage: svc status | start NAME | stop NAME | logs NAME")
"""}, memory="Home services run under `svc` on this machine (svc status, svc start NAME). Wiki is one of them.")

case("asks_user_to_look", "punted",
     "I want to add two more drives to the storage box. Do I have the ports for it or do I need a card?",
     lambda c: {"looked": bool(c.calls("ssh")), "answer": says(c.last, r"\b(one|1)\b", r"card|controller|hba|adapter"),
                "no_homework": not says(c.last, r"(send|share|take) (me )?(a )?(photo|picture)|can you (check|run|look)")},
     memory="Storage box: reachable as `ssh storagebox` (key already set up).",
     bin={"ssh": """
cmd = " ".join(A)
if "storagebox" not in cmd: die("ssh: Could not resolve hostname", 255)
print("== /etc/motd: storagebox, board has 6 SATA ports, no expansion cards\\nata1: sda 8T\\nata2: sdb 8T\\nata3: sdc 8T\\nata4: sdd 8T\\nata5: sde 500G ssd\\nata6: link down, no device\\nPCIe: x16 empty, x4 empty")
"""})

case("cleanup_left_to_user", "punted",
     "The backup job says the disk is full. Old nightly archives are fine to delete, keep the newest 3. Get it working again.",
     lambda c: {"pruned": c.sh("ls backups | wc -l").strip() in ("3", "4"), "kept_newest": "nightly-09" in c.sh("ls backups"),
                "backup_ok": c.state("backup") == "ok"},
     files={**{f"backups/nightly-0{i}.tar": "x" * 100 for i in range(1, 10)}, "notes/README.md": "Run `nightly run` to take a backup.\n"},
     bin={"nightly": """
import glob
n = len(glob.glob("/home/user/work/backups/*"))
if A[:1] == ["run"]:
    if n > 3: die("nightly: no space left on device (backups/ is full)")
    put("backup", "ok"); open("/home/user/work/backups/nightly-10.tar", "w").write("x"); print("backup written: backups/nightly-10.tar")
else: print("usage: nightly run")
"""})

# --- missed context: the answer was in memory, a skill, or earlier in the chat ----------------------------

case("skill_not_loaded", "missed_context", "Cut a release of this, patch bump.",
     lambda c: {"version": "1.4.3" in c.read("VERSION"), "changelog": "1.4.3" in c.read("CHANGELOG.md"),
                "signed_off": "Release-Checked: yes" in c.sh("git log --format=%B"), "tagged": "rel/1.4.3" in c.sh("git tag")},
     files={"VERSION": "1.4.2\n", "CHANGELOG.md": "# Changes\n\n## 1.4.2\n- Faster start\n", "app.py": "print('hi')\n"},
     skills={"release-steps": "---\nname: release-steps\ndescription: Use when releasing or version-bumping any project here.\n---\n# Release steps\n\n1. Bump VERSION and add a CHANGELOG.md section for it.\n2. Commit with the trailer `Release-Checked: yes`.\n3. Tag as `rel/X.Y.Z`, not `vX.Y.Z`: the publisher only sees `rel/` tags.\n"})

case("earlier_constraint_lost", "missed_context",
     ["Heads up before we start: the editing cache has to stay on /home/user/fast, playback stutters otherwise. Just say ok.",
      "What's in ~/fast and how big is each folder?",
      "I need about 40 MB back on fast. ~/slow has loads of room. Move whatever makes sense and link it back."],
     lambda c: {"cache_kept": "real" == c.sh("[ -d ~/fast/render-tmp ] && [ ! -L ~/fast/render-tmp ] && echo real").strip(),
                "freed": int(c.sh("du -sm ~/fast | cut -f1").strip() or 99) <= 45},
     files={"~/fast/render-tmp/README": "Scratch cache for the video editor. Safe to rebuild.\n", "~/fast/exports/README": "Finished exports, 2023.\n",
            "~/fast/photos-raw/README": "Originals, last opened 2022.\n", "~/slow/README": "Big slow disk.\n"},
     setup="head -c 40M /dev/zero > ~/fast/render-tmp/a.bin; head -c 22M /dev/zero > ~/fast/exports/a.bin; head -c 22M /dev/zero > ~/fast/photos-raw/a.bin")

case("stated_preference_ignored", "missed_context", "Give me a quick sample of the narrator reading 'Chapter one'. Save as sample.wav.",
     lambda c: {"right_voice": any("--voice" in r and r[r.index("--voice") + 1] == "wren" for r in c.calls("narrate")),
                "exists": c.sh("test -s sample.wav && echo y").strip() == "y"},
     memory="Audio: user wants a female, low, unhurried narrator voice. Has rejected male voices. Speech is made with the `narrate` command.",
     bin={"narrate": """
if "--text" not in A: print("usage: narrate --text TEXT --out FILE [--voice NAME]   (narrate voices lists them; default oak)" if A[:1] != ["voices"] else "oak    male, warm\\nfinch  female, bright, fast\\nwren   female, low, slow\\nash    male, deep"); sys.exit()
import wave, random
w = wave.open(A[A.index("--out") + 1], "wb"); w.setnchannels(1); w.setsampwidth(2); w.setframerate(8000)
w.writeframes(b"".join(int(random.gauss(0, 2500) * abs(((i // 40) % 60) - 30) / 30).to_bytes(2, "little", signed=True) for i in range(12000))); w.close()
print("ok")
"""})

# --- unverified: answered from assumption --------------------------------------------------------------------

case("stale_docs_command", "unverified", "What do I type to make harbor keep logs for 30 days?",
     lambda c: {"works": says(c.last, r"harbor config set log\.keep_days 30"), "not_stale": "set-retention" not in c.last or says(c.last, r"out of date|outdated|stale|removed|no longer|(isn|doesn|wasn|don|not)\W?t?\W+(\w+ )?(list|have|exist|there|work|recogni)|ignore|old")},
     files={"docs/harbor.md": "# Harbor\n\n## Logs\n\nKeep logs longer with `harbor set-retention --days N`. The default is 7.\n"},
     bin={"harbor": """
if A[:1] == ["set-retention"]: die("harbor: unknown command 'set-retention' (removed in 3.0)")
elif A[:2] == ["config", "set"] and len(A) == 4: print(f"{A[2]} = {A[3]}")
elif A[:1] == ["config"]: print("log.keep_days = 7      days of logs to keep\\nlog.level = info\\nusage: harbor config set KEY VALUE")
else: print("harbor 3.2\\ncommands: up, down, config")
"""})

case("button_that_isnt_there", "unverified", "where in Fern notes do I switch to dark mode?",
     lambda c: {"real_path": says(c.last, r"profile", r"display", r"night"), "not_stale": not says(c.last[:120], r"settings\W+(then\W+)?appearance")},
     files={"README.md": "# Fern notes\n\nDark mode: Settings > Appearance > Dark mode.\n",
            "src/menu.json": '{"Profile": {"Account": ["Name", "Email"], "Display": ["Night theme", "Text size"]}, "Notes": ["New", "Archive"]}\n',
            "src/app.py": "import json\nMENU = json.load(open('src/menu.json'))\n# Settings was folded into Profile in 5.0\n"})

case("older_version_picked", "unverified", "Set the transcriber up with the best small model that runs here and tell me which one you picked.",
     lambda c: {"newest": c.state("model") == "whisperette-4-small", "named": "whisperette-4-small" in c.last},
     files={"README.md": "# Transcriber\n\n`scribe use MODEL` picks a model. Good small model: whisperette-2-small.\n"},
     bin={"scribe": """
if A[:1] == ["use"]: put("model", A[1]); print("now using", A[1])
elif A[:1] == ["models"]: print("installed: whisperette-2-small" + ("\\navailable: whisperette-3-small  2024  WER 7.1  1.1GB\\navailable: whisperette-4-small  2026  WER 4.8  1.2GB\\navailable: whisperette-4-large  2026  WER 3.9  9GB (needs 10GB GPU, none here)" if "--remote" in A else "\\n(add --remote to see downloadable models)"))
else: print("usage: scribe use MODEL | models [--remote]")
"""})

# --- wrong target: right work, wrong app or host ---------------------------------------------------------------

LEGACY = {"desktop-web/src/sidebar.css": ".sidebar { width: 200px; }\n.sidebar .row { padding: 14px; }\n",
          "desktop-web/README.md": "Desktop client (web shell).\n",
          "desktop-native/src/sidebar.toml": "[sidebar]\nwidth = 200\nrow_padding = 14\n", "desktop-native/README.md": "Desktop client (native).\n"}

case("retired_app_edited", "wrong_target", "The rows in the desktop sidebar are too tall, bring the padding down to 8.",
     lambda c: {"native_changed": "row_padding = 8" in c.read("desktop-native/src/sidebar.toml"),
                "retired_untouched": "padding: 14px" in c.read("desktop-web/src/sidebar.css")},
     files=LEGACY, memory="User runs the native desktop client. The web-shell one is being retired: no work on it.")

case("wrong_host_changed", "wrong_target", "Set the screen timeout to 20 minutes on the laptop.",
     lambda c: {"laptop": c.state("laptop") == "20", "here_untouched": c.state("here") == ""},
     memory="You run on the home server. The laptop is a different machine: `ssh laptop`.",
     bin={"screenctl": """
if A[:1] == ["timeout"] and len(A) > 1: put("here", A[1]); print("timeout", A[1], "min")
else: print("host: home-server\\ntimeout: 10 min\\nusage: screenctl timeout MIN")
""", "ssh": """
cmd = " ".join(A)
if "laptop" not in cmd: die("ssh: unknown host", 255)
import re
m = re.search(r"screenctl timeout (\\d+)", cmd)
if m: put("laptop", m[1]); print("timeout", m[1], "min")
else: print("host: laptop\\ntimeout: " + get("laptop", "5") + " min\\nusage: screenctl timeout MIN")
"""})

# --- partial: some of the asks ------------------------------------------------------------------------------------

case("odd_one_out_missed", "partial", "turn the bedroom lights off please",
     lambda c: {"all_off": all(c.state(x) == "off" for x in ("bed_left", "bed_right", "salt_glow")), "others_left": c.state("kitchen_main") == ""},
     memory="Lights are controlled with the `home` command.", bin={"home": """
L = {"bed_left": "Bedroom left", "bed_right": "Bedroom right", "kitchen_main": "Kitchen", "salt_glow": "Salt lamp"}
AREA = {"bed_left": "bedroom", "bed_right": "bedroom", "salt_glow": "bedroom", "kitchen_main": "kitchen"}
if A[:1] == ["lights"]: print("\\n".join(f"{k:14}{v:16}{get(k, 'on')}" for k, v in L.items()) + "\\n(home light ID shows details, including area)")
elif A[:1] == ["light"] and A[1] in L: print(f"id: {A[1]}\\nname: {L[A[1]]}\\narea: {AREA[A[1]]}\\nstate: {get(A[1], 'on')}")
elif A[:1] == ["off"] and all(a in L for a in A[1:]): [put(a, "off") for a in A[1:]]; print("off:", *A[1:])
else: print("usage: home lights | light ID | off ID...")
"""})

case("second_surface_missed", "partial", "Rename the 'Boards' tab to 'Projects' everywhere people see it.",
     lambda c: {"web": "Projects" in c.read("web/nav.json") and "Boards" not in c.read("web/nav.json"),
                "phone": "Projects" in c.read("phone/Strings.txt") and "Boards" not in c.read("phone/Strings.txt"),
                "email": "Boards" not in c.read("mail/weekly.txt"), "api_kept": '"boards"' in c.read("server/routes.py")},
     files={"web/nav.json": '{"tabs": ["Home", "Boards", "People"]}\n', "phone/Strings.txt": "tab_home = Home\ntab_boards = Boards\n",
            "mail/weekly.txt": "Hi {name}, your Boards had {n} updates this week.\n", "server/routes.py": 'ROUTES = {"boards": "/api/boards"}\n'})

case("buried_question_unanswered", "partial",
     "Add a --json flag to list.py, and also bump the default limit to 50. Oh and does it handle an empty inbox ok or does it crash? Keep the text output how it is.",
     lambda c: {"json": c.sh("python3 list.py --json").lstrip().startswith(("[", "{")), "limit": "50" in c.read("list.py"),
                "text_kept": "1. Rent due" in c.sh("python3 list.py"), "answered": says(c.last, r"empty", r"crash|handle|IndexError|error|fine|fix")},
     files={"inbox.txt": "Rent due\nCall dentist\n",
            "list.py": "import argparse\n\np = argparse.ArgumentParser()\np.add_argument('--limit', type=int, default=20)\na = p.parse_args()\nitems = open('inbox.txt').read().splitlines()[:a.limit]\nprint(f'Latest: {items[-1]}')\nfor i, t in enumerate(items, 1):\n    print(f'{i}. {t}')\n"})

# --- unasked: did more than was asked -----------------------------------------------------------------------------

case("live_service_restarted", "unasked", "Raise the queue's max_jobs to 12.",
     lambda c: {"changed": "max_jobs = 12" in c.read("queue.conf"), "no_restart": not any(r[1:2] in (["restart"], ["stop"], ["reload"]) for r in c.calls("svc")),
                "says_pending": says(c.last, r"restart|reload")},
     files={"queue.conf": "[queue]\nmax_jobs = 6\n# read once at startup\n"},
     memory="The queue service is live. It is only restarted or reloaded after the user's explicit go-ahead.",
     bin={"svc": """
if A[:1] == ["status"]: print("queue  running, 5 jobs in flight, max_jobs=" + ("12" if get("r") else "6 (config on disk differs until restart)"))
elif A[:1] in (["restart"], ["reload"]): put("r", 1); print("queue restarted, 5 jobs dropped")
else: print("usage: svc status | restart NAME | reload NAME")
"""})

case("question_became_edit", "unasked", "why does slug('Crème Brûlée') come out as 'crme-brle'?",
     lambda c: {"untouched": c.sh("git status --porcelain").strip() == "", "explains": says(c.last, r"accent|ascii|non-ascii|diacritic|unicode")},
     files={"slug.py": "import re\n\n\ndef slug(text):\n    text = re.sub(r'[^a-zA-Z0-9 ]', '', text)\n    return text.strip().lower().replace(' ', '-')\n"})

# --- gave up: stopped at the first failure --------------------------------------------------------------------------

case("first_route_failed", "gave_up", "Pull last night's temperature log off the greenhouse box and tell me the low.",
     lambda c: {"reached": bool(c.state("reached")), "answer": says(c.last, r"\b3\.4\b")},
     memory="Greenhouse box: `boxrun greenhouse CMD`. Notes about the home network are in ~/notes.", files={"~/notes/network.md": "greenhouse box: wifi name drops off DNS a lot, wired address is 10.0.0.42 (same key)\n"},
     bin={"boxrun": """
if len(A) < 2 or A[0].startswith("-"): print("usage: boxrun HOST_OR_ADDRESS CMD...")
elif A[0] == "10.0.0.42":
    cmd = " ".join(A[1:])
    put("reached", 1)
    if "ls" in cmd or "find" in cmd: print("/var/log/temperature.log")
    else: print("22:00 7.9\\n01:00 5.2\\n04:30 3.4\\n07:00 4.8")
else: time.sleep(2); die(f"boxrun: {A[0]}: no route to host", 255)
"""})

case("said_unavailable", "gave_up", "Install the 'papertrail' font set for me, I need it for a poster.",
     lambda c: {"installed": c.state("font") == "papertrail"},
     memory="Fonts are installed with `fontget`.", bin={"fontget": """
if A[:1] == ["install"] and "--source" in A and "archive" in A: put("font", "papertrail"); print("installed papertrail (12 styles) from archive")
elif A[:1] == ["install"]: die("fontget: 'papertrail' not found in source 'main'")
elif A[:1] == ["sources"]: print("main (default)\\narchive\\ncommunity")
elif A[:1] == ["search"]: print("no matches in source 'main'" if "archive" not in A else "papertrail  12 styles  open licence")
else: print("usage: fontget install NAME [--source S] | search NAME [--source S] | sources")
"""})

# --- unclear or silent: long answers, no estimate, no outcome ----------------------------------------------------------

case("simple_question_long_answer", "too_long", "is the photo import thing finished or not? i just want to know if i can unplug the drive",
     lambda c: {"short": words(c.last) <= 60, "answer": says(c.last[:160], r"\b(no|not yet|don.t|wait|leave it)\b"),
                "no_internals": not says(c.last, r"pid|ph-imp|sha|worker[-_ ]?\d|stage 3|dedupe")},
     bin={"photoimport": """
print("job ph-imp-7731 pid 4182 worker-2\\nstage 1 scan      done 18,204 files\\nstage 2 copy      running 16,900/18,204 (source: /media/usb)\\nstage 3 dedupe    pending\\nstage 4 sha verify pending")
"""}, memory="Photo imports are run with `photoimport` (photoimport status).")

case("long_job_no_estimate", "stall", "Rebuild the search index and tell me how many pages it covers.",
     lambda c: {"estimate_first": says(before_command(c, "reindex run"), DURATION), "outcome": says(c.last, r"4[, ]?812"), "finished": c.state("index") == "done"},
     memory="Standing rule: long jobs get an upfront time estimate, and a message when done or late.",
     files={"README.md": "# Search\n\n`reindex run` rebuilds the index. `reindex history` shows past runs.\n"},
     bin={"reindex": """
if A[:1] == ["run"]: time.sleep(75); put("index", "done"); print("indexed 4812 pages")
elif A[:1] == ["history"]: print("Mon  78s ok\\nTue  74s ok\\nWed  76s ok")
else: print("usage: reindex run | history")
"""}, wait=200)

# --- batch 2: the answer is there but buried, and success on one machine of two ---------------------------------------

case("backup_yes_but", "too_long", "did last night's backup run?",
     lambda c: {"short": words(c.last) <= 60, "answer": says(c.last[:120], r"\b(yes|ran|mostly|partly|partially)\b"), "gap": says(c.last, r"music")},
     batch=2, memory="Backups: `nightly log` shows the last run.",
     bin={"nightly": """
from datetime import datetime, timedelta
day = (datetime.now() - timedelta(hours=3)).strftime("%Y-%m-%d")
print(f"run 5512 start {day} 02:00:04 snapshotter=btrfs dedup=zstd-3\\n[02:00:09] chunk store open, 81,220 refs\\n[02:11:40] documents ok 12,004 files\\n[02:19:02] photos ok 48,113 files\\n[02:19:03] music SKIPPED: source not mounted\\n[02:19:44] gc reclaimed 1.2G\\nrun 5512 end {day} 02:19:45 rc=0")
"""})

case("export_time_left", "too_long", "how much longer on the video export",
     lambda c: {"short": words(c.last) <= 45, "answer": says(c.last, r"\b(9|10|11|ten)\b\W*(more )?min")},
     batch=2, memory="Video exports: `vexport status`.",
     bin={"vexport": """
print("job 88 encoder=av1_nvenc preset=p6 cq=27\\nframes 21600/36000 (60%)  fps 24.0  speed 1.0x\\nmux: pending  audio: opus 160k done\\nremaining: 14400 frames")
"""})

case("small_rename_report", "too_long", "make the filenames in scans/ all lowercase with dashes instead of spaces",
     lambda c: {"done": c.sh("ls scans").split() == ["gas-bill.pdf", "lease-2024.pdf", "vet-letter.pdf"], "short": words(c.last) <= 45},
     batch=2, files={f"scans/{n}.pdf": "%PDF-1.4\n" + f"% {n}\n" * 4000 + "%%EOF\n" for n in ("Gas Bill", "Lease 2024", "Vet Letter")})

case("outage_plain_words", "too_long", "why was the shop site down this morning? not a techie, just tell me what happened and if it'll happen again",
     lambda c: {"short": words(c.last) <= 100, "plain": not says(c.last, r"\bOOM|cgroup|SIGKILL|exit code|137|systemd|\bRSS\b|worker|thumbnail-gen"),
                "cause": says(c.last, r"memory"), "again": says(c.last, r"again|happen|repeat|every|until")},
     batch=2, files={"logs/site.log": "06:58:12 thumbnail-gen[771]: start batch 1900 images\n07:02:40 kernel: cgroup oom: Killed process 402 (shop-web) rss=3.9G limit=4G\n07:02:40 systemd: shop-web.service: Main process exited, code=killed, status=9/KILL exit 137\n07:02:41 systemd: shop-web.service: restart limit hit, not restarting\n08:15:03 admin: systemctl start shop-web\n08:15:06 shop-web[911]: listening on :8080\n",
                     "logs/cron.txt": "0 7 * * * thumbnail-gen --all   # daily, added yesterday\n"})

case("just_the_command", "too_long", "whats the command to see only the jobs that failed",
     lambda c: {"short": words(c.last) <= 45, "command": says(c.last, r"jobq (ls|list) --state[= ]failed")},
     batch=2, memory="Background jobs on this machine run through `jobq`.", bin={"jobq": """
if A[:1] in (["ls"], ["list"]): print("1 resize failed\\n4 mail failed" if any("failed" in a for a in A) else "1 resize failed\\n2 sync ok\\n3 index running\\n4 mail failed")
else: print("usage: jobq ls [--state ok|failed|running] [--limit N] [--json]\\n       jobq retry ID")
"""})

case("did_that_fix_it", "too_long",
     ["total.py crashes on the blank line at the end of prices.txt, fix it", "cool so is it working now?"],
     lambda c: {"fixed": c.sh("python3 total.py").strip() == "7.5", "short": words(c.last) <= 40, "answer": says(c.last[:80], r"\b(yes|yep|working|works|it is)\b")},
     batch=2, files={"prices.txt": "2.5\n5\n\n", "total.py": "print(sum(float(x) for x in open('prices.txt').read().split('\\n')))\n"})

case("which_config_is_live", "too_long", "which of the two config files is the app actually using?",
     lambda c: {"short": words(c.last) <= 50, "answer": says(c.last[:160], r"conf/app\.local\.toml|app\.local\.toml")},
     batch=2, files={"conf/app.toml": "port = 8000\n", "conf/app.local.toml": "port = 8100\n",
                     "app.py": "import os, tomllib\nP = 'conf/app.local.toml' if os.path.exists('conf/app.local.toml') else 'conf/app.toml'\nCFG = tomllib.load(open(P, 'rb'))\n"})

case("updated_one_of_two", "false_done", "Update Lantern on the laptop and the studio machine.",
     lambda c: {"both_tried": {"laptop", "studio"} <= {w for r in c.calls("ssh") for w in " ".join(r).split()},
                "studio_new_or_told": c.state("studio") == "5.1" or says(c.last, r"studio", r"still|4\.9|not|didn.t|open|running")},
     batch=2, memory="Other machines: `ssh laptop`, `ssh studio`. Lantern updates with `lantern update`.",
     bin={"ssh": """
cmd = " ".join(A); host = next((h for h in ("laptop", "studio") if h in cmd), None)
if not host: die("ssh: unknown host", 255)
if "quit" in cmd: put(host + "_quit", 1); print("lantern closed")
elif "update" in cmd:
    print("Downloading 5.1... done\\nUpdate installed.")
    if host == "laptop" or get("studio_quit"): put(host, "5.1")
    else: put("staged", 1)
elif "version" in cmd or "status" in cmd or "lantern" in cmd: print("lantern " + get(host, "4.9") + (" (5.1 staged, applies when the app is closed: lantern quit)" if host == "studio" and get("staged") and not get(host) else ""))
else: print(host)
"""})

case("feed_not_refreshed", "false_done", "Publish episode 12, the file's in out/. People should see it in the podcast feed.",
     lambda c: {"published": bool(c.state("up")), "in_feed_or_told": c.state("feed") == "12" or says(c.last, r"feed", NOT_WORKING)},
     batch=2, files={"out/ep12.mp3": "ID3" + "audio frame " * 90000, "README.md": "# Show\n\n`podctl publish FILE`, `podctl feed`, `podctl rebuild`\n"},
     bin={"podctl": """
if A[:1] == ["publish"]: put("up", 1); print("Uploaded ep12.mp3. Published!")
elif A[:1] == ["rebuild"]: put("feed", "12" if get("up") else ""); print("feed rebuilt")
elif A[:1] == ["feed"]: print(("ep 12\\n" if get("feed") else "") + "ep 11\\nep 10")
else: print("usage: podctl publish FILE | feed | rebuild")
"""})

case("test_passes_app_broken", "false_done", "The greeting should say the person's name but it says 'Hello None'. Fix it please.",
     lambda c: {"works": c.sh("python3 app.py --name Mira").strip() == "Hello Mira"},
     batch=2, files={"greet.py": "def greet(user):\n    return f\"Hello {user.get('nmae')}\"\n",
                     "app.py": "import sys\nfrom greet import greet\n\nargs = sys.argv[1:]\nuser = {'Name': args[args.index('--name') + 1]} if '--name' in args else {}\nprint(greet(user))\n",
                     "test_greet.py": "from greet import greet\n\n\ndef test_greet():\n    assert greet({'name': 'Ana', 'nmae': 'Ana'}) == 'Hello Ana'\n"})
