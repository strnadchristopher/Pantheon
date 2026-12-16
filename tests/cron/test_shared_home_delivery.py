"""Scheduler output reaches shared Home only after the real quiet/attention gates."""
from cron import delivery_queue, executions, jobs, routine_outcomes, routine_store, scheduler
from cron.home_delivery import attention_text


def test_attention_uses_full_agent_result_and_effective_profile_preferences(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    job = {'id': 'review', 'execution_id': 'fire-1'}
    text = 'Packaging needs review.\n\n' + 'Evidence from the agent. ' * 30
    assert attention_text(tmp_path, job, text) == text
    for quiet in ('[SILENT]', 'NO_REPLY', 'No changes detected.', 'All clear.', ''):
        assert attention_text(tmp_path, job, quiet) is None
    assert attention_text(tmp_path, dict(job, no_agent=True), text) is None
    for notify in ('off', 'failures'):
        with routine_store.ledger(tmp_path, write=True) as conn:
            routine_store.set_notify(conn, job['id'], notify)
        assert attention_text(tmp_path, job, text) is None
        expected = text if notify == 'failures' else None
        assert attention_text(tmp_path, job, text, failure=text) == expected
    with routine_store.ledger(tmp_path, write=True) as conn:
        routine_store.set_notify(conn, job['id'], 'changes')
    routine_store.record(tmp_path, job['id'], 'previous-fire', routine_outcomes.classify(True, text))
    assert attention_text(tmp_path, job, text) is None


def test_scheduler_queues_attention_even_without_an_external_route(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    text = 'The packaging routine found a failing check.'
    def run_job(job, **_kwargs):
        job['_run_session_id'] = 'packaging-run'
        return True, 'audit output', text, None
    monkeypatch.setattr(scheduler, 'run_job', run_job)
    job = jobs.create_job(prompt='synthetic review', schedule='every 1h', deliver='local')
    scheduler.run_one_job(job)
    execution = executions.latest_execution(job['id'])
    assert delivery_queue.get_status(execution['id'])['status'] == 'pending'
    delivered = []
    monkeypatch.setattr('gateway.session_home.deliver_attention',
                        lambda home, queued, content: delivered.append((home, queued, content)))
    scheduler.drain_delivery_queue({}, None)
    assert delivered == [(tmp_path, {'execution_id': execution['id'], 'id': job['id'],
                                     'session_id': 'packaging-run'}, text)]
    scheduler.drain_delivery_queue({}, None)
    assert len(delivered) == 1


def test_quiet_runs_never_queue_home_or_emit_chat_noise(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    for response in ('[SILENT]', 'No changes detected.'):
        monkeypatch.setattr(scheduler, 'run_job', lambda job, **kw: (True, 'audit', response, None))
        job = jobs.create_job(prompt='synthetic quiet check', schedule='every 1h', deliver='local')
        scheduler.run_one_job(job)
        execution = executions.latest_execution(job['id'])
        assert delivery_queue.get_status(execution['id']) is None


def test_home_failure_preserves_the_existing_external_delivery_lane(tmp_path, monkeypatch):
    from cron import scheduler_delivery
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    def unavailable(*args):
        raise RuntimeError('synthetic Home failure')
    monkeypatch.setattr('gateway.session_home.deliver_attention', unavailable)
    # A local-chat target stands in for the existing outward path without any network.
    monkeypatch.setattr(scheduler_delivery, '_resolve_delivery_targets',
                        lambda *a, **kw: [{'platform': 'local', 'chat_id': 'other-chat', 'thread_id': None}])
    sent = []
    monkeypatch.setattr('gateway.session_cron.deliver_to_local_chat',
                        lambda home, sid, text, **kw: sent.append(sid))
    job = jobs.create_job(prompt='synthetic review', schedule='every 1h', deliver='origin')
    job.update(execution_id='fire-1', _home_attention='Needs review')
    delivery_queue.enqueue('fire-1', job, 'Needs review')
    scheduler.drain_delivery_queue({}, None)
    assert sent == ['other-chat']
    assert delivery_queue.get_status('fire-1')['status'] == 'delivered'
    home = []
    monkeypatch.setattr('gateway.session_home.deliver_attention',
                        lambda _home, queued, content: home.append((queued['execution_id'], content)))
    scheduler.drain_delivery_queue({}, None)
    assert sent == ['other-chat']
    assert home == [('fire-1', 'Needs review')]


def test_quiet_local_origin_cannot_bypass_home_suppression(tmp_path, monkeypatch):
    from cron.home_delivery import deliver_local_result
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    monkeypatch.setattr('gateway.session_home.is_home_session', lambda home, sid: sid == 'home')
    def unexpected_send(*args, **kwargs):
        raise AssertionError('quiet cron text reached Home through a legacy local note')
    monkeypatch.setattr('gateway.session_cron.deliver_to_local_chat', unexpected_send)
    assert deliver_local_result('home', 'No changes.') is None
