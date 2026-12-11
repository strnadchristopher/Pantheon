# Round 5 client lane report (GPUI desktop, `apps/desktop-gpui`)

Branch `noah/r5-fe` on `483c163161a2`. Checked against `CONTRACT.md` (including its 21:40 change:
the session's project in `session.info` is `session_project`, not `project`).

Final rendered acceptance: `/home/christopher/.cache/pantheon-r5/lanes/fe/acceptance.58PZNnQf`.
It passed in 372 s of the 480 s budget and ends by writing `shell-quota-refreshed.png`. The r5
steps took 46 s together:

| Step | Time |
| --- | --- |
| editor_edges | 5.6 s |
| tile_keys | 5.2 s |
| session_list | 21.0 s |
| projects_settings | 4.8 s |
| auto_enhance | 4.6 s |
| looks | 3.6 s |

Every `r5-*.png` has a matching `r5-*.json` with the probe state at the moment of the shot. You
can run the r5 steps alone with `PARITY_R5_ONLY=1` (or a comma list of step names) set for `acc`.

## Gates

| Gate | Result |
| --- | --- |
| `cargo fmt --check` | Clean |
| Lib tests | 173 passed |
| Bin tests | 54 passed |
| `--features full-shell` check | Clean |
| Script tests | 44 passed, 1 skipped |
| Release build | Clean |
| Rendered acceptance | Passed |

The only warnings are the same four seen before this round: `glyph`, `LANDING_WIDTH`,
`NativeToggle` and `portal_art`.

## 1. Session list: done

**Commit:** `b45895bd47`. It also carries the round 5 contract plumbing that items 2–4 build on.

**What changed**
- **Names:** rows read `● {Project} / {Title}`. The project part takes at most 45% of the width and
  both parts end in an ellipsis. The dot uses the project's own color. The name uses a tonal step
  of that color, 40% toward the theme ink, so it reads on glass, dark and light. The same treatment
  appears in tile headers, the classic band, the command palette and history. In the palette,
  typing a project name finds its chats.
- **Read state:** read chats use ink at 68% opacity. Unread chats and the selected chat keep full
  ink. The client calls `session.read` on any frame where a chat is visible in a tile (all tiles,
  or only the fullscreen one) and the window is focused. The row turns read at once; the next list
  confirms it. On a backend without the capability every row stays at full ink.
- **Active group:** chats open in a tile, placed below Pinned and directly above Today. Every
  group keeps the list's activity order (stable sort).
  - *Why below Pinned:* pinning is a deliberate, lasting choice, and the user expects pins at the
    top whatever is open. Active is a by-product of the current layout and changes all the time.
    Putting Active first would make the pinned block jump every time a tile opens or closes. A
    pinned chat that is also open stays in Pinned (its open state already shows as the selected
    row and its tile).
- **Row menu:** a ⋯ button joins the hover actions (tooltip "Chat actions · Shift F10").
  Right-click on the row opens the same menu.
  - **Items:** Rename, Change project › (No project plus each project, current one checked),
    Pin/Unpin, Archive, Delete.
  - **Keyboard:** Up, Down, Home, End, Enter, Space, Right into projects, Left back, Escape.
    On a focused row, F2 renames, Shift+F10 or the Menu key opens the menu, and Delete deletes.
  - **Unchanged rows:** the existing Archive hover button is still there, and archived rows keep
    Restore.
  - **No title jump:** while hovered, the title makes room for the actions instead of sitting
    under them.
- **Rename:** inline field, name preselected. Enter or clicking away saves, Escape cancels.
- **Delete:** the row is replaced by "Deleted · {title}" with an Undo button that takes keyboard
  focus (Enter, Space or Ctrl+Z). The gateway only hears of it after 6 s. Deleting an open chat
  closes its tile first.
- **Optimistic edits:** every edit shows in the same frame. A refusal reverts it and leaves a
  short note on that row for 5 s, for example "Project unchanged · refused by fixture".

**Verification**
- Bin tests: `pantheon_state::tests` (5).
- Lib tests:
  - `wire::pantheon_wire_tests::rows_info_and_messages_read_round_five_fields_and_tolerate_their_absence`
  - `wire::pantheon_wire_tests::submit_sends_enhance_only_when_asked`
- Script test: `test_r5_fixture.py` (4).
- Rendered step `session_list`, with these screenshots:
  - `r5-sidebar-dark`, `r5-sidebar-active` (Active between Pinned and Today, checked by
    position)
  - `r5-row-menu`, `r5-row-menu-projects`
  - `r5-rename-inline`, `r5-rename-long`
  - `r5-refused`, `r5-undo-delete`
- Labels in other themes: `r5-glass`, `r5-light`, `r5-narrow-dark`.

**Contract used**
- Row fields `project {id,name,color}` and `unread`.
- `session.read`.
- `session.set_project`.
- `session.mutate`:
  - `rename {title}`
  - `sidebar {pinned}`
  - `delete {}` with `expected_generation`

  I checked these payloads against `persistence/authority/runtime.py`.
- Fallbacks: `session.title` and `session.delete`.

**Guess (please confirm):** `session.info` only answers for live sessions, and a
`revision_conflict` refusal's fresh revision never reaches the client (`Reply::Refused` carries
only the reason code). So to rename, pin or delete a chat that isn't open, the client briefly
attaches with `session.resume {display_projection:false}`, sends the mutation with that revision,
then detaches. If an attach on a cold chat is too heavy, the cleaner fix is to carry the refusal's
`revision` in `Reply::Refused` and retry once.

**Hostile-user pass**
- **Empty rename:** refused locally. The old name stays and the row says "A chat needs a name".
- **Very long rename:** 200 characters typed. The name is cut to 120 characters on one line
  (newlines and runs of spaces collapse), not refused.
- **Escape during rename:** cancels it.
- **Deleting the open chat:** the tile closes at once. Undo brings the row back but does not reopen
  the tile.
  - *Bug found and fixed:* the Return that chose Delete also pressed Undo, because Undo took focus
    within the same keystroke. Undo's focus now moves on the next frame.
- **Changing project twice quickly** (Finances, then No project): the last choice wins. Each field
  carries its own change token, so a late reply to an older change can neither clear nor revert a
  newer one.
- **Refusing backend:** reverts with a note, checked on screen. Rename, pin and delete share the
  same path.
- **Offline backend:** if the request can't be sent, the change reverts immediately with an
  "Offline" note. Code path only; not exercised on screen.
- **Pin from the keyboard:** works.
- **Bug found and fixed:** hover actions used to sit on top of the title text.

## 2. Projects in Settings: done

**Commit:** `bc2bbb707c`.

**What changed**
- Settings → Projects lists projects, with auto-created ones marked "Auto".
- New project starts optimistically as "New project" with the next unused palette color, then
  opens its editor with the name selected. The editor has:
  - **Name:** saves 0.7 s after typing pauses, or on Enter. A blank name snaps back on Enter.
  - **Color:** swatches from `projects.palette`, plus any color the backend assigned that isn't on
    it.
  - **Instructions:** multi-line; saves the same way as the name.
- Delete asks first: "Delete {name}? Its chats and files stay where they are; they just won't
  belong to a project." Chats in a deleted project drop their label at once.
- Auto-created projects appear without a reload, from two sources:
  - a `session.updated` event with `project_created`, or a project id the client doesn't know,
    shows the project immediately;
  - `projects.list` is re-read after that, after any create or delete, and when the menu's project
    page opens.

  Only one list read runs at a time; a request that arrives during one queues another.
- The section is hidden on a backend without `pantheon-r5-v1`.

**Verification:** rendered step `projects_settings`, with `r5-settings-projects`,
`r5-project-delete-confirm` and `r5-settings-helper`. The step creates a project with a
40-character name, sets its color, types instructions (saved by debounce), deletes it after the
confirm, and switches the Helper model and back.

**Contract used**
- `projects.list`, `projects.create {name,color}`, `projects.update {id,name?,color?,instructions?}`,
  `projects.delete {id}`, `projects.palette`.
- `helper.options` and `helper.set` (the item 3 Helper model choice also lives in Settings).

**Hostile-user pass**
- **40-character project name:** fits the Settings row on one line. In the sidebar the project
  part is capped near 45% of the width and ends in an ellipsis.
- **Edits made while the project is still being created:** these follow once the create reply
  arrives.
- **Refused create, update or delete:** reverts with a note under the list, and the open editor
  fields revert too. Shares the code path verified in item 1; not exercised on screen here.

## 3. Auto mode pill: done

**Commit:** `b61a02bd51`, shared with item 4. The model pill code serves both items, so splitting
them would have left a half-built pill.

**What changed**
- The pill reads "Auto" before the first send.
- After routing it shows the routed model with a small muted wand, and the tooltip reads
  "Auto chose {model} · {route_reason}".
- Routing is read from `session.updated` (`auto_routed`, `model`, `provider`, `route_tier`,
  `route_reason`, `reasoning_effort`) and from snapshot `info`.
- A manual pick sets the chat's own model and the wand disappears. The picker's Auto row stays
  checked while Auto is in charge.
- Helper model in Settings: see item 2.

**Verification:** rendered step `auto_enhance`, with `r5-composer-auto` (Auto plus sparkle),
`r5-routed-enhanced` and `r5-routed-tooltip`. A manual "Mock Model" pick removes the wand
(checked through probe state).

**Contract used:** the `session.updated` payload; `info.auto_routed`, `route_tier`,
`route_reason` and `provider`; `helper.*`.

**Bug found and fixed:** in narrow tiles "Auto" shrank to "A…". The pill's minimum width now grows
with its marks.

## 4. Prompt enhancement: done

**Commit:** `b61a02bd51`, shared with item 3.

**What changed**
- The model picker has an "Enhance prompts" switch, persisted as `enhancePrompts` in UI settings
  and on by default. A sparkle on the model pill shows at a glance that it's on.
- `prompt.submit` carries `enhance: true` only when the switch is on and the backend has the
  capability; otherwise the field is left out.
- The bubble shows what was typed, with no spinner and no layout change. The footer row already
  had a fixed 28 px height.
- An "Enhanced" control (sparkle icon) sits under the message and is always visible. It unfolds
  "Sent to the model" with the sent text on a quiet tonal panel.
  - **Live:** comes from `prompt.enhanced`.
  - **After reload:** comes from `original_text` and `enhanced` on resume messages.

**Verification**
- Rendered step `auto_enhance`: `r5-enhanced-open` and `r5-picker-enhance-off`. Enhanced survives
  closing and reopening the chat. The bubble text equals what was typed. Switching off hides the
  sparkle; the step switches it back on.
- Lib tests `ui_settings::…::prompt_enhancement_is_on_by_default_and_round_trips` and
  `submit_sends_enhance_only_when_asked`.

**Contract used:** `prompt.submit {enhance}`; event `prompt.enhanced {text, original_text}`;
message fields `original_text` and `enhanced`. A project-block-only difference is not shown as
Enhanced.

**Hostile-user pass:** toggling enhancement mid-send. The flag is read once when the send happens,
so a send already in flight keeps its choice and only the next send follows the switch. The
picker's model rows are disabled while a turn runs, but the switch stays usable. Checked by reading
the code, not on screen.

## 5. Ctrl+Alt+Arrow: done

**Commit:** `0e7a9741ab`.

**Cause and fix:** the GPUI app had never bound these keys. Ctrl+Alt+Arrow now moves between
chats; Ctrl+Alt+Shift+Arrow moves the tile. Both are listed with the tiling shortcuts.

**Verification**
- Lib test: `tiling::…::ctrl_alt_arrows_step_between_chats_past_the_edges`.
- Rendered step `tile_keys`, with `r5-tiles-three-grid`, `r5-tiles-three-columns`, `r5-tiles-moved`
  and `r5-tile-keys.json`. It covers:
  - two tiles, Left and Right, from a composer holding text, with drafts kept and wrapping at the
    edges;
  - three tiles in a grid, in every direction;
  - three columns walked left to right;
  - Shift moving the tile;
  - the keys doing nothing under the palette.

## 6. Down arrow on the last line: done

**Commit:** `fe8461643f`.

**Cause and fix:** gpui's wrapped-line hit test returned the start of the row for a y below the last
visual row. Down on the last row now moves to the end of the text, and Up on the first row to the
start.

**Verification**
- Bin test: `editor::vertical_tests::down_past_the_last_row_ends_the_text_and_up_past_the_first_starts_it`.
- Rendered `editor_vertical` (inside step `editor_edges`), with `r5-editor-down-bullets.png` and
  `r5-editor-vertical.json`. It covers plain text, a bulleted list, a wrapped line, a nested list
  and a code fence.

## Older backend

Without `pantheon-r5-v1` the client:
- shows no project labels and no Change project;
- keeps every row at full ink;
- hides Settings → Projects and Helper model;
- leaves `enhance` out of `prompt.submit` and shows no sparkle or wand.

Rename, Pin and Delete still use `session.mutate`, with the older verbs as fallback.
`test_r5_fixture.py` covers the fixture's legacy mode (flag file `r5-legacy`). The legacy client
path was checked by reading the code, not on screen.

## Fixture

`scripts/fixture.py` gains a round 5 block. Flag files sit beside the quota log:

| Flag | Effect |
| --- | --- |
| `r5-legacy` | `runtime.describe` without the capability |
| `r5-refuse` | every round 5 change is refused |
| `r5-live` | routes the first Auto prompt, detects "gimme" as the Gimme project, enhances prompts starting "fix " |

Routing, detection and enhancement only happen under `r5-live`, so other lanes' journeys see no new
behavior. Snapshot `info` also carries an old-shape `project` (folder) field, so the client is
proven to ignore it.

## UI guideline re-check (UIDesignGuidelines.md, point by point)

**Fixed during the re-check**
- Curly quotes used as decoration: "Deleted “…”" became "Deleted · {title}", and the delete
  confirmation lost its quotes.
- Saturated accent on project names: they now use a tonal step toward the theme ink. The dot keeps
  the true color as the project's identity.
- Undo in the purple brand tint: it is now ink at medium weight.
- A decorative left rule beside the sent text: replaced by a rounded tonal surface.

**Checked and fine**
- Hover actions that overlapped the title: fixed.
- No em dashes in UI copy.
- No glows or shadows, no icon tiles, no pill chips. The "Auto" tag in Settings is plain muted
  text.
- Menus use the existing elevated surface and border. Every icon-only button has a tooltip:
  ⋯, the color swatches, Enhanced, and the pill marks covered by the pill's tooltip.
- Content is never hidden behind an animation.
- In the narrow, glass and light screenshots nothing is cut off and text clears its background.
- Icons come from the bundled Pantheon set: more, edit, folder, bookmark, archive, cross,
  chevrons, check, sparkle, wand, plus.
- The new UI adds no motion. The existing menu and switch motion is unchanged, and reduced motion
  is unaffected.

## Open uncertainties
1. The closed-chat revision fetch through a brief `session.resume` (see item 1). This is the main
   thing to confirm against the real gateway.
2. Live "Enhanced" is matched by typed text, because live user rows don't carry the `prompt_id`.
   Sending the same text twice in one chat before a reload marks both.
3. Read marks re-fire when a visible chat's row comes back unread on the next list refresh. New
   activity in an open chat between refreshes is covered by `prompt.submit` marking it read at
   admission.
4. Undo after deleting an open chat restores the row but not the tile.
5. The 6 s undo window and 5 s note lifetime are my choice. The brief didn't specify them.
