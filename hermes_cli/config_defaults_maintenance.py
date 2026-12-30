"""Defaults for profile-scoped cleanup and skill curation."""

REBUILDABLE_BUILDS = ("node_modules", "target", "dist", ".venv", "build", "coverage", ".next")
REBUILDABLE_CACHES = ("__pycache__", ".turbo", ".pytest_cache", ".ruff_cache", ".mypy_cache", ".tox", ".nox")

CLEANUP_DEFAULTS = {
    "enabled": True,
    "retain_days": 7,
    "scratch_days": 14,
    "worktree_roots": [],
    "rebuildable": [*REBUILDABLE_BUILDS, *REBUILDABLE_CACHES],
    "merged_grace_hours": 24,
    "worktree_days": 14,
    "warn_mib": 5120,
    "act_mib": 3072,
    "critical_mib": 512,
}

# Curator — background maintenance of AGENT-CREATED skills (never hub-installed): marks
# long-unused skills stale, archives (never deletes) obsolete ones, optionally consolidates
# overlaps via a forked aux-model agent. Inactivity-triggered from session start, no cron
# daemon. `pantheon curator status` shows the last run.
CURATOR_DEFAULTS = {
    "enabled": True,
    "interval_hours": 24 * 7,  # hours between runs
    "min_idle_hours": 2,  # only run after the agent has been idle this long
    "stale_after_days": 14,  # mark "stale" after this many unused days
    "archive_after_days": 30,  # move to skills/.archive/ (recoverable) after this many
    # LLM consolidation (umbrella-building) pass. OFF = deterministic inactivity prune only, no
    # aux-model cost. `pantheon curator run --consolidate` overrides once.
    "consolidate": False,
    # Also prune bundled built-ins (a suppression list stops `pantheon update` restoring them);
    # hub-installed skills are NEVER pruned. OFF by default: shipped skills vanishing from
    # `skills_list` because nobody loaded them for 30 days surprised people (57 gone in one
    # startup tick). true = built-ins age out like agent-created skills.
    "prune_builtins": False,
    # TTL purge of skills/.archive/: 0 = never; > 0 lets the explicit `pantheon curator purge`
    # delete older archived skills (never automatic; logged in the ledger).
    "archive_ttl_days": 0,
    # Before a consolidation pass (the only one that rewrites skill content in place), snapshot
    # ~/.hermes/skills/ to ~/.hermes/skills/.curator_backups/<utc-iso>/skills.tar.gz (`pantheon curator
    # rollback`). The prune-only pass just moves directories into .archive/ and takes none.
    "backup": {
        "enabled": True,
        "keep": 2,  # retain last N regular snapshots
    },
}

MAINTENANCE_DEFAULTS = {
    "cleanup": CLEANUP_DEFAULTS,
    "curator": CURATOR_DEFAULTS,
    # Results page: first local day (YYYY-MM-DD, in ``timezone``) whose summary a model may write.
    # Earlier days still list their chats. Empty = every day someone scrolls to.
    "results": {"summaries_since": ""},
    "upstream": {
        "checkout": "",
        "url": "https://github.com/NousResearch/hermes-agent",
        "branch": "main",
    },
}
