# Native desktop plugins

GPUI hosts compiled Rust plugins and Python agent plugins with a `native_ui` declaration.
Both return the same native node trees. JavaScript, React, HTML and web views are not loaded.
Python UI logic runs beside the agent plugin on the gateway, including for remote clients.
A plugin is an ordinary crate in `plugins/<id>/`; `plugins/api` is its only host
API dependency. `src/native_plugins.rs` contains the static registry.

The renderer maps native contribution trees to GPUI elements, editors, focus
handles, scroll containers, images and canvas paths. This makes the same tree
inspectable in headless library tests without initializing a window or GPU.
The initial ports are `hermes-genui`, `quota`, `hermes-memory-ui` and
`better-session-appearance`.

## Python native UI (no Rust and no desktop rebuild)

An ordinary opt-in agent plugin needs one Python file and a `native_ui` manifest
entry. `plugins.manage` advertises the declarations without importing Python.
The gateway rechecks the owning profile's plugin inventory and enabled state on
every call. The client uses `POST /api/native-plugins/<id>/call`; the transport
constructs that endpoint and its profile, never plugin-supplied URLs or RPC names.
An older gateway omits these declarations, so compiled plugins keep working and
unsupported Python plugins do not register empty surfaces. A missing lifecycle
endpoint produces a clear unavailable message.

Complete minimal `plugin.yaml`:

```yaml
manifest_version: 2
name: counter
version: "1.0.0"
description: A native counter
native_ui:
  version: 1
  entry: __init__.py
  contributions:
    - {id: page, title: Counter, area: Page}
    - {id: open, title: Open Counter, area: Command, open: {surface: page}}
```

Complete `__init__.py`:

```python
from hermes_cli.native_plugin_ui import column, heading, text, button, save, add, template

def register(ctx):
    pass  # Register ordinary agent tools/hooks here, if needed.

def load(view):
    return []

def render(view):
    count = view['local'].get('count', view['saved'].get('count', 0))
    return column('counter', heading('title', 'Counter'),
        text('count', str(count)),
        button('add', 'Add one', 'add', count + 1,
            optimistic={'count': add()}, patches={'count': {'text': template('{count}')}}))

def act(view, action):
    return [save('count', view['local']['count'])]
```

Enable it with the usual `pantheon plugins enable counter`; open **Open Counter**
from the command palette. `plugins/native-ui-example` is the complete Observatory
example: page, pane, settings, status, directive, commands, stateful actions and
optional polling. `plugins/native-session-appearance` ports the compiled
appearance settings' swatches, custom color, glyph choices and reset, using the
same per-session map keys. Its separate preference namespace lets it coexist
with the compiled plugin; it demonstrates the settings surface, and does not
replace the compiled sidebar decoration.

`hermes_cli.native_plugin_ui` supplies typed `View`, `Action`, `Node`, `Effect`,
node builders and local/save/data/open helpers. Raw nodes follow the Rust ABI:
`{key, kind, text, children, action}`. Unit kinds are strings (`Column`, `Text`,
`Heading`, `Button`, `Metric`, etc.); payload kinds use serde's tagged objects
such as `{"Check": true}` or `{"Input":{"value":"","multiline":false}}`.
All existing Rust node kinds are supported. Stable keys preserve editor/focus
identity. Input actions receive the edited text in `action['value']['value']`.

A lifecycle request is `{version:1, operation:load|render|act|poll, view, action}`.
`view` includes surface, resource, owning session, data, saved preferences and
transient local state. `load` / `act` / optional `poll` return effect lists;
`render(view)` returns a tree and performs no network work. The worker applies
local/save/data effects before rendering and returns
`{version:1, tree, data, effects}`. Module globals do not survive calls: keep
state in View. A `data` effect replaces `view.data`; host preferences are written
only after a successful response. `poll_interval: 10` declares a visible-surface
poll. Omitted `poll` falls back to `load`.

Manifest areas are `Page`, `Pane`, `Command`, `Settings`, `Status`, `Directive`
and `SessionRow`, exactly the native ABI. Commands' `open` accepts `surface`,
`pane` and `recent_resource`. Panes' `dock` accepts `preference` and `default`.
The compact shell exposes page/pane navigation through declared commands and
settings sections through Settings as well as commands. Status and transcript
directives use their existing native slots. Session row
presentation retains the current compiled appearance integration.

Effects use a `kind` field: `local` / `save` carry key/value, `send` carries
text/force, `open` carries surface/resource, `external` carries an HTTP(S) URL.
`request` carries slot/verb/path/body. Request routes must appear exactly in
`native_ui.routes: [{verb: GET, path: /summary}]`; the host only constructs a
request in that plugin's own backend namespace. Use a `refresh` slot to reload
the native tree after a backend write. A Python plugin cannot claim a compiled
plugin's identity or choose another plugin, profile, connection, CLI argv or
RPC method through the UI protocol.

Button helpers can declare optimistic local values and patches to node text or
kind. `add()` resolves against current local state, including pending clicks;
`template("{count}")` keeps labels in step, and check helpers resolve toggles
against the latest state. The host applies them in the same frame, keeps the tree visible while
loading, and restores transient state on failure with a Retry control. The
subsequent Python reply supplies authoritative presentation and preference
changes. Keep actions idempotent when retrying external side effects. Surface,
resource, session, profile and connection revision fences reject late replies.

Each call runs in a disposable Python process with a 3-second gateway deadline
and an 8-second client budget. Crashes, imports, exceptions and stuck callbacks
are confined to that call; another plugin uses its own process. The worker binds
the owning profile before importing plugin code and inherits only runtime
platform variables, not the launch profile's environment credentials or gateway
tokens. This is fault isolation for trusted, enabled plugins, not a Python
sandbox. Input/output are bounded to 512 KiB, trees to 512 nodes/32 levels and
effects to 64 per reply. Static metadata is interned under a bounded 128-descriptor
lifetime budget to satisfy the compiled API's static callback contract; no
profile state is interned. Native preference files remain profile/plugin scoped.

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
upstream license. Its **40 public block types** are:

`chart`, `kpis`, `timeline`, `images`, `table`, `callout`, `source`, `list`,
`progress`, `streak`, `heatmap`, `flip`, `actions`, `tiles`, `checklist`,
`calendar`, `upnext`, `weather`, `calculator`, `simulate`, `form`, `app`, `flow`,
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
The `app` block (Pantheon fork) uses the same grammar for its results, notes,
`{formula}` text holes and button `set` changes. The reader's numbers are saved
under the block's own-content slot (`<slot>~app`); controls draw as `Control`
nodes and results as `Readout` nodes that tick to new values. Charts keep their
hover and pinned mark in GPUI element state; a mark is never written to the board.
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

The isolated reference harness that built the actual Electron modules with a
synthetic SDK adapter (and captured all board viewports plus each main surface
on a private display) has been removed from this repository; recover it from
git history if a side-by-side reference capture is needed again.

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

### Native icon and JSON presentation

`Node.icon` is an optional Pantheon name such as `check`, `eye`, or `chevron-down`.
The desktop resolves it through its embedded set; plugins never supply SVG paths.
Omitting it preserves older protocol-v1 trees. Unknown names leave the text visible.
Python helpers accept `node(..., icon="eye")` and `button(..., icon="check")`.
Persisted session appearance names retain their aliases in the same set.

Use `json_view("record-data", {"checks": 3})` from `hermes_cli.native_plugin_ui`
for structured data (`Kind::Json` in Rust, with JSON encoded in `Node.text`).
It shares the transcript inspector: typed fields, nested disclosure, Raw/Structured,
bounded previews, complete Copy, and a scroll viewport that consumes wheel events
at both ends. The ordinary text/tree budgets still apply. Older desktop hosts
predating this addition need upgrading before consuming `Json` nodes.
