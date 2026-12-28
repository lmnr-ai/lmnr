"""Regenerates `bridge_parity.json`: the Python SDK's LangSmith bridge
fixtures (what langsmith 0.16.2 sent for each integration), reshaped into
runs as LangSmith's v2 API returns them, with the spans the bridge itself
builds from the same runs. `runs.rs` tests that an import produces those
spans.

    cd lmnr-python && uv run python <this file> \
        tests/test_langsmith/fixtures/python_sdk_payloads.json <out.json>
"""

from __future__ import annotations

import json
import sys
from typing import Any

from opentelemetry.context import Context
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter

from lmnr.opentelemetry_lib.bridges.langsmith.runs import LangSmithRunRecorder

# Set by the live bridge only: the SDK version, and the paths Laminar's span
# processor derives (the import builds paths from the whole tree instead).
LIVE_ONLY = {"lmnr.span.bridge.version", "lmnr.span.parent_path", "lmnr.span.parent_ids_path"}


def api_runs(records: list[dict[str, Any]]) -> list[dict[str, Any]]:
    merged: dict[str, dict[str, Any]] = {}
    for record in records:
        run = record["run"]
        current = merged.setdefault(run["id"], {})
        current.update({k: v for k, v in run.items() if v is not None})
    parents = {run_id: run.get("parent_run_id") for run_id, run in merged.items()}
    out = []
    for run_id, run in merged.items():
        chain, parent = [], parents.get(run_id)
        while parent:
            chain.insert(0, parent)
            parent = parents.get(parent)
        extra = dict(run.get("extra") or {})
        # v2 returns metadata at the top level.
        metadata = extra.pop("metadata", None)
        out.append(
            {
                "id": run_id,
                "trace_id": run.get("trace_id"),
                "parent_run_ids": chain,
                "dotted_order": run.get("dotted_order"),
                "name": run.get("name"),
                "run_type": str(run.get("run_type") or "").upper(),
                "status": "ERROR" if run.get("error") else "SUCCESS",
                "start_time": run.get("start_time"),
                "end_time": run.get("end_time"),
                "inputs": run.get("inputs"),
                "outputs": run.get("outputs"),
                "error": run.get("error"),
                "extra": extra,
                "metadata": metadata,
                "tags": run.get("tags"),
            }
        )
    # The API's order is unspecified.
    return list(reversed(out))


def bridge_spans(records: list[dict[str, Any]]) -> list[dict[str, Any]]:
    exporter = InMemorySpanExporter()
    provider = TracerProvider()
    recorder = LangSmithRunRecorder(SimpleSpanProcessor(exporter), provider, bridge_version=None)
    for record in records:
        run = json.loads(json.dumps(record["run"]))
        if record["op"] == "create":
            recorder.on_create(run, Context())
        else:
            recorder.on_update(run)
    spans = []
    for span in exporter.get_finished_spans():
        attributes = {
            k: list(v) if isinstance(v, tuple) else v
            for k, v in (span.attributes or {}).items()
            if k not in LIVE_ONLY
        }
        spans.append(
            {
                "name": span.name,
                "span_id": f"{span.context.span_id:016x}",
                "parent_span_id": f"{span.parent.span_id:016x}" if span.parent else None,
                "trace_id": f"{span.context.trace_id:032x}",
                "start_time_unix_nano": span.start_time,
                "end_time_unix_nano": span.end_time,
                "attributes": attributes,
                "events": [
                    {"name": event.name, "attributes": dict(event.attributes or {})}
                    for event in span.events
                ],
            }
        )
    return spans


def main() -> None:
    fixtures = json.loads(open(sys.argv[1]).read())
    out = {
        scenario: {"runs": api_runs(records), "spans": bridge_spans(records)}
        for scenario, records in fixtures.items()
    }
    with open(sys.argv[2], "w") as f:
        json.dump(out, f, indent=1, sort_keys=True)
        f.write("\n")


if __name__ == "__main__":
    main()
