# Hermes CLI Reference

Live sources when anything looks stale: `pantheon --help`, `pantheon <command> --help`,
https://hermes-agent.nousresearch.com/docs/reference/cli-commands

### Global Flags

```
hermes [flags] [command]        (no subcommand = interactive chat)

  --version, -V             Show version
  -z, --oneshot PROMPT      One-shot: print ONLY the final response (for scripts/pipes)
  -m MODEL  --provider P    Model/provider override for this invocation
  -t, --toolsets LIST       Comma-separated toolsets for this invocation
  --resume, -r SESSION      Resume session by ID or title
  --continue, -c [NAME]     Resume by name, or most recent session
  --worktree, -w            Isolated git worktree mode (parallel agents)
  --skills, -s SKILL        Preload skills (comma-separate or repeat)
  --profile, -p NAME        Use a named profile
  --yolo                    Skip dangerous command approval
  --tui / --cli             Force the Ink TUI / classic REPL
  --ignore-rules            Skip AGENTS.md/SOUL.md/memory/skill injection
  --safe-mode               Disable ALL customizations (troubleshooting)
  --pass-session-id         Include session ID in system prompt
```

### Chat

```
pantheon chat [flags]
  -q, --query TEXT          Single query, non-interactive
  --image PATH              Attach a local image to a single query
  -Q, --quiet               Suppress banner, spinner, tool previews
  --checkpoints             Enable filesystem checkpoints (/rollback)
  --max-turns N             Cap tool-calling iterations
  --source TAG              Session source tag (default: cli)
```
(plus the global flags above)

### Configuration

```
pantheon setup [section]      Wizard (model|tts|terminal|gateway|tools|agent)
pantheon model                Interactive model/provider picker
pantheon fallback [add|remove|list]  Fallback provider chain
pantheon config [show|edit|get|set|unset|path|env-path|check|migrate]
pantheon login / logout       OAuth sign-in / clear stored auth
pantheon doctor [--fix]       Check dependencies and config
pantheon status [--full]      Component summary (--full: every section)
```

### Tools & Skills

```
pantheon tools [list|enable NAME|disable NAME]   Per-platform toolsets (curses UI with no args)

pantheon skills list|browse|search QUERY|inspect ID
pantheon skills install ID    Hub identifier OR a direct https://…/SKILL.md URL
pantheon skills config        Enable/disable skills per platform
pantheon skills check|update|uninstall|publish PATH
pantheon skills tap add REPO  Add a GitHub repo as a skill source
pantheon bundles              Skill bundles (one /<name> alias loads several skills)
```

### MCP Servers

```
pantheon mcp add NAME (--url or --command) | remove | list | test NAME
pantheon mcp add NAME --url URL --auth oauth   Remote server with OAuth sign-in
pantheon mcp configure NAME             Toggle tool selection
pantheon mcp-serve                      Run Hermes as an MCP server (mcp-serve plugin)
```
Details (transport, tool discovery): `references/native-mcp.md`.

### Gateway (Messaging Platforms)

```
pantheon gateway run|install|start|stop|restart|status|setup
```

20+ platforms: Telegram, Discord, Slack, WhatsApp (Baileys + Business Cloud API), iMessage (Photon — `pantheon photon setup`), Signal, Email, SMS, Matrix, Mattermost, Teams, LINE, SimpleX, ntfy, Google Chat, Home Assistant, DingTalk, Feishu, WeCom, Weixin, API Server, Webhooks. Open WebUI connects via the API Server adapter. Most adapters ship under `plugins/platforms/`.
Docs: https://hermes-agent.nousresearch.com/docs/user-guide/messaging/

### Sessions

```
pantheon sessions list|browse|rename ID TITLE|delete ID|export OUT|prune|stats
```

### Cron / Webhooks

```
pantheon cron list|create SCHED|edit ID|pause|resume|run ID|remove|status
    Schedules: '30m', 'every 2h', '0 9 * * *', ISO timestamp
pantheon webhook subscribe NAME|list|remove NAME|test NAME
```
Webhook payloads/routes: `references/webhooks.md`.

### Profiles

```
pantheon profile list|create NAME (--clone|--clone-all|--clone-from)|use|show|delete
pantheon profile rename A B | alias NAME | export NAME | import FILE
pantheon profile migrate-identity A B   Retry a completed rename's session/routing identity migration
```

### Credentials & Pools

```
pantheon auth                 Interactive credential manager
pantheon auth add [PROVIDER]  Add OAuth or API-key credential (nous, openai-codex, qwen-oauth, …)
pantheon auth list|remove P IDX|reset PROVIDER|status
```
Multiple credentials per provider form a pool that rotates automatically and skips exhausted keys.

### Other

```
pantheon desktop / gui        Native desktop app
pantheon dashboard            Web admin panel + embedded chat (--stop / --status)
pantheon proxy                OpenAI-compatible local proxy backed by an OAuth provider
pantheon kanban <verb>        Multi-agent work-queue board
pantheon project              Named multi-folder workspaces (see references/projects-and-folders.md)
pantheon skin list|use|set    Switch/tweak skins (see references/themes.md)
pantheon pets <verb>          Pet mascots (see references/petdex.md)
pantheon memory setup|status|off|reset   Memory provider
pantheon secrets bitwarden|onepassword   External secret stores
pantheon moa                  Mixture-of-Agents slots
pantheon hooks / security / backup / import / checkpoints / console
pantheon logs [-f] [errors]   View agent/error logs
pantheon send                 One-off message through a gateway platform
pantheon pairing / plugins / insights / journey / computer-use
pantheon acp                  ACP server (IDE integration)
pantheon completion bash|zsh|fish
pantheon update / uninstall
```

Plugin- and provider-supplied subcommands (e.g. `pantheon photon setup`) only appear once their plugin is installed/active. Importing from OpenClaw, Claude Code, Codex CLI or Cursor (`pantheon import-agent <agent>`, plus the older `pantheon claw migrate|cleanup`) comes from the `agent-importers` plugin; a fresh `pantheon setup` that finds one of those agents offers to install it.

### Where to Find Things

| Looking for... | Location |
|---|---|
| Config options | `pantheon config edit` · [Configuration docs](https://hermes-agent.nousresearch.com/docs/user-guide/configuration) |
| Tools / toolsets | `pantheon tools list` · [Tools reference](https://hermes-agent.nousresearch.com/docs/reference/tools-reference) |
| Skills catalog | `pantheon skills browse` · [Skills catalog](https://hermes-agent.nousresearch.com/docs/reference/skills-catalog) |
| Provider setup | `pantheon model` · [Providers guide](https://hermes-agent.nousresearch.com/docs/integrations/providers) |
| Env variables | `pantheon config env-path` · [Env vars reference](https://hermes-agent.nousresearch.com/docs/reference/environment-variables) |
| Gateway logs | `~/.hermes/logs/gateway.log` (or `pantheon logs`) |
| Sessions | `pantheon sessions browse` (reads state.db) |
