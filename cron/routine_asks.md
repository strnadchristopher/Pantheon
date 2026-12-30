# Asking for help from a routine script

A script-only routine (`no_agent` + `script`) can tell the person what it needs by printing one
line per ask on stdout:

```
PANTHEON_ASK {"key": "new-port", "subject": "Time for a new qBittorrent port", "body": "Get one from Windscribe.", "actions": [{"label": "Open Windscribe", "url": "https://windscribe.com/myaccount"}, {"label": "Check again", "run": true}]}
```

- `subject`: the action, in plain words and sentence case, 80 characters at most.
- `body`: what to do, in one or two short sentences.
- `key`: stable name for this condition. The same key is one notification, not one per run.
- `actions` (optional, up to 3): `{"label", "url"}` opens a web page; `{"label", "run": true}` runs
  the routine again (for "I did it, check again").

Rules:

- A run that prints an ask is not a failed run, whatever its exit code. The ask is the notice; the
  rest of the output stays in the routine's history and is not delivered.
- A later run that finishes without printing that key clears the ask by itself. A run that fails
  without printing it leaves the ask open.
- Still-open asks remind at most once per `cron.routine_ask_remind_hours` (default 24, 0 = never).
- Copy is checked by `cron/plain_notice.py`: no routine slugs, exit codes, raw output, or words like
  "failed" or "error". Copy that does not pass is replaced by a plain fallback that names the routine
  and points at its page.

Python:

```python
import json
print("PANTHEON_ASK " + json.dumps({"key": "new-port", "subject": "Time for a new qBittorrent port",
                                     "body": "Get one from Windscribe."}))
```

Shell:

```sh
echo 'PANTHEON_ASK {"key":"relogin","subject":"Log in to X again","body":"The bookmarks export needs a fresh sign-in."}'
```
