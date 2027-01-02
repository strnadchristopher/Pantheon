# The build-machine half of `lane`. Never run by hand: `lane` pipes it to `bash -s` on the
# chosen host (so the host's login shell, fish on Archie, never parses a command).
#   args: <lane> <mvp> <profile> __prepare [prune] | <step> [<step> ...]
#   step: "check" | "test [filter ...]" | "build" | "fullshell" | "pytest <paths>"
#         | "accept [PARITY_*=v ...]" | "perf [PARITY_*=v ...]"
#   any cargo step also takes --features=NAME
#
# The whole script is read before any of it runs (`main` below), so editing it never breaks a run in flight.
main() {
set -uo pipefail
lane="$1"; mvp="$2"; profile="$3"; shift 3
source "$HOME/.cargo/env" 2>/dev/null || true
base="$HOME/.cache/gpui-mvp"
lanes="$base/lanes"
dir="$lanes/$lane"
# Every lane compiles at this one path (bound over it in a mount namespace), so a target dir
# cloned from another lane is still valid for cargo: fingerprints and dep-info hold absolute paths.
build="$base/build"
# This build joins the group that gives way to the person at this machine (gateway/fleet/room.py).
command -v busctl >/dev/null && busctl --user --quiet call org.freedesktop.systemd1 /org/freedesktop/systemd1 \
  org.freedesktop.systemd1.Manager StartTransientUnit 'ssa(sv)a(sa(sv))' "pantheon-lane-$$.scope" fail \
  2 PIDs au 1 $$ Slice s pantheon-jobs.slice 0 >/dev/null 2>&1 || true
manifest="apps/desktop-gpui/Cargo.toml"

clone() { # copy-on-write where the filesystem has it (btrfs, APFS), a plain copy elsewhere
  cp -a --reflink=auto "$1" "$2" 2>/dev/null || cp -ac "$1" "$2" 2>/dev/null || cp -a "$1" "$2"
}

if [ "${1:-}" = __prepare ]; then
  mkdir -p "$lanes" "$build"
  # A lane nobody has run for three days is a finished branch: its disk goes back, except the
  # newest warm one, which seeds the next worktree.
  if [ "${2:-}" = prune ]; then
    keep="$(ls -t "$lanes"/*/.warm 2>/dev/null | head -1)"; keep="${keep%/.warm}"
    find "$lanes" -mindepth 1 -maxdepth 1 -type d -mtime +3 ! -path "$keep" ! -path "$dir" -exec rm -rf {} + 2>/dev/null
  fi
  if [ -d "$dir/src" ]; then touch "$dir"; exit 0; fi
  seed="$(ls -t "$lanes"/*/.warm 2>/dev/null | head -1)"
  if [ -n "$seed" ]; then
    seed="${seed%/.warm}"
    # Shared lock: never clone a target dir while its lane is compiling into it.
    if flock -s -w 120 "$seed/.lock" true 2>/dev/null; then
      exec 8<"$seed/.lock"; flock -s 8
      clone "$seed" "$dir.new.$$" && mv "$dir.new.$$" "$dir" && rm -f "$dir/.warm"
      flock -u 8
      [ -d "$dir/src" ] && { echo "lane: warm start from $(basename "$seed")" >&2; exit 0; }
      rm -rf "$dir.new.$$"
    fi
  fi
  mkdir -p "$dir/src" "$dir/target"
  : >"$dir/.lock"
  echo "lane: cold start (no finished lane on this machine yet)" >&2
  exit 0
fi

: >>"$dir/.lock"
exec 9<"$dir/.lock"
if command -v flock >/dev/null 2>&1; then flock 9; else lockf -s 9; fi  # macOS has lockf only

in_build() { # run a command with this lane mounted at the shared build path
  if command -v bwrap >/dev/null 2>&1; then
    bwrap --dev-bind / / --bind "$dir" "$build" --chdir "$build/src" --die-with-parent \
      --setenv CARGO_TARGET_DIR "$build/target" "$@"
  else
    # No mount namespaces (macOS): the lane keeps its own paths, so it warms only from itself.
    (cd "$dir/src" && CARGO_TARGET_DIR="$dir/target" "$@")
  fi
}
warm() { touch "$dir/.warm"; }
# The lane's build: the app's own code unoptimized, so an edit rebuilds in seconds; what it depends
# on optimized once, so the UI journeys drive it at close to release speed.
quick=(--config 'profile.dev.package."*".opt-level=3')
# macOS aborts a process that asks for the keyboard layout from two threads, as parallel GPUI tests do.
# One at a time, the two editor tests that need the main thread fail by name and the rest still run.
[ "$(uname -s)" != Darwin ] || export RUST_TEST_THREADS=1
# The binary a journey drives is the optimized one (journeys are timed against it; an unoptimized
# app loses the text a journey types). Only its rebuild is made incremental, so an edit costs
# seconds, not a full optimized compile of the app.
driven=(--release --config 'profile.release.incremental=true'
  --config 'profile.release.package.hermes-desktop-gpui.codegen-units=256')

accept() { # $1 = accept|perf, rest = PARITY_*=value
  local cmd="$1"; shift
  local bin flags=() kv
  bin="$dir/target/release/hermes-desktop-gpui"
  if [ "$profile" = release ]; then flags=(--release); else flags=("${driven[@]}"); fi
  # Published builds leave the element picker out, so its own journey asks for it.
  case " $* " in *" PARITY_CLICK_TO_SOURCE="*) features=(--features click-to-source) ;; esac
  [ "$cmd" = perf ] && { flags=(--release); bin="$dir/target/release/hermes-desktop-gpui"; }
  in_build cargo build "${flags[@]}" ${features[@]+"${features[@]}"} --manifest-path "$manifest" 2>&1 | grep -E '^(error|warning: unused)|^\s+--> |Finished' | tail -40
  [ "${PIPESTATUS[0]}" = 0 ] || return 1
  warm
  (
    set -e; umask 077
    for kv in "$@"; do case "$kv" in PARITY_*=*) export "$kv" ;; esac; done
    src="$dir/src"
    r="$HOME/.cache/pantheon-gpui-polish.yFHdsiz8"
    runner="$r/gamescope-shell-runner.py"
    if [ ! -f "$runner" ]; then
      echo "lane accept: this machine has no headless Gamescope runner ($r). Run it on archie: LANE_HOST=archie lane accept" >&2
      exit 2
    fi
    if [ "$cmd" = perf ]; then
      runner="$base/perf-runner.py"
      sed "s/import_module('shell_acceptance')/import_module('perf_bench')/" "$r/gamescope-shell-runner.py" > "$runner"
      export PARITY_LONG=1 PANTHEON_FRAME_LOG=1
    fi
    # The cached runner predates the parity fixtures moving into this app.
    lane_runner="$base/runner-$lane-$cmd.py"
    sed -e "s|tools/gpui-parity/fixtures/|apps/desktop-gpui/tests/fixtures/parity/|" \
      -e "s|^def capture|sys.path.insert(0, '$r')\ndef capture|" "$runner" > "$lane_runner"
    runner="$lane_runner"
    tools=("$r"/tools.*/xwininfo); export PATH="${tools[0]%/*}:$PATH"
    out=$(mktemp -d "$base/accept-$lane.XXXXXX")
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
    # Xwayland 26.1 never reports Shift or Control as held for the driver's keys, so capitals and
    # shortcuts fail. A machine with it keeps an unpacked 24.1 package here.
    xwayland="$HOME/.cache/pantheon-gamescope-pre1226/xw/usr/bin/Xwayland"
    [ ! -x "$xwayland" ] || export WLR_XWAYLAND="$xwayland"
    # Save as… writes under the run's own home: no system dialog can answer here.
    export PARITY_SAVE_DIR="${PARITY_SAVE_DIR:-saved}"
    export XDG_RUNTIME_DIR="$out/runtime" HOME="$out/home" XDG_CONFIG_HOME="$out/config" \
      XDG_CACHE_HOME="$out/cache" XDG_DATA_HOME="$out/data" XDG_STATE_HOME="$out/state" \
      TMPDIR="$out/tmp" PYTHONDONTWRITEBYTECODE=1 MVP="$mvp"
    echo "Acceptance artifacts: $(uname -n):$out"
    # Older cached Gamescope helpers predate the GPUI-owned parity fixtures.
    # Adapt the disposable copy only; parallel worktrees share the original.
    sed "s|PARITY_CONTENT=str(root / '[^']*')|PARITY_CONTENT=str(root / 'apps/desktop-gpui/tests/fixtures/parity/content.json')|" \
      "$runner" > "$out/runner.py"
    export PYTHONPATH="$r${PYTHONPATH:+:$PYTHONPATH}"
    runner="$out/runner.py"
    rc=0
    # Optional high-refresh perf run: lane perf PARITY_REFRESH=144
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
      echo "lane: the journey stopped before its end (no 'acceptance passed' line): the traceback above names the step. Log: $out/runner.log" >&2
      rc=1
    fi
    exit "$rc"
  )
}

step() {
  local cmd="$1" label="$1${2:+ ${*:2}}"; shift
  local t0=${EPOCHREALTIME:-$(date +%s)} rc=0 features=() words=() word
  for word in "$@"; do
    case "$word" in --features=*) features=(--features "${word#*=}") ;; *) words+=("$word") ;; esac
  done
  set -- ${words[@]+"${words[@]}"}
  case "$cmd" in
    check)
      in_build cargo check "${quick[@]}" ${features[@]+"${features[@]}"} --manifest-path "$manifest" --all-targets 2>&1 | grep -E '^(error|warning)|^\s+--> |Finished' | tail -60
      rc="${PIPESTATUS[0]}" ;;
    test)
      # remote_gateway integration tests need a provisioned Hermes runtime; they run in integration only.
      in_build cargo test "${quick[@]}" ${features[@]+"${features[@]}"} --manifest-path "$manifest" --lib --bins -- "$@" 2>&1 | grep -E '^error|^test result|^failures:|^---- |panicked|FAILED' | tail -60
      rc="${PIPESTATUS[0]}" ;;
    build)
      in_build cargo build --release ${features[@]+"${features[@]}"} --manifest-path "$manifest" 2>&1 | tail -5
      rc="${PIPESTATUS[0]}" ;;
    fullshell)
      in_build cargo check "${quick[@]}" --manifest-path "$manifest" --features full-shell 2>&1 | grep -E '^error|Finished' | tail -20
      rc="${PIPESTATUS[0]}" ;;
    accept|perf)
      accept "$cmd" "$@" || rc=$? ;;
    pytest)
      # The repo runner provisions its own isolated test env (cached on the host after the first run).
      (cd "$dir/src" && PANTHEON_TESTS_HERE=1 scripts/run_tests.sh "$@") 2>&1 | tail -40
      rc="${PIPESTATUS[0]}" ;;
    *) echo "lane: unknown step '$cmd'" >&2; rc=2 ;;
  esac
  [ "$rc" = 0 ] && case "$cmd" in check|test|build|fullshell) warm ;; esac
  awk -v c="$label" -v s="$t0" -v e="${EPOCHREALTIME:-$(date +%s)}" -v rc="$rc" 'BEGIN{printf "lane: step %s %s in %.1fs\n", c, (rc==0?"ok":"FAILED"), e-s}' >&2
  return "$rc"
}

for spec in "$@"; do
  # shellcheck disable=SC2086  # a step is a comma-separated word list by construction
  step ${spec//,/ } || exit $?
done
}
main "$@"; exit
