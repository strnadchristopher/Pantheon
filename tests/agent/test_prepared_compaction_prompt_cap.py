"""The absolute prompt cap (``compression.max_prompt_tokens``) and ``compression.prepare_ahead`` work together.

Pantheon caps every route's prompt at ``max_prompt_tokens`` (default 150000) regardless of how large the model's
window is, and ``prepare_ahead`` is on by default. The cap is what lowers the compressor's trigger on a big
window, so the prepared pass must start in the band below the CAP (not below the far-away percentage trigger),
and the compaction the cap fires must splice that prepared summary instead of writing a second one.
"""
from __future__ import annotations

from unittest.mock import patch

from agent import prepared_compaction as pc
from agent.prepared_compaction import PreparedCompaction
from tests.agent.test_prepared_compaction import _StubCompressor, _agent, _messages, _summary_row

CAP = 20000
BIG_WINDOW = 1_000_000


def _capped_compressor() -> _StubCompressor:
    with patch("agent.context_compressor.get_model_context_length", return_value=BIG_WINDOW):
        cc = _StubCompressor(
            model="test/model", protect_first_n=3, protect_last_n=5, quiet_mode=True, max_prompt_tokens=CAP,
        )
    cc.calls, cc.gate, cc.stream_progress, cc.read_seconds, cc.after_read = [], None, False, 0.0, None
    cc._session_id = "S1"
    cc.prepared_compaction = PreparedCompaction()
    return cc


def test_cap_sets_the_trigger_far_below_the_percentage_trigger():
    cc = _capped_compressor()
    assert cc.threshold_tokens <= CAP < BIG_WINDOW // 2


def test_prepared_pass_starts_in_the_band_below_the_cap_and_the_cap_compaction_splices_it():
    cc = _capped_compressor()
    msgs = _messages(30)
    near_cap = int(cc.threshold_tokens * 0.95)  # inside the prepare band, ~19x below the percentage trigger
    assert near_cap < BIG_WINDOW // 2 * (1 - pc.PREPARE_BAND_RATIO)

    thread = pc.maybe_prepare(_agent(cc, near_cap), msgs, origin="turn-end")
    assert thread is not None, "the band follows the capped trigger, so a pass starts"
    thread.join(5.0)
    assert [c["worker"] for c in cc.calls] == [True]

    # The cap fires the compaction: the prompt reaches max_prompt_tokens.
    events = []
    with patch.object(pc, "_record", side_effect=lambda event, **dims: events.append(event)):
        assert cc.should_compress(CAP)
        compressed = cc.compress(msgs, current_tokens=CAP)

    assert [c["worker"] for c in cc.calls] == [True]  # no second, inline summary
    assert "Summary v1" in _summary_row(compressed)["content"]
    assert "used" in events


def test_below_the_band_no_pass_starts_even_with_prepare_ahead_on():
    cc = _capped_compressor()
    far_below = int(cc.threshold_tokens * (1 - pc.PREPARE_BAND_RATIO)) - 1
    assert pc.maybe_prepare(_agent(cc, far_below), _messages(30), origin="turn-end") is None
    assert cc.calls == []
