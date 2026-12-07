# GPUI workflow parity

Native release captures cover **33 of 37 scenes** across the private runs. The latest release launch recorded **33** and the driver exited **2**. The Electron reference produced **33** frames across the paired runs. Placement was compared using measured control bounds and screenshots. The table reports a failure where a material behavior or placement still differs or the reference could not complete the scene.

All 33 native frames in the final run passed individual schema, anchor and pixel checks. The focused intro exercise also passed XTest checks for menu placement and switching, focus restoration, approval, stay-open reasoning effort, and usage decline. [Observation validation](/home/christopher/.cache/noah-lanes/gpui-work/final-observations.log) · [Intro controls run](/home/christopher/.cache/noah-lanes/gpui-work/release-intro-controls/run.log)

| Scene | Native observed | Behavior parity and concrete check | Native screenshot | Electron screenshot |
| --- | --- | --- | --- | --- |
| welcome | Y | **Pass**. Places opens with matching stage bounds. Escape dismisses it and focuses the compact empty editor. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/welcome.png) | [electron-recovery](/home/christopher/.cache/noah-lanes/gpui-work/electron-recovery/frames/welcome.png) |
| empty | Y | **Pass**. Both show an empty transcript and compact composer in the same frame. Native confirms editor focus and mock-model. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/empty.png) | [electron-recovery](/home/christopher/.cache/noah-lanes/gpui-work/electron-recovery/frames/empty.png) |
| stream | Y | **Fail**. The held chunk and accessible Stop are observed. The native live reply and Stop occupy different rows within their surfaces. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/stream.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/stream.png) |
| complete | Y | **Pass**. One completed reply with the code fence and no Stop. Chat and full composer bounds match. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/complete.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/complete.png) |
| draft-focused | Y | **Pass**. XTest types into the focused expanded editor. Dock bounds match. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/draft-focused.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/draft-focused.png) |
| draft-blurred | Y | **Pass**. A click outside the editor removes focus while preserving the draft and full dock. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/draft-blurred.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/draft-blurred.png) |
| draft-refocused | Y | **Pass**. Pointer refocus puts the caret at the end. XTest appends the suffix and the full dock stays in place. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/draft-refocused.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/draft-refocused.png) |
| palette | Y | **Fail**. Ctrl+K focuses search and Escape dismisses the palette. The top placement matches, but GPUI has a smaller command inventory and different row order. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/palette.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/palette.png) |
| overlay-capabilities | Y | **Fail**. The page covers the same chat and the close target clears the caption controls. Native lacks the reference inventory navigation and search. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/overlay-capabilities.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/overlay-capabilities.png) |
| overlay-connections | Y | **Fail**. The page opens and closes over the original chat. Native lists local readiness and lacks the reference connection management controls. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/overlay-connections.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/overlay-connections.png) |
| overlay-library | Y | **Pass**. The empty Library opens over the same session. Images and All change the collection through XTest, then Close returns to the chat. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/overlay-library.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/overlay-library.png) |
| overlay-routines | Y | **Fail**. The empty list loads and Close returns to the original chat. The reference New routine actions and editor are absent. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/overlay-routines.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/overlay-routines.png) |
| overlay-agents | Y | **Fail**. The page opens and Close returns to the same session. Native lists profiles and lacks the reference agent management controls. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/overlay-agents.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/overlay-agents.png) |
| overlay-return | Y | **Pass**. Escape dismisses Capabilities and reveals the same chat and single completed reply. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/overlay-return.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/overlay-return.png) |
| plugin-block | N | **Fail**. Native has no desktop plugin renderer for the React ::parity directive. Electron timed out waiting for Activations: 1 after Enter. | — | — |
| plugin-page | N | **Fail**. Electron opens and closes Probe page. Native has no contributed page registry or renderer. | — | [electron-independent](/home/christopher/.cache/noah-lanes/gpui-work/electron-independent/frames/plugin-page.png) |
| plugin-workspace | N | **Fail**. Native has no desktop plugin palette registration or workspace mount. Electron timed out waiting for probe-openWorkspace after Enter. | — | — |
| layout-grid | Y | **Fail**. Three tiles and selection pass. The reference renders three columns in this fixture, while native wraps the third tile onto a second row. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-grid.png) | [electron-tiling](/home/christopher/.cache/noah-lanes/gpui-work/electron-tiling/frames/layout-grid.png) |
| layout-columns | Y | **Fail**. Three tiles and selection pass. The native width floor wraps the third tile while the reference keeps it on the same row. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-columns.png) | [electron-tiling](/home/christopher/.cache/noah-lanes/gpui-work/electron-tiling/frames/layout-columns.png) |
| layout-master | Y | **Fail**. The master and two stacks appear in the same order. The native tile header and lower split sit at different heights. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-master.png) | [electron-tiling](/home/christopher/.cache/noah-lanes/gpui-work/electron-tiling/frames/layout-master.png) |
| layout-dwindle | Y | **Fail**. Three tiles and selected state pass. The preview pair shows different tile header and split placement. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-dwindle.png) | [electron-tiling](/home/christopher/.cache/noah-lanes/gpui-work/electron-tiling/frames/layout-dwindle.png) |
| layout-portrait | Y | **Fail**. Native resizes to 860 × 1280 and stacks three panes. Electron times out finding Layout: columns after the viewport switch. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-portrait.png) | — |
| layout-flipped | Y | **Fail**. Both flip the master above the two other tiles. The native lower panes start at a different height. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-flipped.png) | [electron-independent](/home/christopher/.cache/noah-lanes/gpui-work/electron-independent/frames/layout-flipped.png) |
| layout-fullscreen | Y | **Fail**. The real toggle expands the active tile and restores the layout. Native and Electron place the remaining header strip differently. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-fullscreen.png) | [electron-independent](/home/christopher/.cache/noah-lanes/gpui-work/electron-independent/frames/layout-fullscreen.png) |
| layout-sidebar-resized | Y | **Fail**. Native grows the sidebar by drag and retains three tiles. Electron's observed sidebar stays at 280 px against the required >300 px. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-sidebar-resized.png) | — |
| layout-workspaces | Y | **Fail**. Menu order, Escape focus return, save and Ctrl+Alt+O work. Native restores the saved layout but lacks workspace name editing and tiling preferences. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/layout-workspaces.png) | [electron-independent](/home/christopher/.cache/noah-lanes/gpui-work/electron-independent/frames/layout-workspaces.png) |
| resize-compact | Y | **Pass**. Actual client resize to 1024 × 768 rewraps the same reply. Chat and composer bounds match the reference. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/resize-compact.png) | [electron-tiling](/home/christopher/.cache/noah-lanes/gpui-work/electron-tiling/frames/resize-compact.png) |
| theme-portal-dark | Y | **Pass**. Portal dark still paints the settled conversation with the reference rail, chat, and composer bounds. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/theme-portal-dark.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/theme-portal-dark.png) |
| theme-portal-light | Y | **Pass**. Selecting Light keeps the Portal shell and settled conversation. The rail, chat, and composer bounds match. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/theme-portal-light.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/theme-portal-light.png) |
| theme-archie | Y | **Fail**. The synthetic palette applies and the narrower Portal rail matches. Native uses an opaque field instead of the glass backdrop. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/theme-archie.png) | [electron](/home/christopher/.cache/noah-lanes/gpui-work/electron/frames/theme-archie.png) |
| theme-classic | Y | **Fail**. Classic removes the Portal rail and places the Sessions sidebar on the left. The Classic toolbar, transcript wrapping and dock still differ. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/theme-classic.png) | [electron-independent](/home/christopher/.cache/noah-lanes/gpui-work/electron-independent/frames/theme-classic.png) |
| boot-error | Y | **Fail**. The injected failure exposes Details and Retry recovers when the fixture gate clears. Native lacks the reference recovery links and places Retry lower. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/boot-error.png) | [electron-recovery](/home/christopher/.cache/noah-lanes/gpui-work/electron-recovery/frames/boot-error.png) |
| reconnecting | Y | **Fail**. A real WebSocket is dropped and the next handshake is held. The draft survives and Send is disabled, but its dock footprint differs. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/reconnecting.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/reconnecting.png) |
| reconnected | Y | **Pass**. A new WebSocket resumes the original session with one reply and the preserved draft. Send becomes enabled. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/reconnected.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/reconnected.png) |
| tray-restored | Y | **Pass**. Private StatusNotifierItem registration succeeds. WM_DELETE_WINDOW hides the real window and D-Bus Activate restores the same draft and session. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/tray-restored.png) | [electron-recovery](/home/christopher/.cache/noah-lanes/gpui-work/electron-recovery/frames/tray-restored.png) |
| fork-quota | Y | **Fail**. The four accounts and 82% / 37% are read from scoped gateway data. Search opens and filters the draft model catalog, but quota and picker placement differ. | [release-contract](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/frames/fork-quota.png) | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/fork-quota.png) |
| update-notification | N | **Fail**. Electron displays the badge and one Update action. Native has no Desktop release status source or update action. | — | [electron-rest](/home/christopher/.cache/noah-lanes/gpui-work/electron-rest/frames/update-notification.png) |

## Changes verified

- The synthetic gateway now answers the same scoped Library and Routines read shapes used by the production bridge. Library exposes the four collections and live search. Page overlays stay mounted over their chat and clear the caption controls.
- The settled Portal composer holds the full layout while working in the chat. Draft text holds the layout when focus leaves. The command palette opens at the top and sends keyboard focus to search.
- A lost Gateway transport leaves the chat and draft visible. The client makes bounded reconnect attempts and resumes the active session on the replacement transport. The reconnect fixture closes a real private WebSocket and holds the next handshake.
- The Linux tray sidecar waits for X11 to remap a window before requesting input focus. The parity driver records D-Bus error replies and verifies pointer delivery before clicking. The tray journey can focus the draft with the native Compose shortcut.
- Startup recovery exposes the raw detail and a retry control. A private failure gate lets retry exercise the successful fixture startup.
- The native tiling menu exposes Save workspace, Workspaces and settings…, and Re-tile in reference order. The driver exercises menu dismissal, keyboard picker opening and restoration of the saved layout.
- Appearance can select Archie Glass using the validated local palette format and switch to a separate Classic shell. The profile-scoped quota strip and searchable draft model picker use the real gateway contracts.
- The capture harness uses Gamescope's full-composition Wayland request for a 1600 × 1400 output, centers the X11 client at the same origin and crops without resampling. Electron capture retries until consecutive frames agree, preserves anchor assertions and runs independent workflows after earlier failures. [Gamescope screenshot protocol](https://github.com/ValveSoftware/gamescope/blob/3.17.0/protocol/gamescope-control.xml)

## Remaining gaps and exact run errors

Latest release driver output.

```text
Missing observations: plugin-block, plugin-page, plugin-workspace, update-notification
```

- `plugin-block`, `plugin-page`, `plugin-workspace` have no native producer. The disk plugins register React components and commands through Electron's Desktop contribution host. GPUI has no compatible host for those contributions. The Electron block failed with `getByTestId('parity-transcript-block').getByText('Activations: 1')` after Enter. The Electron workspace failed with `getByTestId('probe-openWorkspace')` after Enter.
- `update-notification` has no native producer or Desktop release status source. The reference scene injects Electron's `hermes:fork-update:status` event and observes one Update action.
- Electron's portrait run failed with `locator.click: Timeout 30000ms exceeded` waiting for `getByRole('button', { name: 'Layout: columns', exact: true })`. Its sidebar sash run failed with `Expected: > 300 / Received: 280`.
- The first Electron tiling run established that one Ctrl+Alt+Enter creates one additional chat. It failed with `Expected: 3 / Received: 2`. The corrected setup checks the first addition and then repeats the same shortcut.
- Earlier native runs recorded `Compositor output and X11 root differ in size; a 1:1 output is required` when the screenshot tool returned the focused client instead of the entire Gamescope output. One release tray run recorded `XTest pointer did not reach client coordinates 816, 439` before verification of both Gamescope motion paths was added.
- Model selection is implemented for a draft that creates a new session. In-session switching, confirmation and deferred changes remain open. Classic chrome, the full command list, full page actions, and the remaining tile geometry differences are recorded in the table.

The strict observation validator also reports out-of-bounds Electron tile 3 anchors for Grid and Columns at `[61606, 3520, 82086, 52416]` in 1/64 px. Both Electron screenshots remain linked as diagnostic captures of the observed layout.

## Build and reproduction

Run from the repository root. The build and capture directories below are scratch paths. The launch uses a private Gamescope/XWayland server and session bus, a synthetic profile, the existing Portal assets, and the existing Hermes Python for the loopback WebSocket fixture.

```sh
work="$HOME/.cache/noah-lanes/gpui-work"
prior="$HOME/.cache/noah-gpui100-195ce51"
export TMPDIR="$work/tmp" XDG_CACHE_HOME="$work/cache" CARGO_HOME="$work/cargo"
export CARGO_TARGET_DIR="$work/target" CARGO_NET_OFFLINE=true
cargo build --release --locked --manifest-path apps/desktop-gpui/Cargo.toml --jobs 12

export PATH="$prior/probe-tools:$PATH"
bash "$work/native-final.sh" "$work/release-contract" "$work/target/release/hermes-desktop-gpui"
cat "$work/release-contract/private/driver.status"
bash "$work/native-tray.sh" "$work/release-delivery-tray" "$work/target/release/hermes-desktop-gpui"
cat "$work/release-delivery-tray/private/driver.status"
bash "$work/native-final.sh" "$work/release-intro-controls" "$work/target/release/hermes-desktop-gpui" --intro-only --exercise-intro-controls
python3 -B "$work/validate-observations.py" "$work/release-contract" "$work/release-delivery-tray" "$work/electron-tiling"
```

Use a fresh output directory when repeating a capture. The launch wrapper records the driver status independently of Gamescope. It calls the Wayland screenshot helper compiled inside scratch against the Gamescope 3.17 protocol. The wrapper, run log, and final build log contain the exact arguments and results. [Native launch wrapper](/home/christopher/.cache/noah-lanes/gpui-work/native-final.sh) · [Native run log](/home/christopher/.cache/noah-lanes/gpui-work/release-contract/run.log) · [Release build log](/home/christopher/.cache/noah-lanes/gpui-work/release-delivery-build.log)

The Electron reference ran in private Xvfb sessions with the built reference checkout symlinked into temporary suites under scratch. The Playwright wrapper keeps all profile and output writes inside scratch.

```sh
bash "$work/electron-run.sh" "$work/electron"
bash "$work/electron-run.sh" "$work/electron-recovery" -g 'first-time welcome|boot error|Linux system tray|workspaces'
bash "$work/electron-run.sh" "$work/electron-tiling" -g 'session layout|sidebar sash|flip, fullscreen|portrait|window resize'
bash "$work/electron-run.sh" "$work/electron-rest" -g 'draft geometry|theme: classic|theme: portal-light|fork quota|fork update|real socket|disk plugin'
bash "$work/electron-run.sh" "$work/electron-independent" -g 'contributed page|contributed palette|sidebar sash|save a workspace|theme: classic|flip, fullscreen'
```

[Electron launch wrapper](/home/christopher/.cache/noah-lanes/gpui-work/electron-run.sh)

```sh
export CARGO_TARGET_DIR="$work/test-target"
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib
python3 -B -m unittest discover -s apps/desktop-gpui/scripts
python3 -B -m unittest discover -s tools/gpui-parity
python3 -B apps/desktop-gpui/scripts/test_transcript_highlight.py   "$prior/transcript-assets.1hqqDf/transcript-highlight.mjs"
```

The prescribed Rust command passed 20 tests. Native Python discovery passed 15 tests and skipped the separately invoked highlight test. The parity suite passed 15 tests and the highlight invocation passed one. [Test log](/home/christopher/.cache/noah-lanes/gpui-work/tests-emitted-frames.log)
