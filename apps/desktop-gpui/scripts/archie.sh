#!/usr/bin/env bash
# Usage: apps/desktop-gpui/scripts/archie.sh check|test|build|fullshell|accept [PARITY_*=value ...]
#        apps/desktop-gpui/scripts/archie.sh pytest tests/path/test_x.py [more paths]
# Noah lacks the GUI dev libraries, so this mirrors the current worktree to
# Archie and runs cargo there. Each worktree gets its own source + target dir.
# The remote script goes over stdin to `bash -s`, because Archie's login shell is fish.
set -euo pipefail
here="$(cd "$(dirname "$0")/../../.." && pwd)"
lane="$(basename "$here")"
cmd="${1:-check}"
shift || true
if ! why="$(python3 "$here/apps/desktop-gpui/scripts/host-open" archie)"; then
  echo "archie.sh: not using ${why:-archie: its hours could not be read}" >&2
  exit 2
fi
# One login for all three steps, the same one `lane` uses. A dead connection is dropped after a minute.
ssh_opts=(-o ControlMaster=auto -o "ControlPath=$HOME/.ssh/lane-%C" -o ControlPersist=600
  -o ServerAliveInterval=15 -o ServerAliveCountMax=4 -o ConnectTimeout=10 -o BatchMode=yes)
ssh "${ssh_opts[@]}" archie "mkdir -p .cache/gpui-mvp/$lane"
rsync -a --delete -e "ssh ${ssh_opts[*]}" --exclude target --exclude .git --exclude node_modules --exclude .venv \
  "$here/" "archie:.cache/gpui-mvp/$lane/"

ssh "${ssh_opts[@]}" archie bash -s -- "$lane" "$cmd" "${MVP:-1}" "$@" <<'REMOTE' 2>&1 | grep -v 'gog.bash'
set -uo pipefail
lane="$1"; cmd="$2"; mvp="$3"; shift 3
source "$HOME/.cargo/env" 2>/dev/null || true
src="$HOME/.cache/gpui-mvp/$lane"
export CARGO_TARGET_DIR="$HOME/.cache/gpui-mvp/target-$lane"
manifest="apps/desktop-gpui/Cargo.toml"
cd "$src"
case "$cmd" in
  check)
    cargo check --manifest-path "$manifest" --all-targets 2>&1 | grep -E '^(error|warning)|^\s+--> |Finished' | tail -60
    exit "${PIPESTATUS[0]}" ;;
  test)
    # remote_gateway integration tests need a provisioned Hermes runtime; they run in integration only.
    cargo test --manifest-path "$manifest" --lib --bins 2>&1 | grep -E '^error|^test result|^failures:|^---- |panicked|FAILED' | tail -60
    exit "${PIPESTATUS[0]}" ;;
  build)
    cargo build --release --manifest-path "$manifest" 2>&1 | tail -5
    exit "${PIPESTATUS[0]}" ;;
  fullshell)
    cargo check --manifest-path "$manifest" --features full-shell 2>&1 | grep -E '^error|Finished' | tail -20
    exit "${PIPESTATUS[0]}" ;;
  accept|perf)
    # Same disposable Gamescope session as the cached polish runner, pointed at
    # this lane's source and release build. Run `build` first. `perf` swaps the
    # journey for scripts/perf_bench.py and turns on the long fixture + frame log.
    set -e; umask 077
    # Extra `PARITY_*=value` arguments narrow the journey, e.g.
    # `archie.sh accept PARITY_SESSION_AGENT_TRACKER_ONLY=1`.
    for kv in "$@"; do case "$kv" in PARITY_*=*) export "$kv" ;; esac; done
    r="$HOME/.cache/pantheon-gpui-polish.yFHdsiz8"
    runner="$r/gamescope-shell-runner.py"

    if [ "$cmd" = perf ]; then
      runner="$HOME/.cache/gpui-mvp/perf-runner.py"
      sed "s/import_module('shell_acceptance')/import_module('perf_bench')/" "$r/gamescope-shell-runner.py" > "$runner"
      sed -i "s|^def capture|sys.path.insert(0, '$r')\ndef capture|" "$runner"
      export PARITY_LONG=1 PANTHEON_FRAME_LOG=1
    fi
    # The cached runner predates the parity fixtures moving into this app.
    lane_runner="$HOME/.cache/gpui-mvp/runner-$lane-$cmd.py"
    sed -e "s|tools/gpui-parity/fixtures/|apps/desktop-gpui/tests/fixtures/parity/|" \
      -e "s|^def capture|sys.path.insert(0, '$r')\ndef capture|" "$runner" > "$lane_runner"
    runner="$lane_runner"
    tools=("$r"/tools.*/xwininfo); export PATH="${tools[0]%/*}:$PATH"
    bin="$CARGO_TARGET_DIR/release/hermes-desktop-gpui"
    out=$(mktemp -d "$HOME/.cache/gpui-mvp/accept-$lane.XXXXXX")
    mkdir -m 700 "$out"/{runtime,home,config,cache,data,state,tmp}
    # Links the app opens are recorded, never handed to a real browser.
    mkdir -m 700 "$out/bin"
    printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s/opened-urls"\n' "$out" > "$out/bin/xdg-open"
    chmod 700 "$out/bin/xdg-open"; export PATH="$out/bin:$PATH"
    # The isolated session bus would otherwise activate the host's portal, which GPUI asks first.
    mkdir -p "$out/data/dbus-1/services"
    printf '[D-BUS Service]\nName=org.freedesktop.portal.Desktop\nExec=/bin/false\n' \
      > "$out/data/dbus-1/services/org.freedesktop.portal.Desktop.service"
    unset DISPLAY WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS
    export XDG_RUNTIME_DIR="$out/runtime" HOME="$out/home" XDG_CONFIG_HOME="$out/config" \
      XDG_CACHE_HOME="$out/cache" XDG_DATA_HOME="$out/data" XDG_STATE_HOME="$out/state" \
      TMPDIR="$out/tmp" PYTHONDONTWRITEBYTECODE=1 MVP="$mvp"
    echo "Acceptance artifacts: archie:$out"
    # Older cached Gamescope helpers predate the GPUI-owned parity fixtures.
    # Adapt the disposable copy only; parallel worktrees share the original.
    sed "s|PARITY_CONTENT=str(root / '[^']*')|PARITY_CONTENT=str(root / 'apps/desktop-gpui/tests/fixtures/parity/content.json')|" \
      "$runner" > "$out/runner.py"
    export PYTHONPATH="$r${PYTHONPATH:+:$PYTHONPATH}"
    runner="$out/runner.py"
    rc=0
    # Optional high-refresh perf run: archie.sh perf PARITY_REFRESH=144
    refresh=()
    if [[ $cmd = perf && ${PARITY_REFRESH:-} =~ ^[1-9][0-9]{1,2}$ ]]; then
      refresh=(-r "$PARITY_REFRESH")
    fi
    # private-x: the desktop's own X displays must be out of reach.
    timeout 900s "$src/apps/desktop-gpui/scripts/private-x" -- dbus-run-session -- gamescope --backend headless --expose-wayland "${refresh[@]}" \
      -W 1600 -H 1200 -w 1600 -h 1200 -- /usr/bin/python3 "$runner" \
      "$src" "$bin" "$out" > "$out/runner.log" 2>&1 || rc=$?
    tail -30 "$out/runner.log"
    # Gamescope exits 0 whatever its child did: the journey's own last line is the verdict.
    if [ "$rc" = 0 ] && ! grep -q "acceptance passed" "$out/runner.log"; then
      echo "archie.sh: the journey stopped before its end (no 'acceptance passed' line): the traceback above names the step. Log: $out/runner.log" >&2
      rc=1
    fi
    exit "$rc" ;;
  pytest)
    # The repo runner provisions its own isolated test env (cached on Archie after the first run).
    scripts/run_tests.sh "$@" 2>&1 | tail -40
    exit "${PIPESTATUS[0]}" ;;
  *) echo "unknown command: $cmd" >&2; exit 2 ;;
esac
REMOTE
exit "${PIPESTATUS[0]}"
