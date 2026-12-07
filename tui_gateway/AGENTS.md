# TUI and JSON-RPC

- Keep session ownership and authentication at the gateway boundary. Preserve explicit errors when the canonical transport lacks a capability.
- Keep durable prompt admission separate from discovery, slash resolution, or observing an existing session.
- Bind the full profile scope for session and sessionless RPCs. Prove isolation with two real homes and an unchanged launch environment.
- Use the shared command catalog and provider inventory. Preserve known distinctions between discovery, completion, and execution.
- Keep the session launch policy stable through presentation or cosmetic edits.
- Keep wire changes compatible across Ink, Desktop, and dashboard clients and test behavior in the appropriate Python or TypeScript suite.

Checks include `tests/tui_gateway/`, the `ui-tui` Vitest suite, and the profile-scope rules in `scripts/code_health/config.py`.
See [architecture](../website/docs/developer-guide/architecture.md) and [gateway session lifecycle](../website/docs/developer-guide/gateway-session-lifecycle.md).
