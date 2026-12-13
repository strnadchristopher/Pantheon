"""Authoritative GitHub reads for a chat's explicitly linked PR and its confirmed merge."""
from http.client import HTTPException, HTTPSConnection
import json
import logging
import re

from hermes_cli import github_pr_preview as github
from hermes_constants import get_hermes_home, get_process_hermes_home
from persistence.core.errors import AuthorityRefusal

PENDING_VERIFICATION = 'GitHub accepted the merge. Its destination could not be verified.'

_QUERY = """
query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner, name:$repo) { nameWithOwner defaultBranchRef { name }
    pullRequest(number:$number) {
      number url state isDraft baseRefName headRefOid mergeable mergeStateStatus reviewDecision
      commits(last:1) { nodes { commit { oid statusCheckRollup { state } } } }
    }
  }
}
"""


def _request(method, path, payload):
    # A secondary without its own token/config must never use the OS user's default gh keyring.
    token = github._env_token()
    if not token and (get_hermes_home() == get_process_hermes_home() or github._profile_secret('GH_CONFIG_DIR')):
        token = github.resolve_token()
    if not token:
        raise AuthorityRefusal('github_unavailable', detail='Connect GitHub for this profile')
    connection = HTTPSConnection('api.github.com', timeout=github.REQUEST_TIMEOUT_S)
    try:
        connection.request(method, path, json.dumps(payload), {
            'User-Agent': github.USER_AGENT, 'Content-Type': 'application/json',
            'Accept': 'application/vnd.github+json', 'Authorization': f'Bearer {token}'})
        response = connection.getresponse()
        if response.status != 200:
            raise AuthorityRefusal('github_unavailable', detail=f'GitHub returned HTTP {response.status}')
        result = json.loads(response.read())
        if not isinstance(result, dict):
            raise ValueError('Expected a GitHub object')
        return result
    except (OSError, HTTPException, ValueError) as exc:
        if isinstance(exc, AuthorityRefusal):
            raise
        raise AuthorityRefusal('github_unavailable', detail='GitHub did not return a usable response') from exc
    finally:
        connection.close()


def inspect(repo, number, base_branch):
    owner, name = repo.split('/')
    github.validate_pr_ref(owner, name, number)
    response = _request('POST', '/graphql', {'query': _QUERY, 'variables': {
        'owner': owner, 'repo': name, 'number': number}})
    repository = (response.get('data') or {}).get('repository') or {}
    pr = repository.get('pullRequest') or {}
    if (response.get('errors') or str(repository.get('nameWithOwner', '')).lower() != repo.lower()
            or pr.get('number') != number or str(pr.get('url', '')).lower() != f'https://github.com/{repo}/pull/{number}'.lower()
            or not re.fullmatch('[a-fA-F0-9]{40}', pr.get('headRefOid') or '')
            or not pr.get('baseRefName') or pr.get('state') not in {'OPEN', 'CLOSED', 'MERGED'}):
        raise AuthorityRefusal('github_unavailable', detail='Could not verify the linked pull request')
    expected = base_branch or (repository.get('defaultBranchRef') or {}).get('name')
    nodes = (pr.get('commits') or {}).get('nodes') or []
    commit = (nodes[0].get('commit') or {}) if len(nodes) == 1 else {}
    rollup = commit.get('statusCheckRollup')
    checks = 'NO_CHECKS' if rollup is None else str(rollup.get('state') or 'UNKNOWN')
    state, base, sha = pr['state'], pr['baseRefName'], pr['headRefOid']
    mergeable = (state == 'OPEN' and base == expected and pr.get('isDraft') is False
                 and pr.get('mergeable') == 'MERGEABLE' and pr.get('mergeStateStatus') == 'CLEAN'
                 and 'reviewDecision' in pr and pr['reviewDecision'] in {None, 'APPROVED'}
                 and commit.get('oid') == sha and 'statusCheckRollup' in commit and checks in {'SUCCESS', 'NO_CHECKS'})
    merge_state = str(pr.get('mergeStateStatus') or 'UNKNOWN').lower()
    if merge_state == 'dirty' or pr.get('mergeable') == 'CONFLICTING':
        merge_state = 'merge conflicts'
    elif pr.get('isDraft'):
        merge_state = 'draft'
    elif pr.get('reviewDecision') in {'CHANGES_REQUESTED', 'REVIEW_REQUIRED'}:
        merge_state = pr['reviewDecision'].lower().replace('_', ' ')
    detail = f"{state.lower()}, {merge_state}, checks: {checks.lower()}"
    if base != expected:
        detail += f', base changed to {base}'
    return dict(number=number, repo=repo, url=pr['url'], base=base, head_sha=sha,
                mergeable=mergeable, detail=detail), state


def stored_state(link):
    # Persisted links predate a state field. Both legacy confirmed merges ("Merged")
    # and GitHub observations ("merged, ...") carry their state in the first word.
    detail = link['detail'].lower()
    if detail.startswith('merged'):
        return 'MERGED'
    if detail.startswith('closed'):
        return 'CLOSED'
    if link['detail'] == PENDING_VERIFICATION:
        return 'VERIFYING'
    if detail == 'github status unavailable':
        return 'UNAVAILABLE'
    return 'OPEN'


def terminal_link(stored):
    return stored_state(json.loads(stored)) in {'MERGED', 'CLOSED', 'VERIFYING'}


def merge(link, config, expected_head, expected_base, *, before_write=None):
    if (not link['mergeable'] or config['repo'].lower() != link['repo'].lower() or not expected_head or not expected_base
            or (link['head_sha'], link['base']) != (expected_head, expected_base)):
        raise AuthorityRefusal('revision_conflict', detail='Review the current pull request')
    fresh, _ = inspect(config['repo'], link['number'], config['base_branch'])
    if not fresh['mergeable'] or (fresh['head_sha'], fresh['base']) != (expected_head, expected_base):
        raise AuthorityRefusal('revision_conflict', detail=fresh['detail'])
    if before_write is not None:
        before_write()
    # GitHub compares only the head SHA atomically. Read back the destination after the PUT.
    result = _request('PUT', f"/repos/{fresh['repo']}/pulls/{fresh['number']}/merge", {'sha': fresh['head_sha']})
    if result.get('merged') is not True:
        raise AuthorityRefusal('merge_refused', detail='GitHub did not merge the pull request')
    try:
        observation = inspect(fresh['repo'], fresh['number'], config['base_branch'])
    except Exception:
        # A completed write must remain recorded even if its read-back cannot be decoded.
        logging.getLogger(__name__).warning('Pull request merge verification deferred', exc_info=True)
        observation = None
    return verified_merge(fresh, observation)


def verified_merge(reviewed, observation):
    if not observation or observation[1] != 'MERGED':
        return dict(reviewed, mergeable=False, detail=PENDING_VERIFICATION)
    actual, _ = observation
    detail = 'Merged'
    if (actual['base'], actual['head_sha']) != (reviewed['base'], reviewed['head_sha']):
        detail = (f"Merged into {actual['base']} at {actual['head_sha']}. "
                  f"Confirmed {reviewed['base']} at {reviewed['head_sha']}.")
    return dict(actual, mergeable=False, detail=detail)
