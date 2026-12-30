---
title: "Tool Gateway"
description: "Configure hosted tool access with an explicit token."
sidebar_label: "Tool Gateway"
sidebar_position: 2
---

# Tool Gateway


For a deployment with hosted tool access, supply the operator-issued `TOOL_GATEWAY_USER_TOKEN` in the owning profile's `.env`. Use `pantheon tools` and each tool's settings to choose which backends the profile uses.

`NOUS_API_KEY` configures public model inference independently. Direct tool backends use their own credentials.

- [Web search](./web-search.md)
- [Image generation](./image-generation.md)
- [Text to speech](./tts.md)
- [Browser automation](./browser.md)

## Multiple connector accounts

Connectors are hosted apps such as Gmail that the agent reaches through the Nous tool gateway (see [Tool Search → Connectors](./tool-search.md#connectors-remote-tools)). You can connect two or more accounts of one app, for example a Gmail `home` and a Gmail `work`.

- **Names.** Each account has a name of 1 to 32 characters: lowercase letters, digits or `-`, starting with a letter or digit. An unnamed account shows the app's own account label.
- **No default.** No account is the default. When you ask the agent to use an app with several named accounts, it must say which one.
- **The agent names new accounts.** It picks the name from what you said and asks if it is unsure. It then tells you the name it chose, for example "Hermes named this Gmail account work. Rename it anytime." The desktop app, the TUI and the classic CLI show that line.
- **Rename.** Rename an account anytime, or ask the agent to. Renaming needs a Nous Portal version that supports it; until then you see "This Nous Portal cannot rename connector accounts yet."
- **Reconnect deletes nothing.** Reconnecting a broken account replaces it with a new one under the same name. The old one is kept as retired (disabled). Retired accounts stay listed but folded away.
- **Remove is yours.** You remove an account yourself, one at a time. The agent never removes one.

Once a connector has two or more active accounts, every tool of that connector takes a `connector_alias` field whose allowed values are your account names. The field is required when every active account is named and optional when some are unnamed.

If the agent leaves it out when several accounts are named, or names one that does not exist, the call fails and the error lists the valid names. A result reports the `account` it ran under when that account is named; for an unnamed account the field is absent.

Manage accounts in any of these places:

- The desktop app's **Connectors** page.
- The TUI: `/connectors` (see [Slash Commands](../../reference/slash-commands.md#tools--skills)).
- The CLI: `pantheon connectors` (see [CLI Commands](../../reference/cli-commands.md#hermes-connectors)).
- [Nous Portal](https://portal.nousresearch.com).

---

## Configuration reference

Use these settings when configuring hosted tools directly in `config.yaml`.

### One selection key per tool category

Each tool category has a single provider-selection key, written by the `pantheon tools` picker (or the desktop GUI). Picking the **Nous Subscription** row stores the value `nous`, which routes that category through the managed Tool Gateway. Picking a BYOK row stores the vendor name (`fal`, `openai`, `firecrawl`, `browser-use`, ...), which goes direct with your own credentials:

```yaml
web:
  backend: nous          # web search/extract via the Tool Gateway

image_gen:
  provider: nous         # image generation via the Tool Gateway

tts:
  provider: nous         # TTS via the Tool Gateway

stt:
  provider: nous         # speech-to-text via the Tool Gateway

browser:
  cloud_provider: nous   # cloud browser via the Tool Gateway
```

The runtime **always uses the stored selection** — credential presence never selects or reroutes a category. A `FAL_KEY` sitting in `.env` is ignored while `image_gen.provider: nous`; conversely, `image_gen.provider: fal` with no `FAL_KEY` set produces a clear error instead of silently falling back to the gateway:

```
image_gen is configured to use fal (set via pantheon tools), but FAL_KEY is not set. Run 'pantheon tools' to change it.
```

Categories you have **never configured** (no selection key ever written) autodetect from available credentials, same as before. But once a selection exists, adding a key to `.env` does not change the route — only `pantheon tools` (or editing the selection key) does.

### Switching back to your own keys

```bash
pantheon tools    # pick the tool → choose a direct provider (e.g. Firecrawl)
```

Or set the selection key directly:

```yaml
web:
  backend: firecrawl   # Hermes now uses FIRECRAWL_API_KEY from .env
```

### Mixing your own key and the gateway (web only)

Web search and web extract can each choose their own route. In the desktop app, open **Capabilities → Tools → Web Search & Scraping**: **Use for Search** / **Use for Extract** on the **Nous Subscription** row sends that capability through the gateway, and the same buttons on a direct row (e.g. **Firecrawl**) send it through your own key. The **Search:** / **Extract:** pills at the top show which route each one takes right now. In `config.yaml` the managed choice is the value `nous` on the per-capability key:

```yaml
web:
  search_backend: firecrawl   # your FIRECRAWL_API_KEY
  extract_backend: nous       # the Nous Tool Gateway (managed Firecrawl)
```

Picking **Nous Subscription** for the whole tool (or running `pantheon tools`) clears both per-capability keys, so search and extract both go back through the gateway.

### Legacy `use_gateway` flag (deprecated)

Older Hermes versions used a per-tool `use_gateway: true` boolean to route through the gateway. That flag is **legacy**: it is never written anymore, and the `pantheon tools` picker removes it from a category's config when it rewrites the selection. Old configs that still contain `use_gateway: true` are interpreted at read time as the `nous` selection, so existing setups keep working. Don't set `use_gateway` in new configs — select the provider in `pantheon tools` instead.

### Self-hosted gateway (advanced)

Running your own Nous-compatible gateway? Override endpoints in `~/.hermes/.env`:

```bash
TOOL_GATEWAY_DOMAIN=your-domain.example.com
TOOL_GATEWAY_SCHEME=https
TOOL_GATEWAY_USER_TOKEN=your-token        # supplied by the gateway operator
FIRECRAWL_GATEWAY_URL=https://...         # override one endpoint specifically
TOOL_GATEWAY_URL=http://127.0.0.1:3009    # pin the shared managed origin exactly
CONNECTOR_GATEWAY_URL=http://127.0.0.1:3009 # pin the connectors origin exactly
```

Every host is named `{label}-gateway.<domain>`, and `TOOL_GATEWAY_DOMAIN` / `TOOL_GATEWAY_SCHEME` reshape **all** of them; a `{LABEL}_GATEWAY_URL` pins one host exactly and skips the derivation:

- `{vendor}-gateway.<domain>` — per-vendor passthroughs (Firecrawl, BFL, ...).
- `tool-gateway.<domain>` — the shared managed origin: the vendors hosted on the gateway itself plus media uploads.
- `connector-gateway.<domain>` — the connectors API (`/v1/connectors/*`), its own deployment. See [Tool Search → Connectors](./tool-search.md#connectors-remote-tools).

Set endpoint overrides when the deployment uses a custom gateway.
