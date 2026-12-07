# Hermes Agent development

**Never give up on the right solution.**

- Preserve the cached conversation prefix. Compression is the intentional cache break. Defer slash commands that change the prompt to the next session unless the user opts in with `--now`.
- Start with the smallest extension point that solves a real consumer's problem. Every core model tool costs tokens on every call. Prefer an existing tool, a skill, or a plugin before adding core surface.
- Confirm the failing line and intended behavior on main before calling something a bug. Read the history with `git log -p -S` and check sibling paths.
- Treat profiles as independent. Off-turn work must bind the owning profile before touching its home, secrets, or terminal policy.
- Route security findings through `SECURITY.md`. Use private advisories for §3.1 findings and name the §2 boundary crossed.
- Prefer behavioral contracts and real entry-point tests against an isolated home for resolution, config, security, and I/O.
- Keep facades thin, put topic modules in packages, and update references when moving internal names. Follow area guidance for existing flat module families.
- Keep UI state with its authority. Prefer feature-owned stores, focused hooks, thin routes, and interfaces for shared object shapes.
- Preserve useful capabilities while fixing their failure modes, and require opt-in for outbound telemetry.
- Salvage contributions with their original authorship. Rebase onto main before merging.
- Keep imports at module scope where startup and optional dependencies permit, and keep module initialization free of I/O.
- Parse wire inputs into the area's typed boundary model and keep the caller's return contract coherent.
- Keep narrow fixes reviewable and prove each regression test fails on the base.

## Where to work

Read the nearest `AGENTS.md` before editing. The [contribution rubric](website/docs/developer-guide/contributing.md) and [developer guide](website/docs/developer-guide/) carry the longer decisions.

| Entry point | Guidance |
|---|---|
| `run_agent.py` | [agent](agent/AGENTS.md) |
| `cli.py` and `hermes_cli/web_routers/` | [CLI](hermes_cli/AGENTS.md) and [dashboard](web/AGENTS.md) |
| `hermes_cli/plugins*.py` and platform adapters | [plugins](plugins/AGENTS.md) and [gateway](gateway/AGENTS.md) |
| `ui-tui/` and `apps/desktop/` | [TUI gateway](tui_gateway/AGENTS.md) and [desktop](apps/desktop/AGENTS.md) |
| Kanban and dependency metadata | [cron](cron/AGENTS.md) and [PM](pm/AGENTS.md) |
| `optional-skills/`, curator, and ACP | [skills](skills/AGENTS.md) and [ACP internals](website/docs/developer-guide/acp-internals.md) |

Run `python scripts/check` and `scripts/run_tests.sh` for the affected paths.
See [CONTRIBUTING.md](CONTRIBUTING.md) for setup and [code health rules](scripts/code_health/config.py) for diagnostics.
