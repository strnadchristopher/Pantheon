"""Generation-bound projection/control of the existing blocking approval queue.

Ordinary approvals and clarify prompts share the existing native waiters.
Secret/sudo prompts remain native; no response is published or journaled here.
"""
from copy import deepcopy
import time

from gateway.session_prompt_hooks import PromptTable
from persistence.core.errors import AuthorityRefusal
from approval.gate import list_gateway_approvals, resolve_gateway_approval


def _outcome(choice):
    return 'denied' if choice == 'deny' else 'approved'


class PendingControls:
    def __init__(self, events):
        self.events = events
        self.pending = PromptTable()  # a prompt leaving it is settled for observers
        self.remote_responders = {}
        self.deadlines = {}  # prompt id -> monotonic end of its wait

    def register(self, session_id, route, generation, data, *, timeout_s=None):
        from gateway.run import _redact_approval_command
        with self.events.lock:
            prompt_id = data['request_id']
            choices = ['once', 'deny']
            if data.get('allow_session', True) and not data.get('smart_denied', False):
                choices.append('session')
            if data.get('allow_permanent', True) and not data.get('smart_denied', False):
                choices.append('always')
            prompt = {'kind': 'approval', 'prompt_id': prompt_id,
                      'execution_generation': generation,
                      'command': _redact_approval_command(data.get('command', '')),
                      'description': _redact_approval_command(data.get('description', '')),
                      'choices': choices}
            if 'edit' in data:
                prompt['edit'] = deepcopy(data['edit'])
                prompt['choices'] = ['once', 'deny']
            # What the prompt touches and why it asks, when its gate says so.
            if data.get('targets'):
                prompt['targets'] = [_redact_approval_command(str(path)) for path in data['targets']][:20]
            if data.get('why'):
                prompt['why'] = _redact_approval_command(data['why'])
            if timeout_s is not None:
                prompt['timeout_s'] = timeout_s
                self.deadlines[prompt_id] = time.monotonic() + timeout_s
            self.pending[prompt_id] = (route, prompt)
            self.events.publish(session_id, prompt, event_type='approval.request')

    def register_clarify(self, session_id, generation, entry, *, timeout_s=None):
        from gateway.run import _redact_approval_command
        with self.events.lock:
            prompt = {"kind": "clarify", "prompt_id": entry.clarify_id,
                      "execution_generation": generation,
                      "question": _redact_approval_command(entry.question),
                      "choices": [_redact_approval_command(c) for c in entry.choices or []],
                      "multi_select": entry.multi_select}
            if timeout_s is not None:
                prompt["timeout_s"] = timeout_s
            self.pending[entry.clarify_id] = (entry, prompt)
            self.events.publish(session_id, prompt, event_type="clarify.request")

    def _waiting(self, prompt_id, route, prompt):
        return prompt_id in self.remote_responders or (
            not route.event.is_set() if prompt['kind'] == 'clarify' else
            any(p['request_id'] == prompt_id for p in list_gateway_approvals(route)))

    def first_waiting(self, generation):
        """Observe a board card without settling a newer generation's requests."""
        with self.events.lock:
            return next((deepcopy(prompt) for pid, (route, prompt) in self.pending.items()
                         if prompt['execution_generation'] == generation and self._waiting(pid, route, prompt)), None)

    def waiting_kinds(self):
        """Kinds of the prompts still parked on the user, without pruning or publishing (the
        teammate-wait strip polls this from another bot's chat; ``snapshot`` stays the viewer's)."""
        with self.events.lock:
            return sorted({prompt['kind'] for prompt_id, (route, prompt) in self.pending.items()
                           if self._waiting(prompt_id, route, prompt)})

    def settle(self, session_id, prompt_id, outcome=None):
        """Take one prompt off the table and tell its viewers how it ended, when that is known."""
        _, prompt = self.pending[prompt_id]
        del self.pending[prompt_id]
        self.remote_responders.pop(prompt_id, None)
        self.deadlines.pop(prompt_id, None)
        self._publish_settled(session_id, prompt, outcome)
        return prompt

    def _publish_settled(self, session_id, prompt, outcome):
        self.events.publish(session_id, {'prompt_id': prompt['prompt_id'],
                                         'execution_generation': prompt['execution_generation'],
                                         **({'outcome': outcome} if outcome else {})},
                            event_type=prompt['kind'] + '.settled')

    def expire(self, session_id, prompt):
        """Nobody answered *prompt* in time. A ``snapshot`` may have pruned it a moment earlier; the
        outcome is still told, or its viewers would see the prompt vanish without a reason."""
        with self.events.lock:
            if prompt['prompt_id'] in self.pending:
                self.settle(session_id, prompt['prompt_id'], 'timeout')
            else:
                self._publish_settled(session_id, prompt, 'timeout')

    def snapshot(self, session_id, generation):
        with self.events.lock:
            for prompt_id, (route, prompt) in list(self.pending.items()):
                active = self._waiting(prompt_id, route, prompt)
                if prompt['execution_generation'] != generation or not active:
                    self.settle(session_id, prompt_id)
            return tuple(self._shown(prompt) for _, prompt in self.pending.values())

    def _shown(self, prompt):
        """A viewer joining late counts down from what is left, not from the whole window."""
        deadline = self.deadlines.get(prompt['prompt_id'])
        left = {} if deadline is None else {'remaining_s': max(round(deadline - time.monotonic()), 0)}
        return {**deepcopy(prompt), **left}

    def respond(self, session_id, generation, prompt_id, response, *, kind="approval"):
        from gateway.notifications import note_answered
        with self.events.lock:
            self.snapshot(session_id, generation)
            entry = self.pending.get(prompt_id)
            if entry is None:
                return {'status': 'already_resolved', 'prompt_id': prompt_id}
            route, prompt = entry
            if prompt['kind'] != kind:
                raise AuthorityRefusal('invalid_params')
            if prompt_id in self.remote_responders:
                field = 'answer' if kind == 'clarify' else 'choice'
                if (not isinstance(response, dict) or set(response) != {field}
                        or not isinstance(response[field], str) or len(response[field]) > 16384
                        or (kind == 'approval' and response[field] not in prompt['choices'])):
                    raise AuthorityRefusal('invalid_params')
                self.remote_responders[prompt_id](kind, prompt_id, response[field])
                note_answered(prompt_id)
                self.settle(session_id, prompt_id, _outcome(response['choice']) if kind == 'approval' else None)
                return {'status': 'resolved', 'prompt_id': prompt_id}
            if kind == 'clarify':
                from approval.clarify_gateway import SKIPPED, resolve_gateway_clarify
                if (not isinstance(response, dict) or set(response) != {'answer'}
                        or not isinstance(response['answer'], str)):
                    raise AuthorityRefusal('invalid_params')
                # An empty answer is the documented skip; the waiter reads a bare "" as a timeout.
                resolved = resolve_gateway_clarify(prompt_id, response['answer'] if response['answer'].strip() else SKIPPED)
                if resolved:
                    note_answered(prompt_id)
                self.snapshot(session_id, generation)
                return {'status': 'resolved' if resolved else 'already_resolved', 'prompt_id': prompt_id}
            if not isinstance(response, dict) or set(response) != {'choice'} or response['choice'] not in prompt['choices']:
                raise AuthorityRefusal('invalid_params')
            # The tools lock arbitrates native taps versus attached responders;
            # an exact request ID can never consume the next FIFO approval.
            resolved = resolve_gateway_approval(route, response['choice'], request_id=prompt_id)
            if resolved:
                note_answered(prompt_id)
                self.settle(session_id, prompt_id, _outcome(response['choice']))
            self.snapshot(session_id, generation)
            return {'status': 'resolved' if resolved else 'already_resolved', 'prompt_id': prompt_id}
