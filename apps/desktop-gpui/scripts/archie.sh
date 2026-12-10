#!/usr/bin/env bash
# Usage: apps/desktop-gpui/scripts/archie.sh check|test|build|accept|fullshell
# Noah lacks the GUI dev libraries, so this mirrors the current worktree to
# Archie and runs cargo there. Each worktree gets its own source + target dir.
set -euo pipefail
here="$(cd "$(dirname "$0")/../../.." && pwd)"
lane="$(basename "$here")"
base=".cache/gpui-mvp"
ssh archie "mkdir -p ~/$base/$lane"
rsync -a --delete --exclude target --exclude .git --exclude node_modules --exclude .venv \
  "$here/" "archie:$base/$lane/"
manifest="apps/desktop-gpui/Cargo.toml"
target="\$HOME/$base/target-$lane"
case "${1:-check}" in
  check)     run="cargo check --manifest-path $manifest 2>&1 | grep -E '^(error|warning: unused)|Finished' | tail -40; exit \${PIPESTATUS[0]}" ;;
  test)      run="cargo test --manifest-path $manifest 2>&1 | grep -E '^(error|test result|failures:|---- )|panicked' | tail -60; exit \${PIPESTATUS[0]}" ;;
  build)     run="cargo build --release --manifest-path $manifest 2>&1 | tail -5; exit \${PIPESTATUS[0]}" ;;
  fullshell) run="cargo check --manifest-path $manifest --features full-shell 2>&1 | grep -E '^error|Finished' | tail -20; exit \${PIPESTATUS[0]}" ;;
  accept)
    # Same disposable Gamescope session as the cached polish runner, pointed at this lane's source and build.
    r="\$HOME/.cache/pantheon-gpui-polish.yFHdsiz8"
    run="set -euo pipefail; umask 077
p=(\$r/tools.*/xwininfo); export PATH=\"\${p[0]%/*}:\$PATH\"
unset DISPLAY WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS
out=\$(mktemp -d \$HOME/$base/accept-$lane.XXXXXX); mkdir -m 700 \$out/{runtime,home,config,cache,data,state,tmp}
export XDG_RUNTIME_DIR=\$out/runtime HOME=\$out/home XDG_CONFIG_HOME=\$out/config XDG_CACHE_HOME=\$out/cache XDG_DATA_HOME=\$out/data XDG_STATE_HOME=\$out/state TMPDIR=\$out/tmp PYTHONDONTWRITEBYTECODE=1 MVP=\${MVP:-1}
echo Acceptance artifacts: \$out
rc=0; timeout 150s dbus-run-session -- gamescope --backend headless --expose-wayland -W 1600 -H 1200 -w 1600 -h 1200 -- /usr/bin/python3 \$r/gamescope-shell-runner.py \$PWD $target/release/hermes-desktop-gpui \$out > \$out/runner.log 2>&1 || rc=\$?
tail -30 \$out/runner.log; exit \$rc" ;;
  *) echo "unknown command: $1" >&2; exit 2 ;;
esac
ssh archie "bash -lc 'cd ~/$base/$lane && export CARGO_TARGET_DIR=$target && $run'" 2>&1 | grep -v 'gog.bash'
exit "${PIPESTATUS[0]}"
