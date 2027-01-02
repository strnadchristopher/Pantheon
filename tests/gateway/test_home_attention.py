"""Oracle's attention list (``home_attention``) through the canonical gateway: grouping, asks, the
person's choices about the feed, answers that are safe to repeat, the change push, and compatibility."""
import asyncio
import json
import threading
import time
from types import SimpleNamespace

import pytest

from approval import gate
from approval.gateway_wait import _ApprovalEntry
from gateway import session_home_attention as attention, session_home_dispatch as dispatch, session_waiting
from gateway.session_features import FEATURES
from gateway.session_local import create_local_session
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import _resume, _viewer, synthetic_owner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')

PR = {'number': 41, 'url': 'https://github.com/acme/app/pull/41', 'repo': 'acme/app', 'base': 'main',
      'head_sha': 'c' * 40, 'mergeable': True, 'detail': 'open, clean, checks: success'}


def _card(db, env, pid, cid, status, *, session=None, at=None, detail=None, pr=None, dismissed=None, title=None):
    at = at or project_board.now()
    db.execute('''INSERT INTO project_cards(project_id,id,owner,session_id,body,title,status,detail,pr,created_at,
                  moved_at,dismissed_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)''',
               (pid, cid, env.owner.subject, session, title or cid, title or cid, status, detail,
                json.dumps(pr) if pr else None, at, at, dismissed))


def _chat(env, request_id, **params):
    return create_local_session(env.authority, env.owner, {'source': 'gui', 'request_id': request_id,
                                                           'model': 'fixture', **params}).session_id


def _owner(monkeypatch, env):
    for module in (attention, dispatch):
        monkeypatch.setattr(module, 'host_owner_subject', lambda: env.owner.subject)


def _rows(result, group):
    found = next(item for item in result['groups'] if item['key'] == group)
    return [(project['name'], [row['title'] for row in project['rows']]) for project in found['projects']]


def _row(result, key):
    for group in result['groups']:
        for project in group['projects']:
            for row in project['rows']:
                if row['key'] == key:
                    return group['key'], row
    return None, None


def _clarify(env, sid, generation, prompt_id, choices, *, multi=False, question='Which icon set should ship?'):
    prompt = SimpleNamespace(clarify_id=prompt_id, question=question, choices=choices,
                             multi_select=multi, event=threading.Event())
    env.authority.sessions[sid].controls.register_clarify(sid, generation, prompt)
    return prompt


def _approval(env, sid, generation, route, request_id, command='rm -rf build'):
    entry = _ApprovalEntry({'command': command, 'description': 'Delete the build folder before packaging',
                            'request_id': request_id})
    gate._gateway_queues.setdefault(route, []).append(entry)
    env.authority.sessions[sid].controls.register(sid, route, generation, entry.data)
    return entry


@pytest.mark.asyncio
async def test_attention_groups_every_kind_of_session_by_state_then_project(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        home = (await _resume(env.viewer))['session_id']
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            second = projects_db.create_project(db, name='Atlas')
        running_task = _chat(env, 'task-running', project_id=env.pid)
        review_task = _chat(env, 'task-review', project_id=env.pid)
        loose = _chat(env, 'loose-question')
        busy = _chat(env, 'loose-busy')
        now = project_board.now()
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            _card(db, env, env.pid, 'review', 'needs_you', session=review_task, detail='Report ready: both icon sets are MIT licensed.', at=now - 50)
            _card(db, env, env.pid, 'running', 'running', session=running_task, at=now - 40)
            _card(db, env, second, 'pr', 'pr_open', pr=PR, at=now - 30, title='Add dark theme tokens')
            _card(db, env, second, 'shipped', 'done', detail='Added the export button.', at=now - 20,
                  pr=dict(PR, detail='merged, clean, checks: success'))
            _card(db, env, second, 'ancient', 'done', at=now - 3 * 24 * 3600)
            _card(db, env, second, 'later', 'todo')
            _card(db, env, second, 'gone', 'done', dismissed=now)
        env.authority.executing[loose] = 7
        _clarify(env, loose, 7, 'q-icons', ['Outline', 'Filled'])
        env.authority.executing[busy] = 3
        env.authority.executing[running_task] = 5
        env.authority.__dict__.setdefault('_latest_actions', {})[busy] = ('Editing workspace.rs', time.time(), 0)

        assert 'home_attention' in FEATURES
        result = await rpc(env.viewer, 'home.attention')
        assert [group['label'] for group in result['groups']] == ['Needs You', 'In Progress', 'Done']
        assert _rows(result, 'needs_you') == [('Sample project', ['review']), ('No project', ['Untitled chat'])]
        assert _rows(result, 'running')[-1][0] == 'No project'
        assert {name for name, _ in _rows(result, 'running')} == {'Sample project', 'No project'}
        assert _rows(result, 'done') == [('Atlas', ['shipped', 'Add dark theme tokens'])], 'old, dismissed and To Do cards stay out'
        assert all(_row(result, sid)[0] != 'done' for sid in (home,)) and _row(result, home) == (None, None)

        group, question = _row(result, loose)
        assert group == 'needs_you' and question['line'] == 'Which icon set should ship?'
        assert question['ask']['kind'] == 'clarify' and [c['id'] for c in question['ask']['choices']] == ['Outline', 'Filled']
        assert question['ask']['execution_generation'] == 7 and question['kind'] == 'chat'
        group, working = _row(result, busy)
        assert group == 'running' and working['line'] == 'Editing workspace.rs' and working['line_kind'] == 'action'
        group, pr = _row(result, 'card:pr')
        assert pr['line'] == 'PR #41 is ready to merge' and pr['ask']['pr']['checks'] == 'passing'
        assert pr['review'] == {'kind': 'pr', 'target': PR['url'], 'label': 'PR #41'}
        assert pr['card']['revision'] >= 1 and pr['dismissible']  # clears the feed row, never the pull request
        group, review = _row(result, review_task)
        assert review['ask']['kind'] == 'review' and review['line'].startswith('Report ready')
        group, done = _row(result, 'card:shipped')
        assert done['line'] == 'Added the export button. · Merged PR #41' and done['dismissible']
        counts = {group['key']: group['count'] for group in result['groups']}
        assert counts == {'needs_you': 2, 'running': 2, 'done': 2}

        again = await rpc(env.viewer, 'home.attention', if_none_match=result['revision'])
        assert again['not_modified'] and again['groups'] == []

        # A prompt on a board task's running turn makes the task need the person, with the approval's choices.
        _approval(env, running_task, 5, 'route-running', 'appr-1')
        result = await rpc(env.viewer, 'home.attention')
        group, task = _row(result, running_task)
        assert group == 'needs_you' and task['line'] == 'Delete the build folder before packaging'
        assert [c['id'] for c in task['ask']['choices']] == ['once', 'deny', 'session', 'always']
        assert [c['label'] for c in task['ask']['choices']][:2] == ['Approve', 'Deny']
        assert task['card']['id'] == 'running'


@pytest.mark.asyncio
async def test_every_group_lists_its_rows_newest_first(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        now = project_board.now()
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            second = projects_db.create_project(db, name='Atlas')
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            for status in ('needs_you', 'running', 'done'):
                for pid, name in ((env.pid, 'sample'), (second, 'atlas')):
                    # Written out of order; the two ties go by key.
                    for age, card in ((30, 'tie-b'), (90, 'old'), (30, 'tie-a'), (10, 'new')):
                        _card(db, env, pid, f'{status}:{name}:{card}', status, detail='Report ready.', at=now - age)

        result = await rpc(env.viewer, 'home.attention')
        for group in result['groups']:
            shown = [(project['name'], [row['card']['id'].rsplit(':', 1)[-1] for row in project['rows']])
                     for project in group['projects']]
            newest_first = ['new', 'tie-a', 'tie-b', 'old']
            assert shown == [('Atlas', newest_first), ('Sample project', newest_first)], group['key']

        # Over the cap, an old ask still outlives newer work.
        monkeypatch.setattr(attention, 'ROWS_MAX', 9)
        counts = {group['key']: group['count'] for group in (await rpc(env.viewer, 'home.attention'))['groups']}
        assert counts == {'needs_you': 8, 'running': 1, 'done': 0}


@pytest.mark.asyncio
async def test_a_long_ask_reaches_the_person_whole_beside_every_other_row(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        asking, approving, busy = (_chat(env, name) for name in ('long-ask', 'long-command', 'busy'))
        for sid in (asking, approving, busy):
            env.authority.executing[sid] = 1
        question = 'word ' * 119 + 'ship?'
        choice = 'c' * 180
        command = 'echo ' + 'x' * 595
        assert len(question) == len(command) == 600
        _clarify(env, asking, 1, 'q-long', [choice, 'No'], question=question)
        _approval(env, approving, 1, 'route-long', 'a-long', command=command)
        try:
            result = await rpc(env.viewer, 'home.attention')
        finally:
            gate._gateway_queues.pop('route-long', None)
        group, row = _row(result, asking)
        assert group == 'needs_you' and row['line'] == question
        assert row['ask']['choices'][0]['label'] == choice
        assert _row(result, approving)[1]['ask']['command'] == command
        assert _row(result, busy)[0] == 'running'


@pytest.mark.asyncio
async def test_first_seen_times_survive_a_restart_and_are_pruned(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        busy, asking, gone = (_chat(env, name) for name in ('busy', 'asking', 'gone'))
        clock = SimpleNamespace(now=1_800_000_000.0)
        monkeypatch.setattr(attention, 'time', SimpleNamespace(time=lambda: clock.now))

        def stored():
            saved = env.store.state_meta.get('home_attention.since.v1')
            return {sid for sid, _, _ in json.loads(saved or '[]')}

        async def restart():
            # A stopping gateway joins its tracked writes.
            if saving := getattr(env.authority.__dict__.get('_attention_since'), 'saving', None):
                await saving
            for name in [name for name in env.authority.__dict__ if name.startswith('_attention_since')]:
                del env.authority.__dict__[name]
            env.authority.executing.clear()

        def resume():
            env.authority.executing.update({busy: 1, asking: 1})

        async def since(*sids):
            result = await rpc(env.viewer, 'home.attention')
            return [_row(result, sid)[1]['since'] for sid in sids]

        resume()
        env.authority.executing[gone] = 1
        _clarify(env, asking, 1, 'q-1', ['Yes', 'No'])
        first = clock.now
        assert await since(busy, asking, gone) == [first] * 3
        await restart()
        clock.now += 30
        # The first read after a restart can come before any turn is back.
        assert _row(await rpc(env.viewer, 'home.attention'), busy) == (None, None)
        resume()
        clock.now += 30
        assert await since(busy, asking) == [first, first]
        assert stored() == {busy, asking, gone}
        # A turn that never came back is forgotten, and starts over if it runs again.
        clock.now += attention.SINCE_GRACE
        assert await since(busy, asking) == [first, first]
        await async_wait_until(lambda: stored() == {busy, asking})
        env.authority.executing[gone] = 2
        assert await since(busy, gone) == [first, clock.now]
        # Once seen, a row that ends is pruned at once, as before.
        del env.authority.executing[busy]
        await rpc(env.viewer, 'home.attention')
        env.authority.executing[busy] = 2
        clock.now += 1
        assert await since(busy) == [clock.now]


@pytest.mark.asyncio
async def test_the_main_chat_is_a_row_only_while_an_approval_in_it_needs_the_person(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        home = (await _resume(env.viewer))['session_id']
        env.store.sessions.set_archived(home, True)
        env.authority.executing[home] = 4
        assert _row(await rpc(env.viewer, 'home.attention'), home) == (None, None), 'an ordinary turn is no row'

        entry = _approval(env, home, 4, 'route-home', 'appr-home')
        group, row = _row(await rpc(env.viewer, 'home.attention'), home)
        assert group == 'needs_you' and row['waiting_on'] == 'approval' and row['ask']['prompt_id'] == 'appr-home'
        answered = await rpc(env.viewer, 'home.attention.answer', session_id=home, execution_generation=4,
                             prompt_id='appr-home', kind='approval', choice='once')
        assert answered['status'] == 'resolved' and entry.result == 'once'
        assert _row(await rpc(env.viewer, 'home.attention'), home) == (None, None)

        # One that ran out stays until it is dealt with, and grants nothing.
        lapsed = _approval(env, home, 4, 'route-home-2', 'appr-late')
        prompt = dict(env.authority.sessions[home].controls.pending['appr-late'][1])
        gate._gateway_queues.pop('route-home-2')
        session_waiting.timed_out(env.authority, home, prompt)
        for running in (True, False):
            if not running:
                env.authority.executing.pop(home)
            group, row = _row(await rpc(env.viewer, 'home.attention'), home)
            assert group == 'needs_you' and row['waiting_on'] == 'approval_timeout'
        assert await rpc(env.viewer, 'approval.missed', session_id=home, prompt_id='appr-late',
                         action='dismiss') == {'status': 'dismissed'}
        assert _row(await rpc(env.viewer, 'home.attention'), home) == (None, None) and lapsed.result is None


@pytest.mark.asyncio
async def test_answers_are_safe_to_repeat_and_when_answered_elsewhere(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        await _resume(env.viewer)
        sid = _chat(env, 'needs-approval')
        env.authority.executing[sid] = 2
        entry = _approval(env, sid, 2, 'route-a', 'appr-a')
        params = dict(session_id=sid, execution_generation=2, prompt_id='appr-a', kind='approval')
        bad = await env.viewer.dispatch({'id': 3, 'method': 'home.attention.answer', 'params': {**params, 'choice': 'yes'}})
        assert bad['error']['data']['reason'] == 'invalid_params'
        first = await rpc(env.viewer, 'home.attention.answer', **params, choice='once')
        assert first == {'status': 'resolved', 'prompt_id': 'appr-a'} and entry.event.is_set()
        assert await rpc(env.viewer, 'home.attention.answer', **params, choice='once') == {
            'status': 'already_resolved', 'prompt_id': 'appr-a'}

        # A question answered in its own chat first: the list's answer changes nothing.
        prompt = _clarify(env, sid, 2, 'q-a', ['A', 'B'])
        from approval.clarify_gateway import resolve_gateway_clarify
        resolve_gateway_clarify('q-a', 'A')
        prompt.event.set()
        late = await rpc(env.viewer, 'home.attention.answer', session_id=sid, execution_generation=2,
                         prompt_id='q-a', kind='clarify', answer='B')
        assert late['status'] == 'already_resolved'
        # A turn that already ended: nothing to answer.
        env.authority.executing.pop(sid)
        ended = await rpc(env.viewer, 'home.attention.answer', **params, choice='deny')
        assert ended['status'] == 'already_resolved'
        assert (await rpc(env.viewer, 'home.attention'))['groups'][0]['count'] == 0


@pytest.mark.asyncio
async def test_folds_and_dismissals_hold_across_reads_clients_and_a_new_finish(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        await _resume(env.viewer)
        now = project_board.now()
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            _card(db, env, env.pid, 'one', 'done', detail='First result', at=now - 10)
            _card(db, env, env.pid, 'two', 'done', detail='Second result', at=now - 5)
        result = await rpc(env.viewer, 'home.attention')
        _, one = _row(result, 'card:one')
        _, two = _row(result, 'card:two')
        assert [title for _, titles in _rows(result, 'done') for title in titles] == ['two', 'one'], 'newest first'
        assert await rpc(env.viewer, 'home.attention.dismiss', rows=[{'key': one['key'], 'since': one['since']}]) == {
            'dismissed': 1}
        # Twice is the same as once.
        await rpc(env.viewer, 'home.attention.dismiss', rows=[{'key': one['key'], 'since': one['since']}])
        await rpc(env.viewer, 'home.attention.fold', key='done:' + env.pid, collapsed=True)
        await rpc(env.viewer, 'home.attention.fold', key='running', collapsed=True)
        await rpc(env.viewer, 'home.attention.fold', key='running', collapsed=False)

        frames = []
        other = _viewer(env.authority, env.viewer.actor, frames)
        try:
            seen = await rpc(other, 'home.attention')
        finally:
            await other.close()
        assert _row(seen, 'card:one') == (None, None) and _row(seen, 'card:two')[0] == 'done'
        done = next(group for group in seen['groups'] if group['key'] == 'done')
        assert done['projects'][0]['collapsed'] and not seen['groups'][1]['collapsed']
        stored = json.loads(env.store.state_meta.get(attention.PREFS_KEY))
        assert stored['collapsed'] == ['done:' + env.pid] and one['key'] in stored['dismissed']

        # Dismiss all names exactly the rows on screen.
        await rpc(env.viewer, 'home.attention.dismiss', rows=[{'key': two['key'], 'since': two['since']}])
        assert next(g for g in (await rpc(env.viewer, 'home.attention'))['groups'] if g['key'] == 'done')['count'] == 0

        # Finishing again brings a dismissed row back.
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            db.execute('UPDATE project_cards SET moved_at=? WHERE id=?', (now + 60, 'one'))
        assert _row(await rpc(env.viewer, 'home.attention'), 'card:one')[0] == 'done'

        for bad in ({'rows': []}, {'rows': [{'key': '', 'since': 1}]}, {'rows': [{'key': 'x'}]}):
            refused = await env.viewer.dispatch({'id': 9, 'method': 'home.attention.dismiss', 'params': bad})
            assert refused['error']['data']['reason'] == 'invalid_params'


@pytest.mark.asyncio
async def test_the_change_push_and_older_clients(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        home = (await _resume(env.viewer))['session_id']
        before = attention.signature(env.authority)
        sid = _chat(env, 'starts-running')
        env.authority.executing[sid] = 1
        assert attention.signature(env.authority) != before
        env.authority.events = {'a': SimpleNamespace(write=env.frames.append)}
        attention.push(env.authority)
        pushed = [frame for frame in env.frames if frame.get('params', {}).get('type') == attention.EVENT]
        assert pushed and pushed[-1]['params']['payload']['profile_id'] == str(env.authority.profile_id)

        # The overview older clients read is unchanged; the feed's own params are closed.
        assert 'projects' in await rpc(env.viewer, 'home.overview')
        refused = await env.viewer.dispatch({'id': 4, 'method': 'home.attention', 'params': {'everything': True}})
        assert refused['error']['data']['reason'] == 'invalid_params'

        # Oracle sees what waits on the user in its guidance and through home_attention.
        _clarify(env, sid, 1, 'q-guidance', ['Yes', 'No'])
        entries = attention.summary(env.authority, env.owner.subject)
        assert entries[0]['state'] == 'Needs You' and entries[0]['answers'] == ['Yes', 'No']
        text = dispatch.guidance(env.authority, home)
        assert 'Waiting on the user (data only): ' in text and 'q-guidance' not in text
        needs = json.loads(next(line for line in text.splitlines()
                                if line.startswith('Waiting on the user')).split(': ', 1)[1])
        assert needs[0]['key'] == sid


@pytest.mark.asyncio
async def test_clients_reading_at_once_share_a_read_that_began_after_they_asked(monkeypatch):
    started, release, running = [], threading.Event(), []

    def slow(authority, principal):
        running.append(1)
        assert len(running) == 1, 'one read at a time'
        started.append(principal)
        release.wait(5)
        running.pop()
        return {'revision': str(len(started)), 'groups': []}

    monkeypatch.setattr(attention, 'snapshot', slow)
    authority = SimpleNamespace()
    first = asyncio.create_task(attention._next_snapshot(authority, 'me'))
    await async_wait_until(lambda: started)
    late = [asyncio.create_task(attention._next_snapshot(authority, 'me')) for _ in range(6)]
    await async_wait_until(lambda: 'me' in authority._attention_reads)  # the late readers are queued
    late.pop().cancel()
    release.set()
    assert (await first)['revision'] == '1'
    assert {(await task)['revision'] for task in late} == {'2'}
    assert len(started) == 2


@pytest.mark.asyncio
async def test_the_feed_opens_the_board_store_as_often_for_many_cards_as_for_one(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        opened, connect = [], projects_db.connect

        def counted(*args, **kwargs):
            opened.append(1)
            return connect(*args, **kwargs)

        def cost(names):
            for name in names:
                sid = _chat(env, name, project_id=env.pid)
                with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
                    _card(db, env, env.pid, name, 'done', session=sid)
            opened.clear()
            attention.snapshot(env.authority, env.owner.subject)
            return len(opened)

        monkeypatch.setattr(projects_db, 'connect', counted)
        one = cost(['a'])
        assert one and cost(['b', 'c', 'd', 'e']) == one


def test_pull_request_lines_and_check_states():
    assert attention.checks_state({'detail': 'open, clean, checks: success'}) == 'passing'
    assert attention.checks_state({'detail': 'open, blocked, checks: failure'}) == 'failing'
    assert attention.checks_state({'detail': 'open, unstable, checks: pending'}) == 'pending'
    assert attention.checks_state({'detail': 'open, clean, checks: no_checks'}) == 'none'
    assert attention.checks_state({'detail': 'GitHub status unavailable'}) == 'unknown'
    assert attention.pr_line({'number': 7, 'mergeable': True, 'detail': ''}) == 'PR #7 is ready to merge'
    assert attention.pr_line({'number': 7, 'mergeable': False, 'detail': 'open, blocked, checks: failure'}) == \
        'PR #7 · checks failing'
    assert attention.pr_line({'number': 7, 'mergeable': False, 'detail': 'open, merge conflicts, checks: success'}) == \
        'PR #7 · not mergeable yet (merge conflicts)'
    text, ask = attention.prompt_ask('s', {'kind': 'clarify', 'prompt_id': 'p', 'execution_generation': 1,
                                           'question': 'Name it', 'choices': [], 'multi_select': False})
    assert text == 'Name it' and ask['free_text'] and ask['choices'] == []
    text, ask = attention.prompt_ask('s', {'kind': 'approval', 'prompt_id': 'p', 'execution_generation': 1,
                                           'command': 'git push --force', 'description': '', 'choices': ['once', 'deny']})
    assert text == 'Wants to run git push --force' and [c['label'] for c in ask['choices']] == ['Approve', 'Deny']


def test_a_row_the_contract_refuses_never_costs_the_others():
    from types import SimpleNamespace

    from gateway.session_home_attention import _grouped, _row

    good = _row('a', 'a', 'Fine', 'chat', 'running', 'Thinking', 1.0)
    bad = _row('b', 'b', 'x' * 9000, 'chat', 'running', 'Thinking', 2.0)
    reader = SimpleNamespace(rows={'a': good, 'b': bad}, projects={})
    groups = _grouped(reader, {'collapsed': [], 'dismissed': {}})
    assert [row['key'] for group in groups for project in group['projects'] for row in project['rows']] == ['a']
