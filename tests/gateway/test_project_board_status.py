"""Where a finished board task lands: pull requests its chat opened, declared completion, and the
turn that decides (silent background turns never do). Real ledger admissions and transcript rows
through the authenticated ``projects.board.*`` RPCs; GitHub is a synthetic ``inspect``."""
import json
import time
from types import SimpleNamespace
import uuid

import pytest

from agent.subagents import background as async_delegation
from gateway import asks, project_board_archive, project_board_sessions, session_home_attention, session_home_projects
from gateway import session_project_manager_supervisor as supervisor
from gateway.session_authority import admission_row
from gateway.session_contract import SessionRef
from gateway.session_persistence import authority_persistence
from hermes_cli import project_board, project_pull_request, projects_db
from hermes_cli.sqlite_util import write_txn
from terminal_backends.process_registry import ProcessSession, process_registry
from persistence.conversation.messages import NewMessage
from tests.gateway import test_project_board as board_tests
from tests.gateway.test_session_assist import create, rpc, run, submit
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = board_tests.assist_environment
env = board_tests.env

REPO = 'example/test'


def pull_request(number, detail='open, clean, checks: success'):
    return dict(number=number, repo=REPO, url=f'https://github.com/{REPO}/pull/{number}', base='beta',
                head_sha='a' * 40, mergeable=True, detail=detail)


@pytest.fixture
def github(monkeypatch):
    """Every pull request is open on the synthetic repository; ``calls`` records each lookup."""
    calls = []

    def inspect(repo, number, base):
        calls.append((repo, number))
        return pull_request(number), 'OPEN'
    monkeypatch.setattr(project_pull_request, 'inspect', inspect)
    return calls


async def board_chat(env, repo=REPO):
    sid = await create(env, f'chat-{uuid.uuid4().hex}')
    with projects_db.connect_closing(env['home'] / 'projects.db') as db:
        pid = projects_db.create_project(db, name=f'Synthetic {uuid.uuid4().hex[:6]}')
        if repo:
            project_board.configure(db, pid, {'repo': repo})
    await rpc(env, 'projects.board.save', project_id=pid, id='task', body='Do the synthetic task')
    with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
        project_board.update(db, project_board.get(db, pid, 'task'), session_id=sid, status='running')
    return pid, sid


def stored(env, pid):
    with projects_db.connect_closing(env['home'] / 'projects.db') as db:
        return dict(project_board.get(db, pid, 'task'))


async def listed(env, pid):
    card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
    return card


def start(env, sid, text, automation=False):
    """Admit and claim one turn, as the owner's FIFO would."""
    authority = env['authority']
    ledger = authority_persistence(authority).admissions
    payload = {'text': text}
    if automation:
        payload['local_automation_v1'] = {'display_kind': 'process_complete', 'display_text': 'Process finished'}
    ledger.admit(epoch=authority.epoch, principal_id='automation:local' if automation else 'human', session_id=sid,
                 request_id=f'turn-{uuid.uuid4().hex}', payload=payload)
    # The board check ``_claim_next`` makes before every local claim.
    pending = [admission_row(row) for row in ledger.list(session_id=sid)]
    assert not project_board_sessions.paused(authority, sid, pending=pending)
    claimed = ledger.claim(epoch=authority.epoch, session_id=sid)
    assert claimed, 'the synthetic turn was not claimed'
    return claimed


def steered(env, sid, text, more):
    """A running turn and the message handed to it: ``(claim, the message's admission id)``."""
    claimed, authority = start(env, sid, text), env['authority']
    ledger = authority_persistence(authority).admissions
    ledger.admit(epoch=authority.epoch, principal_id='human', session_id=sid,
                 request_id=f'steer-{uuid.uuid4().hex}', payload={'text': more})
    joined = ledger.latest_admission(session_id=sid, payload_marker='text').admission_id
    ledger.steer(epoch=authority.epoch, admission_id=joined, generation=claimed.generation)
    return claimed, joined


def finish(env, claimed, reply, outcome='completed', transfers=None):
    authority = env['authority']
    result = {'final_response': reply, 'messages': []}
    if outcome == 'failed':
        result.update(failed=True, error=reply)
    authority_persistence(authority).admissions.settle(
        epoch=authority.epoch, admission_id=claimed.admission_id, generation=claimed.generation,
        outcome=outcome, result={'result': result, 'usage': {}}, transfers=transfers)


def write(env, sid, *messages):
    rows = authority_persistence(env['authority']).messages
    at = time.time()
    for index, message in enumerate(messages):
        rows.append(sid, NewMessage.from_live({'timestamp': at + index / 100, **message}))


def call(call_id, name, **arguments):
    return {'role': 'assistant', 'content': None, 'tool_calls': [
        {'id': call_id, 'type': 'function', 'function': {'name': name, 'arguments': json.dumps(arguments)}}]}


def result(call_id, name, content):
    return {'role': 'tool', 'tool_call_id': call_id, 'tool_name': name,
            'content': content if isinstance(content, str) else json.dumps(content)}


def turn(env, sid, user, reply, *tools, automation=False):
    claimed = start(env, sid, user, automation)
    kind = {'display_kind': 'process_complete'} if automation else {}
    write(env, sid, {'role': 'user', 'content': user, **kind}, *tools, {'role': 'assistant', 'content': reply})
    finish(env, claimed, reply)


def climb(env, sid, message=''):
    """The Project Manager and the main agent both agree the open ask needs the person."""
    store = authority_persistence(env['authority'])
    return asks.climb(store, asks.open_for(store, sid)['id'], 'person', message)


async def needs(env, pid, sid, question):
    """The question is held by an agent first, and reaches the card whole once it climbs."""
    held = await listed(env, pid)
    assert held['status'] == 'running' and question in held['detail'], held
    climb(env, sid)
    card = await listed(env, pid)
    assert (card['status'], card['detail']) == ('needs_you', question), card
    return card


def opened(call_id, command, output, exit_code=0):
    return (call(call_id, 'terminal', command=command),
            result(call_id, 'terminal', {'output': output, 'exit_code': exit_code}))


def test_gh_pr_create_links_the_pull_request(env, github):
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Fix the synthetic bug', 'Opened a pull request.',
             *opened('create', 'git push -u origin fix && gh pr create --fill',
                     'Creating pull request for fix into beta\n\nhttps://github.com/Example/Test/pull/9\n'))
        card = await listed(env, pid)
        assert card['status'] == 'pr_open' and card['pr'] == pull_request(9), card
        assert github[0] == (REPO, 9)
    run(go(), env)


@pytest.mark.parametrize('command', [
    f'gh -R {REPO} pr create --base beta --fill',
    f'gh --repo {REPO} pr create --fill',
    f'gh --repo={REPO} pr create --fill',
])
def test_gh_pr_create_with_a_repo_flag_first_links(env, github, command):
    """``gh -R owner/repo pr create`` is how board chats usually open pull requests."""
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Fix the synthetic bug', 'Opened a pull request.',
             *opened('create', command, f'https://github.com/{REPO}/pull/9\n'))
        card = await listed(env, pid)
        assert card['status'] == 'pr_open' and card['pr']['number'] == 9, card
    run(go(), env)


def test_a_pull_request_merged_before_the_board_looked_settles_the_card(env, monkeypatch):
    monkeypatch.setattr(project_pull_request, 'inspect',
                        lambda repo, number, base: (pull_request(number, 'merged, clean, checks: success'), 'MERGED'))

    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Ship it', 'Opened the pull request; it needs your review.',
             *opened('create', f'gh -R {REPO} pr create --fill', f'https://github.com/{REPO}/pull/14'))
        card = await listed(env, pid)
        assert card['status'] == 'done' and card['pr']['number'] == 14, card
    run(go(), env)


def test_a_merge_reported_after_a_background_notification_stays_done(env, monkeypatch):
    """A thread merges its pull request, then a process notice (a publish watch) wakes it and it
    reports the shipped build: Done. A new request it answers with a question asks."""
    monkeypatch.setattr(project_pull_request, 'inspect',
                        lambda repo, number, base: (pull_request(number, 'merged, clean, checks: success'), 'MERGED'))

    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Ship it', 'PR #14 merged into beta; watching the publish.',
             *opened('create', f'gh -R {REPO} pr create --fill', f'https://github.com/{REPO}/pull/14'))
        assert (await listed(env, pid))['status'] == 'done'
        turn(env, sid, 'Background process proc_1 finished', 'Merged and published: beta build 20261218.1700 is live.',
             automation=True)
        card = await listed(env, pid)
        assert (card['status'], card['pr']['number']) == ('done', 14), card
        turn(env, sid, 'Backport it to main too', 'main has diverged here.\nShould I rebase or cherry-pick?')
        await needs(env, pid, sid, 'Should I rebase or cherry-pick?')
    run(go(), env)


def test_a_closed_pull_request_the_chat_opened_asks_nothing_and_unlinks(env, monkeypatch):
    monkeypatch.setattr(project_pull_request, 'inspect',
                        lambda repo, number, base: (pull_request(number, 'closed, clean, checks: success'), 'CLOSED'))

    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Ship it', 'Opened the pull request.',
             *opened('create', 'gh pr create --fill', f'https://github.com/{REPO}/pull/15'))
        card = await listed(env, pid)
        assert card['status'] == 'done' and card['pr'] is None, card
    run(go(), env)


def withdraw(env, sid, text, automation=False):
    """Admit one input and cancel it while queued: withdrawn, replaced or folded, it never runs."""
    authority = env['authority']
    ledger = authority_persistence(authority).admissions
    payload = {'text': text}
    if automation:
        payload['local_automation_v1'] = {'display_kind': 'process_complete', 'display_text': 'Process finished'}
    admitted, _ = ledger.admit(epoch=authority.epoch, principal_id='human', session_id=sid,
                               request_id=f'turn-{uuid.uuid4().hex}', payload=payload)
    ledger.cancel(epoch=authority.epoch, admission_id=admitted.admission_id)


@pytest.mark.parametrize('automation', [True, False])
def test_an_input_cancelled_before_it_ran_does_not_decide_the_card(env, automation):
    """A notification folded into a later batch (or a message withdrawn) settles ``cancelled``; the
    turn before it decides, and a merged pull request does not hide the question it left."""
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Review the change', 'Review findings: two issues. Approve the fix?')
        before = await needs(env, pid, sid, 'Approve the fix?')
        withdraw(env, sid, 'Background process proc_1 finished', automation)
        after = await listed(env, pid)
        assert (after['status'], after['detail']) == ('needs_you', before['detail']), after
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'task'), pr=json.dumps(pull_request(40, 'merged')))
        merged = await listed(env, pid)
        assert (merged['status'], merged['detail']) == ('needs_you', 'Approve the fix?'), merged
    run(go(), env)


def test_an_interrupted_turn_says_so_and_asks_nothing(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Do the thing')
        finish(env, claimed, '', outcome='interrupted')
        card = await listed(env, pid)
        assert card['status'] == 'done' and card['detail'].startswith('Interrupted before it finished'), card
    run(go(), env)


def test_unlinked_cards_are_rescanned_once_when_the_matcher_learns_more(tmp_path):
    path = tmp_path / 'projects.db'
    with projects_db.connect_closing(path) as db, write_txn(db):
        db.execute("INSERT INTO projects(id, slug, name, created_at) VALUES ('p', 'p', 'P', 1)")
        for cid, pr in (('unlinked', None), ('linked', json.dumps(pull_request(3)))):
            db.execute("INSERT INTO project_cards(project_id, id, owner, body, title, status, pr, scan_mark) "
                       "VALUES ('p', ?, 'human', 'B', 'B', 'needs_you', ?, 50)", (cid, pr))
        db.execute("DELETE FROM project_meta WHERE key = 'pr_scan_version'")
    projects_db._INITIALIZED_PATHS.clear()
    with projects_db.connect_closing(path) as db:
        marks = {cid: project_board.get(db, 'p', cid)['scan_mark'] for cid in ('unlinked', 'linked')}
        assert marks == {'unlinked': None, 'linked': 50}, marks
        with write_txn(db):
            db.execute("UPDATE project_cards SET scan_mark = 60 WHERE id = 'unlinked'")
    projects_db._INITIALIZED_PATHS.clear()
    with projects_db.connect_closing(path) as db:  # once only: the advanced mark survives a reopen
        assert project_board.get(db, 'p', 'unlinked')['scan_mark'] == 60


@pytest.mark.parametrize('case', ['prose', 'user', 'foreign', 'not-created', 'failed-create'])
def test_only_a_pull_request_the_chat_opened_in_the_project_repo_links(env, github, case):
    url = f'https://github.com/{REPO}/pull/4'
    tools = {
        'prose': (),
        'user': (),
        'foreign': opened('create', 'gh pr create --repo other/test --fill', 'https://github.com/other/test/pull/4'),
        'not-created': opened('view', 'gh pr view 4 --json url', json.dumps({'url': url})),
        'failed-create': opened('create', 'gh pr create --fill',
                                f'a pull request for branch "fix" into branch "beta" already exists:\n{url}', 1),
    }[case]

    async def go():
        pid, sid = await board_chat(env)
        user = f'Review {url} please' if case == 'user' else 'Review the change'
        reply = f'Looked at {url}; it needs work.' if case == 'prose' else 'Review findings are ready.'
        turn(env, sid, user, reply, *tools)
        card = await listed(env, pid)
        assert card['pr'] is None and card['status'] == 'done', card
        assert github == []
        assert stored(env, pid)['scan_mark'], 'the rows were read once'
    run(go(), env)


def test_github_api_and_tool_creations_link(env, github):
    async def go():
        pid, sid = await board_chat(env)
        reply = {'url': f'https://api.github.com/repos/{REPO}/pulls/12', 'html_url': f'https://github.com/{REPO}/pull/12',
                 'body': f'Follows https://github.com/{REPO}/pull/3'}
        turn(env, sid, 'Open the pull request', 'Done.', call('api', 'terminal',
             command=f'gh api repos/{REPO}/pulls -f title=Fix -f head=fix -f base=beta'),
             result('api', 'terminal', {'output': json.dumps(reply), 'exit_code': 0}))
        assert (await listed(env, pid))['pr']['number'] == 12
        pid, sid = await board_chat(env)
        turn(env, sid, 'Open it with the GitHub tool', 'Done.', call('mcp', 'mcp_github_create_pull_request',
             owner='example', repo='test', title='Fix', head='fix', base='beta'),
             result('mcp', 'mcp_github_create_pull_request', reply))
        assert (await listed(env, pid))['pr']['number'] == 12
    run(go(), env)


def test_existing_history_is_back_filled_once_and_never_rescanned(env, github, monkeypatch):
    messages = type(authority_persistence(env['authority']).messages)
    original = messages.read_transcript
    reads = []

    def spy(self, session_id, request=None, **kwargs):
        if request is not None and request.after_id is not None:
            reads.append(request.after_id)
        return original(self, session_id, request, **kwargs) if request is not None else original(self, session_id)
    monkeypatch.setattr(messages, 'read_transcript', spy)
    links = []
    link = project_board.link_pull_request

    def counted(db, pid, sid, number, **kwargs):
        links.append(number)
        return link(db, pid, sid, number, **kwargs)
    monkeypatch.setattr(project_board, 'link_pull_request', counted)

    async def go():
        pid, sid = await board_chat(env)
        # A card from before auto-linking: its chat opened a PR and the card sat in Done.
        turn(env, sid, 'Ship the fix', 'Opened the pull request.',
             *opened('create', 'gh pr create --fill', 'https://github.com/example/test/pull/21'))
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'task'), status='done', detail='Opened the pull request.')
        assert stored(env, pid)['scan_mark'] is None
        reads.clear()
        card = await listed(env, pid)
        assert card['status'] == 'pr_open' and card['pr']['number'] == 21
        mark = stored(env, pid)['scan_mark']
        assert mark and reads == [0], reads
        reads.clear()
        for _ in range(3):
            assert (await listed(env, pid))['pr']['number'] == 21
        assert reads and all(after == mark for after in reads), reads
        assert links == [21], 'linked once'
        # Only new rows are read after that.
        write(env, sid, {'role': 'user', 'content': 'Thanks'})
        await listed(env, pid)
        assert stored(env, pid)['scan_mark'] > mark
    run(go(), env)


def test_unreachable_github_reads_the_rows_again_later(env, monkeypatch):
    from persistence.core.errors import AuthorityRefusal
    state = {'up': False}

    def inspect(repo, number, base):
        if not state['up']:
            raise AuthorityRefusal('github_unavailable', detail='GitHub returned HTTP 502')
        return pull_request(number), 'OPEN'
    monkeypatch.setattr(project_pull_request, 'inspect', inspect)

    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Ship it', 'Opened.', *opened('create', 'gh pr create --fill', f'https://github.com/{REPO}/pull/5'))
        assert (await listed(env, pid))['pr'] is None
        assert stored(env, pid)['scan_mark'] is None
        state['up'] = True
        assert (await listed(env, pid))['pr']['number'] == 5
    run(go(), env)


def test_a_silent_background_turn_does_not_move_the_card(env):
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Review the change', 'Review findings: two issues. Approve the fix?')
        before = await needs(env, pid, sid, 'Approve the fix?')
        for reply in ('[SILENT]', ''):
            claimed = start(env, sid, 'Background process proc_1 finished', automation=True)
            during = await listed(env, pid)
            write(env, sid, {'role': 'user', 'content': 'Background process proc_1 finished',
                             'display_kind': 'process_complete'}, {'role': 'assistant', 'content': reply})
            finish(env, claimed, reply)
            after = await listed(env, pid)
            for card in (during, after):
                assert (card['status'], card['detail'], card['revision']) == (
                    'needs_you', before['detail'], before['revision']), card
    run(go(), env)


def test_a_timed_out_clarify_waits_for_the_user_with_its_question(env):
    async def go():
        pid, sid = await board_chat(env)
        question = 'Which database should the migration target?'
        turn(env, sid, 'Plan the migration', 'I need your answer before going on.',
             call('ask', 'clarify', questions=[{'question': question, 'choices': ['Postgres', 'SQLite']}]),
             result('ask', 'clarify', {'responses': [{'question': question, 'choices_offered': ['Postgres', 'SQLite'],
                                                      'status': 'unanswered', 'user_response': None}],
                                       'outcome': 'timed_out', 'notice': 'No answer arrived'}))
        await needs(env, pid, sid, question)
        # A question answered mid-turn is not what the turn ended on.
        turn(env, sid, 'Go on', 'Migration plan written.',
             call('ask2', 'clarify', questions=[{'question': question}]),
             result('ask2', 'clarify', {'responses': [{'question': question, 'choices_offered': None,
                                                       'status': 'answered', 'user_response': 'Postgres'}],
                                        'outcome': 'submitted'}),
             call('write', 'write_file', path='plan.md', content='plan'), result('write', 'write_file', '{"ok": true}'))
        assert (await listed(env, pid))['detail'] == 'Migration plan written.'
    run(go(), env)


def test_a_timed_out_approval_waits_for_the_user(env):
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Clean the build', 'Waiting for approval to delete the build folder.',
             call('rm', 'terminal', command='rm -rf build'),
             result('rm', 'terminal', 'BLOCKED: Command timed out without user response. Silence is not consent.'))
        await needs(env, pid, sid, 'Approval needed: rm -rf build')
    run(go(), env)


def test_a_clean_finish_is_done_and_a_failure_is_the_managers_first(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Research the options', 'Report: option B is cheapest.')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('done', 'Report: option B is cheapest.')
        failed = start(env, sid, 'Try again')
        finish(env, failed, 'Provider error', outcome='failed')
        card = await listed(env, pid)
        assert card['status'] == 'running' and 'Project Manager' in card['detail'], card
        assert climb(env, sid)['level'] == 'manager', 'an error is not something he can act on'
        climb(env, sid, 'Top up the synthetic provider, please.')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('needs_you', 'Top up the synthetic provider, please.')
    run(go(), env)


def test_agent_completion_is_done_survives_refresh_and_a_new_user_turn_clears_it(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Rename the variable')
        project_board_sessions.complete_from_agent(env['authority'], sid)
        assert (await listed(env, pid))['status'] == 'running'
        write(env, sid, {'role': 'user', 'content': 'Rename the variable'}, {'role': 'assistant', 'content': 'Renamed.'})
        finish(env, claimed, 'Renamed.')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('done', 'Renamed.')
        # Kept across refreshes, a restarted owner's empty memo and background notifications.
        env['authority'].__dict__.pop('_board_questions', None)
        turn(env, sid, 'Background process proc_2 finished', '[SILENT]', automation=True)
        turn(env, sid, 'Background process proc_3 finished', 'The watcher exited cleanly.', automation=True)
        for _ in range(2):
            assert (await listed(env, pid))['status'] == 'done'
        assert stored(env, pid)['completed_by'] == 'agent'
        # The person writes again: the card follows that work.
        claimed = start(env, sid, 'Also rename the test')
        assert (await listed(env, pid))['status'] == 'running'
        assert stored(env, pid)['completed_by'] is None
        finish(env, claimed, 'Renamed the test too.')
        assert (await listed(env, pid))['status'] == 'done'
    run(go(), env)


@pytest.mark.parametrize('reply, asked', [
    ('Both samples are built.\n\nWhich one should I keep?', 'Which one should I keep?'),
    ('I was still building the second sample.', None),
])
def test_a_stopped_turn_keeps_only_the_question_its_own_reply_got_out(env, reply, asked):
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Build one', 'Built.\n\nShould I build another?')
        await listed(env, pid)
        turn(env, sid, 'Yes', 'Building the second sample.')
        assert (await listed(env, pid))['status'] == 'done'
        claimed = start(env, sid, 'Go on')
        write(env, sid, {'role': 'user', 'content': 'Go on'}, {'role': 'assistant', 'content': reply})
        finish(env, claimed, reply, outcome='interrupted')
        card = await listed(env, pid)
        ask = asks.open_for(authority_persistence(env['authority']), sid)
        assert (card['status'], ask and ask['text']) == ('running' if asked else 'done', asked)
    run(go(), env)


def test_a_stopped_turn_gives_back_the_ask_its_input_cleared(env):
    """He writes while a question is open, then presses Stop: the question is still his."""
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Research the options', 'Option B is cheapest. Should I order it?')
        await needs(env, pid, sid, 'Should I order it?')
        first = asks.open_for(authority_persistence(env['authority']), sid)['id']
        claimed = start(env, sid, 'What about C')
        assert (await listed(env, pid))['status'] == 'running'
        finish(env, claimed, '', outcome='interrupted')
        for _ in range(2):
            card = await listed(env, pid)
            assert (card['status'], card['detail']) == ('needs_you', 'Should I order it?'), card
        assert asks.open_for(authority_persistence(env['authority']), sid)['id'] == first, 'the same ask, no new alert'
        # The same when a message was steered into the turn he stopped.
        claimed = steered(env, sid, 'What about C', 'And D')
        assert (await listed(env, pid))['status'] == 'running'
        finish(env, claimed[0], '', outcome='interrupted', transfers={claimed[1]: True})
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('needs_you', 'Should I order it?'), card
        # A turn that does deal with it ends it, and a later Stop does not bring it back.
        turn(env, sid, 'Skip it', 'Skipped.')
        assert (await listed(env, pid))['status'] == 'done'
        finish(env, start(env, sid, 'One more thing'), '', outcome='interrupted')
        assert (await listed(env, pid))['status'] == 'done'
    run(go(), env)


def test_a_steered_message_leaves_the_reply_it_joined_in_charge(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed, joined = steered(env, sid, 'Research the options', 'Include option C')
        write(env, sid, {'role': 'user', 'content': 'Research the options'},
              {'role': 'assistant', 'content': 'C is cheapest. Should I order it?'})
        finish(env, claimed, 'C is cheapest. Should I order it?', transfers={joined: True})
        await needs(env, pid, sid, 'Should I order it?')
    run(go(), env)


def test_work_with_an_open_ask_is_not_complete(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        store = authority_persistence(env['authority'])
        claimed = start(env, sid, 'Deploy it')
        held = asks.create(store, session_id=sid, seq=claimed.seq, project_id=pid, kind='question',
                           text='May I restart the gateway?', why='It is live.', level='person')
        with pytest.raises(ValueError, match='May I restart the gateway'):
            project_board_sessions.complete_from_agent(env['authority'], sid)
        asks.clear(store, ask_id=held['id'], reason='It restarted at 4:10.')
        project_board_sessions.complete_from_agent(env['authority'], sid)
        # Asked after completing, in the same turn: the ask wins.
        asks.create(store, session_id=sid, seq=claimed.seq, project_id=pid, kind='question',
                    text='May I restart it again?', why='It is live.', level='person')
        finish(env, claimed, 'Deployed.')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('needs_you', 'May I restart it again?'), card
        asks.clear(store, session_id=sid, reason='It restarted at 4:20.')
        assert (await listed(env, pid))['status'] == 'done'
    run(go(), env)


def test_mark_done_is_done_until_the_user_writes_again(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Research the options', 'Option B is cheapest. Should I order it?')
        card = await needs(env, pid, sid, 'Should I order it?')
        params = dict(project_id=pid, id='task', action='complete')
        done = (await rpc(env, 'projects.board.act', **params, revision=card['revision']))['card']
        assert done['status'] == 'done'
        again = await env['owner'].dispatch(dict(id=2, method='projects.board.act',
                                                 params={**params, 'revision': done['revision']}))
        assert again['error']['data']['reason'] == 'revision_conflict', 'only Needs You work is marked done'
        for _ in range(2):
            assert (await listed(env, pid))['status'] == 'done'
        turn(env, sid, 'Background process proc_1 finished', '[SILENT]', automation=True)
        assert (await listed(env, pid))['status'] == 'done'
        finish(env, start(env, sid, 'Now compare option C'), '', outcome='interrupted')
        assert (await listed(env, pid))['status'] == 'done', 'a Stop does not bring back what he marked done'
        turn(env, sid, 'Now compare option C', 'Option C costs more.')
        card = await listed(env, pid)
        assert (card['status'], card['detail'], stored(env, pid)['completed_by']) == ('done', 'Option C costs more.', None)
    run(go(), env)


def archived(env, sid):
    return authority_persistence(env['authority']).sessions.get(sid).archived


async def finished(env):
    """A board chat whose agent called complete, and whose turn has ended."""
    pid, sid = await board_chat(env, repo='')
    await rpc(env, 'session.set_project', session_id=sid, project_id=pid)
    claimed = start(env, sid, 'Rename the variable')
    project_board_sessions.complete_from_agent(env['authority'], sid)
    assert (await listed(env, pid))['status'] == 'running' and not archived(env, sid), 'its reply is still coming'
    write(env, sid, {'role': 'user', 'content': 'Rename the variable'}, {'role': 'assistant', 'content': 'Renamed.'})
    finish(env, claimed, 'Renamed.')
    assert (await listed(env, pid))['status'] == 'done'
    return pid, sid


def test_done_work_moves_to_the_archive_after_its_turn_and_its_card_stays(env):
    async def go():
        pushed = []
        env['authority'].events['client'] = type('Client', (), {'write': lambda self, frame: pushed.append(
            frame['params']['type'])})()
        pid, sid = await finished(env)
        assert archived(env, sid) and 'active_chats.changed' in pushed, 'every client hears it'
        for which, shown in (('only', [sid]), ('exclude', [])):
            page = await rpc(env, 'session.list', archived=which)
            assert [row['session_id'] for row in page['sessions']] == shown
        card = await listed(env, pid)
        assert (card['status'], card['session_id'], card['dismissed_at']) == ('done', sid, None)
        assert (await rpc(env, 'session.resume', session_id=sid))['session_id'] == sid
        # Mark done takes the same path.
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Research the options', 'Option B is cheapest. Should I order it?')
        card = await needs(env, pid, sid, 'Should I order it?')
        assert not archived(env, sid)
        await rpc(env, 'projects.board.act', project_id=pid, id='task', action='complete', revision=card['revision'])
        assert archived(env, sid)
    run(go(), env)


def test_an_agents_follow_up_on_done_work_can_still_ask(env):
    """A manager's message does not reopen the card, but a question its answer ends on is not lost."""
    async def go():
        pid, sid = await finished(env)
        assert (await listed(env, pid))['status'] == 'done'
        turn(env, sid, 'Also publish it', 'Built.\n\nShould I publish to beta or main?', automation=True)
        await needs(env, pid, sid, 'Should I publish to beta or main?')
    run(go(), env)


def test_a_plain_reply_is_done_without_archiving_its_chat(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'How long is it?', 'About 90 minutes.')
        assert (await listed(env, pid))['status'] == 'done'
        await listed(env, pid)
        assert not archived(env, sid)
    run(go(), env)


def test_a_new_message_brings_a_done_chat_back(env):
    async def go():
        pid, sid = await finished(env)
        assert archived(env, sid)
        turn(env, sid, 'Background process proc_1 finished', '[SILENT]', automation=True)
        await listed(env, pid)
        assert archived(env, sid), 'a notification is not new work'
        await submit(env, sid, 'Also rename the test', 'again')
        assert not archived(env, sid)
        assert (await listed(env, pid))['status'] == 'running'
        assert not archived(env, sid)
    run(go(), env)


def test_a_restored_done_chat_stays_restored(env):
    async def go():
        pid, sid = await finished(env)
        await rpc(env, 'session.archive', session_id=sid, archived=False)
        for _ in range(2):
            assert (await listed(env, pid))['status'] == 'done'
        await project_board_archive.recover(env['authority'])
        assert not hasattr(env['authority'], '_board_archive_backlog') and not archived(env, sid)
    run(go(), env)


def test_work_done_before_this_is_archived_once_and_pinned_or_busy_chats_are_not(env):
    async def go():
        authority, chats = env['authority'], {}
        for kind in ('plain', 'dismissed', 'pinned', 'running'):
            pid, sid = await board_chat(env, repo='')
            with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
                project_board.update(db, project_board.get(db, pid, 'task'), status='done', completed_by='agent')
                if kind == 'dismissed':
                    project_board.update(db, project_board.get(db, pid, 'task'), dismissed_at=1)
            chats[kind] = sid
        authority_persistence(authority).sessions.set_pinned(chats['pinned'], True)
        start(env, chats['running'], 'Still going', automation=True)
        await project_board_archive.recover(authority)
        await authority._board_archive_backlog
        assert {kind: archived(env, sid) for kind, sid in chats.items()} == {
            'plain': True, 'dismissed': True, 'pinned': False, 'running': False}
    run(go(), env)


def test_a_notice_held_behind_a_cut_off_turn_does_not_keep_done_work_listed(env):
    async def go():
        authority = env['authority']
        ledger = authority_persistence(authority).admissions
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Rename the variable')

        def queue(text, **extra):
            ledger.admit(epoch=authority.epoch, principal_id='human', session_id=sid,
                         request_id=f'held-{uuid.uuid4().hex}', payload={'text': text, **extra})
        queue('Process finished', local_automation_v1={'display_kind': 'process_complete', 'display_text': 'Done'})
        assert project_board_archive._finished_chat(authority, sid) is None, 'the turn is running'
        ledger.mark_unknown(epoch=authority.epoch, admission_id=claimed.admission_id, generation=claimed.generation)
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'task'), status='done', completed_by='agent')
        await project_board_archive.follow(authority, pid, 'task')
        assert archived(env, sid)
        queue('Also rename the test')
        assert project_board_archive._finished_chat(authority, sid) is None, 'a message of theirs waits'
    run(go(), env)


def test_a_turn_ending_archives_done_work_with_no_board_open(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Rename the variable')
        project_board_sessions.complete_from_agent(env['authority'], sid)
        finish(env, claimed, 'Renamed.')
        env['authority']._schedule(SessionRef(env['authority'].profile_id, sid))
        await async_wait_until(lambda: archived(env, sid), what='the chat reached the Archive')
        assert stored(env, pid)['status'] == 'done'
    run(go(), env)


@pytest.mark.parametrize('ending', ['failed', 'interrupted', 'unknown'])
def test_mark_done_holds_for_a_turn_that_ended_badly(env, ending):
    """A card whose turn failed (an HTTP 429), was interrupted, or stopped when the backend
    restarted stays Done once marked, by the person or the Project Manager, until a new turn."""
    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Review the UX')
        write(env, sid, {'role': 'user', 'content': 'Review the UX'})
        if ending == 'unknown':
            authority = env['authority']
            authority_persistence(authority).admissions.mark_unknown(
                epoch=authority.epoch, admission_id=claimed.admission_id, generation=claimed.generation)
        else:
            finish(env, claimed, 'HTTP 429: usage credits exhausted', outcome=ending)
        card = await listed(env, pid)
        assert card['status'] == ('done' if ending == 'interrupted' else 'running'), card
        if ending != 'interrupted':
            climb(env, sid, 'Top up the synthetic provider, please.')
            card = await listed(env, pid)
            assert card['status'] == 'needs_you', card
        else:
            return
        done = (await rpc(env, 'projects.board.act', project_id=pid, id='task', action='complete',
                          revision=card['revision']))['card']
        assert done['status'] == 'done'
        env['authority'].__dict__.pop('_board_questions', None)
        for _ in range(2):
            assert (await listed(env, pid))['status'] == 'done'
        assert stored(env, pid)['completed_by'] == 'user'
        if ending == 'unknown':
            # Settling the restart-stopped turn is not new work either.
            authority = env['authority']
            authority_persistence(authority).admissions.resolve_unknown(
                epoch=authority.epoch, admission_id=claimed.admission_id, generation=claimed.generation)
            assert (await listed(env, pid))['status'] == 'done'
        # New work in the chat decides again, and a failure after the move still surfaces.
        failed = start(env, sid, 'Try once more')
        assert (await listed(env, pid))['status'] == 'running'
        finish(env, failed, 'Provider error', outcome='failed')
        assert ((await listed(env, pid))['status'], stored(env, pid)['completed_by']) == ('running', None)
    run(go(), env)


def test_a_linked_pull_request_still_decides(env, monkeypatch):
    async def go():
        pid, sid = await board_chat(env)
        turn(env, sid, 'Ship it', 'Merged upstream.')
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'task'), pr=json.dumps(pull_request(30, 'merged')))
        assert (await listed(env, pid))['status'] == 'done'
        # A closed pull request leaves nothing to ask.
        pid, sid = await board_chat(env)
        turn(env, sid, 'Try the approach', 'Closed it; the approach was wrong.')
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'task'), pr=json.dumps(pull_request(31, 'closed')))
        monkeypatch.setattr(project_pull_request, 'inspect', lambda *args: (pull_request(31, 'closed'), 'CLOSED'))
        card = await listed(env, pid)
        assert card['status'] == 'done', card
    run(go(), env)


def test_legacy_card_table_gains_completion_and_scan_columns(tmp_path):
    import sqlite3
    path = tmp_path / 'projects.db'
    legacy = sqlite3.connect(path)
    legacy.executescript(projects_db.SCHEMA_SQL.replace(
        '    completed_by TEXT,\n    completed_seq INTEGER,\n    scan_mark INTEGER,\n', ''))
    legacy.execute("INSERT INTO projects(id, slug, name, created_at) VALUES ('p', 'p', 'P', 1)")
    legacy.execute("INSERT INTO project_cards(project_id, id, owner, body, title, status) "
                   "VALUES ('p', 'old', 'human', 'Old', 'Old', 'done')")
    legacy.commit()
    legacy.close()
    assert 'scan_mark' not in {r[1] for r in sqlite3.connect(path).execute('PRAGMA table_info(project_cards)')}
    with projects_db.connect_closing(path) as db:
        row = project_board.get(db, 'p', 'old')
        assert (row['completed_by'], row['completed_seq'], row['scan_mark']) == (None, None, None)
        card = project_board.card(row)
    assert card['status'] == 'done' and not {'completed_by', 'completed_seq', 'scan_mark'} & set(card)


@pytest.mark.parametrize('text, shown', [
    ('[SILENT]', None),
    ('[Silent] nothing new this tick', 'nothing new this tick'),
    ('[SILENT]: checked, all quiet', 'checked, all quiet'),
    ('Opened the PR.\n\nNO_REPLY', 'Opened the PR.'),
    ('The [SILENT] marker is prose here', 'The [SILENT] marker is prose here'),
    ('', None),
    (None, None),
])
def test_a_card_detail_never_shows_a_silence_marker(text, shown):
    assert project_board_sessions.card_detail(text) == shown


def test_a_card_detail_never_ends_mid_word():
    first = 'The build passed on every machine, the release notes are written and the installer is signed.'
    assert project_board_sessions.card_detail(f'{first} {"Then more happened " * 20}.') == first
    assert project_board_sessions.card_detail('word ' * 100).endswith('word…')


def test_an_in_progress_step_reads_as_one_short_line():
    step = project_board_sessions._step
    assert step('terminal', json.dumps({'command': 'pytest  -q\ntests/x'})) == 'terminal · pytest -q tests/x'
    assert step('read_file', {'path': 'src/app.rs'}) == 'read file · src/app.rs'
    assert step('clarify', 'not json') == 'clarify'
    long = step('terminal', json.dumps({'command': 'x' * 500}))
    assert len(long) == project_board_sessions._ACTIVITY_CHARS and long.endswith('…')


@pytest.fixture
def background(env):
    """Background work of a chat, as its terminal and delegate tools leave it: ``begin(sid)`` returns
    the call that ends it."""
    runner = env['authority'].runner
    started = []

    def begin(sid, kind='process', notify=True):
        ident = f'{kind}-{uuid.uuid4().hex[:8]}'
        if kind == 'subagent':
            async_delegation._records[ident] = {'delegation_id': ident, 'status': 'running', 'goal': 'Check it',
                                                'parent_session_id': sid, 'dispatched_at': time.time()}

            def end():
                async_delegation._records.pop(ident, None)
        else:
            process = ProcessSession(id=ident, command='make release', task_id=sid, parent_session_id=sid,
                                     started_at=time.time(), notify_on_complete=notify)
            process_registry._running[ident] = process
            watchers = runner.__dict__.setdefault('_live_process_watchers', set())
            watchers.add(ident)

            def end():
                process_registry._running.pop(ident, None)
                watchers.discard(ident)
        started.append(end)
        return end
    yield begin
    for end in started:
        end()


def oracle(env, sid):
    """The group and line Oracle's attention list (also iOS's) shows for the chat."""
    for group in session_home_attention.snapshot(env['authority'], env['owner'].actor.subject)['groups']:
        for project in group['projects']:
            for row in project['rows']:
                if row['session_id'] == sid:
                    return group['key'], row['line']
    return None


@pytest.mark.parametrize('kind', ['process', 'subagent'])
def test_a_turn_that_ends_with_background_work_out_is_in_progress(env, background, kind):
    async def go():
        pid, sid = await board_chat(env, repo='')
        end = background(sid, kind)
        turn(env, sid, 'Merge the update', 'Plain 0.9.0 fails 20 tests. The build is still compiling; I will message you.')
        assert (await listed(env, pid))['status'] == 'running'
        assert oracle(env, sid) == ('running', 'Waiting on background work')
        # Nothing left running: a report asks for nothing.
        end()
        card = await listed(env, pid)
        assert card['status'] == 'done' and card['detail'].startswith('Plain 0.9.0'), card
        assert oracle(env, sid)[0] == 'done'
    run(go(), env)


def test_a_card_waits_in_progress_for_its_compute_job(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        env['authority'].compute_owners = frozenset({sid})
        turn(env, sid, 'Train the model', 'It is queued for tonight.')
        assert (await listed(env, pid))['status'] == 'running'
        env['authority'].compute_owners = frozenset()
        assert (await listed(env, pid))['status'] == 'done'
    run(go(), env)


def test_background_work_that_wakes_nobody_does_not_hold_a_result(env, background):
    async def go():
        pid, sid = await board_chat(env, repo='')
        background(sid, notify=False)
        background('another-chat')
        turn(env, sid, 'Start the dev server', 'The server is up. Please review the page.')
        assert (await listed(env, pid))['status'] == 'done'
        assert oracle(env, sid)[0] == 'done'
    run(go(), env)


@pytest.mark.parametrize('declared', [False, True])
def test_a_ready_pull_request_waits_until_the_session_stops_working(env, github, background, declared):
    """The chat opened a pull request it will merge itself once its checks finish."""
    async def go():
        pid, sid = await board_chat(env)
        end = background(sid)
        claimed = start(env, sid, 'Merge it when its done')
        if declared:
            project_board_sessions.complete_from_agent(env['authority'], sid)
        reply = 'Will do. The PR is open, and I will merge it once the UI journeys finish.'
        write(env, sid, {'role': 'user', 'content': 'Merge it when its done'},
              *opened('create', 'gh pr create --fill', f'https://github.com/{REPO}/pull/9\n'),
              {'role': 'assistant', 'content': reply})
        finish(env, claimed, reply)
        card = await listed(env, pid)
        assert (card['status'], card['pr']['number']) == ('running', 9), card
        assert oracle(env, sid)[0] == 'running'
        # The finished run wakes it: still working.
        waking = start(env, sid, 'Background process proc_1 finished', automation=True)
        end()
        assert (await listed(env, pid))['status'] == 'running'
        finish(env, waking, 'The journeys passed. PR #9 is yours to merge.')
        assert (await listed(env, pid))['status'] == 'pr_open'
        assert oracle(env, sid)[0] == 'done', 'a ready pull request is the agents to land'
    run(go(), env)


def test_a_question_reaches_the_user_while_background_work_runs(env, background):
    async def go():
        pid, sid = await board_chat(env, repo='')
        background(sid)
        turn(env, sid, 'Ship it', 'The build is running.\nShould I publish it to beta or main?')
        await needs(env, pid, sid, 'Should I publish it to beta or main?')
        # A wake turn that is already writing does not answer it, even with nothing memoized.
        waking = start(env, sid, 'Background process proc_1 finished', automation=True)
        write(env, sid, {'role': 'user', 'content': 'Background process proc_1 finished',
                         'display_kind': 'process_complete'}, {'role': 'assistant', 'content': 'Reading the log.'})
        env['authority'].__dict__.pop('_board_questions', None)
        assert (await listed(env, pid))['detail'] == 'Should I publish it to beta or main?'
        assert oracle(env, sid) == ('needs_you', 'Should I publish it to beta or main?')
        finish(env, waking, '[SILENT]')
    run(go(), env)


def test_a_failed_turn_goes_to_its_manager_even_with_background_work_out(env, background):
    async def go():
        pid, sid = await board_chat(env, repo='')
        background(sid)
        claimed = start(env, sid, 'Ship it')
        finish(env, claimed, 'The provider refused the request', outcome='failed')
        assert (await listed(env, pid))['status'] == 'running'
        assert asks.open_for(authority_persistence(env['authority']), sid)['level'] == 'manager'
    run(go(), env)


def test_a_notification_keeps_an_open_question_and_a_report_after_it_asks_nothing(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Merge the update', 'Plain 0.9.0 fails 20 tests. Should I ship it?')
        await needs(env, pid, sid, 'Should I ship it?')
        assert oracle(env, sid) == ('needs_you', 'Should I ship it?')
        waking = start(env, sid, 'Background process proc_1 finished', automation=True)
        assert (await listed(env, pid))['status'] == 'needs_you'
        finish(env, waking, 'The build passed.')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('needs_you', 'Should I ship it?')
        turn(env, sid, 'Yes, ship it', 'Shipped.')
        assert (await listed(env, pid))['status'] == 'done'
        assert oracle(env, sid)[0] == 'done'
    run(go(), env)


def test_a_chat_outside_projects_waiting_on_background_work_is_not_done(env, background):
    async def go():
        sid = await create(env, 'loose')
        end = background(sid)
        turn(env, sid, 'Build it', 'Building; I will report back.')
        assert oracle(env, sid) == ('running', 'Waiting on background work')
        end()
        assert oracle(env, sid) == ('done', 'Building; I will report back.')
    run(go(), env)


def test_a_silent_notification_puts_a_waiting_card_back_and_tells_home_once(env, monkeypatch):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Merge the update', 'Plain 0.9.0 fails 20 tests. Should I ship it?')
        await needs(env, pid, sid, 'Should I ship it?')

        def report(card):
            project = SimpleNamespace(id=pid)
            with projects_db.connect_closing() as db:
                session_home_projects.record_board(db, project, [card], home_started=0)
                return db.execute("SELECT COUNT(*) FROM project_manager_notices WHERE home_kind='needs_you'").fetchone()[0]
        def turns(card):
            return [turn for _, _, turn in supervisor._card_transitions(env['authority'], stored(env, pid), card)]
        card = await listed(env, pid)
        assert report(card) == 1
        told = turns(card)
        waking = start(env, sid, 'Background process proc_1 finished', automation=True)
        assert (await listed(env, pid))['status'] == 'needs_you'
        monkeypatch.setattr(project_board, 'now', lambda: int(time.time()) + 60)  # moved_at has whole seconds
        finish(env, waking, '[SILENT]')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('needs_you', 'Should I ship it?')
        assert report(card) == 1 and turns(card) == told
        # A new question is news.
        turn(env, sid, 'Try again', 'Only 3 tests fail now. Is that good enough?')
        assert report(await needs(env, pid, sid, 'Is that good enough?')) == 2
    run(go(), env)


def test_an_unchanged_board_poll_takes_no_write_lock_and_decodes_no_result_again(env, monkeypatch):
    """The Project Manager reads every card each second, and so does each open board."""
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Do it', 'Did the synthetic thing.')
        assert (await listed(env, pid))['detail'] == 'Did the synthetic thing.'
        writes, decoded = [], []
        ledger = type(authority_persistence(env['authority']).admissions)
        write_lock, settled_result = project_board_sessions.write_txn, ledger.settled_result
        monkeypatch.setattr(project_board_sessions, 'write_txn', lambda db: writes.append(1) or write_lock(db))
        monkeypatch.setattr(ledger, 'settled_result',
                            lambda self, **given: decoded.append(given) or settled_result(self, **given))
        for _ in range(3):
            assert (await listed(env, pid))['status'] == 'done'
        assert (writes, decoded) == ([], [])
        # A new turn is still read, and still lands on the card.
        turn(env, sid, 'And again', 'Did it twice.')
        assert (await listed(env, pid))['detail'] == 'Did it twice.'
        assert writes and len(decoded) == 1
    run(go(), env)


def test_an_unchanged_projection_still_returns_a_concurrent_edit(env):
    """The card read at the start of a poll may be older than what a person just did to it."""
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Do it', 'Did the synthetic thing.')
        await listed(env, pid)
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            row, config = project_board.get(db, pid, 'task'), project_board.settings(db, pid)
            with write_txn(db):
                project_board.update(db, row, title='Renamed meanwhile')
        card = project_board_sessions.refresh(env['authority'], row, config)
        assert card['title'] == 'Renamed meanwhile'
    run(go(), env)


def cut(env, claimed):
    """Settle *claimed* as a gateway restart does, through the owner's own settlement."""
    from gateway.run import _INTERRUPT_REASON_GATEWAY_RESTART
    from gateway.session_results import finish_result
    captured = {'result': {'final_response': '', 'messages': [], 'interrupted': True,
                           'interrupt_message': _INTERRUPT_REASON_GATEWAY_RESTART}, 'usage': {}}
    finish_result(authority_persistence(env['authority']), epoch=env['authority'].epoch, row=admission_row(claimed),
                  response='', outcome='interrupted', result=captured)


def boot(env, sid):
    """The next gateway's resume pass; returns the continuation it started, or None."""
    from gateway.session_restart_resume import resume_at_boot
    authority = env['authority']
    ledger = authority_persistence(authority).admissions
    if not resume_at_boot(authority_persistence(authority), authority.epoch, set()):
        return None
    return ledger.claim(epoch=authority.epoch, session_id=sid)


def test_a_turn_a_restart_cut_stays_in_progress_and_its_own_question_still_asks(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        cut(env, start(env, sid, 'Do the thing'))
        assert (await listed(env, pid))['status'] == 'running'  # the next gateway has not admitted it yet
        again = boot(env, sid)
        assert (await listed(env, pid))['status'] == 'running'
        write(env, sid, {'role': 'user', 'content': 'Do the thing'},
              {'role': 'assistant', 'content': 'Two tests fail. Should I ship it?'})
        finish(env, again, 'Two tests fail. Should I ship it?')
        await needs(env, pid, sid, 'Should I ship it?')
    run(go(), env)


def test_a_question_raised_before_the_cut_survives_the_continuation(env):
    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Do the thing')
        asks.create(authority_persistence(env['authority']), session_id=sid, seq=claimed.seq, project_id=pid,
                    kind='question', text='Which key?', why='Two exist.', level='person')
        cut(env, claimed)
        await listed(env, pid)
        finish(env, boot(env, sid), 'Did the rest.')
        card = await listed(env, pid)
        assert (card['status'], card['detail']) == ('needs_you', 'Which key?'), card
    run(go(), env)


def test_a_cut_wake_of_finished_work_does_not_reopen_it(env, monkeypatch):
    from gateway import session_restart_resume
    monkeypatch.setattr(session_restart_resume, '_forced', lambda: True)

    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Do the thing', 'It is done.')
        project_board_sessions.complete_from_agent(env['authority'], sid)
        assert (await listed(env, pid))['status'] == 'done'
        waking = start(env, sid, 'Background process proc_1 finished', automation=True)
        for _ in range(2):  # the second cut hits the continuation, which must remember it began as a wake
            cut(env, waking)
            assert (await listed(env, pid))['status'] == 'done'
            waking = boot(env, sid)
            assert (await listed(env, pid))['status'] == 'done'
        finish(env, waking, 'The build passed.')
        assert (await listed(env, pid))['status'] == 'done' and stored(env, pid)['completed_by'] == 'agent'
    run(go(), env)


def test_a_continuation_waiting_for_the_backend_is_not_reported_as_a_failure(env):
    from gateway.session_results import finish_result

    async def go():
        pid, sid = await board_chat(env, repo='')
        cut(env, start(env, sid, 'Do the thing'))
        captured = {'result': {'final_response': '', 'messages': [], 'failed': True, 'error': 'no provider',
                               'resolution_failed': True}, 'usage': {}}
        finish_result(authority_persistence(env['authority']), epoch=env['authority'].epoch,
                      row=admission_row(boot(env, sid)), response='', outcome='failed', result=captured)
        card = await listed(env, pid)
        assert card['status'] == 'running' and not card['detail'], card
        assert asks.open_for(authority_persistence(env['authority']), sid) is None
    run(go(), env)


@pytest.mark.parametrize('why', ['too old', 'cut too often'])
def test_a_continuation_that_never_comes_goes_to_the_manager(env, monkeypatch, why):
    from gateway import session_restart_resume

    async def go():
        pid, sid = await board_chat(env, repo='')
        claimed = start(env, sid, 'Do the thing')
        if why == 'too old':
            cut(env, claimed)
            monkeypatch.setattr(session_restart_resume, '_fresh', lambda intent: False)
        else:
            for _ in range(session_restart_resume.MAX_ATTEMPTS):
                cut(env, claimed)
                claimed = boot(env, sid)
            cut(env, claimed)
        assert boot(env, sid) is None
        card = await listed(env, pid)
        ask = asks.open_for(authority_persistence(env['authority']), sid)
        assert card['status'] == 'running' and ask['level'] == 'manager', (card, ask)
    run(go(), env)
