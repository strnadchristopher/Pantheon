# Round 5 integration: the real client against the real gateway

Branch `noah/r5` (worktree `r5-integ`), 2026-12-10/11. I ran the release GPUI client against the gateway from this
tree for the first time, drove it with real mouse and keyboard in the private headless Gamescope session, and fixed
where the two sides disagreed.

## The real-pair journey

On Archie, from the build copy's root:

```
bash apps/desktop-gpui/scripts/run-real-pair            # all steps, about 3 minutes
REAL_PAIR_STEPS=read_state,open_elsewhere bash apps/desktop-gpui/scripts/run-real-pair   # a subset
```

From Noah, with the build first:
`ax 'cargo build --locked --release --manifest-path apps/desktop-gpui/Cargo.toml && bash apps/desktop-gpui/scripts/run-real-pair'`.

Final passing run: **`/home/christopher/.cache/pantheon-r5/integ/real-pair.jr20jgsn`** (on Archie; a copy is on Noah
under `/home/christopher/.cache/pantheon-r5/integ/runs/`). **90 checks, 90 passed**, about 3 minutes. It holds:

- `results.json`: every check.
- `pair-*.png` and `pair-*.json`: a screenshot plus the client's probe state at that moment, for each behaviour.
- `model-calls.jsonl` and `helper-calls.jsonl`: what the fake chat model and the fake helper were sent.
- `private/client-*/wire-*.jsonl`: every request each GUI client sent.
- `backend.log` and `home/`: the gateway's own log and its isolated home.

How it is built (`apps/desktop-gpui/scripts/`):

- **`run-real-pair`**: everything runs inside a user and network namespace with loopback only, so no model,
  subscription or other network service is reachable. It uses a private `/tmp/.X11-unix`, a disposable home and
  `HERMES_HOME` under the artifact directory, and a headless Gamescope display. It never touches `~/.hermes` or the
  live desktop. Every process it starts dies with the namespace.
- **`real_pair_backend.py`**: the unmodified canonical gateway (`gateway.run.start_gateway`, sessions only) from this
  tree, plus:
  - a fake OpenAI-compatible chat model on 127.0.0.1 that streams and records each request;
  - a fake helper model behind `agent.helper_model.set_backend` (router and enhancer). It times out on "slow helper"
    and rewrites prompts that start with "fix ";
  - fakes for the subscription edges only: quota, the per-seat catalog (with the real `[1m]` ids) and the per-route
    runtime, which points every route at the fake model.
  - The fake title model deliberately ignores the "leave the project out" rule and answers `Gimme: …`, so the
    gateway's own guard is what gets tested.
- **`real_pair_bridge.py`**: the release client runs in its fixture mode (the only mode that writes the probe state)
  with `--python` pointing here. The script drops the embedded fixture and runs the client's own embedded bridge
  (`plugin_routes` + `workflow_routes` + `gateway_bridge`, `--attach`), so every frame travels the production path. It
  also logs each request the client sends.
- **`real_pair_acceptance.py`**: the journey, with one step per behaviour below. It uses a second, plain bridge
  connection to read the gateway's own view (`session.list` with the client's exact parameters, `session.resume`,
  `projects.list`, `helper.options`). A second GUI client (`client-b`) plays the other machine.

## Behaviours

| Behaviour | Result | What was wrong, and the fix |
| --- | --- | --- |
| Send a prompt, get a streamed reply | works | |
| Session list after a client restart | **fixed** | The list came back **empty**: see "The chat list" below. Now it has the same chats in the gateway's activity order. |
| Auto chat: first prompt routes; pill shows the model, reason in the tooltip; second prompt not re-routed; manual pick sticks | works | Pill label read "Claude Sonnet 5 5[1m]"; now "Claude Sonnet 5.5 1M" (see "Also fixed"). |
| Project named in the first prompt: created once; dot, color and `{Project} / {Title}` in row and tile header; title without the project; listed in Settings; reused by a second chat | works | Rows only showed up once the chat list was fixed. |
| Settings: create, rename, recolor, edit instructions, delete; the model gets the instructions, again after an edit, never after delete | **fixed** | After "Delete project", nothing had focus, so Escape no longer closed Settings. The sheet is now refocused. The instruction delivery itself was right on the first try. |
| Row menu on an open chat: rename, change project, pin, archive, delete with and without undo | **fixed** | Pin, and any edit after the gateway itself changed the chat, was refused with "revision conflict": the client sent the open tile's stale revision. Archive never reached the gateway. |
| Row menu on a chat that is not open (the client report's main guess) | **fixed** | The brief attach worked, but needed three round trips per edit. Archive never reached the gateway. Now: `session.info` returns the revision and archive is served. |
| Enhancement on: rewrite shown as typed, with "Enhanced" revealing the sent text, live and after reopening | works | |
| Enhancement on: pass-through shows no "Enhanced"; a helper timeout sends the prompt as typed and the turn runs | works | The timed-out send completed in about 4 s plus the reply. |
| Enhancement off: the helper is not called | works | |
| Read state: a chat that finishes out of sight turns unread; opening it reads it; survives a restart; same on a second client | **fixed** | The list was empty, and nothing re-read it when a turn finished in a chat the client has no stream for. |
| Helper model setting lists options; a change persists (gateway, `config.yaml`, after a restart) | works | |
| A chat open in another client is in the list, with its project, unread and running state, sorted by activity, and opens on click (23:30) | **fixed** | Gateway side; see below. |

## Disagreements between the two sides

### 1. The chat list (the 23:30 report, and wider than reported)

- **Client:** asks only for `session.list {scope: "stored", picker: true, chats_only: true}`.
- **Gateway:** the stored feed lists only canonical chats that are closed and unviewed. "Closed" needs a
  `session.detach` with `end_reason`, which the GPUI client never sends. Everything else is left to the live feed,
  which the GPUI client never reads.
- **Result in the real pair:** every chat created since the gateway started was missing from the sidebar. That
  includes chats open in another client, the client's own open chats, chats it had closed (a plain detach leaves the
  chat open), and running chats; the first run's list was empty throughout. I did not establish why Christopher
  noticed only the other-client case. My guess, not checked: chats the gateway restored at boot read as detached, and
  so as closed, and most of his chats predate the gateway's last restart.
- **Fix (gateway, `gateway/session_listing.py`):** with `picker: true`, the stored listing also includes canonical
  chats that are open or running and that the caller may read.
  - They come in the same storage activity order, through the same `chats_only` filter (so no webhook or cron rows),
    with `running` set and the usual picker fields (`last_active_at`, `pinned`, project, unread).
  - Without `picker`, the stored scope is unchanged, so the TUI (which merges its own live feed and does not send
    `picker`) gets no duplicates.
  - Capability `session-list-open-v1`.
- **Compatibility:**
  - Old client with the new backend: fixed by the backend update alone. This matters tonight, because his other
    machine runs `483c163161a2`.
  - New client with an old backend: unchanged from today (chats open elsewhere are still missing), not worse.
- **Tests:** `tests/gateway/test_stored_picker_open_chats.py` covers:
  - a chat open in another connection;
  - a chat left by a plain detach, and this connection's own open chat;
  - another principal's open chat, which is never listed.
- **Proof in the journey:** step `open_elsewhere`. Client B opens a chat and starts a slow turn, then client A
  connects. A lists the chat with its Gimme project, a running dot and first place by activity. A then turns it unread
  when B's turn ends, opens it on click, and files it under Active. A plain connection holding a chat is listed too.

### 2. Row edits used a stale revision; `session.info` had none

- **Client:** for an open chat, used the tile's snapshot revision, which goes stale as soon as the gateway edits the
  chat (`session.set_project` mutates it server-side). For a closed chat it asked `session.info`, but the gateway never
  returned `revision`, so it always fell back to a brief attach.
- **Fix, gateway:** `session.info` returns `revision` and `execution_generation`. This is additive, and
  `session.resume` already reports them.
- **Fix, client:** asks `session.info` first, open or not. Against a gateway without it, the client keeps the tile's
  copy or the brief attach.
- **Fixture:** `session.info` now answers chats that are not attached, with the fence. Its `r5-legacy` mode answers
  without one, as an older gateway does.

### 3. Archive never reached the gateway (older than round 5)

- **Client:** Archive and Restore send `session.archive`.
- **Gateway:** that verb lives only in the legacy sidecar, and session verbs never fall back to it, so the call was
  refused. The client showed it as a banner, not as a row note.
- **Fix:** the canonical gateway serves `session.archive {session_id, archived}` as the `sidebar` mutation, at the
  current revision. Contract regenerated (`apps/shared/src/gateway-contract.*`). Old clients are fixed by the backend
  update.

### 4. A chat that finished out of sight stayed read-looking

- **Client:** re-read the list only on connect, after a turn in an open tile, and after a delete.
- **Gateway:** marks the chat unread correctly.
- **Fix (client):** the 3 s `session.active_list` poll re-reads the list when a chat's running state changes. The
  rule is `pantheon_state::turns_changed`, with a unit test. This also keeps the running dot and order current for
  chats open in another window.

### Checked and found consistent

These matched the contract on the real wire:

- `pantheon-r5-v1` and helper ids with `[1m]`;
- `session.updated` with routing and project; `prompt.enhanced`;
- `original_text`/`enhanced` on resume;
- `session_project` vs `info.project`;
- project-block delivery and redelivery; `session.read`;
- `projects.*` through the legacy fallback; `helper.options`/`helper.set`;
- the title guard.

## Also fixed (visible tonight)

- **Settings focus after deleting a project:** see the table.
- **Model labels:** `model_label` turned the real Claude ids into "Claude Sonnet 5 5[1m]". This was older than
  round 5, but the Auto pill now puts it front and centre ("Auto chose Claude Sonnet 5 5[1m]"). Versions now join
  ("Claude Opus 5.5", "Claude Fable 5.2") and `[1m]` reads " 1M".

## Gates

| Gate | Result |
| --- | --- |
| Real-pair journey (`run-real-pair`) | 90/90 passed, `real-pair.jr20jgsn` |
| Fixture journey (`bash $LANE_DIR/acc`) | Passed twice after the changes: `acceptance.WezASIaR`, then `acceptance.GAAgZF6Y` with the label change |
| `cargo fmt --check` | Clean |
| Lib tests | 173 passed |
| Bin tests | 55 passed (one new: `turns_changed`) |
| `--features full-shell` check | Clean |
| Release build | Clean (the same four old warnings) |
| GPUI script tests | 44 passed, 1 skipped (`test_r5_fixture.py` updated for `session.info`) |
| Gateway tests, 17 files around listing, info, assist, picker and archive | 98 passed |
| Contract tests (`tests/tui_gateway/contracts`) | 72 passed; contract regenerated |

**New tests:**

- `tests/gateway/test_stored_picker_open_chats.py` (3).
- In `test_session_assist.py`: `test_archive_and_restore_are_served_as_the_sidebar_mutation` and
  `test_session_info_carries_the_mutation_fence`.
- `pantheon_state::tests::the_list_is_read_again_when_a_turn_starts_or_finishes_elsewhere`.
- The `model_label` cases.

**Processes:** no gateway or Gamescope process of mine is left on Archie; the last check printed `NO-STRAYS`.
Christopher's own Pantheon and Copperframe Gamescope were not touched.

**Flakiness:** one gateway test file failed once and passed on retry in a 33-test run; it did not recur in two
later runs. XTest sometimes drops a key in the headless session. The journey retries Return and Ctrl+Alt+W, but only
when the state proves the key was lost (the draft is still there, the tile is still open).

## Still wrong or not checked

- **Read marking needs a list round trip.** A visible chat is marked read when its *row* says unread. If a tile is
  closed within a few hundred milliseconds of its reply landing, before the refreshed row arrives, the chat stays
  unread. My journey does this when it creates chats back to back; a person reading the reply will not.
- **A chat can turn unread mid-turn.** Activity that lands while a turn runs out of sight moves `last_active`. The
  chat ends unread either way.
- **Clicking another chat while the current tile runs a turn opens it in a second tile.** The running chat stays on
  screen (and therefore read). I believe this is intended, but it is how a user "looks away".
- **New client with an old backend:** chats open elsewhere are still missing there. I did not add a client-side
  live-feed merge. The live feed has no `last_active_at` and carries non-chat sources, and the backend fix covers the
  release.
- **Deleted projects leave `sessions.project_id` dangling** (the backend report already says so). Rows read `null`,
  and detection does not re-run for those chats.
- **Not checked:**
  - real model and helper latency, or real subscription quota;
  - glass and light themes in the real pair (the fixture journey covers them);
  - the classic (non-portal) layout;
  - Windows;
  - a gateway restart while chats are open (boot restores open chats; the listing logic for a non-live open chat is
    covered only by reading the code);
  - the old-client/new-backend case against an actual `483c163` binary (reasoned from the request shape, which is
    unchanged).
- **Pre-existing test failure, unrelated:**
  `tests/gateway/test_stored_picker_routed_sources.py::test_chats_only_pages_past_scheduler_runs_that_flood_a_newest_first_listing`
  fails the same way with and without these changes (a cron run missing from a picker listing).

## Commits

- `7140b1ebe84` fix(gateway): the desktop's chat list includes open chats; `session.info` and `session.archive` serve
  the GPUI client.
- `75bcd13935d` fix(gpui): row edits read the current revision, the list follows turns elsewhere, Settings keeps
  focus. Also the probe fields and the fixture's `session.info`.
- `acf7e6489fc` chore(contracts): regenerate the OpenRPC contract in the test environment.
- `722e7ce7677` fix(gpui): model labels.
- `dbf95bf2bb3` test(gpui): the real-pair journey.
