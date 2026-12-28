"""Tool discovery, schema snapshot and startup tool diagnostics."""

import logging
import time

logger = logging.getLogger("run_agent")


def _load_tools(agent, enabled_toolsets, disabled_toolsets):
    # A feature that left core (Home Assistant) is installed once per process before discovery, so its tools
    # are in this snapshot; outcomes wait for a turn someone sees (deliver_kept_startup_notices), maybe not ours.
    from hermes_cli.left_core_migration import recover_at_startup
    recover_at_startup()
    # A multiplexed gateway may have switched HERMES_HOME since tools.schemas was imported;
    # make sure this profile's plugins are discovered before the tool snapshot.
    try:
        from hermes_cli.plugins import discover_plugins
        discover_plugins()
    except Exception:
        logger.warning("Plugin discovery failed during agent setup", exc_info=True)
    # A gateway serves before its MCP servers have connected.
    from hermes_cli.mcp_startup import wait_for_boot_mcp_discovery
    if not wait_for_boot_mcp_discovery(lambda text: agent._emit_status(text)):
        raise InterruptedError("the gateway stopped before this agent was ready")

    # Capture the registry generation FIRST so a concurrent refresh can detect staleness, and the delegation
    # backend this delegate_task is built from: the session routes on it (agent/delegation_backends.py).
    from agent.delegation_backends import saved_backend
    from tools.registry import registry as _snapshot_registry
    agent._tool_snapshot_generation, agent._delegation_backend = _snapshot_registry._generation, saved_backend()
    from tools import schemas as tool_schemas
    from agent.oneshot_footprint import agent_is_oneshot
    from tools.toolsets import agent_tool_surface, session_disabled_toolsets, tool_selection_key
    agent._configured_disabled_toolsets, disabled_toolsets = disabled_toolsets, session_disabled_toolsets(
        disabled_toolsets, getattr(agent, "platform", None), oneshot=agent_is_oneshot(agent))  # pin restore reads both
    agent.disabled_toolsets = disabled_toolsets  # so the tool_search bridge and delegate children drop them too
    agent._tool_snapshot_selection = tool_selection_key(enabled_toolsets, disabled_toolsets)  # tools[] freeze gate
    _t_tools_pc = time.perf_counter()
    agent.tools = agent_tool_surface(agent, tool_schemas.get_tool_definitions(
        enabled_toolsets=enabled_toolsets, disabled_toolsets=disabled_toolsets, quiet_mode=agent.quiet_mode) or [])
    agent.valid_tool_names = {tool["function"]["name"] for tool in agent.tools} if agent.tools else set()
    agent._init_schema_tool_ms = (time.perf_counter() - _t_tools_pc) * 1000.0
    # Kanban guidance is session-static for the dispatcher-owned worker only. Profiles may
    # expose kanban_show interactively, and children/cron runs inherit the env var, without
    # owning a task.
    from agent.delegation_context import owned_kanban_task
    from agent.prompt_builder import KANBAN_GUIDANCE
    agent._kanban_worker_guidance = (
        KANBAN_GUIDANCE if owned_kanban_task() and "kanban_show" in agent.valid_tool_names else ""
    )
    if agent.quiet_mode:
        return
    if agent.tools:
        print(f"🛠️  Loaded {len(agent.tools)} tools: {', '.join(sorted(agent.valid_tool_names))}")
        if enabled_toolsets:
            print(f"   ✅ Enabled toolsets: {', '.join(enabled_toolsets)}")
        if disabled_toolsets:
            print(f"   ❌ Disabled toolsets: {', '.join(disabled_toolsets)}")
        requirements = tool_schemas.check_toolset_requirements()
        missing_reqs = [name for name, available in requirements.items() if not available]
        if missing_reqs:
            agent._safe_print(f"⚠️  Some tools may not work due to missing requirements: {missing_reqs}", diagnostic=True)
    else:
        print("🛠️  No tools loaded (all tools filtered out or unavailable)")
    if agent.save_trajectories:
        print("📝 Trajectory saving enabled")
    if agent.ephemeral_system_prompt:
        prompt_preview = agent.ephemeral_system_prompt[:60] + "..." if len(agent.ephemeral_system_prompt) > 60 else agent.ephemeral_system_prompt
        print(f"🔒 Ephemeral system prompt: '{prompt_preview}' (not saved to trajectories)")
    if agent._use_prompt_caching:
        if agent._use_native_cache_layout and agent.provider == "anthropic":
            source = "native Anthropic"
        elif agent._use_native_cache_layout:
            source = "Anthropic-compatible endpoint"
        else:
            source = "Claude via OpenRouter"
        from agent.prompt_caching import effective_cache_ttl
        ttl = effective_cache_ttl(agent._cache_ttl, provider=agent.provider, model=agent.model,
                                  base_url=agent.base_url or "", auto=agent._cache_ttl_auto)
        print(f"💾 Prompt caching: ENABLED ({source}, {ttl} TTL)")
