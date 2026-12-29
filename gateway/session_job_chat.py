"""One durable conversation per job (routine), opened from the job's details.

The binding is the job's id. The chat learns which job it is about once per context, and reads the setup,
the recent runs and their output with ``this_job`` when it needs them, so no run log rides along on a turn.
Changes go through the ordinary ``cronjob_manage`` tool.
"""
import asyncio
from contextlib import contextmanager
from functools import partial
import os
from pathlib import Path
import re
from typing import Literal
import uuid

from pydantic import BaseModel, ConfigDict, Field, ValidationError

from gateway.owner_identity import host_owner_subject, same_owner
from gateway.session_ancillary import physical_target
from gateway.session_authorities import async_owner_scope, require_serving
from gateway.session_contract import SessionRef
from gateway.session_coordinator_tools import check_claim, scoped_tools, tool_turn
from gateway.session_persistence import authority_persistence
from gateway.session_project_manager import keep_out_of_chat_lists, short_line
from gateway.session_runtime_workers import track_mutation, tracked_write
from persistence.authority.bindings import local_session_id
from persistence.authority.vocabulary import JOB_CHAT_SESSION_PREFIX as _KEY
from persistence.conversation.messages import ConversationRequest
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.canonical_sessions import RoutineChatParams

_TOOLSET = 'job_chat'
_TOOL = 'this_job'
_RUNS = 10
_ERROR_CHARS = 500
_OUTPUT_CHARS = 8000
_OUTPUT_NAME = re.compile(r'[0-9_-]{1,40}\.md')

_ABOUT = """This conversation is about one job: "{name}" (job_id {id}). The user opened it from that job's details
to talk about, fix or improve it, so "it" means this job unless they say otherwise."""
_CRON = """Read what you need with this_job before answering: setup (schedule, prompt, model, delivery), runs (recent
outcomes and errors) and output (what one run wrote). Read again when it matters; earlier reads go stale.
Change it with cronjob_manage and this job_id. Change its model only when the user asks, with
`pantheon cron edit {id} --model`. Run, pause or remove it only when the user asks. Say briefly what changed."""
_WEBHOOK = """It runs when its webhook is called, not on a schedule. Read its recent outcomes with this_job runs. Change
it through `pantheon webhook` (the webhook-subscriptions skill explains how). Say briefly what changed."""
_NO_TOOL = 'this_job is unavailable in this turn; read the job with cronjob_manage or `pantheon cron` instead.'
_GONE = 'This conversation was about a job that no longer exists. Say so before doing anything else with it.'


class JobRead(BaseModel):
    model_config = ConfigDict(extra='forbid', strict=True, str_strip_whitespace=True)
    action: Literal['setup', 'runs', 'output']
    file: str = Field(default='', max_length=60, description='For output: a file named by runs. Default: the newest.')


def is_job_chat(store, session_id):
    return job_of(store, session_id) is not None


def job_chats(store):
    """Map logical session IDs to job IDs within this profile."""
    return {entry.value: entry.key[len(_KEY):] for entry in store.state_meta.list_prefix(_KEY)}


def job_of(store, session_id):
    bindings = job_chats(store)
    if not bindings or session_id in bindings:
        return bindings.get(session_id)
    row = store.sessions.get(session_id)
    return bindings.get(row.chat_id) if row is not None else None


@contextmanager
def _job(home, job_id):
    """``(jobs module, the job, is it a webhook)`` in the owning profile's store; the job is None once deleted."""
    from cron import routine_webhooks
    from hermes_cli.web_server_cron import _cron_store_scope
    with _cron_store_scope(home) as jobs:
        found = next((job for job in jobs.list_jobs(True) if job['id'] == job_id), None)
        if found is not None:
            yield jobs, found, False
            return
        hooks = routine_webhooks.inventory(home, None)
        yield jobs, next((hook for hook in hooks if hook['id'] == job_id), None), True


def _load(home, job_id):
    with _job(home, job_id) as (_, job, webhook):
        return job, webhook


# -- the conversation --------------------------------------------------------------------------------

async def resolve_rpc(connection, ref, params):
    try:
        request = RoutineChatParams.model_validate(params, strict=True)
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    return await resolve(connection.authority, connection.actor, request.id)


async def resolve(authority, actor, job_id):
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if 'session:read' not in actor.capabilities or not same_owner(host_owner_subject(), actor.subject):
        raise AuthorityRefusal('permission_denied')
    return await asyncio.shield(track_mutation(authority, _resolve(authority, actor, job_id)))


async def _resolve(authority, actor, job_id):
    from gateway.session_local import commit_local_session, stage_local_session
    from gateway.session_local_migration import resolve_local_target
    from gateway.session_local_recovery import restore_local_session
    from gateway.session_local_title import title_new_session

    lock = authority.__dict__.setdefault('_job_chat_resolve_lock', asyncio.Lock())
    async with async_owner_scope(authority), lock:
        job, _ = await asyncio.to_thread(_load, Path(authority.profile_id), job_id)
        if job is None:
            raise AuthorityRefusal('not_found', field='id')
        store = authority_persistence(authority)
        saved = await asyncio.to_thread(store.state_meta.get, _KEY + job_id)
        # Retention may have removed the old conversation; the job then starts a new one.
        if saved and await asyncio.to_thread(store.sessions.get, saved) is not None:
            ref = resolve_local_target(authority, actor, store.lineage.tip(saved))
            await keep_out_of_chat_lists(authority, store, saved)
            return {'session_id': ref.session_id, 'created': False}
        if 'session:create' not in actor.capabilities:
            raise AuthorityRefusal('permission_denied')
        request_id = f'job-chat:{job_id}:{uuid.uuid4().hex}'
        sid = local_session_id(authority.profile_id, actor.subject, request_id)
        params = dict(source='gui', request_id=request_id, follow_profile_config=True)
        folder = job.get('workdir')
        if isinstance(folder, str) and os.path.isabs(folder) and await asyncio.to_thread(os.path.isdir, folder):
            params.update(cwd=folder, cwd_explicit=True)
        staged = stage_local_session(authority, actor, params, hidden=True)
        await tracked_write(authority, partial(commit_local_session, store, epoch=authority.epoch, receipt=staged))
        ref = restore_local_session(authority, sid)
        name = short_line(job.get('name'), 60) or 'Job'
        title = await asyncio.to_thread(store.sessions.next_title_in_lineage, f'Job: {name}')
        await tracked_write(authority, partial(title_new_session, authority, ref, title))
        await keep_out_of_chat_lists(authority, store, sid)
        await tracked_write(authority, partial(store.state_meta.set, _KEY + job_id, sid))
        return {'session_id': ref.session_id, 'created': True}


# -- the turn ----------------------------------------------------------------------------------------

def guidance(authority, sid, api_mode=None):
    """What this conversation is about, once per context: the note rides a user message and is replayed
    with it, so it is sent again only after a compaction, a reset or a change."""
    store = authority_persistence(authority)
    job_id = job_of(store, sid)
    if job_id is None:
        return ''
    from tools.registry import registry
    job, webhook = _load(Path(authority.profile_id), job_id)
    if job is None:
        note = _GONE
    else:
        note = f'{_ABOUT}\n{_WEBHOOK if webhook else _CRON}'.format(
            name=short_line(job.get('name'), 120) or 'Untitled job', id=job_id)
        if api_mode == 'codex_app_server' or registry.get_entry(_TOOL) is None:
            note += f'\n{_NO_TOOL}'
    # The newest note decides: a job's tool can come back after a turn that went without it.
    # A reset leaves the old transcript under the session's own ID, so read the one this turn replays.
    target = physical_target(authority, SessionRef(authority.profile_id, sid))
    newest = next((row.api_content for row in reversed(store.messages.read_conversation(target, ConversationRequest()))
                   if row.role == 'user' and isinstance(row.api_content, str) and _has_note(row.api_content)), '')
    return '' if note in newest and (_NO_TOOL in newest) == (_NO_TOOL in note) else note


def _has_note(text):
    return _ABOUT.partition('"')[0] in text or _GONE in text


@contextmanager
def tool_scope(ctx, owner, policy):
    if owner is None:
        yield
        return
    authority, sid, generation = owner
    bound = (authority, SessionRef(authority.profile_id, sid),
             {'admission_id': f'{sid}-{generation}', 'generation': generation})
    # The store is read last: every chat's turn passes through here.
    if not tool_turn(bound, owner, policy) or job_of(authority_persistence(authority), sid) is None:
        yield
        return
    schema = {'name': _TOOL, 'parameters': JobRead.model_json_schema(),
              'description': "Read the job this conversation is about: its setup, its recent runs, or one run's output."}
    tool = (schema, JobRead, read, f'Check the arguments to {_TOOL}.', "This job's chat is offline.")
    with scoped_tools(ctx, bound, owner, coordinator='job chat', toolset=_TOOLSET, tools=[tool]):
        yield


async def read(authority, ref, row, generation, request):
    async with async_owner_scope(authority):
        check_claim(authority, ref, row, generation)
        job_id = await asyncio.to_thread(job_of, authority_persistence(authority), ref.session_id)
        if job_id is None:
            raise AuthorityRefusal('permission_denied')
        return await asyncio.to_thread(_read, Path(authority.profile_id), job_id, request)


def _read(home, job_id, request):
    with _job(home, job_id) as (jobs, job, webhook):
        if job is None:
            raise AuthorityRefusal('not_found', detail='This job no longer exists.')
        if request.action == 'runs':
            return _runs(home, jobs, job_id, webhook)
        if webhook:
            if request.action == 'setup':
                return {key: job.get(key) for key in ('id', 'name', 'schedule_display', 'state')}
            raise AuthorityRefusal('not_found', detail='A webhook job keeps no output file. Read its runs instead.')
        if request.action == 'setup':
            from cron.job_args import _format_job
            setup = _format_job(job)
            setup.pop('prompt_preview', None)
            return {**setup, 'prompt': job.get('prompt') or ''}
        return _output(jobs, job_id, request.file)


def _clean(text, limit):
    from agent.redact import redact_sensitive_text
    text = redact_sensitive_text(str(text), force=True, redact_url_credentials=True)
    if len(text) <= limit:
        return text
    half = limit // 2
    return f'{text[:half]}\n[... {len(text) - 2 * half} characters left out ...]\n{text[-half:]}'


def _output_files(jobs, job_id):
    folder = jobs._job_output_dir(job_id)
    if not folder.is_dir():
        return []
    return sorted((path for path in folder.iterdir() if _OUTPUT_NAME.fullmatch(path.name)), reverse=True)


def _runs(home, jobs, job_id, webhook):
    from cron import routine_store
    from cron.executions import list_executions
    runs = []
    for row in list_executions(job_id=job_id, limit=_RUNS):
        run = {'status': row['status'], 'started_at': row.get('started_at') or row.get('claimed_at'),
               'finished_at': row.get('finished_at')}
        if row.get('error'):
            run['error'] = _clean(row['error'], _ERROR_CHARS)
        runs.append(run)
    with routine_store.ledger(home) as conn:
        outcomes = [{**row, 'summary': _clean(row.get('summary') or '', _ERROR_CHARS)}
                    for row in routine_store.history(conn, job_id)[:_RUNS]]
    files = [] if webhook else [path.name for path in _output_files(jobs, job_id)[:_RUNS]]
    return {'runs': runs, 'notable_outcomes': outcomes, 'output_files': files}


def _output(jobs, job_id, name):
    path = next((path for path in _output_files(jobs, job_id) if not name or path.name == name), None)
    if path is None:
        raise AuthorityRefusal('not_found', detail='No such output. Read runs for the files this job has.')
    return {'file': path.name, 'text': _clean(path.read_text(encoding='utf-8-sig', errors='replace'), _OUTPUT_CHARS)}
