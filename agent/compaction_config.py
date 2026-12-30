"""Token limits shared by agent construction and live profile settings."""

from typing import Any

from hermes_cli.config import cfg_get
from hermes_cli.config_defaults import DEFAULT_CONFIG


def parse_config_int(raw: Any, default: int) -> int:
    """YAML booleans and fractional floats are not token counts."""
    if isinstance(raw, bool):
        return default
    if isinstance(raw, int):
        return raw
    if isinstance(raw, float):
        return int(raw) if raw.is_integer() else default
    try:
        return int(str(raw).strip())
    except (TypeError, ValueError):
        return default


def max_prompt_tokens_from_config(cfg: dict[str, Any]) -> int:
    default = DEFAULT_CONFIG["compression"]["max_prompt_tokens"]
    return max(0, parse_config_int(cfg_get(cfg, "compression", "max_prompt_tokens"), default))


def apply_live_prompt_cap(agent, cfg):
    """Adopt a profile cap at a turn boundary without rebuilding the cached prompt."""
    cap = max_prompt_tokens_from_config(cfg)
    if getattr(agent, "compression_max_prompt_tokens", None) == cap:
        return
    agent.compression_max_prompt_tokens = cap
    from agent.context_compressor import ContextCompressor
    compressor = getattr(agent, "context_compressor", None)
    if isinstance(compressor, ContextCompressor):
        compressor.max_prompt_tokens = cap or None
        compressor._threshold_tokens = compressor._tail_token_budget = compressor._max_summary_tokens = None


def prompt_cap_reached(agent, tokens):
    cap = getattr(agent, "compression_max_prompt_tokens", 0)
    return type(cap) is int and 0 < cap <= tokens


def cap_overrides_deferral(agent, engine, tokens):
    """The cap beats "wait for real usage", except right after a compaction or a restored native checkpoint:
    that estimate can be opaque ciphertext, so the provider prices one request first."""
    return getattr(engine, "awaiting_real_usage_after_compression", False) is not True and prompt_cap_reached(agent, tokens)


def should_compact(agent, engine, tokens, *, ignore_cooldown=False):
    """``ignore_cooldown`` (provider-proven overflow) keeps the gate open through a summary cooldown or
    rapid-refill pause, for engines whose ``should_compress`` accepts it."""
    from agent.context_compressor_summary import accepts_keyword_argument
    if ignore_cooldown and accepts_keyword_argument(engine.should_compress, "ignore_cooldown"):
        if engine.should_compress(tokens, ignore_cooldown=True):
            return True
    elif engine.should_compress(tokens):
        return True
    # A plugin can choose an earlier trigger and report reasons to defer.
    from agent.context_engine import ContextEngine
    from agent.context_compressor import ContextCompressor
    return (
        prompt_cap_reached(agent, tokens)
        and isinstance(engine, ContextEngine)
        and not isinstance(engine, ContextCompressor)
        and not engine.should_compress_info(tokens)[1]
    )


def compact_trigger(agent, engine):
    trigger = getattr(engine, "threshold_tokens", 0)
    cap = getattr(agent, "compression_max_prompt_tokens", 0)
    if type(cap) is int and cap > 0:
        return min(trigger, cap) if type(trigger) is int and trigger > 0 else cap
    return trigger
