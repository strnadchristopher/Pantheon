"""Puts the helper on a machine, over SSH, as a service of the user. No sudo.

    python -m gateway.fleet.install install HOST --home HERMES_HOME --bind ADDRESS [--port N]
    python -m gateway.fleet.install uninstall HOST --home HERMES_HOME

``install`` is also the upgrade: running jobs go on, and the new helper takes them over. Each machine gets a secret of its
own, made here and sent once, inside the encrypted session and never on a command line. No other credential is sent."""
from __future__ import annotations

import argparse
import io
import json
from pathlib import Path
import secrets
import subprocess
import tarfile

import websockets

from gateway.fleet import wire
from gateway.fleet.hub import allowed_address
from utils import atomic_json_write

GB = 1000 ** 3
LIMITS = {'haiku': {'disk_min': GB, 'max_jobs': 4}}
DEFAULT_LIMITS = {'disk_min': 10 * GB, 'max_jobs': 16}

_INSTALL = r"""
set -eu
umask 077
version=$1; home=$HOME/.local/share/pantheon-fleet; code=$home/versions/$version
mkdir -p "$home/versions"
rm -rf "$home/incoming"; mkdir "$home/incoming"
tar -xzf - -C "$home/incoming"
mv "$home/incoming/helper.json" "$home/helper.json"
rm -rf "$code"; mv "$home/incoming" "$code"
if [ "$(uname)" = Darwin ]; then
  label=com.mapleavenuelabs.pantheon-fleet; plist=$HOME/Library/LaunchAgents/$label.plist
  mkdir -p "$HOME/Library/LaunchAgents"
  cat >"$plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>$label</string>
<key>ProgramArguments</key><array><string>/usr/bin/python3</string><string>-m</string><string>fleet.helper</string><string>$home</string></array>
<key>EnvironmentVariables</key><dict><key>PYTHONPATH</key><string>$code</string></dict>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/><key>AbandonProcessGroup</key><true/>
<key>ProcessType</key><string>Interactive</string><key>ThrottleInterval</key><integer>5</integer>
<key>StandardErrorPath</key><string>$home/helper.log</string>
</dict></plist>
END
  : >"$home/helper.log"
  launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    launchctl bootstrap "gui/$(id -u)" "$plist" 2>/dev/null && break
    sleep 1
  done
  launchctl print "gui/$(id -u)/$label" | grep -E "^.(state|pid) ="
else
  mkdir -p "$HOME/.config/systemd/user"
  cat >"$HOME/.config/systemd/user/pantheon-fleet.service" <<END
[Unit]
Description=Pantheon fleet helper
[Service]
ExecStart=/usr/bin/python3 -m fleet.helper $home
Environment=PYTHONPATH=$code
# Jobs live in this unit's group and outlive the helper: only the helper itself is stopped, and a job that runs out of
# memory does not take the others with it.
KillMode=process
OOMPolicy=continue
Restart=always
RestartSec=5
[Install]
WantedBy=default.target
END
  systemctl --user daemon-reload
  systemctl --user enable --quiet pantheon-fleet.service
  systemctl --user restart pantheon-fleet.service
  systemctl --user show pantheon-fleet.service -p ActiveState -p MainPID
fi
for old in "$home"/versions/*; do [ "$old" = "$code" ] || rm -rf "$old"; done
"""

_UNINSTALL = r"""
set -eu
home=$HOME/.local/share/pantheon-fleet
for run in "$home"/jobs/*/; do
  if [ -e "$run/begun" ] && [ ! -e "$run/end.json" ]; then echo "a job is still running: $(basename "$run")" >&2; exit 1; fi
done
if [ "$(uname)" = Darwin ]; then
  label=com.mapleavenuelabs.pantheon-fleet
  launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
  rm -f "$HOME/Library/LaunchAgents/$label.plist"
else
  systemctl --user disable --now --quiet pantheon-fleet.service || true
  rm -f "$HOME/.config/systemd/user/pantheon-fleet.service"
  systemctl --user daemon-reload
fi
rm -rf "$home"
echo removed
"""


def bundle(config):
    """The helper, the pure Python part of ``websockets``, and this machine's settings."""
    packed = io.BytesIO()
    with tarfile.open(fileobj=packed, mode='w:gz') as tar:
        for name in wire.PAYLOAD:
            tar.add(Path(__file__).parent / name, f'fleet/{name}')
        source = Path(websockets.__file__).parent
        for path in sorted(source.rglob('*.py')):
            tar.add(path, f'websockets/{path.relative_to(source)}')
        text = json.dumps(config).encode()
        entry = tarfile.TarInfo('helper.json')
        entry.size, entry.mode = len(text), 0o600
        tar.addfile(entry, io.BytesIO(text))
    return packed.getvalue()


def register(home, host, bind, port):
    """The secret this gateway and that machine share, kept when there is one already."""
    path = Path(home) / 'fleet' / 'hosts.json'
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    config = json.loads(path.read_text(encoding='utf-8-sig')) if path.is_file() else {'hosts': {}}
    config.update(bind=bind or config.get('bind'), port=port or config.get('port', wire.PORT))
    if not config['bind'] or not allowed_address(config['bind']):
        raise SystemExit('--bind must be a loopback or tailnet address')
    secret = config['hosts'].setdefault(host, {'secret': secrets.token_hex(32)})['secret']
    atomic_json_write(path, config, mode=0o600)
    return {'host': host, 'hub': f"ws://{config['bind']}:{config['port']}{wire.PATH}", 'secret': secret,
            **LIMITS.get(host, DEFAULT_LIMITS)}


def remove(home, host):
    path = Path(home) / 'fleet' / 'hosts.json'
    config = json.loads(path.read_text(encoding='utf-8-sig'))
    config['hosts'].pop(host, None)
    atomic_json_write(path, config, mode=0o600)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('action', choices=('install', 'uninstall'))
    parser.add_argument('host')
    parser.add_argument('--home', required=True)
    parser.add_argument('--bind')
    parser.add_argument('--port', type=int)
    args = parser.parse_args()
    if args.action == 'install':
        data = bundle(register(args.home, args.host, args.bind, args.port))
        subprocess.run(['hostsh', args.host, _INSTALL, wire.version()], input=data, check=True, timeout=120)
    else:
        subprocess.run(['hostsh', args.host, _UNINSTALL], stdin=subprocess.DEVNULL, check=True, timeout=120)
        remove(args.home, args.host)


if __name__ == '__main__':
    main()
