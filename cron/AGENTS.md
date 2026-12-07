# Cron and Kanban

- Account for every recurring occurrence across crashes and retries. Carry a job's time zone through every schedule write and treat zero grace as deliberate.
- Let headless ticks report an unavailable owner while preserving the due occurrence.
- Bind each profile around the whole tick and use that same home to reclaim workers, release claims, and deliver notifications.
- Preserve each profile's gateway ownership when a host ticks multiple homes, including when messaging multiplexing is off.
- Keep the external worker boot sequence restart-safe and preserve the committed dependency generation through handoff.
- Admit mirrored deliveries at a turn boundary. Keep cron execution in its own session.
- Treat a Kanban board as the isolation boundary and a tenant as a namespace within that board.
- Resolve Kanban prompt guidance from dispatcher ownership and preserve the board path in the descendant fence.

Checks include `tests/cron/test_per_job_timezone.py`, `tests/cron/test_cron_multiplex_inflight_release.py`, `tests/cron/test_inflight_stale_guard.py`, and the Kanban tests in `tests/hermes_cli/` and `tests/tools/`.
See [cron internals](../website/docs/developer-guide/cron-internals.md) and [managed cron contract](../website/docs/developer-guide/chronos-managed-cron-contract.md).
