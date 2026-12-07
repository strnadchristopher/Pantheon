# CLI

- Keep one command registration and one goal parser across surfaces. Exercise a new control command during an active turn.
- Advance the config version only for a migration. Exercise the consumer's own loader when adding a setting.
- Handle `ConfigBackendUnavailable` explicitly on daemon, RPC, and tick paths.
- Preserve updater stages and recovery obligations across process restarts. Test the frozen handoff against earlier releases.
- Profiles own their config and credentials. Clone channel credentials only with explicit opt-in, using adapter-declared ownership.
- Preserve marker-less directories that may contain user data and keep profile enumeration side-effect-free.
- Review install, restart, and status changes across user/system units, launchd, scheduled tasks, and the desktop backend. Respect supervisor ownership.
- Keep sign-in rendering separate from the shared promotion and credential-settlement flow.
- For each new config key, verify a registered default and a reader that drives observable behavior.

Checks include `scripts/check_config_yaml_readers.py`, `scripts/check_config_yaml_writers.py`, `scripts/check_profile_create_entry.py`, `tests/ci/test_docs_drift.py`, and the update compatibility tests under `tests/compat/`.
See [CLI internals](../website/docs/developer-guide/cli-internals.md) and [config backend](../website/docs/developer-guide/config-backend.md).
