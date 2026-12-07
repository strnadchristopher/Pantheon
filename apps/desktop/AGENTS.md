# Desktop engineering

- Put agent work in the backend, machine privileges in Electron, and interaction state in the renderer.
- Choose session identity intentionally and scope persisted keys to their connection, profile, session, project, or window.
- Preserve newer user intent when responses arrive out of order. Roll back optimistic writes visibly and keep the foreground view under the foreground surface's control.
- Keep the app shell alive on connection changes. Keep hidden terminals and live tools alive while their owning session is active.
- Make resolver precedence explicit, probe the actual connection path, bound retries, and surface authoritative write failures.
- Preserve the interlocks on guest links when editing preload, partition, scheme, or external-browser handling.
- Give older runtimes a narrow, tested fallback that preserves the feature. Add a shared extension contract after multiple real consumers need it.
- Keep background events from stealing focus. Give loading, stale, and recovery states distinct treatment.
- Test hot interactions against realistic transcripts and keep pointer work and subscriptions local to the affected view.
- Register profile-keyed storage with both migration and cleanup, and preserve unsent drafts when a deleted session becomes a new draft.
- Run the design checklist and update the affected locales when changing user-facing copy.

See [DESIGN.md](DESIGN.md), [ENGINEERING.md](ENGINEERING.md), and [renderer guidance](src/AGENTS.md).
Checks include `scripts/check_desktop_design_tokens.py` and the desktop Vitest suite.
