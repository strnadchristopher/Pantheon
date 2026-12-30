"""Shared delegation defaults, including prewarm and timing opt-ins."""

DELEGATION_DEFAULTS = {
    "backend": "default",
    "backends": {},
    "model": "",  # e.g. "google/gemini-3-flash-preview" (empty = inherit parent)
    "provider": "",  # e.g. "openrouter" (empty = inherit parent provider + credentials)
    # Fallback chain for delegated children (same entry format as the top-level list).
    # For an unpinned child, null = inherit the parent chain; [] = disable fallback.
    # A child pinned by provider, endpoint, or model gets no fallback unless this
    # setting declares one explicitly.
    "fallback_providers": None,
    "base_url": "",  # direct OpenAI-compatible endpoint for subagents
    "api_key": "",  # key for delegation.base_url (empty = the parent's key, or the named provider's own)
    # Wire protocol for delegation.base_url: "chat_completions" | "codex_responses" |
    # "anthropic_messages". Empty = auto-detect from URL (e.g. /anthropic suffix); set
    # explicitly for non-standard endpoints.
    "api_mode": "",
    # Per-child request settings on every delegation call (all resolution branches). Top-level
    # keys = API kwargs (e.g. service_tier); "extra_body" sub-dict merges into extra_body, e.g.
    # {"extra_body": {"provider": {"sort": "throughput"}}}. Explicit values win OVER
    # runtime/parent overrides (extra_body deep-merged 1 level).
    "request_overrides": {},
    # compression_threshold_tokens: optional absolute cap on a subagent's compaction TRIGGER
    # (not the request payload), applied as the lower of this and the child's ratio threshold.
    # 0 (default) = no subagent-specific cap; children compact where the parent does — the lower
    # of 0.50 x window and the global compression.threshold_tokens cap. A replay of a 1,393-agent
    # run showed 200K-400K caps within 5% of each other in cost once cache prefixes are intact,
    # and every compaction is a chance to lose detail, so the default stays off. A token count >= 16000 enables it;
    # other values (true, "200k") are config errors: warned and ignored.
    "compression_threshold_tokens": 0,
    # Narrowed child toolsets keep the parent's MCP toolsets (toolsets=["web"] keeps MCP); false = strict
    "inherit_mcp_toolsets": True,
    # Per-child iteration cap, parsed like agent.max_turns: None = unlimited (250 truncated work), int caps.
    "max_iterations": None,
    # Hard per-summary char ceiling on subagent results, layered on the dynamic budget (each
    # summary is sized to the parent's remaining context headroom; trimmed text spills to
    # ~/.hermes/cache/delegation/ with a head+tail window + read_file offset footer, nothing
    # lost). 0 disables the ceiling; the dynamic budget still applies.
    "max_summary_chars": 24000,
    # Inactivity cap per child (seconds, floor 30) — time with NO progress, not total runtime. 0 = no cap:
    # children fail only from real errors (API, tools, iteration budget). A progressing child (including one
    # waiting on a multi-minute completion) restarts the window; a frozen one is caught.
    "child_timeout_seconds": 0,
    # Subagent effort: "ultra" | "max" | "xhigh" | "high" | "medium" | "low" | "minimal" | "none" (empty = inherit)
    "reasoning_effort": "",
    # Max children running at once; more queue, up to 5x this (running + queued), then are refused. Floor 1.
    "max_concurrent_children": 10,
    "prefix_stagger_seconds": 0,  # max s siblings wait for the 1st child's 1st chunk (not a stagger); 0 = off
    # Background fan-outs return as ONE message when the whole call finishes. true = each task
    # (or `group`) returns on its own as it finishes — more new turns for the orchestrator.
    "independent_completions": False,
    "gateway_mode": "auto",  # gateway: inline (join in the turn) | background | auto = inline where interim msgs are off
    # Orchestrator role controls. Depth floored at 1, no ceiling; each level multiplies cost.
    "max_spawn_depth": 1,  # 1 = flat, 2 = orchestrator→leaf, 3+ = deeper
    "orchestrator_enabled": True,  # false = every child is a leaf, whatever max_spawn_depth says
    # Total subagents a finite one-shot run (pantheon chat -q / --oneshot) may spawn; 0 = unlimited.
    # Each child re-pays a cold system prompt and re-explores the repo, and one-shot spawns are mostly
    # "review my own work" rather than parallel work (agent/oneshot_footprint.py).
    "oneshot_max_children": 2,
    # Subagent threads ALWAYS resolve approvals non-interactively (the parent TUI owns stdin;
    # input() from a worker would deadlock). false = auto-deny, true = auto-approve "once"; both
    # log a warning audit line. true only for trusted batch work.
    "subagent_auto_approve": False,
    # Subagent background processes (task_id "sa-...") route notify_on_complete / watch_pattern notifications to
    # the PARENT; false suppresses them (the child's result is the deliverable). Async-delegation results are NEVER
    # suppressed. auto_resume: opt-in (spends tokens unattended), gives up with one failure after the deadline.
    "surface_child_process_notifications": False,
    "resumable_ttl_hours": 48, "max_resumable": 32, "auto_resume": False, "auto_resume_deadline_minutes": 360,
    # Warm pool & opt-in spawn latency instrumentation.
    "prewarm": True,
    "prewarm_count": 2,
    "phase_timing": False,
}
