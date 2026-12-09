# Pantheon Desktop for GPUI

Opt-in native client for local and remote canonical Hermes gateways, pinned to GPUI 0.2.2. The native worktree uses the supplied `Cargo.lock`.

## Run on Archie

From the repository root:

```sh
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib
cargo build --locked --manifest-path apps/desktop-gpui/Cargo.toml
apps/desktop-gpui/target/debug/hermes-desktop-gpui --fixture
apps/desktop-gpui/target/debug/hermes-desktop-gpui --fixture-first-run
```

Prepare the reference Portal assets from an existing Desktop build and the checked-in fonts and artwork. Use a new directory for each preparation.

```sh
native_dir="$PWD/apps/desktop-gpui"
electron_dir=/absolute/path/to/built/reference/apps/desktop
portal_assets=/absolute/path/to/new/private/portal-assets
node "$native_dir/scripts/portal_icons.mjs" "$electron_dir" "$portal_assets"
python3 -B "$native_dir/scripts/portal_font.py" \
  apps/desktop/src/fonts/JetBrainsMono-Regular.woff2 "$portal_assets/JetBrainsMono-Regular.ttf"
python3 -B "$native_dir/scripts/portal_art.py" apps/desktop/src "$portal_assets"
node "$native_dir/scripts/portal_highlight.mjs" "$electron_dir" "$portal_assets"
"$native_dir/target/debug/hermes-desktop-gpui" --fixture-first-run --portal-assets "$portal_assets"
```

The scripts export the fork's Pixelarticons, unwrap JetBrains Mono through FreeType, and instantiate Oswald Light and Mona Sans Regular, Medium and SemiBold through HarfBuzz Subset. ImageMagick prepares the default agent orb from the fork's source artwork. Without the prepared directory (the installed shape), the app loads the bundled variable fonts and the system monospace font, and still paints every shell icon: `assets/icons/` bundles the reviewed Pixelarticons 2.4.2 glyphs (MIT) and the Codicons 0.0.45 tiling glyphs (CC BY 4.0) that the Electron desktop draws, at their pinned versions and with their notices. `scripts/test_bundled_icons.py` fails if the shell requests an icon that is not bundled. Press Escape on the Places step to reveal the configured empty chat.

`scripts/shell_acceptance.py BINARY OUTPUT --python PYTHON` launches a normal build exactly as installed (no `--portal-assets`) on a private Xvfb with 96 synthetic stored chats and the synthetic quota plugin, at 1280×860 and 1024×720. It checks 40 px non-overlapping session rows, scrolling and Load more, rail icon paint, the absence of any usage-stats offer (sidebar, tray, Settings), quota status chips that open the pane, and that only the explicit Refresh runs `quota refresh`.

Both fixtures use ordinary Python 3 on PATH, or `--python PATH`. They own one child and keep synthetic gateway state in memory over private pipes. To exercise native draft persistence, pass the same new, private `--state-dir` to two fixture launches. To exercise the optional Linux X11 tray, also pass the absolute path to `scripts/linux_tray.py`. It needs a session bus with a registered StatusNotifierHost, Gio, X11, XTest, `xwininfo`, and `xprop`. The watcher used by the parity script runs only on the harness's private bus.

To attach to an already running canonical gateway for a separately prepared **synthetic** Hermes profile:

```sh
cargo run --locked --manifest-path apps/desktop-gpui/Cargo.toml -- --python /absolute/path/to/hermes-runtime/bin/python
```

Use the interpreter from the selected profile's managed environment with that profile active in the launch environment. On Windows use its `Scripts/python.exe`. `--start` delegates owner startup to Hermes's existing native attach path. Closing the viewer leaves the canonical owner under Hermes lifecycle control.

Linux packages can include [the Pantheon desktop entry](packaging/ai.nous.hermes.gpui.desktop).
Pair it with `../desktop/assets/icon.png` as `ai.nous.hermes.gpui.png` in the hicolor application icons.
The existing app ID binds the launcher and Wayland window. X11 windows also carry the icon directly.

## Parity producer

Use the producer runner from the separate parity worktree on Archie. Pass absolute paths for your native worktree, app binary, and optional tray helper:

```sh
python3 -B tools/gpui-parity/run.py native tools/gpui-parity/artifacts/native -- \
  /absolute/native/apps/desktop-gpui/scripts/parity_driver.py \
  --portal-assets /absolute/path/to/private/portal-assets \
  /absolute/native/apps/desktop-gpui/target/debug/hermes-desktop-gpui \
  --tray-helper /absolute/native/apps/desktop-gpui/scripts/linux_tray.py
```

The driver starts the synthetic native app on the runner display, moves the real X11 window to each requested client size, and feeds XTest mouse and keyboard events. It waits for two identical images with stable observations. The fixture probe reports rectangles from GPUI paint, text geometry from shaped lines, and control roles, labels, disabled state, and focus. OS accessibility-tree export remains open. The fixture suppresses caret painting during capture. A fixture gate holds the second reply chunk until capture and teardown both release the gate. Missing anchors, state, or scenes produce an incomplete bundle and a failing exit code.

For a private compositor with an XWayland client, supply a command that captures its entire output to PNG on stdout and omits the pointer. For example, an isolated Gamescope session that fills a dedicated, unscaled Wayland output can use an outer compositor with the screencopy protocol. Pass that output's actual name and its private Wayland socket in the command argv.

```sh
parity_fixtures=/absolute/parity/tools/gpui-parity/fixtures
intro_dir="$(mktemp -d /absolute/owned/scratch/gpui-intro.XXXXXX)"
mkdir -m 700 "$intro_dir/home" "$intro_dir/config" "$intro_dir/cache" "$intro_dir/data" \
  "$intro_dir/state" "$intro_dir/private" "$intro_dir/frames"
DISPLAY=:PRIVATE_X11 HOME="$intro_dir/home" \
  XDG_CONFIG_HOME="$intro_dir/config" XDG_CACHE_HOME="$intro_dir/cache" \
  XDG_DATA_HOME="$intro_dir/data" XDG_STATE_HOME="$intro_dir/state" \
  PARITY_PRIVATE="$intro_dir/private" PARITY_OUTPUT="$intro_dir/frames" \
  PARITY_CONTRACT="$parity_fixtures/scenes.json" PARITY_CONTENT="$parity_fixtures/content.json" \
  python3 -B "$native_dir/scripts/parity_driver.py" --intro-only --portal-assets "$portal_assets" \
  --exercise-intro-controls \
  --compositor-command '["env","WAYLAND_DISPLAY=/absolute/private/runtime/wayland-parity","grim","-o","PARITY-1","-t","png","-"]' \
  "$native_dir/target/debug/hermes-desktop-gpui"
```

Replace `:PRIVATE_X11`, the socket and `PARITY-1` with values from the private session. The named output must map 1:1 to that X11 root. The ordinary Xvfb runner uses the default X11 capture path. Compositor mode uses measured client bounds, crops without scaling, retains source alpha where present, and rejects clipped, moving, transparent or flat captures. This standalone diagnostic produces the two PNG and JSON pairs.

`--exercise-intro-controls` runs after capture against the synthetic gateway. It checks that the approval and reasoning menus paint above their triggers with the reference alignment and gap. It verifies footer approval restores its trigger on Escape and selection, and types into the draft after composer approval selects Manual. It changes reasoning effort with the mouse and keyboard while the menu stays open, checks that a click on another trigger dismisses the active menu before the next click opens the new one, and verifies Escape restores the draft. The exercise also reopens sidebar Details and the notification tray with real keys, declines the usage offer from the tray, and checks that the draft effort carries into the new session. It then edits session effort and verifies that the menu stays open after the gateway records the change. Use the debug binary with `RUST_BACKTRACE=1` to diagnose a panic. A successful exercise prints `Intro controls exercised by XTest` and `--intro-only` returns 2 with `Missing observations` for the remaining contract scenes. A panic or a `streaming:` diagnostic means the exercise failed.

For a single draft checkpoint, use the same private environment and a fresh output directory. Replace `--intro-only --exercise-intro-controls` with `--scene draft-refocused` before the binary argument. The driver checks the focused draft and blurred dock on the way to refocus, records the real editor selection, types the suffix through XTest and captures only `draft-refocused.png` and `draft-refocused.json`. `--scene draft-focused` and `--scene draft-blurred` stop at those respective checkpoints. A focused run succeeds only after recording its selected frame. If the harness supplies a native `run.json`, the driver records the selected scene in it and preserves its provenance fields. The standalone command produces the frame pair. Run the full driver without a scene selector for the full release gate.

For the drafted conversation, the producer verifies the dark Portal fixture, the exact synthetic transcript and the session's `mock-model` identity. The composer observation measures the full dock, including the grab gutters and floor padding. Run `portal_icons.mjs` into a fresh asset directory before recapturing to include the folder glyph used by the session workspace label.

| Scenarios | Native driver coverage and limitations |
| --- | --- |
| Welcome and empty | Native Places copy, rows, Portal assets and layout. Discovery dismissal persists locally without changing the gateway provider guide. XTest Escape dismisses the welcome and the driver verifies an empty transcript, the scripted model, the compact input row and editor focus. Full style/artwork selection, the Classic switch and exact screenshot comparison are pending. |
| Stream and complete | Compact input, held reply chunk, Stop and completed text/code. |
| Focused, blurred, refocused draft and palette | Real input, expanded-by-content editor, measured blur geometry, append-at-end refocus and keyboard palette focus. Includes a separate restart exercise for the draft store. |
| Capabilities, Connections, Agents, and return | The page covers the existing chat frame, with a reserved close row and focus restoration. Page bodies are limited to scoped plugin inventory, selected local owner readiness, or scoped profile projections. |
| Library and Routines | Closeable native frames signal unavailable page data. The driver leaves these scenes incomplete. |
| Tile layouts, portrait, flip, fullscreen, sidebar drag, saved workspaces | Fork geometry algorithms, live GPUI boxes and real controls. The native driver opens two new tiles from one settled chat. The Electron case reaches three visible chats with one action. Saved workspaces restore session order and layout parameters while retaining existing tabs. |
| Compact window resize and Portal light/dark | Actual X11 client resize and shaped reply line counts. Appearance selection drives the light/dark frames. |
| Tray restore | Optional Linux helper plus private watcher, a real X11 close request and StatusNotifierItem activation. |
| Other contract cases | Plugin transcript/page/workspace, Archie Glass, Classic, boot-error details, held socket reconnect, quota selector, and update notice remain missing. |

### Draft transcript

In the paired 1280×860 dark Portal frames, 40,465 pixels differed by more than 16 in
at least one channel. The rail and sidebar (x=0–420, y=0–818) accounted for 23,109.
The transcript (x=421–1272, y=55–344) accounted for 11,365, including 751 in the code
card and 172 around the elapsed badge. The middle of the chat (x=421–1272, y=345–624)
had zero differences above 16. Both observations reported the same chat and composer
rectangles and confirmed end-of-draft typing after refocus.

The prepared worker uses the reference checkout's installed Shiki, theme config and
prose classifier. Keep that checkout and its dependencies available when launching the
asset pack. GPUI requests highlighting for visible settled fences within Electron's
150,000 UTF-16-unit and 3,000-line limits, and paints the returned colors with its
existing text shaping. Streaming, oversized, unavailable and unsupported grammars
use plain code. Without the worker, fenced prose keeps the native plain-code treatment.
The draft capture requires a painted elapsed badge and, with a prepared worker, painted
syntax colors. It still verifies the exact transcript, editor focus, real typed suffix
and caret position.

The elapsed badge measures the receipt times of matching live gateway start and
successful completion events. It uses Electron's rounding and formatting. A resume
keeps the measurement only when the gateway identifies the same persisted assistant
row. Cold history, incomplete event pairs and interrupted turns have no badge.
Scrollbar, copy affordance, rich Markdown, sidebar chrome and text rasterization
remain separate parity work.

```sh
python3 -B "$native_dir/scripts/test_transcript_highlight.py" "$portal_assets/transcript-highlight.mjs"
```

## Remote machines (no local Hermes or Python required)

Open **Settings → Machines** (also available from startup and the command palette),
add `https://noah.littleobelisk.com` or an HTTP URL such as `http://host:9119`,
select **Use machine**, then **Sign in**. Sign-in opens the system browser and
returns through an ephemeral `127.0.0.1` callback, with the same S256 PKCE,
`/auth/native/{authorize,token,refresh}` and `/api/auth/ws-ticket` contract as
Electron. HTTPS uses rustls and the platform trust roots; HTTP supports private
Tailscale endpoints. Certificate validation stays enabled. Gateways must support
native PKCE; Electron's embedded-cookie legacy login and encrypted static tokens
are not imported.

`machines.json` lives in GPUI's state directory. On its first creation, GPUI
imports names, URLs and the active remote from Electron's `connections.json` in
its platform userData directory (or `HERMES_DESKTOP_USER_DATA_DIR`). It never
imports secret envelopes, cookies, SSH commands or tokens. Later GPUI changes
are independent. Access and refresh tokens go only to Windows Credential Manager,
macOS Keychain, or Linux Secret Service under `com.pantheon.desktop-gpui.oauth`.
An unavailable/locked store produces an actionable error; there is no plaintext
fallback. **Sign out** closes GPUI's socket and deletes that URL's native token
set from the credential store. Explicit sign-in clears the auth backoff; refresh
rotation is serialized, and transient failures keep the saved credentials.

Each dial mints a new one-use ticket and offers `hermes-gateway-v1` plus
`hermes-gateway-ticket.<ticket>`. The Rust socket runs on its own Tokio thread
and feeds the existing typed event channel, so the window's reconnect, snapshot
recovery, outbox IDs and batched drain share the local implementation. It bounds
frames to 8 MiB and the delivery backlog to 8192 frames / 64 MiB, services control
frames independently of rendering, and records payload-free transport failures
in `remote-gateway.log` (256 KiB rotation). Remote drafts are keyed by both URL
and verified profile, and switching machines saves the old scope before loading
the new one.

Verification:

```sh
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib
HERMES_PYTHON=/path/to/repo/test/python cargo test --locked \
  --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --test remote_gateway
cargo xwin check --locked --manifest-path apps/desktop-gpui/Cargo.toml \
  --no-default-features --lib --target x86_64-pc-windows-msvc
cargo run --locked --manifest-path apps/desktop-gpui/Cargo.toml \
  --no-default-features --example remote_probe -- https://your-gateway.example
```

The integration test starts an isolated real Hermes gateway with the repository's
OIDC fixture, a long streaming model response and a TCP fault proxy on an interface
address. It performs real PKCE login, drops/restores TCP during a reply, reattaches
with a fresh ticket, retries the original input ID, and checks one persisted user
message, one assistant reply and one streaming model invocation. All tokens are
fixture-issued and held in a mock store. `remote_probe` is unauthenticated and
never opens a credential store. It expects ticket 401/403 and a refused WS upgrade.

## Native state and transport

The Rust client owns JSON-RPC correlation, typed method projections, window state and GPUI views. In local mode, the Python transport reuses Hermes's private attach and WebSocket libraries. It dials the exact loopback endpoint without forwarding the ticket elsewhere, negotiates the canonical subprotocol, and checks the owner instance and profile before offering `gui` session creation. Approval, clarification and interrupt use the session and execution generation supplied by the owner. A submission whose outcome is unknown requires user recovery.

Drafts are private application state keyed to the verified profile. The workspace file stores open and parked text drafts, the active tile, sidebar width, layout, and saved workspace definitions. A fresh draft retains its create request identity, and keeps its editor entity as compact mode changes. Closing a dirty tile parks the draft in the sidebar. Restoring a window reconstructs tiles and resumes the selected stored session through the gateway. Active-window text selection stays local to the editor. A new focus moves a collapsed composer caret to the end, as in the fork. Attachments and session history belong to separate facilities.

The default native state location is the platform application-state directory. `--state-dir` overrides it. Fixtures only persist when an explicit directory is supplied. Writes use a private mode on Unix and replace the same profile file atomically. Simultaneous native processes writing the same profile directory are unsupported.

| Target | Implemented path | Verification |
| --- | --- | --- |
| Linux X11 | Native window. Opt-in StatusNotifierItem close-to-tray and activation when a live host acknowledges registration. Ordinary close when no host registers. | Protocol, storage and layout tests on Noah. X11 capture and tray pending on Archie. |
| Linux Wayland | Native window with ordinary close and in-app notifications. | Graphical validation pending. |
| macOS | App hide on close after native tray installation, with Show Hermes and Quit actions. | Build and platform behavior pending. |
| Windows | Process-owned window hide and restore on successful tray installation, with menu and icon activation. | Build and platform behavior pending. |

Remaining parity includes full fork assets and page contents, cross-profile routes, arbitrary pane sash edits and tiling preferences, Windows and macOS minimize-to-tray, Linux tray context menus, rich transcript blocks, attachment persistence, voice, masked and batch prompts, command execution, model pickers, and desktop plugins. The native editor reports its shaped layout. Native visual equality, font fallback, control accessibility through the OS, and all platform lifecycle paths require a graphical run.

## Intro layout and verification

The previous paired 1280×860 capture showed the native rail at y=179–682 and the empty-chat body at y=287–621. The images show the rail and frame themselves centered at their content heights. The Portal shell now stretches them to their available block size. The status bar reserves the fork's 40 px bottom inset while open, and the sidebar sash overlays the seam. The new shell calculation gives both the welcome and empty-chat body the reference bounds of [421, 55, 1273, 819] before rendering. The driver checks real paint bounds for a full-height rail, an unbroken seam, and the same stage bounds before and after Escape.

Twelve Rust tests passed with the GPUI-free protocol manifest. These cover stage geometry, Portal tokens, draft persistence, and the synthetic approval, usage consent and revision-fenced session effort flow. Headless geometry and capture tests run without a display.

```sh
cargo test --offline --jobs 2 --manifest-path apps/desktop-gpui/target/protocol-check/Cargo.toml
python3 -B apps/desktop-gpui/scripts/test_intro_layout.py
python3 -B apps/desktop-gpui/scripts/test_draft_scene.py
python3 -B apps/desktop-gpui/scripts/test_frame_capture.py
```

### Refreshed capture analysis

The last Archie capture before the paint changes matched the rail and stage geometry. The composer's y edges differed by 13/64 px each. The comparison used original 1280×860 RGBA pixels with exact channel equality. Alpha matched everywhere.

| Region | Empty changed pixels | Welcome changed pixels |
| --- | ---: | ---: |
| Full image | 553,884 | 750,008 |
| Sidebar, inside the frame | 270,667 | 275,355 |
| Stage body | 153,133 | 344,565 |
| Rail | 59,792 | 59,795 |
| Footer strip | 44,119 | 44,119 |
| Header | 10,804 | 10,805 |

Across the full image the maximum channel delta was exactly one at 248,219 empty pixels and 399,965 welcome pixels. For example, the sidebar's common pair was Electron `(16,16,41,255)` and native `(18,18,42,255)`. A dominant welcome-card pair was `(9,9,34,255)` versus `(10,10,35,255)`. The native shell now draws the fork's workspace shadow and composites the sidebar, stage and welcome card from their translucent CSS layers. The welcome column accounts for the 8 px scroll gutter. The composer edge now blends over the stage.

### Aligned content analysis

The subsequent `intro-paint` capture contained 529,645 empty and 670,418 welcome differences. In aligned crops, 4,524 of 4,729 composer differences exceeded one in at least one channel. The empty sidebar footer crop had 44,157 such differences. The welcome Places card had 184,532 differing pixels, with 16,681 exceeding one. Alpha matched throughout these crops. The aligned images showed missing composer and status-bar controls, the absent consent card and its lattice, and a compressed sidebar header.

The visible controls use the existing scoped gateway. Approval writes one typed profile setting. Draft effort stays with the tile and is passed at creation if the owner advertises that parameter. Open sessions use revision- and execution-generation-fenced mutations. Pantheon native does not offer usage-stats sharing anywhere (sidebar card, notifications, Settings or Classic strip): it neither reads nor writes `shared_metrics.*`, so the profile's existing consent is left exactly as it was. Native menus use the existing GPUI overlay. The larger Desktop model picker, model-specific effort catalogs, usage analytics destination, usage notice gates for unsupported account states, and the agent filter/menu remain outside this slice.

The offline full check stopped at the uncached `as-raw-xcb-connection` dependency. Recapture both scenes on Archie with a freshly prepared asset pack. The new rendered results, fractional composer bounds, text rasterization, CRT texture and frame highlight remain unverified.

## Portal background swatches

The archived reference fixtures choose artwork `none`. In that branch, `portal-artwork.css` substitutes the artwork ground for the Portal skin seed. The dark ground is the Vanilla mix, with a transparent image and overlayer. The light ground is `--portal-artwork-ground-light` from `tokens/color.css`, which resolves to `#f2f2f2`. Native used the light skin seed `#ededed` in this branch, so the first proven light discrepancy was the bare canvas. The shared canvas now uses the light artwork ground.

The dark CSS and native formulas agree before rasterization. In floating-point byte units they give canvas `(12.75, 12.75, 26.544)`, sidebar veil alpha `0.9559`, and bare veiled canvas `(5.6623, 5.6623, 31.1724)`. CSS draws the grain from the 256×256 source PNG at a 128 px repeat above the translucent sidebar background. Native draws that asset at the same size over the same veil. Artwork image selection and placement apply when CSS chooses a picture. These swatches exercise the archived no-artwork branch.

An independent byte check of `intro-tray-verified/native` against `intro-ab/electron` and `draft-transcript/native` against `draft-ab/electron` found 21,600 changed pixels and a summed channel error of 105,333 in `[110,450,245,610)` in each scene. The entire sidebar rectangle, with controls, accounts for 42.07% in welcome, 58.65% in empty and 59.24% in draft. The archived footer already has a one-byte difference per RGB channel on the canvas outside the sidebar, so sidebar grain cannot explain the entire dark bias. In the empty patch both outputs repeat exactly at 128 px and track the same 2×2 source alpha neighborhoods anchored at the panel origin (81, 7). Electron red equals the floored mean alpha byte plus 4 at all 21,600 positions. Native red minus the same floored mean is 6 at 21,265 positions and 7 at 335. This is evidence for a shared grain phase and a paint or quantization difference. The fully composed archives leave the first divergent dark paint step unresolved.

### Run on Archie

Use the same Electron executable and source checkout as the reference capture. Run from the native repository root with a private unscaled X11/XWayland display of at least 1088×320. For the compositor comparison, set the display to the private Gamescope XWayland display and set the screencopy socket and output to the private 1:1 output that contains it.

```sh
native_dir="$PWD/apps/desktop-gpui"
reference_src=/absolute/path/to/reference/apps/desktop/src
electron_bin=/absolute/path/to/reference/electron
private_display=:PRIVATE_X11
screencopy_socket=/absolute/private/runtime/wayland-parity
screencopy_output=PARITY-1
swatches=$(mktemp -d)
mkdir -m 700 "$swatches/profile"
cargo build --locked --manifest-path "$native_dir/Cargo.toml"
python3 -B "$native_dir/scripts/paint_swatches.py" reference "$reference_src" "$swatches/css"
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET DISPLAY="$private_display" \
  "$electron_bin" "$native_dir/scripts/paint_swatches.mjs" \
  "$swatches/css/swatches.html" "$swatches/css.png"
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET DISPLAY="$private_display" \
  python3 -B "$native_dir/scripts/paint_swatches.py" native \
  "$native_dir/target/debug/hermes-desktop-gpui" "$swatches/native" \
  --compositor env WAYLAND_DISPLAY="$screencopy_socket" grim -o "$screencopy_output" -t png -
python3 -B "$native_dir/scripts/paint_swatches.py" measure --reference "$swatches/css.png" \
  "$swatches"/native/*.png > "$swatches/report.json"
if test -f "$swatches/native/x11.png" && test -f "$swatches/native/compositor.png"; then
  python3 -B "$native_dir/scripts/paint_swatches.py" measure --reference "$swatches/native/x11.png" \
    "$swatches/native/compositor.png" > "$swatches/compositor-vs-x11.json"
fi
printf '%s\n' "$swatches"
```

Omit `--compositor` and its arguments for a direct X11-only run. The native fixture uses the application's canvas, veil and grain paint and starts without a gateway or profile. Electron loads the real CSS and assets into two empty documents. Each row shows canvas, canvas plus veil, canvas plus veil and grain, then a blend control next to opaque `#808080`. The blend control is 50% white over black, about 128 for encoded source-over or 188 for linear-light source-over encoded to sRGB. The report records exact differences, signed channel means and mismatches at the 128 px repeat. If a delta appears first at the bare canvas, inspect canvas encoding or quantization. If it appears first at the veil or grain, inspect the corresponding blend or sprite stage. The second report measures any change between the direct X11 window capture and the Gamescope output from the same launch. Some XWayland/Vulkan configurations do not expose the client image to X11 readback. In that case the compositor comparison still runs and the direct capture is reported as unavailable.
