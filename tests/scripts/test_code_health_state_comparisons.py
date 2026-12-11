import pytest

from tests.scripts.test_code_health import _repo, _verdict
from tests.scripts.test_code_health_identity import _ts_base


@pytest.mark.parametrize(("path", "raw", "typed", "rule", "fix"), [
    ("approval/gateway_wait.py", 'state == "timeout"', "state == ApprovalWait.TIMEOUT", "HX021", "ApprovalWait"),
    ("cron/executions.py", 'row.get("status") in {"claimed", "running"}',
     'row.get("status") in {ExecutionStatus.CLAIMED, ExecutionStatus.RUNNING}', "HX022", "ExecutionStatus"),
    ("gateway/session_producer_lifecycle.py", '"closed" == row.phase',
     "ProducerTurnPhase.CLOSED == row.phase", "HX023", "ProducerTurnPhase"),
    ("terminal_backends/process_registry.py", 'row._publication != "published"',
     "row._publication != ProcessPublication.PUBLISHED", "HX028", "ProcessPublication"),
    ("persistence/sqlite/authority/_admission_store.py", 'row["status"] != "queued"',
     'row["status"] != AdmissionStatus.QUEUED', "HX027", "AdmissionStatus"),
])
def test_python_owners_require_typed_status_comparisons(path, raw, typed, rule, fix, tmp_path, capsys):
    repo, base = _repo(tmp_path)
    snippet = "from enum import StrEnum\n"
    snippet += f"class {fix}(StrEnum):\n    TIMEOUT = CLAIMED = RUNNING = CLOSED = PUBLISHED = QUEUED = 'fixture'\n"
    def make(comparison):
        return f"{snippet}\ndef check(row, state):\n    return {comparison}\n"
    code, out = _verdict(repo, base, {path: make(raw)}, capsys)
    assert code == 1 and f"{path}:6  {rule}" in out and f"fix: Compare with {fix}" in out
    code, out = _verdict(repo, base, {path: make(typed)}, capsys)
    assert code == 0, out


@pytest.mark.parametrize(("path", "raw", "typed", "rule", "fix"), [
    ("apps/shared/src/json-rpc-gateway.ts", "obj.connectionState === 'open'",
     "obj.connectionState === Connection.Open", "HX024", "Connection"),
    ("apps/desktop/electron/fork-update.ts", "'ready_to_restart' !== obj.phase",
     "ForkUpdatePhase.Ready !== obj.phase", "HX025", "ForkUpdatePhase"),
    ("apps/desktop/src/components/gateway-connecting-overlay.tsx", "obj.phase === 'gone'",
     "obj.phase === ConnectingOverlayPhase.Gone", "HX026", "ConnectingOverlayPhase"),
])
def test_typescript_owners_require_typed_status_comparisons(path, raw, typed, rule, fix, tmp_path, capsys):
    repo, base = _ts_base(tmp_path, {})
    def make(comparison):
        return f"export const check = (obj: object) => {comparison}\n"
    code, out = _verdict(repo, base, {path: make(raw)}, capsys)
    assert code == 1 and f"{path}:1  {rule}" in out and f"fix: Compare with {fix}" in out
    code, out = _verdict(repo, base, {path: make(typed)}, capsys)
    assert code == 0, out
