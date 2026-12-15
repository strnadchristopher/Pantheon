"""Indexed message candidates for the stored chat listing."""

import re
import sqlite3
from typing import Any

from persistence.sqlite._holder import StoreHolder
from persistence.sqlite._schema_ddl import FTS_STALE_KEY
from persistence.sqlite.conversation._store.compression import (
    _CHAIN_STEP_FOR_SEGMENT_SQL, _CHAIN_STEP_FOR_SEGMENT_WITHOUT_CREATED_SQL,
)
from persistence.sqlite.conversation._store.messages import _decode_content, _decode_display_metadata
from persistence.sqlite.conversation._store.sql_common import _placeholders, escape_like
from session_rules.history_search import has_searchable_chat_phrase
from storage_errors import is_fts_scoped_corruption_error


def chain_search_where(
    where_sql: str, id_needle: str, search_needle: str, *, search_messages: bool,
) -> tuple[str, list[Any]]:
    """Extend the listing filters with ID and text matches over the row's compression chain."""
    params: list[Any] = []
    clauses: list[str] = []

    def like(needle: str) -> str:
        return f"%{escape_like(needle)}%"

    if id_needle:
        clauses.append(
            "EXISTS (SELECT 1 FROM chain cq        WHERE cq.root_id = s.id"
            "          AND LOWER(cq.cur_id) LIKE ? ESCAPE '\\')"
        )
        params.append(like(id_needle))
    if search_needle:
        compact_needle = re.sub(r"[\W_]+", "", search_needle)
        search_clause = (
            "EXISTS (SELECT 1 FROM chain cq JOIN sessions cs ON cs.id = cq.cur_id"
            " WHERE cq.root_id = s.id AND (LOWER(COALESCE(cs.title, '')) LIKE ? ESCAPE '\\'"
            " OR LOWER(cq.cur_id) LIKE ? ESCAPE '\\'"
        )
        params.extend([like(search_needle)] * 2)
        if compact_needle:
            search_clause += (
                " OR REPLACE(REPLACE(REPLACE(REPLACE(LOWER(COALESCE(cs.title, '')),"
                " '-', ''), '_', ''), '.', ''), ' ', '') LIKE ? ESCAPE '\\'"
            )
            params.append(like(compact_needle))
        message_clause = " OR s.id IN (SELECT id FROM message_hits)" if search_messages else ""
        clauses.append(f"({search_clause})){message_clause})")
    if not clauses:
        return where_sql, params
    combined = " AND ".join(clauses)
    return (f"{where_sql} AND {combined}" if where_sql else f"WHERE {combined}"), params


def read_history_search_page(
    holder: StoreHolder, query: str, params: list[Any], needle: str, *,
    exclude_sources: list[str], include_hidden: bool, include_archived: bool,
) -> list[sqlite3.Row]:
    """Look up FTS hits once, deduplicate them by segment, then walk their canonical compression ancestry."""
    if holder._fts_enabled and "\x00" not in needle:
        source_filter = f"AND hit.source NOT IN ({_placeholders(exclude_sources)})" if exclude_sources else ""
        hidden_filter = "" if include_hidden else "AND hit.hidden = 0"
        archive_filter = "" if include_archived else "AND hit.archived = 0"
        cte = f"""
            WITH RECURSIVE message_hits(id) AS (
                SELECT m.session_id
                FROM messages_fts
                CROSS JOIN messages m ON m.id = messages_fts.rowid
                JOIN sessions hit ON hit.id = m.session_id
                WHERE messages_fts MATCH ?
                  AND NOT EXISTS (SELECT 1 FROM state_meta WHERE key = ?)
                  AND m.role IN ('user', 'assistant')
                  AND (m.active = 1 OR m.compacted = 1)
                  AND COALESCE(m.display_kind, '') = ''
                  {source_filter} {hidden_filter} {archive_filter}
                  AND chat_phrase_matches(m.role, m.content, m.display_kind, m._compressed_summary, m.display_metadata)
                UNION
                SELECT segment.parent_session_id
                FROM message_hits h
                JOIN sessions segment ON segment.id = h.id
                WHERE segment.id = ({_CHAIN_STEP_FOR_SEGMENT_SQL})
            ),
        """
        folded_needle = needle.casefold()
        # Legacy inline FTS concatenates tool fields into its content column. Confirm the
        # phrase against display text even on current indexes, which also index raw content parts.
        def matches(role, content, kind, summary, metadata) -> bool:
            return has_searchable_chat_phrase({
                "role": role, "content": _decode_content(content), "display_kind": kind,
                "_compressed_summary": bool(summary), "display_metadata": _decode_display_metadata(metadata),
            }, folded_needle)

        phrase = 'content : "' + needle.replace('"', '""') + '"'
        binds = [phrase, FTS_STALE_KEY, *exclude_sources, *params]

        def read(conn: sqlite3.Connection) -> list[sqlite3.Row]:
            conn.create_function("chat_phrase_matches", 5, matches, deterministic=True)
            try:
                return conn.execute(cte + query, binds).fetchall()
            except sqlite3.OperationalError as exc:
                if "no such column:" not in str(exc) or ".created_source" not in str(exc):
                    raise
                legacy = cte.replace(_CHAIN_STEP_FOR_SEGMENT_SQL, _CHAIN_STEP_FOR_SEGMENT_WITHOUT_CREATED_SQL)
                return conn.execute(legacy + query, binds).fetchall()
            finally:
                conn.create_function("chat_phrase_matches", 5, None)

        try:
            return holder._read_retrying_ioerr(read)
        except sqlite3.DatabaseError as exc:
            if str(exc) != "no such table: messages_fts" and not is_fts_scoped_corruption_error(exc):
                raise
    # Detached or unavailable FTS leaves metadata matches available without a transcript scan.
    return holder._read_all("WITH RECURSIVE message_hits(id) AS (SELECT NULL WHERE 0), " + query, params)
