# Pantheon development

**Never give up on the right solution.**

## North star: simplicity

Trim the fat and silence the noise. Let the models handle annoying state problems for the user. Keep the frontend lean. Most of all, the agent gets the job done and never leaves the user hanging.

Before adding UI, ask:

1. Can the agent handle this so the user never has to see it?
2. Can it go in the chat?
3. Is it already on screen somewhere?

Add UI only when all three answers are no, and then add the smallest version.

## Principles

- Preserve the cached conversation prefix. Compression is the intentional cache break. Defer slash commands that change the prompt to the next session unless the user opts in with `--now`.
- Start with the smallest extension point that solves a real consumer's problem. Every core model tool costs tokens on every call. Prefer an existing tool, a skill, or a plugin before adding core surface.
- Confirm the failing line and intended behavior on beta before calling something a bug. Read the history with `git log -p -S` and check sibling paths.
- Treat profiles as independent. Off-turn work must bind the owning profile before touching its home, secrets, or terminal policy.
- Route security findings through `SECURITY.md`. Use private advisories for §3.1 findings and name the §2 boundary crossed.
- Prefer behavioral contracts and real entry-point tests against an isolated home for resolution, config, security, and I/O.
- Keep facades thin, put topic modules in packages, and update references when moving internal names. Follow area guidance for existing flat module families.
- Keep UI state with its authority. Prefer feature-owned stores, focused hooks, thin routes, and interfaces for shared object shapes.
- Preserve useful capabilities while fixing their failure modes, and require opt-in for outbound telemetry.
- Salvage contributions with their original authorship. Rebase onto beta before merging.
- Keep imports at module scope where startup and optional dependencies permit, and keep module initialization free of I/O.
- Parse wire inputs into the area's typed boundary model and keep the caller's return contract coherent.
- Keep narrow fixes reviewable and prove each regression test fails on the base.

## Where to work

Find the code first: `scripts/where --in <area> "the words of the request"`. Leave out `--in` if you don't know the area. Results are hints: read the source before editing.

Read the nearest `AGENTS.md` before editing.

| Entry point | Guidance |
|---|---|
| `run_agent.py` | [agent](agent/AGENTS.md) |
| `cli.py` and `hermes_cli/web_routers/` | [CLI](hermes_cli/AGENTS.md) and [dashboard](web/AGENTS.md) |
| `hermes_cli/plugins*.py` and platform adapters | [plugins](plugins/AGENTS.md) and [gateway](gateway/AGENTS.md) |
| `ui-tui/` and `apps/desktop-gpui/` | [TUI gateway](tui_gateway/AGENTS.md) and [native desktop](apps/desktop-gpui/README.md) |
| Kanban and dependency metadata | [cron](cron/AGENTS.md) and [PM](pm/AGENTS.md) |
| `optional-skills/`, curator, and ACP | [skills](skills/AGENTS.md) |

## Branches and checks

Changes target `beta`, the test channel, through a pull request. Beta publishes after the merge, so a beta PR needs only a quick check, and the author gets it back in minutes. `main` is the gated stable channel: `fork-release.yml` will not publish it without the full Python suite, `cargo test`, the builds and the install rehearsals.

**Work is done when its PR is merged into `beta` and your worktree removed**, or parked: `git config branch.<name>.parked "<reason>"`. Only the project manager or main agent may OK deleting unmerged work.

A change a person would notice adds a file to `changes/`: what it is in plain words, and how to use it. It becomes their What's New.

Before a pull request, run `scripts/quick-check` and nothing heavier unless the user asks. It checks only what the diff touches. `lane verify`, `scripts/run_tests.sh` and the UI journeys belong to promotion into `main`, through `scripts/promote-check`.
Diagnostics and their fixes live in [code health rules](scripts/code_health/config.py).
