# Shared bundle builds

:::note Desktop packaging is not here
Pantheon builds no Electron desktop and carries none of upstream's desktop packaging or release controller. Its native desktop (`apps/desktop-gpui`) and backend runtime ship only through `.github/workflows/fork-release.yml`; see [`scripts/desktop-fork/README.md`](https://github.com/strnadchristopher/Pantheon/blob/main/scripts/desktop-fork/README.md). This page covers the shared builders that remain: TUI, dashboard, agent payload, PM Bundle, Docker, Nix and Termux. Any desktop distribution named below is upstream's.
:::

Hermes separates dependency preparation, product builds, and distribution
packaging. The compiler and agent-assembly interfaces live in
[`scripts/build/README.md`](https://github.com/NousResearch/hermes-agent/blob/main/scripts/build/README.md). These are current
interfaces, not proof that every distribution passed native acceptance.

## Providers, products, and distributions

| Layer | Responsibility | Implementation |
|---|---|---|
| Dependency providers | Prepare tools, Python environments, JavaScript dependencies, and native bindings | PM (`pm.build_environment`), `scripts/build/node-deps.mjs`, Nix, and Termux |
| Product builders | Compile icons/TUI/web or assemble a runnable agent from prepared inputs | `scripts/generate_icons.py` and `scripts/build/` |
| Distribution adapters | Select products and package them for their target | `scripts/bundles/`, `Dockerfile`, `nix/`, and `scripts/termux/` |

Providers retain their package managers and locks. Product builders do not
install missing dependencies or download inputs. The Node dependency provider
uses one locked workspace union. Nix supplies its own Node and Python inputs.
Termux supplies bionic tools and wheels. Shared recipes do not imply identical
bytes, dependency selections, or Python environments across targets.

| Product | Implementation | Inputs |
|---|---|---|
| Icons | `scripts/generate_icons.py` | Artwork and a Python with the runtime dependencies |
| TUI | `scripts/build/tui.mjs` | Prepared TUI workspace |
| Dashboard | `scripts/build/web.mjs` | Prepared web workspace and generated icons |
| Runnable agent | `scripts/build/agent.py` | Code, interpreter, dependencies, independent PM runtime, resources, and selected frontends |

## Build and packaging entrypoints

Source updates and source UI launches use the same dependency provider and
product builders. `hermes_cli/source_build.py` selects the workspace union,
prepares it once, then invokes the shared recipes. An update builds TUI and
web. It builds no desktop app from the checkout; the GPUI client installs from
fork releases.

The current-checkout retry, pulled-checkout, and ZIP update paths all use
`update_cmd_maint._prepare_updated_checkout`: one PM dependency sync, then a
fresh process on the selected interpreter for the frontend builds. Build
failure aborts completion; an existing stale product is not a successful
update. There is no updater-specific pnpm store, fallback install, extra
refresh, or memory-provider reinstall. PM owns the complete Python union.

Stage a native agent with both frontend products:

```sh
python -m scripts.bundles.stage --out /work/agent-payload --ref HEAD
```

This command prepares and builds the TUI and dashboard products if none are
supplied. It also accepts `--tui` and `--web` together as prepared product
roots. It rejects a selection with only one of those arguments. The standalone products have
explicit input/output contracts in the builder README.

`--ref` selects the agent source snapshot. Automatic frontend compilation uses
a temporary snapshot of that same revision. Explicit frontend products must
come from the selected revision.

`pantheon pm bundle --out /work/agent-payload --ref HEAD` stages native tools,
the application environment, and the agent. That PM command does not build
frontends; `scripts.bundles.stage` is the driver that includes them. Neither
command creates an installer.

### Split PM Bundle preparation and assembly

PM Bundle prepares an isolated tool bootstrap and native inputs, without
installing frontend workspaces, icons or packagers:

```sh
python -S -B scripts/bundles/native_build.py --source "$PWD" \
  --work "$PWD/.build/payload-job" --cache "$PWD/.cache/payload-inputs" \
  --out "$PWD/build/agent-payload" --ref HEAD --prepare-only
python -S -B scripts/bundles/native_build.py \
  --prepared "$PWD/build/agent-payload.prepared.json"
```

Use a clean checkout at the selected revision. `--ref` defaults to `HEAD`;
`--commit` accepts an exact full SHA instead. Work, cache and output must be
separate; preparation claims a previously absent work directory. Without
`--prepare-only`, the driver also assembles. `--prepared` takes no new selection
or path arguments and validates the native receipt before assembly; it never
bootstraps or repairs dependencies. The receipt and lock are output siblings
(`agent-payload.prepared.json`, `agent-payload.prepare.lock`), not shipped files.
Assembly deliberately supplies no frontend products, as with `pantheon pm bundle`.

Native wheel caches use compact 128-bit partitions under `python/runtime`, keyed
by the target and observed compiler/SDK inputs. Missing identities still get a
fresh partition. uv builds source distributions inside this cache, so partition
names must leave room for nested compiler outputs below Windows `MAX_PATH`.
Keep a custom `--cache` root short as well; enabling OS long paths does not make
every native compiler long-path aware.

The `payload-test` producer on the existing cache action selects only `tools`,
`python/runtime` and `native`. It excludes source `node_modules`, pnpm stores,
icon environments and packagers. PM's managed tool bootstrap still includes Node
and npm, but does not install frontend workspace dependencies. Native
compiler identity and Windows ARM64 prerequisites use the shared owner once. Cache hits always undergo provider
admission; native SDK/compiler prerequisites still belong to the host. PR jobs
only restore; saves require successful preparation on the default-branch trusted
lane with no alternate source ref. No signing or publication is added.

For Termux, tools and the wheelhouse are prerequisites:

```sh
python scripts/termux/build.py --repo /work/source --payload /work/termux-payload \
  --out /work/packages --tag vX.Y.Z
```

The Termux driver accepts exactly one of `--tag` or `--commit`. It prepares
the TUI workspace, calls the shared TUI builder, and passes that product to
`build_deb.sh`. It does not add the dashboard or replace bionic preparation.

The CLI contracts are in `scripts/bundles/stage.py`,
`scripts/bundles/native_build.py`, `pm/cli.py`, and `scripts/termux/build.py`.

## Shared agent and launcher contract

`AgentInputs` supplies explicit paths and a placement mode:

- `contained` keeps runtime inputs inside the native payload.
- `fixed` retains the Docker or Termux installation prefix.
- `references` keeps installed code and dependencies in separate Nix store paths.

The assembler derives console commands from `[project.scripts]`. It copies
source-layout resources and selected frontends, or links explicit reference
inputs. It writes the completion manifest after structural assembly. Nix also
receives a command/environment map for its native wrappers.

The launcher implementation lives in `scripts/build/launchers.py`.
`launcher_wrapper.py` and `mint_launchers.py` live in that same directory.
`scripts/bundles/payload.py` owns git snapshots, PM tool facts, PM runtime
sealing, and portable link handling. It no longer owns frontend placement or
launcher generation.

Windows launcher minting runs the payload interpreter. POSIX launchers use
explicit interpreter, source, and dependency paths. Structural assembly does
not replace target-native launch tests. A manifest alone does not prove that
a relocated or signed artifact runs.

## Independent PM runtime

PM dependencies come from `pm/pyproject.toml` and `pm/uv.lock`, not the
application dependency graph. The application environment and `pm-runtime`
are separate inputs to agent assembly.

Native and Docker preparation use `pm.runtime_stage.stage_runtime`. Termux
uses that function with its offline wheelhouse. Nix uses the independent
`nix/pm-runtime.nix` derivation. Native sealing records the payload interpreter
and PM-only site directory in `pm-runtime.json`.

Resident PM workers run the declared interpreter with `-I -S -B`. They add
only the declared PM dependency directory before the worker script. They do
not borrow application dependencies or add PM packages to the caller's
interpreter. Docker and Nix stamps point to their declared PM runtime.
These contracts live in `pm/runtime.py:55–88,171–182` and
`scripts/bundles/payload.py:58–90`.

Ordinary native staging does not scan user plugin trees. It runs provisioning
in a child with temporary home and PM roots plus an explicit persistent build
cache. Windows ARM64 prerequisite preparation runs before HOME isolation and
uses the same provider as source setup and CI. Live PM retains plugin
admission, generation selection, and transaction state. Both paths use
`pm.environment.PythonEnvironment` for explicit uv environment construction.

## Distribution boundaries and output paths

| Distribution | Selected products | Current output layout |
|---|---|---|
| Native agent payload | TUI, web, agent | `--out` of `scripts.bundles.stage`, `scripts/bundles/native_build.py` or `pantheon pm bundle` (the latter two without frontends) |
| Docker | Icons, TUI, web, agent | Agent at `/opt/hermes`, dependencies at `.venv`, PM at `pm-runtime`, generated commands at `libexec` |
| Nix TUI | TUI | `$out/lib/hermes-tui/{dist/entry.js,package.json}` |
| Nix web | Web | `$out/index.html` and assets |
| Nix agent | Agent with TUI/web references | `$out/bin`, `$out/share/hermes-agent`, `$out/ui-tui`, `manifest.json`, and `command-map.json` |
| Termux | TUI and agent | `OUT/hermes-agent_<version>_aarch64.deb`, installed at `$PREFIX/lib/hermes-agent/` |

Native payloads contain `hermes-agent`, `tools`, `venv`, `pm-runtime`, `bin`,
`uv-cache`, and their manifests/facts. Copied frontend assets live at
`hermes-agent/hermes_cli/tui_dist/` and `hermes-agent/hermes_cli/web_dist/`;
upstream's desktop bundles also carry the Webapp at `hermes-agent/apps/desktop/dist-webapp/`,
which `pantheon webapp` serves as shipped and never rebuilds.
The TUI asset directory contains `entry.js` and module-mode package metadata.
The `tools` store ships a user install's pinned PM tools, except Chromium:
native payloads leave Chromium out so the browser tool installs it into the
writable store on first use, which trims each payload by ~200 MiB per
architecture.

Docker keeps its existing TUI product at `/opt/hermes/ui-tui` and web output
at `/opt/hermes/hermes_cli/web_dist`. The assembler also plants its shared TUI
asset layout beneath `hermes_cli/tui_dist`. Venv command symlinks preserve the
paths used by s6 and the privilege-drop shim.

The Docker frontend stage owns pnpm workspace dependencies and compilation. The
runtime stage copies only the frontend products and the locked TypeScript package for
runtime linting. Node/npm and Photon's separately installed sidecar dependencies
remain runtime inputs. Python dependency preparation precedes the application
source copy. Actual cache-hit and layer-size claims require build evidence.

Nix retains `fetchPnpmDeps`, uv2nix, platform overrides, and store references.
Its builders run during derivation builds, not evaluation. Per-product source
filters keep frontend, Python, and resource inputs separate. Nix wrappers
consume the assembler's command map and retain their PATH and extra-Python
collision policies.

**Nix wheel policy:** `nix/python.nix:128–135` sets `HERMES_NIX_BUILD=1` only
for the Hermes derivation. `setup.py:34–72` rejects general Hermes wheel/sdist
builds. The shared assembler uses the installed Nix code without another copy.
Other providers use source-layout code and metadata, not a public Hermes wheel.

Termux retains bionic wheel compilation, offline installation, native library
paths, and its fixed prefix. Its installed root contains `app`, `tools`,
`runtime-libs`, `venv`, `pm-runtime`, `bin`, and manifests/facts. APT maintainer
hooks manage the declared CLI symlinks under `$PREFIX/bin` and refuse foreign
conflicts. They do not compile dependencies during installation.

`stage_apt_repo.py` owns repository metadata and signatures. Stable and canary
suites are `hermes-stable` and `hermes-canary`. Package files publish before
signed metadata. Upstream's stable release admission coordinates acceptance
and publication across its distributions; Pantheon carries no such controller.

## Cache ownership

PM binary download archives and the native uv wheel cache have different
consumers. They are not interchangeable cleanup targets.

- PM retains completed downloads until package verification and publication.
  Successful installs remove their exact fetch archives. Failures retain
  downloads for retry. Cleanup leaves unrelated partials alone.
- Native staging prunes obsolete entries only in its build-owned tool store.
  It does not prune the user's machine-wide store.
- Native staging retains `uv-cache/` for offline mutable-environment rebuilds.
  It copies extracted wheels, built wheel ZIPs and index/revision metadata, but
  excludes cached sdist `src/` trees (including Rust `target/` outputs) before
  copying. On macOS and Linux, uv's wheel entries stay relative symlinks into
  `archive-v0/`, so each unpacked wheel ships once; on Windows uv writes
  pointer files instead. Off Windows, each `archive-v0/` file the payload venv
  holds byte for byte is then replaced by a relative link to the venv copy,
  which shrinks the payload. The first-use seed copies those links'
  bytes into the machine cache. The provider cache is unchanged; native
  signing reaches the extracted binaries without scanning build-only artifacts.
- PM-runtime and application builds share the provider's persistent uv cache.
  CI restores/saves that cache, not the temporary build HOME. Failed builds
  retain completed wheels. General PM staging uses its v2 cache namespace.
  Plain `uv cache prune` removes dangling entries without discarding offline
  wheel inputs. It does not remove all historical versions or enforce a size cap.
- Source builds render icons on their runtime interpreter. Product staging
  (`scripts.bundles.stage`), which has none, prepares the locked runtime
  dependencies (without the application) in a temporary directory. That
  environment does not enter the shipped runtime.
- Frontend `node_modules` is a provider input, not a frontend product.
  Docker's runtime TypeScript and Photon selections are separate exceptions.

The native cache behavior is in `scripts/bundles/native.py`.
Removing all caches from a payload can break offline environment reconstruction.

The native payload cache transport (`.github/actions/desktop-build-cache`,
used by PM Bundle's `payload-test` producer) selects PM tool entries, Python
wheel caches, pnpm's content-addressable store and native inputs through
`scripts/ci/desktop_build_cache.py`. It does not select the workdir, virtual
environments, live user home, signing tokens, or products. Native wheel
partitions depend on observed compiler/SDK/OpenSSL identity; incomplete
identity deliberately forgoes warm reuse. This is not a fully pinned host SDK.
Cache keys are lookup hints, not authorization.

## Pinned binary inputs

`python -m scripts.ci.archive_inputs` preserves every HTTPS artifact in
`pm/lock.json`, across all targets, plus the Termux runtime-library and license
pins. `pm/artifact-mirror.json` owns the public mirror location. Object keys
are `upstream/sha256/HASH`, independent of filenames and release tags.

CI requests R2 first. Only 404 permits an upstream download. It verifies the
existing SHA256 before an immutable `If-None-Match: *` upload, then downloads
and verifies the stored object. Corrupt bytes, denied access, and failed
uploads stop the build. Concurrent writers may reuse identical bytes but
cannot replace an existing object.

The all-target workflow (`archive-inputs.yml`) runs on pin changes on main,
manual dispatch, and `workflow_call`. It uses runner Python before the pinned
toolchain is available. Other protected workflows can opt into archival
through `setup-pm`'s `archive-inputs` input. Targeted archival can seed disposable
fetch entries with `--target` and `--store`; Termux also passes `--payload` for
runtime libraries. Cache hits do not skip preservation. Untrusted PR jobs
receive no publication credentials.

Installed PM clients, bootstrap installers, and Nix pin consumers use the
primary URL followed by the public mirror if the download is unavailable.
The pinned hash remains binding; no credentials or uploads are needed by
clients. PM keeps per-source resume state and reports attempted URLs.
For Termux files already removed upstream, the CI publisher can recover the
exact bytes from the community Internet Archive after an upstream 404/410.
It never repins to the latest package.

The archive must have no expiration lifecycle rule. Release pruning does
not cover its prefix. This covers PM binary pins and Termux runtime inputs,
not unpinned apt packages, OCI images, language-package registries, or native
SDK archives independently downloaded by their build tools.

## Verification boundary

The checks below distinguish product tests from distribution acceptance.
Native payloads and Android device execution require their native runners.

Windows x64/ARM64 and macOS x64/ARM64 cold/warm payload acceptance remains
separate from Linux helper tests.

Focused helper tests cannot establish all of these requirements:

- Offline frontend compilation from prepared immutable inputs.
- Standalone TUI interaction and dashboard backend/assets behavior.
- Final launchers on each target.
- PM isolation after native payload relocation.
- Retained-cache offline reconstruction of a mutable application environment.
- Docker non-root CLI/TUI/web/browser behavior and every image layer's contents.
- Actual Nix package execution through reference-based wrappers.
- Fresh network-disabled Termux package installation and Android device behavior.

Use the existing acceptance checks in `tests/install/README.md`,
`tests/docker/`, Nix checks, and `scripts/termux/check_deb.sh` plus
`validate_installed.py`. Container acceptance does not substitute for Android
device acceptance. No build-pass claim follows from this document.
