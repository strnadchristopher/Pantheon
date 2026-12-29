"""The execution stamp on published events marks exactly one claimed, unsettled execution."""
import json
from pathlib import Path

import pytest

# The frames the shipped Electron Desktop's execution-authority fence tests replay, frozen at its last Pantheon
# release (upstream apps/desktop/src/lib/execution-authority.frames.json at 08997eec179).
FIXTURE = Path(__file__).resolve().parents[2] / 'tests' / 'fixtures' / 'legacy_desktop' / 'execution-authority.frames-08997eec.json'
# Profile-wide pushes: no replay sequence or execution stamp.
PUSH = ('session.latest', 'active_chats.changed')


def _projection(frames):
    return [(f['params']['type'], f['params'].get('authority_epoch'), f['params'].get('execution_generation'),
             f['params']['payload'].get('running'), f['params']['seq']) for f in frames
            if f['params']['type'] not in PUSH]


@pytest.mark.asyncio
async def test_settled_execution_stops_stamping_idle_mutations_and_desktop_fixture_matches(tmp_path, monkeypatch):
    from tests.gateway.fixtures.execution_frames_capture import capture
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    captured = await capture(tmp_path)
    for label in ('epoch1', 'epoch2'):
        epoch = captured[label]['authority_epoch']
        frames = [f for f in captured[label]['frames'] if f['params']['type'] not in PUSH]
        assert frames[0]['params']['type'] == 'session.info' and 'authority_epoch' not in frames[0]['params'], \
            'queued pending was stamped before any claim'
        claimed = frames[1:]
        assert [f['params']['type'] for f in claimed][:1] == ['message.start']
        assert [(f['params']['type'], f['params']['payload'].get('running')) for f in claimed[-2:]] == [
            ('message.complete', None), ('session.info', False)], 'the idle snapshot preceded the completion'
        assert all(f['params']['authority_epoch'] == epoch for f in claimed)
        assert len({f['params']['execution_generation'] for f in claimed}) == 1
    idle = [f for f in captured['epoch2']['idle_mutation_frames'] if f['params']['type'] not in PUSH]
    assert [f['params']['type'] for f in idle] == ['session.updated']
    assert not {'authority_epoch', 'execution_generation', 'admission_id'} & set(idle[0]['params']), \
        'a settled execution kept stamping later idle mutations'
    # Installed Electron builds were tested against this exact server output; the backend must keep producing it.
    committed = json.loads(FIXTURE.read_text(encoding='utf-8'))
    for label in ('epoch1', 'epoch2'):
        assert _projection(committed[label]['frames']) == _projection(captured[label]['frames'])
    assert _projection(committed['epoch2']['idle_mutation_frames']) == _projection(idle)


def test_native_resume_stream_projection_stops_at_the_snapshot_watermark():
    from gateway.session_events import SessionEvents

    stream = SessionEvents()
    execution = {"execution_generation": 8}
    for kind, payload in (
        ("message.start", {}),
        ("message.delta", {"text": "🙂", "offset": 0}),
        ("message.delta", {"text": " first", "offset": 2}),
    ):
        stream.publish("session", payload, event_type=kind, execution=execution)
    epoch, sequence = stream.watermark()
    stream.publish("session", {"text": "🙂 first"}, event_type="message.interim", execution=execution)
    stream.publish("session", {"text": "final", "offset": 0}, event_type="message.delta", execution=execution)

    assert stream.stream_text_at(epoch, sequence, 8) == "🙂 first"
    assert stream.stream_text_at(epoch, sequence + 2, 8) == "final"
    assert stream.stream_text_at(epoch, sequence, 9) is None
