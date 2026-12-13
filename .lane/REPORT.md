# Lane: error-tray

Errors no longer change the chat stage layout. They collect in a tray in Settings, and an unread error puts a red dot on the settings gear. Settings now takes about 75% of the window.

## What changed and why

### Error log (`src/error_log.rs`, lib crate)
- `ErrorLog`: each entry stores message, first-seen, last-seen and a count.
  - An identical consecutive message bumps the count and last-seen time instead of adding a row.
  - The log keeps at most 50 entries (`CAPACITY`) and drops the oldest first.
  - Blank messages are ignored and text is trimmed.
  - Any push sets `unread`. `mark_read()` clears it and `clear()` empties the log.
- `observe(status)` logs a status line the first time it changes. It lets existing `self.banner = Some(..)` assignments elsewhere (e.g. `plugin_ui.rs`, which a sibling lane edits) keep compiling and still reach the tray. The render loop calls it every frame.
- `ago()` formats compact ages: `now`, `4m`, `2h`, `3d`.
- 7 unit tests cover folding, non-consecutive repeats, trimming/blank, the 50 cap, read/unread, observe-once-per-change and age formatting.

### Workspace (`src/workspace.rs`, `src/ui.rs`)
- `Workspace.errors: ErrorLog` field and `report_error(String)` helper. It logs the error and sets `banner`, which boot recovery still reads.
- `banner` stays as a field, but the stage no longer renders it. The in-flow `when_some(self.banner …)` child above the chat in `stage()` is gone, so no error can move the composer, send button or model picker. Boot recovery and `bootDetails` still read `banner`, so that screen is unchanged.
- Opening Settings marks errors read. If there were unread errors, it opens on the Errors tab, otherwise on Appearance as before.
- Probe state adds `errors`, `errorsUnread`, `errorRepeats` and `errorLatest` for acceptance.

### Call sites converted to `report_error` (each one used to push the stage down)
All of these were errors or refusals. None were status-only, so all go to the tray. The boot-recovery screen still shows whichever one is current as its reason, as before.
- `workspace.rs`:
  - `disconnected(reason)` (gateway/connection failures, the main source of the original bug)
  - "Opening Updates timed out"
  - failed replies for refresh-class operations (list, cleanup, UI settings, upstream)
  - "This request needs a supported Hermes client…"
  - native plugin inventory, approval-mode save, writing-style save, and chat-list read failures
  - "Close a tile to open another session."
- `shell_state.rs`:
  - "Gateway disconnected" (×2)
  - "Could not change Auto Archive: …"
  - "Could not archive/restore the chat: …"
- `release_status.rs`:
  - Electron switch errors
  - "The Electron app is not installed…"
  - "Wait for active work…"
  - "Save the native workspace before switching."
- `updates_ui.rs`, `workspace_state.rs` (×2), `boot_recovery.rs` (×2).
- Notices that now only reach the tray are judgment calls:
  - "Close a tile to open another session." (the 16-tile limit) now shows only as the gear dot plus the tray row. The app has no toast system, and adding one was out of scope.
  - The `release_status.rs` refusals ("Wait for active work…", "Save the native workspace…", "Electron app is not installed") are only triggered from Settings → System. Settings is already open when they fire, so they show up in the Errors tab right away.
- **Not converted:** `plugin_ui.rs` (3 sites), deliberately left alone for merge-friendliness. Those assignments are picked up by `observe` on the next frame. The only difference is that repeating the exact same plugin error without an intervening clear doesn't bump ×N.

### Gear dot
- **Sidebar gear** (`sidebar_ui.rs`): `error_dot()` uses the update key's corner-dot geometry (8px, 2px backdrop ring, top/right 3px) in `palette.error`. The update key is a separate button beside the gear, so the two dots never collide. The tooltip reads "Settings · new errors" while unread.
- **Portal rail gear** (`ui.rs` `rail-settings`): uses the bell's unread-dot geometry (5px, top/right 5px) in `palette.error`.
- Both dots carry a `settings-error-dot` probe anchor.

### Settings sheet (`src/ui.rs` overlay, `src/settings_ui.rs`, new `src/settings_errors.rs`)
- **Size:** `settings_extent()` is 75% of the window on each axis, clamped to 640–1240 wide and 480–940 tall. It is centred and still capped by the existing `max_w_full` / `max_h 86%`.
  - 1280×860 → 960×645
  - 1280×800 → 960×600
  - 1600×1200 → 1200×900
- **Layout:** the horizontal tab strip became a 184px left tab rail with the same labels, indices, probe anchors, focus handles and keyboard handling (↑/↓ and ←/→, Home/End). The content scrolls in its own column capped at 720px, so rows don't stretch across a huge box. A `settings-content` probe anchor marks the scroll viewport.
- **Errors tab** (index 5, `ERRORS_TAB`):
  - It appears in the rail, below a small gap, only while the log has entries, and shows a muted count.
  - The content has a quiet "N errors" line, a Clear action, and a bordered list capped at 288px (about six rows) that scrolls inside itself. Rows are newest first.
  - Each row: a red bullet, the message (wraps), a ×N pill when repeated, the relative age, and a copy-to-clipboard button revealed on hover or focus. GPUI text here is not selectable, so the copy button stands in for that.
  - Empty state: the tab is hidden. If the log is cleared while the tab is open, it shows a single "No errors" line until you leave the tab.
- The `settings-tab-*` indices 0–4 are unchanged, so existing journeys still target the right tabs. `settings_focus` grew from 5 to 6 handles.

### Acceptance (`scripts/`)
- `fixture.py`: with `PARITY_ERROR_TRAY_ONLY=1`, `session.archive` is refused with 8 distinct gateway reason codes, then the last one repeats. One code is a long 73-character reason that wraps. The gateway only surfaces snake_case codes of 80 characters or fewer, so free text would arrive as "request failed".
- `error_tray_acceptance.py` (new):
  - **`=1`:**
    - 10 refused archives produce 8 rows with the newest at ×3.
    - The composer rect is pixel-identical before and after the errors; composer, send and model pill are fully inside the viewport.
    - The dot is present.
    - Opening Settings lands on the Errors tab and clears unread. The card is about 75% of the window. The list is at most 300px tall and is scrolled down and back.
    - After Esc the dot is gone.
    - Reopening Settings lands on Appearance, then every tab is shot.
    - In the Light theme it shoots the list and Chats.
    - It resizes to 1600×1200 and then 1280×800, checking the card size and shooting every tab plus the list at each.
    - Clear empties the log and the Errors tab disappears.
  - **`=settings`:** pages in the second chat page (precondition from the full run), then runs the existing `shell_lane` (Settings appearance/look/auto-archive, sidebar, tiles), `shell_r3_journey` (Settings backgrounds) and `ux_journey` (Settings scroll to the end) unchanged.
- `shell_acceptance.py`:
  - adds the `PARITY_ERROR_TRAY_ONLY` dispatch.
  - `click_setting` uses the new `settings-content` anchor as the visible top, falling back to the old tab-strip rule.

## Files
- `apps/desktop-gpui/src/error_log.rs` (new), `apps/desktop-gpui/src/settings_errors.rs` (new), `apps/desktop-gpui/scripts/error_tray_acceptance.py` (new)
- `apps/desktop-gpui/src/{lib,ui,settings_ui,sidebar_ui,workspace,shell_state,release_status,boot_recovery,updates_ui,workspace_state}.rs`
- `apps/desktop-gpui/scripts/{fixture,shell_acceptance}.py`

## Gates (all run through the shared lock)
| Command | Result |
| --- | --- |
| `flock $L apps/desktop-gpui/scripts/archie.sh check` | Finished. 5 warnings, all in untouched code (`subscriptions.rs` ModelChoice, `pages.rs` glyph, `theme.rs` LANDING_WIDTH, `workspace.rs` NativeToggle/portal_art). The same 5 appear on an untouched `origin/beta` (8211f381ba) checkout. Touched code has zero warnings. |
| `flock $L apps/desktop-gpui/scripts/archie.sh test` | lib: 233 passed, 0 failed (incl. 7 `error_log::tests`). bins: 66 passed, 0 failed. |
| `flock $L apps/desktop-gpui/scripts/archie.sh build` | release Finished |
| `flock $L apps/desktop-gpui/scripts/archie.sh accept PARITY_ERROR_TRAY_ONLY=1` | `Error tray journey passed` + `Gamescope shell acceptance passed` (archie:~/.cache/gpui-mvp/accept-error-tray.S9JudT) |
| `flock $L apps/desktop-gpui/scripts/archie.sh accept PARITY_ERROR_TRAY_ONLY=settings` | `Error tray settings regression passed` + `Gamescope shell acceptance passed` (archie:~/.cache/gpui-mvp/accept-error-tray.uK5H5a) |
| `cargo fmt -- --check` (on Archie) | clean |

**Full default `accept` (no switch):**
- It passes `shell_lane`, `shell_r3_journey`, `ux_journey` and `rightbar_journey`.
- It then fails in `quota_tab_journey` with "Artifacts did not replace Quota". That failure is in the right-sidebar Quota/Artifacts tabs, not Settings or the banner.
- I reproduced the identical failure on an untouched `origin/beta` (8211f381ba) worktree (archie:~/.cache/gpui-mvp/accept-error-tray-base.9kNcJJ, since removed), so it is not caused by this lane.
- The journeys after it in the full run (composer, transcript, activity, editor, plugins) were therefore not reached in either run.

No pytest files were touched. `fixture.py` changes only apply under `PARITY_ERROR_TRAY_ONLY=1`.

## Screenshots (Noah)
`/home/christopher/.hermes/cache/scratch/pantheon-1212/error-tray/`
- `error-tray-stage-dot.png`: chat stage and composer fully visible, no banner, red dot on the gear.
- `error-tray-list.png`, `error-tray-list-scrolled.png`: the Errors tab (dark), with 8 rows, ×3 at the top and the long wrapped reason at the bottom.
- `error-tray-dot-cleared.png`: the dot is gone after Settings was opened.
- `error-tray-tab-{appearance,chats,status-bar,system,about}.png`: all tabs at 1280×860 (dark).
- `error-tray-list-light.png`, `error-tray-tab-chats-light.png`: light theme.
- `error-tray-tab-*-1600.png`, `error-tray-list-1600.png`: 1600×1200 (light).
- `error-tray-tab-*-1280.png`, `error-tray-list-1280.png`: 1280×800 (light).
- `regression/shell-settings-*.png`, `regression/ux-settings-scrolled.png`: the existing Settings journeys at the new size.

## Known limitations / not verified
- Not verified:
  - the narrow (1024×720) viewport for Settings: by the formula the card is 768×540, but it was not screenshotted.
  - the copy-to-clipboard button: hover-only, and clipboard contents were not checked.
  - the classic (non-portal) shell's gear: it uses the same sidebar code path, but was not exercised separately.
  - `rail-settings` dot screenshot: the rail only exists in some layouts, and the harness used the sidebar gear.
- Relative times only refresh when the workspace re-renders. There is no timer, which is fine for a list you look at briefly.
- The 16-tile-limit notice ("Close a tile to open another session.") is now only discoverable through the dot and tray. A toast would suit it better, but there is no toast system.
- `plugin_ui.rs` banner sites go through `observe`, so an identical plugin error repeated without anything in between doesn't bump ×N.
- The ×N fold is consecutive-only, per spec: A, B, A gives three rows.
