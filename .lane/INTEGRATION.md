# Round 3 integration into `noah/r3`

Base: `84162bd6fba9`. Local integration only: no push, amend, rebase, installation,
or restart of an installed client/gateway. Original lane commits and authorship
are retained by five ordered `--no-ff` merges.

## Merges and reports

| Order | Lane | Merge commit | Preserved report |
| --- | --- | --- | --- |
| 1 | transcript | `2c70b15305` | `.lane/reports/r3-transcript.md` |
| 2 | composer | `d4dfc57e8f` | `.lane/reports/r3-composer.md` |
| 3 | editor | `09d59ed39b` | `.lane/reports/r3-editor.md` |
| 4 | plugins | `016bc6a8f0` | `.lane/reports/r3-plugins.md` |
| 5 | shell | `d7354d1214` | `.lane/reports/r3-shell.md` |

Each incoming `.lane/REPORT.md` was moved to its lane-specific path before its
merge commit. One historical artifact reference in the plugins report carries a
lint exemption; its original evidence text remains intact.

## Conflicts and semantic integration

Both relevant reports were read before resolving each conflict.

- **Composer / transcript, `workspace.rs`, admission receipt:** retained the
  composer's `animated_from` update to avoid replaying a confirmed optimistic
  bubble, and called transcript's `flush_transcript_activity()` so deferred
  reasoning and tools both follow their owning user row. Did not restore the
  older tools-only flush.
- **Composer / transcript, `workspace.rs`, completion before receipt:** retained
  optimistic acknowledgement, image cleanup and animation suppression, then
  flushed all transcript activity. The completed-before-receipt transition and
  measured thinking hydration remain intact.
- **Plugins / editor, `shell_acceptance.py`:** retained both complete journeys,
  with a fresh-chat reset between them. The transcript, composer, activity,
  shell, editor and plugin fixture content and default journey steps all survive.
- **Shell / composer, `activity_ui.rs`:** retained the upward, bounded,
  shadow-free activity popover and replaced its close glyph with the shell SVG
  button and a descriptive tooltip.
- **Semantic shortcut collision:** editor Ctrl/Cmd+K formats a link on a word or
  selection, and propagates to the palette in an empty/no-word editor. Existing
  Ctrl/Cmd+P opens the palette in every editor state. Ctrl/Cmd+B remains bold in
  populated editors and sidebar toggle in an empty editor; new Ctrl/Cmd+Shift+B
  toggles the sidebar without altering a populated draft. Plugin journeys use
  the global palette shortcut. Real input checks exercise both link formatting
  and palette access, and the populated layout journey exercises the sidebar
  shortcut. Documented in the desktop README.
- **Missing backend result contract:** the plugins lane added `native_ui` to
  `plugins.manage` without adding it to `AgentPluginRow`. The real strict RPC
  entry-point sibling suite failed 10 tests before this fix. Added a typed
  descriptor/contribution/open/dock/route contract, regenerated shared TS and
  OpenRPC, and added a discovery-through-RPC regression. Malformed native
  metadata is omitted before it can invalidate the entire inventory. Discovery
  never imports plugin code.

## Cross-lane glue

- One **77-icon Pantheon set**: added 22 matching SVGs for session sigils,
  sorting and flow arrows. GenUI disclosures/sorting/active nodes/flow arrows,
  compiled session appearance, Python appearance, plugin controls/status, and
  remaining compatibility fallbacks now use the central name-to-SVG module.
  Persisted appearance names resolve through aliases. Prepared parity assets
  cannot override a bundled house icon. Recursive icon checks include plugin
  crates; task markers and identity hash sentinels remain data.
- Native `Node.icon` is optional and bounded, so old protocol-v1 trees continue
  decoding. Python SDK helpers support it. `json_view` / `Kind::Json` share the
  transcript inspector's typed fields, nested disclosures, Raw/Structured,
  complete Copy, bounds, and wheel isolation. The real Python example shows
  both icons and structured data. Published the SDK in the plugin API registry
  and regenerated its documentation.
- Unified reduced-motion detection for sidebar, editor, transcript tool rows and
  effort slider, retaining all three environment spellings plus the shell's GTK
  preference detection.
- Added breathing room after expanded tools. Their backgrounds, labels and
  multiline JSON values now dissolve at the same top edge as transcript prose;
  rows restore full opacity when the edge fade is inactive.
- Preserved the full-width composer, editor, status stack and directly adjacent
  bottom-right activity row. A new combined journey populates all three tiles,
  checks active composer/editor/pill geometry, records optimistic sends, and
  captures one/two/three columns in dark, glass and artwork, both settled and
  halfway through sidebar push. Three columns use a 1600px viewport, respecting
  the existing minimum tile width rather than bypassing it.
- Fixed two acceptance setup issues: await a newly created tile and editor focus
  before typing, and explicitly select dark before the activity dark specimen.
  Added Scribe and Scales background captures while retaining all prior ones.
- Applied the crate's required formatting, including pre-existing formatting
  differences that individual lanes had intentionally left untouched.

## Verification

Final rendered acceptance directory:

`/home/christopher/.cache/pantheon-r3/acceptance.kj9FzAxm`

**Full default rendered acceptance passed with exit code 0**, ending with a real
quota refresh and `shell-quota-refreshed.png`. There are 227 PNGs, including the
transient compositor capture. Gate logs and the release SHA-256 are saved in
`verification/` inside the artifact directory. Integration glue commit: `15c742f029`.

| Gate | Result |
| --- | --- |
| `cargo fmt --manifest-path apps/desktop-gpui/Cargo.toml -- --check` | pass |
| locked no-default-features library tests | 169 passed |
| locked desktop binary tests | 48 passed |
| locked `--features full-shell` check | pass |
| locked release build | pass; no new warnings |
| canonical script suite | 40 passed, 1 existing Shiki-worker skip, 12 files |
| canonical backend suite, including generated contracts and public SDK | 243 passed, 18 files |
| real local/remote gateway integration | 4 passed |
| `python scripts/check --base 84162bd6fba9` | 26 checks passed; health: 0 blocking, 0 advisory |
| `git diff --check` | pass |
| public-surface compatibility against base | pass; zero public names/methods/tests removed |
| pinned-catalog core imports | pass; 2514 entries, no lost imports |

The release retains the four base binary warnings: `Page::glyph`,
`LANDING_WIDTH`, `NativeToggle`, and `portal_art`. The existing dependency
`proc-macro-error2` future-compatibility notice also remains.

The supplied interpreter's alternate stdlib symlink caused the same home-I/O
setup failure recorded by the plugins lane. A disposable venv reuses the supplied
packages and normalizes its interpreter paths; the home-I/O guard was not
changed or disabled. Backend tests pass with it.

Supplemental `boundary_lint.py --check` still reports **8 pre-existing GenUI
imports** in `plugins/hermes-genui/dashboard/plugin_api.py` and
`plugins/hermes-genui/tools/assistant.py`. Both files are unchanged from the
exact base. A scoped comparison confirms zero introduced findings; no boundary
baseline was changed to hide them. The new Python examples import the published
SDK and produce no private-import findings.

Focused combined acceptance passed at `acceptance.Z7fD1Lfy`; focused editor
acceptance passed at `acceptance.YDSVwnxD`. These are diagnostics, not a substitute
for the final default journey above. Earlier failed runs are preserved: one
exposed the new-tile setup race, one exposed the Ctrl+K collision, and an initial
combined probe assumed a single tile had a numbered multi-tile anchor.

## Christopher's request

Screenshot paths below are relative to the final artifact directory. Statuses
retain the lane reports' limitations rather than treating a passing screenshot
as proof of full product parity.

| Request item | Status and evidence |
| --- | --- |
| Learn from Mercury / Python agent-plugin flexibility | **partial**: gateway-owned Python workers, native page/pane/settings/commands/actions/status/directives work; arbitrary Python session-row trees remain open. `plugins-python-example-page.png`, `plugins-python-example-appearance-port.png` |
| GenUI refuses requests / broken refresh and retry | **done** for tested local and remote transports, including recovery and absent/disabled states. `plugins-genui-board.png`, `plugins-genui-error-retry.png`, `plugins-genui-recovered.png` |
| Replace clock emoji and use our own SVG icons | **done** on the integrated surfaces and plugin sigils, with 77 embedded SVGs. `shell-turn-duration-glass.png`, `shell-icons-sheet-dark.png` |
| Cosmic-horror artwork in settings | **done**, all six artworks and veil controls. `shell-settings-backgrounds-chosen.png`, `shell-bg-talk-like-me.png`, `shell-bg-measured-dark.png` |
| New Chat icon/text margin | **done**; geometry assertion retained. `shell-newchat.png` |
| Taller, animated, optimistic effort slider | **done** for supported model levels, pointer/keyboard input, saving and rollback. `composer-effort-high.png`, `composer-effort-mid-animation.png`, `composer-effort-rollback.png` |
| Long editor wiggle | **partial**: speculative-measurement feedback removed and fresh idle frames stable, but original symptom did not reproduce on base. `editor-long-scrolled-dark.png`, `editor-measurements.json` |
| Mouse-wheel scrolling in editor | **done** in synthetic real-input checks, including narrow tiles and keyboard reveal. `editor-long-scrolled-glass.png`, `editor-narrow-dark.png` |
| Obsidian-level markdown editing | **partial parity**: live preview, smart edits, undo, task controls and raw submission verified; full grammar, bidi visual motion and physical IME remain open. `editor-live-preview-dark.png`, `editor-caret-in-span-glass.png` |
| Graceful top fade | **done** for tested prose/code/bubbles/tools; no painted gradient band. `transcript-top-fade-glass.png`, `transcript-top-fade-dark-at-top.png`, `integration-3tiles-glass.png` |
| Activity tracker bottom right above input | **done** with reserved row and upward popover. `composer-activity-popover-glass.png`, `integration-3tiles-dark.png` |
| Optimistic send | **partial**: ordinary/new-chat/settings-fenced sends, staged-image retry, rollback and reconciliation work; distinct unstaged offline attachment sets remain open. `composer-send-new-chat-pending.png`, `composer-send-failed.png`, `integration-3tiles-pending.png` |
| Expanded tool-call JSON and clean background | **done** for bounded structured/raw inspection and full Copy. `transcript-tool-terminal.png`, `transcript-tool-generic-glass.png`, `plugins-python-example-page.png` |
| Display thinking | **done** for visible provider reasoning, with truthful missing historical timing fallback. `transcript-thinking-live.png`, `transcript-thinking-expanded-glass.png` |
| Tool-body wheel must not scroll the page | **done**, real wheel assertions at both inner limits. `transcript-tool-scrolled.png` |
| Full-width input/top border | **done** in the default shell at one/two/three tiles. `composer-fullwidth-1tiles.png`, `composer-fullwidth-2tiles-glass.png`, `integration-3tiles-artwork.png` |
| Light-background, taller Pantheon mark | **done** for the UI mark; window/tray/Windows icon assets remain a separate unchanged item. `shell-brand.png` |
| Sidebar slides and pushes sessions without dimming the app | **done**, populated matrix and midpoint geometry verified; narrow overlay fallback retained. `integration-3tiles-glass-sidebar-mid.png`, `shell-sidebar-narrow.png` |
| Model list loading speed | **done** for cached first-frame rows and nonblocking custom-provider discovery. Zero-RPC cached-open assertion retained. `composer-model-open-instant.png`, `composer-model-latency.json` |
| Optimistic UI everywhere | **partial overall**: touched dock, theme/sidebar and native-plugin actions verified; no audit of every unrelated product action is claimed. `composer-model-saving.png`, `plugins-python-example-action.png` |
| Electron chat-session quality parity | **partial**; populated combined layout is verified, remaining capabilities are listed below. `integration-1tiles-dark.png`, `integration-2tiles-glass.png`, `integration-3tiles-artwork.png` |

## Visual review and remaining work

Opened final PNGs for every request area: brand/backgrounds/clock; effort, model,
failed send and activity popover; editor preview, caret, long scroll and narrow
states; transcript fade, tool scrolling and thinking; GenUI error/recovery and
Python icon/JSON/appearance surfaces; populated one/two/three-tile layouts and
sidebar midpoint on glass, dark and artwork. Geometry assertions, real input,
raw-byte submission and inner-scroll isolation accompany the visual checks.

Rechecked every section of Christopher's full UI design guidance against the
scoped result. The applicable review covered one coherent icon family, opaque
readable foregrounds, tonal surfaces, semantic separators, text gutters and
alignment, unclipped controls, bounded scroll content, purposeful ease-out
motion and reduced-motion handling, truthful waiting/error states, and actual
interactive controls. Marketing-layout/font/CTA prescriptions that do not apply
to a native editor were not used as reasons to redesign unrelated surfaces.
The requested white mark plate and full-width separator follow Christopher's
explicit choices. No decorative glow/shadow, new stock icon pack, entrance-gated
content or whole-window dimming was added. The added gap and matching tool fade
address the visual mismatches found during review. Existing lane limitations
below remain limitations.

- Full Electron parity remains open: math, richer media/authenticated media,
  resizable wide tables, ANSI output, very-large-message folding and structured
  error recovery cards. Live Preview remains a deliberate subset of full
  Obsidian/CommonMark parsing.
- Original wiggle reproduction, physical IME/touchpad/drag-autoscroll checks,
  Unicode bidi visual arrow behavior, and complex emoji table alignment remain
  unverified or incomplete as detailed in the editor report.
- Multiple distinct unstaged attachment sets during one outage are not yet
  isolated per outbox entry. Real gateway outage/restart during an unstaged
  upload and raw-byte persistence across process restart were not rendered.
- Python session-row trees are not integrated. The Python appearance example
  has its own namespace and does not replace compiled sidebar decoration.
  Workers isolate failures, not untrusted code privileges. New `Json` nodes
  require the combined desktop update; older hosts reject that new kind.
- Exact historical thought duration requires gateway-supplied timing. No
  historical duration is invented when it is absent.
- No Windows build/live-device run, installed gateway/client activation,
  production provider benchmark, GPU frame-time measurement or independent
  final reviewer approval is claimed. Full-shell is compilation checked; the
  rendered matrix covers the normal release shell.
- The eight pre-existing supplemental boundary-baseline findings remain open.
