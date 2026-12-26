"""Writing-style observation of a person's admitted text, under the owning profile."""
from __future__ import annotations

import logging
from pathlib import Path

logger = logging.getLogger(__name__)


def observe_writing_style(profile_id: str, text: str, admission_id: str) -> None:
    from agent.writing_style import observe
    from gateway.run import _profile_runtime_scope
    try:
        with _profile_runtime_scope(Path(profile_id)):
            observe(text, admission_id)
    except Exception:  # health: allow BLE001 -- an observation never fails an admission
        logger.debug("Writing style observation could not bind the owning profile", exc_info=True)
