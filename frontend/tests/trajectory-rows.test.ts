import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  argsStart,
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

  const callOf = (id: string, name: string, args: object) => ({
    id,
    type: "function",
    function: { name, arguments: JSON.stringify(args) },
  });
  const llm = (spanId: string, startTime: number) => ({ spanId, name: "llm", startTime });

  it("links by call id, whatever the span ran with", () => {
    const steps = linkToolCalls(
      [step("a", callOf("c1", "read", { path: "a.ts" }), callOf("c2", "read", { path: "b.ts" }))],
      [llm("a", 100)],
      [
        { spanId: "t-2", name: "read", callId: "c2", startTime: 110, input: { path: "a.ts" } },
        { spanId: "t-1", name: "read", callId: "c1", startTime: 120 },
      ]
    );
    assert.equal(describeStep(steps[0]), "a: read->t-1 read->t-2");
  });

  it("tells parallel calls of one tool apart by their arguments, not by which span started first", () => {
    const read = (id: string, path: string) => callOf(id, "read", { path, description: "Read a file" });
    const steps = linkToolCalls(
      [step("a", read("c1", "a.ts"), read("c2", "b.ts")), step("b", read("c3", "c.ts"))],
      [llm("a", 100), llm("b", 101)],
      [
        // The spans leave out `description`; one recorded no input.
        { spanId: "t-b", name: "read", startTime: 110, input: { path: "b.ts" } },
        { spanId: "t-other", name: "read", startTime: 111 },
        { spanId: "t-a", name: "read", startTime: 112, input: { path: "a.ts" } },
      ]
    );
    // `c3` ran with nothing we know of: unlinked, not given the span left over.
    assert.deepEqual(steps.map(describeStep), ["a: read->t-a read->t-b", "b: read"]);
  });

  it("ignores names, and finds arguments the framework wrapped in an object", () => {
    const steps = linkToolCalls(
      [step("a", callOf("c1", "task", { prompt: "Check it", subagent_type: "fact_checker" }))],
      [llm("a", 100)],
      [
        {
          spanId: "t-task",
          name: "TaskAction",
          callId: "other-id",
          startTime: 120,
          input: { action: { prompt: "Check it", subagent_type: "fact_checker", kind: "TaskAction" } },
        },
      ]
    );
    assert.equal(describeStep(steps[0]), "a: task->t-task");
  });

  it("matches a large input that was stored with its middle cut out", () => {
    const content = `${"a".repeat(50)}${"b".repeat(50)}${"c".repeat(50)}`;
    const cut = `${"a".repeat(50)}…[+50 chars]…${"c".repeat(50)}`;
    const steps = linkToolCalls(
      [step("a", callOf("c1", "write", { path: "x", content }))],
      [llm("a", 100)],
      [
        { spanId: "t-short", name: "write", startTime: 110, input: { path: "x", content: "other" } },
        { spanId: "t-cut", name: "write", startTime: 120, input: { path: "x", content: cut } },
      ]
    );
    assert.equal(describeStep(steps[0]), "a: write->t-cut");
  });

  it("gives the same call made twice its spans in the order the LLM calls started", () => {
    const steps = linkToolCalls(
      [step("late", callOf("x", "read", { path: "a" })), step("early", callOf("y", "read", { path: "a" }))],
      [llm("early", 100), llm("late", 300)],
      [
        { spanId: "t0", name: "read", startTime: 50, input: { path: "a" } },
        { spanId: "t1", name: "read", startTime: 150, input: { path: "a" } },
        { spanId: "t2", name: "read", startTime: 350, input: { path: "a" } },
      ]
    );
    assert.deepEqual(steps.map(describeStep), ["late: read->t2", "early: read->t1"]);
  });

  it("does not link calls without arguments: any span without input would fit", () => {
    const steps = linkToolCalls(
      [step("a", callOf("c1", "now", {}))],
      [llm("a", 100)],
      [{ spanId: "t", name: "now", startTime: 120, input: {} }]
    );
    assert.equal(describeStep(steps[0]), "a: now");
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

  it("renders only the requested outputs, and returns those it made something else of", () => {
    const { rawSpans, spanTypes } = planRequestedPreviews(steps, [
      { spanId: "a", name: "anthropic.messages" },
      { spanId: "b", name: "anthropic.messages" },
    ]);
    // `b` only made a call: it has no text to render.
    assert.deepEqual(
      rawSpans.map((s) => [s.spanId, s.name, spanTypes[s.spanId]]),
      [["a", "anthropic.messages", "LLM"]]
    );
    assert.deepEqual(trajectoryPreviews(steps, { a: "Reading it." }), {});
    assert.deepEqual(trajectoryPreviews(steps, { a: "Rendered" }), { a: "Rendered" });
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
