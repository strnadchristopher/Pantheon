# UX lane: spec audit of `request.md`

Tree: `noah/polish-ux` (base `noah/polish` `a77f7a1553`). Paths are under
`apps/desktop-gpui/`. PNG names are from the acceptance runs: the
baseline set is `/home/christopher/.cache/pantheon-polish/lanes/ux/acceptance.QnNPU27H`
and the final set is `/home/christopher/.cache/pantheon-polish/lanes/ux/acceptance.oUulYqal`.
Line numbers are from the final tree. Status is judged against what the request asks, in the GPUI app.

| # | Item (request.md) | Status | Evidence (file:line + PNG) | Fix |
|---|---|---|---|---|
| 1 | Archie Glass by default | done | `src/theme.rs:100` (`Palette::glass`), shell journey asserts Walglass + transparent + blur + `Blurred` on first launch (`scripts/shell_acceptance.py` `shell_lane`); `shell-first-launch-glass.png`, `shell-walglass-glass.png` | none |
| 1a | 1px faint seam wherever sessions meet, every theme | done | `src/tiling_ui.rs:21` (`seams`, unit-tested in the same file), sidebar hairline `src/sidebar_ui.rs:57`; `shell-two-tiles.png`, `shell-three-tiles.png`, `shell-three-tiles-dark.png` | none |
| 2 | Cull the many Untitled sessions; stop making them | done (GPUI side) | blanks hidden `src/shell_state.rs:165` + `src/ui.rs` `session_rows`; journey asserts 2 hidden; no `session.create` until the first prompt (`src/workspace.rs:2874` behind the outbox guard, composer journey counts zero extra creates) | none; server-side culling is the backend lane's |
| 3 | Auto-archive after 24h, toggle "Auto Archive Inactive Chats" | done | `src/settings_ui.rs:125`, `src/shell_state.rs:254` (`config.set sessions.auto_archive` + days 1); `shell-settings-auto-archive-on.png`, `shell-archived-list.png` | none |
| 4 | Remove header left/right arrows | done | `src/tiling_ui.rs:227` `chat_header` has no back/forward; journey asserts `back`/`forward` absent; `shell-single-header.png` | none |
| 5 | One-session header looks like the tiled header | done | `src/ui.rs` `band` → `chat_header`; `shell-single-header.png` vs `shell-two-tiles.png` | none |
| 6 | Left sidebar blurred + darker | done | `src/theme.rs:112` sidebar veil (alpha 0.62, leak < 10% unit test) | none |
| 7 | New Chat button transparent | done | `src/sidebar_ui.rs:130` (hairline border, no fill) | Icon/label gap was eaten by an empty label child; fixed in `button()` (`src/ui.rs:130`) |
| 8 | Update button white, gear-sized, with badge | partial → done | Was a 75%-grey download glyph, not white. Now a white 28px key + corner badge `src/sidebar_ui.rs:475`; `shell-update-badge.png` | made it literally white (fill), badge on the corner |
| 9 | Composer: grows with text, not focus; transparent; thin line above | done | `src/composer_ui.rs:222` (hairline, no fill); journey asserts focus keeps one line; `composer-empty.png`, `composer-multiline.png`, `composer-archie-glass.png` | none |
| 10 | Plus and mic buttons work | done | `src/workspace_attachments.rs:17`, `src/workspace_dictation.rs:140`; `composer-attachments*.png`, `composer-mic-recording.png`, `composer-dictated.png` | none (real mic/OS picker not automatable headless) |
| 11 | Tiling tooltips; remove ⋯ and fullscreen buttons | done | `src/sidebar_ui.rs:217` tooltips; journey asserts `fullscreen`/`tiling-menu-trigger` absent; `shell-tooltip-layout.png` | none |
| 12 | Steer with follow-ups while the agent works | done | `src/workspace_busy_input.rs:67` (`session.steer`), Alt+Enter queue; `composer-steered.png`, `composer-queued.png`, `composer-steer-recovered.png` | Stop was a taller 14px button beside 12px Steer; unified to 28px/12px |
| 13 | No Classic/Simplified switch | done | switch removed from Settings and welcome (`src/settings_ui.rs`); classic renderer kept hidden | none |
| 14 | On/off settings are toggles | done | every boolean uses `shell_widgets::Switch` (`src/settings_ui.rs`); `shell-settings-appearance.png` | none |
| 15 | Textarea grow/shrink animated | done | `src/editor.rs:88-96` 160 ms ease-out, unit-tested; `composer-mid-animation.png` | none |
| 16 | Model picker opens | done | `src/model_picker.rs:54` → `show_chrome_menu`; `composer-model-open.png` | pill raised to the row's 28px height |
| 17 | Effort slider if there's room | done | `src/chrome_controls.rs:333`; hides under 540px (moves into the popover); `composer-effort-slider.png` | none |
| 18 | Top fade when a message is at the top | done | `src/ui.rs:1172`; `transcript-top-fade.png`, `transcript-glass-top-fade.png` | none (see REPORT: the glass fade reads as a band under the header) |
| 19 | Crucial Electron QOL; subagent bars above the textarea | done | `src/status_stack_ui.rs:62` (subagents, todo, processes, made changes); `activity-two-subagents.png`, `activity-three-expanded.png` | Rows were cramped and misaligned (chevrons and Stop at three x-positions, double hairlines, grey dots). Rebuilt on one row geometry; Stop column asserted in acceptance (`ux_stop_column`) |
| 19a | Other crucial chat items (tools, worktree/made changes, message actions, artifacts) | done / partial | tool rows `src/activity_rows.rs`, message actions (`transcript-*-actions.png`), right sidebar Artifacts + Changes (`rightbar-*.png`). Partial per rightbar report: no Files tab, no remote binary download | "0 files changed +0 −0" row now hidden; closed right sidebar rail removed (opener moved to the header) |
| 20 | Subagent result is a thin item, not a user bubble | done | `src/activity_rows.rs:43`; `activity-result-collapsed.png`, `transcript-background-result.png` | chevron glyph → icon |
| 21 | Gimme design language; code snippet not awful grey | done | code surface ink 2.5%/1.8% (`transcript-code-copy.png`) | activity shelf, status chips, sidebar rows brought in line (see REPORT) |
| 22 | Selectable text; code copy button | done | `src/transcript_selection.rs`, `src/ui.rs:2243`; `transcript-selection*.png`, `transcript-code-copied.png` | none |
| 23 | Settings: Transparent + Blur toggles; Light/Dark/Walglass | done | `src/settings_ui.rs:38-120`; `shell-settings-*.png` | verified the sheet scrolls to its last row (`ux-settings-scrolled.png`) |
| 24 | Model picker shows Auto by default, the picked model after | done | `src/model_picker.rs:66-70`; `composer-model-chosen.png`, `composer-model-reopened.png` | none |
| 25 | Two pre-warmed subagents | missing | no GPUI or backend code found (`agent/subagents` has a prompt-cache warm-up gate only) | out of scope here: backend Python is off-limits for this lane |

## Adversarial pass findings (beyond the bullets)

| Finding | Where | Status |
|---|---|---|
| Grey dot on every sidebar row (appearance plugin) — noise, and its click target hid on hover, so it was a dead button | `src/plugin_ui.rs` `native_session_control` | fixed: colored chats keep a tag; the control moved into the hover actions |
| Row titles 8px right of group headings (empty label child + gap) | `src/ui.rs` `button()` | fixed for every button |
| Clicked buttons stayed filled (focus style had a fill) | `src/ui.rs` `button()` | fixed: focus is a hairline only |
| Closed right sidebar kept a 34px rail with a folder icon | `src/right_sidebar_ui.rs` | fixed: no rail; opener in the top-right chat header with tooltip + Ctrl Alt B |
| Activity shelf: chevrons at three x-positions, Stop not on one edge, double hairline between rows, faint dots, "Collapse subagents" text button | `src/status_stack_ui.rs` | fixed |
| Composer footer controls at 24/28/30px heights and 12/14px type | `src/composer_ui.rs`, `src/model_picker.rs` | fixed: all 28px, 12px |
| Status chips are opaque black slabs over glass | `src/plugin_ui.rs`, `src/chrome_controls.rs`, `src/ui.rs` | fixed: `Palette::chip()` ink wash in glass |
| "0 files changed +0 −0" shown for a clean worktree | `src/status_stack_ui.rs` | fixed: hidden |
| Settings sheet looks clipped at the bottom | overlay content | verified it scrolls (new acceptance step); added a soft fade at the card's foot |
| Clicking a shelf Stop (or the new header opener) stranded keyboard focus on the vanished button: Ctrl+Alt+W and every other shortcut silently did nothing | `src/status_stack_ui.rs`, `src/tiling_ui.rs` | fixed: focus returns to the draft; acceptance closes tiles by keyboard right after a Stop |
| Closing the right sidebar left the pointer on the chat's Close button (double click closed the chat) | `src/tiling_ui.rs` | fixed: opener is rightmost; acceptance checks the spot |
| Focus box stays on every clicked button (gear, +, mic) | `src/ui.rs` `button()`, `src/shell_widgets.rs` | fixed: rings only after Tab/Shift+Tab |
| Model picker doesn't show which model is current | `src/model_picker.rs` | fixed: check mark on Auto or the picked model |
| Composer + is a text glyph next to an icon mic | `src/composer_ui.rs` | fixed: icon button |
| Sidebar veil stops 40px above the window bottom in glass | `src/ui.rs` root | fixed |
| Subagent result rows indented 20px deeper than tool rows | `src/ui.rs` | fixed |
| Right sidebar artifact titles paint their first ~3 glyphs lighter | `src/artifacts_ui.rs` | not fixed (two attempts didn't change it; reverted) |
| Glass top fade makes a band under the header | `src/ui.rs` thread fade | softened, not eliminated (see REPORT) |
