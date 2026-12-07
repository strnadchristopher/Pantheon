# Desktop parity harness

The reference producer launches the pinned, built Desktop app in real Electron. It reuses the Desktop core E2E sandbox, provider, socket recorder, and proxy. The native producer accepts the same scenario inputs and supplies its own screenshots and observations. The comparator requires every frame and interaction check in [scenes.json](fixtures/scenes.json). A successful comparison covers this matrix. [INVENTORY.md](INVENTORY.md) records additional Desktop surfaces and fork behaviors outside the matrix.

## Run on Archie

Run from the repository root at `195ce514c23500da04e239b8308a16d678d699d5`. Use the existing Hermes Python environment with gateway dependencies, Node 26 or newer with `node:sqlite`, Xvfb, xauth, D-Bus, GLib/GIO, Fontconfig, and ImageMagick 7. Set `HERMES_E2E_PYTHON` to the validation host's absolute Hermes interpreter path.

```sh
/home/christopher/.hermes/tools/pnpm-12.15.0-linux-x64/pnpm install --frozen-lockfile
/home/christopher/.hermes/tools/pnpm-12.15.0-linux-x64/pnpm --dir apps/desktop run build
mkdir -p tools/gpui-parity/artifacts

python3 -B tools/gpui-parity/run.py --python "$HERMES_E2E_PYTHON" electron tools/gpui-parity/artifacts/electron-a
python3 -B tools/gpui-parity/run.py --python "$HERMES_E2E_PYTHON" electron tools/gpui-parity/artifacts/electron-b
python3 -B tools/gpui-parity/parity.py reproduce tools/gpui-parity/artifacts/electron-a tools/gpui-parity/artifacts/electron-b tools/gpui-parity/artifacts/repro
```

A new output directory is required for each run. Partial bundles are retained on failure and fail validation. Resolve any Electron reproduction mismatch before using its images as a reference. The display is a fresh X11 session at 96 DPI, scale 1, with a private D-Bus session and temporary HOME, XDG paths, and Electron user data. The fixture uses UTC and en-US, checks the runtime locale and scale, records installed system font fingerprints, seeds renderer randomness for placeholder choices, waits for web fonts and observable UI states, and takes two identical captures with stable anchors before writing each frame. Capture runs serially. Electron has a loopback scripted provider, an unreachable external proxy, and a loopback update feed. The temporary profile and sockets are torn down by their owning fixture. The tray watcher lives only for the tray test.

## Repeat one Electron scene on Archie

Use an existing Desktop build. Start two processes with fresh profiles and compare the same scene. Set `PARITY_TMP_ROOT` to a short scratch path you own so Chromium's local socket path fits.

```sh
mkdir -p tools/gpui-parity/artifacts
scene=welcome
python3 -B tools/gpui-parity/run.py --python "$HERMES_E2E_PYTHON" --scene "$scene" electron "tools/gpui-parity/artifacts/${scene}-a"
python3 -B tools/gpui-parity/run.py --python "$HERMES_E2E_PYTHON" --scene "$scene" electron "tools/gpui-parity/artifacts/${scene}-b"
python3 -B tools/gpui-parity/parity.py reproduce-scene "$scene" "tools/gpui-parity/artifacts/${scene}-a" "tools/gpui-parity/artifacts/${scene}-b" "tools/gpui-parity/artifacts/${scene}-repro"
```

Repeat with `scene=empty` or another ID from `parity.py contract`. Each invocation executes the selected journey through the requested checkpoint with the same scene assertions, geometry, and exact adjacent-image check as the full run. An adjacent mismatch retains both PNGs under `_rejected`. Focused bundles contain one frame and a `scene` manifest field. The full `validate`, `compare`, and `reproduce` commands reject focused bundles and require every scene and every distinct-image check.

The welcome and empty fixtures start with a configured provider and an empty chat history. The provider setup guide is disabled through the sandbox's `onboarding.run` setting. The discovery welcome still appears on a fresh workspace. Before and after the adjacent screenshots, the fixture checks that the renderer has verified runtime readiness and that the intended surface wins the viewport hit test. V8 is seeded at launch, so the ordinary startup path opens a single renderer document. The reconnect journey reloads later to apply its socket proxy.

## Native producer contract

The GPUI driver is supplied by the native lane. Give `run.py` its absolute executable path, followed by its arguments. Use the same Archie host for all three captures.

```sh
python3 -B tools/gpui-parity/run.py native tools/gpui-parity/artifacts/native -- /absolute/path/to/gpui-parity-driver
python3 -B tools/gpui-parity/parity.py validate tools/gpui-parity/artifacts/native
python3 -B tools/gpui-parity/parity.py compare tools/gpui-parity/artifacts/electron-a tools/gpui-parity/artifacts/native tools/gpui-parity/artifacts/comparison
```

- The runner supplies `PARITY_OUTPUT`, `PARITY_CONTRACT`, `PARITY_CONTENT`, `PARITY_PRIVATE`, `DISPLAY`, and `DBUS_SESSION_BUS_ADDRESS`. It creates `run.json` with schema, reference base, producer, and environment. The driver must exit after capture and close its app and fixture services. Launch GPUI with the supplied HOME and XDG paths. Use only synthetic profile data and local fixture services.
- For every ID in the contract, perform the named actions in [reference.spec.ts](reference.spec.ts) using [content.json](fixtures/content.json). Use the same client-area logical sizes, the actual fonts, en-US, UTC, and reduced motion. Take the screenshot only after the evidence is observable and two consecutive images and their geometry agree. For stream and reconnect, hold the next provider chunk or next connection dial until after the intermediate screenshot. Release in teardown as well as on success. The error case uses a synthetic boot failure. The tray case requires activation of the registered private-bus item after the window closes to tray. The update case supplies only the synthetic available status and never applies an update.
- Write exactly `<id>.png` and `<id>.json` for each ID under `PARITY_OUTPUT`. PNGs are full client area, 8-bit RGB or straight RGBA, with the contract dimensions and with alpha retained where the app renders translucency. The frame excludes the pointer, blinking caret and OS frame. Keep panel clipping, text selection, focus chrome, and overlays as rendered. For each JSON frame, record the exact keys below. Record observed renderer geometry and accessibility state. The expected scene names and checks come from the contract. The reference’s numbers are comparison inputs.
- `viewport` is `[width,height]` in logical pixels. `anchors` maps each required ID to `{"rect":[left,top,right,bottom],"ax":null,"text":null}`. Coordinates are client-relative edges in integers rounded to 1/64 logical px. For actionable controls emit the observed `ax` object with `role`, `name`, `focused`, and `disabled`. Use standard accessibility names and roles such as `button` and `textbox`. The Electron producer reads these from Chromium’s accessibility tree and real focus. Text observations have `value`, sorted unique rendered `fonts`, `size` in 1/64 logical px, and ordered `lineRects` in the same coordinates. `checks` maps each named assertion to boolean `true` after the driver observes it. Missing evidence invalidates the bundle.
- Match crop names to visible target geometry in the reference code. For example, `composer` is the entire dock while `draft` is the editable text. `page` is the overlay surface and `close` is its accessible close control. Tiles are ordered by the renderer's visible layout tree. `layout-fullscreen/tile1` is the tile occupying the enlarged area.
- A mismatch produces a full image diff and reference, candidate, and diff crops for affected anchors. Magenta identifies changed pixels. Both crops use the reference coordinates so a shifted anchor cannot align itself away. Equality requires zero pixel differences and exact agreement on measured geometry, text and accessibility. `compare` and `reproduce` exit 0 for equality, 1 for differences, and 2 for invalid input or an unusable capture. Wholly flat or invisible images and matching images at required distinct checkpoints are rejected before comparison.

## Local verification

```sh
python3 -B tools/gpui-parity/test_parity.py
python3 -B tools/gpui-parity/inventory.py
python3 -B tools/gpui-parity/parity.py contract
```

The PNG and measurement comparator can run with Python and ImageMagick without either desktop build. Its tests generate only synthetic, tiny images. The full release commands require the complete pinned scene set.
