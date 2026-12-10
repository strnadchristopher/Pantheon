# UX lane report: final design and usability pass

Branch `noah/polish-ux`, based on `noah/polish` `a77f7a1553`. Product: `apps/desktop-gpui`. No Electron, backend Python, dependency or `ui_settings.rs` changes. Nothing pushed, rebased or amended; every commit used `LEFTHOOK=0`.

- Full audit: `.lane/ux-audit.md`
- Baseline acceptance (before this lane): `/home/christopher/.cache/pantheon-polish/lanes/ux/acceptance.QnNPU27H`
- **Final acceptance: `/home/christopher/.cache/pantheon-polish/lanes/ux/acceptance.oUulYqal`** (94 named PNGs: the original 91 plus `ux-settings-scrolled`, `ux-rightbar-closed` and `ux-sidebar-hover`)

## Audit summary

27 audit rows (the request's bullets plus two sub-items). **25 done, 1 partial, 1 missing.**

- **Partial:** "Crucial QOL features" (19a). The right sidebar still has no Files tab and no remote binary download (from the rightbar lane's report).
- **Missing:** "two pre-warmed subagents" (25). Nothing in GPUI or the backend implements it. Backend Python is outside this lane.
- **Update button:** it was "done" on paper, but the icon was 75% grey rather than white. It's now a white key (fixed here).

The adversarial pass found 18 more issues: 16 fixed, 1 softened, 1 not fixed. Details are in the audit's second table.

## What changed and why

Priority order was: explicit requests, then dead or confusing interactions, then polish. Before/after names refer to the baseline and final directories.

### Things Christopher asked for

1. **Update button is white**, the gear's size, with a corner badge (`sidebar_ui.rs` `update_button`). The request said "make it white"; it was a grey glyph. Before/after: `shell-update-badge.png`.
2. **Subagent bars and shelf.** The bars above the textarea were cramped and misaligned:
   - chevrons sat at three different x-positions;
   - Stop buttons weren't on one edge;
   - hairlines doubled between rows;
   - grey dots were too faint;
   - there was a "Collapse subagents" text button.

   Changes (`status_stack_ui.rs`):
   - Every row now uses one geometry: a 14px lead column, the content, a chevron icon, then a 76px action column.
   - Running work shows a green dot.
   - Three or more workers fold under a "N subagents working" header that also folds them back.
   - A clean worktree no longer shows "0 files changed +0 −0".
   - Added/removed counts are green and red.

   Before/after: `activity-three-expanded.png`, `integration-combined-glass.png`, `activity-process-stopped.png`. Acceptance now asserts every Stop shares one right edge (`ux_stop_column`).
3. **Closed right sidebar: no rail.** The 34px opener rail is gone (`CLOSED = 0`). The opener is a `layout-sidebar-right` icon in the top-right chat header, with a tooltip and Ctrl Alt B. The icon is codicons' left-sidebar glyph mirrored; NOTICE updated. Before/after: `rightbar-collapsed.png`, new `ux-rightbar-closed.png`.
4. **Settings sheet "clipped".** It does scroll. A new step scrolls it to "Use the Electron app instead" and the About row (`ux-settings-scrolled.png`). Long sheets now fade softly at the card's foot, so the cut row reads as "more below".

### Dead or confusing interactions

5. **Stranded keyboard focus after Stop.** Clicking a shelf Stop removed the focused button, and after that every shortcut was silently dropped. Ctrl+Alt+W stopped closing tiles. The new journey step exposed this. Focus now returns to the draft, and the same applies to the new header opener. The journey proves it: it closes tiles by keyboard right after a Stop, and toggles the sidebar by keyboard right after clicking the opener.
6. **Close-chat trap.** After closing the right sidebar, the pointer landed exactly on the chat's ×, so a double click closed the chat. The opener now sits rightmost, where the panel's close button was. Acceptance checks the spot.
7. **Sidebar appearance dot.** Every chat row showed a grey "●", and its click target hid on hover, so it was a dead button. Colored chats keep a color tag. The control moved into the hover actions next to Archive, with a tooltip (`ux-sidebar-hover.png`).
8. **Model picker** now marks the current choice (Auto or the picked model) with a check (`composer-model-open.png`).
9. **Lingering focus boxes.** GPUI has no `:focus-visible`, so clicked buttons kept a ring or fill (gear, +, mic, chips). Rings now show only after Tab/Shift+Tab and clear on the next mouse press (`ui.rs` `keyboard_focus`). Before/after: gear in `shell-first-launch-glass.png`, + in `composer-attachments-error.png`.

### Polish

10. **Empty button label.** `button()` always added an empty label child, which took a flex gap. It shifted every icon/label row right; for example, chat titles sat 8px right of their group headings. Fixed once in `ui.rs`.
11. **Composer footer.** Stop was 30px/14px and the model pill 24px, next to 28px/12px Send/Steer. All are now 28px/12px. The + is an icon button matching the mic.
12. **Glass status chips** were opaque black slabs. They now use `Palette::chip()`: a faint ink wash in glass, the raised surface otherwise.
13. **Disclosure chevrons** in activity and tool rows are now the bundled chevron icon instead of the "⌄"/"⌃" font glyphs, which rendered tiny and uneven.
14. **Sidebar veil** now reaches the window bottom in glass. Before, the status-bar floor left a 40px strip of bare wallpaper under it.
15. **Sidebar group headings** get more air above than below.
16. **Subagent result rows** share the tool rows' left edge.
17. **Glass top fade** uses a lighter veil. See "What's still not right".

## Acceptance assertions changed

All additions, all intentionally stricter:
- The new `ux_journey` runs right after the shell journey.
- `ux_stop_column` runs in the activity journey.
- A keyboard tile-close runs after the activity journey.
- Every existing assertion is unchanged.

The rightbar journey still finds `rightbar-toggle`; it now lives in the header.

## Gates (final tree, `cb3f139ec98` + docs)

| Gate | Result |
| --- | --- |
| `bash ../archie lib` | **129 passed**, 0 failed |
| `bash ../archie bin` | **23 passed**, 0 failed; 4 warnings, all pre-existing (`pages::glyph`, `LANDING_WIDTH`, `NativeToggle`, `portal_art`) |
| `bash ../archie acc` | **Passed**: release build + all journeys + `shell-quota-refreshed.png`, `acceptance.oUulYqal` (89s) |

Formatting: Noah has no cargo or rustfmt, and the bridge has no fmt command. Edits were kept rustfmt-shaped by hand (100 columns, single-line if/else ≤ 50, closure brace rules) but **were not machine-checked**. Run `cargo fmt` on the touched files on Archie before release if it matters.

## What's still not right

- **The lane's acceptance runner has a ~100s limit, and the journey takes 86–99s.** The baseline before this lane already took 99s. Three of my runs were killed at the limit with no traceback, so this lane's `acc` can flake under load. I trimmed my steps, and the final run took 89s. The shared integration runner uses 240s; prefer that for the release gate.
- **Glass top fade:** over glass the header shows one veil, so any fade strong enough to hide text makes a visible step at the header's bottom edge. I softened it, but text right under the header is only half-faded. A real fix needs the header to share the fade while scrolled (scroll-edge effect), which needs the thread's scroll state in the header.
- **Right sidebar artifact titles** paint their first ~3 glyphs lighter (`rightbar-artifacts.png`). It isn't the clamp/weight combination: two attempts changed nothing, and I reverted them. Cause unknown.
- **New chat button:** the icon and label look nearly touching despite `gap(10)`. I couldn't measure it reliably here, so I left it.
- **Pre-warmed subagents (request item):** not implemented anywhere. This is backend work.
- The colored circles in captures are the synthetic fixture wallpaper. Real compositor blur, a real wallpaper and the installed backend were not exercised.
