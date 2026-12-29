"""``session.list`` rows with no stored project (``NULL``) are sorted by folder: the session's cwd resolves to
the project owning it, including subdirectories and linked git worktrees. An explicit assignment wins and an
explicit detach (``""``) is never re-inferred."""
from types import SimpleNamespace

from gateway import session_assist
from hermes_cli import projects_db as pdb
from persistence.conversation.sessions import NewSession
from tests.fixtures.storage_holder import raw_holder


def test_null_membership_is_inferred_from_cwd_and_worktrees(tmp_path, monkeypatch):
    from persistence_assembly import open_persistence, profile_scope
    home = tmp_path / 'home'
    home.mkdir()
    repo = tmp_path / 'GitHub' / 'Pantheon'
    task = tmp_path / 'GitHub' / '.worktrees' / 'Pantheon' / 'task'
    admin = repo / '.git' / 'worktrees' / 'task'
    admin.mkdir(parents=True)
    (admin / 'commondir').write_text('../..\n')
    (repo / 'apps' / 'desktop-gpui').mkdir(parents=True)
    task.mkdir(parents=True)
    (task / '.git').write_text(f'gitdir: {admin}\n')
    with pdb.connect_closing(home / 'projects.db') as conn:
        pid = pdb.create_project(conn, name='Pantheon', folders=[str(repo)])
        explicit = pdb.create_project(conn, name='Explicit', folders=[str(tmp_path / 'Explicit')])

    store = open_persistence(profile_scope(home=home), eager=True)
    try:
        cases = {  # session id: (cwd, stored project_id)
            'exact': (str(repo), None),
            'subdir': (str(repo / 'apps' / 'desktop-gpui'), None),
            'worktree': (str(task), None),
            'no-cwd': (None, None),
            'no-match': (str(tmp_path / 'elsewhere'), None),
            'assigned': (str(repo), explicit),
            'detached': (str(repo), ''),
        }
        for sid, (cwd, stored) in cases.items():
            store.sessions.create(NewSession(session_id=sid, source='cli', cwd=cwd))
            raw_holder(store)._execute_write(lambda conn, s=sid, p=stored: conn.execute(
                'UPDATE sessions SET project_id = ? WHERE id = ?', (p, s)))
        monkeypatch.setattr(session_assist, 'authority_persistence', lambda authority: store)
        monkeypatch.setattr(session_assist, '_home', lambda authority: home)
        monkeypatch.setattr('gateway.agent_identity.authority_persistence', lambda authority: store)
        rows = session_assist.decorate_rows(SimpleNamespace(), [{'session_id': sid} for sid in cases])
        got = {r['session_id']: (r['project'] or {}).get('id') for r in rows}
        assert got == {
            'exact': pid, 'subdir': pid, 'worktree': pid, 'no-cwd': None, 'no-match': None,
            'assigned': explicit, 'detached': None}
        assert session_assist.session_project(SimpleNamespace(), 'worktree')['id'] == pid
        assert session_assist.session_project(SimpleNamespace(), 'detached') is None
    finally:
        store.close()
