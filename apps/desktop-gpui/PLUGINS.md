# Native desktop plugins

GPUI hosts compiled Rust plugins. It does not load a plugin's JavaScript, React,
HTML, or a web view. The Python half continues to run unchanged on the gateway.
A plugin is an ordinary crate in `plugins/<id>/`; `plugins/api` is its only host
API dependency. `src/native_plugins.rs` contains the static registry.

The renderer maps native contribution trees to GPUI elements, editors, focus
handles, scroll containers, images and canvas paths. This makes the same tree
inspectable in headless library tests without initializing a window or GPU.
The initial ports are `hermes-genui`, `quota`, `hermes-memory-ui` and
`better-session-appearance`.

## Build and activation

`native-plugins` includes the four independent features:

| Feature | Crate | Contributions |
| --- | --- | --- |
| `plugin-genui` | `hermes-native-genui` | `blocks` directive, Today page, board pane, command |
| `plugin-quota` | `hermes-native-quota` | Page, right pane, command, settings, status |
| `plugin-memory` | `hermes-native-memory` | Memory page, command |
| `plugin-session-appearance` | `hermes-native-session-appearance` | Session row controls, settings |

The default desktop build includes all four. A minimal build can select
`--no-default-features --features desktop,plugin-genui`. An uncompiled port
never registers contributions. `plugin-parity` adds two **fixture-only** probes
for the parity driver; it is not included by default.

The host reads `plugins.manage {action:"list"}` when its owning connection is
bound and when the inventory is refreshed. It accepts the current
`status:"enabled"` wire field and the older boolean `enabled` field. A row joins
a compiled port the way Electron pairs desktop halves (`agentPackageName`): a
nested `category/name` key stays unique; otherwise the row's install folder
(which need not match its manifest name), then its manifest name and key. Only
compiled port ids can be claimed, the first row to claim one owns it, and the
Settings toggle sends that row's own key. Missing
backend packages do not activate GenUI or quota. A disabled inventory row
removes its UI contributions, closes its surfaces and refuses further requests.
Settings also exposes compiled-port enable controls. Backend-backed controls use
`plugins.manage {action:"toggle",key,enable}` and re-read the inventory after
acknowledgement.

Desktop-only Memory UI and Session Appearance can have no agent inventory row.
They can be explicitly enabled in Settings using native profile-scoped storage.
If an inventory row exists, it always overrides that local preference, including
an explicit disabled state. Compiling a desktop-only port does not silently
enable it.

## API

`Plugin` exposes metadata and three lifecycle methods:

- `id`, `name`, `contributions`: stable identity and static contribution points.
  `Contribution::new(local_id, title, Area::...)` names a directive, page, pane,
  command, settings section, status item or session row slot. The host attributes
  every surface, action and state entry to the plugin id. A command can call
  `.opens(surface, pane, recent_resource)` to declare navigation without adding
  plugin-specific routing to the shell. A pane can use
  `.docked(preference_key, default)` to opt into a persisted automatic dock.
- `load(&View, &ScopedRpc) -> Result<Vec<Effect>, String>` requests initial data.
- `render(&View) -> Node` returns native presentation without I/O. Nodes include
  headings, text, containers, metrics, checks, inputs, swatches, tables, images,
  progress bars and charts. A node can carry a data-only `Action`.
- `act(&View, &Action, &ScopedRpc) -> Result<Vec<Effect>, String>` handles input.
- Optional `poll_interval(&View)` and `poll(&View, &ScopedRpc)` refresh visible
  contributions. Polling accepts request effects only, stops at scope changes,
  and keeps existing data visible while a refresh is pending. GenUI polls the
  board door every five seconds. Quota's persisted interval only re-reads the
  plugin's precomputed cache (`status --json --cached`); `quota refresh`, which
  contacts providers, runs only from the user's Refresh (120 s budget). An
  unreadable cached reply shows a "Quota unavailable" status chip that opens the
  pane with the error and Refresh; it never invents values. A replacement
  board discards stale transient bindings while retaining persisted state.

`View` contains the surface id, resource id, owning session, decoded data,
persisted values and transient values. View state belongs to the plugin host;
there is no process-global active plugin or renderer singleton. A view key
includes plugin, surface, resource and session. Preferences are isolated by
durable local profile home and plugin; session appearance maps are additionally keyed by session.
GenUI state uses its existing gateway board-state store. A gateway instance id
is a restart nonce, so it fences RPC replies but is not a preference-file key.

Effects describe a scoped request, transient update, persistent update,
composer submission, opening a surface or explicitly opening an external link.
The shell performs them. Plugin crates receive no raw `Gateway`, ticket, home,
terminal policy, app context or mutable workspace. Native plugins are trusted
compiled code, **not a sandbox for untrusted Rust crates**. Review dependencies
and code before adding a compiled plugin.

### Scoped typed RPC

Use `rpc.get::<Reply>(relative_path)`, `put::<Reply>(path, body)` or
`post::<Reply>(path, body)`, then `request(slot, typed_request)` to return an
effect. For example:

```rust
#[derive(serde::Deserialize)]
struct Summary { total: u64 }

fn load(&self, _view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
    Ok(vec![request("data", rpc.get::<Summary>("/summary")?)])
}
```

The type validator survives request erasure and validates a response before it
can commit to the view. The handle binds plugin id, connection identity, profile
identity and connection epoch. Disabled plugins, stale epochs and older refresh
revisions cannot commit. The transport's discovered gateway endpoint owns the
profile. A plugin cannot pass its own backend origin or profile selector.

REST is restricted to `/api/plugins/<plugin-id>/<relative-path>`, mirroring
Electron's `pluginWsPath` boundary. Both Rust and the private Python pipe check
namespace traversal, decoded path separators, double encoding, malformed
escapes, fragments and scope query overrides. The pipe independently verifies
its endpoint's profile home, mints that owner's `native-http` ticket and never
hands a ticket to the plugin. Request bodies and replies are bounded.

Quota uses an explicit capability instead of an arbitrary RPC method string:
`rpc.quota::<CliReply>(refresh)`. Only the `quota` id can use it. The pipe emits
exactly `cli.exec` with `--profile <bound profile> quota status --json --cached`
or `--profile <bound profile> quota refresh`. It never accepts arbitrary argv,
shell text or another profile from the plugin. Socket accelerators can be added
to this same namespace boundary later; these ports use the existing polling and
request paths.

Public board images use a separate bounded HTTPS image loader with no gateway
tickets, browser cookies or profile credentials. Fixture mode supplies a local
synthetic image and makes no photo network request.

### Composer effects

A board sends to its owning chat. It cannot silently redirect to a different
open session. A closed owning chat produces a visible error. Normal GenUI
buttons submit short messages; messages over 120 characters and command/file
expansions are placed in the composer. Explicit table selections bypass only
the length convention. Existing drafts are preserved. Forms validate required
fields, keep drafts and store their sent record using the board-state API.

## GenUI source inventory

Exact reference source hashes are recorded in [plugins/REFERENCES.md](plugins/REFERENCES.md).
The public schema is copied into `tests/fixtures/genui/catalog.json` with its
upstream license. Its **39 public block types** are:

`chart`, `kpis`, `timeline`, `images`, `table`, `callout`, `source`, `list`,
`progress`, `streak`, `heatmap`, `flip`, `actions`, `tiles`, `checklist`,
`calendar`, `upnext`, `weather`, `calculator`, `simulate`, `form`, `flow`,
`steps`, `layers`, `row`, `section`, `grid`, `columns`, `tabs`, `include`,
`heading`, `text`, `stat`, `divider`, `badge`, `link`, `button`, `image`, `bar`.

The Today-only types are `briefing`, `tracker`, `prepared`. `include` is normally
expanded by `show_blocks` before storage, including boards from `market_history`;
a residual include opens its stored address through the same board door. There
is no invented `photos` or `market` block type. Photos are `images`/`image`.
Unknown types produce a visible unsupported-block message.

The native directive fetches `/blocks/<id>` and `/blocks/<id>/state`, and writes
`PUT /blocks/<id>/state {state:{...}}`, exactly the Electron storage doors.
The original positional checklist/form state keys remain unchanged on version-1
boards. Version-2 boards use Electron's canonical own-content, UTF-16 FNV-1a slot
keys. `identity-vectors.json` is generated from the reference reader and includes
nested controls. It is checked by native tests.

The calculator evaluates a bounded arithmetic grammar, comparisons, lazy `if`
and financial helpers. It never evaluates a formula as host-language code.
Calculator charts sample those same formulas at the declared x interval, with a
500-point budget. Unknown readings remain unknown rather than becoming zero.

## Port an Electron plugin

1. Read the installed plugin **source** and its backend schema in a read-only
   reference checkout. Enumerate its contribution areas, REST/RPC calls,
   persistence keys, field aliases, default values and composer behavior.
   Do not inspect user histories, boards, secrets or prompt-bearing logs.
2. Copy only required public schemas, synthetic examples and license notices
   into `tests/fixtures/<id>/`. Record the source revision/path in its README.
   Use fixtures for errors, unknown values and interactive states as well as
   the happy path. Do not copy installed user state.
3. Create `plugins/<id>/Cargo.toml` and `src/lib.rs`, depending on
   `hermes-native-plugin` via `../api`. Implement `Plugin` using typed boundary
   models, pure `render`, and effects from `load`/`act`. Use the existing node
   vocabulary before extending the API. No network or filesystem I/O at module
   initialization and no raw gateway access.
4. Add an optional path dependency and `plugin-<id>` feature to the desktop
   manifest. Add its gated static entry to `registry()`. Add a dev dependency
   and `cfg(test)` entry so the required no-default-features library suite
   exercises the port. Regenerate `Cargo.lock` intentionally once.
5. Add headless contract tests in `src/native_plugins_tests.rs`: activate via a
   synthetic inventory; render actual fixture replies; assert meaningful nodes
   and values; activate the returned actions; assert RPC/composer/state effects.
   Cover disabled inventory, an owner/epoch switch, malformed replies, request
   refusal and late replies. Compare shared wire values against the Electron
   reader where compatibility matters.
6. Add synthetic pipe fixtures in `scripts/fixture.py` and a real-control journey
   in `scripts/native_plugin_probe.py` or `parity_driver.py`. Gate all fixture
   data behind explicit fixture mode. Never attach tests to the live gateway.
7. Run the checks below. Run the Electron reference module and GPUI side by side
   on **private** Xvfb/Gamescope displays using the same fixture. Click every
   new control, verify persistence and scope, capture images, inspect them and
   record remaining differences. A tree assertion is not a screenshot pass.
8. Update this document, `PARITY-STATUS.md` and the untracked lane report. Keep
   source attribution, feature flags and the backend's existing package names.
   Porting does not install/enable a Python plugin, modify `~/.hermes`, or make a
   JavaScript plugin loadable in GPUI.

## Verification commands

From the repository root with the lane toolchain on PATH:

```sh
export CARGO_TARGET_DIR="$PWD/.lane/target"
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib
cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml
python -B -m unittest discover -s apps/desktop-gpui/scripts
HERMES_PYTHON="$HOME/.cache/noah-lanes/venv-ci/bin/python" scripts/run_tests.sh apps/desktop-gpui/scripts/test_plugin_routes.py
python scripts/check --base 63c86e4f60
```

Build with `--features plugin-parity` before running the plugin scenes. The
native parity driver now accepts `--scene plugin-block`, `plugin-page` and
`plugin-workspace` and uses compiled probes that still require fixture inventory
activation. Use the existing private display runner in `README.md`; on this
host GPUI's Vulkan renderer needs private Gamescope because Xvfb lacks DRI3.

The isolated reference harness in [reference harness](../../tools/gpui-parity/native-plugin-reference/README.md)
builds the actual Electron modules with a synthetic SDK adapter and captures
all board viewports plus each main surface on a private display.

`scripts/native_plugin_probe.py` captures the four ports against synthetic board,
quota and memory fixtures. `--on-private-gamescope` requires an explicitly
marked private launcher and supports a compositor PNG command. All state,
observations, screenshots and build output belong in a new private output
folder. Preserve failed captures and distinguish implementation coverage from
accepted visual parity.

## Current fidelity limits

All 39 catalog types and three Today types have native producers and fixture
content assertions. Native controls cover action/table sends, checklist state,
forms, tabs, sections, steps, provider queries and session appearance. This is
not a claim that every Electron presentation variant has visual parity.

- Charts implement native line and grouped bar drawings. Other catalog chart
  variants currently use those drawings; hover tooltips and the richer chart
  variants still need native canvas ports.
- Simulations expose time, sampled line charts and formula values through native controls. Animated
  dot piles and playback are not yet ported. Layers use a selectable native
  stack outline instead of Electron's draggable perspective drawing.
- Heatmaps retain the complete matrix values but do not yet shade by value.
  Source icons, decorative motion, KPI sparklines and all block-specific tone
  rules are not reproduced.
- Structured tables preserve filtering, row selection, ten-row pagination,
  sources, bars and global filtered aggregates. Legacy tables provide sorting
  and Best labels. Rich cell tones and all reader coercions are not exhaustive.
- Version-2 control identity has reference-generated compatibility vectors;
  carried identity reconciliation across replacement trees and automatic archive-state
  migration are not implemented. All permissive reader aliases have not been
  exhaustively verified. Existing version-1 positional board state is retained.

These limits are recorded explicitly because a complete block catalog fixture
is broader than the interaction and visual acceptance evidence. Installed
backends, credentials, private boards and external provider services are not
part of the synthetic verification.
