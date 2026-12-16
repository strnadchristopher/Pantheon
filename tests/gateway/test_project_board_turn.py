"""A board turn through the real GatewayRunner with in-memory provider and GitHub responses."""
import asyncio
import json
import threading
import subprocess

import httpx
import pytest

from gateway import project_board_inspections
from gateway.config import GatewayConfig
from gateway.session_authority import initialize_session_authority
from gateway.session_controls import AuthorityConnection
from hermes_cli import project_pull_request, projects_db
from tests.waiting import async_wait_until


def _model_response(request, message):
    payload = json.loads(request.content)
    finish = 'tool_calls' if 'tool_calls' in message else 'stop'
    base = dict(id='synthetic-reply', created=1, model='synthetic-model')
    if payload.get('stream'):
        if 'tool_calls' in message:
            message['tool_calls'][0]['index'] = 0
        chunks = [dict(base, object='chat.completion.chunk',
                       choices=[dict(index=0, delta=delta, finish_reason=reason)])
                  for delta, reason in ((message, None), ({}, finish))]
        data = ''.join('data: ' + json.dumps(chunk) + '\n\n' for chunk in chunks) + 'data: [DONE]\n\n'
        return httpx.Response(200, headers={'Content-Type': 'text/event-stream'}, content=data)
    return httpx.Response(200, json=dict(base, object='chat.completion',
        choices=[dict(index=0, message=message, finish_reason=finish)],
        usage=dict(prompt_tokens=12, completion_tokens=6, total_tokens=18)))


@pytest.mark.asyncio
@pytest.mark.parametrize('external', [False, True], ids=['confirmed', 'external'])
@pytest.mark.usefixtures('authority_cwd_in_tmp')
async def test_real_chat_links_checks_confirms_and_observes_merge(tmp_path, monkeypatch, external):
    from gateway import run
    from hermes_constants import get_hermes_home
    workspace = tmp_path / 'synthetic-repo'
    workspace.mkdir()
    await asyncio.to_thread(subprocess.run, ['git', 'init', '--quiet', str(workspace)], check=True)
    monkeypatch.chdir(workspace)
    home = get_hermes_home()
    home.mkdir(parents=True, exist_ok=True)
    monkeypatch.setenv('OPENAI_API_KEY', 'synthetic-test-only')
    monkeypatch.setenv('OPENAI_BASE_URL', 'https://synthetic.invalid/v1')
    (home / 'config.yaml').write_text(json.dumps({
        'model': {'default': 'synthetic-model', 'provider': 'custom', 'base_url': 'https://synthetic.invalid/v1'},
        'streaming': {'enabled': False}, 'auxiliary': {'title_generation': {'enabled': False}}}))
    seen, release, writes = threading.Event(), threading.Event(), []
    stop_entered, stop_release = threading.Event(), threading.Event()
    requests = []
    clock = 0
    monkeypatch.setattr(project_board_inspections, 'monotonic', lambda: clock)
    state = dict(sha='a' * 40, base='beta', state='OPEN', check='SUCCESS', merge_state='CLEAN')

    def provider(_transport, request):
        assert request.url.host == 'synthetic.invalid'
        if request.method == 'GET':
            return httpx.Response(200, json={'data': [{'id': 'synthetic-model'}]})
        messages = json.loads(request.content)['messages']
        requests.append(messages)
        seen.set()
        if not release.wait(20):
            raise AssertionError('Synthetic provider never released')
        if 'Hold this synthetic turn' in str(messages[-1].get('content')):
            stop_entered.set()
            assert stop_release.wait(20)
        results = [m for m in messages if m.get('role') == 'tool']
        follow_up = external and any(m.get('role') == 'user' and 'Summarize the work' in str(m.get('content'))
                                     for m in messages)
        reopened = sum(m.get('role') == 'user' and 'Implement the synthetic code change' in str(m.get('content'))
                       for m in messages) > 1
        if reopened and not any(m.get('tool_call_id') == 'finish' for m in results):
            # Finished, verified work with nothing to review: the agent declares it complete.
            message = dict(role='assistant', content=None, tool_calls=[{
                'id': 'finish', 'type': 'function', 'function': {
                    'name': 'desktop_project', 'arguments': '{"action":"complete"}'}}])
        elif follow_up and not any(m.get('tool_call_id') == 'next-question' for m in results):
            message = dict(role='assistant', content=None, tool_calls=[{
                'id': 'next-question', 'type': 'function', 'function': {
                    'name': 'clarify', 'arguments': json.dumps({'questions': [
                        {'question': 'Which follow-up?', 'choices': ['Next PR', 'Summary']}]})}}])
        elif follow_up and not any(m.get('tool_call_id') == 'next-pr' for m in results):
            message = dict(role='assistant', content=None, tool_calls=[{
                'id': 'next-pr', 'type': 'function', 'function': {
                    'name': 'desktop_project', 'arguments': '{"action":"link_pr","number":8}'}}])
        elif not results and not external:
            message = dict(role='assistant', content=None, tool_calls=[{
                'id': 'question', 'type': 'function', 'function': {
                    'name': 'clarify', 'arguments': json.dumps({'questions': [
                        {'question': 'Which sample?', 'choices': ['First', 'Second']}]})}}])
        elif not any(m.get('tool_call_id') == 'configure-project' for m in results):
            message = dict(role='assistant', content=None, tool_calls=[{
                'id': 'configure-project', 'type': 'function', 'function': {
                    'name': 'desktop_project', 'arguments': '{"action":"configure","base_branch":"beta"}'}}])
        elif not any(m.get('tool_call_id') == 'link' for m in results):
            message = dict(role='assistant', content=None, tool_calls=[{
                'id': 'link', 'type': 'function', 'function': {
                    'name': 'desktop_project', 'arguments': '{"action":"link_pr","number":7}'}}])
        else:
            message = dict(role='assistant', content='Synthetic work complete')
        return _model_response(request, message)

    def github(method, path, payload):
        if method == 'PUT':
            assert path == '/repos/example/synthetic/pulls/7/merge'
            assert payload == {'sha': state['sha']}
            writes.append(payload)
            state['state'] = 'MERGED'
            return {'merged': True}
        assert (method, path) == ('POST', '/graphql')
        number = payload['variables']['number']
        assert number in {7, 8} and payload['variables'] == dict(owner='example', repo='synthetic', number=number)
        return {'data': {'repository': {'nameWithOwner': 'example/synthetic', 'defaultBranchRef': {'name': 'beta'},
            'pullRequest': {'url': f'https://github.com/example/synthetic/pull/{number}', 'number': number,
                'state': state['state'] if number == 7 else 'OPEN', 'isDraft': False, 'mergeable': 'MERGEABLE', 'mergeStateStatus': state['merge_state'],
                'reviewDecision': None, 'headRefOid': state['sha'], 'baseRefName': state['base'],
                'commits': {'nodes': [{'commit': {'oid': state['sha'], 'statusCheckRollup': {'state': state['check']}}}]}}}}}

    monkeypatch.setattr(httpx.HTTPTransport, 'handle_request', provider)
    monkeypatch.setattr(project_pull_request, '_request', github)
    monkeypatch.setattr(run, '_hermes_home', home)
    monkeypatch.setattr(run.GatewayRunner, '_VOICE_MODE_PATH', home / 'gateway_voice_mode.json')
    runner = run.GatewayRunner(GatewayConfig(sessions_dir=home / 'sessions'))
    authority = await initialize_session_authority(runner, profile_id=str(home), instance_id='synthetic')
    owner = AuthorityConnection(authority, object(), {'user_id': 'human'}, operator=True)

    async def rpc(method, **params):
        reply = await owner.dispatch({'id': 1, 'method': method, 'params': params})
        assert 'result' in reply, reply
        return reply['result']

    async def observed(predicate, what):
        async def poll():
            nonlocal clock
            clock += project_board_inspections.TTL
            current, = (await rpc('projects.board.list', project_id=pid))['cards']
            return current if predicate(current) else None
        return await async_wait_until(poll, what=what)

    try:
        with projects_db.connect_closing(home / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic', folders=[str(workspace)])
        args = dict(project_id=pid, id='code')
        await rpc('projects.board.configure', project_id=pid, repo='example/synthetic')
        created = (await rpc('projects.board.save', **args, body='Implement the synthetic code change'))['card']
        await rpc('projects.board.act', **args, action='triage', revision=created['revision'])
        await async_wait_until(seen.is_set, timeout=25, what='real agent reached the provider')
        card, = (await rpc('projects.board.list', project_id=pid))['cards']
        sid = card['session_id']
        assert card['status'] == 'running'
        assert (await rpc('session.resume', session_id=sid, include_inventory=False))['running']
        assert 'open a pull request' in json.dumps(requests[0])
        release.set()
        if not external:
            async def waiting():
                current, = (await rpc('projects.board.list', project_id=pid))['cards']
                return current if current['status'] == 'needs_you' else None
            blocked = await async_wait_until(waiting, timeout=15, what='canonical clarification')
            assert 'Which sample?' in blocked['detail']
            snap = await rpc('session.resume', session_id=sid, include_inventory=False)
            prompt, = snap['prompts']
            await rpc('clarify.respond', session_id=sid, prompt_id=prompt['prompt_id'],
                      execution_generation=prompt['execution_generation'], answer='First')
        await async_wait_until(lambda: not authority.persistence.admissions.list(session_id=sid), timeout=25,
                               what='real tool call and assistant response')
        card, = (await rpc('projects.board.list', project_id=pid))['cards']
        assert card['status'] == 'pr_open' and card['pr']['mergeable'], (card, requests[-1][-2:])
        assert (await rpc('projects.board.settings', project_id=pid))['base_branch'] == 'beta'
        state['merge_state'] = 'DIRTY'
        conflict = await observed(lambda c: 'merge conflicts' in c['detail'], 'external merge conflicts')
        assert not conflict['pr']['mergeable']
        state['merge_state'] = 'CLEAN'
        state['check'] = 'FAILURE'
        card = await observed(lambda c: 'failure' in c['detail'], 'external failing checks')
        assert not card['pr']['mergeable']
        state['check'] = 'SUCCESS'
        card = await observed(lambda c: c['pr']['mergeable'], 'external checks recovered')
        confirmed = dict(**args, revision=card['revision'], action='merge', expected_base='beta', expected_head_sha=state['sha'])
        for key, alternate in (('sha', 'b' * 40), ('base', 'other')):
            original = state[key]
            state[key] = alternate
            reply = await owner.dispatch(dict(id=2, method='projects.board.act', params=confirmed))
            assert reply['error']['data']['reason'] == 'revision_conflict' and not writes
            state[key] = original
        unprivileged = AuthorityConnection(authority, object(), {'user_id': 'human'})
        try:
            refused = await unprivileged.dispatch(dict(id=2, method='projects.board.act', params=confirmed))
            assert refused['error']['data']['reason'] == 'permission_denied' and not writes
        finally:
            await unprivileged.close()
        if external:
            state['state'] = 'CLOSED'
            closed = await observed(lambda c: c['status'] == 'needs_you', 'external close')
            assert 'closed' in closed['detail']
            state['state'] = 'MERGED'
            done = await observed(lambda c: c['status'] == 'done', 'external merge')
            assert done['pr']['detail'].startswith('merged') and not writes
        else:
            done = (await rpc('projects.board.act', **confirmed))['card']
            assert done['status'] == 'done' and writes == [{'sha': 'a' * 40}]
        # The canonical composer continues this exact session.
        await rpc('prompt.submit', session_id=sid, input_id='follow-up', text='Summarize the work')
        if external:
            question = await observed(lambda c: c['status'] == 'needs_you', 'regular follow-up needs clarification')
            assert question['pr'] is None and 'Which follow-up?' in question['detail']
            snap = await rpc('session.resume', session_id=sid, include_inventory=False)
            prompt, = snap['prompts']
            await rpc('clarify.respond', session_id=sid, prompt_id=prompt['prompt_id'],
                      execution_generation=prompt['execution_generation'], answer='Next PR')
        await async_wait_until(lambda: not authority.persistence.admissions.list(session_id=sid), what='follow-up settled')
        continued, = (await rpc('projects.board.list', project_id=pid))['cards']
        if external:
            assert continued['status'] == 'pr_open' and continued['pr']['number'] == 8
        else:
            # A clean finish with no pull request and no declared completion waits for the person.
            assert (continued['status'], continued['pr'], continued['detail']) == (
                'needs_you', None, 'Synthetic work complete'), continued
        snapshot = await rpc('session.resume', session_id=sid, include_inventory=False)
        assert any('Synthetic work complete' in str(row.get('content')) for row in snapshot['messages'])
        if not external:
            await rpc('projects.board.act', **args, revision=continued['revision'], action='retry')
            ledger = authority.persistence.admissions
            await async_wait_until(lambda: not authority._board_jobs and not ledger.list(session_id=sid),
                                   timeout=25, what='retried turn settled')
            assert any(m.get('tool_call_id') == 'finish' and '"success": true' in str(m.get('content'))
                       for m in requests[-1]), requests[-1][-2:]
            complete, = (await rpc('projects.board.list', project_id=pid))['cards']
            assert (complete['status'], complete['pr'], complete['session_id']) == ('done', None, sid)
            # Reopen is new work: the declaration is cleared and this run finishes without one.
            await rpc('projects.board.act', **args, revision=complete['revision'], action='reopen')
            await async_wait_until(lambda: not authority._board_jobs and not ledger.list(session_id=sid),
                                   timeout=25, what='reopened turn settled')
            reopened, = (await rpc('projects.board.list', project_id=pid))['cards']
            assert (reopened['status'], reopened['detail']) == ('needs_you', 'Synthetic work complete'), reopened
            await rpc('prompt.submit', session_id=sid, input_id='hold', text='Hold this synthetic turn')
            await async_wait_until(stop_entered.is_set, timeout=15, what='active turn ready to stop')
            await rpc('prompt.submit', session_id=sid, input_id='queued', text='Preserve this follow-up', queued=True)
            active, = (await rpc('projects.board.list', project_id=pid))['cards']
            assert active['status'] == 'running'
            stopped = (await rpc('projects.board.act', **args, revision=active['revision'], action='shelve'))['card']
            stop_release.set()
            await async_wait_until(lambda: [a.status for a in ledger.list(session_id=sid)] == ['queued'],
                                   timeout=20, what='stopped turn settled without consuming the follow-up')
            assert ledger.list(session_id=sid)[0].payload['text'] == 'Preserve this follow-up'
            draft = (await rpc('projects.board.save', **args, revision=stopped['revision'],
                               body='Revised unsent work after Stop'))['card']
            await owner.close()
            runner.session_store.close_all_db_handles()
            runner = run.GatewayRunner(GatewayConfig(sessions_dir=home / 'sessions'))
            authority = await initialize_session_authority(runner, profile_id=str(home), instance_id='restarted')
            owner = AuthorityConnection(authority, object(), {'user_id': 'human'}, operator=True)
            ledger = authority.persistence.admissions
            assert (await rpc('projects.board.list', project_id=pid))['cards'] == [draft]
            assert sid not in [r['session_id'] for r in (await rpc('session.list', scope='stored'))['sessions']]
            assert [row.request_id for row in ledger.list(session_id=sid)] == ['queued']
            await rpc('projects.board.act', **args, revision=draft['revision'], action='triage')
            await async_wait_until(lambda: not authority._board_jobs and not ledger.list(session_id=sid),
                                   timeout=25, what='same session resumed its FIFO')
            assert ledger.find(principal_id=owner.actor.subject, session_id=sid, request_id='queued').outcome == 'completed'
    finally:
        stop_release.set()
        release.set()
        await owner.close()
        runner.session_store.close_all_db_handles()
