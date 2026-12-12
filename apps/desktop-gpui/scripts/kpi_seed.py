#!/usr/bin/env python3
"""Seed the KPI fixture transcripts into a stopped gateway's isolated home (run by ``kpi_bench.py``).

Usage: kpi_seed.py HERMES_HOME SPEC_JSON, with SPEC_JSON ``[[session_id, message_count, base_ts], ...]``.
Runs under the project interpreter with the tree on PYTHONPATH. Messages go through the store's own
append path (``store.messages.append``), so rows carry every column the gateway reads; the content
is deterministic markdown with headings, lists, tables, links, quotes, fenced code and tool calls.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path


def body(index: int, role: str) -> str:
    if role == "user":
        return (f"Turn {index}: inspect the profile for module `engine_{index % 12}` and propose targeted "
                f"changes.\n\n- Keep public contracts identical.\n- Keep **p50** and **p95** under budget.")
    parts = [
        f"## Analysis for turn {index}\n\nReviewing `pipeline_{index % 8}.rs` shows **three** allocations per "
        f"frame when *unwrapped* spans are rebuilt. See [trace notes](https://example.com/trace/{index}).",
        f"1. Measure the hot path in `stage_{index}`.\n2. Check **bold**, *italic*, ~~struck~~ and `code`.\n"
        f"3. Keep scrolling smooth.",
        f"> Note {index}: a multi-block message with headings, lists, quotes, tables and code.",
    ]
    if index % 4 == 0:
        lines = "\n".join(f"    let metric_{j} = measure_frame({index}, {j}); // budget 2.0ms" for j in range(10))
        parts.append(f"```rust\npub fn optimize_turn_{index}(input: &[u8]) -> usize {{\n{lines}\n    input.len()\n}}\n```")
    elif index % 4 == 2:
        parts.append(f"| Metric | Before | Target |\n| --- | --- | --- |\n| Open {index} | 180ms | 40ms |\n"
                     f"| Frame {index} | 11.2ms | 2.5ms |")
    else:
        parts.append(f"Findings for turn {index}: " + "Caching shaped lines removes repeated work. " * 3)
    return "\n\n".join(parts)


def messages(session_id: str, count: int, base_ts: float):
    ts, index = base_ts, 0
    while index < count:
        if index % 10 == 4 and index + 2 <= count:
            call = f"call_{session_id[-8:]}_{index}"
            yield {"role": "assistant", "content": "", "timestamp": ts, "tool_calls": [{
                "id": call, "type": "function", "function": {
                    "name": "read_file", "arguments": json.dumps({"path": f"src/mod_{index % 7}.rs", "limit": 80})}}]}
            yield {"role": "tool", "tool_call_id": call, "tool_name": "read_file", "timestamp": ts + 0.2,
                   "content": json.dumps({"path": f"src/mod_{index % 7}.rs",
                                          "content": "\n".join(f"fn line_{k}() -> u64 {{ {k} }}" for k in range(12))})}
            ts, index = ts + 0.5, index + 2
            continue
        role = "user" if index % 2 == 0 else "assistant"
        yield {"role": role, "content": body(index + 1, role), "timestamp": ts}
        ts, index = ts + 1.0, index + 1


def main(home: Path, spec: list) -> None:
    from persistence.conversation.messages import NewMessage
    from persistence_assembly import open_persistence, profile_scope

    store = open_persistence(profile_scope(home=home), eager=True)
    for session_id, count, base_ts in spec:
        last = base_ts
        for message in messages(session_id, int(count), float(base_ts)):
            store.messages.append(session_id, NewMessage.from_live(message))
            last = message["timestamp"]
        print(f"seeded {session_id}: {count} messages, last at {last:.0f}", flush=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]), json.loads(Path(sys.argv[2]).read_text(encoding="utf-8")))
