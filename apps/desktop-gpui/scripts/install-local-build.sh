#!/usr/bin/env bash
# Install a locally built GPUI binary into the same layout packaging/install-gpui.sh uses:
#   ~/.local/share/pantheon-gpui/{releases/<id>,current,previous}, ~/.local/bin/pantheon-gpui,
#   ~/.local/share/applications/ai.nous.hermes.gpui.desktop
# Usage: install-local-build.sh <binary> <icon.png> <build-id> <commit>
# Rollback: ln -sfn "$(readlink -f ~/.local/share/pantheon-gpui/previous)" ~/.local/share/pantheon-gpui/current
set -euo pipefail
bin=$1; icon=$2; id=$3; commit=$4
root="$HOME/.local/share/pantheon-gpui"
rel="$root/releases/$id"
mkdir -p "$rel" "$HOME/.local/bin" "$HOME/.local/share/applications"
install -m 755 "$bin" "$rel/hermes-desktop-gpui"
install -m 644 "$icon" "$rel/ai.nous.hermes.gpui.png"
printf '{"buildId":"%s","commit":"%s","builtAt":"%s"}\n' "$id" "$commit" "$(date -u +%FT%TZ)" > "$rel/fork-build.json"
cat > "$rel/ai.nous.hermes.gpui.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Pantheon
Comment=Pantheon desktop client (GPUI)
Exec=$root/current/hermes-desktop-gpui
Icon=$root/current/ai.nous.hermes.gpui.png
StartupWMClass=ai.nous.hermes.gpui
Categories=Development;
Terminal=false
DESKTOP
if [ -e "$root/current" ] && [ "$(readlink -f "$root/current")" != "$rel" ]; then
  ln -sfn "$(readlink -f "$root/current")" "$root/previous"
fi
ln -sfn "$rel" "$root/current.tmp" && mv -T "$root/current.tmp" "$root/current"
ln -sfn "$root/current/hermes-desktop-gpui" "$HOME/.local/bin/pantheon-gpui"
cp "$rel/ai.nous.hermes.gpui.desktop" "$HOME/.local/share/applications/ai.nous.hermes.gpui.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
echo "current -> $(readlink -f "$root/current")"
[ -e "$root/previous" ] && echo "previous -> $(readlink -f "$root/previous")"
if ldd "$root/current/hermes-desktop-gpui" | grep -q 'not found'; then
  ldd "$root/current/hermes-desktop-gpui" | grep 'not found'; exit 1
fi
echo "libs-ok sha256=$(sha256sum "$root/current/hermes-desktop-gpui" | cut -c1-16)"
