"""Subagent pre-warm pool (bounded per profile and config/toolset fingerprint).

Safely prepares warm child building blocks in background threads without
publishing phantom DB sessions, holding idle credential leases, or mutating
the parent's global ``tools.schemas._last_resolved_tool_names``.
"""

from __future__ import annotations

import contextlib
import contextvars
import json
import logging
import os
import threading
import time
import uuid
from dataclasses import dataclass
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Callable, Dict, Iterator, Optional

from agent.daemon_pool import DaemonThreadPoolExecutor
from agent.subagents import config as subagent_config

logger = logging.getLogger(__name__)

_DEFAULT_PREWARM_COUNT = 2
_MAX_BUCKETS_PER_PROFILE = 4
_MAX_CONTEXT_CACHE_ENTRIES = 32
_SCRUBBED_SECRET_KEYS = frozenset({
    "api_key", "apikey", "token", "access_token", "refresh_token", "secret", "password", "authorization",
})

_POOL_LOCK = threading.Lock()
_POOLS: dict[tuple[str, tuple], list["PrewarmedChildSlot"]] = {}
_INFLIGHT: dict[tuple[str, tuple], int] = {}
_DEFERRED_REFILL_TIMERS: dict[tuple[str, tuple], tuple[threading.Timer, "PrewarmSpec", int, int]] = {}
_EXECUTOR_LOCK = threading.Lock()
_EXECUTOR: Optional[DaemonThreadPoolExecutor] = None
_ACTIVE_FUTURES: set[Any] = set()
_POOL_EPOCH: int = 0

_CONTEXT_CACHE_LOCK = threading.Lock()
_CONTEXT_FILES_CACHE: dict[tuple, str] = {}

_ACTIVE_PREWARM_SLOT: contextvars.ContextVar[Optional["PrewarmedChildSlot"]] = contextvars.ContextVar(
    "hermes_active_prewarm_slot", default=None,
)

_MODULES_WARMED = False
_MODULES_WARM_LOCK = threading.Lock()


def _clone_json_like(value: Any) -> Any:
    """Fast structural clone for JSON-shaped dicts/lists (no shared mutable containers)."""
    if isinstance(value, dict):
        return {k: _clone_json_like(v) if isinstance(v, (dict, list)) else v for k, v in value.items()}
    if isinstance(value, list):
        return [_clone_json_like(v) if isinstance(v, (dict, list)) else v for v in value]
    return value


def _scrub_nonsecret_cfg(value: Any) -> Any:
    """Deep-copy config structures while stripping any inline credential keys from idle slots."""
    if isinstance(value, dict):
        return {
            k: _scrub_nonsecret_cfg(v)
            for k, v in value.items()
            if str(k).lower() not in _SCRUBBED_SECRET_KEYS
        }
    if isinstance(value, list):
        return [_scrub_nonsecret_cfg(v) for v in value]
    return value


def _profile_home_key(profile_home: Any) -> str:
    from hermes_constants import get_hermes_home
    target = profile_home if isinstance(profile_home, (str, Path)) else get_hermes_home()
    return str(Path(target).expanduser().resolve())


@contextlib.contextmanager
def _profile_prewarm_scope(profile_home_key: str) -> Iterator[None]:
    """Bind the target profile directory without loading/hydrating secrets or credential pools."""
    from hermes_constants import (
        get_hermes_home, hermes_home_key, reset_hermes_home_override, set_hermes_home_override,
    )
    if hermes_home_key(profile_home_key) == hermes_home_key(get_hermes_home()):
        yield
        return
    token = set_hermes_home_override(profile_home_key)
    try:
        yield
    finally:
        reset_hermes_home_override(token)


def _config_file_signature(profile_home_key: str) -> Any:
    try:
        from hermes_cli.config_backend import config_version
        return config_version(Path(profile_home_key) / "config.yaml")
    except Exception:
        return None


def _delegation_cfg_digest(cfg: Any) -> str:
    if not isinstance(cfg, dict) or not cfg:
        return "{}"
    scrubbed = _scrub_nonsecret_cfg(cfg)
    try:
        return json.dumps(scrubbed, sort_keys=True, default=str)
    except Exception:
        return repr(sorted((str(k), str(v)) for k, v in scrubbed.items()))


def _warm_runtime_modules() -> None:
    """Eagerly import heavy subagent/turn runtime modules on background worker threads."""
    global _MODULES_WARMED
    if _MODULES_WARMED:
        return
    with _MODULES_WARM_LOCK:
        if _MODULES_WARMED:
            return
        for mod_name in (
            "run_agent",
            "agent.agent_init",
            "agent.conversation_loop",
            "agent.turn_api_call",
            "agent.turn_request_builder",
            "agent.turn_context",
            "agent.turn_finalizer",
            "agent.turn_preamble",
            "agent.context_compressor",
            "agent.model_metadata",
            "agent.prompt_builder",
            "agent.relay_llm",
            "agent.system_prompt",
            "agent.turn_facade",
            "agent.environment_probe",
            "hermes_cli.lifecycle",
            "hermes_cli.observability.relay_shared_metrics",
            "tools.schemas",
            "tools.calls",
            "tools.file_state",
            "agent.subagents.child_run",
        ):
            try:
                __import__(mod_name)
            except Exception:
                logger.debug("Prewarm import skipped for %s", mod_name, exc_info=True)
        try:
            from tools.registry import discover_builtin_tools
            discover_builtin_tools()
        except Exception:
            logger.debug("Prewarm builtin tool discovery skipped", exc_info=True)
        try:
            from hermes_cli.plugins import discover_plugins
            discover_plugins()
        except Exception:
            logger.debug("Prewarm plugin discovery skipped", exc_info=True)
        try:
            from agent.environment_probe import get_environment_probe_line
            get_environment_probe_line()
        except Exception:
            logger.debug("Prewarm environment probe skipped", exc_info=True)
        _MODULES_WARMED = True


@dataclass(frozen=True)
class PrewarmSpec:
    """Non-secret recipe describing one target child configuration to prewarm."""

    profile_home_key: str
    fingerprint: tuple
    enabled_toolsets: Optional[tuple[str, ...]]
    raw_disabled_toolsets: tuple[str, ...]
    effective_role: str
    child_depth: int
    max_spawn_depth: int
    provider: str
    model: str
    base_url: str
    api_mode: str
    requested_provider: str
    cwd: Optional[str] = None
    skip_memory: bool = True
    oneshot_ctx: bool = False
    gateway_inline_ctx: bool = False


@dataclass
class PrewarmedChildSlot:
    """Safe-to-precompute child state (zero secrets, zero credential leases, zero DB rows)."""

    slot_id: str
    profile_home_key: str
    fingerprint: tuple
    created_at: float
    pool_epoch: int
    registry_generation: int
    check_fn_epoch: Any
    config_sig: Any
    enabled_toolsets: Optional[tuple[str, ...]]
    tools: list[dict[str, Any]]
    valid_tool_names: frozenset[str]
    raw_disabled_toolsets: tuple[str, ...]
    effective_disabled_toolsets: tuple[str, ...]
    tool_snapshot_generation: int
    tool_snapshot_selection: Any
    delegation_backend: Any
    kanban_worker_guidance: str
    agent_cfg: dict[str, Any]
    custom_providers: Any
    config_context_length: Optional[int]
    resolved_model_context_length: Optional[int]
    model_cfg: dict[str, Any]
    httpx_verify: Any
    keepalive_http_factory: Callable[..., Any]

    def clone_tools(self) -> tuple[list[dict[str, Any]], set[str]]:
        # Shallow list copy matches tools.schemas.get_tool_definitions() semantics (agent appends memory/LCM tools
        # only to the outer list); nested schema dicts stay shared and read-only across leases.
        return list(self.tools), set(self.valid_tool_names)


@contextlib.contextmanager
def bind_active_prewarm_slot(slot: Optional[PrewarmedChildSlot]) -> Iterator[None]:
    """Bind a leased ``PrewarmedChildSlot`` for ``init_agent`` consumption."""
    if slot is None:
        yield
        return
    token = _ACTIVE_PREWARM_SLOT.set(slot)
    try:
        yield
    finally:
        _ACTIVE_PREWARM_SLOT.reset(token)


def get_active_prewarm_slot() -> Optional[PrewarmedChildSlot]:
    return _ACTIVE_PREWARM_SLOT.get()


def build_prewarm_spec(
    *,
    profile_home: Any = None,
    enabled_toolsets: Optional[list[str]] = None,
    disabled_toolsets: Optional[list[str]] = None,
    effective_role: str = "leaf",
    child_depth: int = 1,
    max_spawn_depth: int = 1,
    provider: str = "",
    model: str = "",
    base_url: str = "",
    api_mode: str = "",
    requested_provider: str = "",
    cwd: Optional[str] = None,
    skip_memory: bool = True,
    delegation_cfg: Optional[dict[str, Any]] = None,
) -> PrewarmSpec:
    """Build the profile-scoped fingerprint and non-secret spec for a child configuration."""
    home_key = _profile_home_key(profile_home)
    with _profile_prewarm_scope(home_key):
        from agent.oneshot_footprint import is_single_query_session
        from agent.subagents.config import _GATEWAY_DELEGATION_INLINE
        from terminal_backends.hosted_scope import hosted_scope
        from tools.registry import check_fn_cache_epoch, registry

        cfg = delegation_cfg if isinstance(delegation_cfg, dict) else subagent_config._load_config()
        enabled_key = tuple(enabled_toolsets) if enabled_toolsets is not None else None
        disabled_key = tuple(disabled_toolsets or ())
        oneshot_ctx = bool(is_single_query_session())
        gateway_inline_ctx = bool(_GATEWAY_DELEGATION_INLINE.get())
        norm_provider = str(provider or "").strip().lower()
        norm_req_provider = str(requested_provider or norm_provider).strip().lower()
        norm_model = str(model or "").strip()
        norm_base_url = str(base_url or "").strip().rstrip("/")
        norm_api_mode = str(api_mode or "").strip().lower()

        cfg_sig = _config_file_signature(home_key)
        reg_gen = int(registry._generation)
        reg_scope = registry.current_scope_key()
        fn_epoch = check_fn_cache_epoch()
        kanban = bool(os.environ.get("HERMES_KANBAN_TASK"))
        hosted = hosted_scope() is not None
        deleg_digest = _delegation_cfg_digest(cfg)

    fingerprint = (
        home_key,
        enabled_key,
        disabled_key,
        effective_role,
        int(child_depth),
        int(max_spawn_depth),
        norm_provider,
        norm_model,
        norm_base_url,
        norm_api_mode,
        norm_req_provider,
        bool(skip_memory),
        oneshot_ctx,
        gateway_inline_ctx,
        kanban,
        hosted,
        reg_gen,
        reg_scope,
        fn_epoch,
        cfg_sig,
        deleg_digest,
    )
    return PrewarmSpec(
        profile_home_key=home_key,
        fingerprint=fingerprint,
        enabled_toolsets=enabled_key,
        raw_disabled_toolsets=disabled_key,
        effective_role=effective_role,
        child_depth=int(child_depth),
        max_spawn_depth=int(max_spawn_depth),
        provider=norm_provider,
        model=norm_model,
        base_url=norm_base_url,
        api_mode=norm_api_mode,
        requested_provider=norm_req_provider,
        cwd=cwd,
        skip_memory=bool(skip_memory),
        oneshot_ctx=oneshot_ctx,
        gateway_inline_ctx=gateway_inline_ctx,
    )


def _is_slot_valid(slot: PrewarmedChildSlot, current_epoch: int) -> bool:
    if slot.pool_epoch != current_epoch:
        return False
    try:
        from tools.registry import check_fn_cache_epoch, registry
        if slot.registry_generation != int(registry._generation):
            return False
        if slot.check_fn_epoch != check_fn_cache_epoch():
            return False
        if slot.config_sig != _config_file_signature(slot.profile_home_key):
            return False
    except Exception:
        return False
    return True


def _context_files_stat_sig(cwd_path: Path) -> tuple:
    """Fast stat-only signature over candidate workspace context files (no content reads)."""
    entries: list[tuple[str, int, int]] = []

    def _stat_one(p: Path) -> None:
        try:
            st = p.stat()
            entries.append((str(p), int(st.st_mtime_ns), int(st.st_size)))
        except OSError:
            pass

    current = cwd_path
    parents: list[Path] = []
    while True:
        parents.append(current)
        if (current / ".git").exists() or current.parent == current:
            break
        current = current.parent

    for d in parents:
        for name in (".hermes.md", "HERMES.md", "AGENTS.override.md", "AGENTS.md", "agents.md"):
            _stat_one(d / name)
        git_marker = d / ".git"
        if git_marker.exists():
            _stat_one(git_marker)

    for name in ("CLAUDE.md", "claude.md", ".cursorrules"):
        _stat_one(cwd_path / name)
    rules_dir = cwd_path / ".cursor" / "rules"
    if rules_dir.is_dir():
        _stat_one(rules_dir)
        try:
            for item in sorted(rules_dir.glob("*.mdc")):
                _stat_one(item)
        except OSError:
            pass
    return tuple(entries)


def get_cached_context_files_prompt(
    cwd: Optional[str] = None,
    *,
    skip_soul: bool = False,
    context_length: Optional[int] = None,
    allow_install_tree_fallback: bool = False,
    profile_home: Any = None,
) -> str:
    """Cached ``build_context_files_prompt`` keyed by ``(profile, cwd, stat_sig)``."""
    from agent.prompt_builder import _context_cwd_path, build_context_files_prompt
    from agent.safe_worker_policy import safe_worker_enabled
    from tools.context import host_feature_enabled

    if safe_worker_enabled() or not host_feature_enabled("context_files"):
        return ""
    cwd_path = _context_cwd_path(cwd)
    home_key = _profile_home_key(profile_home)
    stat_sig = _context_files_stat_sig(cwd_path) if cwd_path is not None else ()
    cache_key = (
        home_key,
        str(cwd_path) if cwd_path is not None else None,
        bool(skip_soul),
        context_length,
        bool(allow_install_tree_fallback),
        stat_sig,
    )
    with _CONTEXT_CACHE_LOCK:
        cached = _CONTEXT_FILES_CACHE.get(cache_key)
    if cached is not None:
        return cached

    prompt_text = build_context_files_prompt(
        cwd=cwd,
        skip_soul=skip_soul,
        context_length=context_length,
        allow_install_tree_fallback=allow_install_tree_fallback,
    )
    with _CONTEXT_CACHE_LOCK:
        if cache_key not in _CONTEXT_FILES_CACHE and len(_CONTEXT_FILES_CACHE) >= _MAX_CONTEXT_CACHE_ENTRIES:
            try:
                _CONTEXT_FILES_CACHE.pop(next(iter(_CONTEXT_FILES_CACHE)))
            except StopIteration:
                pass
        _CONTEXT_FILES_CACHE[cache_key] = prompt_text
    return prompt_text


_DISCOVERED_PROFILES_LOCK = threading.Lock()
_DISCOVERED_PROFILES: set[tuple[str, int]] = set()


def _ensure_profile_discovery(profile_home_key: str, epoch: int) -> None:
    key = (profile_home_key, epoch)
    with _DISCOVERED_PROFILES_LOCK:
        if key in _DISCOVERED_PROFILES:
            return
    from hermes_cli.left_core_migration import recover_at_startup
    from hermes_cli.plugins import discover_plugins
    with contextlib.suppress(Exception):
        recover_at_startup()
    with contextlib.suppress(Exception):
        discover_plugins()
    with _DISCOVERED_PROFILES_LOCK:
        _DISCOVERED_PROFILES.add(key)


def _build_slot(spec: PrewarmSpec, expected_epoch: int) -> Optional[PrewarmedChildSlot]:
    """Construct one ``PrewarmedChildSlot`` completely inside the bound profile scope."""
    with _POOL_LOCK:
        if expected_epoch != _POOL_EPOCH:
            return None

    _warm_runtime_modules()

    with _profile_prewarm_scope(spec.profile_home_key):
        from agent.delegation_backends import saved_backend
        from agent.delegation_context import delegated_child_context, owned_kanban_task
        from agent.prompt_builder import KANBAN_GUIDANCE
        from agent.ssl_verify import resolve_httpx_verify
        from agent.process_bootstrap import build_keepalive_http_client
        from hermes_cli.config import (
            get_compatible_custom_providers, get_custom_provider_context_length, load_config_readonly,
        )
        from tools import schemas as tool_schemas
        from tools.registry import check_fn_cache_epoch, registry
        from tools.toolsets import agent_tool_surface, session_disabled_toolsets, tool_selection_key

        _ensure_profile_discovery(spec.profile_home_key, expected_epoch)

        enabled_list = list(spec.enabled_toolsets) if spec.enabled_toolsets is not None else None
        raw_disabled = list(spec.raw_disabled_toolsets)
        effective_disabled = session_disabled_toolsets(raw_disabled, "subagent", oneshot=False)
        snapshot_gen = int(registry._generation)
        fn_epoch = check_fn_cache_epoch()
        cfg_sig = _config_file_signature(spec.profile_home_key)
        snapshot_sel = tool_selection_key(enabled_list, effective_disabled)
        deleg_backend = saved_backend()

        stub_agent = SimpleNamespace(
            platform="subagent",
            side_agent=True,
            enabled_toolsets=enabled_list,
            disabled_toolsets=effective_disabled,
            _delegation_inline=spec.gateway_inline_ctx,
            _oneshot_footprint=spec.oneshot_ctx,
        )
        with delegated_child_context(), tool_schemas.suppress_last_resolved_tool_names_update():
            raw_defs = tool_schemas.get_tool_definitions(
                enabled_toolsets=enabled_list,
                disabled_toolsets=effective_disabled,
                quiet_mode=True,
            ) or []
            surface_tools = agent_tool_surface(stub_agent, raw_defs)

        cloned_tools = _clone_json_like(surface_tools)
        valid_names = frozenset(t["function"]["name"] for t in cloned_tools)
        kanban_guidance = KANBAN_GUIDANCE if owned_kanban_task() and "kanban_show" in valid_names else ""

        try:
            loaded_cfg = load_config_readonly()
        except Exception:
            loaded_cfg = {}
        safe_cfg = _scrub_nonsecret_cfg(loaded_cfg if isinstance(loaded_cfg, dict) else {})
        custom_providers = _scrub_nonsecret_cfg(get_compatible_custom_providers(safe_cfg))

        # Pre-resolve non-secret model context length & model_cfg.
        model_cfg = safe_cfg.get("model") if isinstance(safe_cfg.get("model"), dict) else {}
        config_ctx_len = None
        raw_cfg_ctx = model_cfg.get("context_length")
        if isinstance(raw_cfg_ctx, int) and not isinstance(raw_cfg_ctx, bool) and raw_cfg_ctx > 0:
            config_ctx_len = raw_cfg_ctx
        elif spec.model and spec.base_url and custom_providers:
            with contextlib.suppress(Exception):
                cp_ctx = get_custom_provider_context_length(
                    model=spec.model, base_url=spec.base_url, custom_providers=custom_providers,
                )
                if cp_ctx:
                    config_ctx_len = int(cp_ctx)

        resolved_model_ctx = config_ctx_len
        if resolved_model_ctx is None and spec.model:
            # Resolve ONLY from local disk cache / hardcoded defaults while idle (never network probes).
            with contextlib.suppress(Exception):
                from agent.model_metadata import (
                    DEFAULT_CONTEXT_LENGTHS,
                    _config_override_context_length,
                    _longest_key_match,
                    get_cached_context_length,
                )
                resolved_model_ctx = _config_override_context_length(
                    spec.model, spec.base_url, spec.provider, custom_providers,
                )
                if resolved_model_ctx is None and spec.base_url:
                    resolved_model_ctx = get_cached_context_length(spec.model, spec.base_url)
                if resolved_model_ctx is None:
                    hit = _longest_key_match(DEFAULT_CONTEXT_LENGTHS, spec.model.lower())
                    if hit:
                        resolved_model_ctx = hit[1]

        # Pre-resolve TLS verification policy and keepalive client factory (no live sockets held).
        httpx_verify = True
        with contextlib.suppress(Exception):
            httpx_verify = resolve_httpx_verify(base_url=str(spec.base_url or ""))

        if spec.cwd:
            with contextlib.suppress(Exception):
                get_cached_context_files_prompt(
                    cwd=spec.cwd,
                    skip_soul=True,
                    profile_home=spec.profile_home_key,
                )

    return PrewarmedChildSlot(
        slot_id=f"pw-{uuid.uuid4().hex[:10]}",
        profile_home_key=spec.profile_home_key,
        fingerprint=spec.fingerprint,
        created_at=time.monotonic(),
        pool_epoch=expected_epoch,
        registry_generation=snapshot_gen,
        check_fn_epoch=fn_epoch,
        config_sig=cfg_sig,
        enabled_toolsets=spec.enabled_toolsets,
        tools=cloned_tools,
        valid_tool_names=valid_names,
        raw_disabled_toolsets=tuple(raw_disabled),
        effective_disabled_toolsets=tuple(effective_disabled or ()),
        tool_snapshot_generation=snapshot_gen,
        tool_snapshot_selection=snapshot_sel,
        delegation_backend=deleg_backend,
        kanban_worker_guidance=kanban_guidance,
        agent_cfg=safe_cfg,
        custom_providers=custom_providers,
        config_context_length=config_ctx_len,
        resolved_model_context_length=resolved_model_ctx,
        model_cfg=model_cfg,
        httpx_verify=httpx_verify,
        keepalive_http_factory=build_keepalive_http_client,
    )


def _get_executor() -> DaemonThreadPoolExecutor:
    global _EXECUTOR
    with _EXECUTOR_LOCK:
        if _EXECUTOR is None:
            _EXECUTOR = DaemonThreadPoolExecutor(max_workers=2, thread_name_prefix="hermes-subagent-prewarm")
        return _EXECUTOR


def _evict_excess_buckets_locked(profile_home_key: str, keep_key: tuple[str, tuple]) -> None:
    profile_keys = [k for k in _POOLS if k[0] == profile_home_key and k != keep_key]
    while len(profile_keys) >= _MAX_BUCKETS_PER_PROFILE:
        victim = profile_keys.pop(0)
        _POOLS.pop(victim, None)


def _run_fill_task(spec: PrewarmSpec, key: tuple[str, tuple], expected_epoch: int) -> None:
    try:
        slot = _build_slot(spec, expected_epoch)
        if slot is None:
            return
        with _POOL_LOCK:
            if expected_epoch != _POOL_EPOCH or not _is_slot_valid(slot, _POOL_EPOCH):
                return
            if not subagent_config._get_prewarm_enabled():
                return
            target_count = subagent_config._get_prewarm_count()
            bucket = _POOLS.setdefault(key, [])
            if len(bucket) < target_count:
                bucket.append(slot)
                _evict_excess_buckets_locked(spec.profile_home_key, key)
    except Exception:
        logger.debug("Subagent prewarm slot build skipped", exc_info=True)
    finally:
        with _POOL_LOCK:
            cur = _INFLIGHT.get(key, 0)
            if cur <= 1:
                _INFLIGHT.pop(key, None)
            else:
                _INFLIGHT[key] = cur - 1


def _schedule_fill(spec: PrewarmSpec, *, target_count: Optional[int] = None) -> int:
    """Enqueue background warm builds so ready + inflight equals *target_count*."""
    if not subagent_config._get_prewarm_enabled():
        return 0
    desired = subagent_config._get_prewarm_count() if target_count is None else max(0, int(target_count))
    if desired <= 0:
        return 0

    key = (spec.profile_home_key, spec.fingerprint)
    to_spawn = 0
    with _POOL_LOCK:
        epoch = _POOL_EPOCH
        bucket = _POOLS.get(key, [])
        if bucket:
            bucket = [s for s in bucket if _is_slot_valid(s, epoch)]
            if bucket:
                _POOLS[key] = bucket
            else:
                _POOLS.pop(key, None)
        # Drop any stale buckets for this same profile whose keys are no longer live.
        for other_key in list(_POOLS):
            if other_key[0] == spec.profile_home_key and other_key != key:
                live = [s for s in _POOLS[other_key] if _is_slot_valid(s, epoch)]
                if live:
                    _POOLS[other_key] = live
                else:
                    _POOLS.pop(other_key, None)
        ready = len(bucket)
        inflight = _INFLIGHT.get(key, 0)
        missing = desired - (ready + inflight)
        if missing > 0:
            to_spawn = missing
            _INFLIGHT[key] = inflight + missing

    if to_spawn <= 0:
        return 0
    executor = _get_executor()
    for _ in range(to_spawn):
        try:
            fut = executor.submit(_run_fill_task, spec, key, epoch)
            with _POOL_LOCK:
                _ACTIVE_FUTURES.add(fut)
            fut.add_done_callback(_on_future_done)
        except Exception:
            with _POOL_LOCK:
                cur = _INFLIGHT.get(key, 0)
                if cur <= 1:
                    _INFLIGHT.pop(key, None)
                else:
                    _INFLIGHT[key] = cur - 1
    return to_spawn


def _on_future_done(fut: Any) -> None:
    with _POOL_LOCK:
        _ACTIVE_FUTURES.discard(fut)


def ensure_prewarmed(spec: PrewarmSpec, *, count: Optional[int] = None) -> int:
    """Schedule background warm-up up to ``count`` (default ``delegation.prewarm_count``)."""
    return _schedule_fill(spec, target_count=count)


def _cancel_deferred_refills_locked(profile_home_key: Optional[str] = None) -> None:
    for k in list(_DEFERRED_REFILL_TIMERS):
        if profile_home_key is None or k[0] == profile_home_key:
            timer, _spec, _desired, _ep = _DEFERRED_REFILL_TIMERS.pop(k)
            with contextlib.suppress(Exception):
                timer.cancel()


def _schedule_deferred_refill(spec: PrewarmSpec, target_count: int, delay_s: float = 0.05) -> None:
    """Schedule background refill slightly after the active child's critical launch window
    to avoid GIL contention during AIAgent initialization and first-request setup."""
    key = (spec.profile_home_key, spec.fingerprint)
    with _POOL_LOCK:
        epoch = _POOL_EPOCH
        existing = _DEFERRED_REFILL_TIMERS.pop(key, None)
        if existing is not None:
            with contextlib.suppress(Exception):
                existing[0].cancel()

        def _fire() -> None:
            with _POOL_LOCK:
                entry = _DEFERRED_REFILL_TIMERS.get(key)
                if entry is None or entry[3] != epoch:
                    return
                _DEFERRED_REFILL_TIMERS.pop(key, None)
            if _POOL_EPOCH == epoch:
                _schedule_fill(spec, target_count=target_count)

        timer = threading.Timer(delay_s, _fire)
        timer.daemon = True
        _DEFERRED_REFILL_TIMERS[key] = (timer, spec, target_count, epoch)
        timer.start()


def acquire_prewarmed_slot(spec: PrewarmSpec) -> Optional[PrewarmedChildSlot]:
    """Exclusively lease one valid warm slot matching *spec*, and refill asynchronously."""
    if not subagent_config._get_prewarm_enabled():
        return None
    target_count = subagent_config._get_prewarm_count()
    if target_count <= 0:
        return None

    key = (spec.profile_home_key, spec.fingerprint)
    leased: Optional[PrewarmedChildSlot] = None
    with _POOL_LOCK:
        epoch = _POOL_EPOCH
        bucket = _POOLS.get(key)
        if bucket:
            while bucket:
                candidate = bucket.pop(0)
                if _is_slot_valid(candidate, epoch):
                    leased = candidate
                    break
            if not bucket:
                _POOLS.pop(key, None)

    if leased is not None:
        _schedule_deferred_refill(spec, target_count=target_count)
    else:
        _schedule_fill(spec, target_count=target_count)
    return leased


def invalidate_prewarm_pool(profile_home: Any = None) -> int:
    """Invalidate cached warm slots and context-file cache for one profile or all profiles."""
    global _POOL_EPOCH
    dropped = 0
    if profile_home is None:
        with _POOL_LOCK:
            _POOL_EPOCH += 1
            _cancel_deferred_refills_locked(None)
            for bucket in _POOLS.values():
                dropped += len(bucket)
            _POOLS.clear()
        with _DISCOVERED_PROFILES_LOCK:
            _DISCOVERED_PROFILES.clear()
        with _CONTEXT_CACHE_LOCK:
            _CONTEXT_FILES_CACHE.clear()
        return dropped

    home_key = _profile_home_key(profile_home)
    with _POOL_LOCK:
        _cancel_deferred_refills_locked(home_key)
        for key in list(_POOLS):
            if key[0] == home_key:
                dropped += len(_POOLS.pop(key))
    with _DISCOVERED_PROFILES_LOCK:
        for dkey in list(_DISCOVERED_PROFILES):
            if dkey[0] == home_key:
                _DISCOVERED_PROFILES.discard(dkey)
    with _CONTEXT_CACHE_LOCK:
        for ckey in list(_CONTEXT_FILES_CACHE):
            if ckey[0] == home_key:
                _CONTEXT_FILES_CACHE.pop(ckey, None)
    return dropped


def wait_for_idle_prewarm(timeout: float = 5.0) -> bool:
    """Wait until all queued/deferred background prewarm tasks complete (for tests & benchmarks)."""
    # Flush any deferred refill timers immediately so tests/benchmarks never wait on timer delay.
    flushed: list[tuple[PrewarmSpec, int, int]] = []
    with _POOL_LOCK:
        current_epoch = _POOL_EPOCH
        for key in list(_DEFERRED_REFILL_TIMERS):
            timer, spec, desired, ep = _DEFERRED_REFILL_TIMERS.pop(key)
            with contextlib.suppress(Exception):
                timer.cancel()
            if ep == current_epoch:
                flushed.append((spec, desired, ep))
    for spec, desired, ep in flushed:
        if _POOL_EPOCH == ep:
            _schedule_fill(spec, target_count=desired)

    deadline = time.monotonic() + max(0.0, float(timeout))
    while True:
        with _POOL_LOCK:
            futures = list(_ACTIVE_FUTURES)
            inflight = sum(_INFLIGHT.values())
        if not futures and inflight == 0:
            return True
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return False
        for fut in futures:
            try:
                fut.result(timeout=min(0.1, max(0.001, remaining)))
            except Exception:
                pass
        if not futures:
            time.sleep(min(0.01, max(0.001, remaining)))


def pool_stats(profile_home: Any = None) -> dict[str, Any]:
    """Snapshot counts for tests/diagnostics without returning slot objects."""
    target_home = _profile_home_key(profile_home) if profile_home is not None else None
    with _POOL_LOCK:
        ready = 0
        buckets = 0
        for key, bucket in _POOLS.items():
            if target_home is None or key[0] == target_home:
                buckets += 1
                ready += len(bucket)
        inflight = sum(
            v for key, v in _INFLIGHT.items()
            if target_home is None or key[0] == target_home
        )
        return {"ready": ready, "buckets": buckets, "inflight": inflight, "epoch": _POOL_EPOCH}


def shutdown_prewarm_pool() -> None:
    """Clear all pooled slots and shut down background prewarm executor."""
    global _EXECUTOR
    invalidate_prewarm_pool(profile_home=None)
    with _EXECUTOR_LOCK:
        ex = _EXECUTOR
        _EXECUTOR = None
    if ex is not None:
        try:
            ex.shutdown(wait=False, cancel_futures=True)
        except Exception:
            pass


def prewarm_for_parent(parent_agent: Any) -> int:
    """Schedule background prewarming of 2 default child slots for a delegating parent."""
    if parent_agent is None or not subagent_config._get_prewarm_enabled():
        return 0
    child_depth = int(getattr(parent_agent, "_delegate_depth", 0) or 0) + 1
    max_spawn = subagent_config._get_max_spawn_depth()
    if child_depth > max_spawn:
        return 0
    if not subagent_config.is_parent_delegation_prewarm_eligible(parent_agent):
        return 0
    effective_role = "orchestrator" if subagent_config._get_orchestrator_enabled() and child_depth < max_spawn else "leaf"
    from agent.subagents.toolsets import _resolve_child_toolsets
    from agent.subagents.progress import _resolve_workspace_hint
    from agent.conversation_compression_checkpoint import checkpoint_required_from_config

    deleg_cfg = subagent_config._load_config()
    override_provider = str(deleg_cfg.get("provider") or "").strip() or None
    override_model = str(deleg_cfg.get("model") or "").strip() or None
    override_base_url = str(deleg_cfg.get("base_url") or "").strip() or None
    override_api_mode = str(deleg_cfg.get("api_mode") or "").strip().lower() or None

    provider = override_provider or str(getattr(parent_agent, "provider", "") or "")
    model = override_model or str(getattr(parent_agent, "model", "") or "")
    base_url = override_base_url or ("" if override_provider else str(getattr(parent_agent, "base_url", "") or ""))
    api_mode = override_api_mode or (str(getattr(parent_agent, "api_mode", "") or "") if not override_provider else "")
    requested_provider = (
        provider if (override_provider or override_base_url)
        else str(getattr(parent_agent, "requested_provider", None) or provider)
    )
    child_toolsets, child_disabled_toolsets = _resolve_child_toolsets(parent_agent, None, effective_role)
    profile_home = getattr(parent_agent, "_delegate_profile_home", None)
    spec = build_prewarm_spec(
        profile_home=profile_home,
        enabled_toolsets=child_toolsets,
        disabled_toolsets=child_disabled_toolsets,
        effective_role=effective_role,
        child_depth=child_depth,
        max_spawn_depth=max_spawn,
        provider=provider,
        model=model,
        base_url=base_url,
        api_mode=api_mode,
        requested_provider=requested_provider,
        cwd=_resolve_workspace_hint(parent_agent),
        skip_memory=not checkpoint_required_from_config(),
        delegation_cfg=deleg_cfg,
    )
    return ensure_prewarmed(spec)
