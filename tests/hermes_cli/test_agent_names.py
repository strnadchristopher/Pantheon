"""Names of Project Managers and thread agents: given once, kept, never shared while in use."""
import sqlite3

from hermes_cli import agent_names, projects_db


def _add_card(db, project, session, status):
    db.execute("INSERT INTO project_cards(project_id, id, owner, session_id, body, title, status) "
               "VALUES(?,?,'o',?,'b','t',?)", (project, session, session, status))


def test_the_shipped_list_is_long_and_has_no_repeats():
    names = agent_names.names()
    assert len(names) > 500 and len({name.casefold() for name in names}) == len(names)
    assert all(name.isalpha() and name[0].isupper() for name in names)


def test_projects_from_before_names_get_one_manager_each_and_keep_it(tmp_path):
    path = tmp_path / 'projects.db'
    with projects_db.connect_closing(path) as db:
        ids = [projects_db.create_project(db, name=f'P{n}') for n in range(5)]
    with sqlite3.connect(path) as raw:
        raw.execute('ALTER TABLE projects DROP COLUMN manager_name')
        raw.execute('DROP TABLE thread_agents')
    raw.close()

    def read():
        projects_db._INITIALIZED_PATHS.clear()  # what a restarted process sees
        with projects_db.connect_closing(path) as db:
            return [projects_db.get_project(db, pid).manager_name for pid in ids]

    named = read()
    assert all(named) and len(set(named)) == 5
    with projects_db.connect_closing(path) as db:
        projects_db.update_project(db, ids[0], name='Renamed')
    assert read() == named


def test_threads_in_use_never_share_a_name_and_a_finished_ones_can_return(tmp_path, monkeypatch):
    monkeypatch.setattr(agent_names, 'names', lambda: ('Ada', 'Ben', 'Cal'))
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='P')
        manager = projects_db.get_project(db, pid).manager_name
        first, second = agent_names.name_thread(db, 'one'), agent_names.name_thread(db, 'two')
        assert {manager, first, second} == {'Ada', 'Ben', 'Cal'}
        assert agent_names.name_thread(db, 'one') == first
        _add_card(db, pid, 'one', 'done')
        _add_card(db, pid, 'two', 'running')
        db.commit()
        assert agent_names.name_thread(db, 'three') == first
        assert agent_names.name_thread(db, 'four') in agent_names.names()  # past the list's end, still named
