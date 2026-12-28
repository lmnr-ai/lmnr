"""Regenerates `bridge_parity.json`: the Python SDK's Braintrust bridge
fixtures (the rows braintrust 0.54.0 and the JS SDK 4.0.0 uploaded to
`/logs3` for each integration), merged per span into rows as Braintrust's
`/btql` returns them, with the spans the bridge itself builds from the same
uploads. `rows.rs` tests that an import produces those spans.

    cd lmnr-python && uv run python <this file> \
        tests/test_braintrust/fixtures/python_sdk_rows.json \
        tests/test_braintrust/fixtures/js_sdk_rows.json <out.json>
"""

from __future__ import annotations

import json
import sys
from typing import Any

from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter

from lmnr.opentelemetry_lib.bridges.braintrust.spans import (
    BraintrustSpanRecorder,
    is_project_log,
    merge_row,
)

# Set by the live bridge only: the SDK version, and the paths Laminar's span
# processor derives (the import builds paths from the whole tree instead).
LIVE_ONLY = {"lmnr.span.bridge.version", "lmnr.span.parent_path", "lmnr.span.parent_ids_path"}
# Upload-only row fields, which `/btql` doesn't return.
UPLOAD_ONLY = {"_is_merge", "_parent_id", "_object_delete"}


def api_rows(uploads: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The uploaded rows merged per span, as stored. Rows after a span's end
    (late scores) are left out, as the bridge ignores them."""
    merged: dict[str, dict[str, Any]] = {}
    ended: set[str] = set()
    for upload in uploads:
        span_id = upload.get("span_id")
        if not isinstance(span_id, str) or not is_project_log(upload) or span_id in ended:
            continue
        if upload.get("_object_delete"):
            continue
        row = merged.setdefault(span_id, {})
        if upload.get("_is_merge") is False:
            row.clear()
        merge_row(row, upload)
        if (row.get("metrics") or {}).get("end") is not None:
            ended.add(span_id)
    out = []
    for span_id, row in merged.items():
        if span_id not in ended:
            continue
        row = {k: v for k, v in row.items() if k not in UPLOAD_ONLY}
        row["is_root"] = not row.get("span_parents")
        out.append(row)
    # The API's order is unspecified.
    return list(reversed(out))


def bridge_spans(uploads: list[dict[str, Any]]) -> list[dict[str, Any]]:
    exporter = InMemorySpanExporter()
    recorder = BraintrustSpanRecorder(
        SimpleSpanProcessor(exporter), TracerProvider(), bridge_version=None
    )
    recorder.on_rows(json.loads(json.dumps(uploads)))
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
    out: dict[str, Any] = {}
    for prefix, path in (("python", sys.argv[1]), ("js", sys.argv[2])):
        fixtures = json.loads(open(path).read())
        for scenario, uploads in fixtures.items():
            rows = api_rows(uploads)
            if rows:
                out[f"{prefix}/{scenario}"] = {"rows": rows, "spans": bridge_spans(uploads)}
    with open(sys.argv[3], "w") as f:
        json.dump(out, f, indent=1, sort_keys=True)
        f.write("\n")


if __name__ == "__main__":
    main()
