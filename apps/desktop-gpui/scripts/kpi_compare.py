#!/usr/bin/env python3
"""Print a before/after table from a ``kpi_bench.py`` report.

Usage: kpi_compare.py KPI_REPORT_JSON [BEFORE_LABEL AFTER_LABEL] [--all]

Rows are the headline KPIs (medians across runs, ``kpi-summary.json`` semantics); ``--all`` prints
every numeric leaf. Change is (after - before) / before; negative is faster or smaller.
"""
import json
import sys

HEADLINE = [
    ("cold start: first paint (ms)", "start_first_paint_ms"),
    ("cold start: interactive, sessions listed (ms)", "start_interactive_ms"),
    ("open small (22 msgs): first paint (ms)", "cold_open.small.first_paint_ms"),
    ("open medium (180): first paint (ms)", "cold_open.medium.first_paint_ms"),
    ("open large (540): first paint (ms)", "cold_open.large.first_paint_ms"),
    ("open very large (1800): first paint (ms)", "cold_open.xlarge.first_paint_ms"),
    ("open small: complete (ms)", "cold_open.small.complete_ms"),
    ("open medium: complete (ms)", "cold_open.medium.complete_ms"),
    ("open large: complete (ms)", "cold_open.large.complete_ms"),
    ("open very large: complete (ms)", "cold_open.xlarge.complete_ms"),
    ("reopen very large, warm: first paint (ms)", "warm_reopen_xlarge.first_paint_ms"),
    ("reopen very large, warm: complete (ms)", "warm_reopen_xlarge.complete_ms"),
    ("tab switch p50 (ms)", "tab_switch_ms.p50"),
    ("tab switch p95 (ms)", "tab_switch_ms.p95"),
    ("scroll frame CPU p50 (ms)", "scroll.frame_cpu_ms.p50"),
    ("scroll frame CPU p95 (ms)", "scroll.frame_cpu_ms.p95"),
    ("scroll frame CPU p99 (ms)", "scroll.frame_cpu_ms.p99"),
    ("scroll frame interval p50 (ms)", "scroll.frame_interval_ms.p50"),
    ("scroll frame interval p95 (ms)", "scroll.frame_interval_ms.p95"),
    ("scroll frame interval p99 (ms)", "scroll.frame_interval_ms.p99"),
    ("typing key-to-paint p50 (ms)", "typing_ms.p50"),
    ("typing key-to-paint p95 (ms)", "typing_ms.p95"),
    ("typing frame CPU p50 (ms)", "typing_frame_cpu_ms.p50"),
    ("sidebar close latency (ms)", "sidebar_close.latency_ms"),
    ("sidebar open latency (ms)", "sidebar_open.latency_ms"),
    ("sidebar animation frame CPU p95 (ms)", "sidebar_open.animation_frame_cpu_ms.p95"),
    ("right sidebar open latency (ms)", "right_sidebar_open.latency_ms"),
    ("command palette open latency (ms)", "palette_open.latency_ms"),
    ("gateway session.list p50 (ms)", "gateway.session_list.ms.p50"),
    ("gateway session.resume very large p50 (ms)", "gateway.resume_xlarge.ms.p50"),
    ("gateway session.resume large p50 (ms)", "gateway.resume_large.ms.p50"),
    ("resume RPC in client, very large (ms)", "cold_open.xlarge.resume_rpc_ms"),
]


def main(argv):
    show_all = "--all" in argv
    argv = [a for a in argv if a != "--all"]
    with open(argv[0], encoding="utf-8") as handle:
        report = json.load(handle)
    summary = report.get("summary") or {}
    labels = argv[1:3] if len(argv) >= 3 else list(summary)[:2]
    before, after = (summary[label] for label in labels)
    rows = HEADLINE if not show_all else [(k, k) for k in sorted(set(before) | set(after))]
    print(f"| KPI | {labels[0]} | {labels[1]} | change |\n|---|---:|---:|---:|")
    for name, key in rows:
        b, a = before.get(key), after.get(key)
        change = f"{(a - b) / b * 100:+.0f}%" if isinstance(a, (int, float)) and b else ""
        print(f"| {name} | {b if b is not None else '-'} | {a if a is not None else '-'} | {change} |")
    print(f"\nruns ok: {labels[0]}={before.get('runs_ok')} {labels[1]}={after.get('runs_ok')}")


if __name__ == "__main__":
    main(sys.argv[1:])
