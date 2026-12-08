# Model tools

- Treat core registration as a last resort. Prefer a toolset with a concrete consumer and review the full schema cost.
- Surface capability belongs to the session. Test that a capable and incapable client can share one backend without exposing each other's tools.
- Keep browser attachment, launch, and lifecycle distinct. Preserve a single browser owner when adding another call site.
- Keep delegated children in their own conversation and approval scope, and preserve task ownership and cancellation through nested calls.
- Keep long-form tool and skill results complete where the model needs the entire instruction.
- Evolve backends behind their shared interface when a second implementation needs the same contract.
- Put vision embed limits in the shared history budget because retained tool results are sent again on later calls.
- Keep child process environment and MCP trust tied to the served profile.
- Preserve parent-first process termination so a supervisor can reap its children.

- MCP topic modules are `models`, `manager`, `connection`, `transport`, `handlers`, `policy`, `schema`, and `errors`; profile trust is recorded in `handlers._record_scope_trust`.

Checks include `scripts/check_tool_discovery.py`, `tests/ci/test_prompt_surface.py`, and tool and delegation tests under `tests/tools/` and `tests/agent/`.
