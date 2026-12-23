"""Regenerates `bridge_parity.json`: traces the Langfuse SDK records (the
bridge's recorded LLM payloads, `tests/test_langfuse/fixtures/
python_sdk_payloads.json`, plus decorator, metadata and observation-type
scenarios), sent to a real Langfuse and read back from its v2 observations
API, with the spans the Python SDK's Langfuse bridge builds from the same
exported spans. `observations.rs` tests that an import produces those spans.

Needs a Langfuse v4 to send to (self-hosted v4 works: the repo's
`docker-compose.yml`, with a project created through `LANGFUSE_INIT_*`).

    cd lmnr-python && uv run python <this file> \
        tests/test_langfuse/fixtures/python_sdk_payloads.json <out.json> \
        <langfuse url> <public key> <secret key>
"""

from __future__ import annotations

import json
import sys
import time
from typing import Any

import httpx
from langfuse import Langfuse, observe, propagate_attributes
from opentelemetry.sdk.trace import ReadableSpan, TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter

from lmnr.opentelemetry_lib.bridges.langfuse.processor import error_event, translate_span

# What the import reproduces: Laminar's attributes. The `langfuse.*` ones
# the live bridge passes through are the SDK's wire format.
COMPARED_PREFIXES = ("lmnr.", "gen_ai.", "llm.")
# The fields the import requests (`client.rs`, `ROW_FIELDS`).
ROW_FIELDS = "core,basic,time,io,metadata,model,usage,prompt,trace_context"

MODELS = {
    "openai": ("gpt-4.1-mini", None),
    "langchain_openai": ("gpt-4.1-mini", "openai"),
    "langchain_anthropic": ("claude-sonnet-4-5", "anthropic"),
    "langchain_google_genai": ("gemini-2.5-flash", "google_genai"),
}


def parsed(raw: str) -> Any:
    try:
        return json.loads(raw)
    except ValueError:
        return raw


def payload_scenario(client: Any, name: str, calls: list[dict[str, str]]) -> None:
    """The recorded two-call tool loop of one integration, as generations
    under an agent, with a tool between them."""
    family = next(k for k in MODELS if name.startswith(k)) if name.startswith("langchain") else "openai"
    model, provider = MODELS[family]
    metadata = {"ls_provider": provider, "ls_model_name": model} if provider else None
    with client.start_as_current_observation(name="agent", as_type="agent", input="weather?"):
        for i, call in enumerate(calls):
            with client.start_as_current_observation(
                name=f"{name}-{i}",
                as_type="generation",
                model=model,
                model_parameters={"temperature": 0.0, "max_tokens": 256, "user": "u"},
                usage_details={"input": 40 + i, "input_cached_tokens": 8, "output": 12},
                metadata=metadata,
                input=parsed(call["langfuse.observation.input"]),
                output=parsed(call["langfuse.observation.output"]),
            ):
                pass
            if i == 0:
                with client.start_as_current_observation(
                    name="get_weather", as_type="tool", input={"city": "Paris"}
                ) as tool:
                    tool.update(output={"forecast": "sunny"})


def decorators_scenario(client: Any) -> None:
    """`test_bridge.py`'s scenario: decorators and propagated attributes."""

    @observe(as_type="generation")
    def generate(question: str) -> str:
        client.update_current_generation(
            model="gpt-4o",
            usage_details={"input": 9, "input_cached_tokens": 2, "output": 5},
            cost_details={"input": 0.01, "output": 0.02},
            input=[{"role": "user", "content": question}],
            output={"role": "assistant", "content": "hi"},
        )
        return "hi"

    @observe(as_type="tool")
    def lookup(x: int) -> dict[str, int]:
        return {"result": x}

    @observe()
    def fail() -> None:
        raise ValueError("kaboom")

    @observe()
    def agent(question: str) -> str:
        with propagate_attributes(
            user_id="user-1", session_id="session-1", tags=["tag-1"], metadata={"team": "a"}
        ):
            generate(question)
            lookup(1)
            try:
                fail()
            except ValueError:
                pass
        return "done"

    agent("hello")


def metadata_scenario(client: Any) -> None:
    """Session, user and tags set the `langfuse.openai` way (metadata keys on
    a generation), and root metadata, which becomes the trace's."""
    with client.start_as_current_observation(
        name="handler", metadata={"env": "prod", "flag": True, "attempt": 2}
    ):
        with client.start_as_current_observation(
            name="OpenAI-generation",
            as_type="generation",
            model="gpt-4o-mini",
            input=[{"role": "system", "content": "be brief"}, {"role": "user", "content": "hi"}],
            output={"role": "assistant", "content": "hello"},
            metadata={
                "langfuse_session_id": "s-meta",
                "langfuse_user_id": 12345,
                "langfuse_tags": ["x", "y"],
                "customer": "acme",
            },
        ):
            pass


def types_scenario(client: Any) -> None:
    """Every observation type, a warning and an explicit error."""
    with client.start_as_current_observation(name="pipeline", as_type="chain", input={"q": "x"}) as root:
        for as_type in ("retriever", "evaluator", "guardrail"):
            with client.start_as_current_observation(name=as_type, as_type=as_type, input="in") as obs:
                obs.update(output="out")
        with client.start_as_current_observation(
            name="embed",
            as_type="embedding",
            model="text-embedding-3-small",
            input="text",
            usage_details={"input": 3},
        ):
            pass
        with client.start_as_current_observation(
            name="slow", level="WARNING", status_message="took a while"
        ):
            pass
        with client.start_as_current_observation(
            name="broken", as_type="tool", level="ERROR", status_message="tool crashed"
        ):
            pass
        client.create_event(name="checkpoint", input={"step": 1})
        root.update(output={"a": "y"})


def bridge_span(span: ReadableSpan, json_encoded_metadata: bool) -> dict[str, Any]:
    """What `LangfuseBridgeSpanProcessor.on_end` hands Laminar, reduced to
    the compared attributes."""
    attributes: dict[str, Any] = dict(span.attributes or {})
    for key, value in translate_span(span, json_encoded_metadata).items():
        if value is None:
            attributes.pop(key, None)
        else:
            attributes[key] = value
    attributes["lmnr.span.bridge.name"] = "langfuse"
    events = list(span.events)
    if (event := error_event(span)) is not None:
        events.append(event)
    return {
        "name": span.name,
        "span_id": f"{span.context.span_id:016x}",
        "parent_span_id": f"{span.parent.span_id:016x}" if span.parent else None,
        "trace_id": f"{span.context.trace_id:032x}",
        "start_time_unix_nano": span.start_time,
        "end_time_unix_nano": span.end_time,
        "attributes": {
            k: list(v) if isinstance(v, tuple) else v
            for k, v in attributes.items()
            if k.startswith(COMPARED_PREFIXES)
        },
        "events": [
            {"name": event.name, "attributes": dict(event.attributes or {})} for event in events
        ],
    }


def api_observations(
    url: str, auth: tuple[str, str], trace_ids: list[str], expected: int
) -> list[dict[str, Any]]:
    """The traces' observations as the import reads them, once Langfuse has
    ingested all of them."""
    params = {
        "fields": ROW_FIELDS,
        "limit": 1000,
        "fromStartTime": "2020-01-01T00:00:00Z",
        "filter": json.dumps(
            [{"type": "stringOptions", "column": "traceId", "operator": "any of", "value": trace_ids}]
        ),
    }
    for _ in range(60):
        response = httpx.get(f"{url}/api/public/v2/observations", params=params, auth=auth)
        response.raise_for_status()
        data = response.json()["data"]
        if len(data) >= expected:
            return data
        time.sleep(2)
    raise RuntimeError(f"Langfuse ingested {len(data)} of {expected} observations")


def main() -> None:
    payloads_path, out_path, url, public_key, secret_key = sys.argv[1:6]
    import langfuse

    json_encoded_metadata = int(langfuse.__version__.split(".")[0]) >= 5
    provider = TracerProvider()
    client = Langfuse(
        public_key=public_key, secret_key=secret_key, host=url, tracer_provider=provider
    )
    exporter = InMemorySpanExporter()
    provider.add_span_processor(SimpleSpanProcessor(exporter))

    scenarios: dict[str, Any] = {
        "decorators": lambda: decorators_scenario(client),
        "metadata": lambda: metadata_scenario(client),
        "types": lambda: types_scenario(client),
    }
    for name, calls in json.loads(open(payloads_path).read()).items():
        scenarios[name] = lambda name=name, calls=calls: payload_scenario(client, name, calls)

    out: dict[str, Any] = {}
    for name, run in scenarios.items():
        exporter.clear()
        run()
        client.flush()
        spans = list(exporter.get_finished_spans())
        trace_ids = sorted({f"{span.context.trace_id:032x}" for span in spans})
        observations = api_observations(url, (public_key, secret_key), trace_ids, len(spans))
        out[name] = {
            "observations": observations,
            "spans": [bridge_span(span, json_encoded_metadata) for span in spans],
        }
    client.shutdown()
    with open(out_path, "w") as f:
        json.dump(out, f, indent=1, sort_keys=True)
        f.write("\n")


if __name__ == "__main__":
    main()
