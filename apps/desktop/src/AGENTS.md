# Desktop renderer

- Local GUI sessions belong to the canonical gateway. Preserve launch options and private ticket handling, and keep remote failures on the remote path.
- Verify routing changes with a launch profile and a secondary served by the same gateway.
- Keep autocomplete and palette curation open to the user's skills and quick commands while filtering unsupported built-ins.
- Preserve Bot Chat identity across compression, profile switching, and retries. The user's side chats stay independently discoverable.
- Offer group controls only for advertised gateway methods, and restore a draft after a failed send only on proof that admission failed.
- Use the free-tier copy and the shared sign-in affordance across the renderer.

Checks include `src/lib/desktop-slash-commands.test.ts`, the colocated Bot Chat contract tests, `tests/hermes_cli/test_desktop_slash_registry.py`, and `tests/tui_gateway/test_profiles_list_canonical_session.py`.
See [canonical groups](../docs/canonical-groups.md) and [desktop engineering](../ENGINEERING.md).
