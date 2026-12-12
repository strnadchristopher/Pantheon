# Pantheon GitHub Actions

[`fork-release.yml`](fork-release.yml) is Pantheon's only active GitHub Actions workflow.
It builds and publishes the native GPUI client. See the [release tooling guide](../../scripts/desktop-fork/README.md).

[Local actions](../actions/) remain available. Tests use snapshots of the inherited Hermes
workflows in [`tests/ci/fixtures/`](../../tests/ci/fixtures/).
