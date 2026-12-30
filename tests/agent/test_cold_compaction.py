"""A long chat whose prompt cache went cold is compacted before the next message goes out (S2, Dec 21).

The hole on beta: idle compaction is opt-in (``idle_compact_after_seconds: 0``), the ratio threshold
never trips on a 1M window, and the 150k prompt cap still let up to 150k tokens go out cold. Going back
to an old long chat re-sent all of it at full price. The send now decides: certainly cold (or a moved
route or seat) and larger than ``compression.cold_compact_tokens`` -> compact first; warm -> untouched;
a compaction that fails twice -> the message is held for the user's choice.
"""
from __future__ import annotations

import time
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from agent import cold_compaction
from agent.prompt_cache_clock import CacheEvent, PROVEN
from agent.turn_context_compaction import CompactionOutcome

from tests.agent.test_idle_compaction_lock_and_guards import _prep_idle_agent, _run_prologue
from tests.fixtures.storage_seed import seed_session
from tests.gateway.fixtures.storage_handles import storage_handle

NOW = 1_000_000.0
ROUTE = ("claude-subscription-directsdk-experimental", "process://claude", "claude-opus-5-5[1m]")


def _event(sent_at: float, tier_s: int, *, route=ROUTE) -> CacheEvent:
    return CacheEvent(route=route, destination=route, route_class="anthropic_spec", requested_ttl="5m",
                      sent_at=sent_at, read_tokens=1, write_tokens=1, tier="5m" if tier_s == 300 else "1h",
                      confidence=PROVEN, reason="proven", coverage={"x": sent_at + tier_s},
                      guaranteed_until=sent_at + tier_s, estimated_until=sent_at + tier_s, session_id="S")


def _clock_agent(event, *, seat="claude-max", tokens=400_000, floor=50_000, last_compaction=0):
    """An agent shaped for the clock and the pass; ``_compress_context`` halves the history."""
    calls = []

    def compress(messages, system_message, **kwargs):
        calls.append(kwargs)
        return messages[-2:], "SYSTEM"

    agent = SimpleNamespace(
        session_id="S", provider=ROUTE[0], requested_provider=seat, base_url=ROUTE[1], model=ROUTE[2],
        api_mode="chat_completions", compression_enabled=True, compression_cold_compact_tokens=floor,
        context_compressor=SimpleNamespace(compression_count=0, last_compression_rough_tokens=last_compaction),
        _session_db=None, _prompt_cache_clock=event, _prompt_cache_clock_restored=True,
        _prompt_cache_compression_mark=0, platform="desktop", _delegate_depth=0, _compress_context=compress,
    )
    return agent, calls


def _outcome(last_row_at: float):
    history = [{"role": "user", "content": "long ago", "timestamp": last_row_at - 10},
               {"role": "assistant", "content": "answer", "timestamp": last_row_at},
               {"role": "user", "content": "a follow-up", "timestamp": NOW}]
    return CompactionOutcome(messages=history, active_system_prompt="SYSTEM", conversation_history=history[:-1],
                             current_turn_user_idx=2)


def _run(agent, out, tokens):
    with patch.object(cold_compaction, "_due_tokens", side_effect=lambda a, m, s: tokens if len(m) > 2 else 38_000), \
         patch("agent.cold_compaction.time.time", return_value=NOW), \
         patch("agent.turn_context_compaction._reanchor", return_value=1), \
         patch("agent.conversation_compression.conversation_history_after_compression", side_effect=lambda a, m, h: m[:-1]), \
         patch("agent.prompt_cache_lifecycle.edge.human_paced", return_value=True):
        cold_compaction.run(agent, out, None, "a follow-up", "task")


@pytest.mark.parametrize(("sent_ago", "tier_s"), [(301, 300), (3601, 3600)])
def test_a_cold_long_chat_is_compacted_before_the_send(sent_ago, tier_s):
    agent, calls = _clock_agent(_event(NOW - sent_ago, tier_s))
    out = _outcome(NOW - sent_ago)
    _run(agent, out, 400_000)
    assert [c["trigger"] for c in calls] == ["cache_expiry"]
    assert len(out.messages) == 2  # the request that goes out is the compacted one
    assert out.messages[1]["display_metadata"][cold_compaction.COMPACTED_KEY] == {"from": 400_000, "to": 38_000}


@pytest.mark.parametrize(("sent_ago", "tier_s"), [(200, 300), (3000, 3600)])
def test_a_warm_chat_is_sent_as_it_is(sent_ago, tier_s):
    agent, calls = _clock_agent(_event(NOW - sent_ago, tier_s))
    out = _outcome(NOW - sent_ago)
    _run(agent, out, 400_000)
    assert calls == [] and len(out.messages) == 3 and out.held is None


def test_the_absolute_floor_trips_where_a_ratio_never_would():
    """1M window: half the window is 500k, the prompt cap 150k; a cold 120k chat compacts anyway."""
    agent, calls = _clock_agent(_event(NOW - 4000, 3600))
    _run(agent, _outcome(NOW - 4000), 120_000)
    assert len(calls) == 1
    small, calls = _clock_agent(_event(NOW - 4000, 3600))
    _run(small, _outcome(NOW - 4000), 45_000)  # under the floor: a cold small chat is just sent
    assert calls == []


def test_a_seat_switch_is_a_cold_cache():
    """S1 moved the chat to another seat: that account never saw the prefix, however recent it is."""
    agent, calls = _clock_agent(_event(NOW - 10, 3600, route=("claude-1",) + ROUTE[1:]), seat="claude-max")
    _run(agent, _outcome(NOW - 10), 200_000)
    assert len(calls) == 1


def test_a_clock_from_before_seats_were_named_still_reads_warm():
    agent, calls = _clock_agent(_event(NOW - 10, 3600), seat="claude-max")
    _run(agent, _outcome(NOW - 10), 200_000)
    assert calls == []


def test_a_resumed_chat_with_no_cache_reading_uses_the_shortest_tier():
    agent, calls = _clock_agent(None)
    _run(agent, _outcome(NOW - 299), 200_000)
    assert calls == []
    agent, calls = _clock_agent(None)
    _run(agent, _outcome(NOW - 301), 200_000)
    assert len(calls) == 1


def test_a_chat_that_stays_large_after_compacting_is_not_resummarised_every_time():
    agent, calls = _clock_agent(_event(NOW - 4000, 3600), last_compaction=60_000)
    _run(agent, _outcome(NOW - 4000), 65_000)
    assert calls == []


def test_a_failed_compaction_is_tried_once_more_then_holds_the_message():
    agent, calls = _clock_agent(_event(NOW - 4000, 3600))
    agent._compress_context = lambda messages, system, **kw: calls.append(kw) or (messages, system)
    out = _outcome(NOW - 4000)
    _run(agent, out, 412_000)
    assert [c.get("bypass_cooldown") for c in calls] == [False, True]
    assert out.held == cold_compaction.Hold(412_000) and len(out.messages) == 3
    assert "about 412k tokens" in cold_compaction.held_sentence(out.held)


def test_send_anyway_and_try_again_are_one_shot_choices(tmp_path, monkeypatch):
    monkeypatch.setattr(cold_compaction, "_choices_path", lambda: tmp_path / "choices.json")
    cold_compaction.record_choice("S", cold_compaction.SEND, now=NOW)
    agent, calls = _clock_agent(_event(NOW - 4000, 3600))
    _run(agent, _outcome(NOW - 4000), 412_000)
    assert calls == []  # sent as it is, once
    _run(agent, _outcome(NOW - 4000), 412_000)
    assert len(calls) == 1  # the next cold send compacts again
    cold_compaction.record_choice("S", cold_compaction.COMPACT, now=NOW)
    warm, calls = _clock_agent(_event(NOW - 10, 3600))
    _run(warm, _outcome(NOW - 10), 412_000)
    assert [c["force"] for c in calls] == [True]  # "Try compacting again" compacts even a warm chat
    assert cold_compaction.take_choice("S", now=NOW) is None
    cold_compaction.record_choice("S", cold_compaction.SEND, now=NOW)
    assert cold_compaction.take_choice("S", now=NOW + 601) is None  # a stale choice never applies


def test_machine_paced_and_disabled_runs_keep_their_behaviour():
    agent, calls = _clock_agent(_event(NOW - 4000, 3600), floor=0)
    _run(agent, _outcome(NOW - 4000), 400_000)
    assert calls == []
    agent, calls = _clock_agent(_event(NOW - 4000, 3600))
    with patch("agent.prompt_cache_lifecycle.edge.human_paced", return_value=False):
        cold_compaction.run(agent, _outcome(NOW - 4000), None, "x", "task")
    assert calls == []


def test_the_held_turn_reports_a_retryable_failure_with_its_size():
    from agent.error_surface import build_error_surface_from_result
    surface = build_error_surface_from_result({"failed": True, "failure_reason": cold_compaction.HELD_REASON,
                                               "error": "held", "cold_tokens": 412_000})
    assert surface["kind"] == "compaction_held" and surface["tokens"] == 412_000 and surface["retryable"]
    assert "412k" in surface["sentence"]


def test_a_real_turn_prologue_compacts_a_cold_chat_on_the_compression_route(tmp_path: Path):
    db = storage_handle(tmp_path)
    seed_session(db, "COLD", "cli")
    agent = _prep_idle_agent(db, "COLD", idle_after=0)
    agent.compression_cold_compact_tokens = 50_000
    agent.context_compressor.emit_automatic_compaction_status = False
    history = [{"role": "user" if i % 2 == 0 else "assistant", "content": f"m{i}",
                "timestamp": time.time() - 7200 - (20 - i)} for i in range(20)]
    _run_prologue(agent, history, rough_tokens=400_000)
    assert agent.context_compressor.compress.called  # summarised by the compressor's own (aux) route
    agent2 = _prep_idle_agent(db, "COLD", idle_after=0)
    agent2.compression_cold_compact_tokens = 50_000
    recent = [{**row, "timestamp": time.time() - 30} for row in history]
    _run_prologue(agent2, recent, rough_tokens=400_000)
    agent2.context_compressor.compress.assert_not_called()  # warm by the transcript: untouched
