#!/usr/bin/env bash
# First-time per-user install of the native Pantheon (GPUI) desktop app on Linux x64.
#   stable: curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
#   beta:   curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/install-gpui.sh | bash
# Reads the release feed, verifies the archive's size and SHA-256, unpacks it to
# <root>/releases/<buildId>, points <root>/current at it and registers the launcher.
# Later updates are applied by the app itself with the same layout. No root, no Python needed beyond python3 for JSON.
# When this machine has no Hermes yet, it then runs that release's scripts/install.sh, which installs the
# agent and gateway and asks for a model provider. PANTHEON_APP_ONLY=1 installs just the app.
set -Eeuo pipefail
# publish-release rewrites this default to beta in the copy it publishes on channel-beta.
channel=${PANTHEON_CHANNEL:-stable} # default-channel
case $channel in
  stable) channel_feed=https://github.com/strnadchristopher/Pantheon/releases/latest/download/latest.json ;;
  beta) channel_feed=https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/latest.json ;;
  *) echo "PANTHEON_CHANNEL must be stable or beta" >&2; exit 2 ;;
esac
feed=${PANTHEON_GPUI_FEED:-$channel_feed}
data=${XDG_DATA_HOME:-$HOME/.local/share}
root=${PANTHEON_GPUI_ROOT:-$data/pantheon-gpui}
apps=${PANTHEON_APPLICATIONS_DIR:-$data/applications}
bin_dir=${PANTHEON_BIN_DIR:-$HOME/.local/bin}
[[ $root == /* ]] || { echo "PANTHEON_GPUI_ROOT must be absolute" >&2; exit 2; }
[[ $(uname -sm) == "Linux x86_64" ]] || { echo "Native Pantheon for Linux supports x86_64 only" >&2; exit 1; }
hermes_home=${HERMES_HOME:-$HOME/.hermes}
need_hermes=1
if [[ ${PANTHEON_APP_ONLY:-} == 1 || -x $hermes_home/hermes-agent/.hermes/bin/hermes ]] ||
  command -v hermes >/dev/null || [[ -x $HOME/.local/bin/hermes ]]; then need_hermes=; fi
missing=
for tool in curl tar python3 sha256sum flock ${need_hermes:+git}; do
  command -v "$tool" >/dev/null || missing+=" $tool"
done
if [[ $missing ]]; then
  echo "Pantheon needs these tools first:$missing" >&2
  packages=${missing/ sha256sum/ coreutils}; packages=${packages/ flock/ util-linux}
  if command -v apt-get >/dev/null; then echo "Run: sudo apt-get install -y$packages" >&2
  elif command -v dnf >/dev/null; then echo "Run: sudo dnf install -y$packages" >&2
  elif command -v pacman >/dev/null; then echo "Run: sudo pacman -S --needed${packages/ python3/ python}" >&2
  fi
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
curl -fsSL --proto '=https,http' --max-filesize 65536 -H 'Cache-Control: no-cache' -o "$work/latest.json" "$feed"
# Prints: buildId, archive name, url, sha256, size (one per line), after validating them.
mapfile -t meta < <(python3 -I - "$work/latest.json" <<'PY'
import json, re, sys
m = json.load(open(sys.argv[1], encoding="utf-8-sig"))
build, commit = m["buildId"], m["commit"]
assert re.fullmatch(r"\d{8}\.\d{4}-[0-9a-f]{7,40}", build) and re.fullmatch(r"[0-9a-f]{40}", commit) and commit.startswith(build.split("-")[1]), "bad release identity"
a = m["assets"]["linux-x64-gpui"]
assert a["name"] == f"Hermes-gpui-{build}-linux-x64.tar.gz", "bad archive name"
assert re.fullmatch(r"https://[^\s]+|http://127\.0\.0\.1:\d+/[^\s]*", a["url"]), "bad archive url"
assert re.fullmatch(r"[0-9a-f]{64}", a["sha256"]) and 0 < a["size"] <= 2 << 30, "bad archive digest or size"
print(build, a["name"], a["url"], a["sha256"], a["size"], commit, sep="\n")
PY
) || { echo "Release feed has no valid native Linux archive" >&2; exit 1; }
build=${meta[0]} name=${meta[1]} url=${meta[2]} sha=${meta[3]} size=${meta[4]} commit=${meta[5]}

mkdir -p "$root/releases"
# Keep this inode for the native updater and future installs.
exec 8>>"$root/install.lock"
flock -n -E 75 8 || {
  status=$?
  if [[ $status == 75 ]]; then
    echo "Another Pantheon install or update is running. Try again when it finishes." >&2
  fi
  exit "$status"
}
[[ ! -e $root/current || -L $root/current ]] || { echo "$root/current is not a symlink; refusing to replace it" >&2; exit 1; }
[[ ! -e $root/previous || -L $root/previous ]] || { echo "$root/previous is not a symlink; refusing to replace it" >&2; exit 1; }
if [[ $(readlink "$root/current" 2>/dev/null || true) == "$root/releases/$build" ]]; then
  echo "Pantheon $build is already installed."
else
  echo "Downloading $name"
  # Some connections to GitHub's CDN crawl. Drop a slow one and resume on a new one; give up
  # after three in a row that added nothing.
  have=0 idle=0
  : >"$work/$name"
  while (( have < size )); do
    curl -fL --progress-bar --proto '=https,http' --max-filesize "$size" --connect-timeout 15 \
      --speed-limit 131072 --speed-time 8 -C - -o "$work/$name" "$url" 8>&- || true
    now=$(stat -c %s "$work/$name")
    (( now > have )) && idle=0 || idle=$((idle + 1))
    have=$now
    (( idle < 3 )) || { echo "Download failed or stalled; check the connection and try again" >&2; exit 1; }
  done
  [[ $(stat -c %s "$work/$name") == "$size" ]] || { echo "Archive size mismatch" >&2; exit 1; }
  [[ $(sha256sum "$work/$name" | cut -d' ' -f1) == "$sha" ]] || { echo "Archive SHA-256 mismatch; nothing installed" >&2; exit 1; }
  # Reject absolute/parent paths and link members before anything is unpacked.
  tar -tvzf "$work/$name" | python3 -I -c '
import sys
for line in sys.stdin:
    kind = line[0]
    path = line.split(None, 5)[5].split(" -> ")[0].strip()
    if kind not in "-d" or path.startswith("/") or ".." in path.split("/"):
        sys.exit("Unsafe archive member: " + line.strip())' >&2
  stage="$root/.stage-$$"
  rm -rf -- "$stage"; mkdir "$stage"
  trap 'rm -rf -- "$work" "$stage"' EXIT
  tar -xzf "$work/$name" -C "$stage" --no-same-owner --no-same-permissions
  [[ -x $stage/hermes-desktop-gpui && -s $stage/fork-build.json ]] || { echo "Archive is incomplete" >&2; exit 1; }
  grep -Fq "\"buildId\":\"$build\"" "$stage/fork-build.json" || grep -Eq "\"buildId\": *\"$build\"" "$stage/fork-build.json" || { echo "Archive build identity mismatch" >&2; exit 1; }
  chmod 0755 "$stage/hermes-desktop-gpui"
  [[ ! -e $root/releases/$build ]] || { echo "Release directory $build already exists; remove it and retry" >&2; exit 1; }
  mv -T "$stage" "$root/releases/$build"
  if [[ -L $root/current ]]; then
    ln -s "$(readlink "$root/current")" "$root/.previous-$$"
    mv -Tf "$root/.previous-$$" "$root/previous"
  fi
  ln -s "$root/releases/$build" "$root/.current-$$"
  mv -Tf "$root/.current-$$" "$root/current"
  keep_c=$(readlink "$root/current"); keep_p=$(readlink "$root/previous" 2>/dev/null || true)
  for d in "$root"/releases/*/; do d=${d%/}; [[ $d == "$keep_c" || $d == "$keep_p" ]] || rm -rf -- "$d"; done
  echo "Installed Pantheon $build"
fi

mkdir -p "$apps" "$bin_dir"
ln -sfn "$root/current/hermes-desktop-gpui" "$bin_dir/pantheon-gpui"
cat > "$apps/.ai.nous.hermes.gpui.desktop.$$" <<EOF
[Desktop Entry]
Type=Application
Name=Pantheon
Comment=Pantheon desktop client
Exec=$root/current/hermes-desktop-gpui
Icon=$root/current/ai.nous.hermes.gpui.png
StartupWMClass=ai.nous.hermes.gpui
Categories=Development;
Terminal=false
EOF
mv -f "$apps/.ai.nous.hermes.gpui.desktop.$$" "$apps/ai.nous.hermes.gpui.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" 2>/dev/null || true
echo "Launcher: $apps/ai.nous.hermes.gpui.desktop   Command: $bin_dir/pantheon-gpui"

if [[ $need_hermes ]]; then
  exec 8>&- # the gateway this may start must not hold the app's install lock
  case $channel in stable) branch=main ;; *) branch=beta ;; esac
  echo
  echo "Now installing Hermes, the agent Pantheon runs on (several minutes, about 3 GB)."
  curl -fsSL --proto '=https' -o "$work/install.sh" \
    "https://raw.githubusercontent.com/strnadchristopher/Pantheon/$commit/scripts/install.sh"
  HERMES_REPO_URL=https://github.com/strnadchristopher/Pantheon.git bash "$work/install.sh" --branch "$branch" </dev/null || {
    echo "The app is installed, but Hermes is not. Run this command again to retry." >&2
    exit 1
  }
fi
echo
echo "Open Pantheon from your application menu, or run: $bin_dir/pantheon-gpui"
