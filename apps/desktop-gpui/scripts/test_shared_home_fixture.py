"""Shared Home fixture resolution never forks or redelivers on another resume."""
import os
import unittest
from unittest.mock import patch

from fixture import Fixture
from transcript_fixture import FORMER_HOME, HOME, HOME_ATTENTION, HOME_QUESTION, HOME_TASK, HOME_TASK_PROMPT, HOME_TASK_TITLE, finish_home_dispatch


class SharedHomeFixture(unittest.TestCase):
    def test_resume_and_reply_reuse_one_server_conversation(self):
        with patch.dict(os.environ, {'PARITY_HOME_ONLY': '1'}, clear=True):
            state = Fixture(first_run=False)
            state.desktop = True
            first = state.request('session.resume', {'home': True, 'session_id': ''})
            state.request('session.resume', {'session_id': HOME})
            second = state.request('session.resume', {'home': True, 'session_id': FORMER_HOME})
        self.assertEqual(first['session_id'], FORMER_HOME)
        self.assertEqual(second['session_id'], HOME)
        self.assertEqual([m['content'] for m in second['messages']],
                         [HOME_QUESTION, 'New thread started', HOME_ATTENTION])
        self.assertEqual(second['display_messages'][1]['display_kind'], 'home_thread_boundary')
        self.assertEqual(second['info']['session_project']['name'], 'Packaging')
        self.assertEqual(state.creates, {})

    def test_task_fixture_opens_a_separate_running_session(self):
        with patch.dict(os.environ, {'PARITY_HOME_ONLY': '1'}, clear=True), patch('fixture.write'):
            state = Fixture(first_run=False)
            state.request('session.resume', {'session_id': HOME})
            state.submit(HOME, {'input_id': 'dispatch', 'text': HOME_TASK_PROMPT})
            self.assertTrue(state.snapshot(HOME)['running'])
            finish_home_dispatch(state)
            home = state.snapshot(HOME)
            child = state.request('session.resume', {'session_id': HOME_TASK})
        self.assertFalse(home['running'])
        self.assertTrue(child['running'])
        self.assertEqual(home['messages'][-1]['display_metadata']['home_task'], {
            'session': HOME_TASK, 'title': HOME_TASK_TITLE, 'phase': 'started',
        })
        self.assertEqual(child['messages'], [{'role': 'user', 'content': HOME_TASK_PROMPT}])
        self.assertEqual(state.creates, {})


if __name__ == '__main__':
    unittest.main()
