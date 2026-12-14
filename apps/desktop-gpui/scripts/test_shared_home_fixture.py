"""Shared Home fixture resolution never forks or redelivers on another resume."""
import os
import unittest
from unittest.mock import patch

from fixture import Fixture, FORMER_HOME, HOME, HOME_ATTENTION, HOME_QUESTION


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


if __name__ == '__main__':
    unittest.main()
