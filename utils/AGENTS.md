# Shared utilities

- Add a helper here when two top-level packages need it today and it can operate without product knowledge.
- Resolve cycles by moving the dependency to its owner or passing the needed value to the caller.
- Prefer narrowly named subject modules and move helpers out when they gain a product owner.

Checks include HX018 and HX019 in `scripts/code_health/config.py`, plus `scripts/ci/check_development_filenames.py`.
