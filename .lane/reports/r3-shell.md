# Shell lane report (r3)

Branch `noah/r3-shell`, base `84162bd6fb`. All five items are in commit
`99c050c09b` (`feat(gpui): Pantheon icons, push sidebar, plate brand mark and
artwork backgrounds`). The items share `sidebar_ui.rs`, `ui.rs` and the
acceptance journey, so I could not split them cleanly into separate commits.

**Artifacts:** `/home/christopher/.cache/pantheon-r3/lanes/shell/acceptance.LMJMcXoO/`
(the Gamescope shell acceptance passed with the final release binary, and the
journey still ends on `shell-quota-refreshed.png`).

## Checks run

- Lib tests: 136 pass, including the new tests listed under each item.
- Bin tests: 26 pass.
- `cargo check --features full-shell`: clean. The only warnings were already
  there on base: `Page::glyph`, `LANDING_WIDTH`, `NativeToggle`, `portal_art`.
- `scripts/test_bundled_icons.py`: 5 tests pass.
- `tests/remote_gateway.rs`: **failed on this machine for an environmental
  reason, not because of this lane.** `remote_fixture.py` is started with
  system `python3`, which has no `httpx` module. I wasn't allowed to rerun it
  with `HERMES_PYTHON` pointing at a venv, so this lane has not run it. The
  lane doesn't touch the gateway or the remote code.
- Shell acceptance: full rendered run passed (`scripts/shell_acceptance.py`,
  new section `shell_r3_journey`).

## 1. Pantheon icon set: done

- There are 55 SVGs in `assets/icons/pantheon/`. Each uses a 16x16 viewBox,
  `stroke-width="1.5"`, round caps and joins, `currentColor` and no fill.
  `scripts/pantheon_icons.py` generates them.
- One module, `src/icons.rs`, maps names to the embedded SVGs:
  `icons::icon(name, color, size)` and `icons::asset(path)`. Old names
  (`settings-cog`, `robot`, `layout-sidebar-left`, `transcript-copy`, …) still
  resolve through a `LEGACY` alias table, so callers that were not migrated
  keep working. `theme::icon` now delegates to it.
- Removed: pixelarticons, codicons, `shell/` and `transcript/`, including their
  LICENSE/NOTICE files, since none of those packs is shipped any more.
- Emoji and text glyphs used as icons are replaced across the shell:
  - The ⏱ duration clock, in `ui.rs` and `plugin_ui.rs`.
  - Message actions: copy, edit, fork and retry.
  - The code-copy check.
  - Close buttons.
  - The status-menu check.
  - Scroll-to-bottom.
  - Markdown ☑/☐ checkboxes.
  - Activity rows (check, cross, pending, tool, disclosure).
  - Status stack.
  - Model-picker check.
  - The classic send/stop button.
  - Plugin-render checks and swatches.

  In the shared UI files I only changed icon lines. `markdown.rs` is
  unchanged; its ☑/☐ markers are now drawn as icons in `ui.rs`.
- Full list: message, settings, search, plus, minus, close, chevron-down, chevron-up,
  chevron-left, chevron-right, arrow-up, arrow-down, enter, archive, unarchive,
  download, bell, folder, file, image, clock, timer, plug, chart, agent,
  capabilities, mic, zap, tool, eye, layout-grid, layout-master,
  layout-dwindle, layout-columns, sidebar-left, sidebar-right, panel-bottom,
  swap, fullscreen, more, copy, check, retry, edit, fork, branch, circle,
  pending, circle-check, circle-cross, cross, stop, checkbox,
  checkbox-checked, dot.
- **Verification:**
  - `icons::tests::every_icon_is_a_small_line_svg_in_our_convention` and
    `icons::tests::names_are_unique_and_legacy_names_resolve`.
  - `test_bundled_icons.py`, which now also fails if:
    - an old pack comes back;
    - `.path("x.svg")` is used outside `icons.rs`;
    - a banned icon glyph appears in shell source.
  - Contact sheets `shell-icons-sheet.png` (glass), `shell-icons-sheet-dark.png`
    and `shell-icons-sheet-light.png`, rendered by a fixture-only overlay.
- **Uncertainties:**
  - Plugin crates owned by other lanes still use a few text glyphs (for
    example ▸/▾ in genui and better-session-appearance). I left them alone.
  - The full-shell inbox "•" bullet is text punctuation, not an icon, so I
    left it.
  - At 12 px the clock reads slightly heavy. It may want a 1.25 stroke
    variant later.
  - `--portal-assets` (parity fixture only) can still override a few icon
    paths through `PORTAL_ICONS`.
  - On the glass sheet you can see sidebar text through the translucent
    card. That only affects the fixture overlay.

## 2. Sidebar pushes the layout: done

- The pure logic lives in `src/sidebar_motion.rs` (lib):
  - 180 ms cubic ease-out.
  - The animation starts from the current position, so reversing it mid-slide
    doesn't jump.
  - It chooses between `Push` and `Over`.
- **Push:** `sidebar_slot` animates the sidebar's width and the tiles reflow
  with it every frame. There is no dark overlay, and the sidebar keeps its own
  backing. The sash is hidden while the sidebar is moving.
- **Minimum width:** the session area keeps at least 400 px. Below rail +
  sidebar + 400 px the sidebar slides over the tiles instead. In that mode it
  sits on an opaque base, uses a transparent click-catcher (no dimming), and
  closes on Escape. Above that threshold the sidebar shrinks before it
  overlays.
- **Persistence:** the open state is saved in `drafts` `State.sidebar_open`.
  The serde default is open, so older files open the sidebar.
- **Toggle:** the shortcut and the button share `toggle_sidebar`, which flips
  state at once (optimistic) and saves. When closing, it moves focus to the
  draft so focus isn't stranded in the hidden sidebar.
- **Reduced motion:** `shell_widgets::reduced_motion()` honours
  `PANTHEON_REDUCE_MOTION`. On Linux it also honours
  `gtk-enable-animations=false` in the GTK 3/4 `settings.ini`. It needs no
  extra dependencies.
- **Verification:**
  - `sidebar_motion::tests::{motion_eases_out_over_180ms_and_lands,
    reduced_motion_lands_immediately,
    reversing_mid_flight_starts_from_the_current_position,
    wide_windows_push_at_the_chosen_width,
    very_narrow_windows_slide_over_without_covering_everything}`.
  - `drafts::tests::sidebar_open_round_trips_and_old_files_open_it`.
  - Screenshots, all with two tiles:
    - `shell-sidebar-open.png`, `shell-sidebar-mid.png` (held at the midpoint
      by a probe hold file) and `shell-sidebar-closed.png`, plus `-dark`
      variants.
    - `shell-sidebar-760.png`: the acceptance asserts sessions are at least
      400 px wide.
    - `shell-sidebar-narrow.png`: a 600 px window, sidebar in overlay mode.
  - The acceptance also checks that the persisted drafts file contains
    `sidebar_open: false` after closing.
- **Uncertainties:**
  - Reduced motion is detected only from the env var and the GTK setting.
    macOS and Windows fall back to the env var.
  - In overlay mode the sidebar uses the opaque backdrop colour rather than a
    dedicated overlay surface.

## 3. Brand mark: done

- The mark is now the light variant: `brand::mark(dark, height)`, a white
  plate with a small radius (20% of the height) and a hairline border in light
  mode.
- The asset is `assets/brand/pantheon-mark.png`, a 48x56 tight crop of the
  mascot (5.9 KiB). It is rendered at 28 px tall in the sidebar (was 24) and
  stays sharp at 1x and 2x.
- Where the mark is used now: the sidebar header, Settings > About, the rail
  (`RAIL_MARK`) and classic (20 px).
- **Where the old mark still appears (unchanged):** the window, tray and
  Windows `.ico` icons. They come from `assets/brand/pantheon-gpui.png` and
  `pantheon-gpui.ico` (made by `scripts/make_gpui_icon.sh`, embedded by
  `brand.rs` `APP_ICON` and `build.rs`). That is the mascot with the chip
  badge, and it is a separate decision.
- **Verification:** `shell-brand.png`.

## 4. New chat button spacing: done

- The label now sits 10 px from the icon (`ROW_ICON_GAP`). I set it as an
  explicit margin on the label because `gap` on this button row had no visible
  effect; the same row structure in older screenshots shows no gap either. I
  haven't found the root cause. The Archived entry gets the same treatment.
- **Verification:**
  - The acceptance asserts that the "new-chat-label" probe region starts at
    least 35 px from the button's left edge.
  - `shell-newchat.png`.

## 5. Artwork backgrounds: done

- Settings > Appearance > Background offers these choices, each with a
  thumbnail and a name:

  | Choice | Label |
  | --- | --- |
  | glass (the default window look) | Window |
  | plain | plain |
  | hero | Cathedral |
  | conclave | Conclave |
  | liveness | Vigil |
  | janitor | Ashes |
  | talk-like-me | Scribe |
  | measured | Scales |

- A choice applies optimistically and is saved per profile in `UiSettings`:
  `backdrop` (kebab-case, `#[serde(other)]` falls back to Window) and
  `backdrop_veil`, both serde-default fields. When an artwork is selected, a
  strength control ("veil", 35–90%, five stops, arrow keys) replaces the
  Transparent/Blur switches.
- **Rendering:**
  - Cover-fit image behind the UI.
  - The blur is baked in at build time (Gaussian blur 3 on 1280 px WebP).
    Nothing is blurred at runtime, which keeps scrolling and typing cost the
    same as an opaque background.
  - The dimming is the theme's veil: `Palette::veiled`, which is stronger in
    light mode so text stays readable.
  - The hero image is cropped below its title text.
- **Binary growth (embedded assets):**

  | Asset | Size |
  | --- | --- |
  | Backdrops (6 full + 6 thumbnails, WebP) | +231,592 B |
  | Pantheon icons | +15,624 B |
  | Brand mark | +6,117 B |
  | Removed icon packs | −14,044 B |
  | **Net** | **≈ +239 KB (234 KiB)** |

  This is the asset delta. I didn't build a base release binary to compare
  against. WebP decoding is already in gpui's `image` features, so no
  dependency was added.
- **Verification:**
  - `ui_settings::tests::backdrop_round_trips_and_old_or_future_documents_fall_back`
    and `theme::tests::a_painting_is_veiled_more_heavily_in_light`.
  - The acceptance selects an artwork and a veil, reopens Settings and checks
    both were saved.
  - Screenshots:
    - `shell-settings-backgrounds.png` and `shell-settings-backgrounds-chosen.png`.
    - `shell-bg-{conclave,hero,janitor,liveness}.png`, each with a `-dark`
      variant.
    - `shell-bg-liveness-light.png`.
    - `shell-bg-turn-duration-light.png`, a live turn on an artwork.
- **Uncertainties:**
  - I didn't measure frame times. The design keeps the per-frame cost to one
    cached textured quad.
  - Talk-like-me and measured have no dedicated screenshots; their
    thumbnails show in the settings shots.
