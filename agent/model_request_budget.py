"""Catalog-aware request sizing and the Responses request builder."""

import logging

logger = logging.getLogger("agent.chat_completion_helpers")


def session_limits(compressor, provider, model, base_url, api_key):
    """Pin input and output metadata together for the compressor's current route."""
    from agent.models_dev import exact_model_limits

    if compressor is None or (provider, model, base_url) != (
        getattr(compressor, "provider", None),
        getattr(compressor, "model", None),
        getattr(compressor, "base_url", None),
    ) or api_key != getattr(compressor, "api_key", None):
        return exact_model_limits(provider, model, base_url, api_key=api_key)
    route = (provider, model, base_url, id(api_key))
    snapshot = getattr(compressor, "_catalog_snapshot", None)
    if not isinstance(snapshot, tuple) or snapshot[0] != route:
        limits = exact_model_limits(provider, model, base_url, api_key=api_key)
        snapshot = compressor._catalog_snapshot = (route, limits)
    return snapshot[1]


def _catalog_request_output(agent, requested):
    if requested is None:
        return None
    limits = session_limits(
        getattr(agent, "context_compressor", None),
        getattr(agent, "provider", ""),
        agent.model,
        agent.base_url,
        getattr(agent, "api_key", None),
    )
    if requested is not None and limits and limits.output:
        return min(requested, limits.output)
    return requested


def _build_codex_kwargs(
    agent,
    api_messages,
    tools_for_api,
    reasoning_config,
    request_overrides,
    cache_scope_id,
):
    from agent.chat_completion_helpers import _consume_ephemeral_max_output
    from agent.codex_responses_adapter import classify_responses_route
    from agent.native_compaction import native_compaction_context_management

    is_codex_backend, is_xai_responses, endpoint = classify_responses_route(agent)
    # Native server-side compaction (gpt-5.6 on direct OpenAI / ChatGPT Codex routes only); None elsewhere.
    context_management = native_compaction_context_management(
        agent,
        is_codex_backend=is_codex_backend,
        is_xai_responses=is_xai_responses,
        endpoint=endpoint,
    )
    # xAI's /responses 400s on ``pattern``/``format`` keywords and ``enum`` values containing ``/`` (#27197).
    # Deep-copy first: the sanitizers mutate in place and tools_for_api aliases agent.tools (#27907).
    if is_xai_responses:
        try:
            import copy as _copy
            from tools.schema_sanitizer import (
                strip_pattern_and_format,
                strip_slash_enum,
            )

            tools_for_api = _copy.deepcopy(tools_for_api)
            tools_for_api, _ = strip_pattern_and_format(tools_for_api)
            tools_for_api, _ = strip_slash_enum(tools_for_api)
        except (
            ImportError,
            TypeError,
            ValueError,
            AttributeError,
            RecursionError,
        ) as exc:
            logger.warning(
                "%s⚠️ Failed to sanitize tool schemas for xAI: %s",
                getattr(agent, "log_prefix", ""),
                exc,
            )
    ephemeral_out = _consume_ephemeral_max_output(agent)
    from agent.model_metadata import cached_codex_entry

    _, levels = cached_codex_entry(
        getattr(agent, "api_key", None), agent.base_url, agent.model
    )
    return agent._get_transport().build_kwargs(
        model=agent.model,
        messages=agent._prepare_messages_for_non_vision_model(api_messages),
        tools=tools_for_api,
        reasoning_config=reasoning_config,
        session_id=getattr(agent, "session_id", None),
        cache_scope_id=cache_scope_id,
        base_url=agent.base_url,
        catalog_reasoning_efforts=levels,
        max_tokens=_catalog_request_output(
            agent, ephemeral_out if ephemeral_out is not None else agent.max_tokens
        ),
        timeout=agent._resolved_api_call_timeout(),
        request_overrides=request_overrides,
        provider=getattr(agent, "provider", None),
        is_codex_backend=is_codex_backend,
        is_xai_responses=is_xai_responses,
        profile_reasoning=agent._endpoint_reasoning_payload()
        if endpoint.profile_reasoning
        else None,
        replay_encrypted_reasoning=bool(
            getattr(agent, "_codex_reasoning_replay_enabled", True)
        ),
        context_management=context_management,
        text_verbosity=getattr(agent, "text_verbosity", None),
    )
