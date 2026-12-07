# Portal rendering audit

Start with the shared **native sidebar background stack**. The same control-free sidebar patch differs at all 21,600 pixels in draft, empty and welcome. The whole sidebar accounts for 54–68% of summed absolute channel error, including its controls. Bring the canvas, translucent veil and repeated grain into agreement at the shared paint boundary. The patch provides a target that can be checked without moving or restyling any control.

## Measured results

These are the requested captures at 1280×860. The diagnostic compares the original coordinates at full resolution using the existing comparator's decoder. A changed pixel has any unequal RGBA byte. Error is the sum of absolute RGBA byte deltas. Every alpha byte is 255.

| Full-frame measure | Draft refocused | Empty | Welcome |
|---|---:|---:|---:|
| Changed pixels | 690,837 | 529,645 | 670,418 |
| Max channel delta = 1 | 394,788 | 230,420 | 339,063 |
| Max channel delta = 2 | 196,286 | 201,453 | 235,867 |
| Max channel delta > 16 | 40,473 | 42,808 | 44,799 |
| Summed absolute channel error | 11,035,402 | 12,096,141 | 11,775,535 |
| Sidebar share of summed error | 59.24% | 68.44% | 54.00% |

| Nonoverlapping region | Draft refocused | Empty | Welcome |
|---|---:|---:|---:|
| Rail | 43,924 | 43,921 | 43,589 |
| Sidebar | 263,121 | 274,572 | 278,871 |
| Header | 30,686 | 16,987 | 16,988 |
| Status strip | 37,258 | 37,158 | 37,158 |
| Transcript | 283,230 | | |
| Composer outside draft line crop | 31,256 | | |
| Draft line crop | 1,362 | | |
| Compact composer | | 9,104 | |
| Headline | | 6,902 | 6,646 |
| Caption | | 3,753 | 5,409 |
| Welcome card | | | 185,709 |
| Style prompt and actions | | | 21,550 |
| Remaining stage | 0 | 137,248 | 74,498 |

Region counts are changed pixels. Rectangles are half-open pixel coordinates selected once for both images. The layout covers shared chrome and uses tight, text-only rectangles for the draft lines, intro headlines and captions. The remaining area is counted as `unassigned`. The draft line crop covers visible ink with room around it. The full draft anchor extends farther to the right. The rail region stops at the status strip to keep the partition disjoint.

| Changed pixel class | Draft refocused | Empty | Welcome |
|---|---:|---:|---:|
| Exactly flat within 3×3 in both images | 839 | 9 | 3,127 |
| Low variation in both 3×3 neighborhoods | 413,165 | 256,757 | 358,239 |
| High local contrast inside a text-only region | 1,362 | 6,803 | 8,048 |
| Other paint, texture and frame edges | 275,471 | 266,076 | 301,004 |

Low variation means a maximum neighborhood range of 1–3 in any channel. The glyph-edge and ink proxy requires a range of at least 12 in either image and a text-only region. Text elsewhere stays in the other spatial classes. The periodic grain also contributes to the other class. Exact flatness alone undercounts fill errors because Electron's nominally solid stage and card vary by a byte in a repeating pattern.

The JSON includes the entire signed histogram independently for R, G, B and A, including zero, for the frame and every region. For example, from draft, red has 275,665 samples at −1 and 184,582 at +2, while blue has 7,936 at −1 and 246,510 at +1. This rules out one uniform signed channel offset across the frame.

| Point or observation window | Scene | Electron RGB | Native RGB |
|---|---|---|---|
| Sidebar (201, 510) | All three | 16, 16, 41 | 18, 18, 42 |
| Footer (505, 842) | All three | 12, 12, 26 | 13, 13, 27 |
| Stage (1011, 510) | Draft | 14, 14, 35 | 13, 13, 35 |
| Stage (1011, 710) | Empty | 15, 15, 35 | 14, 14, 34 |
| Composer interior (813, 737) | Draft | 23, 23, 48 | 23, 23, 48 |
| Composer interior (905, 527) | Empty | 23, 23, 48 | 23, 23, 48 |
| Spectrum edge (810, 787) | Draft | 76, 12, 105 | 38, 8, 77 |
| Welcome card (1110, 371) | Welcome | 9, 9, 34 | 9, 9, 35 |

These are center pixels. The JSON also gives the median and min/max per channel in the surrounding 5×5. At the card sample the Electron blue alternates between 34 and 35 in a repeating pattern while the native 5×5 is constant. At the draft stage sample a 2×4 Electron window starting at (1011, 510) has red rows `14 13 14 13` and `13 14 13 14`. Native red is 13 throughout.

## What the independent paths establish

**Pixel encoding.** Electron is RGB8 and GPUI is RGBA8. All six PNGs are untagged and contain only IHDR, IDAT and IEND chunks. Removing the comparator decoder's explicit sRGB conversion leaves every decoded byte identical. The exact same composer interior bytes on two screens also argue against a wholesale capture encoding error. The PNGs leave the transfer function and alpha convention of intermediate surfaces unresolved. Electron records a Chromium page screenshot at CSS scale with omitted page background. The native reproduction path uses a private Gamescope screenshot of the composited output and a 1:1 client crop with metadata stripped. The sibling source and capture launchers identify the paths, but the six artifacts contain neither a GPU surface receipt nor a pre-Gamescope image. [Electron launch](reference.spec.ts:126) · [Electron screenshot](measure.ts:98) · [Native capture](../../../gpui100-native/apps/desktop-gpui/scripts/frame_capture.py:39)

**Alpha and color.** CSS specifies premultiplied interpolation in sRGB for the sidebar, stage and welcome tokens. Native reproduces the token mixing in `landing.rs` and converts its straight RGBA result to GPUI Hsla. It preflattens the conversation stage, paints the intro veil separately and supplies the sidebar noise as image tiles. GPUI Blade selects blend factors by surface alpha mode, requests an sRGB presentation color space and uses a linear sampler for image sprites. The output's opaque alpha cannot distinguish straight from premultiplied intermediate paint, and the near-black tokens are too close to distinguish encoded from linear source-over reliably. Using the inspected native card token over (14, 14, 34), floating-point encoded source-over predicts (9.49, 9.49, 34.74), yielding (9, 9, 35) when rounded once. This agrees with the native card point. One-time rounding does not reproduce the Electron spatial variation. The repeating pattern is consistent with ordered channel quantization or dithering. Its exact paint stage is unresolved. A discriminating swatch in a future isolated run is 50% white over opaque black, approximately 128 in encoded RGB or 188 with linear-light blending followed by sRGB encoding. Compare the native client and Gamescope output bytes at the same coordinates, alongside opaque gray and RGB primary ramps. [CSS paint tokens](../../apps/desktop/src/app/redesign/tokens/color.css:85) · [Native token math](../../../gpui100-native/apps/desktop-gpui/src/landing.rs:178) · [Native paint conversion](../../../gpui100-native/apps/desktop-gpui/src/theme.rs:77) · [Blade blend state](/home/christopher/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-0.2.2/src/platform/blade/blade_renderer.rs:158)

**Font selection and rasterization.** Electron declares variable Oswald and Mona Sans faces. The prepared native path registers static Oswald 300 and Mona Sans 400, 500 and 600 with width pinned to 100, plus a converted JetBrains Mono. The fallback path registers bundled variable Oswald and Mona Sans. I regenerated the four static faces locally from the checked-in input fonts using the native preparer's HarfBuzz function. Fontconfig found the intended static weights but the three Mona instances all retained the PostScript name `MonaSans-ExtraLight` and the `Mona Sans ExtraLight` family alias. The variable TTF also exposes that alias across its named weights. Electron's draft reports the platform family through CDP and GPUI reports the family of the shaped run, so the labels alone do not identify the face bytes or effective weight. The draft is 14 px on both sides and its two measured widths agree within 1/64 px. Linux GPUI selects from its font database and rasterizes through Swash. The rendered strokes can differ with identical face outlines because of origin quantization, hinting and coverage blending. The intro JSONs lack font observations. Test the same resolved face file and axes at the same baseline and compare glyph IDs, advances and coverage independently. A font selection fix should affect ink and may affect advances, while the sidebar patch should keep its identical cross-screen hash within each renderer. [CSS face declarations](../../apps/desktop/src/app/redesign/tokens/type.css:4) · [Native asset preparation](../../../gpui100-native/apps/desktop-gpui/scripts/portal_art.py:101) · [Native loading](../../../gpui100-native/apps/desktop-gpui/src/main.rs:233) · [Native shaped observation](../../../gpui100-native/apps/desktop-gpui/src/probe.rs:120) · [GPUI Linux font selection](/home/christopher/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-0.2.2/src/platform/linux/text_system.rs:93)

**Geometry and rounding.** Both observers quantize published edges to 1/64 px. The draft chat and dock anchors, empty rail and chat anchors, and welcome stage anchor match exactly. The empty compact composer extends 13/64 px farther in both vertical directions in native. The draft editor's bottom is 14/64 px farther down. Chromium measures DOM text range rectangles while GPUI constructs rectangles from shaped line positions and line height. Draft line-to-line top advances are 1,433/64 px in Electron and 1,434/64 px in GPUI. The first line top differs by 1 px, which does not by itself establish a baseline shift. GPUI separately floors glyph origins and selects a subpixel raster variant in its draw path. A fractional geometry correction should move the compact composer's affected boundary rows and leave the opaque card center and distant sidebar patch unchanged. Spectrum color also depends on focus opacity and gradient sampling. Inspect those paths if its interior edge remains dark after aligning geometry. [DOM geometry](measure.ts:17) · [Native geometry](../../../gpui100-native/apps/desktop-gpui/src/probe.rs:14) · [GPUI glyph origins](/home/christopher/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-0.2.2/src/window.rs:2963) · [CSS composer edge](../../apps/desktop/src/app/redesign/portal-composer.css:86) · [Native composer paint](../../../gpui100-native/apps/desktop-gpui/src/composer_ui.rs:65)

## Cross-screen correction and test

The sidebar grain in both producers repeats exactly at lag 128 across all 21,600 positions in the control-free rectangle `[110,450,245,610)`. Lag 127 matches 3,128 positions in Electron and 2,551 in native. Each renderer's patch SHA-256 repeats across all three scenes. Cross-renderer, 21,265 positions have a maximum delta of 2 and 335 have a maximum delta of 3. Texture is already present at the expected scale. Its phase, filtering, opacity and base paint can be tested independently by capturing the canvas alone, then the veil alone over that canvas, then adding the repeated grain. Compare each step, including the source texture's resampling and its alpha representation, before choosing a change. The native canvas formula yields (12.75, 12.75, 26.544) in byte units, consistent with the observed native footer after one rounding. Electron defines #0a0a1a for the dark skin seed and also layers artwork; the seed alone does not predict the observed footer RGB. The shared source boundary is the native sidebar veil and its image tile draw, with the shell canvas supplied underneath. [Electron sidebar paint](../../apps/desktop/src/app/chat/sidebar/portal/portal-sidebar.css:12) · [CSS artwork stack](../../apps/desktop/src/app/redesign/portal-artwork.css:26) · [Native sidebar veil consumer](../../../gpui100-native/apps/desktop-gpui/src/sidebar_ui.rs:27) · [Native grain tiles](../../../gpui100-native/apps/desktop-gpui/src/sidebar_ui.rs:251) · [Native shell canvas](../../../gpui100-native/apps/desktop-gpui/src/landing.rs:261)

A successful shared paint correction should collapse the patch's signed deltas toward zero in all three scenes, preserve the 128 px period and keep the sampled composer interiors at (23, 23, 48). Exact patch equality would remove 21,600 changed pixels from each full frame with all else held fixed. If the untextured veil agrees and the bias reappears only after adding grain, focus on the image sampler and sprite alpha path. If it persists without grain, focus on the underlay and translucent paint path. Large remaining errors can come from the controls or shifted layout over that background. The sidebar error share is an upper bound on the impact of any sidebar correction, since it includes both effects.

## Reproduction

Use Python 3.11+ and the harness's ImageMagick 7. Each PNG must have its capture JSON beside it. The diagnostic prints JSON to stdout. It accepts matching viewports with visible, non-flat RGB8 or RGBA8 images. Omit the layout option for full-frame analysis or supply a custom layout with half-open named rectangles, text-only flags, coordinate samples and optional horizontal repeat probes. Uncovered pixels remain in the total. Overlapping regions are rejected.

```bash
report=$(realpath ~/.hermes/workspace/reports/gpui100-195ce51)
audit=tools/gpui-parity/render_audit.py
layout=tools/gpui-parity/fixtures/render-audit-layout.json
out=tools/gpui-parity/artifacts/render-audit
mkdir -p "$out"

python3 -B "$audit" --layout "$layout" --scene draft \
  "$report/draft-ab/electron/draft-refocused.png" \
  "$report/draft-transcript/native/draft-refocused.png" > "$out/draft.json"

for scene in empty welcome; do
  python3 -B "$audit" --layout "$layout" --scene "$scene" \
    "$report/intro-ab/electron/$scene.png" \
    "$report/intro-paint/native/$scene.png" > "$out/$scene.json" || break
done
```

All three full-frame counts matched `parity.difference` when called independently on the original decoded buffers. Region counts, class counts and histogram populations reconcile with frame totals. The overlap check rejected an intersecting synthetic layout. All 15 existing standalone harness tests passed. The saved captures establish differences for these three pairs. The native source was inspected in the sibling worktree and the prepared faces were generated locally. The exact capture-time font bytes, renderer surface configuration and intermediate textures remain unverified.
