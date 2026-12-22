import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  argsStart,
  assembleTranscriptTrajectory,
  linkToolCalls,
  parseTrajectorySteps,
  planTrajectoryPreviews,
  type TrajectoryOutputRow,
  type TrajectoryStep,
  type TrajectoryToolSpan,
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
  type Call = [id: string, name: string, args: object];

  /** Links the calls of LLM spans, given with their start times, to tool spans, and describes each LLM span's. */
  const link = (llms: [spanId: string, startTime: number, ...Call[]][], tools: Partial<TrajectoryToolSpan>[]) =>
    linkToolCalls(
      llms.flatMap(([spanId, , ...calls]) => {
        const toolCalls = calls.map(([id, name, args]) => openAiCall(id, name, JSON.stringify(args)));
        return parseTrajectorySteps([out(spanId, { role: "assistant", content: null, tool_calls: toolCalls })]);
      }),
      llms.map(([spanId, startTime]) => ({ spanId, name: "llm", startTime })),
      tools.map((tool, i) => ({ spanId: `t${i + 1}`, name: "any", startTime: 110, ...tool }))
    )
      .map(describeStep)
      .join(" | ");
  const read = (id: string, path: string): Call => [id, "read", { path, description: "Read a file" }];

  it("links by call id, whatever the span ran with, also when the trace was sent twice", () => {
    const tools = [{ callId: "c2", input: { path: "a" } }, { callId: "c1" }];
    assert.equal(link([["a", 100, read("c1", "a"), read("c2", "b")]], tools), "a: read->t2 read->t1");
    const copies = link(
      [
        ["a", 100, ["c1", "now", {}]],
        ["a2", 100, ["c1", "now", {}]],
      ],
      [
        { callId: "c1", startTime: 99 },
        { callId: "c1", startTime: 99 },
      ]
    );
    assert.equal(copies, "a: now->t1 | a2: now->t2");
  });

  it("else links by the arguments a span shares with the call, never by name or order alone", () => {
    // The spans leave out `description`; one recorded no input. `c3` ran with nothing we know of.
    const tools = [{ input: { path: "b" } }, {}, { input: { path: "a" } }];
    const calls = link(
      [
        ["a", 100, read("c1", "a"), read("c2", "b")],
        ["b", 101, read("c3", "c")],
      ],
      tools
    );
    assert.equal(calls, "a: read->t3 read->t1 | b: read");
    // Any span without input would fit a call without arguments.
    assert.equal(link([["a", 100, ["c1", "now", {}]]], [{ name: "now", input: {} }]), "a: now");
  });

  it("finds arguments wrapped in an object, and ones stored with their middle cut out", () => {
    const wrapped = { callId: "other-id", input: { action: { path: "a", kind: "ReadAction" } } };
    assert.equal(link([["a", 100, read("c1", "a")]], [wrapped]), "a: read->t1");
    const [a, b, c] = ["a", "b", "c"].map((letter) => letter.repeat(50));
    const tools = [{ input: { content: "other" } }, { input: { content: `${a}…[+50 chars]…${c}` } }];
    assert.equal(link([["a", 100, ["c1", "write", { content: a + b + c }]]], tools), "a: write->t2");
  });

  it("gives a call made twice its spans in the order the LLM calls started, none from before them", () => {
    const tools = [50, 150, 160].map((startTime) => ({ startTime, input: { path: "a" } }));
    const calls = link(
      [
        ["late", 120, read("x", "a")],
        ["early", 100, read("y", "a")],
      ],
      tools
    );
    assert.equal(calls, "late: read->t3 | early: read->t2");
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

  it("starts a call's arguments on one line, cut short, whatever their size", () => {
    const start = (args: unknown) => argsStart({ name: "x", args });
    assert.equal(start({ path: "src/a.py" }), "src/a.py");
    assert.equal(start({ command: "cd a\n  && ls", timeout: 5 }), "command: cd a && ls, timeout: 5");
    assert.equal(start('{"q":{"a":[1]}}'), '{"a":[1]}');
    assert.equal(start({}), "");
    assert.equal(start({ content: "x".repeat(100000) }).length, 241);
  });

  it("falls back to the parsed text when the pipeline renders nothing", () => {
    const { previews } = assembleTranscriptTrajectory(steps, {});
    assert.equal(previews.a, "Reading it.");
  });
});
