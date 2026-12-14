"""``subagent.tool`` relays only a child call's phrasable, redacted arguments (``tool_args``)."""
from tui_gateway.contracts.events import SubagentEventPayload
from tui_gateway.tool_progress import _subagent_payload, _subagent_tool_args


def test_only_whitelisted_string_arguments_pass():
    args = {"path": "src/ui.rs", "content": "file body", "query": "private search", "limit": 80,
            "old_string": "x", "pattern": "needle"}
    assert _subagent_tool_args(args) == {"path": "src/ui.rs"}
    assert _subagent_tool_args({"query": "private"}) is None
    assert _subagent_tool_args(None) is None
    assert _subagent_tool_args("not a dict") is None


def test_urls_keep_only_their_origin():
    assert _subagent_tool_args({"url": "https://user:pw@docs.example.com/a/b?token=abc#x"}) == {
        "url": "https://docs.example.com"}
    assert _subagent_tool_args({"urls": ["https://a.example.org/p?q=1", "https://b.example"]}) == {
        "url": "https://a.example.org"}
    assert _subagent_tool_args({"url": "not a url"}) is None


def test_code_keeps_only_its_first_line_and_secrets_are_redacted():
    code = "# Check disk usage\nimport os\nprint(os.environ['OPENAI_API_KEY'])"
    assert _subagent_tool_args({"code": code}) == {"code": "# Check disk usage"}
    secret = "sk-proj-" + "a1B2c3D4e5F6g7H8i9J0" * 2
    relayed = _subagent_tool_args({"command": f"curl -H 'Authorization: Bearer {secret}' https://api.example.com"})
    assert secret not in relayed["command"]
    long = _subagent_tool_args({"command": "echo " + "x" * 2000})
    assert len(long["command"]) <= 400


def test_a_bridged_call_keeps_the_inner_tools_safe_arguments():
    relayed = _subagent_tool_args({"name": "read_file", "arguments": {"path": "README.md", "content": "body"}})
    assert relayed == {"name": "read_file", "arguments": {"path": "README.md"}}


def test_only_tool_events_carry_tool_args_and_the_contract_accepts_them():
    args = {"path": "src/ui.rs", "content": "secret body"}
    payload = _subagent_payload("subagent.tool", "read_file", "ui.rs", {"subagent_id": "a"},
                                show_reasoning=False, args=args)
    assert payload["tool_args"] == {"path": "src/ui.rs"}
    SubagentEventPayload.model_validate(payload)
    assert "tool_args" not in _subagent_payload("subagent.start", None, "goal", {"subagent_id": "a"},
                                                show_reasoning=False, args=args)
    # An emitter without arguments (an older relay) sends no field at all.
    assert "tool_args" not in _subagent_payload("subagent.tool", "read_file", "ui.rs", {"subagent_id": "a"},
                                                show_reasoning=False)
