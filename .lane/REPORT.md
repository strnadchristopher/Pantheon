# Lane: error-tray

Errors no longer change the chat stage layout. They collect in a tray in Settings, and an unread error puts a red dot on the settings gear. Settings now takes about 75% of the window.

**Base:** rebased onto `origin/beta` **9476cb9059** (was 8211f381ba). All gates below were rerun against the rebased head.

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
- `Workspace.errors: ErrorLog` and `error_scroll: ScrollHandle` fields, and a `report_error(String)` helper. It logs the error and sets `banner`, which boot recovery still reads.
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
- **Layout:** the horizontal tab strip became a 184px left tab rail with the same labels, indices, probe anchors, focus handles and keyboard handling (↑/↓ and ←/→, Home/End). The content scrolls in its own column capped at 880px (`SETTINGS_COLUMN`). Grid-like content uses the full width: the background thumbnails (6 per row at 1600×1200) and the error list. Every other row (label + control) is wrapped to at most 600px (`SETTINGS_ROW`), so a toggle never drifts far from its label. A `settings-content` probe anchor marks the scroll viewport.
- **Errors tab** (index 5, `ERRORS_TAB`):
  - It appears in the rail, below a small gap, only while the log has entries, and shows a muted count.
  - The content has a quiet "N errors" line, a Clear action, and a bordered list. The list fills the rest of the pane height (`flex_1`, minimum 240px, about six rows) and scrolls inside itself. Rows are newest first.
  - While rows are hidden below the edge, the list shows the overlay's existing soft bottom fade ("more below"). It is driven by `error_scroll` and clears at the end of the list.
  - Each row: a red bullet, the message (wraps), a fixed-width right-aligned metadata cluster, and a copy-to-clipboard button revealed on hover or focus. The cluster is a 40px ×N slot plus a 30px age slot with a 12px gap, so ages line up and wrapped text can't shift them. GPUI text here is not selectable, so the copy button stands in for that.
  - Empty state: the tab is hidden. If the log is cleared while the tab is open, it shows a single "No errors" line until you leave the tab.
- The `settings-tab-*` indices 0–4 are unchanged, so existing journeys still target the right tabs. `settings_focus` grew from 5 to 6 handles.

### Acceptance (`scripts/`)
- `fixture.py`: with `PARITY_ERROR_TRAY_ONLY=1`, `session.archive` is refused with 8 distinct gateway reason codes, then the last one twice more, then the 8 again. One code is a long 73-character reason that wraps. The gateway only surfaces snake_case codes of 80 characters or fewer, so free text would arrive as "request failed".
- `error_tray_acceptance.py` (new):
  - **`=1`:**
    - 10 refused archives produce 8 rows with the newest at ×3.
    - The composer rect is pixel-identical before and after the errors; composer, send and model pill are fully inside the viewport.
    - The dot is present.
    - Opening Settings lands on the Errors tab and clears unread. The card is about 75% of the window.
    - All 8 rows sit fully inside the list with no fade at 1280×860, 1600×1200 and 1280×800. Each row has an `error-row-N` anchor.
    - After Esc the dot is gone.
    - Reopening Settings lands on Appearance, then every tab is shot.
    - In the Light theme it shoots the list and Chats.
    - It resizes to 1600×1200 and then 1280×800, checking the card size and shooting every tab plus the list at each.
    - At 1280×800, 8 more refusals make 16 rows. These overflow, the `error-list-more` fade appears, and it clears once the list is wheeled to its end.
    - Clear empties the log and the Errors tab disappears.
  - **`=settings`:** pages in the second chat page (precondition from the full run), then runs the existing `shell_lane` (Settings appearance/look/auto-archive, sidebar, tiles), `shell_r3_journey` (Settings backgrounds) and `ux_journey` (Settings scroll to the end) unchanged.
- `shell_acceptance.py`:
  - adds the `PARITY_ERROR_TRAY_ONLY` dispatch.
  - `click_setting` uses the new `settings-content` anchor as the visible top, falling back to the old tab-strip rule.

## Files
- `apps/desktop-gpui/src/error_log.rs` (new), `apps/desktop-gpui/src/settings_errors.rs` (new), `apps/desktop-gpui/scripts/error_tray_acceptance.py` (new)
- `apps/desktop-gpui/src/{lib,ui,settings_ui,sidebar_ui,workspace,shell_state,release_status,boot_recovery,updates_ui,workspace_state}.rs`
- `apps/desktop-gpui/scripts/{fixture,shell_acceptance}.py`

## Gates (rebased head on 9476cb9059, all through the shared lock)
| Command | Result |
| --- | --- |
| `flock $L apps/desktop-gpui/scripts/archie.sh check` | **Fails, and fails identically on base.** See the note below. The lib and bin targets compile with 5 warnings, all in untouched code (`subscriptions.rs` ModelChoice, `pages.rs` glyph, `theme.rs` LANDING_WIDTH, `workspace.rs` NativeToggle/portal_art). These are the same 5 as on base. Touched code has zero warnings. |
| `flock $L apps/desktop-gpui/scripts/archie.sh test` | lib: **251 passed**, 0 failed (incl. 7 `error_log::tests`). bins: **70 passed**, 0 failed. |
| `flock $L apps/desktop-gpui/scripts/archie.sh build` | release Finished |
| `flock $L apps/desktop-gpui/scripts/archie.sh accept PARITY_ERROR_TRAY_ONLY=1` | `Error tray journey passed` + `Gamescope shell acceptance passed` (archie:~/.cache/gpui-mvp/accept-error-tray.PyF4ms) |
| `flock $L apps/desktop-gpui/scripts/archie.sh accept PARITY_ERROR_TRAY_ONLY=settings` | `Error tray settings regression passed` + `Gamescope shell acceptance passed` (archie:~/.cache/gpui-mvp/accept-error-tray.ZkDGfI) |
| `cargo fmt -- --check` (on Archie) | All files this lane touches are clean. The check still lists beta's own unformatted code in `activity_summary.rs`, `editor.rs`, `editor_element.rs`, and the praxis hunk in `ui.rs` (~L1429). I left those alone to keep the merge clean. |

**`check --all-targets` failure (pre-existing on beta):**
- `tests/remote_gateway.rs:195` and `tests/wire_bytes_bench.rs:674` fail with `E0063: missing field voice in hermes_desktop_gpui::wire::Submit`.
- Beta's `d8eeb20cf9` added `Submit.voice` without updating those integration tests.
- `git diff origin/beta HEAD -- apps/desktop-gpui/tests apps/desktop-gpui/src/wire.rs` is empty, so base fails the same way.
- I did not patch beta's tests in this lane. The fix is a one-line `voice: None,` in each file, and belongs on beta.

**Full default `accept` (no switch), rerun on the new base:**
- It passes `shell_lane`, `shell_r3_journey`, `ux_journey` and `rightbar_journey`.
- It then fails in `quota_tab_journey` with "Artifacts did not replace Quota" (right-sidebar Quota/Artifacts tabs, not Settings or errors).
- An untouched `9476cb9059` worktree fails at the same assertion (archie:~/.cache/gpui-mvp/accept-error-tray-base.*, since removed), so this is still pre-existing.
- My first full run on the rebased head stopped one step earlier in the same journey: `control rightbar-quota not painted`. It clicked the tab right after waiting for it, during the right-sidebar open animation. A rerun got through that step and failed at the same "Artifacts did not replace Quota" as base, so I count it as a flaky race in that journey.
- The journeys after it (composer, transcript, activity, editor, plugins) were not reached on either base or the lane.

**Rebase:** there was one conflict, in `workspace.rs` `disconnected()`. Beta gave it a `cx` parameter and an `end_voice(..)` teardown. I kept both and kept `report_error` beside it. Beta adds no new `banner` writers or readers, and the rebased screenshots show beta's new voice control in the composer, fully visible.

No pytest files were touched. `fixture.py` changes only apply under `PARITY_ERROR_TRAY_ONLY=1`.

## Screenshots (Noah)
`/home/christopher/.hermes/cache/scratch/pantheon-1212/error-tray/` (refreshed from the rebased run)
- `error-tray-stage-dot.png`: chat stage and composer fully visible, no banner, red dot on the gear.
- `error-tray-list.png`: the Errors tab (dark, 1280×860). All 8 rows are shown, ×3 at the top and the long reason fully wrapped at the bottom; the list fills the pane.
- `error-tray-list-1600.png`, `error-tray-list-1280.png`, `error-tray-list-light.png`: the same at 1600×1200 and 1280×800, and in light.
- `error-tray-list-overflow.png`, `error-tray-list-overflow-end.png`: 16 rows at 1280×800, with the bottom fade and then scrolled to the end.
- `error-tray-dot-cleared.png`: the dot is gone after Settings was opened.
- `error-tray-tab-{appearance,chats,status-bar,system,about}.png`: all tabs at 1280×860 (dark).
- `error-tray-tab-*-1600.png`: 1600×1200 (light). `error-tray-tab-*-1280.png`: 1280×800 (light). `error-tray-tab-chats-light.png`.
- `regression/shell-settings-*.png`, `regression/ux-settings-scrolled.png`: the existing Settings journeys at the new size.

## Known limitations / not verified
- Not verified:
  - the narrow (1024×720) viewport for Settings: by the formula the card is 768×540, but it was not screenshotted.
  - the copy-to-clipboard button: hover-only, and clipboard contents were not checked.
  - the classic (non-portal) shell's gear: it uses the same sidebar code path, but was not exercised separately.
  - `rail-settings` dot screenshot: the rail only exists in some layouts, and the harness used the sidebar gear.
- At 1600×1200 the content column (880px) still leaves some empty space to its right in the 1200px card. Rows are capped deliberately so labels and toggles stay close.
- The overflow fade reads its state from the previous frame's scroll metrics. When a list first overflows, the fade appears one frame later.
- Relative times only refresh when the workspace re-renders. There is no timer.
- The 16-tile-limit notice ("Close a tile to open another session.") is now only discoverable through the dot and tray. There is no toast system.
- `plugin_ui.rs` banner sites go through `observe`, so an identical plugin error repeated without anything in between doesn't bump ×N.
- The ×N fold is consecutive-only, per spec: A, B, A gives three rows.
