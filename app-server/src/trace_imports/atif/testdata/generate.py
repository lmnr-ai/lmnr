"""Regenerates `sdk_parity.json`: every trajectory of the lmnr-atif spec (its
fixtures and writer golden files), plus plain ATIF cases, with what the Python
SDK reads from it: each LLM call's input and tools (`trajectory/reader.py`), and
the spans the Harbor plugin replays it as (`integrations/harbor/trajectory.py`).
`tests.rs` checks that an upload converts to the same.

    cd lmnr-python && uv run python <this file> spec/lmnr-atif <out.json>
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter

from lmnr import Laminar
from lmnr.integrations.harbor.trajectory import TrajectoryConverter, parse_timestamp_ns
from lmnr.opentelemetry_lib import tracing
from lmnr.sdk.trajectory import reader
from lmnr.sdk.trajectory.reader import TrajectoryExtension

PLAIN = {
    # terminus-2: one output per step without a call id, a bare model name,
    # and ties between timestamps.
    "plain-terminus": {
        "schema_version": "ATIF-v1.6",
        "session_id": "unknown",
        "agent": {"name": "terminus-2", "version": "2", "model_name": "anthropic/claude-x"},
        "steps": [
            {"step_id": 1, "source": "system", "message": "You are an agent.", "timestamp": "2026-01-01T00:00:00Z"},
            {"step_id": 2, "source": "user", "message": "List files.", "timestamp": "2026-01-01T00:00:00Z"},
            {
                "step_id": 3, "source": "agent", "message": "Listing.", "model_name": "claude-x-20260101",
                "timestamp": "2026-01-01T00:00:05Z", "reasoning_content": "ls will do",
                "tool_calls": [
                    {"tool_call_id": "a", "function_name": "keys", "arguments": {"k": "cd /"}},
                    {"tool_call_id": "b", "function_name": "keys", "arguments": {"k": "ls"}},
                ],
                "observation": {"results": [{"content": "a.txt"}]},
                "metrics": {"prompt_tokens": 100, "completion_tokens": 20, "cached_tokens": 10, "cost_usd": 0.5,
                            "extra": {"reasoning_tokens": 7}},
            },
            {"step_id": 4, "source": "agent", "message": "a.txt", "timestamp": "2026-01-01T00:00:05Z"},
        ],
    },
}


def inputs(trajectory: dict[str, Any], parent: TrajectoryExtension | None = None) -> list[Any]:
    ext = TrajectoryExtension.read(trajectory, parent=parent)
    steps = reader.steps_of(trajectory)
    out = [
        {
            "messages": reader.input_messages(steps, i, ext),
            "tools": reader.tool_definitions(trajectory, step, ext) or [],
        }
        for i, step in enumerate(steps)
        if step.get("source") == "agent"
        and not step.get("is_copied_context")
        and step.get("llm_call_count") != 0
    ]
    for sub in reader.dicts(trajectory.get("subagent_trajectories")):
        out += inputs(sub, ext)
    return out


def replayed(trajectory: dict[str, Any], exporter: InMemorySpanExporter) -> list[dict[str, Any]]:
    # `exported` files are not replayed: their spans are already in Laminar.
    trajectory = json.loads(json.dumps(trajectory))
    trajectory.get("extra", {}).get("lmnr", {}).pop("exported", None)
    times = [parse_timestamp_ns(s.get("timestamp")) for s in trajectory["steps"]]
    exporter.clear()
    root = Laminar.start_span("root")
    TrajectoryConverter().emit(
        trajectory, root.get_laminar_span_context(), start_ns=min(t for t in times if t is not None)
    )
    root.end()
    spans = {s.context.span_id: s for s in exporter.get_finished_spans()}

    def path(span: Any) -> list[str]:
        parent = spans.get(span.parent.span_id) if span.parent else None
        return ([*path(parent), span.name] if parent is not None else [])

    out = []
    for span in spans.values():
        if not path(span):
            continue
        attributes = dict(span.attributes)
        out.append(
            {
                "path": path(span),
                "start_ns": span.start_time,
                "end_ns": span.end_time,
                "error": next((e.attributes["exception.message"] for e in span.events), None),
                "attributes": {
                    k: list(v) if isinstance(v, tuple) else v
                    for k, v in sorted(attributes.items())
                    if k.startswith("gen_ai.") and k != "gen_ai.tool.definitions"
                    or k in ("lmnr.span.type", "lmnr.trajectory.source_span_id", "lmnr.span.mocked", "llm.usage.total_tokens")
                },
            }
        )
    return out


def main() -> None:
    spec, out = Path(sys.argv[1]), Path(sys.argv[2])
    documents = {p.stem: json.loads(p.read_text()) for p in sorted((spec / "fixtures").glob("*.json"))}
    for p in sorted((spec / "writer-golden").glob("*/trajectory.json")):
        documents[f"golden-{p.parent.name}"] = json.loads(p.read_text())
    documents |= PLAIN

    exporter = InMemorySpanExporter()
    Laminar.initialize(project_api_key="none", base_url="http://localhost:1", instruments=set())
    tracing._tracer_provider.add_span_processor(SimpleSpanProcessor(exporter))
    cases = [
        {"name": n, "trajectory": d, "inputs": inputs(d), "spans": replayed(d, exporter)}
        for n, d in documents.items()
    ]
    out.write_text(json.dumps(cases, ensure_ascii=False, indent=1) + "\n")
    print({c["name"]: (len(c["inputs"]), len(c["spans"])) for c in cases})


main()
