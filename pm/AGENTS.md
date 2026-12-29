# Package management

- Let PM own changes to Hermes environments. Keep Nix builds and unrelated user projects independently owned.
- Regenerate the lock with `pantheon pm lock` after dependency changes and verify the package environment through its supported setup path.
- Apply release-age policy at lock time. Preserve installs from mirrors that lack upload timestamps and keep plugin resolution independently owned.

Checks include `scripts/ci/verify_uv_lock.py`, `scripts/ci/check_release_age_exemptions.py`, and `tests/pm/test_workspace_build_inputs.py`.
