"""A project's quick check: one line of text guidance names, stored beside pr_mode."""

import sqlite3

import pytest

from hermes_cli import project_board, projects_db
from persistence.core.errors import AuthorityRefusal


def _config(**overrides):
    return {'open_prs': True, 'repo': 'example/app', 'base_branch': 'beta', 'pr_mode': 'inherit',
            'quick_check': '', **overrides}


def test_guidance_names_the_project_check_then_the_detected_one_then_the_narrowest():
    assert 'run the quick check (`just lint`)' in project_board.guidance(
        _config(quick_check='just lint'), detected_check='scripts/quick-check')
    assert 'run the quick check (`scripts/quick-check`)' in project_board.guidance(
        _config(), detected_check='scripts/quick-check')
    fallback = project_board.guidance(_config())
    assert 'Make the change, run the narrowest check that covers the files you changed, open the pull ' \
           'request, and run heavier verification' in fallback
    assert fallback.endswith('only when the user asks.')


def test_guidance_without_pull_requests_says_nothing_about_a_quick_check():
    for config in (_config(pr_mode='off', quick_check='just lint'),
                   _config(open_prs=False, quick_check='just lint'),
                   _config(repo='', quick_check='just lint')):
        assert 'quick check' not in project_board.guidance(config, detected_check='scripts/quick-check')


def test_verified_on_the_board_means_the_quick_check_passed():
    assert 'verified (for a code change: its quick check passed)' in project_board.BOARD_GUIDANCE
    assert project_board.guidance(_config(repo=''), on_board=True) == project_board.BOARD_GUIDANCE


def test_a_closing_instruction_completes_the_card():
    assert 'in the same turn when you carry out a closing instruction' in project_board.BOARD_GUIDANCE
    assert 'to read' not in project_board.BOARD_GUIDANCE, 'every reply is something to read, so no card would finish'


@pytest.mark.parametrize('value', ['just lint', 'scripts/quick-check', 'cargo check -p app && ruff check .',
                                   'x' * project_board.QUICK_CHECK_MAX, ''])
def test_one_line_checks_are_valid(value):
    assert project_board.valid_quick_check(value)


@pytest.mark.parametrize('value', ['just lint\nrm -rf ~', 'lint\r', 'lint\t-x', 'a\x00b', 'a\u2028b', 'a\u2029b',
                                   'a\x85b', 'lint\u202e', 'zero\u200bwidth', 'x' * (project_board.QUICK_CHECK_MAX + 1),
                                   ' lint', 'lint '])
def test_multi_line_hidden_or_oversized_checks_are_refused(value, tmp_path):
    assert not project_board.valid_quick_check(value)
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='Synthetic')
        with pytest.raises(AuthorityRefusal):
            project_board.configure(db, pid, {'quick_check': value})
        assert project_board.settings(db, pid)['quick_check'] == ''


def test_the_setting_round_trips_and_stays_per_project(tmp_path):
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='Synthetic')
        other = projects_db.create_project(db, name='Other')
        assert project_board.configure(db, pid, {'quick_check': 'just lint'})['quick_check'] == 'just lint'
        assert project_board.settings(db, pid)['quick_check'] == 'just lint'
        assert project_board.settings(db, other)['quick_check'] == ''
        assert project_board.settings(db)['quick_check'] == ''
        with pytest.raises(AuthorityRefusal):
            project_board.configure(db, None, {'quick_check': 'just lint'})
        assert project_board.configure(db, pid, {'quick_check': ''})['quick_check'] == ''


def test_a_database_from_before_the_setting_gains_the_column(tmp_path):
    path = tmp_path / 'projects.db'
    with projects_db.connect_closing(path) as db:
        pid = projects_db.create_project(db, name='Legacy')
        project_board.configure(db, pid, {'pr_mode': 'on'})
    legacy = sqlite3.connect(path)
    legacy.execute('ALTER TABLE projects DROP COLUMN quick_check')
    legacy.commit()
    legacy.close()
    projects_db._INITIALIZED_PATHS.discard(str(path.resolve()))
    with projects_db.connect_closing(path) as db:
        assert project_board.settings(db, pid)['quick_check'] == ''
        assert project_board.settings(db, pid)['pr_mode'] == 'on'
        assert project_board.configure(db, pid, {'quick_check': 'just lint'})['quick_check'] == 'just lint'


def test_detection_needs_the_script_in_the_project_folder(tmp_path):
    assert project_board.detected_quick_check(None) == ''
    assert project_board.detected_quick_check(tmp_path) == ''
    (tmp_path / 'scripts').mkdir()
    (tmp_path / 'scripts' / 'quick-check').write_text('#!/bin/sh\n')
    assert project_board.detected_quick_check(str(tmp_path)) == 'scripts/quick-check'
