# Tests

- Exercise real entry points at boundaries and assert behavior that should survive a refactor.
- Use a disposable home and seed subprocesses with local test data.
- Synchronize on observable conditions and allow for a busy runner when setting time bounds.
- Put tests with the code and CI lane they exercise. Use Vitest for frontend behavior and capability checks.
- Use the host marker for actual platform differences. Keep host-independent logic parameterized as data and use live Windows for process-topology claims.
- Use a test name that describes behavior and credit the issue in its docstring when the number would be ambiguous with domain terminology.
- Prefer real inputs and results over assertions about implementation source or exact values expected to change.

Use `scripts/run_tests.sh`. Checks include `tests/conftest.py`, `scripts/ci/check_os_marker_fakes.py`, `scripts/ci/check_development_filenames.py`, and HX013 in `scripts/code_health/config.py`.
