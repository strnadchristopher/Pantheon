---
sidebar_position: 3
title: "Desktop & Webapp"
sidebar_label: "Desktop & Webapp"
description: "Pantheon's native desktop client (GPUI) and the gateway's browser Webapp: install, update, and connect to a local or remote Hermes backend."
---

# Desktop & Webapp

Pantheon's desktop client is a **native GPUI application** (`apps/desktop-gpui` in this repository, written in Rust) for **Linux and Windows**. It drives the **same** agent you get from the CLI and the gateway: same config, same API keys, same sessions, same skills, same memory. Everything you configure in the terminal carries over, and sessions you start in the app show up back in the CLI.

Pantheon no longer builds or ships upstream's Electron "Hermes Desktop" app. Electron builds installed earlier keep connecting to Pantheon's gateway, whose backend contract is unchanged, but they receive no further updates from Pantheon's release feed.

:::tip Which interface is which?
Hermes ships several front ends that all talk to the same agent and share state:

- **Desktop app** (this page): the native client, launched with `pantheon desktop` (or `pantheon gui`) once it is installed.
- **Webapp** ([below](#use-the-desktop-workspace-from-a-browser)): the gateway's browser listener (`pantheon webapp`), locally or over the network with [Webapp Authentication](./features/webapp-auth.md).
- **CLI** (`pantheon`) and **[TUI](./tui.md)** (`pantheon --tui`): terminal interfaces.
- **[Web Dashboard](./features/web-dashboard.md)** (`pantheon dashboard`): the browser admin panel.

Pick whichever fits the moment. You can start a session in one and resume it in another.
:::

## Install

Install the desktop from this fork's [GitHub Releases](https://github.com/strnadchristopher/Pantheon/releases/latest). Each release carries a bootstrap script that verifies the archive's size and SHA-256 and installs without root or administrator rights.

**Linux x64** (needs `curl`, `tar` and `python3`; the binary needs glibc 2.35 or newer):

```bash
curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
```

It installs to `~/.local/share/pantheon-gpui` (`$XDG_DATA_HOME/pantheon-gpui`, or `$PANTHEON_GPUI_ROOT`), writes an application-menu entry, and adds `~/.local/bin/pantheon-gpui`.

**Windows x64**: in PowerShell, download the bootstrap from the release and run it:

```powershell
Invoke-WebRequest 'https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.ps1' -OutFile "$env:TEMP\install-gpui.ps1"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\install-gpui.ps1"
```

It installs under `%LOCALAPPDATA%\Pantheon\gpui` and adds a **Pantheon** Start menu entry.

With the Hermes CLI installed, `pantheon desktop` (or `pantheon gui`) launches the installed client. It uses your current config, keys, sessions and skills.

The installer's file layout, update feed and test coverage are described in the [native release notes](https://github.com/strnadchristopher/Pantheon/blob/main/apps/desktop-gpui/packaging/README.md). To build the client from source, see the [GPUI client README](https://github.com/strnadchristopher/Pantheon/blob/main/apps/desktop-gpui/README.md).

## Updating

The desktop checks the fork's release feed (`latest.json`, keys `linux-x64-gpui` and `win32-x64-gpui`) at launch and every 30 minutes. On Windows, open **Notifications** and choose **Update**, then **Restart to update**; active turns and queued prompts hold the restart until they finish. On either platform, re-running the bootstrap installs the latest build; a build that is already installed is left alone.

Each install keeps the previous build beside the current one (`current` and `previous` under the install root). If an update causes trouble, quit the app and switch back: on Windows re-run `install-gpui.ps1` with `-Rollback`; on Linux point the `current` symlink at the `previous` release. Rolling back the app does not touch your data.

The desktop app and the Hermes backend it talks to update on separate clocks: the app on your machine, the backend wherever it runs. Update the backend with `pantheon update` (see [Updating](../getting-started/updating.md)). Desktop updates never stop or replace a running gateway.

## Uninstalling

Quit the app, then remove its install root and launchers:

- **Linux:** `~/.local/share/pantheon-gpui` (or your `$PANTHEON_GPUI_ROOT`), `~/.local/share/applications/ai.nous.hermes.gpui.desktop` and `~/.local/bin/pantheon-gpui`.
- **Windows:** `%LOCALAPPDATA%\Pantheon\gpui` and the **Pantheon** Start menu shortcut.

Your Hermes config, sessions and secrets live in `HERMES_HOME` (`~/.hermes`) and are not touched. To remove the agent as well, use `pantheon uninstall`.

## Use the Desktop workspace from a browser

The gateway can serve a browser workspace directly: the **Webapp** listener. It carries the sign-in gate, the session, file, Git, preview and terminal APIs, and the WebSocket routes a browser renderer uses.

The browser renderer itself was upstream's Electron client's, built from that client's sources. **Pantheon does not build it.** The gateway serves a prebuilt renderer when one is supplied, through `HERMES_WEBAPP_DIST` or in `hermes_cli/webapp_dist` of the install; otherwise it reports the Webapp page unavailable while every API and WebSocket route it carries keeps working, so desktop clients that connect to it are unaffected.

To open it locally, run one command:

```bash
pantheon webapp
```

`pantheon webapp` turns `webapp.enabled` on if it is still off, starts or restarts the gateway if needed, and opens a one-use sign-in link at `http://127.0.0.1:9120` (see [Configuration → Webapp](./configuration.md#webapp) for host and port options). Chats run inside that gateway, the same process that serves the CLI, desktop clients and messaging, so every client sees one conversation and one queue.

For a named agent, run `pantheon -p work webapp`. Agents served by the default gateway share its Webapp; a standalone agent with its own gateway serves its own.

### How local sign-in and sessions work

- **One-use launch links:** On loopback (`127.0.0.1`), `pantheon webapp` mints a link valid for 60 seconds and a single use. The browser exchanges it for a tab-scoped sign-in that survives reloads and gateway restarts. Opening a bare URL or a fresh tab shows sign-in instructions until you run `pantheon webapp` again. **New Window**, profile windows, and session pop-outs pass their own one-use links automatically.
- **OS-level link protection:** On Linux, the gateway verifies that the browser connection belongs to your OS user. On Windows, the link travels only in the browser launcher's command line, which other standard users cannot read. On macOS, BSDs, and illumos, `pantheon webapp` writes the link to an owner-only HTML file in the gateway home's `webapp` folder so the launcher only sees a file path.
- **Headless / SSH / WSL:** When `pantheon webapp` cannot open a browser (`--no-open`, SSH on BSDs/illumos, or WSL where the Windows browser connects through WSL's relay), it prints the one-use link instead. On macOS over SSH, a browser may open on the Mac's local display; run `pantheon webapp --no-open` to print the link in your terminal. Keep printed links private until used.
- **Signing out (`pantheon webapp --sign-out`):** Closes all active Webapp sockets (including Agent Screen viewers), invalidates one-use links, and signs out every browser authenticated through the sign-in gate. Account tokens stored in browser cookies work on the Webapp only as that browser login (the gateway refuses them as standalone bearer tokens, query tokens, or refresh tokens), so signing out ends them completely. Desktop clients that signed in on their own stay signed in.
- **Deployment session tokens:** When `HERMES_DASHBOARD_SESSION_TOKEN` is provisioned and the `session-token` provider is enabled, that token is also accepted on its own as a bearer token, in the `X-Hermes-Session-Token` header (used by desktop clients on REST), or on a WebSocket URL. See [Deployment session token](./features/webapp-auth.md#deployment-session-token).

### Opening the Webapp from another machine

Binding the Webapp beyond loopback (`0.0.0.0`, `::`, or a LAN/Tailscale IP) or setting `webapp.public_url` turns on the [Webapp sign-in gate](./features/webapp-auth.md). The gateway refuses to serve the Webapp remotely until at least one sign-in provider is configured.

```bash
# LAN / Tailscale with Nous Portal
pantheon webapp register --lan
pantheon webapp --host 0.0.0.0

# Behind an HTTPS reverse proxy or tunnel (Cloudflare Tunnel, Caddy, nginx, Tailscale Serve)
pantheon webapp register --public-url https://hermes.example.com
pantheon webapp --host 0.0.0.0    # or omit --host (keeps 127.0.0.1) if the proxy runs on this machine

# Trusted LAN / VPN with username and password
pantheon webapp password --username admin
pantheon webapp --host 0.0.0.0
```

If your reverse proxy or tunnel runs on the same machine, keep `webapp.host` on `127.0.0.1` and set `webapp.public_url` (`pantheon webapp register --public-url` does this for you). A proxy in another container or on another host cannot reach container/host loopback; see [Docker → Behind a tunnel or reverse proxy](./docker.md#webapp-behind-a-proxy) and [Public URL and trusted proxies](./features/webapp-auth.md#public-url-and-trusted-proxies).

When the sign-in gate is active, `pantheon webapp` opens the Webapp's address directly instead of minting a one-use link:

1. `webapp.public_url`, if set.
2. The specific `webapp.host` IP you configured (if Nous sign-in was registered for a different address, the command warns that sign-in cannot complete there).
3. On a wildcard LAN bind (`0.0.0.0`), the LAN address registered for Nous sign-in by `pantheon webapp register` or **Web Access → Start**, as long as it still matches this machine's IP and `webapp.port`.
4. Otherwise `127.0.0.1:<port>` (for password sign-in or manually configured auth).

**What plain HTTP loses.** Browsers disable secure-context APIs on plain HTTP outside loopback (`http://localhost` and `http://127.0.0.1` count as secure): the Agent Screen viewer, microphone (dictation, live voice, remote wake word), clipboard reads (terminal paste, pasting images), and system notifications. `pantheon webapp` and `pantheon webapp --status` print a reminder whenever the address is plain HTTP on another host. To keep those features, serve the Webapp over HTTPS (`webapp.public_url`) or tunnel over SSH to `127.0.0.1`.

:::warning Treat Webapp access like shell access on the host
A signed-in Webapp user can run arbitrary commands as the OS account running Hermes, invoke agent tools, read host files and Git repositories, and access that account's environment and credentials. Never expose it without a sign-in provider, and prefer HTTPS over an SSH tunnel, Tailscale, or another trusted VPN.
:::

**Checking status (`pantheon webapp --status`).** Shows whether the gateway is serving the Webapp and at which address. If the Webapp cannot start (port in use, missing sign-in provider for a remote bind, unreadable `webapp/session-token`, or no renderer bundle), the gateway still serves desktop clients and `--status` explains why. Restart the gateway (`pantheon gateway restart`) after fixing config or provider issues. If the port was taken, the gateway rotates the browser credential so existing tabs need `pantheon webapp` again.

Browser-selected files and pasted or dropped images are staged under the active agent before they
enter the normal attachment flow, with a **16 MiB** limit per file. Host files download through the
browser's download manager, and supported audio and video play inline using the server's file-access
rules.

Chats written before the gateway owned sessions show their history but cannot be continued from the
browser until they are adopted: run `pantheon sessions adopt` once on the host (`pantheon -p <profile>
sessions adopt` for another agent), or open them once in a desktop client, the TUI or the CLI. Rows a
separate WebUI process wrote with its own agent, and old cron or subagent runs, stay read-only.

### Reach your other machines from one Webapp {#reach-your-other-gateways-from-one-webapp}

The Webapp's **Settings → Machines** shows the machine's **Saved connections** list: a machine keeps
one, in `gateway-connections.json` in its Hermes home (user-only, beside `ui-preferences.json`).
Installed Electron Hermes Desktop builds read and write the same list, so a change made in either
shows in the other without a restart. Pantheon's native desktop keeps its own `machines.json`
instead (see [Connecting to a remote backend](#connecting-to-a-remote-backend)).

Each saved machine joins the Webapp's machine switcher and the sidebar's machine groups. The
browser still talks only to the machine serving the page. That machine sends each request and socket
on to the saved one, with the credential saved for it, exactly as a desktop client would: the session
token in the `X-Hermes-Session-Token` header, or the bearer token of a sign-in, plus any extra
headers saved with the connection. The other machine needs no setting of its own.

Anyone who can sign in to this Webapp can use every machine saved on this one, as whoever the
saved credential belongs to. Save only machines you would let them reach. What a saved machine sends
back never runs as this Webapp's page: it is served under a sandboxing content policy, the browser
keeps no copy of it, and it cannot redirect outside that machine. Removing a connection closes its
open sockets at once.

A Webapp tab and the windows it opens run on the machine serving the page, so **Open in new window**
and **Set as default** are offered for that machine's own agents. Open another machine's from the
switcher. A chat on another machine stays in the tab: popping it out says so instead of opening a
window.

### Terminal in the Webapp

The terminal rail opens the host's interactive shell, running as a child of the gateway, in your home
folder unless `terminal.cwd` names another. Dropping files onto it uploads them to the host (**16 MiB**
each) and types their paths. Refreshing the page or losing the connection detaches the terminal
without ending its shell; the saved terminal tab reattaches to that shell and its agent. Hiding a
terminal is not closing it; closing its tab ends the shell. A second browser tab attaching to the same
terminal takes over the connection.

Detached shells are kept for **15 minutes** while the gateway runs, up to **16 host terminals**
including detached ones. A gateway restart or update ends them. Reconnecting replays up to **1 MiB** of
recent output; full-screen programs may need their own redraw command.

A terminal opened on a saved SSH machine runs a login shell over that connection's SSH
transport. The serving Webapp retains the SSH terminal across browser
disconnects; its selected machine and agent remain the attachment scope. The shell uses the
remote SSH login environment, not a same-named agent on the Webapp host. Removing or
re-pointing the saved connection ends its terminals. The remote `serve --isolated` does not
need Webapp enabled. For an HTTP machine connection, the remote must itself provide the
Webapp host-terminal service; a plain `serve` or gateway listener does not expose host shells.

## Connecting to a remote backend

The desktop can attach to a Hermes backend running on another machine (a VPS, a home server, or a Mini behind Tailscale) without a local Hermes or Python install.

Open **Settings → Machines** (also available from startup and the command palette), add the backend's URL (`https://…`, or an HTTP URL such as `http://host:9120` for a private Tailscale endpoint), select **Use machine**, then **Sign in**. Sign-in opens your system browser and returns through an ephemeral `127.0.0.1` callback using the gateway's native PKCE sign-in (`/auth/native/{authorize,token,refresh}`), so the backend must offer a browser sign-in provider. HTTPS certificate validation stays enabled.

The machine list lives in the desktop's own state directory (`machines.json`). The first time it is created, it imports the names, URLs and active remote from an installed Electron Hermes Desktop's connection list, but never its secrets, cookies, SSH commands or tokens. Access and refresh tokens are stored only in the OS credential store (Windows Credential Manager or Linux Secret Service); if the store is locked or unavailable the app shows an error instead of falling back to a plaintext file. **Sign out** closes the connection and deletes that URL's tokens.

:::info The remote backend is the running Hermes gateway
"Remote backend" means the **Hermes gateway** running on the remote machine with the Webapp listener enabled (`pantheon webapp --host 0.0.0.0 --no-open`, default port `9120`). The desktop app does not start a remote gateway for you; keep it running under `systemd`, `launchd`, or Docker (`pantheon gateway install`), and the app attaches to it. Legacy standalone `pantheon serve` processes (port `9119`, deprecated) use the same sign-in settings if you are still migrating off them.
:::

The connection has two halves: on the backend you protect it with an **auth provider**, and in the app you enter the backend's URL and sign in. Binding the backend to a non-loopback address automatically engages its auth gate, and the provider you configure is what lets the desktop app through.

**Pick a provider based on where the backend lives:**

- **OAuth — preferred for anything reachable beyond your own machine.** This is the browser sign-in path for a VPS, public host, or other remote backend, and it is not tied to one identity provider. Nous Research is the common hosted option: register the Webapp with `pantheon webapp register` (or manage registrations on the Portal [`/local-dashboards`](https://portal.nousresearch.com/local-dashboards) page). A self-hosted OIDC provider works the same way.
- **Username/password — local / trusted-network use only.** The simplest option when the backend is on the same trusted LAN or reachable only over a VPN (e.g. Tailscale). It protects a single shared credential with no external identity provider, so **do not use it for a backend exposed to the public internet** — reach for OAuth there instead.

The rest of this section shows the username/password path because it's the quickest to stand up on a trusted network; for the OAuth path see [Webapp Authentication → Nous Research](./features/webapp-auth.md#nous-research).

### On the backend (the remote machine)

Set a username and password with `pantheon webapp password`, then serve the Webapp on a reachable address:

```bash
# 1. Set the username and password (stores an scrypt hash + persistent signing secret in config.yaml)
pantheon webapp password --username admin

# 2. Serve the gateway Webapp on a reachable address (engages the sign-in gate)
pantheon webapp --host 0.0.0.0 --no-open
```

For headless scripts, containers, or systemd services, pass the password via stdin (`pantheon webapp password --username admin --password-stdin < /run/secrets/webapp_password`) or configure `HERMES_DASHBOARD_BASIC_AUTH_USERNAME`, `HERMES_DASHBOARD_BASIC_AUTH_PASSWORD_HASH` (or `_PASSWORD`), and `HERMES_DASHBOARD_BASIC_AUTH_SECRET` in `~/.hermes/.env` (mode 0600). Full configuration surface (config.yaml keys, every env var, the rate limiter): [Webapp Authentication → Username and password](./features/webapp-auth.md#username-password).

The gateway serves both the Webapp and your messaging channels (Telegram, Discord, Slack, etc.) in one process — keep it running under `systemd`, `launchd`, or Docker (`pantheon gateway install`) so it survives logout and reboots. (If you still run a legacy standalone `pantheon serve` process instead of the gateway Webapp, it reads the same sign-in provider settings.)

:::warning
A signed-in remote backend can read and write your `.env` (API keys, secrets) and run agent commands. The **username/password** setup shown above is for a trusted network — never expose a password-protected backend directly to the open internet; put it behind a VPN. [Tailscale](https://tailscale.com/) is the clean option: bind to the machine's tailscale IP (`--host <tailscale-ip>`) and use `http://<tailscale-ip>:9120` as the machine URL so only your tailnet can reach it. To reach a backend over the public internet, use an OAuth identity provider instead.
:::

:::warning Transport security
Sign-in proves who you are; it does not encrypt the connection. For any backend reachable beyond a trusted private network, put the dashboard behind HTTPS (WSS for the chat socket) with a valid TLS certificate, for example a reverse proxy. Keep plain `http://` URLs for loopback, LAN or VPN-only (e.g. Tailscale) backends.
:::

### Troubleshooting

- **Sign-in fails with 401 / "Invalid credentials"** — the username or password doesn't match the backend's configured credentials (`pantheon webapp password` or `HERMES_DASHBOARD_BASIC_AUTH_*`). The backend returns the same generic error for an unknown user and a wrong password (no enumeration oracle), so double-check both. Confirm the gate is on with `curl -s http://<host>:9120/api/status | jq '.auth_required, .auth_providers'` — it should report `true` and include `"basic"`.
- **Signed out on every restart** — set `HERMES_DASHBOARD_BASIC_AUTH_SECRET` to a stable value (or run `pantheon webapp password`, which writes a persistent signing secret to `config.yaml`). Without it the token-signing key is regenerated per boot, invalidating all sessions.
- **Connection refused / times out** — the backend bound to `127.0.0.1` (the default) or a firewall/VPN is blocking the port. Bind to `0.0.0.0` or the tailscale IP and open the port to your trusted network.

For all remote sign-in providers (Nous Portal OAuth, username/password, deployment session tokens, self-hosted OIDC, and `webapp.public_url`), see [Webapp Authentication](./features/webapp-auth.md); the env vars are catalogued under [Environment Variables → Webapp & Hermes Desktop](../reference/environment-variables.md#web-dashboard--hermes-desktop).

## See also

- [Platform Support](../getting-started/platform-support.md)
- [Webapp Authentication](./features/webapp-auth.md)
- [Connecting Desktop to Many Hermes Instances](./multi-connection-desktop.md)
- [Desktop Plugin SDK](../developer-guide/desktop-plugin-sdk.md)
