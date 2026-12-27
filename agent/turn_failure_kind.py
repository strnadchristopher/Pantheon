"""Why a turn failed, as one machine-readable ``kind`` and one human sentence (G4).

``agent/error_surface.py`` describes a failure by its layer and the classifier's code; a client still
had to know dozens of codes to say anything useful, and a failure with no classified reason reached
the phone as a bare "turn failed". Every surface now also carries:

``kind``
    One of :data:`KINDS`. Stable: clients switch on it.
``sentence``
    One plain sentence that says what happened and what fixes it, without slash commands (a phone
    has none) and without provider jargon. Clients show it as is.

Never raises: describing a failure must not break the path that reports it.
"""
from __future__ import annotations

import logging
import time
from datetime import datetime
from typing import Any, Mapping, Optional

KINDS = ('subscription_exhausted', 'auth_expired', 'rate_limited', 'network', 'model_unavailable',
         'gateway_restarting', 'cancelled', 'internal', 'compaction_held')

logger = logging.getLogger(__name__)


def _token_count(tokens: int) -> str:
    """``38k``, ``412k``, ``1.2M``: a size as people say it."""
    if tokens >= 999_500:
        return f'{tokens / 1_000_000:.1f}'.removesuffix('.0') + 'M'
    return f'{round(tokens / 1000)}k' if tokens >= 1000 else str(tokens)

_SUBSCRIPTION = {'billing', 'billing_unverified', 'usage_window', 'free_plan_limit', 'model_entitlement',
                 'long_context_tier'}
_AUTH = {'auth', 'auth_permanent', 'launch_credentials_unavailable'}
_RATE = {'rate_limit', 'upstream_rate_limit'}
_MODEL = {'model_not_found', 'invalid_provider', 'region_blocked', 'upstream_blocked', 'overloaded',
          'provider_policy_blocked', 'data_policy_denied', 'local_runtime_unavailable', 'incomplete_response',
          'server_error', 'empty_response', 'invalid_response', 'truncated'}
_NETWORK = {'timeout', 'ssl_cert_verification', 'stream_drop', 'gateway_connection', 'host_error'}
_RESTART = {'interpreter_shutdown', 'runtime_draining', 'gateway_restarting', 'storage_unavailable'}
_CANCELLED = {'cancelled', 'interrupted', 'stopped'}


def kind_of(surface: Optional[Mapping[str, Any]]) -> str:
    """The :data:`KINDS` member for an error surface (``None``: nothing known, ``internal``)."""
    if not isinstance(surface, Mapping):
        return 'internal'
    code = str(surface.get('code') or '')
    layer = str(surface.get('layer') or '')
    if surface.get('kind') in KINDS:
        return str(surface['kind'])
    if code in _CANCELLED:
        return 'cancelled'
    if code in _RESTART:
        return 'gateway_restarting'
    if code in _SUBSCRIPTION or layer == 'billing':
        return 'subscription_exhausted'
    if code in _AUTH or layer == 'auth':
        return 'auth_expired'
    if code in _RATE:
        return 'rate_limited'
    if code in _NETWORK or layer in ('streaming', 'endpoint'):
        return 'network'
    if code in _MODEL:
        return 'model_unavailable'
    return 'internal'


def _until(resets_at: Any, now: Optional[float] = None) -> Optional[str]:
    """``"until 3:40 PM"`` (or ``"until Monday at 3:40 PM"``) for a future reset time, else None."""
    if not isinstance(resets_at, (int, float)) or isinstance(resets_at, bool) or resets_at <= 0:
        return None
    now = time.time() if now is None else now
    if resets_at <= now:
        return None
    moment = datetime.fromtimestamp(resets_at)
    clock = moment.strftime('%I:%M %p').lstrip('0')
    return f'until {clock}' if resets_at - now < 20 * 3600 else f"until {moment.strftime('%A')} at {clock}"


def _who(surface: Mapping[str, Any], label: Optional[str]) -> str:
    if label:
        return label
    provider = str(surface.get('provider') or '')
    if not provider:
        return 'The model'
    try:
        from hermes_cli.fork_subscriptions import DEEPSEEK_ROUTE, LABELS, OPENAI_ROUTE
        if provider == DEEPSEEK_ROUTE:
            return 'DeepSeek'
        if provider in LABELS or provider == OPENAI_ROUTE:
            return LABELS.get(provider) or 'OpenAI'
    except Exception:  # not a fork build: fall through to the upstream provider labels
        logger.debug('fork subscription labels unavailable for %s', provider, exc_info=True)
    try:
        from agent.turn_failure_copy import provider_label_for
        return provider_label_for(provider) or provider
    except Exception:  # health: allow BLE001 -- the slug is still a name
        return provider


def sentence_for(kind: str, surface: Optional[Mapping[str, Any]] = None, *, label: Optional[str] = None,
                 now: Optional[float] = None) -> str:
    """One plain sentence for *kind*; *label* names the login ("Claude Max") when the caller knows it."""
    surface = surface if isinstance(surface, Mapping) else {}
    who = _who(surface, label)
    until = _until(surface.get('resets_at'), now)
    code = str(surface.get('code') or '')
    if kind == 'subscription_exhausted':
        if code == 'model_entitlement':
            return f"{who} can't use this model on its current plan. Try another subscription or model."
        return f"{who} has used up its limit{' ' + until if until else ''}. Try another subscription."
    if kind == 'auth_expired':
        return f'{who} is signed out. Sign in again in Settings, or try another subscription.'
    if kind == 'rate_limited':
        if until:
            return f'{who} is rate limited {until}. Wait, or try another subscription.'
        return f'{who} is rate limited right now. Wait a minute or try another subscription.'
    if kind == 'network':
        if surface.get('layer') == 'endpoint':
            return f"Couldn't reach {who}'s server. Check that it is running, then try again."
        return f'The connection to {who} dropped before the reply finished. Try again.'
    if kind == 'model_unavailable':
        if code == 'overloaded':
            return f'{who} is overloaded right now. Try again in a minute or pick another model.'
        if code in ('empty_response', 'invalid_response', 'truncated', 'incomplete_response'):
            return f'{who} sent back an unusable reply. Try again or pick another model.'
        return f"{who} isn't available for this chat right now. Pick another model."
    if kind == 'compaction_held':
        tokens = surface.get('tokens')
        size = f' (about {_token_count(tokens)} tokens)' if isinstance(tokens, int) and tokens > 0 else ''
        return (f"This chat is long and its cache has gone cold, and compacting it didn't work{size}. "
                "Your message is waiting: send it as it is, or try compacting again.")
    if kind == 'gateway_restarting':
        return 'Pantheon restarted while this was running. Send it again.'
    if kind == 'cancelled':
        return 'Stopped before it finished.'
    message = surface.get('message')
    if isinstance(message, str) and message.strip() and len(message) <= 200 and '\n' not in message.strip():
        return message.strip()
    return 'Something went wrong on this computer while running the turn. Try again.'


def describe(surface: Optional[Mapping[str, Any]], *, label: Optional[str] = None) -> dict:
    """*surface* with ``kind`` and ``sentence`` set (a new dict; ``None`` builds an ``internal`` one)."""
    try:
        out = dict(surface) if isinstance(surface, Mapping) else {'layer': 'gateway', 'code': 'unknown',
                                                                    'retryable': True}
        kind = kind_of(out)
        out['kind'] = kind
        out['sentence'] = sentence_for(kind, out, label=label)
        return out
    except Exception:  # health: allow BLE001 -- never break the error path
        return {**(dict(surface) if isinstance(surface, Mapping) else {}), 'kind': 'internal',
                'sentence': 'Something went wrong while running the turn. Try again.'}
