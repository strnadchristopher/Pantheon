# Agent core

- Keep additions to a live conversation in user messages or tool results, preserving role order and the persisted history.
- Keep compression commits inside the turn lease and fence, including deterministic fallback summaries.
- Keep manual compression parsing shared across surfaces and leave each surface responsible for rendering.
- Treat auxiliary inference as its own observation surface. Exercise provider and credential fallback with a real isolated home.
- Bind the owning profile at the caller before running shutdown, eviction, or other end-of-session memory hooks.
- Review changes to the first non-launch profile carefully. It activates fail-closed secret reads for the entire host.
- Keep Python and TypeScript language endonyms aligned when adding a bundled locale.

Checks include `tests/agent/test_prompt_caching.py`, `tests/agent/test_skills_auto_load.py`, `tests/agent/test_message_sequence_repair.py`, `tests/agent/test_subdirectory_hints.py`, `tests/agent/test_i18n_layers.py`, and the profile-scope rules in `scripts/code_health/config.py`.
See [agent loop](../website/docs/developer-guide/agent-loop.md), [prompt assembly](../website/docs/developer-guide/prompt-assembly.md), and [compression](../website/docs/developer-guide/context-compression-and-caching.md).
