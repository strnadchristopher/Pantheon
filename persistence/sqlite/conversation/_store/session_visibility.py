"""Listing predicates for user activity and empty GUI drafts across compression lineages."""

from persistence.sqlite._holder import StoreHolder
from persistence.sqlite._schema_ddl import _RESET_CHILD_SQL, _sql_json_extract


_USER_MESSAGE_PREDICATE_SQL = (
    "m.role = 'user' AND COALESCE(m.display_kind, '') <> 'hidden' AND (m.active = 1 OR m.compacted = 1)"
)
_USER_MESSAGE_EXISTS_SQL = (
    f"(EXISTS (SELECT 1 FROM messages m WHERE m.session_id = s.id AND {_USER_MESSAGE_PREDICATE_SQL})"
    " OR (s.end_reason = 'compression' AND EXISTS ("
    "WITH RECURSIVE _lin(id) AS ("
    "SELECT s.id "
    "UNION "
    "SELECT child.id FROM _lin "
    "JOIN sessions parent ON parent.id = _lin.id "
    "JOIN sessions child ON child.parent_session_id = parent.id "
    "WHERE parent.end_reason = 'compression'"
    f" AND {_sql_json_extract('child.model_config', '$._branched_from')} IS NULL"
    f" AND {_sql_json_extract('child.model_config', '$._delegate_from')} IS NULL"
    f" AND NOT ({_RESET_CHILD_SQL.format(a='child')})"
    " AND COALESCE(child.source, '') != 'tool'"
    f") SELECT 1 FROM _lin JOIN messages m ON m.session_id = _lin.id WHERE {_USER_MESSAGE_PREDICATE_SQL})))"
)


def _empty_gui_draft_exclusion_sql(holder: StoreHolder) -> str:
    """Keep untitled ``source='gui'`` drafts with zero messages of any role and zero admissions
    (across both the row and any compression continuation lineage) out of listings."""
    has_admissions = bool(holder._read_all(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'session_admissions'"
    ))
    admission_clause = (
        " OR EXISTS (SELECT 1 FROM session_admissions _gui_a WHERE _gui_a.target_session_id = s.id)"
        if has_admissions else ""
    )
    lineage_admission_clause = (
        " OR EXISTS (SELECT 1 FROM session_admissions _gui_la WHERE _gui_la.target_session_id = _lin.id)"
        if has_admissions else ""
    )
    return (
        "(s.source != 'gui' OR COALESCE(TRIM(s.title), '') != '' "
        "OR COALESCE(s.message_count, 0) > 0 "
        "OR EXISTS (SELECT 1 FROM messages _gui_m INDEXED BY idx_messages_session WHERE _gui_m.session_id = s.id)"
        f"{admission_clause}"
        " OR (s.end_reason = 'compression' AND EXISTS ("
        "WITH RECURSIVE _lin(id) AS ("
        "SELECT s.id "
        "UNION "
        "SELECT child.id FROM _lin "
        "JOIN sessions parent ON parent.id = _lin.id "
        "JOIN sessions child ON child.parent_session_id = parent.id "
        "WHERE parent.end_reason = 'compression'"
        f" AND {_sql_json_extract('child.model_config', '$._branched_from')} IS NULL"
        f" AND {_sql_json_extract('child.model_config', '$._delegate_from')} IS NULL"
        f" AND NOT ({_RESET_CHILD_SQL.format(a='child')})"
        " AND COALESCE(child.source, '') != 'tool'"
        ") SELECT 1 FROM _lin JOIN sessions _lin_s ON _lin_s.id = _lin.id WHERE "
        "COALESCE(TRIM(_lin_s.title), '') != '' "
        "OR COALESCE(_lin_s.message_count, 0) > 0 "
        "OR EXISTS (SELECT 1 FROM messages _gui_lm INDEXED BY idx_messages_session WHERE _gui_lm.session_id = _lin.id)"
        f"{lineage_admission_clause})))"
    )
