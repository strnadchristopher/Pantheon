# Bundled and optional skills

- Put niche or heavy-dependency skills in `optional-skills/` and prefer native tools on the primary path.
- Put substantial parsing or repeated logic in a shipped helper and give the model the skill-relative path.
- Credit the human contributor first. Explain when to use the skill and keep the copy focused on the capability.
- Preserve full skill delivery and keep the curator's automatic changes reversible.
- Audit platform declarations against actual script dependencies and document third-party prerequisites.
- Keep skill tests offline and standard-library based, with fixtures under tests/skills.
- Keep edits to .env.example inside the skill's own block and use the section order in the authoring guide.

Checks include `tests/skills/test_authoring_standards.py` and the curator tests in `tests/agent/`. See [creating skills](../website/docs/developer-guide/creating-skills.md).
