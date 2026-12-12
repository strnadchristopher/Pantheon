# Pantheon GitHub Actions

[`fork-release.yml`](fork-release.yml) is Pantheon's only active GitHub Actions workflow.
It builds and publishes the native GPUI client. See the [release tooling guide](../../scripts/desktop-fork/README.md).

[Local actions](../actions/) remain available. Tests use snapshots of the inherited Hermes
workflows in [`tests/ci/fixtures/`](../../tests/ci/fixtures/).

Upstream intake excludes this directory. When adding a Pantheon workflow, list its exact
path with `!` in [`pm/pantheon-removed-paths.txt`](../../pm/pantheon-removed-paths.txt)
and update the active workflow list in `tests/ci/test_workflow_job_graph.py`.
