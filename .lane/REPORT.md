# Lane: smooth-caret — Word-style gliding caret

## What changed
When the insertion point moves (typing, arrows, Home/End, click, delete, wrap,
line change) the painted caret now glides from where it is to the logical
caret: a 100 ms cubic ease-out (the app's existing `shell_widgets::ease_out`,
the same curve as the composer height tween / sidebar / switches). Text is
never delayed; only the caret travels.

- **Retarget, no queue:** each new target starts a fresh glide from the caret's
  *current painted* spot, so fast typing is continuous and never overshoots.
  Duration is fixed, so long jumps (click far away, line change) move faster.
- **Lands without travel** on: first paint / focus gained (the glide is forgotten
  whenever no caret is painted), `set_text` (send, draft switch), wrap-width
  change (window resize), an old spot that is off-screen after a scroll, while
  drag-selecting, and
  whenever reduced motion is on (`PANTHEON_REDUCE_MOTION` / GTK animations off,
  the app's existing `reduced_motion()`).
- **Content space:** spots are relative to the layout origin, so scrolling,
  `reveal_caret` and the composer's height tween carry the caret with the text
  rather than starting a glide.
- **Height glides too**, between heading rows and body rows.
- **Idle cost unchanged:** frames are requested (`on_next_frame` + notify, the same
  pattern the height tween uses) only while `moving()`; a settled caret requests
  nothing.
- **Every textbox:** all text inputs in the app are `Editor`/`EditorElement`
  (composer, settings, plugin forms, rename fields, model picker, routines,
  library, machines, review, updates, cleanup). No other text-input widget
  exists (no other `handle_input` / `EntityInputHandler`), so all of them get the glide.
- **Unchanged:** selection painting (text-run backgrounds), IME (`bounds_for_range`
  uses the logical caret), `reveal_caret` autoscroll, hit testing. The probe's
  `caretXY` is still the logical caret; new `caretPainted` and `caretGliding` fields
  report what was painted.

### Blink: not added (deliberate)
The spec assumed existing blink logic. There isn't any: Pantheon's caret has
always been solid while focused, so "solid while moving, then resume blink"
just means it stays solid. Adding a blink would add a steady ~2 Hz redraw to
every focused textbox, which breaks the "zero cost when idle / idle CPU
unchanged" requirement. If Christopher wants Word's blink too, it is a small
follow-up: hold solid for ~500 ms after `moving()` ends, then toggle on a timer.
That costs about 2 frames/s while a field is focused.

## Files
- `apps/desktop-gpui/src/editor_caret.rs` (new): pure `CaretMotion` state
  (`must_snap`, `sample`, `held`, `moving`), `Editor::painted_caret`, and 6 unit tests.
- `apps/desktop-gpui/src/editor.rs`: module, `caret_motion` field, snap on `set_text`.
- `apps/desktop-gpui/src/editor_element.rs`: paints the glided rect, requests frames
  only while gliding, adds the probe fields.
- `apps/desktop-gpui/src/probe.rs`: `hold_caret_motion()` reads `<observe>.caret-animation-hold`
  (ms) to freeze glides for deterministic mid-glide captures (fixture-only).
- `apps/desktop-gpui/scripts/smooth_caret_acceptance.py` (new) and the
  `scripts/shell_acceptance.py` switch `PARITY_SMOOTH_CARET_ONLY=1|all`. `all` also runs
  the existing `composer_journey` with the caret painted. The variable also tells
  the app to paint the caret under observation (it normally hides it for stable captures).

## Gates (Archie, via `flock … archie.sh`)
| Command | Result |
|---|---|
| `archie.sh check` | Finished. 5 warnings, all pre-existing in untouched files (subscriptions, pages, theme, workspace); 0 in touched code |
| `archie.sh test` | ok: lib 226 passed; bin 72 passed (including 6 new `editor::caret::tests`); 0 failed |
| `archie.sh build` | release Finished |
| `archie.sh accept PARITY_SMOOTH_CARET_ONLY=1` | `Gamescope shell acceptance passed` (run `accept-smooth-caret.bmPSZc`) |
| `archie.sh accept PARITY_SMOOTH_CARET_ONLY=all` (smooth caret + existing composer journey) | `Gamescope shell acceptance passed` (final run `accept-smooth-caret.srAn4I`, after the drag-snap change; earlier `Quu6VL` also passed) |
| `archie.sh accept PARITY_EDITOR_ONLY=1` (existing editor acceptance) | `Gamescope shell acceptance passed` (run `accept-smooth-caret.2GWnc3`) |
| `archie.sh accept` (full journey) | **Fails at `quota_tab_journey`: "Artifacts did not replace Quota".** It fails identically with `src/` reverted to base `8211f381ba` (run `accept-smooth-caret.sufLso`), so it predates this lane. Composer coverage comes from the `=all` run instead. |

No pytest files touched.

## Round 2: rebased onto origin/beta `9476cb9059`
The branch is rebased from `8211f381ba` onto `9476cb9059` (praxis-duplex merge
plus GPUI editor changes). The editor commit applied cleanly. Two conflicts in
`scripts/shell_acceptance.py` `main()`: beta replaced the per-flag `if` blocks with
a loop over `PARITY_SESSION_CANVAS / STUDIO / SEND / PRAXIS_VOICE`. Resolved by
keeping beta's loop and adding the `PARITY_SMOOTH_CARET_ONLY` value forward
after it. The value is forwarded rather than forced to "1", so `=all` still works.

I read beta's editor changes for interaction with the glide:
- The prepaint state is now `(Layout, Hitbox)`. Paint binds `(layout, hitbox)`, and
  my `painted_caret(…, layout, …)` call composes unchanged.
- Row-based Up/Down (`row_step`), the wrapped-row `index`, and reveal using the
  caret row's height only change *which* logical caret is chosen. The glide
  follows whatever `caret_rect` reports.
- The transcript wheel `scroll_wheel` only changes `editor.scroll`. Glide spots
  are in content space, so a wheel scroll moves the caret with the text and
  starts no glide.
- Behaviour shift: Up-arrow recall of the last message now uses `replace` (one
  undoable edit) instead of `set_text`. So the caret now *glides* to the end
  of the recalled text instead of landing there, just as a paste does. Left as is.

### Gates on the rebased head (`fd04afb4a8` before this report commit; source unchanged by it)
| Command | Result |
|---|---|
| `archie.sh check` | **rc 101: E0063 missing field `voice` in `wire::Submit`** in the integration tests `tests/remote_gateway.rs:195` and `tests/wire_bytes_bench.rs:674`. These are beta files this lane doesn't touch, and the same errors occur with `src/` reverted to pure `9476cb9059`, so this comes from beta. The lib and bin targets compile: 5 warnings, all in untouched files, 0 in touched code. |
| `archie.sh test` | ok: lib 244 passed; bin 76 passed (including the 6 `editor::caret::tests`); 0 failed |
| `archie.sh build` | release Finished |
| `archie.sh accept PARITY_SMOOTH_CARET_ONLY=1` | `Gamescope shell acceptance passed` (`accept-smooth-caret.XTtTxW`) |
| `archie.sh accept PARITY_SMOOTH_CARET_ONLY=all` (smooth caret + existing composer journey) | `Gamescope shell acceptance passed` (`accept-smooth-caret.g8ooQa`) |
| `archie.sh accept PARITY_EDITOR_ONLY=1` | **Fails: "400-line editor oscillated"** (`c5cJTD`). The identical failure, with the same scroll values 47309 → 52040, occurs on pure beta source (`lLFz4w`). Another pure-beta run failed earlier, with "incremental wrapping differs from fresh layout" (`hBnZci`). This comes from beta (or is flaky there), not the caret. The editor journey therefore no longer gives this lane a green regression signal on the new base. |
| `archie.sh accept` (full journey) | **Still fails in the quota area.** On the lane: `quota_tab_journey` "Artifacts did not replace Quota" (`3nuoaH`), the same as round 1. On pure beta source it fails one step earlier: "control rightbar-quota not painted" (`eExC5j`). So this predates the lane. |

Fresh smooth-caret numbers (XTtTxW): the live Home glide painted 549 → 424 →
370 → 360, then settled (a faster compositor cadence than round 1). The held
sequence is identical: 549, 498, 457, 412, 377, 362, 360. Idle editor paints per
1 s: before `[5, 1, 2]`, after `[1, 1, 2]`. The caret adds no idle frames.
Screenshots on Noah were refreshed from XTtTxW. After the base comparisons,
Archie's release binary was rebuilt from the lane source.

## Evidence
The live (unheld) Home glide, sampled from probe frames. Logical target 360 px,
start 549 px:

    frame 38  target 549 painted 549  (settled at end)
    frame 39  target 360 painted 549  gliding   (retarget frame)
    frame 40  target 360 painted 501  gliding
    frame 41  target 360 painted 415  gliding
    frame 42  target 360 painted 383  gliding
    frame 43  target 360 painted 367  gliding
    frame 44  target 360 painted 361  gliding
    frame 45  target 360 painted 360  settled — no further caret frames

Held sequence (`.caret-animation-hold`), painted x by ms after start: 0→549,
10→498, 20→457, 35→412, 55→377, 80→362, 100→360 (monotone, no overshoot).
Up across a line change, held at 35 ms: the painted y lies between the two rows,
and after release it settles exactly on `caretXY`.

**Idle paint check** (editor paints per 1 s window, nothing happening):
before any caret motion `[4, 1, 2]`, after typing and settling `[2, 1, 1]`.
The residual ~1–2/s is background repainting in the fixture shell, present
before the caret ever moved. The caret adds no idle frames (asserted:
after ≤ before).

Screenshots on Noah, `/home/christopher/.hermes/cache/scratch/pantheon-1212/smooth-caret/`:
- `home-strip.png`: 8× crops at 0 / 20 / 55 / 100 ms of a Home glide, stacked
- `smooth-caret-home.gif`: the full held sequence as a loop
- `smooth-caret-home-{000,010,020,035,055,080,100}ms[-zoom].png`
- `up-strip.png`, `smooth-caret-up-035ms[-zoom].png`, `smooth-caret-up-settled[-zoom].png`
- `smooth-caret-settled.png`, `composer-multiline.png`, `smooth-caret.json` (raw numbers)

## Known limitations / not verified
- Reduced motion was not exercised live: `archie.sh accept` forwards only
  `PARITY_*` variables. The code path is a single `reduced_motion() ||` in front
  of the snap decision, the same helper the other animations use.
- The GIF is built from held frames, one key press per frame, not a real-time
  screen recording. Real-time motion is shown by the probe sample table above.
- Mouse clicks use the same glide but have no dedicated capture. During a
  drag-selection the caret snaps to the pointer, because trailing it felt
  sluggish; the glide only applies to discrete moves. Drag was not captured
  either.
- Not tested on Windows/macOS or at scale factors other than 1.
