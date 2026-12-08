# Dashboard

- Extend Ink for the primary chat experience. Keep ancillary React widgets independent enough that their failures leave the embedded terminal usable.
- Keep dashboard and headless serve independent. Preserve existing token authorization and add routers at their owning surface.
- Verify PTY changes through the real CLI entry point and keep frontend behavior coverage in Vitest.

See `tests/hermes_cli/` for router and PTY coverage, and the `web` Vitest suite for the dashboard.
