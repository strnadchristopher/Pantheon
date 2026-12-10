# Shell lane report (design owner)

Branch `noah/polish-shell`. Product: `apps/desktop-gpui`. `apps/desktop` was not touched.

## Commits

| Commit | What |
| --- | --- |
| `5c6a70d612c` | Archie Glass default, saved window look (`window-look.json`), Appearance settings, the `Switch` component, the Classic/Simplified switch removed, the fixture and the acceptance journey. |
| `0c8358ac190` | WIP snapshot taken at the quota stop. Holds the sidebar, header, seams, tiling-button, update-button, archive and Untitled work, keyboard-focus fixes, seam tests, and icons recoloured to `currentColor`. It's a snapshot rather than per-item commits because the lane stopped mid-way and amending isn't allowed. |
| `396c32dc530` | Design pass: switch states, the chosen segment, the overlay header and focus rings. |

## Verification

All of these were run through the Archie bridge on the final tree:
- `archie lib`: 112 passed.
- `archie bin`: 14 passed, including the three seam tests in `tiling_ui`.
- `archie acc`: the release build plus the rendered journey ended with "Gamescope shell acceptance passed" and wrote `shell-quota-refreshed.png`.
- `scripts/test_bundled_icons.py`: OK.

**Artifacts:** `/home/christopher/.cache/pantheon-polish/lanes/shell/acceptance.xIq28hQs`. I read the PNGs:

| Requirement | Screenshot |
| --- | --- |
| First launch in glass, sidebar over a bright wallpaper | `shell-first-launch-glass` |
| Two and three tiles with seams | `shell-two-tiles`, `shell-three-tiles`, `shell-three-tiles-dark` |
| Single-session header | `shell-single-header`, `shell-header-sidebar-hidden` |
| Appearance page with toggles | `shell-settings-appearance`, `-light-glass`, `-light-opaque`, `-dark-opaque`, `-walglass`, `shell-walglass-glass` |
| Archived list | `shell-archived-list` |
| Update badge | `shell-update-badge` |
| Tooltip over a tiling button | `shell-tooltip-layout` |

## Items

1. **Archie Glass default.** Done.
   - `UiSettings.appearance` defaults to Walglass, and transparent and blur default to true.
   - The look is applied at startup from the local `window-look.json` cache (so the first frame is right), then from the synced settings.
   - Without a wal-glass palette it falls back to the Dark palette and keeps transparency.
   - The journey asserts Walglass, transparent, blur and `Blurred` on first launch, then shows `walglass-glass` after a palette is written.
2. **Appearance settings.** Done.
   - Light/Dark/Walglass segmented control, a Transparent switch, and a Blur switch that is disabled while Transparent is off.
   - The Portal/Archie buttons are removed.
   - Every combination is screenshotted and legible.
3. **Seams.** Done.
   - 1px `palette.hairline`: each tile paints only its right and bottom edges, and only internal ones. Unit tests prove every seam is painted once and the outer edge never is.
   - There is a hairline between the sidebar and the stage.
4. **Header.** Done.
   - Back/forward and the tab strip are removed.
   - A lone chat uses the same transparent name + close header as tiles. When the sidebar is hidden, the leading tile's header shows a "Show sidebar" button.
   - The back/forward keybindings still exist.
5. **Sidebar legibility.** Done.
   - In glass the sidebar has a darker veil derived from the backdrop hue (alpha 0.62); a unit test checks wallpaper leak is < 0.1.
   - New chat is transparent with a hairline border.
6. **Update button.** Done. Ink icon, the same 28px box as the gear, a dot badge when `update_count() > 0`, hidden otherwise, and a tooltip.
7. **Tiling buttons.** Done.
   - Grid/Master/Dwindle/Columns/Flip have tooltips.
   - The ⋯ and fullscreen buttons are removed. Flip, Re-tile, Save workspace and the tiling settings are in Ctrl+P.
   - `tiling_menu_button` is kept as `#[allow(dead_code)]`.
8. **Classic vs Simplified.** Done. The switch is removed from settings and welcome; the classic renderer itself is kept (hidden). "Use Electron app instead" was kept in Settings → More and renamed "Use the Electron app instead".
9. **Switch component.** Done. One `Switch` (`shell_widgets.rs`) is used for every boolean setting: appearance, chats, status bar, tiling, disk cleanup and Talk like me. **"Auto Archive Inactive Chats" is partial; see the contract gap below.**
10. **Archived.** Done.
    - An entry sits at the bottom of the list, opening a list with Back and Load more.
    - Hover actions on each row: Archive on normal rows, Restore on archived rows. Clicking a row opens it.
    - The entry is hidden if `session.list archived:"only"` is rejected.
    - Ctrl+P has "Archived chats" and "Archive this chat".
    - Verified against the fixture only, not a real backend.
11. **Untitled rows.** Done. Rows with an empty or "Untitled" title and no preview are hidden, unless that row is the chat on screen. Also hidden in Ctrl+P search. The journey asserts 2 hidden.
12. **Design and consistency pass.** Done for the shell surfaces.
    - Overlay header: 16px semibold title, close icon with tooltip, hairline below.
    - Switches clearly show on/off (gpui's `Hsla::blend` kept the faint alpha, so "on" looked like "off").
    - The chosen segment is visible in Light.
    - Neutral focus rings: GPUI has no focus-visible, so the brand-blue ring lingered after every click.
    - Idle chats no longer show an activity dot.

## Contract gap: auto archive (exactly what is missing)

Noah's contract is that the toggle should drive `sessions.auto_archive` (bool), with `sessions.auto_archive_days = 1` when turned on. The GPUI backend connection cannot reach those keys:

- `config.get` and `config.set` in `tui_gateway/methods_config.py` and `methods_config_set.py` dispatch through fixed allowlists (`_CONFIG_GETTERS`, `_CONFIG_SETTERS`). Neither has `sessions.auto_archive` or `sessions.auto_archive_days`, so both answer 4002 "unknown config key".
- Electron writes these keys through REST `PUT /api/config` on the web server (`saveHermesConfig` in `apps/desktop/src/app/settings/auto-archive.ts`). GPUI has no client for that API.
- No other gateway method (`desktop.ui_settings.*`, `cleanup.configure`) writes them.

So, as instructed, the toggle stays on `UiSettings.auto_archive_inactive` (stored snake_case, default true). **Nothing acts on it yet: chats are not auto-archived from GPUI.**

To finish it, the backend needs:
- a `config.get` getter for `sessions.auto_archive` returning `{value: bool, days: int}`;
- a `config.set` setter for `sessions.auto_archive` that writes both keys, with days = 1 when turned on.

Then GPUI swaps the UiSettings write in `shell_state.rs::set_auto_archive` for that call. The Archived empty-state copy no longer promises auto-archiving.

## Fixes found along the way

- **Keyboard focus was stranded** after clicking a button that disappears with its click (show sidebar, a tile's close button, a row's Archive/Restore). Focus stayed on the unpainted button, so Ctrl+Alt+Enter and typing were silently dropped. These now hand focus to the active draft. The journey now creates three tiles with the keyboard only.
- The tests in `tiling_ui` failed to compile because `use super::*` let gpui's `test` macro shadow `#[test]`. They now use explicit imports.

## Uncertainties and notes

- **The fixture wallpaper is synthetic.** It's painted only in fixture mode with glass on, because headless gamescope shows nothing behind the window. Real compositor blur is not verified here.
- The first launch in the fixture shows the Dark fallback because no wal-glass palette exists. The journey then writes one and shows Walglass.
- **Formatting is not checked.** I couldn't run `cargo fmt` locally (cargo isn't on PATH on Noah, and running rustfmt through rustup needed approval). The last commit was hand-formatted, and its added lines are ≤ 100 columns. The base tree was not fmt-clean, so a crate-wide `cargo fmt` would touch other lanes' files.
- The grey control on each sidebar row comes from `native_session_control` (a native plugin), not from this lane.
- The composer's opaque band and its dropdowns belong to the composer lane.
