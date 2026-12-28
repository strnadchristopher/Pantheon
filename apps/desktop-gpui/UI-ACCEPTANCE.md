# GPUI desktop port: visual acceptance

Christopher accepts slight color differences between Electron and GPUI. Exact RGB equality and the associated dark-canvas dithering are diagnostic, not release requirements. Do not pursue renderer changes solely to match these colors.

Acceptance is about muscle memory and task outcomes, not pixel identity. Keep controls where users expect them; preserve button actions, menu entries/order, opening and dismissal behavior, shortcuts, focus and resulting state. Small spacing, type rasterization or paint differences are acceptable if they do not change usability, layout hierarchy, hit targets or workflows. Use aligned screenshots to spot displaced controls; replay the same user tasks in Electron and GPUI to establish behavioral parity. A screenshot is not proof of behavior. Intro-controls is no longer a reproduced crash on the tested Linux fixture. Archie run `intro-correction.faCHsO` passed XTest checks for menu placement/switching, footer and composer focus, stay-open effort selection before/after session creation, and usage decline. This is not a release or full-app pass.

Evaluate the tradeoff with paired desktop measurements on the same hardware and fixture (e.g. launch to usable input, opening a menu, scrolling a long conversation). Do not count terminal or build benchmarks as proof that the native UI is faster.

## Studio controls

After the native build, use the private Gamescope runner with
`apps/desktop-gpui/scripts/archie.sh accept PARITY_STUDIO_ONLY=1`.
The same selector works with `scripts/shell_acceptance.py BINARY OUTPUT --python PYTHON`
on its private Xvfb. Use fresh output directories and the synthetic fixture only.

The journey pairs each `studio-*.png` with its paint observations. It uses XTest
for the sidebar shortcuts, palette wrap and filtering, focus restoration, Settings
tabs, a favorite, grouped subscriptions, continuous dragging, Home and End, mouse
press, Enter and recovery. Compare the create, mutate and submit entries in
`composer-calls.jsonl` against each other and the displayed provider. A synthetic
quota change tests a rejected switch, editing the retained text, retry and a
manual pin. The disabled key must stay still. The release capture samples 48 ms
only after an accepted send. Also inspect unheld motion in real time and repeat
with `PANTHEON_REDUCE_MOTION=1` in the app environment. Check that Stop, Steer,
queue, attachments and mic still work in the full shell journey.

Check the lower rim in light, dark, custom and neutral Walglass palettes. Verify
that no adjacent tile lights up. The Settings panel uses the existing native
window blur where available. A dense tint keeps in-app content behind it quiet.
Disable transparency and verify an opaque card. Check long project names and
that the title and tabs stay fixed while the form scrolls.

## Pane paste

`apps/desktop-gpui/scripts/archie.sh accept PARITY_PANE_PASTE=1` opens three
synthetic chats side by side at 1600×1200. The middle reply has bullets, a heading,
a blockquote and two GenUI boards (flow and steps, then checks). The journey checks
that quote lines stay inside their box, that flow nodes and steps fit, that no flow node is
narrower than 96 px and that the later board and prose sit below the flow. It runs
with the sidebar shown, then hidden. It pastes a generated four-colour PNG through
a private X11 clipboard owner and reads back the thumbnail pixels. It pastes again,
adds a text file (a named chip, not a thumbnail) and switches panes to check that
the other draft has no attachments. It removes one image with its own control and
sends. The `pane-paste-*.png` frames pair with their observations.

Clicking a draft thumbnail or a delivered `MEDIA:` image opens one full-window viewer:
a dark scrim over every pane, the picture aspect-fit and centred, and Download and
Close at the top right. The journey checks the fit, centring, quadrant pixels and
scrim darkness. It checks that a press on the picture, typing, Tab, Ctrl+D and
Ctrl+Alt+Right reach nothing behind. Save As reads its choice from the private
`image-save.json` (`null` cancels): cancel writes nothing, Save writes the original
bytes byte-for-byte, and a missing folder shows its error in the viewer. Escape closes
with the draft and attachments intact. In the right pane the delivered portrait opens
the same way and saves its delivered bytes. A press on the scrim over the left pane
closes the viewer without activating that pane. The image caption still opens Artifacts.
The real dialog is the platform's Save As, which confirms replacing an existing file.
Saves write a sibling temporary file and rename it over the target.

## Session reference drag

Run `bash apps/desktop-gpui/scripts/archie.sh accept PARITY_SESSION_REF=1`
after the native build. The journey uses XTest to drag a synthetic sidebar
row and a neighboring chat header into the same draft. Both drops must
insert the profile-qualified reference at the caret in the middle of the
draft and leave the caret after the inserted token.

`session-ref-dragging-row.png` and `session-ref-dragging-header.png` capture
the preview chip and the highlighted composer before release.
`session-ref-dropped-row.png` and `session-ref-dropped-header.png` capture
the inserted references. Each PNG has a matching JSON observation.

## Goal shelf

Run `apps/desktop-gpui/scripts/archie.sh accept PARITY_GOAL_ONLY=1` after the
native build. The synthetic session-control fixture (`scripts/goal_fixture.py`)
answers `session.control.read` and publishes `session.control.update`; a
`goal-stage` file beside the private quota log moves the goal on. The journey
sends `fixture goal` (paused waiting on the user), replies while it waits (the
reply is held open, so the row shows the blocker check), clears the blocker
(resumed), counts the next turn (active) and ends on the hold after three missed
checks. It captures `goal-waiting-on-you.png`, `goal-checking.png`,
`goal-resumed.png`, `goal-active.png` and `goal-gave-up.png`, plus expanded
captures of the two held states. The goal then runs out of turns
(`goal-out-of-turns.png`, expanded too): the row's Continue sends
`/goal continue` through `command.dispatch` and the next round runs
(`goal-continued.png`). Finally its judge gives up two days ago
(`goal-stale.png`, `idle 2d` with the dismiss button), and one click clears it
(`goal-dismissed.png`).

## Session activity tracker

Run this headless Gamescope selector after the native build.

```sh
apps/desktop-gpui/scripts/archie.sh accept PARITY_SESSION_AGENT_TRACKER_ONLY=1
```

The same selector works with the standalone Xvfb `shell_acceptance.py` runner.
The fixture seeds a stalled parent session, two exited processes, 18 live
children, one completed child, and one queued spawn. The journey checks that one
bar on the text box's top edge counts the live children and that its list opens
upward without moving the messages, in dark, light and glass, and closes with the
bar, Escape and an outside click. It opens Activity evidence below the tracker at
the pane's top right, which lists no subagents. It verifies that the list stays
within a narrow parent pane beside an unrelated session that has no bar, scrolls
to the last child, and sends it a synthetic message. It checks paged transcript
reads and the steering receipt on the parent-scoped routes. It then verifies
the child's final transcript, preserved parent draft, and that the open list and
its bar leave with the last child. The runner captures `subagent-*.png` and
`session-agent-tracker-*.png` with matching JSON
observations in its private output directory.

Oracle's bar and list run alone, with nothing typed, under
`PARITY_HOME_ONLY=1 PARITY_HOME_STEP=subagents` (`shared-home-*.png`).

## Project boards

Run `apps/desktop-gpui/scripts/archie.sh accept PARITY_PROJECT_BOARD_ONLY=1`
after the native build, or pass the same variable to `scripts/shell_acceptance.py`.
The synthetic `projects.board.*` fixture (`scripts/project_board_fixture.py`)
seeds one card per column in the synthetic Gimme project. Its routing agent moves
a card one step per board read. Flag files beside the private quota log hold or
refuse a save, push new commits to an open PR, or merge it elsewhere.

The journey uses XTest for the Projects menu, Tab and Enter onto a card, a new
To Do item edited while its save is held, fast switching, drag to Triage and back
to To Do, the panel's real chat and its kept draft, answering Needs You, a merge
refused after the head moved and then confirmed, an outside merge, Settings, the
narrow panel, a held mid-slide close and a relaunch that keeps unsent To Do text.
It asserts the workspace's tiles, active chat and draft are unchanged by the board.
Inspect `board-*.png` with their observations. Repeat the open/close and panel
slides with `PANTHEON_REDUCE_MOTION=1`, and check Light and Walglass by hand.

## Evidence features

Run `apps/desktop-gpui/scripts/archie.sh accept PARITY_FIVE_ONLY=1` after the
native build. The synthetic lane (`scripts/five_fixture.py`) answers
`session.context_breakdown` and `upstream.*`, and turns `fixture usage`,
`fixture interrupt` and `fixture stall` into a turn that reports its context use,
an interruption nobody asked for and a stalled turn. Files beside the private
quota log report a model with no known window (`context-unknown`) or pick the
quota reply (`fork-quota-stage`).

The journey checks, through real controls: the composer's **context ring** popup
(a bar of used / total, then Provider Usage: a 5h and a weekly ring per subscription, each
the share left; a failed quota read keeps the last figures and says so in one line, a
missing window is an empty ring, 0% and 100% fit theirs) and the opt-in
status-bar chip that opens the same popup; **recovery checkpoints** (a chat whose last
message has no reply, a draft hides the offer, Resume sends one visible message,
an interruption and a stall offer Resume or Stop and Leave, and the person's own
Stop raises nothing); and the **Updates** briefing's recorded facts (scan time,
a checkout that moved since the scan, conflicting paths, a take's passing test
commands). Geometry checks keep each control inside its panel or the window.
`five-*.png` pair with `five-*.json` observations in the runner's output.

## Project boards: lanes, steps and unread

The Project boards journey (`PARITY_PROJECT_BOARD_ONLY=1`) also checks: the five lanes (PR Open
inside Done with its Merge… and the lane's Merge all, which lists exactly what it would merge and
sends nothing until confirmed); In Progress cards' latest step under the model line; a stored
`[SILENT]` detail never shown; unread work (the `board-finish` flag lets the agent finish two
held runs: both cards, the project's row and the Projects heading are marked; opening one card
reads it, opening the other's chat from the sidebar reads it); and the composer's new To Do
landing with an explicit Start; and, in a board chat, the next-prompt guess, the composer meter
and the command list (`check_session_controls`). By hand: watch an In Progress card's step line change during a
real turn.

## Revive features

Run `apps/desktop-gpui/scripts/archie.sh accept PARITY_REVIVE_ONLY=1` after the native build
(or pass the variable to `scripts/shell_acceptance.py`). The synthetic lane
(`scripts/revive_fixture.py`) answers `session.suggest_next`, `complete.slash`,
`command.dispatch`, `session.context_breakdown` and `display.*`, and logs every call to
`revive-calls.jsonl` beside the private quota log. Flag files there: `suggest-unknown` (an owner
without the method, answered with its real `-32601`), `suggest-none` (no guess) and
`screen-missing` (screen not installed), `screen-revision` (advance the synthetic framebuffer), and
`screen-drop` (drop the current viewer connection). The screen fixture binds an ephemeral loopback
WebSocket and generates its own 1920×1080 ZRLE frames without Xvnc or an attached gateway.

The journey checks, through real controls:

- **Pin**: hovering a row paints its Pin inside the row; Pin moves the chat under Pinned and
  Unpin reverses it.
- **Next prompt**: one `session.suggest_next` per settled reply, carrying only the session and
  the reply it follows; the guess paints where the placeholder is and is never in the draft;
  typing hides it, emptying the draft shows it again; Tab takes it without sending; the
  Settings → Chats opt-out stops the calls; an owner without the method is asked once.
- **Slash commands**: `/sta` lists commands and skills; `/status` prints a quiet result row and
  never becomes a message; `/explain` prefills the draft; a refused `/broken` gives the typed
  text back.
- **Context meter**: the ring beside Live voice opens a popover with a reading, above the meter
  and inside the window.
- **Search**: the sidebar field replaces the list with server results; Escape returns.
- **Computer use**: open the monitor beside the live chat and Start the synthetic screen. Check
  full-source dimensions, contained image geometry and four painted color samples. The WebSocket
  fixture records bytes sent in Watch and during each of two takeovers. The journey checks pointer
  coordinates, button and key releases, a changing frame under the human lease, Escape from the
  focused viewer, recovery after a dropped socket with a fresh ticket for the same viewer, and
  frames and input on reacquire. The checkpoints are `revive-screen-{agent,human,reconnected,handed-back}.png`
  with matching JSON and socket/RPC observations in the private log.
- **System**: Settings → System shows health and recent gateway logs; Restart Hermes… asks
  first, and Cancel sends nothing.

`revive-*.png` pair with `revive-*.json`. By hand on Archie: hover a sidebar row in Light, Dark
and Walglass (the actions fit beside a long title); confirm the composer meter turns the accent
at 80%; confirm a real Restart Hermes. The scripted screen journey covers synthetic local WebSocket
behavior; Windows and Tailscale results require their own isolated runs.

## Windows type comparison

On a synthetic Windows desktop, use an unchanged background, window size,
ClearType setting and monitor. Set Windows display scaling to 100%, 125% and
150% in turn. Run this from the native directory once at each actual scale,
substituting the percentage as an integer.

```powershell
py -3 -B scripts/windows_type_ab.py .\target\release\hermes-desktop-gpui.exe .\type-samples --scale 125
```

The launcher opens Geist, Segoe UI Variable Text and Segoe UI in sequence with
separate fixture homes. Capture the client without resizing, then close each
window. Keep the PNG beside its `sample.json`. Compare the identical bright and
muted lines against the live composer, bold and mono runs. Inspect actual
`anchors.draft.text.faces` and the editor scale before interpreting a result.
Record fallback if a requested family is unavailable. Font metadata alone
cannot establish the Windows rasterizer or whether subpixel AA is active.
Compare native pixels for halos and stem weight on glass and opaque backgrounds.
Check wrapped selection, IME composition, caret alignment in Ctrl+P and the
picker, and clipping of Extra high and Send at each scale. The normal editor
continues to use bundled Geist. Only an observed fixture selects another face.
