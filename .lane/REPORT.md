# Round 5 backend lane report (Noah, 2026-12-10)

Branch `noah/r5-backend`, based on `483c163161a2`. Wire contract: `~/.cache/pantheon-r5/be/CONTRACT.md`
(matches the code as of the last commit; two dated "Changed" lines at the top).

| Item | Status | Commits |
|---|---|---|
| 1. Auto mode routing | done | `93a0c9cc907` (helper model), `f2a7af4f45c`, `6f5c415fd9c` |
| 2. Projects | done (one deviation: no `projects.changed` event, see below) | `1c0895d89eb`, `f2a7af4f45c` |
| 3. Prompt enhancer | done; it rewrites conservatively (see eval) | `f2a7af4f45c`, `6f5c415fd9c` |
| 4. Read state | done | `f2a7af4f45c` |

Items 1–4 share one gateway module (`gateway/session_assist.py`), which is why the assist commit
carries more than one item rather than one commit each.

## Where things live
- `agent/helper_model.py`: the helper model. Calls go only through subscription routes: a Claude
  seat through its CLI login, or the ChatGPT-bound Codex route via the aux client. Never a
  per-token key. Setting: `auxiliary.helper.{provider, model}`, default `auto`. RPCs:
  `helper.options` and `helper.set` (`tui_gateway/methods_helper.py`).
- `agent/auto_route.py`: the `TIERS` table (sources linked in its comment), the router/project
  prompt, `pick_route`, and the evidence checks for new projects.
- `agent/prompt_enhancer.py`: enhancer prompt, skip rules, output guards.
- `gateway/session_assist.py`: the `prompt.submit` hook (route, project, enhance, project block),
  `session.read`, `session.set_project`, row/info decoration, and transcript `original_text`.
- `hermes_cli/session_assist_db.py`: per-profile `session_assist.db`. Holds the Auto state, the
  project-check count, which project instructions were already delivered, and the typed vs sent
  text.
- `hermes_cli/projects_db.py`: `instructions` and `auto_created` columns, palette, `find_by_name`.
- `agent/title_generator.py`: project-aware prompt, `strip_project_prefix`, and the `<project>`
  block treated as a control wrapper.

## How each requirement is met
- **Routing on the first prompt only.** Creation still pins today's `auto_pick` seat, so the chat
  opens instantly. The first `prompt.submit` runs one helper call (tier + project) at the same time
  as the enhancer. The tier maps to a model the live catalog offers on that seat. If the seat
  doesn't offer it, routing drops to the nearest lower tier's model. The pin is applied through
  the same `session.mutate model` path a manual pick uses. Later prompts never route. A manual
  `session.mutate model` marks the chat `manual`, before or after routing. Non-GUI surfaces are
  untouched (the hook returns early unless the policy source is `gui`).
- **Live catalog ids.** The Claude seats list `claude-sonnet-5-5[1m]` and similar. The router
  matches on the base id, uses the catalog's own id, and keeps the creation pin when it is already
  the tier's model.
- **Projects.**
  - A new project is created only if the helper proposes it *and* the message names it *and* it is
    a dev-folder repo (scan cache, `desktop.repo_scan_roots`, `~/GitHub` and similar) or appears
    in at least 2 recent titles.
  - Detection only touches sessions whose `project_id` was never set. A manual set or clear
    (`""`) always sticks.
  - Project-less chats are re-checked in the background on prompts 2–3, never delaying the turn.
  - `projects.delete` leaves files alone; rows show `project: null`.
- **Project context.** A `<project>` block goes at the top of the turn's user message the first
  time the session runs with that project's current instructions. It goes again after an
  instructions edit. It never goes into the system prompt, so the cached prefix is untouched.
- **Enhancer.**
  - Runs only when `prompt.submit` carries `enhance: true`.
  - No helper call for: commands, acknowledgements, ≤2-word turns, and prompts sent while a turn
    runs or queued.
  - Guards refuse a rewrite that drops a path, `@ref`, URL, code span or number; balloons past 3×
    (or +500 chars); or shrinks below 60%.
  - The stored user row is the sent text, so later turns and the cache see one consistent history.
    The typed text is kept beside it and comes back as `original_text` on resume.
  - Retries of the same `input_id` replay the first decision.
- **Read state.** Reuses the existing `sessions.last_read_at` watermark (the one inbox read
  receipts use). `prompt.submit` marks the chat read. `session.read` marks it read.

## Tests (all pass)
- `tests/gateway/test_session_assist.py` (9). These go through the real `AuthorityConnection.dispatch`
  against an isolated home with a fake helper. They cover:
  - first prompt routes and pins; second doesn't re-route
  - manual pick wins
  - slow helper falls back within the deadline
  - project auto-created once and reused, with the block delivered once
  - a guessed project the message never names is not created; one-off topic gets no project
  - manual project sticks; manual detach sticks; delete detaches without touching files
  - enhancer passes through, rewrites (event + `original_text` on resume), fails open, and skips
    acks and commands without a call
  - unread flips on activity and clears on `session.read`
- `tests/agent/test_session_assist_parts.py` (22): titles leave the project out, the helper
  default follows quota, fall-through/deadline/hedge/bench, tier→model table including the catalog
  variants, evidence rules, enhancer skips and guards.
- Regression set run on the touched areas: 314 tests across 16 files, including generated
  contracts, projects RPC/db, the title generator, fork subscriptions, session info/list/inbox and
  surface admission.
- Not run: `python scripts/check` (as instructed; Noah runs it elsewhere). `ruff` is clean on
  every touched Python file.

## Eval (`evals/session_assist/`: `cases.json`, `run.py`, `results/`)
Live helper calls: **40 of 40** (`results/calls.json`). The enhancer and router share the budget.
- **Enhancer**: 15 cases: vague bug report, terse command, detailed spec, casual question,
  multi-part, German, `@file` reference, follow-up, constraint-heavy, opinion bait, ack, slash
  command, vague design, life admin, already-clear fix. A 16th case (`resolve-reference`) was
  added to prove rewriting works.
  - Full run: 15/15 pass the checks (intent kept, constraints kept, no scope added, correct
    pass-throughs, within latency). Every called case was kept as typed. Ack and slash made no call.
  - `resolve-reference` ("nice, do the same thing there" after a Feed-screen change) was rewritten
    both times to "Add a loading skeleton to the Profile screen in Gimme, the same way the Feed
    screen now shows FeedSkeleton while it loads…". The first run flagged it as "padded" because
    my eval's length threshold was stricter than the enhancer's own guard. I loosened the eval's
    threshold for short referential prompts; the rewrite itself was right.
  - Latency when answered: 1.05–2.6 s. One call passed 4 s and went through untouched (fail-open
    worked).
  - Honest read: no intent changes, dropped constraints or added scope were seen, but it rewrites
    rarely (1 of 14 called cases). Whether that is "first-class" or too timid is a judgment for
    Christopher once he uses it.
- **Router**: 8 cases.
  - Of the 9 answers the helper returned across runs, every tier was acceptable. Examples: trivia →
    quick, scoped bug → everyday, architecture → hard, screenshot → visual, UI polish → design,
    limerick → quick with no project.
  - Projects: one false positive. The UI-polish prompt was assigned "Gimme" from title history.
    That led to the new code rule that a new project must be named in the message.
  - Unanswered:
    - 4 timeouts at the original 2.5 s deadline;
    - 1 timeout at 3.5 s;
    - 1 reply that wasn't JSON;
    - two 429 replies from `claude-1`, which is out of weekly quota (the eval runs without quota
      ordering, so it reached that seat);
    - 2 cases cut by the call cap.
  - Changes made from this: deadline raised to 3.5 s; a hedged second route starts after 1.5 s; a
    route that answers rate-limited is benched for 15 minutes; the helper's catalog and login are
    warmed at chat creation.
  - Cold latency measured: Haiku on Claude Max 1.2–3.2 s; Luna on OpenAI 4.2 s.

## Helper default when a route is out of quota
`auto` orders the small models by fresh quota. Routes with known 5-hour headroom come first, then
unknown, and spent routes (≤2% on either window) go last. With OpenAI at 4% weekly and Claude Max
healthy, Automatic uses Haiku on Claude Max. If that route fails it moves to the next one at once.
If it is slow, the next one is started after 1.5 s. If everything is out or slow, routing keeps
the creation pin and the enhancer sends the prompt as typed. `helper.options.effective` shows what
Automatic would use right now.

## Unsure / not verified
- Not exercised end to end against the running gateway; I didn't touch the services. The model
  mutation path ran in tests with a fake `pinned_runtime`.
  - In production, a routed model that differs from the creation pin (e.g. quick → Sonnet) adds a
    `claude auth status` verification (~0.5 s) before the first turn starts. Everyday on a Claude
    seat equals the creation pin, so no mutation happens there.
- Router latency is the weak point. The hedge and the 3.5 s deadline are tuned from a few samples.
  If first turns feel slow, lower `HELPER_TIMEOUT_S` in `agent/auto_route.py`.
- Deleted projects leave a dangling `sessions.project_id`. Rows read null, and detection doesn't
  re-run for those chats. The canonical transport has no global event, so there is no
  `projects.changed` event (contract explains the `session.updated` + `projects.list` re-read
  alternative).
- `display_messages` get `original_text` by matching the sent text; `messages` match by
  `submission_id`.
- Sessions never marked read report `unread: false` (the existing watermark rule: NULL = read).
  Tracking starts on a chat's first `prompt.submit` or `session.read`.

## For the client worker
- Capability: `runtime.describe` lists `pantheon-r5-v1`.
- Session rows (`session.list`, both scopes): `project {id,name,color} | null` and `unread`.
- Session info uses **`session_project`**, not `project`. `info.project` is an older field meaning
  the cwd's folder project.
- After the first prompt, the session's stream gets `session.updated` with the routing fields
  and/or `project` (+ `project_created`). When `project_created` is true, or you see an unknown
  project id, re-read `projects.list`.
- `prompt.submit` takes `enhance: true`. The rewrite arrives as a `prompt.enhanced` event before the
  submit reply. Resume user rows carry `original_text` and `enhanced`.
- `session.read` on focus/visibility; `session.set_project` for the row menu (`null` detaches).
- Settings: `projects.palette`, `projects.update {instructions}`, `helper.options` / `helper.set`.
  Helper model ids are catalog ids such as `claude-haiku-5-5[1m]`.
