# GPUI workflow parity

Historical Phase 2 passed **34 of 37 scenes** with **3 blocked-by-design**. The native-plugin lane now supplies native producers for those three scenes; its focused checks and captures are recorded below. The complete 37-scene suite has not been re-run on this lane. Phase 1 recorded 13 pass and 24 fail. This phase adds **21 passes**. The native release captured 34 scenes and the Electron reference captured 36 across its full run and focused retries. [Native release log](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/run.log) · [Frame validation](/home/christopher/.cache/noah-lanes/gpui-work/phase2-acceptance-validation.log)

| Scene | Native observed | Behavior parity and concrete check | Native screenshot | Electron screenshot |
| --- | --- | --- | --- | --- |
| welcome | Y | **Pass**. Places opens with matching stage bounds. Escape dismisses it and focuses the compact empty editor. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/welcome.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/welcome.png) |
| empty | Y | **Pass**. Both show an empty transcript and compact composer in the same frame. Native confirms editor focus and mock-model. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/empty.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/empty.png) |
| stream | Y | **Pass**. The held chunk paints within 1 px of Electron's live reply row. Stop occupies the same row as Send. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/stream.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/stream.png) |
| complete | Y | **Pass**. One completed reply with the code fence and no Stop. Chat and full composer bounds match. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/complete.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/complete.png) |
| draft-focused | Y | **Pass**. XTest types into the focused expanded editor. Dock bounds match. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/draft-focused.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/draft-focused.png) |
| draft-blurred | Y | **Pass**. A click outside the editor removes focus while preserving the draft and full dock. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/draft-blurred.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/draft-blurred.png) |
| draft-refocused | Y | **Pass**. Pointer refocus puts the caret at the end. XTest appends the suffix and the full dock stays in place. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/draft-refocused.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/draft-refocused.png) |
| palette | Y | **Pass**. Ctrl+K focuses search and Escape returns to the draft. All 84 labels in six groups match Electron in order. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/palette.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/palette.png) |
| overlay-capabilities | Y | **Pass**. XTest switches to Skills, searches for calendar and returns to the same chat. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/overlay-capabilities.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/overlay-capabilities.png) |
| overlay-connections | Y | **Pass**. XTest adds an MCP server and observes the saved connection in the refreshed list. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/overlay-connections.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/overlay-connections.png) |
| overlay-library | Y | **Pass**. The empty Library opens over the same session. Images and All change the collection through XTest, then Close returns to the chat. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/overlay-library.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/overlay-library.png) |
| overlay-routines | Y | **Pass**. New routine opens the editor. XTest enters name, schedule and prompt, saves and observes the reloaded entry. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/overlay-routines.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/overlay-routines.png) |
| overlay-agents | Y | **Pass**. New agent opens the editor. XTest creates the profile and observes it in the roster. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/overlay-agents.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/overlay-agents.png) |
| overlay-return | Y | **Pass**. Escape dismisses Capabilities and reveals the same chat and single completed reply. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/overlay-return.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/overlay-return.png) |
| plugin-block | Y | **Native producer verified**. Tab reaches the compiled directive button; Enter increments once and preserves focus. | [Native](/home/christopher/.cache/noah-lanes/gpui-plugins/.lane/plugin-scenes-final/plugin-block/frames/plugin-block.png) | Prior Electron activation failed; see historical notes. |
| plugin-page | Y | **Native producer verified**. Compiled Probe page mounts and Close returns to chat. | [Native](/home/christopher/.cache/noah-lanes/gpui-plugins/.lane/plugin-scenes-final/plugin-page/frames/plugin-page.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/plugin-page.png) |
| plugin-workspace | Y | **Native producer verified**. Palette command mounts the compiled workspace pane. | [Native](/home/christopher/.cache/noah-lanes/gpui-plugins/.lane/plugin-scenes-final/plugin-workspace/frames/plugin-workspace.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/plugin-workspace.png) |
| layout-grid | Y | **Pass**. Three Grid panes remain on the same row in the matched fixture. Body edges agree within 1 px. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-grid.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-grid.png) |
| layout-columns | Y | **Pass**. Three Columns panes remain on the same row. Body edges agree within 1 px. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-columns.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-columns.png) |
| layout-master | Y | **Pass**. Master and both stack panes match header and split placement within 1 px. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-master.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-master.png) |
| layout-dwindle | Y | **Pass**. The left pane and two stacked right panes match the reference edges in the taller landscape fixture. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-dwindle.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-dwindle.png) |
| layout-portrait | Y | **Pass**. Both real windows resize to 1080 × 1280 and stack three panes. Body edges agree within 1 px. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-portrait.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-portrait.png) |
| layout-flipped | Y | **Pass**. Flip puts the master above two side-by-side panes at the reference split. Toggling restores the arrangement. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-flipped.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-flipped.png) |
| layout-fullscreen | Y | **Pass**. The active pane expands above the 36 px header strip. The toggle restores all panes. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-fullscreen.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-fullscreen.png) |
| layout-sidebar-resized | Y | **Pass**. The real 40 px drag widens both sidebars from 340 to 380 px. Pane edges agree within 2 px. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-sidebar-resized.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-sidebar-resized.png) |
| layout-workspaces | Y | **Pass**. Save, rename, dismiss and restore work through the tiling menu and Ctrl+Alt+O. Layout and orientation preferences are available. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/layout-workspaces.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/layout-workspaces.png) |
| resize-compact | Y | **Pass**. Actual client resize to 1024 × 768 rewraps the same reply. Chat and composer bounds match the reference. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/resize-compact.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/resize-compact.png) |
| theme-portal-dark | Y | **Pass**. Portal dark still paints the settled conversation with the reference rail, chat, and composer bounds. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/theme-portal-dark.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/theme-portal-dark.png) |
| theme-portal-light | Y | **Pass**. Selecting Light keeps the Portal shell and settled conversation. The rail, chat, and composer bounds match. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/theme-portal-light.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/theme-portal-light.png) |
| theme-archie | Y | **Pass**. The synthetic palette paints the glass backdrop and narrower rail. The chat and dock retain reference placement. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/theme-archie.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/theme-archie.png) |
| theme-classic | Y | **Pass**. Classic has its own toolbar, left Sessions pane, transcript wrapping and compact dock. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/theme-classic.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/theme-classic.png) |
| boot-error | Y | **Pass**. Details shows the fixture failure. Repair install, Machine settings, Open logs and recent logs appear together. Retry recovers. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/boot-error.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/boot-error.png) |
| reconnecting | Y | **Pass**. A real WebSocket drops and the next handshake is held. Send is disabled and the draft holds its dock footprint. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/reconnecting.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/reconnecting.png) |
| reconnected | Y | **Pass**. A new WebSocket resumes the original session with one reply and the preserved draft. Send becomes enabled. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/reconnected.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/reconnected.png) |
| tray-restored | Y | **Pass**. Private StatusNotifierItem registration succeeds. WM_DELETE_WINDOW hides the real window and D-Bus Activate restores the same draft and session. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/tray-restored.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/tray-restored.png) |
| fork-quota | Y | **Pass**. Four scoped quota chips include Unsupported and 82% / 37%. Search filters and selects Second Model for the new session. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/fork-quota.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/fork-quota.png) |
| update-notification | Y | **Pass**. A shared loopback release manifest lights the bell and supplies one Update action. A private XTest click opens the release page. | [Native](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/frames/update-notification.png) | [Electron](/home/christopher/.cache/noah-lanes/gpui-work/phase2-reference-accepted/frames/update-notification.png) |

## Delta from phase 1

- Streaming and reconnecting hold the reference transcript and composer rows. Startup recovery groups the actions and exercises Retry against the repaired fixture.
- The palette now matches the rendered Electron inventory exactly. Entries for unported surfaces remain visibly disabled. [Native inventory](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-native/private/palette-inventory.json) · [Electron inventory](/home/christopher/.cache/noah-lanes/gpui-work/phase2-palette-order/private/palette-inventory.json)
- Management overlays now exercise inventory search and Gateway-backed creation. These journeys cover the saved connection, routine and agent. Electron also offers management destinations beyond the exercised workflows, including Messaging and routine templates.
- The pane solver follows Electron's tiling engine. The 1440 px fixture gives the tracks room for their 320 px floor. Dwindle uses the taller landscape fixture. The portrait runner selects Columns before resizing above the Portal sidebar breakpoint. The sash runner uses Master and finds a hittable separator. Both retain their geometry assertions. [Portrait and sash runs](/home/christopher/.cache/noah-lanes/gpui-work/phase2-portrait-wide/run.log) · [Dwindle run](/home/christopher/.cache/noah-lanes/gpui-work/phase2-dwindle/run.log)
- Archie Glass, Classic chrome and the quota chips have paired captures. Model selection coverage is for a draft that creates a session.
- GPUI polls Electron's fork release feed and opens the release page from Update. Electron applies its packaged archive in-app. The private URL opener recorded the native click. [Update action run](/home/christopher/.cache/noah-lanes/gpui-work/phase2-update-action/run.log)

- The focused intro journey exercised menu placement and switching, focus restoration, approval, stay-open reasoning effort and usage decline through XTest. [Intro controls run](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-intro/run.log)

## Historical blocked scenes and exact errors

The native release driver exited 2 with the following output.

    Missing observations: plugin-block, plugin-page, plugin-workspace

- The Electron transcript test reported `expect(locator).toBeVisible() failed` for `getByTestId('parity-transcript-block').getByText('Activations: 1')` after Enter. Its call log reported `Target page, context or browser has been closed`. [Reference shard 1](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-electron-1/run.log)
- The other two plugin journeys completed in Electron. At that phase GPUI needed an architecture decision; this lane implements the chosen native Rust host. [Reference shard 2](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-electron-2/run.log)
- The earlier portrait reference failed with TimeoutError: locator.evaluate: Timeout 30000ms exceeded while waiting for the sidebar at the medium width. The corrected portrait and sidebar drag both completed. [Reference shard 3](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-electron-3/run.log) · [Corrected captures](/home/christopher/.cache/noah-lanes/gpui-work/phase2-portrait-wide/run.log)

## Build and reproduction

Run from the repository root. The wrappers start private display servers and D-Bus sessions with synthetic profiles. The reference uses the prebuilt phase-one Electron oracle.

```sh
work="$HOME/.cache/noah-lanes/gpui-work"
prior="$HOME/.cache/noah-gpui100-195ce51"
export PATH="$prior/probe-tools:$PATH"
bash "$work/build-phase2.sh"
bash "$work/native-final.sh" "$work/native-new" "$work/target/release/hermes-desktop-gpui"
cat "$work/native-new/private/driver.status"

for shard in 1 2 3; do
  bash "$work/electron-run.sh" "$work/electron-new-$shard" --fully-parallel --shard="$shard/3"
done
```

[Release build](/home/christopher/.cache/noah-lanes/gpui-work/phase2-final-verified-build.log) · [Native wrapper](/home/christopher/.cache/noah-lanes/gpui-work/native-final.sh) · [Electron wrapper](/home/christopher/.cache/noah-lanes/gpui-work/electron-run.sh)

```sh
export TMPDIR="$work/tmp" XDG_CACHE_HOME="$work/cache" CARGO_HOME="$work/cargo"
export CARGO_TARGET_DIR="$work/test-target" CARGO_NET_OFFLINE=true
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib
python3 -B -m unittest discover -s apps/desktop-gpui/scripts
python3 -B apps/desktop-gpui/scripts/test_transcript_highlight.py "$prior/transcript-assets.1hqqDf/transcript-highlight.mjs"
```

All 21 Rust tests, 15 native Python tests and 15 tests of the since-removed parity harness passed. Native Python discovery skipped the separately invoked highlight test, which also passed. [Test log](/home/christopher/.cache/noah-lanes/gpui-work/phase2-acceptance-tests.log)

## Native plugin lane (2026-12-08)

The decision is a compiled Rust registry, with no embedded web view. See
[PLUGINS.md](PLUGINS.md) for the API, feature flags, scoped transport and repeatable
porting recipe. The three former blockers now run through `parity_driver.py
--scene <name>` with `--features plugin-parity`. These are native behavioral
producer checks; they do not assert pixel equality with React surfaces.

The ports use a synthetic board containing all 39 public GenUI block types and
three Today-only types. The comparison host executes the actual read-only
Electron reference modules, with synthetic gateway replies and a synthetic
photo on a private Xvfb. GPUI runs on private headless Gamescope because this
host's Xvfb cannot present its Vulkan surface.

Native and reference screenshots, interaction observations, build/test logs,
remaining fidelity limits and exact reproduction commands are listed in the
lane's untracked `.lane/REPORT.md`. In particular, animated simulation drawings,
perspective layer manipulation and the richer chart variants remain incomplete;
the catalog coverage test does not imply complete visual parity for them.

## Approved Electron parity checklist (2026-12-15)

Christopher approved this scope from the Electron feature audit. This list is reconciled against
beta `f53326bc25` and the recovered revive-ui work. The rules are the same for every item: keep
the outcome rather than the pixels, give each action one home (palette, key and button run the
same handler), keep the UI flat and quiet, treat the gateway as the authority, and give every
port a check. "Done" means it is implemented, built and exercised by the acceptance journey named
in the row on Archie (2026-12-15), with the captures looked at.

| # | Item | State | Where / check |
|---|---|---|---|
| P0-1 | Chat search | Done | Sidebar field (`sidebar_search.rs`), debounced `session.list` query shared with History, results in place, pinned first, Esc/clear, Ctrl/⌘ Shift K, palette "Search chats". `PARITY_REVIVE_ONLY` §5. **Gap:** rows from other profiles ("hidden agents") need profile routing, which GPUI doesn't have yet. |
| P0-2 | Built-in slash commands | Done | `slash_ui.rs`: the completion list shows commands and skills. `/new` and a bare `/model` run the window's own handlers. Every other command goes through `command.dispatch` and follows its directive (exec output row, send/skill, prefill). `PARITY_REVIVE_ONLY` §3. |
| P0-3 | Context usage | Done | Radial meter to the right of Live voice (`context_ui.rs`, `quota_ring::ring_sized`). Its popover opens above the meter, kept inside the window, and the meter toggles it. On by default; Settings → Chats turns it off. The recovered status-bar chip stays opt-in. `PARITY_REVIVE_ONLY` §4, `PARITY_FIVE_ONLY` §3, and in a board chat `PARITY_PROJECT_BOARD_ONLY` (`check_session_controls`). |
| P0-4 | Settings pages (Model, Chat, Safety, Memory & Context, Voice, Tools, API keys, Accounts, Advanced) | **Not started** | Voice already exists. Next step: an agent-scoped nav + body inside the Settings card, built on `config.get` / `config.set` / `toolsets.list` / `tools.configure` / `model.save_key`, all of which are in the contract. Presentation only. |
| P0-5 | Terminal pane | Issue (draft below) | Not built, by decision. |
| P0-6 | Messaging page | **Not started** | The palette still opens Connections. Next step: a page per platform over the gateway's existing platform config. Which RPCs Electron's page calls still needs checking against the upstream checkout. |
| P0-7 | Profiles / New window | Issue (draft below) | Not built, by decision. |
| P1-9 | Browser / preview pane | Issue (draft below) | Not built, by decision. |
| P1-10 | Spawn tree | Already on beta | Subagent cards above the composer open their child session as a new tile through `open_stored` (`status_stack_ui.rs`). Exercised by `PARITY_PRAXIS_ONLY=activity` (the card click asserts one more tile, focused, with the "Subagent of" header). |
| P1-11 | Logs + System | Done (code) | Settings → System: health, recent gateway logs and the logs folder (local machine), Reconnect, and Restart Hermes (`/restart` through `command.dispatch`, behind a confirmation). Palette: System, Restart Hermes, Toggle logs. `PARITY_REVIVE_ONLY` §7 (recent logs, Restart asks first, Cancel sends nothing). A confirmed restart is checked by hand only. |
| P1-16 | Math and Mermaid rendering | **Not started** | Needs a TeX subset layout and a Mermaid (flowchart/sequence) layout in the markdown blocks. The GenUI flow board (`plugin_widgets.rs`) is the nearest renderer to build on. |
| P1-17 | Keybind editor | **Not started** | Step 1: move `ui::bind` onto one table that drives the bindings, the palette hints (`palette_ui::shortcut_hint`) and a Settings list. Step 2: overrides saved in ui-settings and rebound at runtime. |
| P1-18 | Quick entry | **Not started** | GPUI has no global OS hotkey. Options: a `--quick-entry` launch that forwards to the running window (the desktop binds it), or a platform hotkey crate (not in `Cargo.lock`). |
| P2 | Computer use (Open Screen) | Done, partial | Header monitor button (active chat), Ctrl/⌘ Shift S, palette "Open Screen". `screen_ui.rs` covers the sessions area: the bot screen on the left (`display.thumbnail` about once a second while the agent drives and the view is open), the live chat on the right (`chat_surface`, so composer, approvals and Stop all work). Start, Take over (`display.observe` → `display.lease.acquire`), and Hand back (`display.lease.release` with the same viewer id). Closing (Esc or ×) keeps the human's lease. The view replaces the sessions under it, so one composer shows. `PARITY_REVIVE_ONLY` §6. **Gap:** keyboard and pointer input while a person holds the lease needs a native RFB client on `/api/display/ws` (ticket from `display.observe`). The gateway deliberately withholds thumbnails during takeover. |

New session controls also work in Kanban threads. The board panel's chat is a real tile, so the
next-prompt suggestion, slash commands and the composer meter all apply there. Computer use is
per profile, not per chat.

### Issue drafts (for Noah to file)

**Terminal pane in the right sidebar.** Add a third right-sidebar tab next to Artifacts and
Changes. It runs a shell in the project's working directory and follows the active chat's
project. It stays alive while hidden (switching tabs or closing the sidebar never kills it). It
is opened from the palette's "Toggle terminal". Open questions: which PTY crate (none is in
`Cargo.lock`), and whether remote machines use the gateway's terminal backend.

**Profiles and New window.** Create, rename and delete profiles, open a profile in a new window,
and set the default. Add a New window command too. Each window binds one verified profile, and
drafts stay keyed per profile as they already are. Depends on GPUI multi-window state (one
`Workspace` per window).

**Browser / preview pane.** This is how `desktop_preview` and `drive_preview` show up. GPUI has
no webview, so decide between (a) a native page reader plus "Open in browser" and (b) a
separately hosted browser window. Either way, nothing should open or grab focus just because a
tool produced output.
