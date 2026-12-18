import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  assembleTranscriptTrajectory,
  linkToolCalls,
  parseTrajectorySteps,
  planRequestedPreviews,
  planTrajectoryPreviews,
  trajectoryPreviews,
  type TrajectoryOutputRow,
  type TrajectoryStep,
} from "@/lib/traces/trajectory";

const out = (spanId: string, message: unknown, position = 0): TrajectoryOutputRow => ({
  spanId,
  position,
  message: JSON.stringify(message),
});

const describeStep = (s: TrajectoryStep) =>
  `${s.spanId}:${s.text ?? (s.reasoning ? `(${s.reasoning})` : "")}${s.toolCalls.map((c) => ` ${c.name}${c.spanId ? `->${c.spanId}` : ""}`).join("")}`;

const openAiCall = (id: string, name: string, args = "{}") => ({
  id,
  type: "function",
  function: { name, arguments: args },
});

describe("parseTrajectorySteps", () => {
  it("reads an OpenAI choice's text and tool calls", () => {
    const [step] = parseTrajectorySteps([
      out("a", {
        index: 0,
        message: {
          role: "assistant",
          content: "looking",
          tool_calls: [openAiCall("c1", "search", '{"query":"cats"}')],
        },
        finish_reason: "tool_calls",
      }),
    ]);
    assert.equal(describeStep(step), "a:looking search");
    assert.deepEqual(step.toolCalls[0], { id: "c1", name: "search", args: { query: "cats" } });
  });

  it("keeps an output's messages in span order and as stored", () => {
    const [step] = parseTrajectorySteps([
      out("a", { role: "assistant", content: "second" }, 1),
      out("a", { role: "assistant", content: "first" }, 0),
    ]);
    assert.equal(step.text, "first\n\nsecond");
    assert.equal(step.output, '[{"role":"assistant","content":"first"},{"role":"assistant","content":"second"}]');
  });

  it("keeps the thinking of a call that only called tools, and drops empty thinking", () => {
    const steps = parseTrajectorySteps([
      out("gemini", {
        content: {
          role: "model",
          parts: [
            { text: "The login button is element 3.", thought: true },
            { function_call: { name: "click", args: { index: 3 } }, thought_signature: "sig" },
          ],
        },
        finish_reason: "STOP",
      }),
      out("claude", {
        role: "assistant",
        content: [
          { type: "thinking", thinking: "", signature: "sig" },
          { type: "text", text: "Logged in." },
        ],
      }),
    ]);
    assert.deepEqual(steps.map(describeStep), ["gemini:(The login button is element 3.) click", "claude:Logged in."]);
  });

  it("skips outputs whose content is no longer stored", () => {
    const steps = parseTrajectorySteps([
      { spanId: "gone", position: 0, message: "null" },
      out("a", { role: "assistant", content: "ok" }),
    ]);
    assert.deepEqual(steps.map(describeStep), ["a:ok"]);
  });
});

describe("linkToolCalls", () => {
  const step = (spanId: string, ...calls: ReturnType<typeof openAiCall>[]) =>
    parseTrajectorySteps([out(spanId, { role: "assistant", content: null, tool_calls: calls })])[0];

  it("links by call id, else to the next unused TOOL span with the call's name after the LLM call started", () => {
    const steps = linkToolCalls(
      [step("a", openAiCall("c1", "read"), openAiCall("c2", "read"), openAiCall("c3", "ls"))],
      [{ spanId: "a", name: "openai.chat", startTime: 100 }],
      [
        { spanId: "old-read", name: "read", startTime: 50 },
        { spanId: "t-ls", name: "execute_tool ls", startTime: 210 },
        { spanId: "t-read-1", name: "read", startTime: 200 },
        { spanId: "t-read-2", name: "read", callId: "c2", startTime: 220 },
      ]
    );
    assert.equal(describeStep(steps[0]), "a: read->t-read-1 read->t-read-2 ls->t-ls");
  });

  it("links a TOOL span whose call id matches no call by its name, and leaves a call with no span unlinked", () => {
    const steps = linkToolCalls(
      [step("a", openAiCall("call_1", "search"), openAiCall("call_2", "fetch"))],
      [{ spanId: "a", name: "openai.chat", startTime: 100 }],
      [{ spanId: "t-search", name: "search", callId: "toolu_other", startTime: 120 }]
    );
    assert.equal(describeStep(steps[0]), "a: search->t-search fetch");
  });

  it("links an MCP call (`mcp__<server>__<tool>`) to the span named after the bare tool", () => {
    const steps = linkToolCalls(
      [step("a", openAiCall("call_1", "mcp__observability__query_sql"), openAiCall("call_2", "query_sql"))],
      [{ spanId: "a", name: "llm", startTime: 100 }],
      [
        { spanId: "t-mcp", name: "query_sql", startTime: 120 },
        { spanId: "t-local", name: "query_sql", startTime: 130 },
      ]
    );
    assert.equal(describeStep(steps[0]), "a: mcp__observability__query_sql->t-mcp query_sql->t-local");
  });

  it("matches by name in the order the LLM calls started, not the order of their outputs", () => {
    const steps = linkToolCalls(
      [step("late", openAiCall("x", "read")), step("early", openAiCall("y", "read"))],
      [
        { spanId: "early", name: "llm", startTime: 100 },
        { spanId: "late", name: "llm", startTime: 300 },
      ],
      [
        { spanId: "t1", name: "read", startTime: 150 },
        { spanId: "t2", name: "read", startTime: 350 },
      ]
    );
    assert.deepEqual(steps.map(describeStep), ["late: read->t2", "early: read->t1"]);
  });
});

describe("transcript previews", () => {
  const steps = linkToolCalls(
    parseTrajectorySteps([
      out("a", {
        role: "assistant",
        content: [
          { type: "text", text: "Reading it." },
          { type: "tool_use", id: "t1", name: "read_file", input: { path: "src/a.py" } },
        ],
      }),
      out("b", {
        role: "assistant",
        content: [{ type: "tool_use", id: "t2", name: "ls", input: { path: "src/", all: true } }],
      }),
      out("c", {
        content: {
          role: "model",
          parts: [{ text: "Nothing to click.", thought: true }, { function_call: { name: "scroll", args: {} } }],
        },
      }),
    ]),
    [
      { spanId: "a", name: "anthropic.messages", startTime: 100 },
      { spanId: "b", name: "anthropic.messages", startTime: 200 },
      { spanId: "c", name: "gemini.generate_content", startTime: 300 },
    ],
    [{ spanId: "tool-read", name: "read_file", callId: "t1", startTime: 150 }]
  );

  it("sends outputs with text and every call's arguments through the preview pipeline, named as the transcript names them", () => {
    const { rawSpans, spanTypes } = planTrajectoryPreviews(
      steps,
      [{ spanId: "a", name: "anthropic.messages", startTime: 100 }],
      [{ spanId: "tool-read", name: "read_file", callId: "t1", startTime: 150 }]
    );
    assert.deepEqual(
      rawSpans.map((s) => [s.spanId, s.name, spanTypes[s.spanId]]),
      [
        ["a", "anthropic.messages", "LLM"],
        ["tool-read", "read_file", "TOOL"],
        ["b#0", "ls", "TOOL"],
        ["c#0", "scroll", "TOOL"],
      ]
    );
    assert.equal(rawSpans[1].data, '{"path":"src/a.py"}');
  });

  it("gives LLM rows their rendered text, TOOL rows their call's arguments, and keeps calls no span ran on the LLM row", () => {
    const { previews, details } = assembleTranscriptTrajectory(steps, {
      a: "Reading it (rendered).",
      "tool-read": "src/a.py",
      "b#0": null,
    });
    assert.deepEqual(previews, { a: "Reading it (rendered).", "tool-read": "src/a.py", b: "", c: "" });
    assert.deepEqual(details, {
      b: { reasoning: null, toolCalls: [{ name: "ls", args: "path: src/, all: true" }] },
      c: { reasoning: "Nothing to click.", toolCalls: [{ name: "scroll", args: "{}" }] },
    });
  });

  it("renders only the requested outputs and calls, named as asked, and returns text only where the render changes it", () => {
    const requests = [
      {
        spanId: "a",
        name: "anthropic.messages",
        text: true,
        calls: [{ key: "tool-read", index: 0, name: "read_file" }],
      },
      { spanId: "b", name: "anthropic.messages", text: false, calls: [{ key: "b#0", index: 0, name: "ls" }] },
    ];
    const { rawSpans, spanTypes } = planRequestedPreviews(steps, requests);
    assert.deepEqual(
      rawSpans.map((s) => [s.spanId, s.name, spanTypes[s.spanId]]),
      [
        ["a", "anthropic.messages", "LLM"],
        ["tool-read", "read_file", "TOOL"],
        ["b#0", "ls", "TOOL"],
      ]
    );
    assert.deepEqual(trajectoryPreviews(steps, requests, { a: "Reading it.", "tool-read": "src/a.py", "b#0": null }), {
      "tool-read": "src/a.py",
      "b#0": "path: src/, all: true",
    });
    assert.equal(trajectoryPreviews(steps, requests, { a: "Reading it (rendered)." }).a, "Reading it (rendered).");
  });

  it("falls back to the parsed text when the pipeline renders nothing", () => {
    const { previews } = assembleTranscriptTrajectory(steps, {});
    assert.equal(previews.a, "Reading it.");
  });
});
